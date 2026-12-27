#!/usr/bin/env python3
"""Compare what the Rust and loft in loft SAY of a program: every refusal, warning and advice,
its text, its code and its place.

The programs are those the `code!` tests in tests/*.rs hold as text, and any file named.  Run it
from the root of the repository, with the tools of the port built (scripts/integration.py build):

    diag_compare.py OUT                      # all programs; the counts
    diag_compare.py OUT --show accepts text  # and the programs of these classes, both sides
    diag_compare.py OUT FILE.loft ...        # these files alone

    diag_compare.py OUT --fixes              # also what each says to write instead, per code

`--fixes` compares title, condition and door.  Where the edits go is compared too when the Rust
prints them (`--loft` a build whose `render_fixes` writes `fix_lines`' form under LOFT_FIX_LINES).

A program is in the first class that holds of it, worst first:
    accepts   the Rust refuses it and the port does not
    refuses   the port refuses it and the Rust does not
    silent    both refuse it, and the port names only itself ("refused: ...")
    text      other errors, or another text
    warnings  other warnings or advice, or another text
    code      the same texts, another code
    place     the same texts and codes, another line or column
    same
"""
import argparse, collections, concurrent.futures, glob, os, re, shutil, subprocess, sys, tempfile

CLASSES = ['accepts', 'refuses', 'silent', 'text', 'warnings', 'code', 'place', 'same']
LINE = re.compile(r'^\s*(Error|Fatal|Warning|Advice)(\[[\w-]+\])?: (.*?)(?: at (\S+):(\d+):(\d+))?$')
HARNESS = re.compile(r'^\s*(fix\t|FAIL|ok$|loft:|stopped|refused|aborting|store_load)')


def unescape(s):
    s = re.sub(r'\\\r?\n\s*', '', s)
    named = {'n': '\n', 't': '\t', 'r': '\r', '0': '\0'}
    return re.sub(r'\\(?:u\{([0-9a-fA-F]+)\}|x([0-9a-fA-F]{2})|(.))',
                  lambda m: chr(int(m[1] or m[2], 16)) if m[1] or m[2] else named.get(m[3], m[3]), s, flags=re.S)


def programs(out):
    """Write the text of every `code!` test to OUT; answer the names."""
    names = []
    for f in sorted(glob.glob('tests/*.rs')):
        src = open(f, encoding='utf-8').read()
        for m in re.finditer(r'code!\(\s*(?:r(#*)"(.*?)"\1|"((?:[^"\\]|\\.)*)")', src, re.S):
            code = m[2] if m[2] is not None else unescape(m[3])
            fns = re.findall(r'\nfn (\w+)\(', src[:m.start()])
            base = name = f"{os.path.basename(f)[:-3]}-{fns[-1] if fns else 'x'}"
            n = 2
            while name in names:
                name, n = f'{base}-{n}', n + 1
            if not re.search(r'\bfn main\b', code):
                code += '\nfn main() { }\n'
            open(f'{out}/{name}.loft', 'w', encoding='utf-8').write(code)
            names.append(name)
    return names


def run(cmd, cwd, **env):
    try:
        p = subprocess.run(cmd, cwd=cwd, env=dict(os.environ, **env), stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=120)
        return p.returncode, p.stdout.decode('utf-8', 'replace')
    except subprocess.TimeoutExpired:
        return 124, 'no end within 120 s'


def said(text):
    out = []
    for l in text.split('\n'):
        m = LINE.match(l)
        if m:
            out.append((m[1], m[2] or '', re.sub(r'/\S*/(?=[^/\s]+\.loft)', '', m[3]), m[5], m[6]))
        elif out and l.strip() and not HARNESS.match(l):  # a message of more than one line
            out[-1] = out[-1][:2] + (out[-1][2] + ' / ' + l.strip(),) + out[-1][3:]
    return out


FIX = re.compile(r'^  fix  (.*?)   (?:(?:insert|write) `(.*?)`   )?(?:needs: (.*?)   )?\[(.*)\]$')
HEAD = re.compile(r'^(?:error|warning|advice)(?:\[([\w-]+)\])?: ')


def fixes(text):
    """(code, title, condition, door, text or None, place or None) of each fix line."""
    out, code = [], ''
    for l in text.split('\n'):
        if l.startswith('fix\t'):
            _, _, code, at, title, cond, door = l.split('\t')
            place = None if at == '-' else at.split(':', 3)
            out.append((code, title, cond, door, place and place[3], place and tuple(place[:3])))
        elif m := HEAD.match(l):
            code = m[1] or ''
        elif m := FIX.match(l):
            out.append((code, m[1], m[3] or '', m[4], m[2], None))
    return out


