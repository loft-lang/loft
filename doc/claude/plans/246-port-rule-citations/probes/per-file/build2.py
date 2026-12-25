#!/usr/bin/env python3
"""Per-file probe: build main with its libraries placed from headers, link by hand, run.
usage: build.py <dir> <main.loft> <lib.loft>...   (run from anywhere)
prints: WHOLE <output> / PLACED <output>"""
import os,subprocess,sys,re
if "--help" in sys.argv:
    print(__doc__)
    sys.exit()
d=os.path.abspath(sys.argv[1]); main=sys.argv[2]; libs=sys.argv[3:]
C=os.environ.get('LOFT_PORT_CLI','loft')  # the port's `loft` (selfhost/bench/lil_loft.py wrapped, or the unified executable)
def run(cmd,env=None,t=600):
    e=dict(os.environ); e.update(env or {})
    p=subprocess.run(cmd,cwd=d,env=e,capture_output=True,text=True,timeout=t); return p.returncode,(p.stdout+p.stderr)
def units(path):
    out={}; cur=None
    for l in open(path,errors='replace', encoding="utf-8"):
        m=re.match(r'/\*@LOFT_UNIT (.*)\*/',l)
        if m: cur=m.group(1).strip(); cur='file '+os.path.basename(cur[5:]) if cur.startswith('file ') else cur; out[cur]=[]; continue
        if cur: out[cur].append(l)
    return out
rc,o=run([C,main],{'LOFT_PER_FILE':'0'}); print('WHOLE rc',rc,'|',o.strip()[-300:].replace('\n',' / '))
h=os.path.join(d,'h'); os.makedirs(h,exist_ok=True)
rc,o=run([C,os.environ.get('HMAIN',main)],{'LOFT_WRITE_HEADERS':h}); print('HEADERS',sorted(os.listdir(h)))
rc,o=run([C,'--native-emit','placed.c',main],{'LOFT_HEADERS':h})
if rc or not os.path.exists(os.path.join(d,'placed.c')): print('PLACED emit failed rc',rc,'|',o.strip()[-400:].replace('\n',' / ')); sys.exit()
u=units(os.path.join(d,'placed.c'))
srcs=[]
def put(name,parts):
    p=os.path.join(d,name); open(p,'w', encoding="utf-8").write(''.join(parts)); srcs.append(name)
put('u_main.c',u['file '+os.path.basename(main)])
put('u_rt.c',u['runtime']); put('u_shared.c',u['shared'])
rc,o=run([C,'--native-emit','units.c',os.environ.get('HMAIN',main)],{'LOFT_PER_FILE':'0','LOFT_C_UNITS':'1','LOFT_NO_CACHE':'1'})
if rc: print('UNITS emit failed',o.strip()[-300:]); sys.exit()
wu=units(os.path.join(d,'units.c'))
for lb in libs:
    key=[k for k in wu if k=='file '+lb]
    if not key: print('no unit for',lb,'in',list(wu)); sys.exit()
    put('u_'+lb+'.c',wu[key[0]])
names=sorted(set(re.findall(r'\b((?:n|t)_\w+?)_m[0-9a-f]{8}\b',''.join(u['file '+os.path.basename(main)]))))
allm=sorted(set(re.findall(r'\b(?:n|t)_\w+?_m[0-9a-f]{8}\b',''.join(u['file '+os.path.basename(main)]))))
libtxt=''.join(open(os.path.join(d,x), encoding="utf-8").read() for x in srcs if x.startswith('u_') and x not in('u_main.c','u_rt.c','u_shared.c'))
defs=[]; missing=[]
for m in allm:
    base=m[:-10]
    if base.startswith('n_main'): continue
    if re.search(r'^(?!static)[\w \*]+\b'+re.escape(base)+r'\(.*\{',libtxt,re.M): defs.append('-D'+m+'='+base)
    else: missing.append(base)
if missing: print('LIB unit lacks',missing)
rc,o=run(['cc','-O1','-w','-o','placed.bin']+defs+srcs+['-lm','-lpthread'])
if rc:
    und=sorted(set(re.findall(r"undefined reference to `(loft_(?:tp|fnid)_\w+)'",o)))
    wsh=''.join(wu['shared']); psh=''.join(u['shared'])
    both=0;bad=0
    for m in re.finditer(r'^const uint32_t (loft_(?:tp|fnid)_\w+) = (\d+);',psh,re.M):
        w=re.search(r'^const uint32_t '+re.escape(m.group(1))+r' = (\d+);',wsh,re.M)
        if w:
            both+=1; bad+= w.group(1)!=m.group(2)
    fix=[]
    for s_ in und:
        w=re.search(r'^(const \w+ '+re.escape(s_)+r' = [^;]+;)',wsh,re.M)
        if w: fix.append(w.group(1))
    print('FIXUP defined from whole shared:',fix,'| numbering check: common',both,'mismatch',bad)
    put('u_fix.c',['#include <stdint.h>\n']+[f+'\n' for f in fix])
    rc,o=run(['cc','-O1','-w','-o','placed.bin']+defs+srcs+['-lm','-lpthread'])
if rc: print('LINK failed |',o.strip()[-900:]); sys.exit()
rc,o=run(['./placed.bin'],t=60); print('PLACED rc',rc,'|',o.strip()[-300:].replace('\n',' / '))