def fix_diff(r, p, count, show):
    """Tell the fixes one side alone has, for a program both sides say the same of."""
    a, b = fixes(r), fixes(p)
    if a and not any(f[5] for f in a) and any(f[4] is not None for f in a):  # no places in the Rust
        b = [f[:5] + (None,) for f in b]
    a, b = collections.Counter(a), collections.Counter(b)
    count['same'] += sum((a & b).values())
    for side, left in ('rust', a - b), ('port', b - a):
        for f in left.elements():
            count[side] += 1
            show(f'  {side} [{f[0]}] {f[5] or "-"} {f[4]!r} | {f[1]} | {f[2]} | {f[3]}')


def classify(r_rc, r_text, p_rc, p_text):
    a, b = said(r_text), said(p_text)
    err = lambda es: [e for e in es if e[0] in ('Error', 'Fatal')]
    rest = lambda es: [e for e in es if e[0] in ('Warning', 'Advice')]
    if r_rc and not p_rc:
        return 'accepts'
    if p_rc and not r_rc:
        return 'refuses'
    if r_rc and not err(b):
        return 'silent'
    if sorted(e[2] for e in err(a)) != sorted(e[2] for e in err(b)):
        return 'text'
    if sorted(e[2] for e in rest(a)) != sorted(e[2] for e in rest(b)):
        return 'warnings'
    if sorted(e[:3] for e in a) != sorted(e[:3] for e in b):
        return 'code'
    return 'same' if sorted(a, key=str) == sorted(b, key=str) else 'place'


def newest(tool):
    found = [p for p in glob.glob(f'target/selfhost-tools/{tool}-*/{tool}') if os.path.isfile(p)]
    if not found:
        sys.exit(f'no {tool} under target/selfhost-tools; build it with scripts/integration.py build')
    return os.path.abspath(max(found, key=os.path.getmtime))


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('out')
    ap.add_argument('files', nargs='*')
    ap.add_argument('--show', nargs='+', default=[], choices=CLASSES)
    ap.add_argument('--fixes', action='store_true')
    ap.add_argument('--loft', default='target/release/loft')
    ap.add_argument('--elab')
    ap.add_argument('--middle')
    ap.add_argument('--jobs', type=int, default=os.cpu_count())
    o = ap.parse_args()
    loft, elab, middle = os.path.abspath(o.loft), o.elab or newest('lil_elab'), o.middle or newest('lil_middle')
    os.makedirs(o.out, exist_ok=True)
    out = os.path.abspath(o.out)
    if o.files:
        names = []
        for f in o.files:
            names.append(os.path.basename(f)[:-5])
            shutil.copy(f, f'{out}/{names[-1]}.loft')
    else:
        names = programs(out)
    std = f'{out}/std.store'
    open(f'{out}/empty.loft', 'w', encoding='utf-8').write('fn main() { }\n')
    subprocess.run([loft, f'{out}/empty.loft'], check=True,
                   env=dict(os.environ, LOFT_NO_TEXT_BORROW='1', LOFT_EMIT_PARSED=std))
    os.remove(f'{out}/empty.loft')

    explain = {'LOFT_EXPLAIN': '1'} if o.fixes else {}

    def one(name):
        f = f'{name}.loft'
        r = run([loft, '--errors=compact', '--check', f], out)
        with tempfile.TemporaryDirectory() as d:
            p = run([elab, '--emit-raw', '--mode', 'pure', f'{d}/raw.store', f, std], out, **explain)
            if p[0] == 0:
                q = run([middle, '--close', f'{d}/raw.store', f'{d}/closed.store', std], out)
                p = q[0], p[1] + q[1]
        kind = classify(*r, *p)
        if o.fixes and kind in ('same', 'place'):
            r = run([loft, '--explain', '--check', f], out, LOFT_FIX_LINES='1')
        return name, kind, r[1], p[1]

    kinds = collections.defaultdict(list)
    with concurrent.futures.ThreadPoolExecutor(o.jobs) as pool:
        for name, kind, r, p in pool.map(one, names):
            kinds[kind].append((name, r, p))
    for k in CLASSES:
        print(f'{k:9} {len(kinds[k])}')
    if o.fixes:
        count = collections.Counter()
        for name, r, p in kinds['same'] + kinds['place']:
            told = []
            fix_diff(r, p, count, told.append)
            if told:
                print(f'\n## {name} (fixes)', *told, sep='\n')
        print(f"\nfixes: {count['same']} the same, {count['rust']} the Rust's alone, {count['port']} the port's alone")
    line = lambda e: f'{e[0]}{e[1]} {e[3]}:{e[4]} {e[2]}'
    for k in CLASSES:
        for name, r, p in kinds[k] if k in o.show or (o.files and k != 'same') else []:
            a, b = said(r), said(p)
            print(f'\n## {name} ({k})')
            for e in a:
                if e not in b:
                    print('  rust', line(e))
            for e in b:
                if e not in a:
                    print('  port', line(e))
            if not b:
                print('  port', p.strip().replace('\n', ' / ')[:300])


main()
