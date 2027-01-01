// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! @PLN200 B5 — the C emitter (`src/c/`), a second compiled target beside the Rust writer: a
//! scalar program written as C99, built with `cc`, prints the values the interpreter prints,
//! and both are the hand-computed ones.  Skipped (not failed) where no `cc` is on PATH.
use loft::file_access as fa;
use loft::parser::Parser;
use std::fmt::Write as _;

#[path = "common/udp_wire.rs"]
mod udp_wire;

const SRC: &str = r#"
fn fib(n: integer) -> integer {
  if n <= 1 { n } else { fib(n - 1) + fib(n - 2) }
}
fn gcd(a: integer, b: integer) -> integer {
  x = a;
  y = b;
  while y != 0 { t = x % y; x = y; y = t; }
  x
}
fn sum_sq(n: integer) -> integer {
  s = 0;
  for i in 1..=n { s += i * i; }
  s
}
fn collatz(n: integer) -> integer {
  steps = 0;
  x = n;
  while x != 1 {
    if x % 2 == 0 { x = x / 2; } else { x = 3 * x + 1; }
    steps += 1;
  }
  steps
}
fn pairs(n: integer) -> integer {
  c = 0;
  for i in 0..n {
    if i == 7 { break; }
    for j in 0..n {
      if j <= i { continue; }
      if (i * j) % 3 == 0 { c += 1; }
    }
  }
  c
}
fn div(a: integer, b: integer) -> integer { a / b }
fn rem(a: integer, b: integer) -> integer { a % b }
fn square(x: integer) -> integer { x * x }
"#;

/// `(function, arguments, expected)` — each expected value computed by hand.
const CASES: &[(&str, &[i64], &str)] = &[
    ("fib", &[0], "0"),
    ("fib", &[1], "1"),
    ("fib", &[20], "6765"),
    ("gcd", &[1071, 462], "21"),
    ("gcd", &[17, 5], "1"),
    ("sum_sq", &[10], "385"),
    ("sum_sq", &[0], "0"),
    ("collatz", &[27], "111"),
    ("collatz", &[1], "0"),
    // i = 0..6 (the break at 7), j = i+1..9, i*j a multiple of 3: 9+3+3+6+2+2+3.
    ("pairs", &[10], "28"),
    // Integer division truncates toward zero and the remainder takes the dividend's sign.
    ("div", &[-7, 2], "-3"),
    ("rem", &[-7, 2], "-1"),
    ("square", &[3_037_000_499], "9223372030926249001"),
    // 3037000500² = 9223372037000250000 > i64::MAX: the overflow is null.
    ("square", &[3_037_000_500], "null"),
];

/// Where the body of the function `name` opens in `text` (its definition, `… name(…) {`, not a
/// prototype): the byte of the `{` line's end.
/// The body a call of `base` reaches: `<base>__rg__fr` when the unit holds the function's
/// `__rg` twin (`@FR-R-RangedCall`: a call with bounded arguments runs it, with the same
/// holders), else `<base>__fr`.
fn reached_body(text: &str, base: &str) -> String {
    let rg = format!("{base}__rg__fr");
    if text.contains(&format!("{rg}(")) {
        rg
    } else {
        format!("{base}__fr")
    }
}

fn definition_of(text: &str, name: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(i) = text[from..].find(&format!("{name}(")) {
        let at = from + i;
        let eol = text[at..].find('\n').map_or(text.len(), |e| at + e);
        if text[at..eol].ends_with(") {") {
            return Some(eol - 1);
        }
        from = eol;
    }
    None
}

fn have_cc() -> bool {
    loft::platform::process::harness_command("cc")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// What a gcc link of the unit needs beyond the program, in the driver's order: the inputs the
/// unit names on its `/* link: … */` lines (an archive it is built with — a `[c] shim`, the TLS
/// client of a unit that fetches over a URL or pages an image), as `c_driver::link_inputs`
/// reads them, then the host's system libraries those archives call (Winsock and the
/// certificate store on Windows; none elsewhere).
fn unit_links(c_src: &std::path::Path) -> Vec<String> {
    fa::read_to_string(c_src)
        .expect("read the C")
        .lines()
        .filter_map(|l| l.strip_prefix("/* link: ")?.strip_suffix(" */"))
        .map(str::to_string)
        .chain(
            loft::platform::c_system_link_libs()
                .iter()
                .map(|l| (*l).to_string()),
        )
        .collect()
}

fn scratch(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("loft-c-emit-{}-{name}", std::process::id()));
    fa::create_dir_all(&d).expect("scratch dir");
    d
}

fn parsed(src: &str) -> Parser {
    let mut p = Parser::new();
    p.parse_dir("default", true, false).expect("stdlib");
    p.parse_str(src, "<c-emit>", false);
    assert!(
        p.diagnostics.level() < loft::diagnostics::Level::Error,
        "the program must parse clean: {:?}",
        p.diagnostics.lines()
    );
    loft::scopes::check(&mut p.data, &mut p.database);
    p
}

/// Each case's printed value on the interpreter, one per line.
fn interpreted() -> Vec<String> {
    let mut prog = String::from(SRC);
    prog.push_str("fn main() {\n");
    for (f, args, _) in CASES {
        let args: Vec<String> = args.iter().map(i64::to_string).collect();
        let _ = writeln!(prog, "  println(\"{{{f}({})}}\");", args.join(", "));
    }
    prog.push_str("}\n");
    let dir = scratch("interp");
    let file = dir.join("cases.loft");
    fa::write(&file, prog).expect("write program");
    let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .args(["--interpret"])
        .arg(&file)
        .output()
        .expect("run loft");
    assert!(
        out.status.success(),
        "loft: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_string)
        .collect()
}

/// Each case's printed value from the C the emitter writes, built with `cc`.
fn compiled() -> Vec<String> {
    let p = parsed(SRC);
    let roots: Vec<u32> = CASES
        .iter()
        .map(|(f, _, _)| p.data.def_nr(&format!("n_{f}")))
        .collect();
    let mut c = loft::c::emit_unit(&p.data, &p.database, &roots)
        .unwrap_or_else(|r| panic!("the scalar subset is carried, but: {r}"));
    c.push_str("\n#include <stdio.h>\n\nstatic void show(int64_t v) {\n");
    c.push_str("    if (v == LOFT_NULL) printf(\"null\\n\"); else printf(\"%lld\\n\", (long long) v);\n}\n\n");
    c.push_str("int main(void) {\n    loft_cx *cx = &loft_main_cx;\n");
    for (f, args, _) in CASES {
        let args: Vec<String> = args.iter().map(|a| format!("INT64_C({a})")).collect();
        let name = loft::c::c_name(&p.data, p.data.def_nr(&format!("n_{f}")));
        let _ = writeln!(c, "    show({name}(cx, {}));", args.join(", "));
    }
    c.push_str("    return 0;\n}\n");
    let dir = scratch("cc");
    let src = dir.join("cases.c");
    let exe = dir.join("cases");
    fa::write(&src, &c).expect("write C");
    let cc = loft::platform::process::harness_command("cc")
        .args([
            "-std=c11",
            "-O2",
            "-Wall",
            "-Werror",
            "-Wno-unused-label",
            "-Wno-unused-function",
        ])
        .arg(&src)
        .arg("-o")
        .arg(&exe)
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "cc rejected the emitted C:\n{}\n--- the C ---\n{c}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let out = loft::platform::process::harness_command(&exe)
        .output()
        .expect("run the C program");
    assert!(out.status.success(), "the C program failed");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_string)
        .collect()
}

/// `@C170` — the backends answer alike: the C backend's values and the interpreter's are both
/// held to the hand-computed ones, so a build on which either departs fails here.
#[test]
fn a_scalar_program_written_as_c_answers_what_the_interpreter_answers() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let want: Vec<String> = CASES.iter().map(|(_, _, e)| (*e).to_string()).collect();
    let interp = interpreted();
    assert_eq!(
        interp, want,
        "the interpreter's values are the hand-computed ones"
    );
    let c = compiled();
    assert_eq!(c, want, "the C program's values are the hand-computed ones");
}

#[test]
fn a_construct_outside_the_scalar_subset_is_refused_by_name() {
    // A native the C runtime has not ported is refused by its name, never written as C that
    // answers differently.  Every native a program can call from the standard library or a
    // library of loft's own binary has a C port, so the subject is a native of the binary's
    // table (`native::FUNCTIONS`) that no declaration reaches: an internal destination twin.
    let p = parsed(
        "fn store_memory_dest() -> integer;\n#native\n\
         fn up() -> integer { store_memory_dest() }\n",
    );
    let d = p.data.def_nr("n_up");
    let refusal = loft::c::emit_unit(&p.data, &p.database, &[d])
        .expect_err("a native without a C port is not carried");
    assert_eq!(refusal.function, "store_memory_dest");
    assert!(
        refusal.why.contains("native store_memory_dest"),
        "names the construct: {refusal}"
    );
}

/// @PLN203 C3 — the stdlib census: every native of `default/*.loft` has a C arm, except the
/// ones named here, each refused by name where a program reaches it.  A new native lands with
/// its C arm or with a row here saying which phase ports it.
#[test]
fn every_stdlib_native_has_a_c_arm_or_a_named_refusal() {
    let p = parsed("fn main() {}\n");
    let unported = loft::c::unported_natives(&p.data);
    let refused: &[&str] = &[
        // A retired panic stub: the parser lowers a `par` loop to the queue natives.
        "n_parallel_for",
        // No-ops no compiler emits, declared only so the self-host port's native numbering
        // stays put (@PLN239 P4 S6e); they go with the port's own call brackets.
        "n_protect_store_frees",
        "n_unprotect_store_frees",
    ];
    let mut want: Vec<String> = refused.iter().map(|s| (*s).to_string()).collect();
    want.sort();
    assert_eq!(unported, want, "natives without a C arm");
}

/// `file_map` is the one producer of a foreign store (@PLN174): a unit that reaches it compiles
/// `loft_at` with the foreign record's test, and no other unit pays that test.  The values are
/// the corpus's (`tests/scripts/174-foreign-*.loft`, through `scripts/c_sweep.py`).
#[test]
fn only_a_unit_that_maps_a_file_compiles_the_foreign_record() {
    let p = parsed(
        "fn mapped(p: text) -> integer { m = file_map(p) ?? []; len(m) }\n\
         fn copied(p: text) -> integer { m = read_bytes(p) ?? []; len(m) }\n",
    );
    let unit = |f: &str| {
        loft::c::emit_unit(&p.data, &p.database, &[p.data.def_nr(&format!("n_{f}"))])
            .unwrap_or_else(|r| panic!("{f} is carried: {r}"))
    };
    assert!(
        unit("mapped").starts_with("#define LOFT_FOREIGN 1\n"),
        "a unit that maps a file serves the foreign record"
    );
    assert!(
        !unit("copied").contains("#define LOFT_FOREIGN 1"),
        "a unit that maps nothing compiles loft_at without the foreign test"
    );
}

/// The overflow macros of `src/c/loft_cc.h` against Rust's checked arithmetic, at the
/// boundaries where a fallback can go wrong (0, ±1, ±2^31.5, ±2^32, `i64::MAX`, `i64::MIN`
/// and their neighbours), in each macro mode: a mode changes speed, never a value.
#[test]
fn the_overflow_macros_answer_as_checked_arithmetic_in_every_mode() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let mut edges: Vec<i64> = vec![0, 1, 2, 3, 3_037_000_499, 3_037_000_500, 4_294_967_296];
    for e in edges.clone() {
        edges.push(e.wrapping_neg());
        edges.push(e + 1);
        edges.push(-(e + 1));
    }
    edges.extend([
        i64::MAX,
        i64::MAX - 1,
        i64::MIN,
        i64::MIN + 1,
        i64::MAX / 2,
        i64::MIN / 2,
    ]);
    edges.sort_unstable();
    edges.dedup();
    let list: Vec<String> = edges
        .iter()
        .map(|e| {
            if *e == i64::MIN {
                "INT64_MIN".to_string()
            } else {
                format!("INT64_C({e})")
            }
        })
        .collect();
    let mut c = String::from(include_str!("../src/c/loft_os.h"));
    c.push_str(include_str!("../src/c/loft_width.h"));
    c.push_str(include_str!("../src/c/loft_cc.h"));
    c.push_str(include_str!("../src/c/loft_cx.h"));
    let _ = write!(
        c,
        "\nstatic const int64_t edges[] = {{ {} }};\nint main(void) {{\n    size_t n = sizeof edges / sizeof edges[0];\n    for (size_t i = 0; i < n; i++) for (size_t j = 0; j < n; j++) {{\n        int64_t a = edges[i], b = edges[j], r;\n        int o = LOFT_ADD_OVF(a, b, &r); printf(\"%d %lld \", o, o ? 0LL : (long long) r);\n        o = LOFT_SUB_OVF(a, b, &r); printf(\"%d %lld \", o, o ? 0LL : (long long) r);\n        o = LOFT_MUL_OVF(a, b, &r); printf(\"%d %lld\\n\", o, o ? 0LL : (long long) r);\n    }}\n    return 0;\n}}\n",
        list.join(", ")
    );
    let mut want = String::new();
    for a in &edges {
        for b in &edges {
            for r in [a.checked_add(*b), a.checked_sub(*b), a.checked_mul(*b)] {
                match r {
                    Some(v) => {
                        let _ = write!(want, "0 {v} ");
                    }
                    None => want.push_str("1 0 "),
                }
            }
            want.pop();
            want.push('\n');
        }
    }
    let dir = scratch("ovf");
    let src = dir.join("ovf.c");
    fa::write(&src, &c).expect("write C");
    for (mode, flags) in [
        ("strict", &["-DLOFT_STRICT", "-pedantic", "-Werror"][..]),
        ("default", &[][..]),
        ("verify", &["-DLOFT_VERIFY"][..]),
    ] {
        let exe = dir.join(format!("ovf-{mode}"));
        let cc = loft::platform::process::harness_command("cc")
            .args(["-std=c11", "-O2"])
            .args(flags)
            .arg(&src)
            .arg("-o")
            .arg(&exe)
            .output()
            .expect("run cc");
        assert!(
            cc.status.success(),
            "{mode}: cc rejected the overflow macros:\n{}",
            String::from_utf8_lossy(&cc.stderr)
        );
        let out = loft::platform::process::harness_command(&exe)
            .output()
            .expect("run the overflow program");
        // The program is the macros under a bare `printf` main, not loft's runtime, so a
        // Windows stdout writes `\r\n`; what is compared is the arithmetic.
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
            want,
            "{mode}: the overflow macros disagree with checked arithmetic"
        );
    }
}

/// The keyed collections as C (`src/c/loft_keyed.h`): a hash keeps the latest record per key and
/// walks in key order; a descending sorted range runs in the declared order and stops at an
/// inclusive bound; an index walks a range reversed; a linked group files every record in each
/// member, and a key collision in the hash leaves the vector member holding both.  Each value is
/// computed by hand, and the interpreter and the C must both answer it.
#[test]
fn keyed_collections_written_as_c_answer_the_hand_computed_values() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let src = r#"
struct P { k: integer, v: text }
struct F { k: integer, t: text }
struct G { es: vector<F>, byk: hash<F[k]> }
fn main() {
  h: hash<P[v]> = [P { k: 1, v: "b" }, P { k: 2, v: "a" }, P { k: 3, v: "b" }];
  t = "";
  for p in h { t += "{p.v}{p.k},"; }
  println("{len(h)} {t}");
  s: sorted<P[-k]> = [P { k: 1, v: "x" }, P { k: 5, v: "y" }, P { k: 3, v: "z" }];
  u = "";
  for p in s[4..=1] { u += "{p.k},"; }
  println(u);
  ix: index<P[k]> = [P { k: 10, v: "p" }, P { k: 20, v: "q" }, P { k: 30, v: "r" }];
  w = "";
  for p in rev(ix[15..]) { w += "{p.v},"; }
  println("{w} {ix[20].v}");
  g = G {};
  g.es += [F { k: 1, t: "a" }, F { k: 2, t: "b" }, F { k: 1, t: "c" }];
  println("{len(g.es)} {len(g.byk)} {g.byk[1].t}");
}
"#;
    // h: "b" twice, the later (k 3) wins; key order a, b.  s walks 5, 3, 1 (descending): from 4
    // (the first key at or past it is 3) to 1 inclusive.  ix from 15: 20, 30, reversed.  The
    // group: the vector member keeps all three records, the hash member one per key, k 1 the
    // later "c".
    let want = "2 a2,b3,\n3,1,\nr,q, q\n3 2 c\n";
    let dir = scratch("keyed");
    let file = dir.join("keyed.loft");
    fa::write(&file, src).expect("write program");
    let loft = env!("CARGO_BIN_EXE_loft");
    let interp = loft::platform::process::harness_command(loft)
        .arg("--interpret")
        .arg(&file)
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&interp.stdout),
        want,
        "the interpreter"
    );
    let c = dir.join("keyed.c");
    let emit = loft::platform::process::harness_command(loft)
        .arg("--emit-c")
        .arg(&c)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emit.status.success(),
        "the keyed program is carried: {}",
        String::from_utf8_lossy(&emit.stderr)
    );
    let exe = dir.join("keyed");
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-O1", "-DLOFT_STRICT", "-pedantic", "-Werror"])
        .arg(&c)
        .arg("-o")
        .arg(&exe)
        .arg("-lm")
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "cc rejected the keyed C:\n{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let out = loft::platform::process::harness_command(&exe)
        .output()
        .expect("run the keyed C program");
    assert_eq!(String::from_utf8_lossy(&out.stdout), want, "the C program");
}

/// Files as C (`src/c/loft_io.h`): a record, a sized integer and a text written in their binary
/// form and read back in order through a second handle, a text file written and read as lines,
/// and a deleted path no longer existing.  Each value is computed by hand; the C is built twice
/// — against POSIX and, with `-DLOFT_NO_POSIX`, against ISO C99 alone — and both must answer it.
#[test]
fn files_written_as_c_answer_the_hand_computed_values() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let src = r#"
struct P { x: integer, y: i32 }
fn main() {
  f = file("c_emit_files.bin");
  f#format = LittleEndian;
  f += P { x: 5, y: -6 };
  f += (513 as u16);
  f += "hi";
  g = file("c_emit_files.bin");
  g#format = LittleEndian;
  q = g#read as P;
  u = g#read as u16;
  t = g#read(2) as text;
  println("{q.x} {q.y} {u} {t} {g.size}");
  h = file("c_emit_files.txt");
  h.write("a\nb\n");
  println("{file(\"c_emit_files.txt\").lines()}");
  delete("c_emit_files.bin");
  delete("c_emit_files.txt");
  println("{exists(\"c_emit_files.bin\")}");
}
"#;
    // The record is 8 + 4 bytes, the u16 2, the text 2: 16 bytes, which `file()` reports.
    let want = "5 -6 513 hi 16\n[\"a\",\"b\"]\nfalse\n";
    let loft = env!("CARGO_BIN_EXE_loft");
    for (mode, flags) in [
        ("posix", &["-DLOFT_STRICT"][..]),
        ("iso", &["-DLOFT_STRICT", "-DLOFT_NO_POSIX"][..]),
    ] {
        let dir = scratch(&format!("files-{mode}"));
        let file = dir.join("files.loft");
        fa::write(&file, src).expect("write program");
        if mode == "posix" {
            let interp = loft::platform::process::harness_command(loft)
                .arg("--interpret")
                .arg(&file)
                .output()
                .expect("run loft");
            assert_eq!(
                String::from_utf8_lossy(&interp.stdout),
                want,
                "the interpreter"
            );
        }
        let c = dir.join("files.c");
        let emit = loft::platform::process::harness_command(loft)
            .arg("--emit-c")
            .arg(&c)
            .arg(&file)
            .output()
            .expect("run loft --emit-c");
        assert!(
            emit.status.success(),
            "the file program is carried: {}",
            String::from_utf8_lossy(&emit.stderr)
        );
        let exe = dir.join("files");
        let cc = loft::platform::process::harness_command("cc")
            .args(["-std=c11", "-O1", "-pedantic", "-Werror"])
            .args(flags)
            .arg(&c)
            .arg("-o")
            .arg(&exe)
            .arg("-lm")
            .output()
            .expect("run cc");
        assert!(
            cc.status.success(),
            "{mode}: cc rejected the file C:\n{}",
            String::from_utf8_lossy(&cc.stderr)
        );
        let out = loft::platform::process::harness_command(&exe)
            .current_dir(&dir)
            .output()
            .expect("run the file C program");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            want,
            "{mode}: the C program"
        );
    }
}

/// Every hash table draws its own unpredictable seed (the hash-DoS defence), from keys the
/// program reads from `/dev/urandom` ONCE at start-up: making 500 tables opens it at most once.
/// Read per table it cost an open, an fstat, a read and a close each — a third of gridmesh's
/// `collect_dirty_inputs` was kernel time.  `fopen` is routed through a counter compiled apart.
/// Hand-computed: each call holds four entries and reads `v = 3` back, `3 + 4` per call, 3500.
#[test]
fn a_program_reads_its_hash_seed_entropy_once() {
    // approved exemption: the count is of `/dev/urandom` opens, a file Windows does not have — its keys come from the clock and an address, with no file to open; Windows substitute: c_emit's other hash tests and the nightly MSVC / MinGW sweeps run every hash on Windows
    if !have_cc() || !cfg!(unix) {
        return;
    }
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("seed-once");
    let file = dir.join("h.loft");
    fa::write(
        &file,
        "struct E { k: integer, v: integer }\n\
         fn one(i: integer) -> integer {\n  h: hash<E[k]> = [];\n  \
         for j in 0..4 { h += [E { k: i * 10 + j, v: j }]; }\n  e = h[i * 10 + 3];\n  \
         if e { e.v + len(h) } else { -1 }\n}\n\
         fn main() {\n  t = 0;\n  for i in 0..500 { t += one(i); }\n  println(\"{t}\");\n}\n",
    )
    .expect("write program");
    let counter = dir.join("count.c");
    fa::write(
        &counter,
        "#include <stdio.h>\n#include <stdlib.h>\n#include <string.h>\n\
         static int n;\nstatic void report(void) { fprintf(stderr, \"urandom opens %d\\n\", n); }\n\
         FILE *loft_test_fopen(const char *p, const char *m) {\n    static int armed;\n    \
         if (!armed) { armed = 1; atexit(report); }\n    \
         if (strcmp(p, \"/dev/urandom\") == 0) n++;\n    return fopen(p, m);\n}\n\
         /* `-Dfopen=` renames stdio's declaration too, and Apple's carries an assembler\n\
            label, so the program calls `loft_test_fopen$DARWIN_EXTSN`: answer under it. */\n\
         #if defined(__APPLE__)\n\
         FILE *loft_test_fopen_darwin(const char *p, const char *m) __asm(\"_loft_test_fopen$DARWIN_EXTSN\");\n\
         FILE *loft_test_fopen_darwin(const char *p, const char *m) { return loft_test_fopen(p, m); }\n\
         #endif\n",
    )
    .expect("write counter");
    let c = dir.join("h.c");
    let emit = loft::platform::process::harness_command(loft)
        .arg("--emit-c")
        .arg(&c)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emit.status.success(),
        "{}",
        String::from_utf8_lossy(&emit.stderr)
    );
    let obj = dir.join("count.o");
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-O1", "-c", "-o"])
        .arg(&obj)
        .arg(&counter)
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let exe = dir.join("h");
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-O1", "-Dfopen=loft_test_fopen"])
        .arg(&c)
        .args(unit_links(&c))
        .arg(&obj)
        .arg("-o")
        .arg(&exe)
        .args(["-lm", "-ldl", "-pthread"])
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let out = loft::platform::process::harness_command(&exe)
        .output()
        .expect("run the C program");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "3500\n");
    let err = String::from_utf8_lossy(&out.stderr);
    let opens: u32 = err
        .lines()
        .find_map(|l| l.strip_prefix("urandom opens "))
        .and_then(|n| n.trim().parse().ok())
        .unwrap_or_else(|| panic!("no count reported:\n{err}"));
    assert!(
        opens <= 1,
        "a program of 500 hash tables opened /dev/urandom {opens} times"
    );
}

/// A `main` that takes `vector<text>` gets the program's arguments, as the interpreter's does:
/// "alpha" and "b c" are two arguments of 5 + 3 characters, the last "b c"; with none the
/// vector is empty and its last element null.  Hand-computed; the interpreter answers the same.
#[test]
fn a_main_taking_texts_gets_the_programs_arguments() {
    if !have_cc() {
        return;
    }
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("main-args");
    let file = dir.join("m.loft");
    fa::write(
        &file,
        "fn main(args: vector<text>) {\n  n = 0;\n  for a in args { n += len(a); }\n  \
         println(\"{len(args)} {n} {args[len(args) - 1]}\");\n}\n",
    )
    .expect("write program");
    let c = dir.join("m.c");
    let emit = loft::platform::process::harness_command(loft)
        .arg("--emit-c")
        .arg(&c)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emit.status.success(),
        "a main with arguments is carried: {}",
        String::from_utf8_lossy(&emit.stderr)
    );
    let exe = dir.join("m");
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-O1", "-pedantic", "-Werror"])
        .arg(&c)
        .args(unit_links(&c))
        .arg("-o")
        .arg(&exe)
        .arg("-lm")
        // The host's thread and loader libraries, as the driver names them: none on Windows,
        // whose C runtime carries both (MinGW has no `-ldl`).
        .args(loft::platform::c_thread_link_args())
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "cc rejected the C:\n{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    for (args, want) in [
        (&["alpha", "b c"][..], "2 8 b c\n"),
        (&[][..], "0 0 null\n"),
    ] {
        let out = loft::platform::process::harness_command(&exe)
            .args(args)
            .output()
            .expect("run the C program");
        assert_eq!(String::from_utf8_lossy(&out.stdout), want, "{args:?}");
    }
}

/// Generators as C (`src/c/body/generator.rs`): a generator of texts over a text parameter ended
/// early by `break`, one of integers through nested loops with a `continue`, and one stepped by
/// hand and abandoned before its end.  Each value is computed by hand; the interpreter and the C
/// must both answer it, and the C must stay clean under AddressSanitizer where `cc` offers it.
#[test]
fn generators_written_as_c_answer_the_hand_computed_values() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let src = r#"
fn words(prefix: text, n: integer) -> iterator<text> {
  for i in 0..n {
    if i == 3 { break; }
    yield "{prefix}-{i}";
  }
}
fn grid(w: integer, h: integer) -> iterator<integer> {
  for y in 0..h { for x in 0..w { if x == y { continue; } yield y * 10 + x; } }
}
fn main() {
  t = "";
  for w in words("ab", 9) { t += w + ","; }
  println(t);
  s = 0;
  for v in grid(3, 3) { s += v; }
  println("{s}");
  it = words("x", 5);
  a = it#next;
  b = it#next;
  println("{a} {b}");
}
"#;
    // words stops at i == 3; grid skips the diagonal: 1+2+10+12+20+21 = 66; `it` is left after
    // two values, its frame released at the end of `main`.
    let want = "ab-0,ab-1,ab-2,\n66\nx-0 x-1\n";
    let dir = scratch("generators");
    let file = dir.join("generators.loft");
    fa::write(&file, src).expect("write program");
    let loft = env!("CARGO_BIN_EXE_loft");
    let interp = loft::platform::process::harness_command(loft)
        .arg("--interpret")
        .arg(&file)
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&interp.stdout),
        want,
        "the interpreter"
    );
    let c = dir.join("generators.c");
    let emit = loft::platform::process::harness_command(loft)
        .arg("--emit-c")
        .arg(&c)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emit.status.success(),
        "the generators are carried: {}",
        String::from_utf8_lossy(&emit.stderr)
    );
    let exe = dir.join("generators");
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-O1", "-DLOFT_STRICT", "-pedantic", "-Werror"])
        .arg(&c)
        .arg("-o")
        .arg(&exe)
        .arg("-lm")
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "cc rejected the generator C:\n{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let out = loft::platform::process::harness_command(&exe)
        .output()
        .expect("run the generator C program");
    assert_eq!(String::from_utf8_lossy(&out.stdout), want, "the C program");
}

/// `@FR-R-RetAdopt` as C: a vector-returning function whose result local is delivered through
/// the hidden return buffer builds IN that buffer — the bind is the buffer, the witness store is
/// never minted, and the exit's clear-and-append copy emits nothing.  Four shapes adopt here:
/// the stdlib `split` (texts), a typed literal build (`vfill`), a struct build over a parameter
/// (`twice`, also nested in itself) and a recursion that walks its own call's result (`rec`);
/// the destinations are a fresh local, a record FIELD (a placed buffer), an inline argument and
/// a buffer reused by every round of a loop.  Each value is computed by hand, and the census
/// counts the live records after 10 and after 1010 rounds: an adopted bind that minted or kept
/// what the caller's buffer held would grow it.  `LOFT_NO_RETBUF_ADOPT=1` keeps the copies and
/// must answer the same — the falsifier of the structural count.
#[test]
fn a_returned_vector_builds_in_the_callers_buffer() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let src = r#"
struct P { x: integer, y: integer }
struct Holder { name: text, items: vector<text>, pts: vector<P> }
fn vfill(n: integer) -> vector<text> {
  result: vector<text> = [];
  result += ["aa"];
  result += ["b{n}"];
  result
}
fn twice(v: vector<P>) -> vector<P> {
  out: vector<P> = [];
  for e in v {
    out += [P { x: e.x, y: e.y }];
    out += [P { x: e.x + 1000, y: e.y }];
  }
  out
}
fn rec(n: integer) -> vector<integer> {
  res = [];
  if n > 0 {
    for v in rec(n - 1) { res += [v + 100]; }
    res += [n];
  }
  res
}
fn census() -> integer {
  ct = store_memory();
  ci = ct.find("records ");
  if !ci { return -1 }
  cj = ci + 8;
  cn = 0;
  while cj < len(ct) && ct[cj] >= '0' && ct[cj] <= '9' {
    cn = cn * 10 + (ct[cj] as integer - '0' as integer);
    cj += 1;
  }
  cn
}
fn rounds(n: integer) -> integer {
  keep = "";
  ps: vector<P> = [P { x: 7, y: 8 }];
  for k in 0..n {
    v = "a,b,{k}".split(',');
    keep = v[2];
    ps = twice([P { x: k, y: 1 }]);
  }
  len(keep) + len(ps)
}
fn main() {
  parts = "a,bb,,ccc".split(',');
  println("{parts} {len("x,".split(','))} {len("".split(','))}");
  h = Holder { name: "h", items: [], pts: [] };
  h.items = vfill(3);
  println("{h.items}");
  h.items = "p;q".split(';');
  h.pts = twice([P { x: 1, y: 2 }, P { x: 3, y: 4 }]);
  println("{h.items} {len(h.pts)} {h.pts[1].x} {h.pts[3].y}");
  t = 0;
  s = "x";
  for k in 0..50 {
    v = s.split(',');
    t += len(v);
    s += ",y{k % 3}";
  }
  rounds(10);
  c10 = census();
  rounds(1000);
  println("census {census() - c10}");
  println("{t} {rec(4)} {twice(twice([P { x: 5, y: 6 }]))[3].x}");
}
"#;
    // "x,".split(',') ends a part at the separator and keeps the empty tail: 2 parts; "" has
    // none.  Round k of the loop splits k + 1 parts: 1 + 2 + … + 50 = 1275.  rec(n) is
    // rec(n - 1) each + 100, then n: [1], [101, 2], [201, 102, 3], [301, 202, 103, 4].
    // twice([5]) = [5, 1005]; twice of that = [5, 1005, 1005, 2005].
    let want = "[\"a\",\"bb\",\"\",\"ccc\"] 2 0\n[\"aa\",\"b3\"]\n[\"p\",\"q\"] 4 1001 4\n\
                census 0\n1275 [301,202,103,4] 2005\n";
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("ret-adopt");
    let file = dir.join("adopt.loft");
    fa::write(&file, src).expect("write program");
    let interp = loft::platform::process::harness_command(loft)
        .arg("--interpret")
        .arg(&file)
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&interp.stdout),
        want,
        "the interpreter"
    );
    // The adopted bind: a caller that offered no buffer gets one, an offered one is emptied.
    let bind = "___retbuf.rec == 0) {";
    for (mode, off, binds) in [("adopted", "0", 4), ("copied", "1", 0)] {
        let c = dir.join(format!("{mode}.c"));
        let emit = loft::platform::process::harness_command(loft)
            .env("LOFT_NO_RETBUF_ADOPT", off)
            .arg("--emit-c")
            .arg(&c)
            .arg(&file)
            .output()
            .expect("run loft --emit-c");
        assert!(
            emit.status.success(),
            "{mode}: the program is carried: {}",
            String::from_utf8_lossy(&emit.stderr)
        );
        let text = fa::read_to_string(&c).expect("read the C");
        // Counted per FUNCTION: a `__rg` twin (`@FR-R-RangedCall`) of an adopting function
        // adopts as its base does, and is the same function.
        assert_eq!(
            functions_containing(&text, bind).len(),
            binds,
            "{mode}: split, vfill, twice and rec each adopt their buffer"
        );
        let exe = dir.join(mode);
        let cc = loft::platform::process::harness_command("cc")
            .args(["-std=c11", "-O1", "-DLOFT_STRICT", "-pedantic", "-Werror"])
            .arg(&c)
            .arg("-o")
            .arg(&exe)
            .arg("-lm")
            .output()
            .expect("run cc");
        assert!(
            cc.status.success(),
            "{mode}: cc rejected the C:\n{}",
            String::from_utf8_lossy(&cc.stderr)
        );
        let out = loft::platform::process::harness_command(&exe)
            .output()
            .expect("run the C program");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            want,
            "{mode}: the C program"
        );
    }
}

/// `@FR-F-Render`'s shortest form written without `printf` where the digits allow it: a float of
/// at most 15 significant digits (6 for a single) and magnitude in [1e-6, 1e15) is the integer
/// nearest |v| * 10^k for the least k that reads back (`loft_push_shortest_fast`); every other
/// float takes the `%.*e` search.  The spot values are Rust's `{}` by hand — across the fast
/// range, past its edges (17 digits, 1e21, 1e-7, the zeros) — and `bulk` prints 160 280 floats
/// and singles the C must render byte for byte as the interpreter does.
#[test]
fn a_float_prints_its_shortest_form_with_or_without_printf() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let src = r#"fn bulk() {
  out = "";
  st = 12345;
  for i in 0..20000 {
    st = (st * 1103515245 + 12345) & 2147483647;
    a = i as float * 0.1;
    b = i as float / 3.0;
    c = 1.0 / (i + 1) as float;
    d = st as float * 0.00001;
    e = (st % 100000) as float / 1000.0 - 50.0;
    f = (st % 1000) as float * 1000000000.0;
    g = (i as float * 0.37) as single;
    h = (st % 10000) as single / 100.0f;
    out += "{a} {b} {c} {d} {e} {f} {g} {h}\n";
    if i % 2000 == 1999 { print(out); out = ""; }
  }
  for k in 0..40 {
    p = 1.0;
    for j in 0..k { p = p * 10.0; }
    print("{p} {1.0 / p} {p * 1.5} {p + 0.5} {0.1 + 0.2} {123456789012345.0} {999999999999999.9}\n");
  }
}

fn main() {
  println("{0.1 + 0.2} {1.0 / 3.0} {2.5} {100.0} {0.000001} {0.0000001} {123456789012345.0}");
  println("{1500000000000000.0} {0.37f} {1234.56} {-0.25} {1000000000000000000000.0} {-0.0} {0.0}");
  bulk();
}
"#;
    let spots = "0.30000000000000004 0.3333333333333333 2.5 100 0.000001 0.0000001 123456789012345\n\
                 1500000000000000 0.37 1234.56 -0.25 1000000000000000000000 -0 0\n";
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("shortest-float");
    let file = dir.join("ff.loft");
    fa::write(&file, src).expect("write program");
    let interp = loft::platform::process::harness_command(loft)
        .arg("--interpret")
        .arg(&file)
        .output()
        .expect("run loft");
    let want = String::from_utf8_lossy(&interp.stdout).to_string();
    assert!(want.starts_with(spots), "the interpreter's spot values");
    assert_eq!(want.lines().count(), 20042, "the interpreter's lines");
    let c = dir.join("ff.c");
    let _ = fa::remove_file(&c);
    let emit = loft::platform::process::harness_command(loft)
        .arg("--emit-c")
        .arg(&c)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emit.status.success(),
        "{}",
        String::from_utf8_lossy(&emit.stderr)
    );
    let exe = dir.join("ff");
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-O1", "-DLOFT_STRICT", "-pedantic", "-Werror"])
        .arg(&c)
        .arg("-o")
        .arg(&exe)
        .arg("-lm")
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let out = loft::platform::process::harness_command(&exe)
        .output()
        .expect("run the C program");
    let got = String::from_utf8_lossy(&out.stdout);
    assert!(
        got.starts_with(spots),
        "the C's spot values: {}",
        &got[..got.len().min(300)]
    );
    let first = got.lines().zip(want.lines()).position(|(g, w)| g != w);
    assert_eq!(first, None, "the first line the C renders otherwise");
    assert_eq!(got.lines().count(), want.lines().count(), "the C's lines");
}

/// `@FR-R-TypedKeyed` in the C: a hash looked up by one integer key, by two integer keys or by
/// one text key takes its typed entry, which compares the key in place.  A bucket's 32-bit tag
/// filters almost every other key first, so the comparison decides only on a TAG COLLISION —
/// these keys collide under `LOFT_HASH_SEED=12345` (found offline from the same SipHash-1-3):
/// `k0016413` and `k0039727`, 31541 and 69084, (612, 23) and (48, 51).  Each table holds the first
/// and is asked for both: the first is found, the second is not.  Values by hand.
#[test]
fn a_typed_hash_lookup_compares_the_key_on_a_tag_collision() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let src = r#"
struct W { word: text, count: integer }
struct I { id: integer, v: integer }
struct P { q: integer, r: integer, v: integer }
struct Db { words: hash<W[word]>, ids: hash<I[id]>, pairs: hash<P[q, r]> }
fn main() {
  db = Db { words: [], ids: [], pairs: [] };
  db.words += [W { word: "k0016413", count: 7 }];
  db.ids += [I { id: 31541, v: 8 }];
  db.pairs += [P { q: 612, r: 23, v: 9 }];
  println("{db.words["k0016413"]?.count} {db.words["k0039727"] == null}");
  println("{db.ids[31541]?.v} {db.ids[69084] == null}");
  println("{db.pairs[612, 23]?.v} {db.pairs[48, 51] == null}");
}
"#;
    let want = "7 true\n8 true\n9 true\n";
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("typed-keyed");
    let file = dir.join("tk.loft");
    fa::write(&file, src).expect("write program");
    let interp = loft::platform::process::harness_command(loft)
        .env("LOFT_HASH_SEED", "12345")
        .arg("--interpret")
        .arg(&file)
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&interp.stdout),
        want,
        "the interpreter"
    );
    let c = dir.join("tk.c");
    let _ = fa::remove_file(&c);
    let emit = loft::platform::process::harness_command(loft)
        .arg("--emit-c")
        .arg(&c)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emit.status.success(),
        "{}",
        String::from_utf8_lossy(&emit.stderr)
    );
    let text = fa::read_to_string(&c).expect("read the C");
    for entry in ["loft_h_find_text(", "loft_h_find_i64(", "loft_h_find_ints("] {
        assert!(
            text.lines()
                .any(|l| l.contains(entry) && !l.starts_with("static")),
            "the typed entry {entry} is called"
        );
    }
    for (kind, flags) in [
        ("strict", &["-DLOFT_STRICT", "-pedantic", "-Werror"][..]),
        ("verify", &["-DLOFT_VERIFY", "-w"][..]),
    ] {
        let exe = dir.join(format!("tk-{kind}"));
        let cc = loft::platform::process::harness_command("cc")
            .args(["-std=c11", "-O1"])
            .args(flags)
            .arg(&c)
            .arg("-o")
            .arg(&exe)
            .arg("-lm")
            .output()
            .expect("run cc");
        assert!(
            cc.status.success(),
            "{kind}: {}",
            String::from_utf8_lossy(&cc.stderr)
        );
        let out = loft::platform::process::harness_command(&exe)
            .env("LOFT_HASH_SEED", "12345")
            .output()
            .expect("run the C program");
        assert_eq!(String::from_utf8_lossy(&out.stdout), want, "{kind}");
    }
}

/// `@FR-R-ValueRecord` in the C, from native's plan: `mk` returns its `P` as a struct and takes
/// no buffer, its value local is read field by field and handed to a tuple parameter, and
/// copied into a vector slot it is materialised field by field; `pick` returns a `Q?` whose
/// null exit is the absent struct and whose presence word the `!= null` test reads; and a
/// build that writes its fields out of order runs them in the order the program wrote them.
/// Each value is computed by hand; `LOFT_NO_VALUE_RECORD=1` keeps the record form and answers
/// the same.
#[test]
fn a_record_result_travels_as_a_struct_in_the_c() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let src = r#"struct P { x: integer, y: float }
struct Q { a: integer, b: integer }
struct Ord3 { f: integer, n: integer, ok: boolean }
fn mk(i: integer) -> P { P { x: i * 3, y: i as float * 0.5 } }
fn pick(i: integer) -> Q? { if i % 2 == 0 { Q { a: i, b: i + 1 } } else { null } }
fn sum_p(p: P) -> float { p.x as float + p.y }
fn tick(n: integer, log: &vector<integer>) -> integer { log += [n]; n }
fn ord(log: &vector<integer>) -> Ord3 { Ord3 { ok: tick(1, log) > 0, f: tick(2, log), n: tick(3, log) } }
fn main() {
  t = 0.0;
  c = 0;
  for i in 0..10 {
    p = mk(i);
    t += sum_p(p);
    q = pick(i);
    if q != null { c += q.a + q.b; }
  }
  v: vector<P> = [];
  for i in 0..4 { v += [mk(i)]; }
  sx = 0;
  sy = 0.0;
  for e in v { sx += e.x; sy += e.y; }
  log: vector<integer> = [];
  o = ord(log);
  println("{t} {c} {sx} {sy} {o.f} {o.n} {o.ok} {log}");
}
"#;
    // t: sum_p(mk(i)) = 3i + 0.5i over 0..10 = 3.5 * 45.  c: (i) + (i + 1) over the even i, 45.
    // v: x 0 3 6 9, y 0 0.5 1 1.5.  ord: the fields read in the order written, 1 2 3.
    let want = "157.5 45 18 3 2 3 true [1,2,3]\n";
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("value-record");
    let file = dir.join("vr.loft");
    fa::write(&file, src).expect("write program");
    let interp = loft::platform::process::harness_command(loft)
        .arg("--interpret")
        .arg(&file)
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&interp.stdout),
        want,
        "the interpreter"
    );
    let asan = {
        let probe = dir.join("probe.c");
        fa::write(&probe, "int main(void) { return 0; }\n").expect("write probe");
        loft::platform::process::harness_command("cc")
            .args(["-fsanitize=address", "-o"])
            .arg(dir.join("probe"))
            .arg(&probe)
            .output()
            .is_ok_and(|o| o.status.success())
    };
    for (mode, off, structs) in [("value", "0", true), ("record", "1", false)] {
        let c = dir.join(format!("{mode}.c"));
        let _ = fa::remove_file(&c);
        let emit = loft::platform::process::harness_command(loft)
            .env("LOFT_NO_VALUE_RECORD", off)
            .arg("--emit-c")
            .arg(&c)
            .arg(&file)
            .output()
            .expect("run loft --emit-c");
        assert!(
            emit.status.success(),
            "{mode}: {}",
            String::from_utf8_lossy(&emit.stderr)
        );
        let text = fa::read_to_string(&c).expect("read the C");
        for f in ["n_mk__fr(", "n_pick__fr("] {
            let sig = text
                .lines()
                .find(|l| {
                    (l.starts_with("static ") || l.starts_with("LOFT_HOT_INLINE ")) && l.contains(f)
                })
                .unwrap_or_default();
            // `static inline` where the function is small, and its body `LOFT_HOT_INLINE`
            // (`@FR-R-Inline`): the return type is what this asks.
            let sig = sig.replacen("static inline ", "static ", 1).replacen(
                "LOFT_HOT_INLINE ",
                "static ",
                1,
            );
            assert_eq!(sig.starts_with("static loft_tup"), structs, "{mode}: {sig}");
        }
        let mut kinds: Vec<(&str, Vec<&str>)> = vec![
            ("strict", vec!["-DLOFT_STRICT", "-pedantic", "-Werror"]),
            ("verify", vec!["-DLOFT_VERIFY", "-w"]),
        ];
        if asan {
            kinds.push((
                "asan",
                vec![
                    "-g",
                    "-fsanitize=address,undefined",
                    "-fno-sanitize-recover=all",
                    "-w",
                ],
            ));
        }
        for (kind, flags) in kinds {
            let exe = dir.join(format!("{mode}-{kind}"));
            let cc = loft::platform::process::harness_command("cc")
                .args(["-std=c11", "-O1"])
                .args(&flags)
                .arg(&c)
                .arg("-o")
                .arg(&exe)
                .arg("-lm")
                .output()
                .expect("run cc");
            assert!(
                cc.status.success(),
                "{mode} {kind}: {}",
                String::from_utf8_lossy(&cc.stderr)
            );
            let out = loft::platform::process::harness_command(&exe)
                .output()
                .expect("run the C program");
            assert!(
                out.status.success(),
                "{mode} {kind}: exit {:?}\n{}",
                out.status.code(),
                String::from_utf8_lossy(&out.stderr)
            );
            assert_eq!(String::from_utf8_lossy(&out.stdout), want, "{mode} {kind}");
        }
    }
}

/// `@FR-N-Road` / `(R-ValueRecord)` — a record returned out of a discharged view, `return
/// v[i]?` inside a loop (moros's `map_get_hex`), travels as its struct.  The copy into the
/// return buffer stands in the present arm of the discharge (`if OpConvBoolFromRef(__ncc_N)
/// __ncc_N else …`), so its source is PROVEN present and takes no absence test; the test it
/// had answered `OpNullRefSentinel()` on a path that cannot run, a null leaf no non-nullable
/// layout admits, and the function fell back to a store minted per call (the bench's
/// `slope_path_with_undo` ran 2.7x slower in C ship).  The values are the same on either
/// road, so the guard is the emitted signature.
#[test]
fn a_record_returned_from_a_discharged_view_travels_as_a_struct() {
    let src = r#"struct Hex { h: integer, m: integer, i: integer, r: integer, n: integer, e: integer, s: integer }
struct Chunk { cx: integer, hexes: vector<Hex> }
struct Map { chunks: vector<Chunk> }
fn get_hex(m: Map, cx: integer, idx: integer) -> Hex {
  for c in m.chunks {
    if c.cx == cx && idx >= 0 && idx < len(c.hexes) { return c.hexes[idx]?; }
  }
  Hex {}
}
fn main() {
  m = Map { chunks: [Chunk { cx: 1, hexes: [Hex { h: 5, m: 0, i: 0, r: 0, n: 0, e: 0, s: 2 }] }] };
  a = get_hex(m, 1, 0);
  b = get_hex(m, 2, 0);
  println("{a.h} {a.s} {b.h}");
}
"#;
    // a: the one hex of chunk 1, h 5 and s 2; b: no chunk 2, the default hex, h 0.
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("value-record-discharge");
    let file = dir.join("vd.loft");
    fa::write(&file, src).expect("write program");
    let interp = loft::platform::process::harness_command(loft)
        .arg("--interpret")
        .arg(&file)
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&interp.stdout),
        "5 2 0\n",
        "the interpreter"
    );
    let c = dir.join("vd.c");
    let _ = fa::remove_file(&c);
    let emit = loft::platform::process::harness_command(loft)
        .arg("--emit-c")
        .arg(&c)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emit.status.success(),
        "{}",
        String::from_utf8_lossy(&emit.stderr)
    );
    let text = fa::read_to_string(&c).expect("read the C");
    let sig = text
        .lines()
        .find(|l| {
            (l.starts_with("static ") || l.starts_with("LOFT_HOT_INLINE "))
                && l.contains("n_get_hex(")
        })
        .unwrap_or_default()
        .replacen("static inline ", "static ", 1)
        .replacen("LOFT_HOT_INLINE ", "static ", 1);
    assert!(
        sig.starts_with("static loft_tup"),
        "get_hex returns through a store: {sig}"
    );
}

/// `@FR-R-SplitTable`: a `parts = text.split(c)` read only by its length, its element reads
/// and a walk keeps its pieces as slices of a copy of the text (`loft_stab`) and never builds
/// the vector or mints its buffer.  The cells: separators at both ends and doubled, an empty
/// text and one with no separator, an index from the end and one past it, a two-byte
/// separator, a walk, a rebind in a loop (the table refilled), and the source rebound after
/// the split — the pieces are the old text's, which a borrowed table would have read after it
/// was freed (AddressSanitizer).  Each value is computed by hand; `LOFT_NO_SPLIT_TABLE=1`
/// builds the vectors and answers the same.
#[test]
fn a_split_read_by_index_keeps_its_pieces_as_a_table() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let src = r#"fn edges(src: text) -> text {
  parts = src.split(',');
  "{len(parts)}:{parts[0] ?? "N"}|{parts[1] ?? "N"}|{parts[len(parts) - 1] ?? "N"}|{parts[-1] ?? "N"}|{parts[99] ?? "N"}"
}
fn sizes(src: text) -> integer {
  parts = src.split('é');
  n = len(parts) * 1000;
  for i in 0..len(parts) { n += size(parts[i]?); }
  n
}
fn walked(src: text) -> text {
  parts = src.split(' ');
  out = "";
  for p in parts { out += "<{p}>"; }
  out
}
fn rebound(n: integer) -> integer {
  acc = 0;
  for k in 0..n {
    parts = "{k},{k * 2},x{k}".split(',');
    acc += len(parts) + size(parts[2]?) + size(parts[k % 3]?);
  }
  acc
}
fn changed() -> text {
  src = "a-bb-ccc";
  parts = src.split('-');
  src = "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz";
  "{len(parts)} {parts[1]?} {parts[2]?} {len(src)}"
}
fn main() {
  println(edges(",a,,b,"));
  println(edges(""));
  println(edges("solo"));
  println("{sizes("aébcéédé")}");
  println(walked("one two  three"));
  println("{rebound(12)}");
  println(changed());
}
"#;
    // edges: ",a,,b," is five pieces, "" none, "solo" one; [-1] the last, [99] none.
    // sizes: five pieces of "aébcéédé" split on 'é', 1 + 2 + 0 + 1 + 0 bytes.
    // rebound: per k, 3 pieces + size of "x{k}" + size of piece k % 3: 6 6 7 6 6 7 6 7 7 6 8 9.
    let want = "5:|a|||N\n0:N|N|N|N|N\n1:solo|N|solo|solo|N\n5004\n<one><two><><three>\n81\n\
                3 bb ccc 50\n";
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("split-table");
    let file = dir.join("table.loft");
    fa::write(&file, src).expect("write program");
    let interp = loft::platform::process::harness_command(loft)
        .arg("--interpret")
        .arg(&file)
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&interp.stdout),
        want,
        "the interpreter"
    );
    let asan = {
        let probe = dir.join("probe.c");
        fa::write(&probe, "int main(void) { return 0; }\n").expect("write probe");
        loft::platform::process::harness_command("cc")
            .args(["-fsanitize=address", "-o"])
            .arg(dir.join("probe"))
            .arg(&probe)
            .output()
            .is_ok_and(|o| o.status.success())
    };
    for (mode, off, tables) in [("tables", "0", 5), ("vectors", "1", 0)] {
        let c = dir.join(format!("{mode}.c"));
        let emit = loft::platform::process::harness_command(loft)
            .env("LOFT_NO_SPLIT_TABLE", off)
            .arg("--emit-c")
            .arg(&c)
            .arg(&file)
            .output()
            .expect("run loft --emit-c");
        assert!(
            emit.status.success(),
            "{mode}: {}",
            String::from_utf8_lossy(&emit.stderr)
        );
        let text = fa::read_to_string(&c).expect("read the C");
        assert_eq!(
            text.lines()
                .filter(|l| l.contains("loft_stab_fill(cx, &st"))
                .count(),
            tables,
            "{mode}: the tables filled"
        );
        let mut kinds: Vec<(&str, Vec<&str>)> = vec![
            ("strict", vec!["-DLOFT_STRICT", "-pedantic", "-Werror"]),
            ("verify", vec!["-DLOFT_VERIFY", "-w"]),
        ];
        if asan {
            kinds.push((
                "asan",
                vec![
                    "-g",
                    "-fsanitize=address,undefined",
                    "-fno-sanitize-recover=all",
                    "-w",
                ],
            ));
        }
        for (kind, flags) in kinds {
            let exe = dir.join(format!("{mode}-{kind}"));
            let cc = loft::platform::process::harness_command("cc")
                .args(["-std=c11", "-O1"])
                .args(&flags)
                .arg(&c)
                .arg("-o")
                .arg(&exe)
                .arg("-lm")
                .output()
                .expect("run cc");
            assert!(
                cc.status.success(),
                "{mode} {kind}: {}",
                String::from_utf8_lossy(&cc.stderr)
            );
            let out = loft::platform::process::harness_command(&exe)
                .output()
                .expect("run the C program");
            assert!(
                out.status.success(),
                "{mode} {kind}: exit {:?}\n{}",
                out.status.code(),
                String::from_utf8_lossy(&out.stderr)
            );
            assert_eq!(String::from_utf8_lossy(&out.stdout), want, "{mode} {kind}");
        }
    }
}

/// `@FR-R-Header` under the loop verdict native asks (`hoist::hoistable`): a loop holds the
/// headers of the vectors its admitted callees index and calls their `__inv` twin with them
/// (`@FR-R-Inputs`); a loop that grows a store keeps another vector's record and length and
/// derives its base again at each access (`loft_vh_fresh`, `@FR-R-Base`); and a loop that
/// pushes into the return buffer while a callee reads a parameter's vector is written twice,
/// the copy holding the parameter's headers running when their store numbers differ
/// (`@FR-R-Alias`'s versioned clause).  `grow` pushes 3000 elements into the store the held
/// `t.a` lives in, so its buffer moves under the held record: a base kept there reads freed
/// memory (AddressSanitizer) and fails the header proof (`LOFT_VERIFY`).  Each value is
/// computed by hand; each switch writes the plain form and answers the same.
#[test]
fn a_loop_holds_its_callees_headers_and_rederives_a_base_under_growth() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let src = r#"
struct Two { a: vector<integer>, b: vector<integer> }
struct Sim { w: integer, v: vector<integer>, out: vector<integer> }
fn bump(src: vector<integer>, dst: &vector<integer>, i: integer) {
  if i < dst.len() { dst[i] = (dst[i] ?? 0) + (src[i] ?? 0) * 2; }
}
fn rounds(src: vector<integer>, dst: &vector<integer>) -> integer {
  acc = 0;
  for _r in 0..3 {
    for i in 0..len(src) { bump(src, dst, i); acc += dst[i] ?? 0; }
  }
  acc
}
fn grow(n: integer) -> integer {
  t = Two { a: [], b: [] };
  for k in 0..10 { t.a += [k + 1]; }
  for i in 0..n { t.b += [(t.a[i % len(t.a)] ?? 0) * 2 + len(t.a)]; }
  s = 0;
  for x in t.b { s += x; }
  s + len(t.b)
}
fn look(s: Sim, i: integer) -> integer {
  v = s.v;
  (v[i % s.w] ?? 0) * 3
}
fn build(s: Sim, n: integer) -> vector<integer> {
  pix: vector<integer> = [];
  for i in 0..n { pix += [look(s, i) + 1]; }
  pix
}
struct Pt { x: float, k: integer }
struct Pair { a: vector<Pt>, b: vector<Pt> }
fn mints(n: integer) -> text {
  m = Pair { a: [], b: [] };
  for i in 0..n {
    base = len(m.a);
    m.a += [Pt { x: i as float, k: base }];
    m.b += [Pt { x: 0.5, k: i * 2 }];
  }
  sa = 0;
  sx = 0.0;
  for p in m.a { sa += p.k; sx += p.x; }
  sb = 0;
  for p in m.b { sb += p.k; }
  "{len(m.a)} {len(m.b)} {sa} {sb} {sx}"
}
struct Cfg { k: integer, m: integer }
fn scal(c: Cfg, n: integer) -> integer {
  acc = 0;
  for i in 0..n {
    acc += c.k;
    if i % 3 == 0 { c.m += 1; }
    acc += c.m;
  }
  acc
}
fn main() {
  println("{scal(Cfg { k: 5, m: 0 }, 9)}");
  println(mints(1000));
  src: vector<integer> = [];
  dst: vector<integer> = [];
  for i in 0..8 { src += [i + 1]; dst += [1]; }
  println("{rounds(src, dst)} {dst}");
  println("{grow(3000)}");
  s = Sim { w: 5, v: [2, 4, 6, 8, 10], out: [] };
  p = build(s, 20);
  s.out = build(s, 7);
  println("{len(p)} {p[19]} {s.out}");
}
"#;
    // scal: c.k is read nine times (45) and held; c.m is written in the loop and read after
    // each write, 1 1 1 2 2 2 3 3 3 (18), so it is not held.
    // mints: two record vectors of one store minted in turn, each outgrowing its room many
    // times; a.k is the length read before each mint, 0..999 summing 499500 as a.x does, b.k
    // the doubled index, 999000.
    // rounds: after round r, dst[i] = 1 + 2r(i + 1); the reads sum 3·8 + 2·(1+2+3)·36 = 456.
    // grow: each pass of ten adds 2·55 + 10·10 = 210, 300 passes, plus 3000 elements.
    // build: v[i % 5]·3 + 1 cycles 7 13 19 25 31; p[19] is the fifth.
    let want = "63\n1000 1000 499500 999000 499500\n456 [7,13,19,25,31,37,43,49]\n66000\n\
                20 31 [7,13,19,25,31,7,13]\n";
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("loop-verdict");
    let file = dir.join("verdict.loft");
    fa::write(&file, src).expect("write program");
    let interp = loft::platform::process::harness_command(loft)
        .arg("--interpret")
        .arg(&file)
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&interp.stdout),
        want,
        "the interpreter"
    );
    let asan = {
        let probe = dir.join("probe.c");
        fa::write(&probe, "int main(void) { return 0; }\n").expect("write probe");
        loft::platform::process::harness_command("cc")
            .args(["-fsanitize=address", "-o"])
            .arg(dir.join("probe"))
            .arg(&probe)
            .output()
            .is_ok_and(|o| o.status.success())
    };
    // (mode, switch, __inv calls, lines reading a fresh base, versioned loops, `mints`' record
    // push headers, the scalar push headers elsewhere — `src`/`dst` in `main`, `t.b` in `grow`,
    // `pix` in `build` (`@FR-R-Push`) — and `scal`'s held scalars).  Under `LOFT_NO_SCALAR_HOIST` `look`'s twin keeps its plain call:
    // the twin takes `s.w` as a scalar input, `build` holds no scalar for it, and reads `s`
    // only through that call, so the parameter clause binds no address to read it through
    // either — rustc's call site makes the same choice (`@FR-R-Inputs`).
    // `s.out = build(s, 7)` is an append into a fresh vector, so it calls `build`'s APPEND
    // TWIN (`@FR-R-AppendTwin`), a second body of `build`: one more held call and versioned
    // loop wherever `build` has one.  Its `pix` is the caller's vector, written through the
    // caller's push window (the window clause), so the twin holds no push header of its own:
    // four scalar push headers, five under `LOFT_NO_APPEND_WINDOW` — plus one in `main` for the
    // literal `v: [2, 4, 6, 8, 10]`, a straight run written through one header
    // (`@FR-R-PushFill`'s header clause).
    for (mode, switch, twins, fresh, versioned, pushed, scalar_pushed, scalars) in [
        ("held", "", 3, 3, 2, 2, 5, 1),
        ("no-window", "LOFT_NO_APPEND_WINDOW", 3, 3, 2, 2, 6, 1),
        ("no-inputs", "LOFT_NO_CALLEE_INPUTS", 0, 3, 0, 2, 5, 1),
        ("no-version", "LOFT_NO_DISTINCT_VERSION", 1, 3, 0, 2, 5, 1),
        ("no-record-push", "LOFT_NO_RECORD_PUSH", 3, 3, 2, 0, 5, 1),
        ("no-scalar", "LOFT_NO_SCALAR_HOIST", 1, 3, 2, 2, 5, 0),
        ("unheld", "LOFT_NO_VECTOR_HOIST", 0, 0, 0, 0, 0, 0),
    ] {
        let c = dir.join(format!("{mode}.c"));
        let mut emit = loft::platform::process::harness_command(loft);
        if !switch.is_empty() {
            emit.env(switch, "1");
        }
        // These are counts of what each loop holds and hands on; `(R-Base)`'s split clause
        // writes a split loop's body twice, which would count it twice — read unsplit.
        emit.env("LOFT_NO_COUNTER_SPLIT", "1");
        let emit = emit
            .arg("--emit-c")
            .arg(&c)
            .arg(&file)
            .output()
            .expect("run loft --emit-c");
        assert!(
            emit.status.success(),
            "{mode}: {}",
            String::from_utf8_lossy(&emit.stderr)
        );
        let text = fa::read_to_string(&c).expect("read the C");
        // The written code: everything after the runtime's pragma region (whose close is the
        // last line naming `LOFT_LINT_RUNTIME_UNUSED`; the runtime has pragmas of its own).
        let body = &text[text.rfind("LOFT_LINT_RUNTIME_UNUSED").unwrap_or(0)..];
        let calls = body
            .lines()
            .filter(|l| l.contains("__inv(") && !l.trim_start().starts_with("static"))
            .count();
        assert_eq!(calls, twins, "{mode}: the calls handed held headers");
        assert_eq!(
            body.lines()
                .filter(|l| l.contains("loft_vh_fresh(cx, h"))
                .count(),
            fresh,
            "{mode}: the reads that derive their base again"
        );
        assert_eq!(
            body.matches("_pix.store_nr != ").count(),
            versioned,
            "{mode}: the loops written twice"
        );
        let headers = body
            .lines()
            .filter(|l| l.contains(" = loft_ph_of("))
            .count();
        let mints_fn = reached_body(body, "n_mints");
        let mints_headers = body
            .find(&format!("{mints_fn}("))
            .and_then(|_| definition_of(body, &mints_fn))
            .map_or(0, |at| {
                body[at..at + body[at..].find("\n}\n").unwrap_or(0)]
                    .lines()
                    .filter(|l| l.contains(" = loft_ph_of("))
                    .count()
            });
        assert_eq!(mints_headers, pushed, "{mode}: the record push headers");
        assert_eq!(
            headers - mints_headers,
            scalar_pushed,
            "{mode}: the scalar push headers"
        );
        let scal_fn = reached_body(body, "n_scal");
        let scal = body
            .find(&format!("{scal_fn}("))
            .and_then(|_| definition_of(body, &scal_fn))
            .map_or("", |at| {
                &body[at..at + body[at..].find("\n}\n").unwrap_or(0)]
            });
        assert_eq!(
            scal.lines()
                .filter(|l| {
                    let t = l.trim_start();
                    t.starts_with('s')
                        && t[1..]
                            .split(" = ")
                            .next()
                            .is_some_and(|n| n.parse::<u32>().is_ok())
                })
                .count(),
            scalars,
            "{mode}: scal's held scalars"
        );
        let mut kinds: Vec<(&str, Vec<&str>)> = vec![
            ("strict", vec!["-DLOFT_STRICT", "-pedantic", "-Werror"]),
            ("verify", vec!["-DLOFT_VERIFY", "-w"]),
        ];
        if asan && mode == "held" {
            kinds.push((
                "asan",
                vec![
                    "-g",
                    "-fsanitize=address,undefined",
                    "-fno-sanitize-recover=all",
                    "-w",
                ],
            ));
        }
        for (kind, flags) in kinds {
            let exe = dir.join(format!("{mode}-{kind}"));
            let cc = loft::platform::process::harness_command("cc")
                .args(["-std=c11", "-O1"])
                .args(&flags)
                .arg(&c)
                .arg("-o")
                .arg(&exe)
                .arg("-lm")
                .output()
                .expect("run cc");
            assert!(
                cc.status.success(),
                "{mode} {kind}: {}",
                String::from_utf8_lossy(&cc.stderr)
            );
            let out = loft::platform::process::harness_command(&exe)
                .env("ASAN_OPTIONS", "detect_leaks=0")
                .output()
                .expect("run the C program");
            assert!(
                out.status.success(),
                "{mode} {kind}: exit {:?}\n{}",
                out.status.code(),
                String::from_utf8_lossy(&out.stderr)
            );
            assert_eq!(String::from_utf8_lossy(&out.stdout), want, "{mode} {kind}");
        }
    }
}

/// `@FR-R-PushFill`'s window clause as C: a counted push loop the Rust writer's own admission
/// passes (`hoist::push_loop` + `push_window_ok`, or `mint_loop` + `mint_window_ok` for record
/// mints) reserves its pushes once and pushes through a `loft_win` — a compare, a store and a
/// bump — whose length is written back at the loop's exit.  Every push kind is here (integer,
/// float, single, i32, u8, character, boolean, enum), a record mint whose literal writes every
/// field (no default image copied, `@FR-R-CompleteWrite`), a comprehension inside a
/// comprehension, and a window reopened on every pass of an outer loop (with the deep window
/// off, `LOFT_NO_DEEP_WINDOW=1`; by default that outer loop holds one deep window instead).
/// The counted rule declines where native's does: the enum vector (native's repeat fill), and
/// a mint under an `if` arm; the deep window (`hoist::deep_window_ok`) takes the enum loop.  Each value is computed by
/// hand; `LOFT_NO_PUSH_WINDOW=1` opens none and answers the same; the proofs are checked under
/// `LOFT_VERIFY`.
#[test]
fn a_counted_push_loop_pushes_through_a_window() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let src = r#"
enum Dir { North, East, South }
struct P { x: float, y: integer, name: text }
struct Q { x: float, id: integer }
fn ints(n: integer) -> integer {
  v: vector<integer> = [];
  for i in 0..n { v += [i * 3 + 1]; }
  sum(v) + len(v)
}
fn floats(n: integer) -> float {
  v: vector<float> = [];
  for i in 0..n { v += [i as float * 0.5]; }
  t = 0.0;
  for x in v { t += x; }
  t
}
fn singles(n: integer) -> integer {
  v: vector<single> = [];
  for i in 0..n { v += [i as single, 0.25f]; }
  round(v[len(v) - 2]? as float * 4.0) as integer + len(v)
}
fn narrow(n: integer) -> text {
  a: vector<i32> = [];
  b: vector<u8> = [];
  c: vector<character> = [];
  d: vector<boolean> = [];
  e: vector<Dir> = [];
  for i in 0..n { a += [(i - 2) as i32 ?? 0]; }
  for i in 0..n { b += [((i * 50) & 255) as u8]; }
  for i in 0..n { c += ['a']; }
  for i in 0..n { d += [i % 2 == 0]; }
  for i in 0..n { e += [Dir.East]; }
  "{a} {b} {len(c)}{c[0]} {d} {len(e)}"
}
fn records(n: integer) -> text {
  v: vector<P> = [];
  for i in 0..n {
    if i % 3 == 0 { v += [P { x: i as float, y: i * 10, name: "p{i}" }]; } else { v += [P { x: 0.5, y: i, name: "q" }]; }
  }
  "{len(v)} {v[3]?.name} {v[4]?.y} {v[n - 1]?.x}"
}
fn built(n: integer) -> integer {
  v: vector<Q> = [];
  for i in 0..n { v += [Q { x: i as float * 0.5, id: i * 7 }]; }
  t = 0;
  for q in v { t += q.id + round(q.x * 2.0) as integer; }
  t + len(v)
}
fn grid(side: integer) -> integer {
  g = [for y in 0..side { [for x in 0..side { x * y }] }];
  acc = 0;
  for r in g { acc += len(r) + sum(r); }
  acc
}
fn reopened(rounds: integer) -> integer {
  v: vector<integer> = [];
  for r in 0..rounds {
    for k in 0..4 { v += [r * 10 + k]; }
  }
  len(v) + v[len(v) - 1]?
}
fn main() {
  println("{ints(10)} {floats(6)} {singles(5)}");
  println("{narrow(4)}");
  println("{records(7)}");
  println("{grid(4)} {reopened(25)} {built(12)}");
}
"#;
    // ints: 3·45 + 10 + 10 = 155.  floats: 0.5·15.  singles: v[8] = 4.0 → 16, + 10 elements.
    // records: i = 3 is a `p` literal, i = 4 a `q` one, v[6].x = 6.  grid: each row y sums 6y
    // over 4 elements, 16 + 36.  reopened: 25·4 elements, the last 24·10 + 3.  built: the ids
    // 7·66, the halves doubled 66, 12 elements.
    let want = "155 7.5 26\n[-2,-1,0,1] [0,50,100,150] 4a [true,false,true,false] 4\n\
                7 p3 4 6\n52 343 540\n";
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("push-window");
    let file = dir.join("window.loft");
    fa::write(&file, src).expect("write program");
    let run_loft = |args: &[&str], f: &std::path::Path| {
        loft::platform::process::harness_command(loft)
            .args(args)
            .arg(f)
            .output()
            .expect("run loft")
    };
    let interp = run_loft(&["--interpret"], &file);
    assert_eq!(
        String::from_utf8_lossy(&interp.stdout),
        want,
        "the interpreter"
    );
    let build = |c: &std::path::Path, exe: &std::path::Path, flags: &[&str]| {
        let cc = loft::platform::process::harness_command("cc")
            .args(["-std=c11", "-O1"])
            .args(flags)
            .arg(c)
            .arg("-o")
            .arg(exe)
            .arg("-lm")
            .output()
            .expect("run cc");
        assert!(
            cc.status.success(),
            "cc rejected {}:\n{}",
            c.display(),
            String::from_utf8_lossy(&cc.stderr)
        );
        loft::platform::process::harness_command(exe)
            .output()
            .expect("run the C program")
    };
    // `counted` keeps the deep window off, so the inner loop of `reopened` reopens its counted
    // window on every outer pass; by default the outer loop holds one deep window instead, and
    // `narrow`'s enum loop — native's repeat fill, which the C does not have — takes one too.
    // `grid`'s inner row is the vector field of the element the outer comprehension just
    // carved, a field of an owned local its loop never names — (R-PushFill)'s field clause —
    // so it opens a window of its own in every mode that has windows.
    for (mode, off, deep_off, windows, slots) in [
        ("windowed", "0", "0", 11, 1),
        ("counted", "0", "1", 10, 1),
        ("unwindowed", "1", "0", 0, 0),
    ] {
        let c = dir.join(format!("{mode}.c"));
        let emit = loft::platform::process::harness_command(loft)
            .env("LOFT_NO_PUSH_WINDOW", off)
            .env("LOFT_NO_DEEP_WINDOW", deep_off)
            .arg("--emit-c")
            .arg(&c)
            .arg(&file)
            .output()
            .expect("run loft --emit-c");
        assert!(
            emit.status.success(),
            "{mode}: {}",
            String::from_utf8_lossy(&emit.stderr)
        );
        let text = fa::read_to_string(&c).expect("read the C");
        let opened = text
            .lines()
            .filter(|l| l.trim_start().starts_with("pw") && l.contains(" = loft_win_of(cx, pv"))
            .count();
        assert_eq!(opened, windows, "{mode}: the windows opened");
        assert_eq!(
            text.matches("loft_win_slot(cx, &pw").count(),
            slots,
            "{mode}: the record slots"
        );
        for (kind, flags) in [
            ("strict", &["-DLOFT_STRICT", "-pedantic", "-Werror"][..]),
            ("verify", &["-DLOFT_VERIFY", "-w"][..]),
        ] {
            let out = build(&c, &dir.join(format!("{mode}-{kind}")), flags);
            assert_eq!(
                String::from_utf8_lossy(&out.stdout),
                want,
                "{mode} {kind}: the C program"
            );
        }
    }
}

/// `@FR-Perf-Weight` — the runtime's text append takes its slow path on the FIRST push into an
/// empty text, so a text built fresh per call (a format's scratch copy, a result built from
/// `""`) runs `loft_push_slow` every time: it is not marked `LOFT_COLD`.  A cold function is
/// compiled for size, where gcc copies with `rep movsb`, and `time/format_iso` ran 1.8× its
/// twin instead of 1.06× with the mark.
#[test]
fn the_text_append_slow_path_is_not_compiled_cold() {
    let header = include_str!("../src/c/loft_text.h");
    let decl = header
        .lines()
        .find(|l| l.contains("void loft_push_slow(") && l.trim_end().ends_with('{'))
        .expect("loft_push_slow is defined in loft_text.h");
    assert!(!decl.contains("LOFT_COLD"), "{decl}");
}

/// `vector_sum_int` as C (loop_kernels.rs, `vector::sum_blocks_i64`): the stdlib `sum` reads
/// its elements off the vector's base a block of 1024 at a time, and a block whose elements all
/// lie in [-2^40, 2^40) with the total more than 2^50 from the int64 edge is summed plainly; any
/// other block, and every element after it, takes the checked add.  Several blocks, an element
/// past the bound mid-vector, a null element, an overflow and a start near the edge each answer
/// what integer addition answers.  Dropping the block's bound test sums the null as a number.
#[test]
fn the_sum_kernel_sums_in_blocks_with_integer_rules() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let src = r#"
fn main() {
  v: vector<integer> = [];
  for i in 0..3000 { v += [i]; }
  println("a {sum(v)}");
  w: vector<integer> = [];
  for i in 0..3000 { if i == 1500 { w += [2199023255552]; } else { w += [i]; } }
  println("b {sum(w)}");
  n: integer = null;
  x: vector<integer> = [1, 2];
  x += [n];
  x += [4];
  println("c {sum(x)}");
  o: vector<integer> = [9223372036854775807, 1];
  println("d {sum(o)}");
  println("e {sum([1, 2, 3], 9223372036854775800)}");
  m: vector<integer> = [];
  for i in 0..2050 { m += [0 - i * 1000000]; }
  println("f {sum(m)}");
}
"#;
    // a: 0 + 1 + … + 2999.  b: the same with 1500 replaced by 2^41.  c: a null element makes
    // the sum null.  d: i64::MAX + 1 overflows to null.  e: 9223372036854775800 + 6.
    // f: -10^6 · (0 + … + 2049).
    let want =
        "a 4498500\nb 2199027752552\nc null\nd null\ne 9223372036854775806\nf -2100225000000\n";
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("sum-kernel");
    let file = dir.join("sum.loft");
    fa::write(&file, src).expect("write program");
    let interp = loft::platform::process::harness_command(loft)
        .arg("--interpret")
        .arg(&file)
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&interp.stdout),
        want,
        "the interpreter"
    );
    let c = dir.join("sum.c");
    let emit = loft::platform::process::harness_command(loft)
        .arg("--emit-c")
        .arg(&c)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emit.status.success(),
        "{}",
        String::from_utf8_lossy(&emit.stderr)
    );
    for (mode, flags) in [
        ("strict", &["-DLOFT_STRICT", "-pedantic", "-Werror"][..]),
        ("verify", &["-DLOFT_VERIFY", "-w"][..]),
    ] {
        let exe = dir.join(mode);
        let cc = loft::platform::process::harness_command("cc")
            .args(["-std=c11", "-O1"])
            .args(flags)
            .arg(&c)
            .arg("-o")
            .arg(&exe)
            .arg("-lm")
            .output()
            .expect("run cc");
        assert!(
            cc.status.success(),
            "{mode}: {}",
            String::from_utf8_lossy(&cc.stderr)
        );
        let out = loft::platform::process::harness_command(&exe)
            .output()
            .expect("run");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            want,
            "{mode}: the C program"
        );
    }
}

/// `@C156` (`formal/formatting.md` `(F-Float-Text)`) — every conversion between a float and text
/// rounds correctly, an exact tie to the even digit, on the interpreter, native and the C alike.
/// The single 1549.40625 lies exactly between 1549.4062 and 1549.4063 (the even one is taken,
/// where `core::fmt` alone gave the odd); `.P` rounds the value held, a tie to even (`2.675` is
/// held as 2.67499…); a negative value that rounds to zero keeps its sign; 2^89 is a power of
/// two whose nearest 16-digit candidate does not read back and whose neighbour does (the gap
/// below it is the narrower), so the shortest form is that neighbour and not a longer string;
/// and the parse forms read as the nearest float, an unreadable text as null.
#[test]
fn float_text_rounds_ties_to_even_on_every_path() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let src = r#"
fn main() {
  s: single = 1549.40625f;
  println("{s} {-s}");
  println("{0.125:.2} {2.5:.0} {3.5:.0} {2.675:.2} {-0.0004:.2} {-0.0:.1}");
  x = 1.0;
  for i in 0..89 { x = x * 2.0; }
  println("{x}");
  println("{("2.5" as float?) ?? 0.0} {(".5" as float?) ?? 0.0} {("5." as float?) ?? 0.0} {("1e23" as float?) ?? 0.0} {("x" as float?) ?? -1.0}");
}
"#;
    let want = "1549.4062 -1549.4062\n0.12 2 4 2.67 -0.00 -0.0\n618970019642690200000000000\n\
                2.5 0.5 5 100000000000000000000000 -1\n";
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("float-text");
    let file = dir.join("float.loft");
    fa::write(&file, src).expect("write program");
    let interp = loft::platform::process::harness_command(loft)
        .arg("--interpret")
        .arg(&file)
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&interp.stdout),
        want,
        "the interpreter"
    );
    let c = dir.join("float.c");
    let emit = loft::platform::process::harness_command(loft)
        .arg("--emit-c")
        .arg(&c)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emit.status.success(),
        "{}",
        String::from_utf8_lossy(&emit.stderr)
    );
    for (mode, flags) in [
        ("strict", &["-DLOFT_STRICT", "-pedantic", "-Werror"][..]),
        ("verify", &["-DLOFT_VERIFY", "-w"][..]),
    ] {
        let exe = dir.join(mode);
        let cc = loft::platform::process::harness_command("cc")
            .args(["-std=c11", "-O1"])
            .args(flags)
            .arg(&c)
            .arg("-o")
            .arg(&exe)
            .arg("-lm")
            .output()
            .expect("run cc");
        assert!(
            cc.status.success(),
            "{mode}: {}",
            String::from_utf8_lossy(&cc.stderr)
        );
        let out = loft::platform::process::harness_command(&exe)
            .output()
            .expect("run");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            want,
            "{mode}: the C program"
        );
    }
}

/// The text rewrites as C, each read from the analysis native uses: a `for p in t.split(c)` loop
/// takes its pieces from the text with no vector built (`@FR-R-LazySplit`, `hoist::lazy_splits`
/// — none for an empty or null text, the rest after the last separator, a multi-byte separator,
/// a source the loop body writes walked as a copy, a nested split, a `break`); a walked element
/// or parameter text is read as a view, not copied (`@FR-R-TextBorrow`); and `for c in t` takes
/// an ASCII byte without decoding it (`@FR-R-CharWalk`).  Each line is the interpreter's own
/// answer, and the C must print it in the strict and the verify builds.
#[test]
fn the_text_walks_answer_as_the_interpreter_does() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let src = r#"
fn pieces(t: text, label: text) {
  out = "";
  n = 0;
  for p in t.split(',') { out += "[{p}]"; n += 1; }
  println("{label}: {n} {out}");
}
fn multi(t: text) {
  a = ""; for p in t.split('é') { a += "<{p}>"; }
  b = ""; for p in t.split('€') { b += "<{p}>"; }
  c = ""; for p in t.split('😀') { c += "<{p}>"; }
  println("{a} {b} {c}");
}
fn walk(t: text) -> text {
  r = "";
  for c in t { if c >= 'a' && c <= 'z' { r += "{c}"; } else { r += "_"; } }
  r
}
fn main() {
  pieces("", "empty");
  pieces("a", "one");
  pieces("a,", "trailing");
  pieces(",a", "leading");
  pieces("a,,b", "double");
  pieces(",,,", "only");
  n: text = null;
  pieces(n, "null");
  multi("xéy€z😀w");
  multi("é€😀");
  s = "p,q,r";
  got = "";
  for p in s.split(',') { s += ",x"; got += p; }
  println("written: {got} {s}");
  nest = "";
  for row in "a b,c d".split(',') { for w in row.split(' ') { nest += "({w})"; } }
  println("nested: {nest}");
  firsts = "";
  for p in "1,2,3,4".split(',') { if p == "3" { break; } firsts += p; }
  println("break: {firsts}");
  println("walk: {walk("héllo wörld ABC xyz")}");
  words: vector<text> = ["alpha", "βeta", "", "gamma"];
  total = 0;
  for w in words { total += len(w) * 10 + size(w); }
  words += ["late"];
  println("borrow: {total} {len(words)} {words.join("|")}");
}
"#;
    let want = "empty: 0 \none: 1 [a]\ntrailing: 2 [a][]\nleading: 2 [][a]\ndouble: 3 [a][][b]\nonly: 4 [][][][]\nnull: 0 \n<x><y€z😀w> <xéy><z😀w> <xéy€z><w>\n<><€😀> <é><😀> <é€><>\nwritten: pqr p,q,r,x,x,x\nnested: (a)(b)(c)(d)\nbreak: 12\nwalk: h_llo_w_rld_____xyz\nborrow: 155 5 alpha|βeta||gamma|late\n";
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("text-walks");
    let file = dir.join("walks.loft");
    fa::write(&file, src).expect("write program");
    let interp = loft::platform::process::harness_command(loft)
        .arg("--interpret")
        .arg(&file)
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&interp.stdout),
        want,
        "the interpreter"
    );
    let c = dir.join("walks.c");
    let emit = loft::platform::process::harness_command(loft)
        .arg("--emit-c")
        .arg(&c)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emit.status.success(),
        "{}",
        String::from_utf8_lossy(&emit.stderr)
    );
    let text = fa::read_to_string(&c).expect("read the C");
    assert!(
        text.matches(" = loft_ls_of(").count() >= 8,
        "every split loop is lazy"
    );
    for (mode, flags) in [
        ("strict", &["-DLOFT_STRICT", "-pedantic", "-Werror"][..]),
        ("verify", &["-DLOFT_VERIFY", "-w"][..]),
    ] {
        let exe = dir.join(mode);
        let cc = loft::platform::process::harness_command("cc")
            .args(["-std=c11", "-O1"])
            .args(flags)
            .arg(&c)
            .arg("-o")
            .arg(&exe)
            .arg("-lm")
            .output()
            .expect("run cc");
        assert!(
            cc.status.success(),
            "{mode}: {}",
            String::from_utf8_lossy(&cc.stderr)
        );
        let out = loft::platform::process::harness_command(&exe)
            .output()
            .expect("run");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            want,
            "{mode}: the C program"
        );
    }
}

/// `par` as C (`src/c/body/par.rs`): a worker over integer rows, one over record rows that
/// returns a text, and one with an extra argument.  The C runs the rows in order; each result
/// is the one a thread computes, so the hand-computed values hold on both.
#[test]
fn par_loops_written_as_c_answer_the_hand_computed_values() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let src = r#"
struct It { name: text, n: integer }
fn sq(x: integer) -> integer { x * x }
fn label(it: const It) -> text { "{it.name}{it.n}" }
fn scaled(x: integer, k: integer) -> integer { x * k }
fn main() {
  v = [1, 2, 3, 4];
  s = 0;
  for x in v par(r = sq(x), 2) { s += r; }
  items = [It { name: "a", n: 1 }, It { name: "b", n: 2 }];
  t = "";
  for it in items par(l = label(it), 2) { t += l + ","; }
  k = 10;
  u = 0;
  for x in v par(m = scaled(x, k), 3) { u += m; }
  println("{s} {t} {u}");
}
"#;
    // 1+4+9+16 = 30; the labels in row order; (1+2+3+4)*10 = 100.
    let want = "30 a1,b2, 100\n";
    let dir = scratch("par");
    let file = dir.join("par.loft");
    fa::write(&file, src).expect("write program");
    let loft = env!("CARGO_BIN_EXE_loft");
    let interp = loft::platform::process::harness_command(loft)
        .arg("--interpret")
        .arg(&file)
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&interp.stdout),
        want,
        "the interpreter"
    );
    let c = dir.join("par.c");
    let emit = loft::platform::process::harness_command(loft)
        .arg("--emit-c")
        .arg(&c)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emit.status.success(),
        "the par loops are carried: {}",
        String::from_utf8_lossy(&emit.stderr)
    );
    let exe = dir.join("par");
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-O1", "-DLOFT_STRICT", "-pedantic", "-Werror"])
        .arg(&c)
        .arg("-o")
        .arg(&exe)
        .arg("-lm")
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "cc rejected the par C:\n{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let out = loft::platform::process::harness_command(&exe)
        .output()
        .expect("run the par C program");
    assert_eq!(String::from_utf8_lossy(&out.stdout), want, "the C program");
}

/// The allocator's bisect switches the C runtime honours as `-D` defines (`src/c/loft_store.h`),
/// each a policy turned off on both sides.
const ALLOCATOR_SWITCHES: &[&str] = &[
    "LOFT_NO_PARK",
    "LOFT_NO_LAZY_FREE",
    "LOFT_NO_TOMBSTONE",
    "LOFT_NO_FREE_FOOTER",
    "LOFT_NO_WILD_BUMP",
    "LOFT_NO_CARVE_IN_PLACE",
    "LOFT_NO_WILDERNESS",
];

/// @PLN206 P0b — every allocator bisect switch the C honours places every record where `Store`
/// does under the same switch: the allocator differential below runs again, once per switch, in
/// a process of its own (`Store` reads each switch once per process) with the variable set, and
/// the C is built with the matching define.  Falsified: on each switch's own script a C built
/// without its define places records elsewhere — except `LOFT_NO_WILD_BUMP`, whose fast path
/// writes the very bytes the best fit it skips writes, so the run shows only that the off path
/// answers the same.
#[test]
fn a_store_allocator_switch_answers_alike_on_both_runtimes() {
    if !have_cc()
        || ALLOCATOR_SWITCHES
            .iter()
            .any(|v| std::env::var_os(v).is_some())
    {
        return;
    }
    let me = std::env::current_exe().expect("the test binary");
    for v in ALLOCATOR_SWITCHES {
        let out = loft::platform::process::harness_command(&me)
            .args([
                "--exact",
                "the_c_store_allocator_places_every_record_where_store_does",
                "--test-threads=1",
            ])
            .env(v, "1")
            .output()
            .expect("run the differential");
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && said.contains("1 passed"),
            "{v}: the C and Store place records differently:\n{said}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// The C store allocator (`src/c/loft_store.h`) is a PORT of `Store`'s, not one of its own
/// (@PLN200 B5, owner): one seeded sequence of claims, deletes, resizes and referenced-record
/// marks runs through `Store` and through the C, and every position either answers, then the
/// block chain the run leaves (each block's header, and a free block's footer), must be the
/// same.  A sequence long and varied enough to reach each path: the wilderness bump, the
/// parked lists, the lazy phase and its sweep, best fit with carving, the backward merge, the
/// growth, an in-place and a moving resize, and a tombstone.  The stores are DEFINED (zeroed
/// when made and grown) and the test writes no payload, so every byte is the allocator's and
/// the whole buffer is compared — which a program's store never allows, since a claim promises
/// no value (`@FR-H-Claim`); a program is compared by walking its data instead.  Falsified: a
/// parked-size bound, the lazy floor, the in-place resize's slack, the tombstone and carving
/// switched off each fail it.
#[test]
fn the_c_store_allocator_places_every_record_where_store_does() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    // A fixed LCG, so the sequence is the same on every run and every machine.
    let mut seed: u64 = 0x5eed_1234_abcd_0001;
    let mut next = |n: u64| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % n
    };
    // DEFINED stores (zeroed when made and grown), so every byte is the allocator's to write.
    let mut store = loft::store::Store::new_in_use_defined(100);
    let mut live: Vec<u32> = Vec::new();
    let (mut script, mut want) = (String::new(), String::new());
    // Twice: the second time on the same store re-initialised (`I`), as a pooled store is made
    // again — its high-water mark and pending merge start over on both sides (STORE_MODEL.md
    // D19a), or the reused store sweeps later than the C's.
    for phase in 0..2 {
        if phase == 1 {
            store.init();
            live.clear();
            let _ = writeln!(script, "I");
        }
        for _ in 0..6000 {
            let pick = next(100);
            if pick < 50 || live.is_empty() {
                let size = match next(20) {
                    0..=11 => 1 + next(8),
                    12..=16 => 9 + next(12),
                    17..=18 => 40 + next(40),
                    _ => 150 + next(250),
                } as u32;
                let pos = store.claim(size);
                live.push(pos);
                let _ = writeln!(script, "C {size}");
                let _ = writeln!(want, "{pos}");
            } else if pick < 80 {
                let rec = live.swap_remove(next(live.len() as u64) as usize);
                store.delete(rec);
                let _ = writeln!(script, "D {rec}");
            } else if pick < 95 {
                let i = next(live.len() as u64) as usize;
                let rec = live[i];
                let words = store.read::<i32>(rec, 0) as u32;
                let size = words + 1 + next(u64::from(words)) as u32;
                let pos = store.resize(rec, size);
                live[i] = pos;
                let _ = writeln!(script, "R {rec} {size}");
                let _ = writeln!(want, "{pos}");
            } else {
                let rec = live[next(live.len() as u64) as usize];
                store.note_referenced(rec);
                let _ = writeln!(script, "N {rec}");
            }
        }
    }
    // `@FR-H-TailGrow`: a record nothing claimed follows, doubled again and again — the store
    // grows and the record stays where it is.  The random phase above rarely leaves a record at
    // the tail when it outgrows the room there, so the case is crossed on purpose.
    let mut tail = store.claim(8);
    let _ = writeln!(script, "C 8");
    let _ = writeln!(want, "{tail}");
    for step in 1..=12u32 {
        let size = 8 << step;
        let _ = writeln!(script, "R {tail} {size}");
        tail = store.resize(tail, size);
        let _ = writeln!(want, "{tail}");
    }
    let _ = writeln!(want, "size {}", store.capacity_words());
    // FNV-1a over every byte: the free tree's links and colours, the parked lists' links, the
    // footers — what the chain below does not show, and what a tree that places every record
    // alike can still disagree on.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for w in 0..store.capacity_words() {
        for b in store.read::<u64>(w, 0).to_le_bytes() {
            h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    let _ = writeln!(want, "bytes {h:016x}");
    let mut pos = 1u32;
    while pos < store.capacity_words() {
        let h = store.read::<i32>(pos, 0);
        let words = h.unsigned_abs();
        if h < 0 {
            let footer = store.read::<i32>(pos + words - 1, 4);
            let _ = writeln!(want, "{pos} {h} {footer}");
        } else {
            let _ = writeln!(want, "{pos} {h}");
        }
        pos += words;
    }
    let mut c = String::from(include_str!("../src/c/loft_os.h"));
    c.push_str(
        "#include <stdint.h>\n#include <stdio.h>\n#include <stdlib.h>\n#include <string.h>\n",
    );
    c.push_str(include_str!("../src/c/loft_width.h"));
    c.push_str(include_str!("../src/c/loft_cc.h"));
    c.push_str(include_str!("../src/c/loft_cx.h"));
    c.push_str(include_str!("../src/c/loft_text.h"));
    c.push_str(include_str!("../src/c/loft_store.h"));
    c.push_str(
        r#"
int main(int argc, char **argv) {
    loft_cx *cx = &loft_main_cx;
    loft_store_t s;
    memset(&s, 0, sizeof s);
    s.size = 100;
    s.buf = (uint8_t *) calloc(s.size, 8);
    s.defined = 1;
    loft_st_init(cx, &s);
    FILE *f = fopen(argv[argc - 1], "r");
    char op;
    unsigned a, b;
    while (fscanf(f, " %c", &op) == 1) {
        if (op == 'C') { if (fscanf(f, "%u", &a) != 1) return 2; printf("%u\n", loft_st_claim(cx, &s, a)); }
        else if (op == 'D') { if (fscanf(f, "%u", &a) != 1) return 2; loft_st_delete(cx, &s, a); }
        else if (op == 'R') { if (fscanf(f, "%u %u", &a, &b) != 2) return 2; printf("%u\n", loft_st_resize(cx, &s, a, b)); }
        else if (op == 'N') { if (fscanf(f, "%u", &a) != 1) return 2; loft_st_note_referenced(cx, &s, a); }
        else if (op == 'I') loft_st_init(cx, &s);
    }
    printf("size %u\n", s.size);
    uint64_t h = UINT64_C(0xcbf29ce484222325);
    for (size_t i = 0; i < (size_t) s.size * 8; i++) h = (h ^ s.buf[i]) * UINT64_C(0x100000001b3);
    printf("bytes %016llx\n", (unsigned long long) h);
    for (uint32_t pos = 1; pos < s.size;) {
        int32_t h = loft_st_i32(cx, &s, pos, 0);
        uint32_t words = (uint32_t) (h < 0 ? -h : h);
        if (h < 0) printf("%u %d %d\n", pos, h, loft_st_i32(cx, &s, pos + words - 1, 4));
        else printf("%u %d\n", pos, h);
        pos += words;
    }
    return 0;
}
"#,
    );
    let dir = scratch("store");
    let (src, ops, exe) = (dir.join("store.c"), dir.join("ops.txt"), dir.join("store"));
    fa::write(&src, &c).expect("write C");
    fa::write(&ops, &script).expect("write ops");
    // The allocator's bisect switches this process runs `Store` under, given to the C as its
    // defines (`a_store_allocator_switch_answers_alike_on_both_runtimes` sets them).
    let switched: Vec<String> = ALLOCATOR_SWITCHES
        .iter()
        .filter(|v| std::env::var(v).is_ok_and(|x| x != "0"))
        .map(|v| format!("-D{v}"))
        .collect();
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-O2", "-pedantic", "-Werror"])
        .args(&switched)
        .arg(&src)
        .arg("-o")
        .arg(&exe)
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "cc rejected loft_store.h:\n{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let out = loft::platform::process::harness_command(&exe)
        .arg(&ops)
        .output()
        .expect("run the allocator program");
    let got = String::from_utf8_lossy(&out.stdout);
    if let Some((i, (w, g))) = want
        .lines()
        .zip(got.lines())
        .enumerate()
        .find(|(_, (w, g))| w != g)
    {
        panic!("line {i}: Store answers {w:?}, the C {g:?}");
    }
    assert_eq!(
        got.lines().count(),
        want.lines().count(),
        "the C stopped early"
    );
}

/// The step a store grows by, on both runtimes: 7/3 of what it has or the request, inside the
/// word limit, and refused where a target of 32-bit addresses cannot hold the bytes — asked by
/// number, since no test machine has the memory to grow a store that far.
#[test]
fn a_store_grows_by_the_same_step_on_both_runtimes() {
    use loft::store::{MAX_STORE_WORDS, growth_step};
    let (wide, narrow) = (i64::MAX as u64, u64::from(u32::MAX / 2));
    // The most words whose bytes a 32-bit target can address.
    let fits = (u32::MAX / 2) / 8;
    let cells: [(u32, u32, u64, Option<u32>); 10] = [
        (100, 101, wide, Some(233)),
        (100, 500, wide, Some(500)),
        // 7/3 of the store passes the word limit, then passes a `u32`.
        (1_000_000_000, 1_000_000_001, wide, Some(1_431_655_765)),
        (2_000_000_000, 2_000_000_001, wide, Some(2_000_000_001)),
        (900_000_000, MAX_STORE_WORDS, wide, Some(MAX_STORE_WORDS)),
        (600_000_000, 600_000_001, wide, Some(1_400_000_000)),
        (100, fits, narrow, Some(fits)),
        (100, fits + 1, narrow, None),
        // 2^29 words are 2^32 bytes: a 32-bit byte count reads 0.
        (100, 1 << 29, narrow, None),
        // The request fits and the step does not.
        (200_000_000, 200_000_001, narrow, None),
    ];
    let mut c = String::from(include_str!("../src/c/loft_os.h"));
    c.push_str(
        "#include <stdint.h>\n#include <stdio.h>\n#include <stdlib.h>\n#include <string.h>\n",
    );
    c.push_str(include_str!("../src/c/loft_width.h"));
    c.push_str(include_str!("../src/c/loft_cc.h"));
    c.push_str(include_str!("../src/c/loft_cx.h"));
    c.push_str(include_str!("../src/c/loft_text.h"));
    c.push_str(include_str!("../src/c/loft_store.h"));
    c.push_str("int main(void) {\n");
    let mut want = String::new();
    for (size, to, most, words) in cells {
        assert_eq!(
            growth_step(size, to, most),
            words,
            "{size} words asked for {to} with {most} bytes to address"
        );
        let _ = writeln!(
            c,
            "    printf(\"%u\\n\", loft_growth_step({size}u, {to}u, UINT64_C({most})));"
        );
        let _ = writeln!(want, "{}", words.unwrap_or(0));
    }
    c.push_str("    return 0;\n}\n");
    let dir = scratch("growth_step");
    let (src, exe) = (dir.join("step.c"), dir.join("step"));
    fa::write(&src, &c).expect("write C");
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-O2", "-pedantic", "-Werror"])
        .arg(&src)
        .arg("-o")
        .arg(&exe)
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "cc rejected loft_store.h:\n{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let out = loft::platform::process::harness_command(&exe)
        .output()
        .expect("run the growth program");
    // `printf` ends a line as the system's text files do.
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
        want
    );
}

/// A seeded LCG, the same sequence on every run and every machine.  Only the mapped-store
/// sequences draw from it, so it is built where they are.
#[cfg(feature = "mmap")]
struct Lcg(u64);

#[cfg(feature = "mmap")]
impl Lcg {
    fn next(&mut self, n: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % n
    }
}

/// `steps` claims, deletes, resizes and referenced-record marks through `store`, each written
/// to `script` as the C reads it and each answer to `want`, closed by deletes down to `keep`
/// records and a reclaim of the tail (`X`, the words it gave back) and the size the store is
/// left at.  Large claims come often, so a file-bound store grows several times and its reclaim
/// cuts the file.  Without `refs` no record is marked referenced, so none leaves a tombstone
/// (`@FR-H-Removed`) and an emptied store's cut can reach its floor.
#[cfg(feature = "mmap")]
fn mapped_ops(
    store: &mut loft::store::Store,
    live: &mut Vec<u32>,
    rng: &mut Lcg,
    steps: u32,
    keep: usize,
    refs: bool,
    (script, want): (&mut String, &mut String),
) {
    for _ in 0..steps {
        let pick = rng.next(100);
        if pick < 50 || live.is_empty() {
            let size = match rng.next(20) {
                0..=10 => 1 + rng.next(8),
                11..=15 => 9 + rng.next(12),
                16..=17 => 40 + rng.next(40),
                _ => 300 + rng.next(900),
            } as u32;
            let pos = store.claim(size);
            live.push(pos);
            let _ = writeln!(script, "C {size}");
            let _ = writeln!(want, "{pos}");
        } else if pick < 85 {
            let rec = live.swap_remove(rng.next(live.len() as u64) as usize);
            store.delete(rec);
            let _ = writeln!(script, "D {rec}");
        } else if pick < 95 {
            let i = rng.next(live.len() as u64) as usize;
            let rec = live[i];
            let words = store.read::<i32>(rec, 0) as u32;
            let size = words + 1 + rng.next(u64::from(words)) as u32;
            let pos = store.resize(rec, size);
            live[i] = pos;
            let _ = writeln!(script, "R {rec} {size}");
            let _ = writeln!(want, "{pos}");
        } else if refs {
            let rec = live[rng.next(live.len() as u64) as usize];
            store.note_referenced(rec);
            let _ = writeln!(script, "N {rec}");
        }
    }
    // The tail given back: most of what was claimed goes first, so the file is cut.
    while live.len() > keep {
        let rec = live.swap_remove(rng.next(live.len() as u64) as usize);
        store.delete(rec);
        let _ = writeln!(script, "D {rec}");
    }
    let _ = writeln!(script, "X");
    let _ = writeln!(want, "{}", store.reclaim_tail());
    let _ = writeln!(want, "size {}", store.capacity_words());
}

/// D23 of STORE_MODEL.md (`@FR-S-Mapped`, @PLN206 P2): a store bound to a file is the same store
/// on both runtimes.  `Store::open` and the C's `loft_st_open_mapped` (`src/c/loft_mapped.h`)
/// each bind a fresh file and run one seeded sequence that grows it several times and then cuts
/// it (`reclaim_tail`); each then reopens the file the OTHER runtime wrote and continues with a
/// second sequence.  Every answer, and after each phase the two FILES byte for byte, must be the
/// same: the bytes, the size and what reaches the file when the store is released.  Then a read
/// surface (`@FR-H-ReadSurface`) opens a file and leaves it exactly as it was, and a file that
/// holds no store is refused by both and left alone.  Falsified: the floor of a file-bound
/// store, the growth step, the recorded-length clear, the size of a fresh file and parking left
/// on each fail it.
#[cfg(feature = "mmap")]
#[test]
fn a_store_bound_to_a_file_holds_the_same_bytes_on_both_runtimes() {
    use loft::store::Store;
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let dir = scratch("mapped");
    let path = |n: &str| dir.join(n).to_string_lossy().into_owned();
    let (rust_file, c_file) = (path("rust.store"), path("c.store"));
    for f in [&rust_file, &c_file] {
        let _ = fa::remove_file(f);
    }
    let mut c = String::from(include_str!("../src/c/loft_os.h"));
    c.push_str(
        "#if !defined(_WIN32)\n#define _POSIX_C_SOURCE 200809L\n#define LOFT_POSIX_HOST 1\n#endif\n\
         #include <stdint.h>\n#include <stdio.h>\n#include <stdlib.h>\n#include <string.h>\n",
    );
    c.push_str(include_str!("../src/c/loft_width.h"));
    c.push_str(include_str!("../src/c/loft_cc.h"));
    c.push_str(include_str!("../src/c/loft_cx.h"));
    c.push_str(include_str!("../src/c/loft_text.h"));
    c.push_str(include_str!("../src/c/loft_store.h"));
    c.push_str("#if defined(_WIN32)\n#include <windows.h>\n#endif\n");
    c.push_str(include_str!("../src/c/loft_mapped.h"));
    c.push_str(
        r#"
/* argv: the file, the operations, `w` to bind it or `r` for a read surface. */
int main(int argc, char **argv) {
    loft_cx *cx = &loft_main_cx;
    loft_store_t s;
    memset(&s, 0, sizeof s);
    int rc = loft_st_open_mapped(cx, &s, argv[1], argv[3][0] == 'r');
    printf("open %d\n", rc);
    if (rc != 1) return 0;
    printf("size %u ro %d\n", s.size, s.read_only);
    FILE *f = fopen(argv[2], "r");
    char op;
    unsigned a, b;
    while (fscanf(f, " %c", &op) == 1) {
        if (op == 'C') { if (fscanf(f, "%u", &a) != 1) return 2; printf("%u\n", loft_st_claim(cx, &s, a)); }
        else if (op == 'D') { if (fscanf(f, "%u", &a) != 1) return 2; loft_st_delete(cx, &s, a); }
        else if (op == 'R') { if (fscanf(f, "%u %u", &a, &b) != 2) return 2; printf("%u\n", loft_st_resize(cx, &s, a, b)); }
        else if (op == 'N') { if (fscanf(f, "%u", &a) != 1) return 2; loft_st_note_referenced(cx, &s, a); }
        else if (op == 'X') { uint32_t cut = loft_st_reclaim_tail(cx, &s); printf("%u\nsize %u\n", cut, s.size); }
    }
    fclose(f);
    loft_st_close_mapped(cx, &s);
    return 0;
}
"#,
    );
    let (src, exe) = (dir.join("mapped.c"), dir.join("mapped"));
    fa::write(&src, &c).expect("write C");
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-O2", "-pedantic", "-Werror"])
        .arg(&src)
        .arg("-o")
        .arg(&exe)
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "cc rejected loft_mapped.h:\n{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let run_c = |file: &str, script: &str, mode: &str, phase: &str| -> String {
        let ops = dir.join(format!("ops-{phase}.txt"));
        fa::write(&ops, script).expect("write ops");
        let out = loft::platform::process::harness_command(&exe)
            .arg(file)
            .arg(&ops)
            .arg(mode)
            .output()
            .expect("run the mapped-store program");
        assert!(
            out.status.success(),
            "{phase}: the C exited {:?}",
            out.status
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let compare = |phase: &str, want: &str, got: &str| {
        if let Some((i, (w, g))) = want
            .lines()
            .zip(got.lines())
            .enumerate()
            .find(|(_, (w, g))| w != g)
        {
            panic!("{phase}, line {i}: Store answers {w:?}, the C {g:?}");
        }
        assert_eq!(
            got.lines().count(),
            want.lines().count(),
            "{phase}: the C stopped early"
        );
    };
    let same_files = |phase: &str, a: &str, b: &str| {
        let (x, y) = (fa::read(a).expect("read"), fa::read(b).expect("read"));
        assert_eq!(x.len(), y.len(), "{phase}: the files' lengths");
        if let Some(i) = x.iter().zip(&y).position(|(p, q)| p != q) {
            panic!(
                "{phase}: the files differ first at byte {i} (word {})",
                i / 8
            );
        }
    };
    let mut rng = Lcg(0x5eed_0f11_e000_0023);
    let mut live = Vec::new();

    // 1. A fresh file on each side, grown and cut.
    let (mut script, mut want) = (String::new(), String::from("open 1\n"));
    {
        let mut store = Store::open(&rust_file);
        let _ = writeln!(want, "size {} ro 0", store.capacity_words());
        mapped_ops(
            &mut store,
            &mut live,
            &mut rng,
            3000,
            3,
            true,
            (&mut script, &mut want),
        );
    }
    compare(
        "a fresh file",
        &want,
        &run_c(&c_file, &script, "w", "fresh"),
    );
    same_files("a fresh file", &rust_file, &c_file);
    let grown = fa::metadata(&rust_file).expect("stat").len();
    assert!(
        grown > 8192,
        "the run must grow the file past its first 8192 bytes"
    );

    // 2. Each reopens the file the other wrote and continues, down to no live record (the
    // tombstones stay).  Each file first records its length at bytes 4..8, as a written image
    // does (`(S-Frame)`): bound again, a store clears it.
    for f in [&rust_file, &c_file] {
        let mut bytes = fa::read(f).expect("read");
        let words = (bytes.len() / 8) as u32;
        bytes[4..8].copy_from_slice(&words.to_le_bytes());
        fa::write(f, &bytes).expect("record the length");
    }
    let (mut script, mut want) = (String::new(), String::from("open 1\n"));
    {
        let mut store = Store::open(&c_file);
        let _ = writeln!(want, "size {} ro 0", store.capacity_words());
        mapped_ops(
            &mut store,
            &mut live,
            &mut rng,
            2000,
            0,
            true,
            (&mut script, &mut want),
        );
    }
    compare(
        "a reopened file",
        &want,
        &run_c(&rust_file, &script, "w", "reopen"),
    );
    same_files("a reopened file", &c_file, &rust_file);

    // 2b. A fresh pair whose run marks no reference: emptied, the cut stops at the floor of a
    // file-bound store, not at the two words a store in memory keeps.
    let (rust_floor, c_floor) = (path("rust-floor.store"), path("c-floor.store"));
    for f in [&rust_floor, &c_floor] {
        let _ = fa::remove_file(f);
    }
    let mut floor_live = Vec::new();
    let (mut script, mut want) = (String::new(), String::from("open 1\n"));
    {
        let mut store = Store::open(&rust_floor);
        let _ = writeln!(want, "size {} ro 0", store.capacity_words());
        mapped_ops(
            &mut store,
            &mut floor_live,
            &mut rng,
            600,
            0,
            false,
            (&mut script, &mut want),
        );
    }
    compare(
        "an emptied file",
        &want,
        &run_c(&c_floor, &script, "w", "floor"),
    );
    same_files("an emptied file", &rust_floor, &c_floor);
    let cut: u32 = want
        .lines()
        .rev()
        .nth(1)
        .and_then(|l| l.parse().ok())
        .expect("the cut");
    assert!(
        cut > 0,
        "the run must grow the file past its floor, so the cut reaches it"
    );
    assert_eq!(
        fa::metadata(&rust_floor).expect("stat").len(),
        u64::from(loft::store::MIN_BOUND_WORDS) * 8,
        "an emptied file-bound store is cut to its floor"
    );

    // 3. A read surface writes nothing: not the recorded length, not a footer.
    let before = fa::read(&rust_file).expect("read");
    let words = {
        let store = Store::open_read_surface(&rust_file).expect("a read surface");
        assert!(store.is_locked(), "a read surface is locked");
        store.capacity_words()
    };
    assert_eq!(
        fa::read(&rust_file).expect("read"),
        before,
        "Store's read surface wrote to its file"
    );
    compare(
        "a read surface",
        &format!("open 1\nsize {words} ro 1\n"),
        &run_c(&rust_file, "", "r", "surface"),
    );
    assert_eq!(
        fa::read(&rust_file).expect("read"),
        before,
        "the C's read surface wrote to its file"
    );

    // 4. A file of 8192 bytes or more that holds no store is refused and left alone.
    let junk = path("junk.bin");
    let bytes: Vec<u8> = (0..9000u32).map(|i| (i * 7 + 3) as u8).collect();
    fa::write(&junk, &bytes).expect("write junk");
    let refused = std::panic::catch_unwind(|| Store::open(&junk)).is_err();
    assert!(refused, "Store refuses a file that holds no store");
    compare(
        "a file that holds no store",
        "open -1\n",
        &run_c(&junk, "", "w", "junk"),
    );
    assert_eq!(
        fa::read(&junk).expect("read"),
        bytes,
        "a refused file is left as it was"
    );
}

/// @PLN206 P0b — `LOFT_STRICT_STORES` on the C, the interpreter's use-after-free ground truth
/// (`keys::strict_stores`): a freed store's slot is never made again, an access through a
/// reference naming it is reported at the access, a store live at exit is reported, and either
/// makes the run exit 1.  A correct program cannot reach a freed store, so the cells append a
/// `main` to an emitted unit that does what a store-lifetime defect would: read a store through
/// a reference its free left behind — a store below the top, whose number the mode retires (a
/// freed TOP slot is made again, as the interpreter's `trim_free_top` makes it) — and keep a
/// store alive past the end.  Without the switch the
/// freed slot is made again and the stale read answers quietly — the defect the switch exists
/// for; with it the read is named and the run fails.  And a correct program built through the
/// driver under `LOFT_STRICT_STORES=1` runs clean.  Falsified: no check in `loft_store_of`, the
/// slot made again, and the exit left at 0 each fail it.
#[test]
fn a_strict_store_c_build_names_a_use_after_free_and_a_store_never_freed() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let dir = scratch("strict-stores");
    let loft = env!("CARGO_BIN_EXE_loft");
    let file = dir.join("strict.loft");
    fa::write(
        &file,
        "struct P { x: integer, name: text }\nfn main() {\n  p = P { x: 41, name: \"a\" };\n  \
         p.x += 1;\n  println(\"{p.x} {p.name}\");\n}\n",
    )
    .expect("write program");
    let c = dir.join("strict.c");
    let emit = loft::platform::process::harness_command(loft)
        .arg("--emit-c")
        .arg(&c)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emit.status.success(),
        "emit: {}",
        String::from_utf8_lossy(&emit.stderr)
    );
    let unit = fa::read_to_string(&c).expect("read the C");
    // The type the program mints its `P` as, read off the unit.
    let tp: u32 = unit
        .split("loft_database_typed(cx, &v0_p, 16, ")
        .nth(1)
        .and_then(|t| t.split(')').next())
        .and_then(|t| t.parse().ok())
        .expect("the type of P in the unit");
    let unit = unit.replacen(
        "int main(int argc, char **argv) {",
        "static int loft_program_main(int argc, char **argv) {",
        1,
    );
    // `free_q` 0: the second store is never freed.
    let cell = |name: &str, free_q: bool, strict: bool| -> (String, String, i32) {
        let src = dir.join(format!("{name}.c"));
        let exe = dir.join(name);
        let mut text = unit.clone();
        let _ = write!(
            text,
            "\nint main(void) {{\n    loft_cx *cx = &loft_main_cx;\n    loft_bind_tables();\n    loft_start(cx, 0, 0);\n    \
             loft_ref r = loft_ref_null(cx);\n    loft_database_typed(cx, &r, 16, {tp});\n    \
             loft_ref k = loft_ref_null(cx);\n    loft_database_typed(cx, &k, 16, {tp});\n    \
             loft_set_int(cx, r, 0, INT64_C(7));\n    loft_free_ref(cx, r);\n    \
             printf(\"stale %lld\\n\", (long long) loft_get_int(cx, r, 0));\n    \
             loft_ref q = loft_ref_null(cx);\n    loft_database_typed(cx, &q, 16, {tp});\n    \
             printf(\"fresh store %u, freed %u\\n\", (unsigned) q.store_nr, (unsigned) r.store_nr);\n    \
             {}\n    loft_free_ref(cx, k);\n    loft_leak_report(cx);\n    return 0;\n}}\n",
            if free_q { "loft_free_ref(cx, q);" } else { "" }
        );
        fa::write(&src, &text).expect("write the cell");
        let cc = loft::platform::process::harness_command("cc")
            .args(["-std=c11", "-O1", "-w"])
            .args(strict.then_some("-DLOFT_STRICT_STORES"))
            .arg(&src)
            .arg("-o")
            .arg(&exe)
            .args(unit_links(&src))
            .arg("-lm")
            .output()
            .expect("run cc");
        assert!(
            cc.status.success(),
            "{name}: cc: {}",
            String::from_utf8_lossy(&cc.stderr)
        );
        let out = loft::platform::process::harness_command(&exe)
            .output()
            .expect("run the cell");
        (
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
            out.status.code().unwrap_or(-1),
        )
    };
    let freed = "[strict-store] USE AFTER FREE (access) store #0 type=P rec=1 pos=8";
    // Without the switch: the slot is made again and the stale read answers quietly.
    let (out, err, code) = cell("plain", true, false);
    assert_eq!(out, "stale 7\nfresh store 0, freed 0\n", "the plain build");
    assert!(
        !err.contains("[strict-store]"),
        "the plain build reported:\n{err}"
    );
    assert_eq!(code, 0, "the plain build");
    // With it: named at the access, the slot kept dead, and the run fails.
    let (out, err, code) = cell("uaf", true, true);
    assert_eq!(out, "stale 7\nfresh store 2, freed 0\n", "the strict build");
    assert!(
        err.contains(freed),
        "the strict build did not name the read:\n{err}"
    );
    assert!(
        err.contains("[strict-store] FAILED: 1 store-lifetime violation(s)"),
        "the strict build's verdict:\n{err}"
    );
    assert_eq!(code, 1, "the strict build exits 1");
    // A store never freed is the other half.
    let (_, err, code) = cell("kept", false, true);
    assert!(
        err.contains("[strict-store] NEVER FREED: 1 stores not freed at program exit: kt=")
            && err.contains(" P\u{d7}1"),
        "the strict build did not name the store left alive:\n{err}"
    );
    assert!(
        err.contains("[strict-store] FAILED: 2 store-lifetime violation(s)"),
        "both halves counted:\n{err}"
    );
    assert_eq!(code, 1, "the strict build exits 1");
    // A correct program, through the driver: clean.
    let run = loft::platform::process::harness_command(loft)
        .arg("--native-c")
        .arg(&file)
        .env("LOFT_STRICT_STORES", "1")
        .output()
        .expect("run loft --native-c");
    let err = String::from_utf8_lossy(&run.stderr);
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        "42 a\n",
        "--native-c:\n{err}"
    );
    assert!(
        !err.contains("[strict-store]"),
        "a correct program reported:\n{err}"
    );
    assert!(run.status.success(), "a correct program failed:\n{err}");
    let _ = fa::remove_dir_all(&dir);
}

/// `LOFT_STRICT_STORES` names the FREE that killed a store, and `LOFT_DOUBLE_FREE` builds the
/// interpreter's re-free census on C (`strict_note_free`, `keys::double_free_audit`): a cell in
/// one loft frame frees a store at line 9, reads it at line 11, frees it again at line 12 and
/// makes it again through the same reference at line 13.  The use after free names both the
/// free and the access; the census names the re-free and the revival with both their sites, and
/// counts them.  Falsified: no site recorded at the free (`<not recorded>`), the revival not
/// noted, and the re-free classified by store alone each fail it.
#[test]
fn a_strict_store_c_build_names_the_free_that_killed_a_store_and_the_census_its_sites() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let dir = scratch("strict-free-sites");
    let loft = env!("CARGO_BIN_EXE_loft");
    let file = dir.join("sites.loft");
    fa::write(
        &file,
        "struct P { x: integer, name: text }\nfn main() {\n  p = P { x: 41, name: \"a\" };\n  \
         println(\"{p.x} {p.name}\");\n}\n",
    )
    .expect("write program");
    let c = dir.join("sites.c");
    let emit = loft::platform::process::harness_command(loft)
        .arg("--emit-c")
        .arg(&c)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emit.status.success(),
        "emit: {}",
        String::from_utf8_lossy(&emit.stderr)
    );
    let unit = fa::read_to_string(&c).expect("read the C");
    let tp: u32 = unit
        .split("loft_database_typed(cx, &v0_p, 16, ")
        .nth(1)
        .and_then(|t| t.split(')').next())
        .and_then(|t| t.parse().ok())
        .expect("the type of P in the unit");
    let mut text = unit.replacen(
        "int main(int argc, char **argv) {",
        "static int loft_program_main(int argc, char **argv) {",
        1,
    );
    let _ = write!(
        text,
        "\nint main(void) {{\n    loft_cx *cx = &loft_main_cx;\n    loft_bind_tables();\n    loft_start(cx, 0, 0);\n    \
         loft_frame_push(cx, \"cell\", \"cell.loft\", 3);\n    \
         loft_ref r = loft_ref_null(cx);\n    loft_database_typed(cx, &r, 16, {tp});\n    \
         loft_ref k = loft_ref_null(cx);\n    loft_database_typed(cx, &k, 16, {tp});\n    \
         loft_frame_site(cx, 9);\n    loft_free_ref(cx, r);\n    \
         loft_frame_site(cx, 11);\n    printf(\"stale %lld\\n\", (long long) loft_get_int(cx, r, 0));\n    \
         loft_frame_site(cx, 12);\n    loft_free_ref(cx, r);\n    \
         loft_frame_site(cx, 13);\n    loft_database_typed(cx, &r, 16, {tp});\n    \
         loft_free_ref(cx, r);\n    loft_free_ref(cx, k);\n    loft_frame_pop(cx);\n    \
         loft_leak_report(cx);\n    return 0;\n}}\n"
    );
    let src = dir.join("cell.c");
    let exe = dir.join("cell");
    fa::write(&src, &text).expect("write the cell");
    let cc = loft::platform::process::harness_command("cc")
        .args([
            "-std=c11",
            "-O1",
            "-w",
            "-DLOFT_STRICT_STORES",
            "-DLOFT_DOUBLE_FREE",
        ])
        .arg(&src)
        .arg("-o")
        .arg(&exe)
        .args(unit_links(&src))
        .arg("-lm")
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "cc: {}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let out = loft::platform::process::harness_command(&exe)
        .output()
        .expect("run the cell");
    let err = String::from_utf8_lossy(&out.stderr);
    for want in [
        "[strict-store] USE AFTER FREE (access) store #0 type=P rec=1 pos=8",
        "  killed by the free in fn cell() at cell.loft:9",
        "  accessed now in fn cell() at cell.loft:11",
        "[double-free] store #0 freed again in fn cell() at cell.loft:12, first freed in fn cell() at cell.loft:9",
        "[double-free] store #0 made again in fn cell() at cell.loft:13, freed in fn cell() at cell.loft:9",
        "[double-free] 1 re-free(s) of an already-free slot: 1 from a DIFFERENT site and 0 from the SAME site; \
         1 freed slot(s) made again through a reference that still named them.",
    ] {
        assert!(err.contains(want), "missing {want:?} in:\n{err}");
    }
    assert_eq!(
        out.status.code(),
        Some(1),
        "the use after free fails the run"
    );
}

/// `@FR-F-Test` — a file with a `main` and no marked test runs EVERY function of its own on the C,
/// each with its own verdict, as on the interpreter.  The C ran the program once and gave its
/// outcome to every function, so a failing one beside a `main` that passes read as passed.
/// The other three of the file's shapes that differed: a function that takes the file's `@ARGS`,
/// a `main` that does, and the marker of a `par` body, which is no function to run.
///
/// Falsified: on main (f5688e67f3) the first file passes and the second fails natively.
#[test]
fn every_function_beside_a_main_has_its_own_verdict_on_the_c() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let dir = scratch("test-main");
    let run = |name: &str, code: &str, native: bool| {
        let file = dir.join(name);
        fa::write(&file, code).expect("write program");
        let mut cmd = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
        cmd.arg("--tests");
        if native {
            cmd.arg("--native");
        }
        let out = cmd.arg(&file).output().expect("run loft --tests");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).to_string(),
        )
    };
    for native in [false, true] {
        let (code, said) = run(
            "beside.loft",
            "fn wrong() { assert(1 == 2, \"must fail\"); }\n\
             fn right() { assert(1 == 1, \"fine\"); }\n\
             fn main() { println(\"main\"); }\n",
            native,
        );
        assert!(
            code == Some(1) && said.contains("::wrong") && said.contains("1 failed; 2 passed"),
            "native {native}: `wrong` fails, and only it: {code:?}\n{said}"
        );
        let (code, said) = run(
            "args.loft",
            "// @ARGS: one two\n\
             fn takes(v: vector<text>) { assert(len(v) == 2, \"the file's arguments\"); }\n\
             fn main(v: vector<text>) { assert(v[1] == \"two\", \"main's arguments\"); }\n",
            native,
        );
        assert!(
            code == Some(0) && said.contains("2 passed"),
            "native {native}: both are handed `@ARGS`: {code:?}\n{said}"
        );
        let (code, said) = run(
            "par.loft",
            "fn twice(a: integer) -> integer { a * 2 }\n\
             fn main() { t = 0; for a in [1, 2, 3] par(b = twice(a), 2) { t += b; } \
             assert(t == 12, \"the sum\"); }\n",
            native,
        );
        assert!(
            code == Some(0) && said.contains("1 passed"),
            "native {native}: `main` is the one function: {code:?}\n{said}"
        );
    }
}

/// @PLN206 D31 — a test run leaves no store behind on the C, as on the interpreter, whose tests
/// each run in a fork of their own.  Three ways it did not, each a cell here:
/// - a default lowered into a function of its own (`__dflt_f_b`, loft#699) has no parameter,
///   and every runner counted it as a test — `loft --tests` said "2 passed" for one test, and
///   the C kept the hash it built;
/// - a test that answers a store (a helper with no parameter, in a file that names no `test_*`)
///   is run and its answer dropped — the C kept the store;
/// - a test expected to fail `longjmp`s past its frames' frees — the C kept the record its frame
///   made.
///
/// The C is built under `LOFT_STRICT_STORES`, where a store live at exit fails the run.
/// Falsified: the generated function let back into the selection, the returned store left, and
/// the failed test's stores left each fail it.
#[test]
fn a_test_run_on_the_c_leaves_no_store_behind() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let dir = scratch("test-stores");
    let loft = env!("CARGO_BIN_EXE_loft");
    let file = dir.join("leaves.loft");
    fa::write(
        &file,
        "struct K { k: integer, v: integer }\nstruct Calls { n: integer }\n\
         fn f(a: integer, b: hash<K[k]> = []) -> integer { a + len(b) }\n\
         fn made() -> hash<K[k]> { h: hash<K[k]> = [K { k: 1, v: 2 }]; h }\n\
         fn test() { assert(f(1) == 1, \"default\"); }\n\
         // @EXPECT_FAIL: below zero\n\
         fn failing() { c = Calls { n: 3 }; assert(c.n < 0, \"below zero {c.n}\"); }\n",
    )
    .expect("write program");
    // The interpreter's runner: the default's function is not a test.
    let tests = loft::platform::process::harness_command(loft)
        .arg("--tests")
        .arg(&file)
        .output()
        .expect("run loft --tests");
    let said = String::from_utf8_lossy(&tests.stdout);
    assert!(
        said.contains("3 passed") && !said.contains("__dflt"),
        "loft --tests ran the generated default as a test:\n{said}"
    );
    let c = dir.join("leaves.c");
    let emit = loft::platform::process::harness_command(loft)
        .arg("--emit-c")
        .arg(&c)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emit.status.success(),
        "emit: {}",
        String::from_utf8_lossy(&emit.stderr)
    );
    assert!(
        !fa::read_to_string(&c)
            .expect("read the C")
            .contains("strcmp(loft_only, \"__dflt_f_b\")"),
        "the C runs the generated default as a test"
    );
    let exe = dir.join("leaves");
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-O1", "-w", "-DLOFT_STRICT_STORES"])
        .arg(&c)
        .arg("-o")
        .arg(&exe)
        .args(unit_links(&c))
        .arg("-lm")
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "cc: {}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let run = loft::platform::process::harness_command(&exe)
        .output()
        .expect("run the tests");
    let err = String::from_utf8_lossy(&run.stderr);
    assert!(
        !err.contains("[strict-store]"),
        "the C test run left a store:\n{err}"
    );
    assert!(run.status.success(), "the C test run failed:\n{err}");
    let _ = fa::remove_dir_all(&dir);
}

/// @PLN206 P0b — `LOFT_KEYED_VERIFY` on the C: every keyed fast path the C runtime has is checked
/// against its general form, as the interpreter checks its own — the index's exact descent
/// against the boundary walk, the typed hash lookups (`loft_h_find_i64`, `_ints`, `_text`) and the
/// one-probe entry (`loft_keyed_entry_ints`, `_text`) against `loft_h_find`, the one-probe insert
/// against the lookup and the free-slot walk (that one is exercised on arena tables by
/// `the_c_hash_table_files_every_entry_where_hash_does`).  A program over a hash and an index is
/// built with `-DLOFT_KEYED_VERIFY` and answers right; then each fast path is CORRUPTED in the
/// unit's runtime text — the defect the verifier exists for — and the plain build answers wrong
/// with nothing said, while the verified one stops naming both answers.
#[test]
fn a_keyed_verify_c_build_names_a_fast_path_that_answers_wrong() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let dir = scratch("keyed-verify");
    let loft = env!("CARGO_BIN_EXE_loft");
    let file = dir.join("kv.loft");
    fa::write(
        &file,
        "struct K { k: integer, v: integer }\nfn main() {\n  h: hash<K[k]> = [];\n  \
         for i in 0..300 { h += [K { k: i, v: i * 10 }]; }\n  h += [K { k: 7, v: 777 }];\n  \
         ix: index<K[k]> = [];\n  for i in 0..20 { ix += [K { k: i * 3, v: i }]; }\n  \
         println(\"{h[7].v} {len(h)} {ix[12].v}\");\n}\n",
    )
    .expect("write program");
    let c = dir.join("kv.c");
    let emit = loft::platform::process::harness_command(loft)
        .arg("--emit-c")
        .arg(&c)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emit.status.success(),
        "emit: {}",
        String::from_utf8_lossy(&emit.stderr)
    );
    let unit = fa::read_to_string(&c).expect("read the C");
    let run = |name: &str, text: &str, verify: bool| -> (String, String, i32) {
        let src = dir.join(format!("{name}.c"));
        let exe = dir.join(name);
        fa::write(&src, text).expect("write the cell");
        let cc = loft::platform::process::harness_command("cc")
            .args(["-std=c11", "-O1", "-w"])
            .args(verify.then_some("-DLOFT_KEYED_VERIFY"))
            .arg(&src)
            .arg("-o")
            .arg(&exe)
            .args(unit_links(&src))
            .arg("-lm")
            .output()
            .expect("run cc");
        assert!(
            cc.status.success(),
            "{name}: cc: {}",
            String::from_utf8_lossy(&cc.stderr)
        );
        let out = loft::platform::process::harness_command(&exe)
            .output()
            .expect("run the cell");
        (
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
            out.status.code().unwrap_or(-1),
        )
    };
    // 777: the latest insert under key 7 wins; 300 keys; 12 = 4 * 3.
    let (out, err, code) = run("clean", &unit, true);
    assert_eq!(out, "777 300 4\n", "the verified build:\n{err}");
    assert_eq!(code, 0, "the verified build:\n{err}");
    // Each fast path corrupted: the plain build answers wrong and says nothing, the verified
    // build stops and names both answers.
    for (name, from, to, wrong, says) in [
        (
            "descent",
            "        r.rec = loft_bt_find_exact(cx, data, keys, nk, kv, n);\n#ifdef LOFT_KEYED_VERIFY",
            "        r.rec = loft_bt_find_exact(cx, data, keys, nk, kv, n);\n        \
             if (r.rec) r.rec = loft_bt_record(cx, data, loft_bt_first(cx, data));\n#ifdef LOFT_KEYED_VERIFY",
            "777 300 0\n",
            "LOFT_KEYED_VERIFY: the exact descent answers record",
        ),
        (
            // The cell's table is inline: its lookup is `(S-Inline)`'s walk, not the arena one.
            "typed",
            "            if (have == key) {\n                loft_ref e = { c.store_nr, claim, loft_h_inline_pos(",
            "            if (have == key && key != 7) {\n                loft_ref e = { c.store_nr, claim, loft_h_inline_pos(",
            "null 300 4\n",
            "LOFT_KEYED_VERIFY: the typed lookup answers 0+0 where the general one answers",
        ),
    ] {
        assert_eq!(
            unit.matches(from).count(),
            1,
            "{name}: the runtime text moved"
        );
        let broken = unit.replacen(from, to, 1);
        let (out, err, code) = run(&format!("{name}-plain"), &broken, false);
        assert_eq!(out, wrong, "{name}: the corrupted plain build:\n{err}");
        assert!(
            !err.contains("LOFT_KEYED_VERIFY"),
            "{name}: the plain build checked"
        );
        assert_eq!(code, 0, "{name}: the corrupted plain build exits quietly");
        let (_, err, code) = run(&format!("{name}-verify"), &broken, true);
        assert!(
            err.contains(says),
            "{name}: the verified build did not name it:\n{err}"
        );
        assert_ne!(code, 0, "{name}: the verified build must stop");
    }
    let _ = fa::remove_dir_all(&dir);
}

/// @PLN206 P0b — `LOFT_COPY_CHECK` on the C (`Stores::report_copy_mismatches`): after every deep
/// copy — a bind's (`loft_bind_copy`), `OpCopyRecord`'s and `OpReplaceKeyed`'s — the source and
/// the copy are walked in parallel and each nested collection whose length differs is named by
/// its field path.  A program copying a record of nested vectors, a hash and texts runs silent
/// under it; then the vector copy is CORRUPTED in the unit's runtime text (a three-element copy
/// keeps two) — the plain build answers wrong and says nothing, the checked one names the place.
/// And the interpreter's check stays silent on a correct copy of hashes (it misread them).
#[test]
fn a_copy_check_c_build_names_a_copy_that_lost_elements() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let dir = scratch("copy-check");
    let loft = env!("CARGO_BIN_EXE_loft");
    let file = dir.join("cp.loft");
    fa::write(
        &file,
        "struct K { k: integer, v: integer }\nstruct In { xs: vector<integer> }\n\
         struct S { name: text, parts: vector<In>, h: hash<K[k]>, tags: vector<text> }\n\
         fn main() {\n  a = S { name: \"a\", parts: [In { xs: [1, 2, 3] }, In { xs: [4] }], \
         h: [K { k: 1, v: 1 }, K { k: 2, v: 2 }], tags: [\"x\", \"y\"] };\n  b = a;\n  \
         b.name = \"b\";\n  println(\"{len(a.parts)} {len(b.parts[0].xs)} {len(b.h)} {len(b.tags)} \
         {a.name} {b.name}\");\n}\n",
    )
    .expect("write program");
    let c = dir.join("cp.c");
    let emit = loft::platform::process::harness_command(loft)
        .arg("--emit-c")
        .arg(&c)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emit.status.success(),
        "emit: {}",
        String::from_utf8_lossy(&emit.stderr)
    );
    let unit = fa::read_to_string(&c).expect("read the C");
    let run = |name: &str, text: &str, check: bool| -> (String, String) {
        let src = dir.join(format!("{name}.c"));
        let exe = dir.join(name);
        fa::write(&src, text).expect("write the cell");
        let cc = loft::platform::process::harness_command("cc")
            .args(["-std=c11", "-O1", "-w"])
            .args(check.then_some("-DLOFT_COPY_CHECK"))
            .arg(&src)
            .arg("-o")
            .arg(&exe)
            .args(unit_links(&src))
            .arg("-lm")
            .output()
            .expect("run cc");
        assert!(
            cc.status.success(),
            "{name}: cc: {}",
            String::from_utf8_lossy(&cc.stderr)
        );
        let out = loft::platform::process::harness_command(&exe)
            .output()
            .expect("run the cell");
        assert!(out.status.success(), "{name}: exited {:?}", out.status);
        (
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    // 2 parts, 3 in the first, 2 entries, 2 tags; the copy renamed alone.
    let (out, err) = run("clean", &unit, true);
    assert_eq!(out, "2 3 2 2 a b\n", "the checked build:\n{err}");
    assert!(
        !err.contains("[copy_check]"),
        "a correct copy was reported:\n{err}"
    );
    let from = "        loft_copy_bytes(cx, dst_v, 4, src_v, 4, (size_t) len * size + 4);\n";
    assert_eq!(unit.matches(from).count(), 1, "the runtime text moved");
    let broken = unit.replacen(
        from,
        &format!(
            "{from}        if (len == 3) loft_set_u32(cx, loft_store_of(cx, to), into, 4, 2);\n"
        ),
        1,
    );
    let (out, err) = run("broken-plain", &broken, false);
    assert_eq!(out, "2 2 2 2 a b\n", "the corrupted plain build:\n{err}");
    assert!(err.is_empty(), "the plain build said something:\n{err}");
    let (_, err) = run("broken-checked", &broken, true);
    assert!(
        err.contains("[copy_check] MISMATCH bind_copy.1[].0: src_len=3 dst_len=2"),
        "the checked build did not name the lost elements:\n{err}"
    );
    // The interpreter's own check reads a hash through `hash::count`: it read an inline table's
    // header words as an arena's, reporting "1 against 3" for correct copies and following a
    // bucket word as a record into a crash on this corpus program.
    let interp = loft::platform::process::harness_command(loft)
        .arg("--interpret")
        .arg("981-split-ownership-return.loft")
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/scripts"))
        .env("LOFT_COPY_CHECK", "1")
        .output()
        .expect("run loft --interpret");
    let err = String::from_utf8_lossy(&interp.stderr);
    assert!(
        interp.status.success() && !err.contains("[copy_check]"),
        "the interpreter's copy check misread a correct copy:\n{err}"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// @PLN206 P0b — `LOFT_LEAK_SITES` on the C: a store left at exit is named by where it was made
/// — function, file and the line its frame was at — grouped and counted, most first, beside the
/// leak report (`loft_note_site`, `loft_leak_report`).  A correct program leaks nothing, so the
/// cell appends a `main` that makes three stores in a frame of its own, at two lines, and keeps
/// them; a plain build names only their type.
#[test]
fn a_leak_site_c_build_names_where_a_kept_store_was_made() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let dir = scratch("leak-sites");
    let loft = env!("CARGO_BIN_EXE_loft");
    let file = dir.join("p.loft");
    fa::write(
        &file,
        "struct P { x: integer }\nfn main() {\n  p = P { x: 1 };\n  println(\"{p.x}\");\n}\n",
    )
    .expect("write program");
    let c = dir.join("p.c");
    let emit = loft::platform::process::harness_command(loft)
        .arg("--emit-c")
        .arg(&c)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emit.status.success(),
        "emit: {}",
        String::from_utf8_lossy(&emit.stderr)
    );
    let unit = fa::read_to_string(&c).expect("read the C");
    let tp: u32 = unit
        .split("loft_database_typed(cx, &v0_p, 8, ")
        .nth(1)
        .and_then(|t| t.split(')').next())
        .and_then(|t| t.parse().ok())
        .expect("the type of P in the unit");
    let mut text = unit.replacen(
        "int main(int argc, char **argv) {",
        "static int loft_program_main(int argc, char **argv) {",
        1,
    );
    let _ = write!(
        text,
        "\nint main(void) {{\n    loft_cx *cx = &loft_main_cx;\n    loft_bind_tables();\n    loft_start(cx, 0, 0);\n    \
         loft_frame_push(cx, \"leaky\", \"x.loft\", 3);\n    loft_frame_site(cx, 7);\n    \
         loft_ref a = loft_ref_null(cx); loft_database_typed(cx, &a, 8, {tp});\n    \
         loft_ref b = loft_ref_null(cx); loft_database_typed(cx, &b, 8, {tp});\n    \
         loft_frame_site(cx, 9);\n    \
         loft_ref c = loft_ref_null(cx); loft_database_typed(cx, &c, 8, {tp});\n    \
         loft_frame_pop(cx);\n    loft_leak_report(cx);\n    return 0;\n}}\n"
    );
    let src = dir.join("leak.c");
    fa::write(&src, &text).expect("write the cell");
    let run = |sites: bool| -> String {
        let exe = dir.join(if sites { "sites" } else { "plain" });
        let cc = loft::platform::process::harness_command("cc")
            .args(["-std=c11", "-O1", "-w"])
            .args(sites.then_some("-DLOFT_LEAK_SITES"))
            .arg(&src)
            .arg("-o")
            .arg(&exe)
            .args(unit_links(&src))
            .arg("-lm")
            .output()
            .expect("run cc");
        assert!(
            cc.status.success(),
            "cc: {}",
            String::from_utf8_lossy(&cc.stderr)
        );
        let out = loft::platform::process::harness_command(&exe)
            .env("LOFT_NATIVE_LEAK_CHECK", "1")
            .output()
            .expect("run the cell");
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    let plain = run(false);
    assert!(
        plain.contains("stores not freed at program exit: kt="),
        "the plain report:\n{plain}"
    );
    assert!(
        !plain.contains("[leak-site]"),
        "a plain build names sites:\n{plain}"
    );
    let sites = run(true);
    assert!(
        sites.contains(&format!("  [leak-site] 2\u{d7} P (kt={tp}) allocated at x.loft:7 in fn leaky()\n  [leak-site] 1\u{d7} P (kt={tp}) allocated at x.loft:9 in fn leaky()")),
        "the sites, most first:\n{sites}"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// @PLN206 P0b (the debugger row) — the C debug tier (`--native-debug` on the C backend) writes
/// the loft source into the binary's debug information: every C line of a statement is preceded
/// by `#line <its loft line> "<its .loft file>"` (`emit_program_with_source_lines`), and the code
/// between the functions is handed back to the C file (`resolve_line_resets`).  The line table —
/// what gdb, lldb, a profiler and a backtrace read — then holds `total.loft` lines 2, 3 and 4 for
/// `total` and 7 for `main`, and nothing else of that file; the other tiers' C carries no marker.
/// Falsified: one marker per statement instead of one per C line numbers the lines after it
/// onward (`total.loft` 8 … 16 appeared), and no marker leaves the file out of the table.
#[test]
fn the_c_debug_build_names_loft_lines_in_its_line_table() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let dir = scratch("line-table");
    let loft = env!("CARGO_BIN_EXE_loft");
    let file = dir.join("total.loft");
    fa::write(
        &file,
        "fn total(xs: vector<integer>) -> integer {\n  s = 0;\n  for x in xs { s += x; }\n  s\n}\n\
         fn main() {\n  println(\"{total([1, 2, 3, 4])}\");\n}\n",
    )
    .expect("write program");
    // The default emission carries no marker.
    let plain = dir.join("plain.c");
    let emit = loft::platform::process::harness_command(loft)
        .arg("--emit-c")
        .arg(&plain)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emit.status.success(),
        "emit: {}",
        String::from_utf8_lossy(&emit.stderr)
    );
    assert!(
        !fa::read_to_string(&plain)
            .expect("read the C")
            .contains("#line "),
        "the default C carries #line markers"
    );
    let run = loft::platform::process::harness_command(loft)
        .arg("--native-debug")
        .arg(&file)
        .current_dir(&dir)
        .env("LOFT_NATIVE_BACKEND", "c")
        // This test reads the cache beside the program, not the harness's shared one.
        .env_remove("LOFT_NATIVE_CACHE_DIR")
        .env("LOFT_KEEP_NATIVE_C", "1")
        .output()
        .expect("run loft --native-debug");
    let err = String::from_utf8_lossy(&run.stderr);
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        "10\n",
        "the debug build:\n{err}"
    );
    let kept = err
        .lines()
        .find_map(|l| l.strip_prefix("loft: C source preserved at "))
        .expect("the kept C");
    let c = fa::read_to_string(kept).expect("read the kept C");
    let _ = fa::remove_file(kept);
    // The file as the driver resolved it: macOS spells a temp path through `/private`, Windows
    // through its short names, so the marker is matched by its line and the file's own name.
    assert!(
        c.lines()
            .any(|l| l.starts_with("#line 3 \"") && l.trim_end().ends_with("total.loft\"")),
        "no marker for line 3 of total.loft"
    );
    // The line table, where binutils reads it.
    let cache = dir.join(".loft").join("cache");
    let bin = fa::read_dir(&cache)
        .expect("the build cache")
        .into_iter()
        .map(|e| e.os_spelling())
        .find(|p| p.to_string_lossy().contains("native-c-"))
        .expect("the debug binary");
    let Ok(table) = loft::platform::process::harness_command("readelf")
        .args(["--debug-dump=decodedline"])
        .arg(&bin)
        .output()
    else {
        eprintln!("skipped the line table: no readelf on PATH");
        return;
    };
    if !table.status.success() {
        eprintln!("skipped the line table: readelf cannot read this binary");
        return;
    }
    let mut lines: Vec<u32> = String::from_utf8_lossy(&table.stdout)
        .lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            (f.next()? == "total.loft").then(|| f.next()?.parse().ok())?
        })
        .collect();
    lines.sort_unstable();
    lines.dedup();
    assert_eq!(
        lines,
        [2, 3, 4, 7],
        "the loft lines the binary's line table holds"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// STORE_MODEL.md D19d (@PLN206 P2) — a growth past the 32-bit word count stops the run, naming
/// the size, as `Store::claim_grow`'s checked add does; the C (`loft_claim_grow`) wrapped to a
/// smaller store the claim then overran.  Reachable only from a store already past 2^31 words
/// (16 GB) — a claim is at most 2^31 words — so the cell sets that word count on a store with no
/// buffer and grows it: the check stands before any byte is touched.  Falsified: without it
/// the C goes on and reads the missing buffer.
#[test]
fn a_growth_past_the_word_count_stops_the_c() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let mut c = String::from(include_str!("../src/c/loft_os.h"));
    c.push_str(
        "#include <stdint.h>\n#include <stdio.h>\n#include <stdlib.h>\n#include <string.h>\n",
    );
    c.push_str(include_str!("../src/c/loft_width.h"));
    c.push_str(include_str!("../src/c/loft_cc.h"));
    c.push_str(include_str!("../src/c/loft_cx.h"));
    c.push_str(include_str!("../src/c/loft_text.h"));
    c.push_str(include_str!("../src/c/loft_store.h"));
    c.push_str(
        "\nint main(void) {\n    loft_cx *cx = &loft_main_cx;\n    loft_store_t s;\n    memset(&s, 0, sizeof s);\n    \
         s.size = 0xF0000000u;\n    printf(\"grew to %u\\n\", loft_claim_grow(cx, &s, 0x20000000u, 0, 0));\n    \
         return 0;\n}\n",
    );
    let dir = scratch("grow-limit");
    let (src, exe) = (dir.join("grow.c"), dir.join("grow"));
    fa::write(&src, &c).expect("write C");
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-O1", "-w"])
        .arg(&src)
        .arg("-o")
        .arg(&exe)
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "cc: {}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let out = loft::platform::process::harness_command(&exe)
        .output()
        .expect("run the cell");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && err.contains("store size limit exceeded: 4563402752 words"),
        "the C grew past the word count: {}\n{err}",
        String::from_utf8_lossy(&out.stdout)
    );
    let _ = fa::remove_dir_all(&dir);
}

/// Stores::insert_record's hash arm, for an element that owns nothing: one walk files `e` or
/// finds the entry under its key, which `e` replaces; a walk that cannot answer falls back to a
/// lookup, a removal and an add.
fn hash_insert(
    stores: &mut [loft::store::Store],
    h: &loft::keys::DbRef,
    e: &loft::keys::DbRef,
    keys: &[loft::keys::Key],
) {
    use loft::hash::{self, Probed};
    match hash::probe_for_insert(h, e, stores, keys) {
        Probed::Free { bucket, index, tag } => hash::add_at(h, e, bucket, index, tag, stores, keys),
        Probed::Present {
            entry,
            bucket,
            index,
        } => {
            let gone = hash::replace_at(h, bucket, index, stores);
            hash_release(stores, h, &entry, gone);
        }
        Probed::Unknown => {
            let key = loft::keys::get_key(e, stores, keys);
            let existing = hash::find(h, stores, keys, &key);
            if existing.rec != 0 && (existing.rec, existing.pos) != (e.rec, e.pos) {
                let slot = hash::remove(h, &existing, stores, keys);
                hash_release(stores, h, &existing, slot);
            }
            hash::add(h, e, stores, keys);
        }
    }
}

/// Stores::release_hash_entry (`@FR-H-Removed`): an entry the table's arena owns goes back to
/// it; an entry with a record of its own (a table that borrows its records) is deleted from
/// the store.  A removal and a displacing insert release alike.
fn hash_release(
    stores: &mut [loft::store::Store],
    h: &loft::keys::DbRef,
    e: &loft::keys::DbRef,
    slot: u32,
) {
    let store = &stores[h.store_nr as usize];
    let claim = store.get_u32_raw(h.rec, h.pos);
    if claim != 0 && loft::hash::owns_entries(store, claim) {
        hash_free_entry(stores, h, e, slot);
    } else {
        stores[e.store_nr as usize].delete(e.rec);
    }
}

/// Stores::free_hash_entry.
fn hash_free_entry(
    stores: &mut [loft::store::Store],
    h: &loft::keys::DbRef,
    e: &loft::keys::DbRef,
    slot: u32,
) {
    if slot == 0 {
        loft::hash::free_entry(h, e, stores);
    } else {
        loft::hash::free_slot(h, slot, stores);
    }
}

/// The hash table and its arena in C (`src/c/loft_hash.h`) are `hash.rs` and `arena.rs`: one
/// seeded sequence of inserts (a key already filed is replaced, as `Stores::insert_record`
/// replaces it), removals, lookups and reservations runs through both on three tables — an
/// integer key, a text key, and one that borrows its entries (stride 0, a linked type's) — and
/// every lookup, the walks in key order and in slot order, and every byte of the store agree —
/// and on a fourth whose first entry is a record it did not stage, which demotes it from an
/// inline table to an arena one — built plain and with `-DLOFT_KEYED_VERIFY`, which checks every
/// one-probe insert against the lookup and the free-slot walk.  Falsified: the load factor, the
/// inline growth, the back-shift, the insertion count, the arena's free list, a SipHash rotation,
/// the text terminator and the replace-in-place insert each fail it; a probe that answers the
/// wrong free bucket, or walks past the duplicate, fails the verified build.
#[test]
fn the_c_hash_table_files_every_entry_where_hash_does() {
    use loft::hash;
    use loft::keys::{Content, DbRef, Key, Str};
    use loft::store::Store;
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let mut seed: u64 = 0x5eed_4a54_0000_0002;
    let mut next = |n: u64| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % n
    };
    let int_key = [Key {
        type_nr: 1,
        position: 0,
        start: 0,
    }];
    let text_key = [Key {
        type_nr: 6,
        position: 0,
        start: 0,
    }];
    let keys: [&[Key]; 4] = [&int_key, &text_key, &int_key, &int_key];
    let strides = [16u32, 16, 0, 16];
    let mut stores = vec![Store::new_in_use_defined(100)];
    let root = stores[0].claim(3);
    let h: Vec<DbRef> = (0..4)
        .map(|t| DbRef {
            store_nr: 0,
            rec: root,
            pos: 8 + 4 * t,
        })
        .collect();
    // A table's seed is drawn when it is made; both sides then take the same one.
    for t in 0..4 {
        let claim = hash::ensure_table(&h[t], strides[t], &mut stores);
        stores[0].set_u32_raw(claim, hash::SEED_FLD, 0x89ab_cdef);
        stores[0].set_u32_raw(claim, hash::SEED_FLD + 4, 0x0123_4567);
    }
    // A record the inline table did not stage: filing it demotes the table to an arena.
    let own = DbRef {
        store_nr: 0,
        rec: stores[0].claim(3),
        pos: 8,
    };
    stores[0].set_int(own.rec, 8, 1_000_000);
    stores[0].set_int(own.rec, 16, 7);
    hash_insert(&mut stores, &h[3], &own, keys[3]);
    let (mut script, mut want) = (String::new(), String::new());
    for _ in 0..6000 {
        let t = next(4) as usize;
        let pick = next(100);
        let k = next(if t == 1 { 200 } else { 300 });
        let name = format!("k{k}");
        if pick < 55 {
            let v = next(1_000_000) as i64;
            let e = if t == 2 {
                let rec = stores[0].claim(3);
                stores[0].set_u32_raw(rec, 4, root);
                DbRef {
                    store_nr: 0,
                    rec,
                    pos: 8,
                }
            } else {
                hash::alloc_entry(&h[t], strides[t], root, &mut stores)
            };
            if t == 1 {
                let text = stores[0].set_str(&name);
                stores[0].set_u32_raw(e.rec, e.pos, text);
            } else {
                stores[0].set_int(e.rec, e.pos, k as i64);
            }
            stores[0].set_int(e.rec, e.pos + 8, v);
            hash_insert(&mut stores, &h[t], &e, keys[t]);
            let _ = writeln!(script, "I {t} {k} {v}");
        } else {
            let key = if t == 1 {
                Content::Str(Str::new(&name))
            } else {
                Content::Long(k as i64)
            };
            let found = hash::find(&h[t], &stores, keys[t], &[key]);
            if pick < 75 {
                if found.rec != 0 {
                    let slot = hash::remove(&h[t], &found, &mut stores, keys[t]);
                    hash_release(&mut stores, &h[t], &found, slot);
                }
                let _ = writeln!(script, "R {t} {k}");
            } else if pick < 97 {
                let _ = writeln!(script, "F {t} {k}");
                let _ = writeln!(want, "{} {}", found.rec, found.pos);
            } else {
                let n = next(400) as i64;
                hash::reserve(&h[t], n, strides[t], &mut stores, keys[t]);
                let _ = writeln!(script, "S {t} {n}");
            }
        }
    }
    for t in 0..4 {
        let _ = writeln!(want, "len {}", hash::count(&h[t], &stores));
        for e in hash::records_sorted(&h[t], &stores, keys[t]) {
            let _ = writeln!(want, "k {} {}", e.rec, e.pos);
        }
        for e in hash::records_by_slot(&h[t], &stores) {
            let _ = writeln!(want, "s {} {}", e.rec, e.pos);
        }
    }
    let store = &stores[0];
    let _ = writeln!(want, "size {}", store.capacity_words());
    let mut fnv: u64 = 0xcbf2_9ce4_8422_2325;
    for w in 0..store.capacity_words() {
        for b in store.read::<u64>(w, 0).to_le_bytes() {
            fnv = (fnv ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    let _ = writeln!(want, "bytes {fnv:016x}");
    let mut c = String::new();
    for part in [
        include_str!("../src/c/loft_os.h"),
        include_str!("../src/c/loft_width.h"),
        include_str!("../src/c/loft_cc.h"),
        include_str!("../src/c/loft_cx.h"),
        include_str!("../src/c/loft_text.h"),
        include_str!("../src/c/loft_store.h"),
        include_str!("../src/c/loft_rt.h"),
        include_str!("../src/c/loft_keys.h"),
        include_str!("../src/c/loft_hash.h"),
        include_str!("../src/c/loft_btree.h"),
        include_str!("../src/c/loft_radix.h"),
        include_str!("../src/c/loft_radix_walk.h"),
        include_str!("../src/c/loft_radix_db.h"),
    ] {
        c.push_str(part);
    }
    c.push_str(
        r#"
static void loft_init(loft_cx *cx) { (void) cx; }
static const loft_tdesc T[1] = { { LOFT_T_STRUCT, 16, 0, 0, 0, 0, 0, 0, 0, 0 } };
static const loft_key K_INT[1] = { { 1, 0, 0 } };
static const loft_key K_TEXT[1] = { { 6, 0, 0 } };

int main(int argc, char **argv) {
    loft_cx *cx = &loft_main_cx;
    static loft_store_t st;
    st.size = 100;
    st.buf = (uint8_t *) calloc(st.size, 8);
    st.defined = 1;
    st.live = 1;
    loft_st_init(cx, &st);
    cx->stores = &st;
    cx->nstores = 1;
    const loft_key *keys[4] = { K_INT, K_TEXT, K_INT, K_INT };
    uint32_t strides[4] = { 16, 16, 0, 16 };
    uint32_t root = loft_st_claim(cx, &st, 3);
    loft_ref h[4];
    for (int t = 0; t < 4; t++) {
        h[t].store_nr = 0;
        h[t].rec = root;
        h[t].pos = 8 + 4 * (uint32_t) t;
        loft_h_write_seed(cx, &st, loft_h_ensure_table(cx, h[t], strides[t]), UINT64_C(0x0123456789abcdef));
    }
    loft_ref own = { 0, 0, 8 };
    own.rec = loft_st_claim(cx, &st, 3);
    int64_t own_key = 1000000, own_value = 7;
    memcpy(loft_at(cx, &st, own.rec, 8), &own_key, 8);
    memcpy(loft_at(cx, &st, own.rec, 16), &own_value, 8);
    (void) loft_hash_insert(cx, T, 0, h[3], own, K_INT, 1, 0);
    FILE *f = fopen(argv[argc - 1], "r");
    char op;
    unsigned t, k;
    long long v;
    while (fscanf(f, " %c %u", &op, &t) == 2) {
        char name[32];
        int len;
        if (op == 'S') {
            if (fscanf(f, "%lld", &v) != 1) return 2;
            loft_h_reserve(cx, h[t], v, strides[t], keys[t], 1);
            continue;
        }
        if (fscanf(f, "%u", &k) != 1) return 2;
        len = sprintf(name, "k%u", k);
        if (op == 'I') {
            if (fscanf(f, "%lld", &v) != 1) return 2;
            loft_ref e = loft_hash_entry(cx, h[t], 16, t == 2);
            if (t == 1) {
                uint32_t text = loft_st_claim(cx, &st, (uint32_t) (len + 15) / 8);
                loft_set_u32(cx, &st, text, 4, (uint32_t) len);
                memcpy(loft_at(cx, &st, text, 8), name, (size_t) len);
                loft_set_u32(cx, &st, e.rec, e.pos, text);
            } else {
                int64_t kk = k;
                memcpy(loft_at(cx, &st, e.rec, e.pos), &kk, 8);
            }
            int64_t vv = v;
            memcpy(loft_at(cx, &st, e.rec, e.pos + 8), &vv, 8);
            (void) loft_hash_insert(cx, T, 0, h[t], e, keys[t], 1, 0);
            continue;
        }
        loft_kv kv = t == 1 ? loft_kv_text(cx, loft_lit(cx, name, (size_t) len)) : loft_kv_int(cx, k);
        loft_ref found = loft_h_find(cx, h[t], keys[t], &kv, 1);
        if (op == 'R') {
            if (found.rec != 0) loft_hash_remove(cx, T, 0, h[t], found, keys[t], 1, 0);
        } else {
            printf("%u %u\n", found.rec, found.pos);
        }
    }
    for (int t = 0; t < 4; t++) {
        uint32_t n;
        printf("len %lld\n", (long long) loft_hash_len(cx, h[t]));
        for (int by_slot = 0; by_slot < 2; by_slot++) {
            loft_ref *e = loft_hash_refs(cx, h[t], keys[t], 1, by_slot, &n);
            for (uint32_t i = 0; i < n; i++) printf("%c %u %u\n", by_slot ? 's' : 'k', e[i].rec, e[i].pos);
            free(e);
        }
    }
    printf("size %u\n", st.size);
    uint64_t fnv = UINT64_C(0xcbf29ce484222325);
    for (size_t i = 0; i < (size_t) st.size * 8; i++) fnv = (fnv ^ st.buf[i]) * UINT64_C(0x100000001b3);
    printf("bytes %016llx\n", (unsigned long long) fnv);
    return 0;
}
"#,
    );
    let dir = scratch("hash");
    let (src, ops, exe) = (dir.join("hash.c"), dir.join("ops.txt"), dir.join("hash"));
    fa::write(&src, &c).expect("write C");
    fa::write(&ops, &script).expect("write ops");
    // Built twice: plain, and with `LOFT_KEYED_VERIFY` checking every one-probe insert against the
    // lookup and the free-slot walk (@PLN206 P0b) — the arena tables here are where it runs.
    for verify in [false, true] {
        let exe = if verify {
            dir.join("hash-verify")
        } else {
            exe.clone()
        };
        let cc = loft::platform::process::harness_command("cc")
            .args([
                "-std=c11",
                "-O2",
                "-pedantic",
                "-Werror",
                "-Wno-unused-function",
            ])
            .args(verify.then_some("-DLOFT_KEYED_VERIFY"))
            .arg(&src)
            .arg("-o")
            .arg(&exe)
            .output()
            .expect("run cc");
        assert!(
            cc.status.success(),
            "cc rejected loft_hash.h:\n{}",
            String::from_utf8_lossy(&cc.stderr)
        );
        let out = loft::platform::process::harness_command(&exe)
            .arg(&ops)
            .output()
            .expect("run the hash program");
        let got = String::from_utf8_lossy(&out.stdout);
        if let Some((i, (w, g))) = want
            .lines()
            .zip(got.lines())
            .enumerate()
            .find(|(_, (w, g))| w != g)
        {
            panic!("line {i}: hash.rs answers {w:?}, the C {g:?}");
        }
        assert_eq!(
            got.lines().count(),
            want.lines().count(),
            "the C stopped early: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// The index in C (`src/c/loft_btree.h`) is `btree.rs`: one seeded sequence of inserts (a key
/// already filed displaces its record, as `Stores::insert_record` does), removals, exact and
/// partial lookups and bounded walks runs through both on three indexes — an integer key, a text
/// key whose values share prefixes (the nodes' prefixes, kept on ties), and a two-part key whose
/// first part descends (the descent that compares records) — and every answer, every walk and
/// every byte of the store agree.  Falsified: the rebalance threshold, both split points, the
/// prefix taken on ties, a descending part, a merge that keeps its node, the lookup below a key
/// and the arena's growth each fail it.  (A place that refits without forcing is no mutant: a key
/// outside a node's prefix lands at its edge, so the shared prefix shrinks and the refit runs.)
#[test]
fn the_c_index_files_every_record_where_btree_does() {
    use loft::btree;
    use loft::keys::{Content, DbRef, Key, Str};
    use loft::store::Store;
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let mut seed: u64 = 0x5eed_b7ee_0000_0003;
    let mut next = |n: u64| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % n
    };
    let key = |type_nr: i8, position: u16| Key {
        type_nr,
        position,
        start: 0,
    };
    let int_key = [key(1, 0)];
    let text_key = [key(6, 0)];
    let pair_key = [key(-1, 8), key(1, 0)];
    let keys: [&[Key]; 3] = [&int_key, &text_key, &pair_key];
    let mut stores = vec![Store::new_in_use_defined(100)];
    let root = stores[0].claim(3);
    let ix: Vec<DbRef> = (0..3)
        .map(|t| DbRef {
            store_nr: 0,
            rec: root,
            pos: 8 + 4 * t,
        })
        .collect();
    // Three kinds of name: short ones, ones sharing a prefix longer than a node keeps, and ones
    // whose first eight bytes a third of them share (a node's ties between a quarter and half).
    let name = |k: u64| {
        if k.is_multiple_of(7) {
            format!("k{k}")
        } else if k.is_multiple_of(3) {
            format!("a-long-shared-prefix-of-names-{k:05}")
        } else {
            format!("p{:07}x{k}", k / 2)
        }
    };
    // The key values of record key `k` in index `t`, as a lookup takes them.
    let values = |t: usize, k: u64, parts: usize| -> Vec<Content> {
        match t {
            0 => vec![Content::Long(k as i64)],
            1 => vec![Content::Str(Str::new(Box::leak(name(k).into_boxed_str())))],
            _ => [Content::Long((k % 10) as i64), Content::Long(k as i64)][..parts].to_vec(),
        }
    };
    let (mut script, mut want) = (String::new(), String::new());
    for _ in 0..6000 {
        let t = next(3) as usize;
        let pick = next(100);
        let k = next(400);
        if pick < 50 {
            let rec = stores[0].claim(3);
            stores[0].set_u32_raw(rec, 4, root);
            if t == 1 {
                let text = stores[0].set_str(&name(k));
                stores[0].set_u32_raw(rec, 8, text);
            } else {
                stores[0].set_int(rec, 8, k as i64);
            }
            stores[0].set_int(rec, 16, (k % 10) as i64);
            // Stores::insert_record's index arm: a refused add names the record it keeps.
            let dup = btree::add(&ix[t], rec, &mut stores, keys[t]);
            if dup != 0 {
                btree::remove(&ix[t], dup, &mut stores, keys[t]);
                stores[0].delete(dup);
                btree::add(&ix[t], rec, &mut stores, keys[t]);
            }
            let _ = writeln!(script, "I {t} {k}");
        } else if pick < 70 {
            let found = btree::find_exact(&ix[t], &stores, keys[t], &values(t, k, 2));
            if found != 0 {
                btree::remove(&ix[t], found, &mut stores, keys[t]);
                stores[0].delete(found);
            }
            let _ = writeln!(script, "R {t} {k}");
        } else if pick < 85 {
            let found = btree::find_exact(&ix[t], &stores, keys[t], &values(t, k, 2));
            let below = btree::find_record(&ix[t], true, &stores, keys[t], &values(t, k, 1));
            let _ = writeln!(script, "F {t} {k}");
            let _ = writeln!(want, "{found} {below}");
        } else {
            let till = k + next(60);
            let ex = next(2) == 1;
            let walk = btree::range(
                &ix[t],
                &stores,
                keys[t],
                &values(t, k, 1),
                &values(t, till, 1),
                ex,
            );
            let _ = writeln!(script, "W {t} {k} {till} {}", u8::from(ex));
            let mut line = String::from("w");
            if let Some((low, high)) = walk {
                let mut p = low;
                loop {
                    let _ = write!(line, " {}", btree::record(&ix[t], &stores, p));
                    if p == high || p == 0 {
                        break;
                    }
                    p = btree::next(&ix[t], &stores, p);
                }
            }
            let _ = writeln!(want, "{line}");
        }
    }
    for one in &ix {
        let all = btree::records(one, &stores);
        let _ = writeln!(
            want,
            "len {} {}",
            btree::count(one, &stores),
            all.iter().map(u32::to_string).collect::<Vec<_>>().join(" ")
        );
    }
    let store = &stores[0];
    let _ = writeln!(want, "size {}", store.capacity_words());
    let mut fnv: u64 = 0xcbf2_9ce4_8422_2325;
    for w in 0..store.capacity_words() {
        for b in store.read::<u64>(w, 0).to_le_bytes() {
            fnv = (fnv ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    let _ = writeln!(want, "bytes {fnv:016x}");
    let mut c = String::new();
    for part in [
        include_str!("../src/c/loft_os.h"),
        include_str!("../src/c/loft_width.h"),
        include_str!("../src/c/loft_cc.h"),
        include_str!("../src/c/loft_cx.h"),
        include_str!("../src/c/loft_text.h"),
        include_str!("../src/c/loft_store.h"),
        include_str!("../src/c/loft_rt.h"),
        include_str!("../src/c/loft_keys.h"),
        include_str!("../src/c/loft_hash.h"),
        include_str!("../src/c/loft_btree.h"),
        include_str!("../src/c/loft_radix.h"),
        include_str!("../src/c/loft_radix_walk.h"),
        include_str!("../src/c/loft_radix_db.h"),
    ] {
        c.push_str(part);
    }
    c.push_str(
        r#"
static void loft_init(loft_cx *cx) { (void) cx; }
static const loft_tdesc T[1] = { { LOFT_T_STRUCT, 24, 0, 0, 0, 0, 0, 0, 0, 0 } };
static const loft_key K_INT[1] = { { 1, 0, 0 } };
static const loft_key K_TEXT[1] = { { 6, 0, 0 } };
static const loft_key K_PAIR[2] = { { -1, 8, 0 }, { 1, 0, 0 } };
static loft_store_t st;

static int name_of(char *out, unsigned k) {
    if (k % 7 == 0) return sprintf(out, "k%u", k);
    if (k % 3 == 0) return sprintf(out, "a-long-shared-prefix-of-names-%05u", k);
    return sprintf(out, "p%07ux%u", k / 2, k);
}

static int values(loft_cx *cx, int t, unsigned k, int parts, char *buf, loft_kv *kv) {
    if (t == 0) { kv[0] = loft_kv_int(cx, k); return 1; }
    if (t == 1) { int len = name_of(buf, k); kv[0] = loft_kv_text(cx, loft_lit(cx, buf, (size_t) len)); return 1; }
    kv[0] = loft_kv_int(cx, k % 10);
    kv[1] = loft_kv_int(cx, k);
    return parts;
}

int main(int argc, char **argv) {
    loft_cx *cx = &loft_main_cx;
    st.size = 100;
    st.buf = (uint8_t *) calloc(st.size, 8);
    st.defined = 1;
    st.live = 1;
    loft_st_init(cx, &st);
    cx->stores = &st;
    cx->nstores = 1;
    const loft_key *keys[3] = { K_INT, K_TEXT, K_PAIR };
    int nks[3] = { 1, 1, 2 };
    uint32_t root = loft_st_claim(cx, &st, 3);
    loft_ref ix[3];
    for (int t = 0; t < 3; t++) {
        ix[t].store_nr = 0;
        ix[t].rec = root;
        ix[t].pos = 8 + 4 * (uint32_t) t;
    }
    FILE *f = fopen(argv[argc - 1], "r");
    char op;
    unsigned t, k, till, ex;
    while (fscanf(f, " %c %u %u", &op, &t, &k) == 3) {
        char buf[64], buf2[64];
        loft_kv kv[2], kv2[2];
        if (op == 'I') {
            loft_ref e = { 0, loft_st_claim(cx, &st, 3), 8 };
            loft_set_u32(cx, &st, e.rec, 4, root);
            if (t == 1) {
                int len = name_of(buf, k);
                uint32_t text = loft_st_claim(cx, &st, (uint32_t) (len + 15) / 8);
                loft_set_u32(cx, &st, text, 4, (uint32_t) len);
                memcpy(loft_at(cx, &st, text, 8), buf, (size_t) len);
                loft_set_u32(cx, &st, e.rec, 8, text);
            } else {
                int64_t kk = k;
                memcpy(loft_at(cx, &st, e.rec, 8), &kk, 8);
            }
            int64_t vv = k % 10;
            memcpy(loft_at(cx, &st, e.rec, 16), &vv, 8);
            (void) loft_ix_insert(cx, T, 0, ix[t], e, keys[t], nks[t], 0);
        } else if (op == 'R') {
            int n = values(cx, (int) t, k, 2, buf, kv);
            loft_ref found = loft_ix_find(cx, ix[t], keys[t], nks[t], kv, n);
            if (found.rec != 0) loft_ix_remove(cx, T, 0, ix[t], found, keys[t], nks[t], 0);
        } else if (op == 'F') {
            int n = values(cx, (int) t, k, 2, buf, kv);
            uint32_t found = loft_bt_find_exact(cx, ix[t], keys[t], nks[t], kv, n);
            n = values(cx, (int) t, k, 1, buf, kv);
            uint32_t below = loft_bt_record(cx, ix[t], loft_bt_find(cx, ix[t], 1, keys[t], nks[t], kv, n));
            printf("%u %u\n", found, below);
        } else {
            uint32_t low, high;
            if (fscanf(f, "%u %u", &till, &ex) != 2) return 2;
            int n = values(cx, (int) t, k, 1, buf, kv);
            int n2 = values(cx, (int) t, till, 1, buf2, kv2);
            printf("w");
            if (loft_bt_range(cx, ix[t], keys[t], nks[t], kv, n, kv2, n2, (int) ex, &low, &high)) {
                for (uint32_t p = low;;) {
                    printf(" %u", loft_bt_record(cx, ix[t], p));
                    if (p == high || p == 0) break;
                    p = loft_bt_next(cx, ix[t], p);
                }
            }
            printf("\n");
        }
    }
    for (int t = 0; t < 3; t++) {
        uint32_t n;
        uint32_t *all = loft_bt_records(cx, ix[t], &n);
        printf("len %u", loft_bt_len(cx, ix[t]));
        for (uint32_t i = 0; i < n; i++) printf(" %u", all[i]);
        printf("\n");
        free(all);
    }
    printf("size %u\n", st.size);
    uint64_t fnv = UINT64_C(0xcbf29ce484222325);
    for (size_t i = 0; i < (size_t) st.size * 8; i++) fnv = (fnv ^ st.buf[i]) * UINT64_C(0x100000001b3);
    printf("bytes %016llx\n", (unsigned long long) fnv);
    return 0;
}
"#,
    );
    let dir = scratch("btree");
    let (src, ops, exe) = (dir.join("btree.c"), dir.join("ops.txt"), dir.join("btree"));
    fa::write(&src, &c).expect("write C");
    fa::write(&ops, &script).expect("write ops");
    let cc = loft::platform::process::harness_command("cc")
        .args([
            "-std=c11",
            "-O2",
            "-pedantic",
            "-Werror",
            "-Wno-unused-function",
        ])
        .arg(&src)
        .arg("-o")
        .arg(&exe)
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "cc rejected loft_btree.h:\n{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let out = loft::platform::process::harness_command(&exe)
        .arg(&ops)
        .output()
        .expect("run the index program");
    let got = String::from_utf8_lossy(&out.stdout);
    if let Some((i, (w, g))) = want
        .lines()
        .zip(got.lines())
        .enumerate()
        .find(|(_, (w, g))| w != g)
    {
        panic!("line {i}: btree.rs answers {w:?}, the C {g:?}");
    }
    assert_eq!(
        got.lines().count(),
        want.lines().count(),
        "the C stopped early: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The spatial and trie collections in C (`src/c/loft_radix.h`) are `radix_tree.rs` under
/// `radix_db.rs`' Morton oracle and `trie_db.rs`' text oracle: one seeded sequence of point
/// inserts and removals, word inserts (a repeated word displaces its record, as
/// `Stores::insert_record` does for a trie) and removals, lookups, outward walks, box walks and
/// prefix walks runs through both, and every answer, both trees' order and every byte of the
/// store agree.  Points repeat, so records share a cell and differ only in their id suffix.
/// Falsified: the terminator width, the axis interleave, the coordinate sign flip, the outward
/// walk's tie, the tree growth, the free-node list, BIGMIN's low update, the seek's step past,
/// the sibling's parent link and the trie's displacement each fail it.
#[test]
fn the_c_trees_place_every_record_where_radix_tree_does() {
    use loft::keys::{Content, DbRef, Key, Str};
    use loft::store::Store;
    use loft::{radix_db, trie_db};
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let mut seed: u64 = 0x5eed_7ad1_0000_0004;
    let mut next = |n: u64| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % n
    };
    let key = |type_nr: i8, position: u16| Key {
        type_nr,
        position,
        start: 0,
    };
    let axes = [key(1, 0), key(1, 8)];
    let word_key = [key(6, 0)];
    let mut stores = vec![Store::new_in_use_defined(100)];
    let root = stores[0].claim(3);
    let pts = DbRef {
        store_nr: 0,
        rec: root,
        pos: 8,
    };
    let words = DbRef {
        store_nr: 0,
        rec: root,
        pos: 12,
    };
    // Coordinates from -20..20 so the sign bit and shared cells both occur; words with shared
    // prefixes, so prefix walks and the terminator ordering ("ab" before "abc") both occur.
    let word = |k: u64| match k % 3 {
        0 => format!("w{}", k / 3),
        1 => format!("w{}x", k / 3),
        _ => format!("prefix{k}"),
    };
    let text = |w: String| Content::Str(Str::new(Box::leak(w.into_boxed_str())));
    let point = |x: i64, y: i64| [Content::Long(x), Content::Long(y)];
    let ids = |recs: Vec<u32>| recs.iter().map(|r| format!(" {r}")).collect::<String>();
    let (mut script, mut want) = (String::new(), String::new());
    for _ in 0..5000 {
        let pick = next(100);
        let (x, y) = (next(40) as i64 - 20, next(40) as i64 - 20);
        let k = next(150);
        if pick < 30 {
            let rec = stores[0].claim(3);
            stores[0].set_u32_raw(rec, 4, root);
            stores[0].set_int(rec, 8, x);
            stores[0].set_int(rec, 16, y);
            radix_db::add(
                &pts,
                &DbRef {
                    store_nr: 0,
                    rec,
                    pos: 8,
                },
                &mut stores,
                &axes,
            );
            let _ = writeln!(script, "P {x} {y}");
        } else if pick < 40 {
            let found = radix_db::find(&pts, &stores, &axes, &point(x, y));
            if found.rec != 0 {
                radix_db::remove(&pts, &found, &mut stores, &axes);
                stores[0].delete(found.rec);
            }
            let _ = writeln!(script, "Q {x} {y}");
        } else if pick < 65 {
            let rec = stores[0].claim(2);
            stores[0].set_u32_raw(rec, 4, root);
            let t = stores[0].set_str(&word(k));
            stores[0].set_u32_raw(rec, 8, t);
            let e = DbRef {
                store_nr: 0,
                rec,
                pos: 8,
            };
            // Stores::dedup_keyed for a trie: the record under the word goes first.
            let existing = trie_db::find(&words, &stores, &word_key, &[text(word(k))]);
            if existing.rec != 0 && existing.rec != rec {
                trie_db::remove(&words, &existing, &mut stores, &word_key);
                stores[0].delete(existing.rec);
            }
            trie_db::add(&words, &e, &mut stores, &word_key);
            let _ = writeln!(script, "T {k}");
        } else if pick < 72 {
            let found = trie_db::find(&words, &stores, &word_key, &[text(word(k))]);
            if found.rec != 0 {
                trie_db::remove(&words, &found, &mut stores, &word_key);
                stores[0].delete(found.rec);
            }
            let _ = writeln!(script, "U {k}");
        } else if pick < 82 {
            let p = radix_db::find(&pts, &stores, &axes, &point(x, y)).rec;
            let w = trie_db::find(&words, &stores, &word_key, &[text(word(k))]).rec;
            let _ = writeln!(script, "F {x} {y} {k}");
            let _ = writeln!(want, "{p} {w}");
        } else if pick < 88 {
            let lim = next(12);
            let near = radix_db::near_range(&pts, &stores, &axes, &[x, y], Some(lim as usize));
            let _ = writeln!(script, "N {x} {y} {lim}");
            let _ = writeln!(want, "n{}", ids(near));
        } else if pick < 94 {
            let (tx, ty) = (x + next(15) as i64 - 3, y + next(15) as i64 - 3);
            let found = radix_db::box_range(&pts, &stores, &axes, &[x, y], &[tx, ty], None);
            let _ = writeln!(script, "B {x} {y} {tx} {ty}");
            let _ = writeln!(want, "b{}", ids(found));
        } else {
            let pre = word(k);
            let pre = &pre[..pre.len().min(1 + next(3) as usize)];
            let found = trie_db::prefix(&words, &stores, &word_key, pre.as_bytes(), None);
            let _ = writeln!(script, "X {pre}");
            let _ = writeln!(want, "x{}", ids(found));
        }
    }
    let _ = writeln!(want, "p{}", ids(radix_db::records(&pts, &stores)));
    let _ = writeln!(want, "t{}", ids(trie_db::records(&words, &stores)));
    let store = &stores[0];
    let _ = writeln!(want, "size {}", store.capacity_words());
    let mut fnv: u64 = 0xcbf2_9ce4_8422_2325;
    for w in 0..store.capacity_words() {
        for b in store.read::<u64>(w, 0).to_le_bytes() {
            fnv = (fnv ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    let _ = writeln!(want, "bytes {fnv:016x}");
    let mut c = String::new();
    for part in [
        include_str!("../src/c/loft_os.h"),
        include_str!("../src/c/loft_width.h"),
        include_str!("../src/c/loft_cc.h"),
        include_str!("../src/c/loft_cx.h"),
        include_str!("../src/c/loft_text.h"),
        include_str!("../src/c/loft_store.h"),
        include_str!("../src/c/loft_rt.h"),
        include_str!("../src/c/loft_keys.h"),
        include_str!("../src/c/loft_hash.h"),
        include_str!("../src/c/loft_btree.h"),
        include_str!("../src/c/loft_radix.h"),
        include_str!("../src/c/loft_radix_walk.h"),
        include_str!("../src/c/loft_radix_db.h"),
    ] {
        c.push_str(part);
    }
    c.push_str(
        r#"
static void loft_init(loft_cx *cx) { (void) cx; }
static const loft_tdesc T[1] = { { LOFT_T_STRUCT, 16, 0, 0, 0, 0, 0, 0, 0, 0 } };
static const loft_key K_AXES[2] = { { 1, 0, 0 }, { 1, 8, 0 } };
static const loft_key K_WORD[1] = { { 6, 0, 0 } };
static loft_store_t st;

static int word_of(char *out, unsigned k) {
    if (k % 3 == 0) return sprintf(out, "w%u", k / 3);
    if (k % 3 == 1) return sprintf(out, "w%ux", k / 3);
    return sprintf(out, "prefix%u", k);
}

/* `n` is read through its address, after `r`'s call wrote it: C leaves the order the arguments
 * of one call are evaluated in unspecified, and x86-64 gcc read a stale count first. */
static void ids(const char *tag, uint32_t *r, const uint32_t *n) {
    printf("%s", tag);
    for (uint32_t i = 0; i < *n; i++) printf(" %u", r[i]);
    printf("\n");
    free(r);
}

int main(int argc, char **argv) {
    loft_cx *cx = &loft_main_cx;
    st.size = 100;
    st.buf = (uint8_t *) calloc(st.size, 8);
    st.defined = 1;
    st.live = 1;
    loft_st_init(cx, &st);
    cx->stores = &st;
    cx->nstores = 1;
    uint32_t root = loft_st_claim(cx, &st, 3);
    loft_ref pts = { 0, root, 8 }, words = { 0, root, 12 };
    FILE *f = fopen(argv[argc - 1], "r");
    char op, buf[64];
    long long x, y, tx, ty;
    unsigned k, lim;
    uint32_t n;
    while (fscanf(f, " %c", &op) == 1) {
        if (op == 'P' || op == 'Q') {
            if (fscanf(f, "%lld %lld", &x, &y) != 2) return 2;
            if (op == 'P') {
                loft_ref e = { 0, loft_st_claim(cx, &st, 3), 8 };
                int64_t xx = x, yy = y;
                loft_set_u32(cx, &st, e.rec, 4, root);
                memcpy(loft_at(cx, &st, e.rec, 8), &xx, 8);
                memcpy(loft_at(cx, &st, e.rec, 16), &yy, 8);
                (void) loft_rx_insert_record(cx, T, 0, pts, e, K_AXES, 2, 0, 0);
            } else {
                loft_kv kv[2] = { loft_kv_int(cx, x), loft_kv_int(cx, y) };
                loft_ref found = loft_rx_find(cx, pts, K_AXES, 2, 0, kv, 2);
                if (found.rec != 0) loft_rx_remove_owned(cx, T, 0, pts, found, K_AXES, 2, 0, 0);
            }
        } else if (op == 'T' || op == 'U') {
            if (fscanf(f, "%u", &k) != 1) return 2;
            int len = word_of(buf, k);
            if (op == 'T') {
                loft_ref e = { 0, loft_st_claim(cx, &st, 2), 8 };
                loft_set_u32(cx, &st, e.rec, 4, root);
                uint32_t t = loft_st_claim(cx, &st, (uint32_t) (len + 15) / 8);
                loft_set_u32(cx, &st, t, 4, (uint32_t) len);
                memcpy(loft_at(cx, &st, t, 8), buf, (size_t) len);
                loft_set_u32(cx, &st, e.rec, 8, t);
                (void) loft_rx_insert_record(cx, T, 0, words, e, K_WORD, 1, 1, 0);
            } else {
                loft_kv kv = loft_kv_text(cx, loft_lit(cx, buf, (size_t) len));
                loft_ref found = loft_rx_find(cx, words, K_WORD, 1, 1, &kv, 1);
                if (found.rec != 0) loft_rx_remove_owned(cx, T, 0, words, found, K_WORD, 1, 1, 0);
            }
        } else if (op == 'F') {
            if (fscanf(f, "%lld %lld %u", &x, &y, &k) != 3) return 2;
            loft_kv kv[2] = { loft_kv_int(cx, x), loft_kv_int(cx, y) };
            int len = word_of(buf, k);
            loft_kv kw = loft_kv_text(cx, loft_lit(cx, buf, (size_t) len));
            printf("%u %u\n", loft_rx_find(cx, pts, K_AXES, 2, 0, kv, 2).rec, loft_rx_find(cx, words, K_WORD, 1, 1, &kw, 1).rec);
        } else if (op == 'N') {
            if (fscanf(f, "%lld %lld %u", &x, &y, &lim) != 3) return 2;
            int64_t from[2] = { x, y };
            ids("n", loft_rx_near(cx, pts, K_AXES, 2, from, lim, &n), &n);
        } else if (op == 'B') {
            if (fscanf(f, "%lld %lld %lld %lld", &x, &y, &tx, &ty) != 4) return 2;
            int64_t from[2] = { x, y }, till[2] = { tx, ty };
            ids("b", loft_rx_box(cx, pts, K_AXES, 2, from, till, SIZE_MAX, &n), &n);
        } else if (op == 'X') {
            if (fscanf(f, "%63s", buf) != 1) return 2;
            ids("x", loft_rx_prefix(cx, words, K_WORD, loft_lit(cx, buf, strlen(buf)), SIZE_MAX, &n), &n);
        }
    }
    ids("p", loft_rx_records(cx, pts, &n), &n);
    ids("t", loft_rx_records(cx, words, &n), &n);
    printf("size %u\n", st.size);
    uint64_t fnv = UINT64_C(0xcbf29ce484222325);
    for (size_t i = 0; i < (size_t) st.size * 8; i++) fnv = (fnv ^ st.buf[i]) * UINT64_C(0x100000001b3);
    printf("bytes %016llx\n", (unsigned long long) fnv);
    return 0;
}
"#,
    );
    let dir = scratch("radix");
    let (src, ops, exe) = (dir.join("radix.c"), dir.join("ops.txt"), dir.join("radix"));
    fa::write(&src, &c).expect("write C");
    fa::write(&ops, &script).expect("write ops");
    let cc = loft::platform::process::harness_command("cc")
        .args([
            "-std=c11",
            "-O2",
            "-pedantic",
            "-Werror",
            "-Wno-unused-function",
        ])
        .arg(&src)
        .arg("-o")
        .arg(&exe)
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "cc rejected loft_radix.h:\n{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let out = loft::platform::process::harness_command(&exe)
        .arg(&ops)
        .output()
        .expect("run the tree program");
    let got = String::from_utf8_lossy(&out.stdout);
    if let Some((i, (w, g))) = want
        .lines()
        .zip(got.lines())
        .enumerate()
        .find(|(_, (w, g))| w != g)
    {
        panic!("line {i}: radix_tree.rs answers {w:?}, the C {g:?}");
    }
    assert_eq!(
        got.lines().count(),
        want.lines().count(),
        "the C stopped early: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The program a store image is written and read with: every collection kind in one root, its
/// reader rendering the loaded value whole (a walk by type, never the raw buffer) and querying
/// each kind — a lookup, an outward spatial walk, a trie prefix walk.
const IMAGE_PROGRAM: &str = r#"struct Rec { id: integer, val: integer, name: text }
struct Pt { x: integer, y: integer, tag: text }
struct Ix { tag: text, z: integer }
struct Wd { word: text, n: integer }
struct Tw { word: text, n: integer }
struct Sv { n: integer, s: text }
struct W { recs: hash<Rec[id]>, ix: index<Ix[tag]>, pts: spatial<Pt[x, y]>, all: vector<Wd>, t: trie<Tw[word]>, s: sorted<Sv[n]> }

fn main() {
  path = env_variable("LOFT_PERSIST_TEST_PATH");
  mode = env_variable("LOFT_PERSIST_TEST_MODE");
  w = W {};
  if mode == "write" {
    for i in 0..60 {
      w.recs += Rec { id: i * 7 % 53, val: i, name: "r{i % 9}" };
      w.ix += Ix { tag: "k{i}", z: -i };
      w.pts += Pt { x: i % 5 - 2, y: i / 5, tag: "p{i}" };
      w.all += [Wd { word: "w{i}", n: i }];
      w.t += Tw { word: "word{i % 17}x{i}", n: i };
      w.s += Sv { n: 100 - i, s: "s{i}" };
    }
    if !store_persist_copy(w, path) { println("FAIL write"); return }
    small: hash<Rec[id]> = [Rec { id: 1, val: 2, name: "one" }, Rec { id: 3, val: 4, name: "three" }];
    if !store_persist_copy(small, "{path}.small") { println("FAIL small"); return }
    println("written");
  } else {
    if !store_load(w, path) { println("FAIL load"); return }
    small: hash<Rec[id]> = [];
    if !store_load(small, "{path}.small") { println("FAIL small"); return }
    println("{w}");
    sm = "";
    for r in small { sm += "{r.id}:{r.val}:{r.name} "; }
    println("small {sm}");
    println("lookups {w.recs[13].name} {w.ix["k7"].z} {w.t["word3x20"].n} {len(w.pts)} {len(w.s)}");
    out = "";
    for p in w.pts[(0, 3)..:4] { out += "{p.tag} "; }
    println("near {out}");
    pre = "";
    for t in w.t["word1"..] { pre += "{t.n} "; }
    println("prefix {pre}");
  }
}
"#;

/// A program written as C, beside the loft binary: run as each backend it is crossed on — the
/// interpreter, the C, and `--native` where `rustc` is on PATH — with the image test's mode and
/// path in its environment and a fixed hash seed, so a hash image is byte-reproducible.
struct Crossed {
    loft: &'static str,
    src: std::path::PathBuf,
    exe: std::path::PathBuf,
    backends: Vec<&'static str>,
}

impl Crossed {
    /// `None` when there is no `cc` on PATH.
    fn new(tag: &str, program: &str) -> Option<Crossed> {
        if !have_cc() {
            eprintln!("skipped: no cc on PATH");
            return None;
        }
        let loft = env!("CARGO_BIN_EXE_loft");
        let dir = scratch(tag);
        let src = dir.join("rw.loft");
        fa::write(&src, program).expect("write program");
        let (c_src, exe) = (dir.join("rw.c"), dir.join("rw"));
        let emit = loft::platform::process::harness_command(loft)
            .arg("--emit-c")
            .arg(&c_src)
            .arg(&src)
            .output()
            .expect("run loft --emit-c");
        assert!(
            emit.status.success(),
            "emit: {}",
            String::from_utf8_lossy(&emit.stderr)
        );
        let cc = loft::platform::process::harness_command("cc")
            .args(["-std=c11", "-O1", "-w"])
            .arg(&c_src)
            .arg("-o")
            .arg(&exe)
            .arg("-lm")
            .args(unit_links(&c_src))
            .output()
            .expect("run cc");
        assert!(
            cc.status.success(),
            "cc: {}",
            String::from_utf8_lossy(&cc.stderr)
        );
        let backends = vec!["interpret", "c"];
        Some(Crossed {
            loft,
            src,
            exe,
            backends,
        })
    }

    fn dir(&self) -> &std::path::Path {
        self.src.parent().expect("the program's directory")
    }

    fn run(&self, backend: &str, mode: &str, path: &std::path::Path) -> String {
        let mut cmd = if backend == "c" {
            loft::platform::process::harness_command(&self.exe)
        } else {
            let mut c = loft::platform::process::harness_command(self.loft);
            c.arg(format!("--{backend}")).arg(&self.src);
            c
        };
        let out = cmd
            .env("LOFT_PERSIST_TEST_MODE", mode)
            .env("LOFT_PERSIST_TEST_PATH", path)
            .env("LOFT_HASH_SEED", "0x0123456789abcdef")
            .env("LOFT_TIMEOUT", "300")
            .output()
            .expect("run a backend");
        String::from_utf8_lossy(&out.stdout).into_owned()
    }
}

/// The owner's acceptance for the image (@PLN200 B5 step (e)): a store file written by any
/// backend is read by every backend — the interpreter and the C — and each reader renders the
/// same data.  The C's image is the interpreter's, byte for byte (a fixed hash seed; the sidecar's slot line names each writer's own scratch).
#[test]
fn a_store_image_crosses_every_backend() {
    let Some(x) = Crossed::new("image", IMAGE_PROGRAM) else {
        return;
    };
    let (dir, backends) = (x.dir(), &x.backends);
    let run = |backend: &str, mode: &str, path: &std::path::Path| x.run(backend, mode, path);
    for w in backends {
        assert_eq!(
            run(w, "write", &dir.join(format!("{w}.store"))),
            "written\n",
            "{w} writes"
        );
    }
    let want = run("interpret", "load", &dir.join("interpret.store"));
    assert!(
        want.contains("lookups r8 -7 20 60 60"),
        "the reader answers: {want}"
    );
    assert!(
        want.contains("small 1:2:one 3:4:three"),
        "the small store reads back: {want}"
    );
    for w in backends {
        for r in backends {
            let got = run(r, "load", &dir.join(format!("{w}.store")));
            assert_eq!(got, want, "{r} reading {w}'s image");
        }
    }
    // Both images — one past the image floor, one padded up to it — and the sidecars, whose
    // one line that may differ names the slot each writer's scratch store took.
    let read = |name: String| fa::read(dir.join(name)).expect("read a written file");
    for suffix in ["store", "store.small"] {
        assert_eq!(
            read(format!("c.{suffix}")),
            read(format!("interpret.{suffix}")),
            "the C's {suffix} image is the interpreter's"
        );
        let sidecar = |w: &str| -> String {
            String::from_utf8_lossy(&read(format!("{w}.{suffix}.dschema")))
                .lines()
                .map(|l| if l.starts_with("slot=") { "slot=" } else { l })
                .collect::<Vec<_>>()
                .join("\n")
        };
        assert_eq!(
            sidecar("c"),
            sidecar("interpret"),
            "the {suffix} sidecars agree"
        );
        assert!(
            sidecar("c").contains("\nslot="),
            "the C's {suffix} sidecar names its slot"
        );
    }
}

/// The program the paged loaders are crossed with: a hash entry holding a text, a vector of
/// integers, a nested struct and a vector of structs; a text-keyed hash; a trie; a spatial index;
/// a sorted; an entry type the working-set copy refuses (`vector<text>`); and a three-entry hash
/// (an inline table, where the forty-entry one has an arena).  Each loader asked once or twice.
const PAGED_PROGRAM: &str = r#"struct Item { tag: text, n: integer }
struct Rec { id: integer, name: text, tags: vector<integer>, sub: Item, items: vector<Item> }
struct Word { w: text, n: integer }
struct Pt { x: integer, y: integer, label: text }
struct Sv { k: integer, s: text }
struct Bad { id: integer, names: vector<text> }
struct Small { id: integer, v: integer }

fn main() {
  path = env_variable("LOFT_PERSIST_TEST_PATH");
  mode = env_variable("LOFT_PERSIST_TEST_MODE");
  h: hash<Rec[id]> = [];
  th: hash<Word[w]> = [];
  tr: trie<Word[w]> = [];
  sp: spatial<Pt[x, y]> = [];
  so: sorted<Sv[k]> = [];
  bad: hash<Bad[id]> = [];
  sm: hash<Small[id]> = [];
  if mode == "write" {
    for i in 0..40 {
      h += Rec { id: i * 3, name: "rec{i}", tags: [i, i + 1], sub: Item { tag: "s{i}", n: -i }, items: [Item { tag: "a{i}", n: i }, Item { tag: "b{i}", n: i * 2 }] };
    }
    for i in 0..30 {
      th += Word { w: "w{i}", n: i * i };
      tr += Word { w: "word{i}", n: i };
    }
    for i in 0..36 { sp += Pt { x: i % 6, y: i / 6, label: "p{i}" }; }
    for i in 0..20 { so += Sv { k: i * 5, s: "s{i}" }; }
    bad += Bad { id: 1, names: ["x", "y"] };
    for i in 1..4 { sm += Small { id: i, v: i * 10 }; }
    ok = store_persist_copy(h, "{path}.h") && store_persist_copy(th, "{path}.th") && store_persist_copy(tr, "{path}.tr");
    ok = ok && store_persist_copy(sp, "{path}.sp") && store_persist_copy(so, "{path}.so");
    ok = ok && store_persist_copy(bad, "{path}.bad") && store_persist_copy(sm, "{path}.sm");
    if ok { println("written") } else { println("FAIL write") }
    return
  }
  got = store_load_key(h, "{path}.h", 9);
  r = h[9];
  tg = "";
  for t in r.tags? { tg += "{t},"; }
  it = "";
  for x in r.items? { it += "{x.tag}:{x.n},"; }
  println("key9 {got} {r.name} {tg} {r.sub.tag}:{r.sub.n} {it} len={len(h)} verify={store_verify(h)}");
  println("key10 {store_load_key(h, "{path}.h", 10)} len={len(h)}");
  h2: hash<Rec[id]> = [];
  n = store_load_keys(h2, "{path}.h", [0, 3, 4, 117]);
  println("keys {n} {h2[0].name} {h2[3].name} {h2[117].name} absent4={h2[4] == null} len={len(h2)} verify={store_verify(h2)}");
  println("text {store_load_key_text(th, "{path}.th", "w5")} {th["w5"].n} len={len(th)}");
  th2: hash<Word[w]> = [];
  n = store_load_keys_text(th2, "{path}.th", ["w1", "w2", "zz"]);
  println("texts {n} {th2["w2"].n} len={len(th2)} verify={store_verify(th2)}");
  println("trie {store_load_key_text(tr, "{path}.tr", "word12")} {tr["word12"].n} len={len(tr)}");
  tp: trie<Word[w]> = [];
  n = store_load_prefix(tp, "{path}.tr", "word1", 5);
  s = 0;
  for w in tp { s += w.n; }
  println("prefix5 {n} {s} len={len(tp)} verify={store_verify(tp)}");
  ta: trie<Word[w]> = [];
  n = store_load_prefix(ta, "{path}.tr", "word1", -1);
  s = 0;
  for w in ta { s += w.n; }
  println("prefix {n} {s} len={len(ta)}");
  n = store_load_box(sp, "{path}.sp", [3, 1], [1, 0], -1);
  s = 0;
  for p in sp { s += p.x + 10 * p.y; }
  println("box {n} {s} len={len(sp)} verify={store_verify(sp)}");
  sp4: spatial<Pt[x, y]> = [];
  println("box4 {store_load_box(sp4, "{path}.sp", [3, 1], [1, 0], 4)} len={len(sp4)}");
  n = store_load_range(so, "{path}.so", 10, 20);
  ks = "";
  for v in so { ks += "{v.k}={v.s},"; }
  println("range {n} {ks} len={len(so)} verify={store_verify(so)}");
  println("bad {store_load_key(bad, "{path}.bad", 1)} len={len(bad)}");
  println("small {store_load_key(sm, "{path}.sm", 2)} {sm[2].v} len={len(sm)} verify={store_verify(sm)}");
}
"#;

/// The paged half of the owner's acceptance (@PLN200 B5 step (e)): the images every backend
/// writes are read a page at a time by every backend — each loader, on every collection kind it
/// serves — and each reader answers the hand-computed values.  Then the C's images are the
/// interpreter's, byte for byte.  Id 9 is the fourth record (`i = 3`); the keys 0, 3 and 117 are
/// present and 4 is not; the trie's keys starting `word1` are `word1` and `word10`…`word19`, the
/// first five summing 1 + 10 + 11 + 12 + 13; the box from (3, 1) to (1, 0) holds x 1…3 by y 0…1;
/// the sorted keys run 0, 5, …, 95.
#[test]
fn the_paged_loaders_read_every_backends_image() {
    let Some(x) = Crossed::new("paged", PAGED_PROGRAM) else {
        return;
    };
    let want = "key9 true rec3 3,4, s3:-3 a3:3,b3:6, len=1 verify=true
key10 false len=1
keys 3 rec0 rec1 rec39 absent4=true len=3 verify=true
text true 25 len=1
texts 2 4 len=2 verify=true
trie true 12 len=1
prefix5 5 47 len=5 verify=true
prefix 11 146 len=11
box 6 42 len=6 verify=true
box4 4 len=4
range 3 10=s2,15=s3,20=s4, len=3 verify=true
bad false len=0
small true 20 len=1 verify=true
";
    for w in &x.backends {
        assert_eq!(
            x.run(w, "write", &x.dir().join(*w)),
            "written\n",
            "{w} writes"
        );
    }
    for w in &x.backends {
        for r in &x.backends {
            assert_eq!(
                x.run(r, "load", &x.dir().join(*w)),
                want,
                "{r} paging {w}'s images"
            );
        }
    }
    for suffix in ["h", "th", "tr", "sp", "so", "bad", "sm"] {
        let read = |w: &str| fa::read(x.dir().join(format!("{w}.{suffix}"))).expect("an image");
        assert_eq!(
            read("c"),
            read("interpret"),
            "the C's .{suffix} image is the interpreter's"
        );
    }
}

/// One parse's answer in the form both sides print: the value tree, or the error's offset,
/// JSON pointer and message.
fn json_dump(r: &Result<loft::json::Parsed, loft::json::ParseError>) -> String {
    use loft::json::Parsed;
    fn hex(s: &str) -> String {
        s.bytes().map(|b| format!("{b:02x}")).collect()
    }
    fn val(p: &Parsed, out: &mut String) {
        match p {
            Parsed::Null => out.push('n'),
            Parsed::Bool(b) => out.push_str(if *b { "b1" } else { "b0" }),
            Parsed::Number(n) | Parsed::Digits(n, _) => {
                let _ = write!(out, "N{:016x}", n.to_bits());
            }
            Parsed::Int(i) => {
                let _ = write!(out, "I{i}");
            }
            Parsed::Str(s) => {
                let _ = write!(out, "S{}", hex(s));
            }
            Parsed::Ident(s) => {
                let _ = write!(out, "D{}", hex(s));
            }
            Parsed::Array(items) => {
                out.push('[');
                for (i, x) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    val(x, out);
                }
                out.push(']');
            }
            Parsed::Object(fields) => {
                out.push('{');
                for (i, (k, off, x)) in fields.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    let _ = write!(out, "{}@{off}=", hex(k));
                    val(x, out);
                }
                out.push('}');
            }
            Parsed::Constructor(tag, off, body) => {
                let _ = write!(out, "C{}@{off}(", hex(tag));
                val(body, out);
                out.push(')');
            }
        }
    }
    match r {
        Ok(p) => {
            let mut s = String::new();
            val(p, &mut s);
            s
        }
        Err(e) => format!("E{}|{}|{}", e.byte_offset, hex(&e.path), hex(&e.message)),
    }
}

/// The texts the JSON differential reads: valid documents of every shape, loft literals, and
/// each of them cut short, with a character dropped, replaced and inserted — the mutations
/// reach the escapes, the number grammar and every delimiter's error.
fn json_inputs() -> Vec<String> {
    let seeds = [
        r#"{"a": 1, "b": [true, false, null], "c": {"d": "e"}}"#,
        r#"[1, -2, 3.5, -0.25e3, 1E+9, 0, -0, 12345678901234567890]"#,
        r#""plain""#,
        r#""esc \" \\ \/ \b \f \n \r \t \u00e9 \ud83d\ude00 \ud800x \udc00 \ud800\u0041""#,
        r#"{"k": "\u12", "q": "\x41"}"#,
        "[ \"tab\there\", \"nl\nx\" ]",
        "{name: \"x\", v: 7, tag: Color.Red, e: Point{x: 1, y: 2}, w: Daily}",
        "[Red, Green{v: 1}, null, true]",
        "  \r\n {\"x\" :\t[ ] , \"y\" : { } }  ",
        "#!/usr/bin/x\n[1, 2]",
        "\u{feff}{\"bom\": 1}",
        "[1, 2,]",
        "{\"a\" 1}",
        "{\"a\": 1,}",
        "[007, 0x1f, 1_0, 1., .5, -, - 5, 1e, 1e+]",
        "{\"é\": \"ünï\", 'c': 1}",
        "[1..2, 1.a, 0b101, 0o17, 0xFFz, 1_000_0, 1__0, 2.5f, 2.5q, 1e5x, 12abc]",
        r#"["\u{41}\u{1F600}\u{}\u{110000}", "\x7f\x80\xg", "\0\'\`", "\ud83d😀", "\ud83d\"x"]"#,
        r#"{'a': 'b\'c', 'd': '', 'A': 1, k: 'x\ud800y'}"#,
        r#"{"deep": [[[{"x": [1, {"y": [true, "é"]}]}]]], "z": -0.0e-0}"#,
        "nul",
        "truex",
        "@",
        "",
    ];
    let alphabet = [
        "\"", "\\", "u", "{", "}", "[", "]", ",", ":", "-", ".", "e", "0", "9", "x", "_", " ",
        "\n", "\t", "é", "'", "n", "t", "f", "/", "d", "8", "a",
    ];
    let mut out: Vec<String> = Vec::new();
    for s in seeds {
        out.push(s.to_string());
        let cuts: Vec<usize> = (0..=s.len()).filter(|&i| s.is_char_boundary(i)).collect();
        for &i in &cuts {
            out.push(s[..i].to_string());
        }
        for w in cuts.windows(2) {
            let (a, b) = (w[0], w[1]);
            out.push(format!("{}{}", &s[..a], &s[b..]));
            for c in alphabet {
                out.push(format!("{}{c}{}", &s[..a], &s[b..]));
                out.push(format!("{}{c}{}", &s[..a], &s[a..]));
            }
        }
    }
    out.retain(|s| !s.contains('`'));
    out.sort();
    out.dedup();
    out
}

/// The C reads JSON and loft literals as `json::parse_with` reads them (`loft_json.h`, a port
/// of `JParser` over loft's JSON-mode lexer): over every input, in both dialects, the same
/// value tree, or the same error at the same offset with the same JSON pointer.  The inputs
/// are documents and their mutations (`json_inputs`); a backtick is left out, where the lexer
/// opens a loft text block the port does not read.
#[test]
fn the_c_reads_json_as_json_rs_does() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let inputs = json_inputs();
    let mut want = String::new();
    for lenient in [false, true] {
        let dialect = if lenient {
            loft::json::Dialect::Lenient
        } else {
            loft::json::Dialect::Strict
        };
        for s in &inputs {
            let r = std::panic::catch_unwind(|| loft::json::parse_with(s, dialect));
            let Ok(r) = r else {
                panic!("json.rs panicked reading {s:?} ({dialect:?})");
            };
            let _ = writeln!(want, "{}", json_dump(&r));
        }
    }
    let mut c = String::from("#define LOFT_JSON 1\n");
    for part in [
        include_str!("../src/c/loft_os.h"),
        include_str!("../src/c/loft_width.h"),
        include_str!("../src/c/loft_cc.h"),
        include_str!("../src/c/loft_cx.h"),
        include_str!("../src/c/loft_text.h"),
        include_str!("../src/c/loft_store.h"),
        include_str!("../src/c/loft_rt.h"),
        include_str!("../src/c/loft_json.h"),
    ] {
        c.push_str(part);
    }
    c.push_str(
        r#"
static void loft_init(loft_cx *cx) { (void) cx; }

static void hex(const char *p, size_t n) {
    for (size_t i = 0; i < n; i++) printf("%02x", (unsigned char) p[i]);
}

static void dump(const loft_jv *v) {
    switch (v->kind) {
    case LOFT_JV_NULL: printf("n"); return;
    case LOFT_JV_BOOL: printf(v->b ? "b1" : "b0"); return;
    case LOFT_JV_NUMBER: { uint64_t u; memcpy(&u, &v->n, 8); printf("N%016llx", (unsigned long long) u); return; }
    case LOFT_JV_INT: printf("I%lld", (long long) v->i); return;
    case LOFT_JV_STR: printf("S"); hex(v->s.p, v->s.len); return;
    case LOFT_JV_IDENT: printf("D"); hex(v->s.p, v->s.len); return;
    case LOFT_JV_ARRAY:
        printf("[");
        for (size_t i = 0; i < v->nkids; i++) { if (i) printf(","); dump(&v->kids[i]); }
        printf("]");
        return;
    case LOFT_JV_OBJECT:
        printf("{");
        for (size_t i = 0; i < v->nkids; i++) {
            if (i) printf(",");
            hex(v->keys[i].p, v->keys[i].len);
            printf("@%zu=", v->key_offs[i]);
            dump(&v->kids[i]);
        }
        printf("}");
        return;
    case LOFT_JV_CTOR:
        printf("C"); hex(v->s.p, v->s.len); printf("@%zu(", v->off); dump(&v->kids[0]); printf(")");
        return;
    }
}

int main(int argc, char **argv) {
    loft_cx *cx = &loft_main_cx;
    FILE *f = fopen(argv[1], "rb");
    if (!f) return 2;
    static char buf[1 << 16];
    size_t n;
    for (int lenient = 0; lenient < 2; lenient++) {
        rewind(f);
        /* The length, exactly one newline, then the bytes: `%zu\n` would eat an input's
         * leading whitespace. */
        while (fscanf(f, "%zu", &n) == 1) {
            if (fgetc(f) != '\n') return 4;
            if (n > 0 && fread(buf, 1, n, f) != n) return 3;
            loft_jv v;
            loft_jfault e;
            loft_text path = { 0, 0, 0 };
            if (loft_json_parse(cx, (const uint8_t *) buf, n, lenient, &v, &e, &path)) {
                dump(&v);
            } else {
                printf("E%zu|", e.at);
                hex(path.p ? path.p : "", path.len);
                printf("|");
                hex(e.msg, strlen(e.msg));
            }
            printf("\n");
            loft_jv_free(cx, &v);
            loft_text_free(cx, &path);
        }
    }
    (void) argc;
    return 0;
}
"#,
    );
    let dir = scratch("json");
    let (src, exe, data) = (dir.join("json.c"), dir.join("json"), dir.join("inputs"));
    fa::write(&src, &c).expect("write C");
    let mut bytes = Vec::new();
    for s in &inputs {
        bytes.extend_from_slice(format!("{}\n", s.len()).as_bytes());
        bytes.extend_from_slice(s.as_bytes());
    }
    fa::write(&data, &bytes).expect("write inputs");
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-O1", "-Wno-unused-function"])
        .arg(&src)
        .arg("-o")
        .arg(&exe)
        .arg("-lm")
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "cc rejected loft_json.h:\n{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let out = loft::platform::process::harness_command(&exe)
        .arg(&data)
        .output()
        .expect("run the json program");
    let got = String::from_utf8_lossy(&out.stdout);
    let n = inputs.len();
    let mut bad = Vec::new();
    for (i, (w, g)) in want.lines().zip(got.lines()).enumerate() {
        if w != g {
            bad.push(format!(
                "{} {:?}\n    json.rs {w}\n    the C   {g}",
                if i < n { "strict " } else { "lenient" },
                inputs[i % n]
            ));
        }
    }
    assert!(
        bad.is_empty(),
        "{} of {} reads differ, the first:\n{}",
        bad.len(),
        2 * n,
        bad.iter().take(12).cloned().collect::<Vec<_>>().join("\n")
    );
    assert_eq!(got.lines().count(), 2 * n, "the C stopped early");
}

/// The types `T.parse` is crossed with (`the_c_parses_text_as_the_interpreter_does`): every
/// scalar, every narrow width, nullable and declared-default fields, a plain and a struct enum,
/// a nested record, vectors of scalars and records — and a non-null enum without a default,
/// which the checked `text as E2?` answers null for when the text leaves it out.
const PARSE_TYPES: &str = r##"enum Color { Red, Green, Blue }
enum Shape { Circle { radius: float }, Square { side: integer = 4 }, Dot }
struct Inner { p: integer, q: text = "dq" }
struct E2 { m: Color, a: integer }
struct J2 { a: integer, c: text, d: boolean, e: character, f: u8, g: i8?, n: Inner, o: vector<integer>, r: vector<Inner>,
  x: JsonValue, v: vector<JsonValue>, u: single, y: float = 2.5, t: integer?, w: vector<text> }
struct Rec { a: integer, b: float, c: text, d: boolean, e: character, f: u8, g: i8, h: u16, i: i16, j: i32, k: u32,
  l: integer = 5, m: Color = Blue, n: Inner, o: vector<integer>, r: vector<Inner>, s: Shape = Dot, t: integer?, u: single,
  v: text?, w: u8?, x: boolean?, y: float = 2.5, z: Color? }
fn check(t: text) {
  println("#check");
  r = Rec.parse(t);
  println("{r} {r#errors} [{json_errors()}]");
  w = vector<Inner>.parse(t);
  println("{w} {w#errors}");
  e = t as E2?;
  println("{e} [{json_errors()}]");
  q = J2.parse(json_parse(t));
  println("{q.a} {q.c} {q.d} {q.e} {q.f} {q.g} {q.n} {q.o} {q.r} {q.u} {q.y} {q.t} {q.w} {q.x.to_json()} {q#errors} [{json_errors()}]");
  for jv in q.v { print("{jv.to_json()};"); }
  println("");
}
"##;

/// The documents: seeds that reach every field kind, a misfit of each, a malformed document,
/// the tagged and qualified spellings, and every truncation, deletion and replacement of them.
fn parse_inputs() -> Vec<String> {
    let seeds = [
        r#"{"a":1,"b":2.5,"c":"x","d":true,"e":"Q","f":200,"g":-100,"h":60000,"i":-30000,"j":70000,"k":4000000000,"l":3,"m":Blue,"n":{"p":1,"q":"w"},"o":[1,2,3],"r":[{"p":4,"q":"z"}],"s":Circle{radius:2.0},"t":null,"u":1.25}"#,
        r#"{a:7, m: Color.Red, s: Square{side: 3}, o: [], r: [{p: 1}, null, {q: "k"}], n: null}"#,
        r#"{"s":"Dot","m":"Green","e":65,"c":null,"b":"bad","d":1}"#,
        "Rec{a: 1, k: -1, f: 256, h: 70000, i: 40000, l: 9, t: 5}",
        r#"{"o":[1,"x",3],"r":[{"p":"no"},{"p":2}],"n":{"q":1,"zz":[1,{"y":2}]}}"#,
        r#"{"a":-9223372036854775808,"u":1e400,"b":-0.0,"g":127,"l":-1,"c":"é\n"}"#,
        r#"[{"p":5},{"q":"r"}]"#,
        r#"{"s":{"Circle":{"radius":1}},"z":Purple,"x":false}"#,
        r#"{"a":3.7,"c":5,"d":"t","e":"xy","f":300,"g":null,"x":{"k":[1,{"m":"n"}]},"v":["s",[2],{"o":null},7,true],"w":["a",1,null]}"#,
        r#"{"e":97,"o":[1.9,"q",null],"r":[{"p":"z"},7],"x":"str","n":{"p":2.5,"q":["no"]},"y":null,"u":2}"#,
    ];
    let alphabet = ["{", "}", "[", "]", ":", ",", "\"", "1", "null", "Blue"];
    let mut out: Vec<String> = Vec::new();
    for s in seeds {
        let cuts: Vec<usize> = (0..=s.len()).filter(|&i| s.is_char_boundary(i)).collect();
        for &i in &cuts {
            out.push(s[..i].to_string());
        }
        for (k, w) in cuts.windows(2).enumerate() {
            let (a, b) = (w[0], w[1]);
            out.push(format!("{}{}", &s[..a], &s[b..]));
            out.push(format!(
                "{}{}{}",
                &s[..a],
                alphabet[k % alphabet.len()],
                &s[b..]
            ));
        }
    }
    out.sort();
    out.dedup();
    out
}

/// `T.parse(text)` in the C (`loft_parse.h`, a port of `record_from_text` and its walk)
/// answers what the interpreter answers: over every document, the record, its `#errors` and
/// `json_errors()`, for a record, a vector of records, the checked cast, and the two-stage
/// `T.parse(json_parse(text))` (`struct_from_jsonvalue`).  Two seeds'
/// answers are pinned as hand-checked values, so an empty run cannot pass.
#[test]
fn the_c_parses_text_as_the_interpreter_does() {
    let inputs = parse_inputs();
    let mut program = PARSE_TYPES.to_string();
    program.push_str("fn main() {\n");
    for d in &inputs {
        let mut lit = String::new();
        for ch in d.chars() {
            match ch {
                '{' => lit.push_str("{{"),
                '}' => lit.push_str("}}"),
                '"' => lit.push_str("\\\""),
                '\\' => lit.push_str("\\\\"),
                '\n' => lit.push_str("\\n"),
                c => lit.push(c),
            }
        }
        program.push_str(&format!("  check(\"{lit}\");\n"));
    }
    program.push_str("}\n");
    let Some(x) = Crossed::new("parse", &program) else {
        return;
    };
    let path = x.dir().join("unused");
    let want = x.run("interpret", "", &path);
    let got = x.run("c", "", &path);
    // Each check's answers follow its `#check` line: a text can hold a line break.
    let split =
        |out: &str| -> Vec<String> { out.split("#check\n").skip(1).map(str::to_string).collect() };
    let (want, got) = (split(&want), split(&got));
    assert_eq!(want.len(), inputs.len(), "the interpreter ran every check");
    for pinned in [
        r#"{a:7,b:0,c:"",d:false,e:null,f:0,g:0,h:0,i:0,j:0,k:0,l:5,m:Red,n:{p:0,q:"dq"},o:[],r:[{p:1,q:"dq"},{p:0,q:"dq"},{p:0,q:"k"}],s:Square {side:3},t:null,u:0,v:null,w:null,x:null,y:2.5,z:null} [] []"#,
        r#"{a:0,b:0,c:"",d:false,e:'A',f:0,g:0,h:0,i:0,j:0,k:0,l:5,m:Green,n:{p:0,q:"dq"},o:[],r:[],s:Dot {},t:null,u:0,v:null,w:null,x:null,y:2.5,z:null} ["line 1:40 path:b","line 1:50 path:d"] [line 1:40 path:b|line 1:50 path:d]"#,
    ] {
        assert!(
            want.iter().any(|w| w.lines().next() == Some(pinned)),
            "the interpreter answers {pinned}"
        );
    }
    let mut bad = Vec::new();
    for (i, (w, g)) in want.iter().zip(&got).enumerate() {
        if w != g {
            bad.push(format!(
                "{:?}\n    interpreter {w}\n    the C       {g}",
                inputs[i]
            ));
        }
    }
    assert!(
        bad.is_empty(),
        "{} of {} checks differ, the first:\n{}",
        bad.len(),
        inputs.len(),
        bad.iter().take(8).cloned().collect::<Vec<_>>().join("\n")
    );
    assert_eq!(got.len(), want.len(), "the C stopped early");
}

/// The C is strict ISO C where it uses the math constants (`PI`, `E` — `M_PI` and `M_E` are
/// POSIX and `-std=c11` declares neither), and the release-pass probe
/// (`LOFT_RELEASE_PASS_PROBE=1`, @PLN201) gives the C generator the ship tier's forms: an
/// overflowing product the checked C answers as null wraps — DEFINED, through unsigned
/// arithmetic — while a zero divisor stays null and a value that never faulted is the same.
/// Values hand-computed: 3037000500² = 9223372037000250000, which is 2⁶⁴ −
/// 9223372036709301616 past `i64::MAX`.
#[test]
fn the_c_is_strict_iso_c_and_the_probe_wraps_where_the_checked_c_answers_null() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let dir = scratch("probe");
    let file = dir.join("probe.loft");
    fa::write(
        &file,
        "fn big(n: integer) -> integer { n * n }\n\
         fn d(a: integer, b: integer) -> integer { a / b }\n\
         fn neg(a: integer) -> integer { -a }\n\
         fn main() {\n\
           println(\"{PI > 3.141592653589 and PI < 3.141592653590} {E > 2.718281828459 and E < 2.718281828460}\");\n\
           println(\"{big(3037000500)} {big(1000)} {d(7, 2)} {d(7, 0)} {neg(5)}\");\n\
         }\n",
    )
    .expect("write program");
    let loft = env!("CARGO_BIN_EXE_loft");
    let run = |probe: bool| -> String {
        let c = dir.join(if probe { "ship.c" } else { "checked.c" });
        let mut emit = loft::platform::process::harness_command(loft);
        emit.arg("--emit-c").arg(&c).arg(&file);
        if probe {
            emit.env("LOFT_RELEASE_PASS_PROBE", "1");
        } else {
            emit.env_remove("LOFT_RELEASE_PASS_PROBE");
        }
        let emitted = emit.output().expect("run loft --emit-c");
        assert!(
            emitted.status.success(),
            "the program is carried: {}",
            String::from_utf8_lossy(&emitted.stderr)
        );
        let exe = dir.join(if probe { "ship" } else { "checked" });
        let cc = loft::platform::process::harness_command("cc")
            .args(["-std=c11", "-O2", "-DLOFT_STRICT", "-pedantic", "-Werror"])
            .arg(&c)
            .arg("-o")
            .arg(&exe)
            .arg("-lm")
            .output()
            .expect("run cc");
        assert!(
            cc.status.success(),
            "cc rejected the {} C:\n{}",
            if probe { "probed" } else { "checked" },
            String::from_utf8_lossy(&cc.stderr)
        );
        let out = loft::platform::process::harness_command(&exe)
            .output()
            .expect("run the C program");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    assert_eq!(
        run(false),
        "true true\nnull 1000000 3 null -5\n",
        "the checked C"
    );
    assert_eq!(
        run(true),
        "true true\n-9223372036709301616 1000000 3 null -5\n",
        "the probed C"
    );
}

/// `@FR-R-Counter`'s probe clause — under the release-pass probe a local stepped by proven
/// values (`cx += sx`, `err -= dy`, `s += step`) is proven itself (a greatest fixpoint: it is
/// the sentinel only after an overflow, a fault, C120), so its `+`/`-` and the `Nullable`
/// `2 * err` are the wrapping operators; and `(R-StickySum)` / `(R-SpecChain)` decline, the
/// operators they guard being wrapping ones already.  The checked C keeps the sum's flag and
/// answers null for the overflow.  Values hand-computed (a Python model of the walk): the two
/// lines hash to 2656476 and 13472851; 3 · 2⁶² wraps to −2⁶².
#[test]
fn under_the_probe_a_locally_stepped_accumulator_wraps_and_the_checked_c_keeps_its_flag() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let dir = scratch("probe_acc");
    let file = dir.join("acc.loft");
    fa::write(
        &file,
        "fn line(x0: integer, y0: integer, x1: integer, y1: integer) -> integer {\n\
           dx = if x0 < x1 { x1 - x0 } else { x0 - x1 };\n\
           dy = if y0 < y1 { y1 - y0 } else { y0 - y1 };\n\
           sx = if x0 < x1 { 1 } else { -1 };\n\
           sy = if y0 < y1 { 1 } else { -1 };\n\
           err = dx - dy; cx = x0; cy = y0; h = 0;\n\
           for _ in 0..dx + dy + 1 {\n\
             h = (h * 31 + cx * 7 + cy) & 0xFFFFFF;\n\
             if cx == x1 && cy == y1 { break; }\n\
             e2 = 2 * err;\n\
             if e2 > -dy { err -= dy; cx += sx; }\n\
             if e2 < dx { err += dx; cy += sy; }\n\
           }\n\
           h\n\
         }\n\
         fn total(n: integer, step: integer) -> integer { s = 0; for _ in 0..n { s += step; } s }\n\
         fn main() {\n\
           println(\"{line(0, 0, 7, 3)} {line(5, 9, -2, 1)} {total(4, 3)} {total(3, 4611686018427387904)}\");\n\
         }\n",
    )
    .expect("write program");
    let loft = env!("CARGO_BIN_EXE_loft");
    let run = |probe: bool| -> (String, String) {
        let c = dir.join(if probe { "ship.c" } else { "checked.c" });
        let mut emit = loft::platform::process::harness_command(loft);
        emit.arg("--emit-c").arg(&c).arg(&file);
        if probe {
            emit.env("LOFT_RELEASE_PASS_PROBE", "1");
        } else {
            emit.env_remove("LOFT_RELEASE_PASS_PROBE");
        }
        let emitted = emit.output().expect("run loft --emit-c");
        assert!(
            emitted.status.success(),
            "the program is carried: {}",
            String::from_utf8_lossy(&emitted.stderr)
        );
        let exe = dir.join(if probe { "ship" } else { "checked" });
        let cc = loft::platform::process::harness_command("cc")
            .args(["-std=c11", "-O2"])
            .arg(&c)
            .arg("-o")
            .arg(&exe)
            .arg("-lm")
            .output()
            .expect("run cc");
        assert!(
            cc.status.success(),
            "cc rejected the C:\n{}",
            String::from_utf8_lossy(&cc.stderr)
        );
        let out = loft::platform::process::harness_command(&exe)
            .output()
            .expect("run the C program");
        let text = fa::read_to_string(&c).expect("read the C");
        (String::from_utf8_lossy(&out.stdout).into_owned(), text)
    };
    // The body of `name`'s frame-free form, a twin's (`n_line__rg__fr`) included.
    let body = |c: &str, name: &str| -> String {
        let at = c
            .match_indices(&format!(" {name}"))
            .map(|(i, _)| i + 1)
            .find(|i| {
                c[*i..].split('\n').next().is_some_and(|l| {
                    l.ends_with('{') && l.split('(').next().is_some_and(|f| f.ends_with("__fr"))
                })
            })
            .unwrap_or_else(|| panic!("{name} has no body"));
        let rest = &c[at..];
        rest[..rest.find("\n}\n").unwrap_or(rest.len())].to_string()
    };
    let (checked, cc) = run(false);
    assert_eq!(checked, "2656476 13472851 12 null\n", "the checked C");
    assert!(
        body(&cc, "n_total").contains("LOFT_ADD_OVF"),
        "the checked sum keeps its event flag"
    );
    let (ship, sc) = run(true);
    assert_eq!(
        ship, "2656476 13472851 12 -4611686018427387904\n",
        "the probed C"
    );
    for f in ["n_line", "n_total"] {
        let b = body(&sc, f);
        assert!(
            !b.contains("_OVF(")
                && !b.contains("loft_mul(")
                && !b.contains("loft_add(")
                && !b.contains("loft_mul_r(")
                && !b.contains("loft_add_r("),
            "{f} under the probe still checks an operator:\n{b}"
        );
    }
}

/// The C case mapping takes an ASCII run by its own rule (A-Z and a-z, no table search) and
/// every other character through the table, the final-sigma rule included — so a text that
/// crosses between the two answers what Rust's `str::to_lowercase` / `to_uppercase` answer.
/// Values hand-computed: in "ΣΑΣ" the first Σ precedes a letter (σ) and the last ends the
/// word (ς); ß upper-cases to "SS".
#[test]
fn the_c_case_mapping_crosses_ascii_and_the_table_as_rust_does() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let dir = scratch("case");
    let file = dir.join("case.loft");
    fa::write(
        &file,
        "fn main() {\n\
           println(\"{\\\"HeLLo ΣΑΣ wOrLd\\\".to_lowercase()}\");\n\
           println(\"{\\\"àbç straße\\\".to_uppercase()}\");\n\
           println(\"[{\\\"\\\".to_lowercase()}]\");\n\
         }\n",
    )
    .expect("write program");
    let c = dir.join("case.c");
    let emitted = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .arg("--emit-c")
        .arg(&c)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emitted.status.success(),
        "{}",
        String::from_utf8_lossy(&emitted.stderr)
    );
    let exe = dir.join("case");
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-O2"])
        .arg(&c)
        .arg("-o")
        .arg(&exe)
        .arg("-lm")
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let out = loft::platform::process::harness_command(&exe)
        .output()
        .expect("run the C program");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "hello σας world\nÀBÇ STRASSE\n[]\n"
    );
}

/// A package's `[c] shim` as C (@PLN200 B5): the shim's sources are compiled into the unit, a
/// scalar and a text binding answer what the interpreter's `dlopen`ed shim answers, a vector
/// crosses by element pointer and count, and a vector the C writes through comes back written.
/// Each value is computed by hand: `lcs_shim_sum` weights element i by i+1; `lcs_shim_fill`
/// writes (start + i) / 1000.
#[test]
fn a_c_shim_compiled_into_the_unit_answers_what_the_interpreter_answers() {
    if !have_cc() {
        eprintln!("skipped: no `cc` on PATH");
        return;
    }
    let src = "use lcshim::*;\n\
fn main() {\n\
  v = [10, 20, 30];\n\
  out: vector<float> = [0.0, 0.0, 0.0];\n\
  shim_fill(out, 1500);\n\
  px = [Px { r: 1, g: 2, b: 3 }, Px { r: 0, g: 0, b: 255 }];\n\
  println(\"{shim_mod(17, 5)} {wrapped_owned(7)} {shim_sum(v)} {out} {shim_rgb_sum(px)} {shim_half(9)}\");\n\
}\n";
    // 17 % 5 = 2; shim-7 bracketed; 10*1 + 20*2 + 30*3 = 140; 1.5, 1.501, 1.502; the records
    // as bytes: 65536 + 512 + 3 + 255 = 66306; 9 / 2 from the shim's second source.
    let want = "2 <shim-7> 140 [1.5,1.501,1.502] 66306 4\n";
    let libdir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/c_abi/pkg");
    let dir = scratch("shim");
    let file = dir.join("shim.loft");
    fa::write(&file, src).expect("write program");
    let loft = env!("CARGO_BIN_EXE_loft");
    let interp = loft::platform::process::harness_command(loft)
        .arg("--interpret")
        .arg("--lib")
        .arg(&libdir)
        .arg(&file)
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&interp.stdout),
        want,
        "the interpreter: {}",
        String::from_utf8_lossy(&interp.stderr)
    );
    let c = dir.join("shim.c");
    let emit = loft::platform::process::harness_command(loft)
        .arg("--emit-c")
        .arg(&c)
        .arg("--lib")
        .arg(&libdir)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emit.status.success(),
        "the shim program is carried: {}",
        String::from_utf8_lossy(&emit.stderr)
    );
    let unit = fa::read_to_string(&c).expect("read the C");
    // Two sources: the shim is a static archive the unit names, never two files in one
    // translation unit (each carries a `static lcs_divmod`).
    let links: Vec<&str> = unit
        .lines()
        .filter_map(|l| {
            l.strip_prefix("/* link: ")
                .and_then(|l| l.strip_suffix(" */"))
        })
        .collect();
    assert!(
        links.iter().any(|l| l.contains("lcshim_shim_")) && !unit.contains("lc_shim.c\""),
        "the two-source shim is linked as its archive, not included: {links:?}"
    );
    let exe = dir.join("shim");
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-O1", "-DLOFT_STRICT", "-pedantic", "-Werror"])
        .arg(&c)
        .arg("-o")
        .arg(&exe)
        .arg("-lm")
        .args(&links)
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "cc rejected the shim C:\n{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let out = loft::platform::process::harness_command(&exe)
        .output()
        .expect("run the shim C program");
    assert_eq!(String::from_utf8_lossy(&out.stdout), want, "the C program");
}

/// A C function's arguments past the eighth arrive whatever their width, on both backends.
/// The interpreter passes every argument as one 8-byte slot, which is the convention where a
/// stack argument takes a whole slot; Apple's AArch64 packs stack arguments at their own size,
/// and there the slots are laid out as the callee reads them (`c_call::stack_image`).  By
/// hand, argument i weighted by i: 1..8 squared sum to 204; 9 * -9, 10 * 10, 11 * 11000000000,
/// 12 * -12, 13 * 13, 14 * 14 add -81 + 100 + 121000000000 - 144 + 169 + 196.
///
/// @falsified-at adc39000c + this change: on an Apple-silicon Mac, without `stack_image` the
/// interpreter answers another number than the C backend.
#[test]
fn stack_arguments_of_every_width_arrive_on_both_backends() {
    if !have_cc() {
        eprintln!("skipped: no `cc` on PATH");
        return;
    }
    let src = "use lcshim::*;\n\
fn main() {\n\
  println(\"{shim_wide(1, 2, 3, 4, 5, 6, 7, 8, -9, 10, 11000000000, -12, 13, 14)}\");\n\
}\n";
    let want = "121000000444\n";
    let libdir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/c_abi/pkg");
    let dir = scratch("wide");
    let file = dir.join("wide.loft");
    fa::write(&file, src).expect("write program");
    for mode in ["--interpret", "--native-c"] {
        let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .env("LOFT_TIMEOUT", "600")
            .arg(mode)
            .arg("--lib")
            .arg(&libdir)
            .arg(&file)
            .output()
            .expect("run loft");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            want,
            "{mode}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// A backend's table of C functions reaches another library's C in every build
/// (@PLN209 GPU_LAYER.md L0): `lctab` holds the table it is handed and names no backend;
/// `lctab_a` and `lctab_b` each export one; `lctab_none` answers 0, as a backend does on a
/// machine without its stack, and `lctab_host` skips it.  A symbol one library declares and
/// another defines would resolve only where every library's C is linked into one binary, so
/// the table is checked where each library's C is its own shared library too (the
/// interpreter, `--dynamic`).  By hand: no backend answers -1; `lctab_a` is 4 * 3 + 7 = 19;
/// `lctab_b` is 4 * 5 + 11 = 31; a null table is refused and leaves `lctab_b` in place.
///
/// @falsified-at fb83c7c2e + this change: a fixture without its `[c] shim` line fails every
/// mode (the `#c` symbol is not found); `lctab_b` multiplying by 6 fails the `b` line.
/// A backend includes the layer's header as `"lctab/lctab_backend.h"` (@C165), so this guard
/// also fails on a loft that does not put a dependency's headers before a shim's compile.
#[test]
fn a_backend_table_crosses_libraries_in_every_build() {
    if !have_cc() {
        eprintln!("skipped: no `cc` on PATH");
        return;
    }
    let src = "use lctab;\nuse lctab_host;\nuse lctab_b;\n\
fn main() {\n\
  println(\"none {lctab::apply(4)} {lctab::name()}\");\n\
  println(\"host {lctab_host::open()} {lctab::apply(4)} {lctab::name()}\");\n\
  println(\"b {lctab::use_backend(lctab_b::table())} {lctab::apply(4)} {lctab::name()}\");\n\
  println(\"null {lctab::use_backend(0)} {lctab::apply(4)} {lctab::name()}\");\n\
}\n";
    let want = "none -1 none\nhost true 19 lctab_a\nb true 31 lctab_b\nnull false 31 lctab_b\n";
    let libdir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/c_abi/pkg");
    let dir = scratch("table");
    let file = dir.join("table.loft");
    fa::write(&file, src).expect("write program");
    let modes: [&[&str]; 4] = [
        &["--interpret"],
        &["--native-c"],
        &["--native-c", "--ship"],
        &["--native-c", "--ship", "--dynamic"],
    ];
    for mode in modes {
        let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .env("LOFT_TIMEOUT", "600")
            .args(mode)
            .arg("--lib")
            .arg(&libdir)
            .arg(&file)
            .output()
            .expect("run loft");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            want,
            "{mode:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// A library's compiled artifact names the C libraries of the packages whose code it carries,
/// not those of the program that first built it (loft#2595).  `lctab` depends on nothing; a
/// program that uses it beside `lctab_b` builds `lctab`'s artifact, which another program
/// adopts by its key — so a second `lctab_b` that program took from elsewhere would be loaded
/// twice, its C state in the process twice.  By hand: `lctab_b` is 4 * 5 + 11 = 31, and the
/// unit's bound-library table (`loft_cboundlibs`) lists one library, `lctab`'s shim.
///
/// @falsified-at d268b48cc: the artifact lists `liblctab_b_shim_….so` beside `lctab`'s own.
#[test]
fn a_library_artifact_lists_only_its_own_packages_c_libraries() {
    if !have_cc() {
        eprintln!("skipped: no `cc` on PATH");
        return;
    }
    let fixtures =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/c_abi/pkg");
    let dir = scratch("own_c_libs");
    let libdir = dir.join("pkg");
    copy_package(&fixtures.join("lctab"), &libdir.join("lctab"));
    copy_package(&fixtures.join("lctab_b"), &libdir.join("lctab_b"));
    let file = dir.join("app.loft");
    fa::write(
        &file,
        "use lctab;\nuse lctab_b;\nfn main() {\n  \
         println(\"{lctab::use_backend(lctab_b::table())} {lctab::apply(4)}\");\n}\n",
    )
    .expect("write program");
    let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .env("LOFT_TIMEOUT", "600")
        .env("LOFT_REQUIRE_NATIVE", "1")
        .arg("--interpret")
        .arg("--lib")
        .arg(&libdir)
        .arg(&file)
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "true 31\n",
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let auto = libdir.join("lctab").join("native-auto");
    let sources: Vec<String> = fa::read_dir(&auto)
        .expect("lctab's native-auto: the run built no artifact")
        .into_iter()
        .filter(|p| {
            fa::file_name(p).is_some_and(|n| n.starts_with("loft_auto_") && n.ends_with(".c"))
        })
        .map(|p| fa::read_to_string(&p).expect("read the artifact's source"))
        .collect();
    assert!(
        !sources.is_empty(),
        "no `loft_auto_*.c` in {}",
        auto.display()
    );
    for src in sources {
        let table = src
            .split("loft_cboundlibs[] =")
            .nth(1)
            .and_then(|t| t.split("};").next())
            .expect("the unit has a bound-library table")
            .to_string();
        // `lctab_shim_<hash>`: `liblctab_shim_…` on Unix, `lctab_shim_….dll` on Windows,
        // which gives a library no `lib` prefix.  lctab_b's is `…lctab_b_shim_…`.
        assert!(
            table.contains("lctab_shim_"),
            "lctab's own shim is missing:{table}"
        );
        assert!(
            !table.contains("lctab_b"),
            "lctab's artifact lists lctab_b's C library:{table}"
        );
    }
}

/// Copy the package directory `from` to `to`, without what a build left in it.
fn copy_package(from: &std::path::Path, to: &std::path::Path) {
    fa::create_dir_all(to).expect("package dir");
    for entry in fa::read_dir(from).expect("list package") {
        let name = fa::file_name(&entry).expect("entry name");
        if name == "native-auto" || name == ".loft" {
            continue;
        }
        if fa::is_dir(&entry) {
            copy_package(&from.join(&name), &to.join(&name));
        } else {
            fa::write(to.join(&name), fa::read(&entry).expect("read")).expect("write");
        }
    }
}

/// A backend's C includes the layer's header by the layer's NAME, wherever the two packages
/// are installed (@C165, @PLN209 GPU_LAYER.md L2b): `lctab_a.c` writes
/// `#include "lctab/lctab_backend.h"`, and loft puts the headers of each dependency a shim
/// includes one of where its compile finds them.  The two packages sit here in directories
/// named as the registry names an installed one (`<name>-<version>`), where no path relative
/// to the backend's source reaches the layer.  Each mode runs twice: the second run of a whole
/// build starts from the first one's cached parse, which must hand the C build the same
/// headers; a per-file build parses both times.  By hand:
/// `lctab_a` is 4 * 3 + 7 = 19.
///
/// @falsified-at 836e4aa97: every run fails with "'lctab/lctab_backend.h' file not found";
/// with the startup cache's `chdr` lines left out, the second `--native-c` run fails so.
/// @falsified-at 3fbddd85c5: the run after the edit is refused, "it includes a header of `lctab`,
/// a dependency this program did not load".
#[test]
fn a_backend_finds_the_layers_header_wherever_the_two_are_installed() {
    if !have_cc() {
        eprintln!("skipped: no `cc` on PATH");
        return;
    }
    let fixtures =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/c_abi/pkg");
    let dir = scratch("installed");
    copy_package(&fixtures.join("lctab"), &dir.join("lctab-0.1.0"));
    copy_package(&fixtures.join("lctab_a"), &dir.join("lctab_a-0.1.0"));
    let toml = dir.join("lctab_a-0.1.0/loft.toml");
    let text = String::from_utf8(fa::read(&toml).expect("read manifest")).expect("utf-8");
    assert!(
        text.contains("lctab = \">=0.1.0\""),
        "the fixture declares its dependency"
    );
    fa::write(
        &toml,
        text.replace(
            "lctab = \">=0.1.0\"",
            "lctab = { path = \"../lctab-0.1.0\" }",
        ),
    )
    .expect("write manifest");
    let app = dir.join("app");
    fa::create_dir_all(app.join("src")).expect("app dir");
    fa::write(
        app.join("loft.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\n\
         lctab = { path = \"../lctab-0.1.0\" }\nlctab_a = { path = \"../lctab_a-0.1.0\" }\n",
    )
    .expect("write app manifest");
    // The backend is named first: its shim then waits for the layer to register.
    let file = app.join("src/main.loft");
    fa::write(
        &file,
        "use lctab_a;\nuse lctab;\nfn main() {\n  \
         println(\"{lctab::use_backend(lctab_a::table())} {lctab::apply(4)} {lctab::name()}\");\n}\n",
    )
    .expect("write program");
    // A per-file build parses every run (its parse reads headers no cached key holds), so
    // its second run starts from nothing cached and must still find the layer's header.  An
    // interpreted run builds nothing per file, so asking for it changes nothing there.
    for (mode, per_file) in [
        ("--interpret", "1"),
        ("--native-c", "0"),
        ("--native-c", "1"),
    ] {
        for run in ["cold", "warm"] {
            let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
                .env("LOFT_TIMEOUT", "600")
                .env("LOFT_TRACE_WARM", "1")
                .env("LOFT_PER_FILE", per_file)
                .env("XDG_CACHE_HOME", dir.join("cache"))
                .arg(mode)
                .arg(&file)
                .output()
                .expect("run loft");
            let said = String::from_utf8_lossy(&out.stderr);
            assert_eq!(
                String::from_utf8_lossy(&out.stdout),
                "true 19 lctab_a\n",
                "{mode} per file {per_file} {run}: {said}"
            );
            assert_eq!(
                said.contains("[warm] hit"),
                run == "warm" && (mode == "--interpret" || per_file == "0"),
                "{mode} per file {per_file} {run}: the second run of a whole build, and only \
                 it, starts from the cache: {said}"
            );
        }
    }
    // An edit of the backend alone runs its own job, which opens it by its path: the layer it
    // names in its manifest only is found from there.
    let backend = dir.join("lctab_a-0.1.0/src/lctab_a.loft");
    let text = fa::read_to_string(&backend).expect("read the backend");
    assert!(
        !text.lines().any(|l| l.trim_start().starts_with("use ")),
        "the backend names the layer in its manifest alone"
    );
    // A source edited within the second its header was written in reads as older than it.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    fa::write(&backend, format!("{text}\n// edited\n")).expect("edit the backend");
    let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .env("LOFT_TIMEOUT", "600")
        .env("LOFT_PER_FILE", "1")
        .env("XDG_CACHE_HOME", dir.join("cache"))
        .arg("--native-c")
        .arg(&file)
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "true 19 lctab_a\n",
        "the backend edited: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// `#c_twin`: the interpreter runs a twin's loft body and the C backend calls its C routine, and
/// the two answer the same — a vector crossing with its count, a float crossing as itself.  The
/// C calls the routines rather than compiling the bodies.  Hand-computed: `[10, 20, 30]` weighed
/// from 2 is 10*2 + 20*3 + 30*4 = 200; 1.25 scaled by 6 is 7.5.  A guard that could pass having
/// called no routine is none, so the arguments are known only at run time.
#[test]
fn a_c_twin_runs_its_body_and_the_c_backend_its_routine() {
    if !have_cc() {
        eprintln!("skipped: no `cc` on PATH");
        return;
    }
    // The weight comes from the run (`ticks()` is never negative), so no call is folded at
    // compile time: the routine itself runs.
    let src = "use lcshim::*;\n\
fn main() {\n\
  k = if ticks() >= 0 { 2 } else { 3 };\n\
  v = [10, 20, 30];\n\
  println(\"{twin_weigh(v, k)} {twin_scale(1.25, k * 3)}\");\n\
}\n";
    let want = "200 7.5\n";
    let libdir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/c_abi/pkg");
    let dir = scratch("twin");
    let file = dir.join("twin.loft");
    fa::write(&file, src).expect("write program");
    let loft = env!("CARGO_BIN_EXE_loft");
    for mode in ["--interpret", "--native-c"] {
        let out = loft::platform::process::harness_command(loft)
            .arg(mode)
            .arg("--lib")
            .arg(&libdir)
            .arg(&file)
            .output()
            .expect("run loft");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            want,
            "{mode}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let c = dir.join("twin.c");
    let emit = loft::platform::process::harness_command(loft)
        .arg("--emit-c")
        .arg(&c)
        .arg("--lib")
        .arg(&libdir)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emit.status.success(),
        "{}",
        String::from_utf8_lossy(&emit.stderr)
    );
    let unit = fa::read_to_string(&c).expect("read the C");
    assert!(
        unit.contains("lcs_twin_weigh") && unit.contains("lcs_twin_scale"),
        "the C calls the twins' routines"
    );
}

/// `@C158` — a library declares no C compile or link flags: a `[c]` section's `cflags` and
/// `ldflags` reach neither its shim's compile nor the unit's link.  The package declares a flag
/// that would stop its second shim source at `#error` and a link of a library that does not
/// exist; the C still emits, builds and answers `9 / 2` from that source and `17 % 5` from the
/// first.  A build that honours either key fails here, which reopens the decision.
#[test]
fn a_library_declares_no_c_flags_and_none_reach_the_build() {
    if !have_cc() {
        eprintln!("skipped: no `cc` on PATH");
        return;
    }
    let fixture =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/c_abi/pkg/lcshim");
    let dir = scratch("c158");
    let pkg = dir.join("pkg").join("lcshim");
    fa::create_dir_all(pkg.join("src")).expect("mkdir package");
    for f in ["lc_shim.c", "lc_shim_two.c", "lcshim.loft"] {
        fa::copy(fixture.join("src").join(f), pkg.join("src").join(f)).expect("copy source");
    }
    let shim = pkg.join("src").join("lc_shim_two.c");
    let text = fa::read_to_string(&shim).expect("read shim");
    fa::write(
        &shim,
        format!(
            "#ifdef LOFT_C158_FLAG_REACHED\n#error a [c] cflags value reached the shim\n#endif\n{text}"
        ),
    )
    .expect("write shim");
    let toml = fa::read_to_string(fixture.join("loft.toml")).expect("read manifest");
    assert!(
        toml.trim_end().ends_with("lc_shim_two.c\""),
        "the fixture's [c] section ends it"
    );
    fa::write(
        pkg.join("loft.toml"),
        format!(
            "{toml}cflags = \"-DLOFT_C158_FLAG_REACHED\"\nldflags = \"-lloft_c158_no_such_library\"\n"
        ),
    )
    .expect("write manifest");
    let file = dir.join("flags.loft");
    fa::write(
        &file,
        "use lcshim::*;\nfn main() {\n  println(\"{shim_half(9)} {shim_mod(17, 5)}\");\n}\n",
    )
    .expect("write program");
    let loft = env!("CARGO_BIN_EXE_loft");
    let c = dir.join("flags.c");
    let emit = loft::platform::process::harness_command(loft)
        .arg("--emit-c")
        .arg(&c)
        .arg("--lib")
        .arg(dir.join("pkg"))
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emit.status.success(),
        "the shim builds with loft's fixed flags alone: {}",
        String::from_utf8_lossy(&emit.stderr)
    );
    let unit = fa::read_to_string(&c).expect("read the C");
    let links: Vec<&str> = unit
        .lines()
        .filter_map(|l| {
            l.strip_prefix("/* link: ")
                .and_then(|l| l.strip_suffix(" */"))
        })
        .collect();
    assert!(
        !unit.contains("loft_c158") && !unit.contains("LOFT_C158"),
        "a declared flag reached the unit: {links:?}"
    );
    let exe = dir.join("flags");
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-O1"])
        .arg(&c)
        .arg("-o")
        .arg(&exe)
        .arg("-lm")
        .args(&links)
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "cc rejected the unit:\n{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let out = loft::platform::process::harness_command(&exe)
        .output()
        .expect("run the C program");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "4 2\n",
        "the C program"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// @PLN203 C1 — `loft --native-c` drives the C: it emits the program, builds it with the host's
/// C compiler, caches the binary beside the program (`.loft/cache/native-c-<key>`) and runs it
/// with the program's arguments and its exit status.  The run bounds reach the C binary as they
/// reach the interpreter: `LOFT_MEMORY_LIMIT` stops a growth that crosses it and says so,
/// `LOFT_TIMEOUT` stops the run with 124.  Every value is computed by hand.
#[test]
fn native_c_builds_caches_and_runs_the_program_under_the_run_bounds() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("driver");
    let _ = fa::remove_dir_all(dir.join(".loft"));
    let file = dir.join("drive.loft");
    // 1² + … + 10² = 385; two arguments; the exit status is the argument count + 4 = 6.
    fa::write(
        &file,
        "fn main() {\n  s = 0;\n  for i in 1..=10 { s += i * i; }\n  a = arguments();\n  \
         println(\"sum {s} args {len(a)} {a[0]}{a[1]}\");\n  exit(len(a) + 4);\n}\n",
    )
    .expect("write program");
    let run = || {
        loft::platform::process::harness_command(loft)
            .arg("--native-c")
            .arg(&file)
            .args(["x", "y"])
            // This test reads the cache beside the program, not the harness's shared one.
            .env_remove("LOFT_NATIVE_CACHE_DIR")
            .env_remove("LOFT_NATIVE_NO_CACHE")
            .output()
            .expect("run loft --native-c")
    };
    for round in ["cold", "cached"] {
        let out = run();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "sum 385 args 2 xy\n",
            "{round} run: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.status.code(), Some(6), "{round} run's exit status");
    }
    let cached: Vec<String> = fa::read_dir(dir.join(".loft").join("cache"))
        .expect("the cache directory")
        .into_iter()
        .filter_map(|p| fa::file_name(&p))
        .filter(|n| n.starts_with("native-c-"))
        .collect();
    assert_eq!(
        cached.len(),
        1,
        "one cached binary for one program: {cached:?}"
    );

    // A vector of 2²⁰ integers needs 8 MiB of store; the limit is 1 MiB.
    let grow = dir.join("grow.loft");
    fa::write(
        &grow,
        "fn main() {\n  v: vector<integer> = [];\n  for i in 0..1048576 { v += [i]; }\n  \
         println(\"{len(v)}\");\n}\n",
    )
    .expect("write program");
    let out = loft::platform::process::harness_command(loft)
        .arg("--native-c")
        .arg(&grow)
        .env("LOFT_MEMORY_LIMIT", "1M")
        .output()
        .expect("run loft --native-c");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && out.stdout.is_empty(),
        "the growth past 1 MiB stops the run before it prints: {err}"
    );
    assert!(
        err.contains("store memory limit reached") && err.contains("limit 1.0 MiB"),
        "the report names the limit: {err}"
    );
    // Without the limit the same program runs to its end.
    let out = loft::platform::process::harness_command(loft)
        .arg("--native-c")
        .arg(&grow)
        .env_remove("LOFT_MEMORY_LIMIT")
        .output()
        .expect("run loft --native-c");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "1048576\n");

    // A loop no compiler can fold (the generator never reaches -1) stopped at its deadline.
    let spin = dir.join("spin.loft");
    fa::write(
        &spin,
        "fn main() {\n  x = 1;\n  n = 0;\n  while x != -1 { x = (x * 1103515245 + 12345) % 2147483648; \
         n += 1; }\n  println(\"{n}\");\n}\n",
    )
    .expect("write program");
    // Built first, so the timed run spends its time in the program and not in `cc`; the driver's
    // own deadline names a phase, the C's does not.  Reading the program again took more than
    // a second on a loaded Windows runner.
    let check = loft::platform::process::harness_command(loft)
        .args(["--check", "--native-c"])
        .arg(&spin)
        .output()
        .expect("run loft --check --native-c");
    assert_eq!(String::from_utf8_lossy(&check.stdout), "ok\n");
    let started = std::time::Instant::now();
    let out = loft::platform::process::harness_command(loft)
        .arg("--native-c")
        .arg(&spin)
        .env("LOFT_TIMEOUT", "8")
        .output()
        .expect("run loft --native-c");
    assert_eq!(
        out.status.code(),
        Some(124),
        "the deadline's status: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    // The program is handed what the driver left of the 8 seconds, in whole seconds.
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        said.contains("[timeout] deadline reached after ") && said.contains("s (graceful)\n"),
        "the deadline says so: {said}"
    );
    assert!(
        started.elapsed() < std::time::Duration::from_secs(60),
        "the bound held"
    );
}

/// @PLN203 C1 — the C logs what the interpreter logs (`src/c/loft_log.h`, a port of
/// `logger.rs`): a `log.conf` beside the program names the file, the level and a rate limit of
/// two per site, so of four `log_info` records at one line two are written; `production = true`
/// makes the failed assert and the panic records the program continues past, and the run exits
/// 1.  The lines, timestamps aside, are computed by hand and both backends must write them.
#[test]
fn the_c_logs_what_the_interpreter_logs() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let loft = env!("CARGO_BIN_EXE_loft");
    let want_log = "INFO   p.loft:2  tick 0\nINFO   p.loft:2  tick 1\nWARN   p.loft:3  warned\n\
                    ERROR  p.loft:4  [assertion_failed] assertion failed: one is two\n\
                    FATAL  p.loft:5  [user_panic] panic: gone\n";
    for backend in ["--interpret", "--native-c"] {
        let dir = scratch(&format!("log{}", backend.trim_start_matches('-')));
        let _ = fa::remove_file(dir.join("out.log"));
        fa::write(
            dir.join("log.conf"),
            "[log]\nfile = out.log\nlevel = info\nproduction = true\n\n[rate_limit]\nper_site = 2\n",
        )
        .expect("write log.conf");
        let file = dir.join("p.loft");
        fa::write(
            &file,
            "fn main() {\n  for i in 0..4 { log_info(\"tick {i}\"); }\n  log_warn(\"warned\");\n  \
             assert(1 == 2, \"one is two\");\n  panic(\"gone\");\n  println(\"after\");\n}\n",
        )
        .expect("write program");
        let out = loft::platform::process::harness_command(loft)
            .arg(backend)
            .arg(&file)
            .output()
            .expect("run loft");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "after\n",
            "{backend}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            out.status.code(),
            Some(1),
            "{backend}: a production fault counts"
        );
        let log = fa::read_to_string(dir.join("out.log")).expect("the log file");
        // `2026-10-26T14:31:51.962Z ` — the timestamp is 24 characters and a space.
        let lines: String = log
            .lines()
            .map(|l| format!("{}\n", l.get(25..).unwrap_or("")))
            .collect();
        assert_eq!(lines, want_log, "{backend}'s log");
        assert!(
            log.lines()
                .all(|l| l.len() > 24 && l.as_bytes()[23] == b'Z'),
            "{backend}: every record starts with a UTC timestamp: {log}"
        );
    }
}

/// @PLN203 C6 — `--native-c --native-wasm` writes the program as a wasm32-wasi module through
/// the C and clang, and a WASI host runs it to the interpreter's answer.  The values are
/// computed by hand: 1² + … + 10² = 385; a text built in a loop; a hash lookup.  Skipped where
/// clang, `wasm-ld` or `wasmtime` is missing.
#[test]
fn native_c_writes_a_wasm_module_a_wasi_host_runs() {
    let have = |tool: &str| {
        loft::platform::process::harness_command(tool)
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    };
    if !have("clang") || !have("wasm-ld") || !have("wasmtime") {
        eprintln!("skipped: needs clang, wasm-ld and wasmtime");
        return;
    }
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("wasm");
    let file = dir.join("w.loft");
    fa::write(
        &file,
        "struct P { k: integer, v: text }\nfn main() {\n  s = 0;\n  for i in 1..=10 { s += i * i; }\n  \
         t = \"\";\n  for i in 0..4 { t += \"{i}-\"; }\n  h: hash<P[k]> = [P { k: 7, v: \"seven\" }];\n  \
         println(\"{s} {t} {h[7].v}\");\n}\n",
    )
    .expect("write program");
    let wasm = dir.join("w.wasm");
    let build = loft::platform::process::harness_command(loft)
        .args(["--native-c", "--native-wasm"])
        .arg(&wasm)
        .arg(&file)
        .output()
        .expect("run loft --native-wasm");
    if String::from_utf8_lossy(&build.stderr).contains("toolchain is incomplete") {
        eprintln!("skipped: no WASI sysroot for clang");
        return;
    }
    assert!(
        build.status.success(),
        "the module builds: {}",
        String::from_utf8_lossy(&build.stderr)
    );
    let out = loft::platform::process::harness_command("wasmtime")
        .args(["-W", "exceptions=y"])
        .arg(&wasm)
        .output()
        .expect("run wasmtime");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "385 0-1-2-3- seven\n",
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// @PLN203 C5 — `loft --tests --native-c` runs a file's tests on the C: one unit, one process
/// per test, each test's verdict reported as the interpreter's runner reports it.  `sq_bad`
/// asserts 3² = 10 and fails with its message; the other two pass; a test's stores do not
/// reach the next (`counts` sees an empty vector though `fills` ran before it).
#[test]
fn native_c_runs_a_files_tests_one_process_each() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("ctests");
    let file = dir.join("t.loft");
    fa::write(
        &file,
        "fn sq(x: integer) -> integer { x * x }\nfn fills() { v: vector<integer> = [1, 2, 3]; \
         assert(len(v) == 3, \"three\"); }\nfn sq_bad() { assert(sq(3) == 10, \"ten\"); }\n\
         fn counts() { w: vector<integer> = []; assert(len(w) == 0, \"empty\"); }\n",
    )
    .expect("write tests");
    for backend in ["--native-c", "--interpret"] {
        // Under the leak gate, as the language suite runs `loft test`: a store the C leaves
        // behind would fail a test that passes.
        let out = loft::platform::process::harness_command(loft)
            .args(["--tests", backend])
            .arg(&file)
            .env("LOFT_LEAK_CHECK", "1")
            .output()
            .expect("run loft --tests");
        let all = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            out.status.code(),
            Some(1),
            "{backend}: one test fails\n{all}"
        );
        assert!(
            all.contains("t.loft::sq_bad  —  assertion failed: ten"),
            "{backend}: the failure names its test and message\n{all}"
        );
        assert!(
            all.contains("1 failed; 2 passed; 3 total"),
            "{backend}: the other two pass\n{all}"
        );
    }
}

/// @PLN203 C4 — `par` on threads in the C (`loft_par_run`): a scalar worker, one with a captured
/// extra, and a text worker over records each run on four threads and answer what the rows give
/// in order; `LOFT_TRACE_PAR_WORKERS` reports four workers for each and ONE for `par(…, 1)`, so
/// the instrument can fail.  Hand-computed: Σi² over 0..10000 = 9999·10000·19999/6 =
/// 333283335000; 3·Σi = 3·49995000 = 149985000; the labels `n0`…`n99` are 10·2 + 90·3 = 290
/// characters.
#[test]
fn par_runs_on_threads_in_the_c_and_answers_as_in_order() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let src = r#"
struct It { name: text, n: integer }
fn sq(x: integer) -> integer { x * x }
fn label(it: const It) -> text { "{it.name}{it.n}" }
fn scaled(x: integer, k: integer) -> integer { x * k }
fn main() {
  v: vector<integer> = [];
  for i in 0..10000 { v += [i]; }
  s = 0;
  for x in v par(r = sq(x), 4) { s += r; }
  k = 3;
  u = 0;
  for x in v par(m = scaled(x, k), 4) { u += m; }
  items: vector<It> = [];
  for i in 0..100 { items += [It { name: "n", n: i }]; }
  t = 0;
  for it in items par(l = label(it), 4) { t += len(l); }
  one = 0;
  for x in v par(r = sq(x), 1) { one += r; }
  println("{s} {u} {t} {one}");
}
"#;
    let want = "333283335000 149985000 290 333283335000\n";
    let dir = scratch("parthreads");
    let file = dir.join("p.loft");
    fa::write(&file, src).expect("write program");
    let loft = env!("CARGO_BIN_EXE_loft");
    let interp = loft::platform::process::harness_command(loft)
        .arg("--interpret")
        .arg(&file)
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&interp.stdout),
        want,
        "the interpreter"
    );
    let out = loft::platform::process::harness_command(loft)
        .arg("--native-c")
        .arg(&file)
        .env("LOFT_TRACE_PAR_WORKERS", "1")
        .output()
        .expect("run loft --native-c");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        want,
        "the C: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let workers: Vec<String> = String::from_utf8_lossy(&out.stderr)
        .lines()
        .filter_map(|l| l.split("distinct_workers=").nth(1).map(str::to_string))
        .collect();
    assert_eq!(workers, ["4", "4", "4", "1"], "workers per par loop");
}

/// @PLN203 C6 — `--native-c --html` writes the one page `--html` writes, hosting the program's
/// wasm32-wasi module on the WASI layer the page carries (`doc/loft-wasi.js`): the module, run
/// from its exported `loft_start` by the node harness every page cell uses, prints what the
/// program prints and ends with the status `exit` gave it.
/// Hand-computed: Σi² over 1..=10 = 385; a text built in a loop; a hash lookup; `exit(3)`.
/// Skipped where clang, `wasm-ld` or Node is missing.
#[test]
fn native_c_html_page_runs_its_program() {
    let have = |tool: &str| {
        loft::platform::process::harness_command(tool)
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    };
    if !have("clang") || !have("wasm-ld") || !have("node") {
        eprintln!("skipped: needs clang, wasm-ld and node");
        return;
    }
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("html");
    let file = dir.join("page.loft");
    fa::write(
        &file,
        "struct P { k: integer, v: text }\nfn main() {\n  s = 0;\n  for i in 1..=10 { s += i * i; }\n  \
         t = \"\";\n  for i in 0..4 { t += \"{i}-\"; }\n  h: hash<P[k]> = [P { k: 7, v: \"seven\" }];\n  \
         println(\"{s} {t} {h[7].v}\");\n  exit(3);\n}\n",
    )
    .expect("write program");
    let html = dir.join("page.html");
    let build = loft::platform::process::harness_command(loft)
        .args(["--native-c", "--html"])
        .arg(&html)
        .arg(&file)
        .output()
        .expect("run loft --html");
    if String::from_utf8_lossy(&build.stderr).contains("toolchain is incomplete") {
        eprintln!("skipped: no WASI sysroot for clang");
        return;
    }
    assert!(
        build.status.success(),
        "the page builds: {}",
        String::from_utf8_lossy(&build.stderr)
    );
    let page = fa::read_to_string(&html).expect("read the page");
    let marker = "const wasmB64=\"";
    let at = page.find(marker).expect("the page carries its module") + marker.len();
    let b64 = &page[at..at + page[at..].find('"').expect("the module's closing quote")];
    let wasm = dir.join("page.wasm");
    fa::write(&wasm, loft::base64::decode(b64)).expect("write the module");
    let out = loft::platform::process::harness_command("node")
        .arg(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tools/wasm_repro.mjs"))
        .arg(&wasm)
        .output()
        .expect("run node");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "385 0-1-2-3- seven\n",
        "{stderr}"
    );
    assert!(
        stderr.contains("exited with status 3"),
        "the page reports the program's exit status\n{stderr}"
    );
}

// Guards the finding written up in doc/security/2026-11-html-ship-url-switches.md.
/// A page takes `LOFT_*` switches from its query string so a developer can arm one in the
/// browser; a page built to ship does not — its URL is whoever made the link's to write.  The
/// same program exported both ways: the development page reads `location.search`, the shipped
/// one carries an installer that does nothing.  Skipped where clang or `wasm-ld` is missing.
#[test]
fn a_shipped_page_takes_no_switch_from_its_url() {
    let have = |tool: &str| {
        loft::platform::process::harness_command(tool)
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    };
    if !have("clang") || !have("wasm-ld") {
        eprintln!("skipped: needs clang and wasm-ld");
        return;
    }
    let dir = scratch("html_env");
    let file = dir.join("page.loft");
    fa::write(&file, "fn main() {\n  println(\"page\");\n}\n").expect("write program");
    let page = |ship: bool| -> Option<String> {
        let html = dir.join(if ship { "ship.html" } else { "dev.html" });
        let mut cmd = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
        if ship {
            cmd.arg("--ship");
        }
        let build = cmd
            .args(["--native-c", "--html"])
            .arg(&html)
            .arg(&file)
            .output()
            .expect("run loft --html");
        if String::from_utf8_lossy(&build.stderr).contains("toolchain is incomplete") {
            return None;
        }
        assert!(
            build.status.success(),
            "the page builds (ship {ship}): {}",
            String::from_utf8_lossy(&build.stderr)
        );
        Some(fa::read_to_string(&html).expect("read the page"))
    };
    let (Some(dev), Some(ship)) = (page(false), page(true)) else {
        eprintln!("skipped: no WASI sysroot for clang");
        return;
    };
    // The reader is the loop that forwards every `LOFT_`-prefixed parameter.
    let reader = "k.startsWith(\"LOFT_\")";
    assert!(
        dev.contains(reader) && dev.contains("loftInstallEnv(instance"),
        "a development page reads its switches from the URL"
    );
    assert!(
        !ship.contains(reader) && ship.contains("function loftInstallEnv() {}"),
        "a shipped page does not"
    );
}

/// Does `cc` build and run an AddressSanitizer program with its leak check on?  Probed under
/// the options the test runs with, so a host whose sanitizer has no leak check (macOS's) or a
/// box without the runtime skips rather than fails.
fn have_asan(dir: &std::path::Path) -> bool {
    if !have_cc() {
        return false;
    }
    let src = dir.join("asan_probe.c");
    let exe = dir.join("asan_probe");
    fa::write(&src, "int main(void) { return 0; }\n").expect("write probe");
    loft::platform::process::harness_command("cc")
        .args(["-fsanitize=address"])
        .arg(&src)
        .arg("-o")
        .arg(&exe)
        .output()
        .is_ok_and(|o| o.status.success())
        && loft::platform::process::harness_command(&exe)
            .env("ASAN_OPTIONS", "detect_leaks=1")
            .output()
            .is_ok_and(|o| o.status.success())
}

/// `prog` written as C by the `loft` binary, built under AddressSanitizer and UBSan, run from
/// `cwd` with the leak check on: its exit status, stdout and stderr.
fn run_asan(
    dir: &std::path::Path,
    prog: &std::path::Path,
    cwd: &std::path::Path,
) -> (i32, String, String) {
    let stem = fa::file_stem(prog).unwrap_or_else(|| "p".into());
    let c = dir.join(format!("{stem}.c"));
    let exe = dir.join(&stem);
    let emit = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .arg("--emit-c")
        .arg(&c)
        .arg(prog)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emit.status.success(),
        "{stem}: {}",
        String::from_utf8_lossy(&emit.stderr)
    );
    let inc = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/c");
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-O1", "-g", "-DLOFT_CALL_CHAIN", "-pthread"])
        .args(["-fsanitize=address,undefined", "-fno-omit-frame-pointer"])
        .arg(format!("-I{}", inc.display()))
        .arg(&c)
        .args(unit_links(&c))
        .arg("-o")
        .arg(&exe)
        .args(["-lm", "-ldl"])
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "{stem}: {}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let mut run = loft::platform::process::harness_command(&exe);
    run.current_dir(cwd)
        .env("ASAN_OPTIONS", "detect_leaks=1")
        .env_remove("LOFT_SOURCE_DIR");
    // `HALTS`' 10 000-deep `down` costs 1136 bytes a level under GCC 15's sanitizer (11 MiB),
    // past the usual 8 MiB; the depth is what the guard measures, so the stack grows to fit.
    loft::platform::process::harness_stack(&mut run, 64 << 20);
    let out = run.output().expect("run the program");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// Faults that end a test inside frames holding texts, for the leak check below: a 2 000-deep
/// recursion (the hold stack grows past its first 64 frames five times — deeper outgrows an 8 MB
/// stack under AddressSanitizer with gcc 15, two C frames a level), a tuple's texts, and a lazy driver's CONTAINED fault, twenty
/// times, under a caller whose own text must survive each one.  Beside them a passing test whose
/// generic loop moves a callback's `(integer, text)` into one local per pass: on the build before
/// the fix every pass but the last left the old tuple's text allocated.  And a halt after a
/// call of a function whose answer is written into the caller's buffer (its `__wr` twin): the
/// twin's held texts must leave the held list as it returns, or the halt frees through a
/// frame that has ended (AddressSanitizer: stack-use-after-scope in `loft_release_held`).
const HALTS: &str = r#"
fn down(n: integer) -> text {
  own = "level {n}";
  if n == 0 {
    assert(false, "bottom {own}");
  }
  r = down(n - 1);
  "{own}/{r}"
}

// @EXPECT_FAIL: bottom level 0
fn test_a_deep_recursion_halts() {
  x = down(2000);
  assert(len(x) > 0, "never");
}

fn pair(k: integer) -> (text, text) {
  ("left {k}", "right {k}")
}

// @EXPECT_FAIL: tuple left 7 right 7
fn test_a_tuple_of_texts_at_a_halt() {
  p = pair(7);
  (a, b) = p;
  assert(len(a) < 0, "tuple {a} {b}");
}

struct LuPerson { id: integer, nm: text }
struct LuWorld { people: hash<LuPerson[id]> = [] }

fn lazy_fetch(coll: hash<LuPerson[id]>, source: text, key_int: integer, key_text: text) -> integer {
  mine = "driver {key_int} {source}";
  assert(key_int != 1, "driver faults holding {mine}");
  coll += [LuPerson { id: key_int, nm: "ok-{key_int}" }];
  1
}

fn test_a_contained_fault_keeps_the_callers_texts() {
  outer = "caller {6 * 7}";
  w = LuWorld { };
  _ = store_bind_lazy(w.people, "duckdb:unwind");
  for _i in 0..20 {
    r = w.people[1];
    assert(r == null, "a faulted fetch answers null");
  }
  after = "{outer} still {len(outer)}";
  assert(after == "caller 42 still 9", "got {after}");
  two = w.people[2];
  assert(two != null && two.nm == "ok-2", "the next fetch inserts");
}

fn quoted(t: text) -> text {
  t.replace("'", "\"").replace("<", "{{").replace(">", "}}")
}

// @EXPECT_FAIL: after quoted {"k":5}
fn test_a_halt_after_an_answer_written_into_the_callers_buffer() {
  q = quoted("<'k':5>");
  assert(len(q) < 0, "after quoted {q}");
}

fn test_after_them() {
  s = "after {10 + 1}";
  assert(s == "after 11", "got {s}");
}

fn app<U>(v: vector<integer>, f: fn(integer) -> U) -> vector<U> {
  out: vector<U> = [];
  for c in v { out += [f(c)]; }
  out
}

fn test_a_generic_callback_answers_tuples_of_texts() {
  t = app([1, 2, 3], |x| { (x, "w{x}") });
  assert(len(t) == 3 && t[0].1 == "w1" && t[2].1 == "w3" && t[1].0 == 2, "{t[1].1}");
}
"#;

/// loft#2198: a failed assert or a panic ends a C test by `longjmp`, past every scope-exit free,
/// so each text its frames held stayed allocated; a lazy driver's contained fault did the same
/// once per failed fetch.  Each function now names the texts its epilogue frees and the halt
/// releases them before it jumps — a contained one only above the driver.  Scored by
/// LeakSanitizer: on the build before the fix, 2121's six functions leaked 35 allocations, the
/// recursion and the tuple 58 leak records, and the driver one text per contained fault.  A
/// release that reached a live caller's text would show here as a use-after-free, or as
/// `caller 42` read wrong.
///
/// loft#2199: the program-directory anchor was a `loft_text` used as a C string with no
/// terminator, so `chdir` failed on the bytes after it (and the fault log read past it): run
/// from `/`, `directory()` answered `/` instead of the program's own directory.
#[test]
fn a_halted_c_test_releases_the_texts_its_frames_hold() {
    let dir = scratch("halt-release");
    if !have_asan(&dir) {
        eprintln!("skipped: no AddressSanitizer runtime for cc here");
        return;
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let halts = dir.join("halts.loft");
    fa::write(&halts, HALTS).expect("write halts.loft");
    let guard = root.join("tests/scripts/2121-a-halted-frame-releases-the-texts-it-holds.loft");
    for prog in [guard.as_path(), halts.as_path()] {
        let (code, _, err) = run_asan(&dir, prog, &dir);
        assert!(
            code == 0 && !err.contains("Sanitizer") && !err.contains("runtime error:"),
            "{}: exit {code}\n{err}",
            prog.display()
        );
    }
    let anchor = dir.join("anchor.loft");
    fa::write(
        &anchor,
        "fn main() {\n  println(\"dir {directory()}\");\n}\n",
    )
    .expect("write");
    let (code, out, err) = run_asan(&dir, &anchor, std::path::Path::new("/"));
    let want = fa::canonical(&dir).expect("canonical scratch").native();
    assert_eq!(
        (code, out.trim_end()),
        (0, format!("dir {want}").as_str()),
        "{err}"
    );
}

/// `@FR-L-Null-Text` — the null text is a view with NO pointer, and the C library declares the
/// pointer of `fwrite`, `memchr` and `memcpy` never null whatever the length (CERT C `EXP34-C`,
/// [CERT_C.md](../doc/claude/CERT_C.md)).  So a text of no bytes is not handed to them: printed,
/// written to standard error, given to the host, named as an environment variable, or carried
/// by a panic or a failed assertion, an absent text reaches no C library call.  The answers are
/// the interpreter's: `print` writes a text's bytes (none), `println` formats it (`null`).
///
/// @falsified-at a6bdeea0b with `loft_print`'s early return and `loft_fput`'s and
/// `loft_env_variable`'s length tests removed: the first program's standard error opens with
/// `writes.c:3669:9: runtime error: null pointer passed as argument 1, which is declared to
/// never be null`.
#[test]
fn an_absent_text_reaches_no_c_library_call() {
    let dir = scratch("null-text-libc");
    if !have_asan(&dir) {
        eprintln!("skipped: no AddressSanitizer runtime for cc here");
        return;
    }
    let absent = "env_variable(\"LOFT_GUARD_NO_SUCH_VARIABLE\")";
    let run = |name: &str, body: &str| {
        let prog = dir.join(format!("{name}.loft"));
        fa::write(&prog, format!("fn main() {{\n  n = {absent};\n{body}}}\n")).expect("write");
        run_asan(&dir, &prog, &dir)
    };
    let (code, out, err) = run(
        "writes",
        "  print(n);\n  println(n);\n  eprint(n);\n  eprintln(n);\n  host_output(n);\n  \
         e = env_variable(n);\n  println(\"env [{e}]\");\n",
    );
    assert_eq!(
        (code, out.as_str(), err.as_str()),
        (0, "null\nenv [null]\n", "null\n\n")
    );
    for (name, body, says) in [
        ("panics", "  panic(n);\n", "error: panic: \n"),
        (
            "asserts",
            "  assert(n != null, n);\n",
            "error: assertion failed: \n",
        ),
    ] {
        let (code, _, err) = run(name, body);
        assert!(
            code == 1 && err.starts_with(says) && !err.contains("runtime error:"),
            "{name}: exit {code}\n{err}"
        );
    }
}

/// `@C196` — a test that halts leaves its frames by `longjmp`, past every scope-exit free; the
/// test main releases, at that test's end, every store the test made and did not free:
/// teardown, as a process exit is, with no owner chosen.  A test expected to fail passes by
/// halting, so the exit leak report runs after it; on a build without the release the store
/// its frame held is still live there.  The emitted unit compiles the expected failure in;
/// `loft test --native` skips one, so this guard builds the unit itself.
///
/// @falsified-at fb0a76340e + this change and `loft_release_stores_since`'s free loop
/// disabled: `Warning: 1 stores not freed at program exit: kt=… Big×1`.
#[test]
fn a_halted_c_test_releases_the_stores_its_frames_made() {
    if !have_cc() {
        eprintln!("skipped: no cc here");
        return;
    }
    let dir = scratch("halt-stores");
    let prog = dir.join("halt_stores.loft");
    fa::write(
        &prog,
        r#"
struct Big { v: vector<integer> }
// @EXPECT_FAIL: halts holding
fn test_halts_holding_a_store() {
  b = Big { v: [for i in 0..100 { i }] };
  t = "text {len(b.v)}";
  assert(false, "halts holding {t}");
}
fn test_after() {
  c = Big { v: [1, 2, 3] };
  assert(len(c.v) == 3, "after");
}
"#,
    )
    .expect("write halt_stores.loft");
    let c = dir.join("halt_stores.c");
    let exe = dir.join("halt_stores");
    let emit = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .arg("--emit-c")
        .arg(&c)
        .arg(&prog)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emit.status.success(),
        "{}",
        String::from_utf8_lossy(&emit.stderr)
    );
    let inc = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/c");
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-O1"])
        .arg(format!("-I{}", inc.display()))
        .arg(&c)
        .args(unit_links(&c))
        .arg("-o")
        .arg(&exe)
        .arg("-lm")
        .args(loft::platform::c_thread_link_args())
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let run = loft::platform::process::harness_command(&exe)
        .env("LOFT_NATIVE_LEAK_CHECK", "1")
        .output()
        .expect("run the test unit");
    let err = String::from_utf8_lossy(&run.stderr);
    assert!(
        run.status.success() && err.contains("halts holding") && !err.contains("not freed"),
        "exit {:?}\nstderr: {err}",
        run.status.code()
    );
}

/// @PLN203 — the natives of an `in_binary` library (`[native] in_binary = true`: implemented in
/// loft's own binary) run on the C when its runtime carries them, and refuse by name when it
/// does not.  `lib/process`'s `process_run` is carried (`loft_process.h`): the values below are
/// computed by hand — a run's code and both streams, a signal as 128 + n, a program that cannot
/// start, a timeout's -2, a cursor's lines — and the interpreter must give the same lines.
/// `engine_host`'s `rebuild_status` runs on both: a program the driver did not start has no build
/// in flight, so both answer idle (0) rather than the "not loaded" stub.
#[test]
fn in_binary_natives_run_on_the_c_as_on_the_interpreter() {
    if !have_cc() || !loft::platform::c_runtime_posix_host() {
        eprintln!("skipped: no cc on PATH, or not a POSIX host");
        return;
    }
    let loft = env!("CARGO_BIN_EXE_loft");
    let lib = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("lib");
    let dir = scratch("inbinary");
    let file = dir.join("p.loft");
    fa::write(
        &file,
        "use process::*;\nfn main() {\n  \
         both: Command = \"sh -c 'echo out; echo err >&2; exit 3'\";\n  b = both.run();\n  \
         println(\"run {b.ok} {b.code} [{b.stdout.trim()}] [{b.stderr.trim()}]\");\n  \
         killed: Command = \"sh -c 'kill -TERM $$'\";\n  println(\"signal {killed.run().code}\");\n  \
         missing: Command = \"no-such-program-for-loft\";\n  m = missing.run();\n  \
         println(\"missing {m.code} {m.stderr.starts_with(\\\"no-such-program-for-loft: \\\")}\");\n  \
         slow: Command = \"sleep 5\";\n  t = slow.run(\"\", 100);\n  \
         println(\"timeout {t.code} {t.timed_out}\");\n  \
         three: Command = \"sh -c 'echo a; echo b >&2; echo c'\";\n  n = 0;\n  \
         for l in three.lines() { n += 1; println(\"line {n} {l}\"); }\n}\n",
    )
    .expect("write program");
    let want = "run false 3 [out] [err]\nsignal 143\nmissing -1 true\ntimeout -2 true\n\
                line 1 a\nline 2 c\n";
    for backend in ["--native-c", "--interpret"] {
        let out = loft::platform::process::harness_command(loft)
            .arg(backend)
            .arg("--lib")
            .arg(&lib)
            .arg(&file)
            .env("LOFT_TIMEOUT", "120")
            .output()
            .expect("run loft");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            want,
            "{backend}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let host = dir.join("h.loft");
    fa::write(
        &host,
        "use engine_host;\nfn main() { println(\"{engine_host::rebuild_status()}\"); }\n",
    )
    .expect("write program");
    for backend in ["--native-c", "--interpret"] {
        let out = loft::platform::process::harness_command(loft)
            .arg(backend)
            .arg("--lib")
            .arg(&lib)
            .arg(&host)
            .env("LOFT_TIMEOUT", "120")
            .output()
            .expect("run loft");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "0\n",
            "{backend}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// @PLN203 C5 — `lib/engine_host`'s kernel on the C (`loft_engine.h`) and on the interpreter,
/// driven from outside by a WebSocket and a UDP peer, every message written out by hand: the
/// 101 response carries the cid and UDP session key (`X-Loft-UDP`); the connect handler's
/// greeting arrives (`hello 0`, the first slot's cid); a text frame is echoed; a sealed hello
/// is acked with a sealed `A` (`tests/common/udp_wire.rs`); a sealed datagram of a declared
/// sync kind reaches `on_event` at the next tick and is echoed over the WebSocket, while one
/// under another key does not; `quit` stops the run and the program exits 0.
/// A port free for TCP AND UDP at once: the engine host binds both on one number, and a port
/// free for TCP alone was taken for UDP by a test running beside it on a busy Windows leg — the
/// host then served without UDP (no `X-Loft-UDP` offer), as it should.
/// The tries alternate which protocol picks the number: Windows reserves blocks of ports for
/// one protocol only (`netsh int ipv4 show excludedportrange protocol=udp`), and the TCP
/// numbers it hands out one after another all fell inside a reserved UDP block on a CI leg.
fn free_tcp_and_udp_port() -> u16 {
    let mut last = None;
    for attempt in 0..64 {
        let tried = if attempt % 2 == 0 {
            let tcp = std::net::TcpListener::bind("127.0.0.1:0").expect("a free TCP port");
            let port = tcp.local_addr().expect("its address").port();
            std::net::UdpSocket::bind(("127.0.0.1", port)).map(|_| port)
        } else {
            let udp = std::net::UdpSocket::bind("127.0.0.1:0").expect("a free UDP port");
            let port = udp.local_addr().expect("its address").port();
            std::net::TcpListener::bind(("127.0.0.1", port)).map(|_| port)
        };
        match tried {
            Ok(port) => return port,
            Err(e) => last = Some(e),
        }
    }
    panic!("no port free for both TCP and UDP in 64 tries; the last refusal: {last:?}")
}

#[test]
fn the_engine_host_kernel_serves_the_same_on_the_c_and_the_interpreter() {
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};
    if !have_cc() || !loft::platform::c_runtime_has_sockets() {
        eprintln!("skipped: no cc on PATH, or a host without sockets");
        return;
    }
    let loft = env!("CARGO_BIN_EXE_loft");
    let lib = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("lib");
    for backend in ["--native-c", "--interpret"] {
        let port = free_tcp_and_udp_port();
        let dir = scratch(&format!("kernel{}", &backend[2..]));
        let file = dir.join("k.loft");
        fa::write(
            &file,
            format!(
                "use engine_host;\nstruct W {{ n: integer not null }}\nfn main() {{\n  \
                 w = W {{ n: 0 }};\n  engine_host::sync_class(7);\n  \
                 engine_host::run({port}, 5000,\n    fn(ev: engine_host::Event) {{\n      \
                 if ev.kind == 0 {{ engine_host::send(ev.cid, \"hello {{ev.cid}}\"); }}\n      \
                 if ev.kind == 1 {{\n        \
                 if ev.payload == \"quit\" {{ engine_host::stop(); return; }}\n        \
                 engine_host::broadcast(\"echo:{{ev.payload}}\");\n      }}\n    }},\n    \
                 fn() {{ w.n += 1; }});\n}}\n"
            ),
        )
        .expect("write program");
        let mut child = loft::platform::process::harness_command(loft)
            .arg(backend)
            .arg("--lib")
            .arg(&lib)
            .arg(&file)
            .env("LOFT_TIMEOUT", "120")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("start the kernel");
        // The C build compiles first: wait for the listener.
        let deadline = Instant::now() + Duration::from_secs(90);
        let ws = loop {
            if let Ok(s) = std::net::TcpStream::connect(("127.0.0.1", port)) {
                break s;
            }
            if Instant::now() > deadline || child.try_wait().ok().flatten().is_some() {
                let _ = child.kill();
                let out = child.wait_with_output().expect("kernel output");
                panic!(
                    "{backend}: the kernel never listened\n{}{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        ws.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        (&ws)
            .write_all(
                b"GET /ws HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
                  Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
            )
            .unwrap();
        let mut head = Vec::new();
        let mut b = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            (&ws).read_exact(&mut b).unwrap();
            head.push(b[0]);
        }
        let head = String::from_utf8_lossy(&head).to_string();
        assert!(head.starts_with("HTTP/1.1 101 "), "{backend}: {head}");
        assert!(
            head.contains("Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n"),
            "{backend}: the RFC 6455 sample key's accept value: {head}"
        );
        let seat = udp_wire::Seat::of(
            head.lines()
                .find_map(|l| l.strip_prefix("X-Loft-UDP: "))
                .unwrap_or_else(|| panic!("{backend}: no UDP offer: {head}"))
                .trim(),
        );
        assert_eq!(seat.cid, 0, "{backend}: the first connection's cid");
        let recv = || -> String {
            let mut h = [0u8; 2];
            (&ws).read_exact(&mut h).unwrap();
            assert_eq!(h[0], 0x81, "{backend}: an unmasked final text frame");
            let mut payload = vec![0u8; usize::from(h[1] & 0x7F)];
            (&ws).read_exact(&mut payload).unwrap();
            String::from_utf8(payload).unwrap()
        };
        let send = |text: &str| {
            let mask = [0x21u8, 0x43, 0x65, 0x87];
            let mut frame = vec![0x81u8, 0x80 | u8::try_from(text.len()).unwrap()];
            frame.extend_from_slice(&mask);
            frame.extend(text.bytes().enumerate().map(|(i, c)| c ^ mask[i % 4]));
            (&ws).write_all(&frame).unwrap();
        };
        assert_eq!(recv(), "hello 0", "{backend}: the connect greeting");
        send("ping");
        assert_eq!(recv(), "echo:ping", "{backend}: the echo");
        let udp = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        udp.set_read_timeout(Some(Duration::from_millis(300)))
            .unwrap();
        let mut ack = None;
        for _ in 0..20 {
            udp.send_to(&seat.hello(), ("127.0.0.1", port)).unwrap();
            let mut buf = [0u8; 128];
            if let Ok((n, _)) = udp.recv_from(&mut buf) {
                ack = seat.open(&buf[..n]);
                break;
            }
        }
        assert!(
            ack.as_ref().is_some_and(|(k, _, _)| *k == 'A'),
            "{backend}: the hello's sealed ack, got {ack:?}"
        );
        for d in seat.forged(b'S', 1 << 40, "7:forged") {
            udp.send_to(&d, ("127.0.0.1", port)).unwrap();
        }
        udp.send_to(&seat.sync(50, "7:pose"), ("127.0.0.1", port))
            .unwrap();
        assert_eq!(
            recv(),
            "echo:7:pose",
            "{backend}: the sealed sync datagram, at the next tick (a forged one is not applied)"
        );
        send("quit");
        let out = child.wait_with_output().expect("kernel output");
        assert!(
            out.status.success(),
            "{backend}: exit {:?}\n{}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            String::from_utf8_lossy(&out.stdout).contains(&format!(
                "engine_host: listening on ws://0.0.0.0:{port}/ (tick every 5000 us)"
            )),
            "{backend}: the listen line"
        );
    }
}

/// @PLN203 C8 — the connector half of `lib/engine_host`'s kernel (`loft_engine.h`): a listener
/// and a `run_client` seat, both loft programs on the same backend, every line written out by
/// hand.  The seat's frames are masked (RFC 6455 requires it of a client); its `7:pose` is a
/// declared sync kind, which reaches the listener over the WebSocket or, once the cookie's UDP
/// path is acked, as a datagram — the echo is the same either way; `http_fetch` to a port
/// nothing serves completes as a kind-3 event with a negative status, and the seat says `bye`
/// and stops in the same breath.  The `bye` must arrive: a seat that left its socket to the OS
/// was reset on Windows, which discards what the listener had not read yet.  The listener then
/// sees a kind-2 disconnect of cid 0 and stops.
#[test]
fn an_engine_host_seat_talks_to_its_listener_on_the_c_and_the_interpreter() {
    use std::time::{Duration, Instant};
    if !have_cc() || !loft::platform::c_runtime_has_sockets() {
        eprintln!("skipped: no cc on PATH, or a host without sockets");
        return;
    }
    let loft = env!("CARGO_BIN_EXE_loft");
    let lib = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("lib");
    for backend in ["--native-c", "--interpret"] {
        let port = free_tcp_and_udp_port();
        let dir = scratch(&format!("seat{}", &backend[2..]));
        let file = dir.join("pair.loft");
        fa::write(
            &file,
            "use engine_host;\nfn main() {\n  role = env_variable(\"ROLE\") ?? \"server\";\n  \
             port = (env_variable(\"PORT\") ?? \"0\") as integer ?? 0;\n  \
             engine_host::sync_class(7);\n  if role == \"client\" {\n    \
             engine_host::run_client(engine_host::default_host(), port, 5000,\n      \
             fn(ev: engine_host::Event) {\n        \
             if ev.kind == 0 { engine_host::client_send(\"ping\"); }\n        \
             if ev.kind == 1 {\n          println(\"client got {ev.payload}\");\n          \
             if ev.payload == \"echo:ping\" { engine_host::client_send(\"7:pose\"); }\n          \
             if ev.payload == \"echo:7:pose\" { engine_host::http_fetch(\"GET\", \"http://127.0.0.1:1/x\", \"\", \"\"); }\n        \
             }\n        \
             if ev.kind == 3 { println(\"fetch {ev.status < 0}\"); engine_host::client_send(\"bye\"); engine_host::client_stop(); }\n      \
             },\n      fn() {});\n    return;\n  }\n  \
             engine_host::run(port, 5000,\n    fn(ev: engine_host::Event) {\n      \
             if ev.kind == 0 { engine_host::send(ev.cid, \"hello {ev.cid}\"); }\n      \
             if ev.kind == 1 && ev.payload == \"bye\" { println(\"server got bye\"); }\n      \
             if ev.kind == 1 && ev.payload != \"bye\" { engine_host::broadcast(\"echo:{ev.payload}\"); }\n      \
             if ev.kind == 2 { println(\"server saw disconnect {ev.cid}\"); engine_host::stop(); }\n    \
             },\n    \
             fn() {});\n}\n",
        )
        .expect("write program");
        let start = |role: &str| {
            loft::platform::process::harness_command(loft)
                .arg(backend)
                .arg("--lib")
                .arg(&lib)
                .arg(&file)
                .env("ROLE", role)
                .env("PORT", port.to_string())
                .env("LOFT_TIMEOUT", "120")
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("start loft")
        };
        let mut server = start("server");
        // The C build compiles first: wait for the listener (a probe connection that never
        // upgrades is dropped without an event, so the seat still gets cid 0).
        let deadline = Instant::now() + Duration::from_secs(90);
        while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
            if Instant::now() > deadline || server.try_wait().ok().flatten().is_some() {
                let _ = server.kill();
                let out = server.wait_with_output().expect("listener output");
                panic!(
                    "{backend}: the listener never listened\n{}{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let seat = start("client").wait_with_output().expect("seat output");
        let listener = server.wait_with_output().expect("listener output");
        assert!(
            seat.status.success(),
            "{backend}: the seat's exit {:?}\n{}",
            seat.status,
            String::from_utf8_lossy(&seat.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&seat.stdout),
            "client got hello 0\nclient got echo:ping\nclient got echo:7:pose\nfetch true\n",
            "{backend}: the seat's lines\n{}",
            String::from_utf8_lossy(&seat.stderr)
        );
        assert!(
            listener.status.success(),
            "{backend}: the listener's exit {:?}\n{}",
            listener.status,
            String::from_utf8_lossy(&listener.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&listener.stdout),
            format!(
                "engine_host: listening on ws://0.0.0.0:{port}/ (tick every 5000 us)\n\
                 server got bye\nserver saw disconnect 0\n"
            ),
            "{backend}: the listener's lines\n{}",
            String::from_utf8_lossy(&listener.stderr)
        );
    }
}

// Guards the finding written up in doc/security/2026-11-engine-host-udp-datagram-auth.md.
/// The sealed state-sync datagram is one format on both runtimes: a seat and a listener on
/// DIFFERENT backends (the C listener with an interpreted seat, and the other way round) talk
/// over UDP.  The seat sends `7:udp` only once its path is acked, so the sample can only arrive
/// as a datagram the listener opened; the listener answers `7:back`, a sync kind, on a path
/// that sample just proved, so the answer can only arrive as a datagram the seat opened.
///
/// @falsified-at: 60acdddde — by hand: the C runtime's direction byte toward the listener
/// changed (`LOFT_EH_TO_LISTENER`), so C seals what the Rust kernel does not open: red on both
/// pairs, while the all-C seat cell stays green.  The C tag check off reddens the kernel cell
/// above, whose forged sample is then applied.
#[test]
fn a_seat_and_a_listener_on_different_backends_share_the_sealed_datagram() {
    use std::time::{Duration, Instant};
    if !have_cc() || !loft::platform::c_runtime_has_sockets() {
        eprintln!("skipped: no cc on PATH, or a host without sockets");
        return;
    }
    let loft = env!("CARGO_BIN_EXE_loft");
    let lib = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("lib");
    let dir = scratch("sealed_twins");
    let file = dir.join("twins.loft");
    fa::write(
        &file,
        "use engine_host;\nstruct S { sent: boolean not null }\nfn main() {\n  \
         role = env_variable(\"ROLE\") ?? \"server\";\n  \
         port = (env_variable(\"PORT\") ?? \"0\") as integer ?? 0;\n  \
         engine_host::sync_class(7);\n  if role == \"client\" {\n    s = S { sent: false };\n    \
         engine_host::run_client(engine_host::default_host(), port, 5000,\n      \
         fn(ev: engine_host::Event) {\n        \
         if ev.kind == 1 && ev.payload == \"7:back\" {\n          \
         println(\"client got 7:back\");\n          \
         engine_host::client_send(\"bye\");\n          engine_host::client_stop();\n        }\n      },\n      \
         fn() {\n        if !s.sent && engine_host::client_udp_bound() {\n          \
         s.sent = true;\n          engine_host::client_send(\"7:udp\");\n        }\n      });\n    \
         return;\n  }\n  \
         engine_host::run(port, 5000,\n    fn(ev: engine_host::Event) {\n      \
         if ev.kind == 1 && ev.payload == \"7:udp\" {\n        \
         println(\"server got 7:udp\");\n        engine_host::send(ev.cid, \"7:back\");\n      }\n      \
         if ev.kind == 1 && ev.payload == \"bye\" { println(\"server got bye\"); }\n      \
         if ev.kind == 2 { engine_host::stop(); }\n    },\n    fn() {});\n}\n",
    )
    .expect("write program");
    for (server_backend, client_backend) in
        [("--native-c", "--interpret"), ("--interpret", "--native-c")]
    {
        let port = free_tcp_and_udp_port();
        let start = |backend: &str, role: &str| {
            loft::platform::process::harness_command(loft)
                .arg(backend)
                .arg("--lib")
                .arg(&lib)
                .arg(&file)
                .env("ROLE", role)
                .env("PORT", port.to_string())
                .env("LOFT_TIMEOUT", "60")
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("start loft")
        };
        let pair = format!("{server_backend} listener, {client_backend} seat");
        let mut server = start(server_backend, "server");
        let deadline = Instant::now() + Duration::from_secs(90);
        while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
            if Instant::now() > deadline || server.try_wait().ok().flatten().is_some() {
                let _ = server.kill();
                let out = server.wait_with_output().expect("listener output");
                panic!(
                    "{pair}: the listener never listened\n{}{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let seat = start(client_backend, "client")
            .wait_with_output()
            .expect("seat output");
        let listener = server.wait_with_output().expect("listener output");
        assert_eq!(
            String::from_utf8_lossy(&seat.stdout),
            "client got 7:back\n",
            "{pair}: the seat's lines\n{}",
            String::from_utf8_lossy(&seat.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&listener.stdout),
            format!(
                "engine_host: listening on ws://0.0.0.0:{port}/ (tick every 5000 us)\n\
                 server got 7:udp\nserver got bye\n"
            ),
            "{pair}: the listener's lines\n{}",
            String::from_utf8_lossy(&listener.stderr)
        );
    }
}

/// @PLN203 C8 — the clocks read at the interpreter's resolution on every host: `now()` in
/// milliseconds of wall time, `ticks()` in microseconds of a monotonic clock.  The program spins
/// until each changes and prints whether the step was below 50 ms; the C on Windows read `now()`
/// from `time()`, whole seconds, so its step was 1000 ms and a timing test under load read a
/// few hundred milliseconds as a full second (`lib/process`' `lines.loft`).
#[test]
fn the_clocks_read_milliseconds_on_the_c_and_the_interpreter() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let dir = scratch("clocks");
    let file = dir.join("clocks.loft");
    fa::write(
        &file,
        "fn main() {\n  a = now();\n  b = a;\n  while b == a { b = now(); }\n  \
         t = ticks();\n  u = t;\n  while u == t { u = ticks(); }\n  \
         println(\"now step {b - a < 50} ticks step {u - t < 50000}\");\n}\n",
    )
    .expect("write program");
    for backend in ["--native-c", "--interpret"] {
        let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .arg(backend)
            .arg(&file)
            .env("LOFT_TIMEOUT", "60")
            .output()
            .expect("run loft");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "now step true ticks step true\n",
            "{backend}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// `@FR-R-FileHold` as C (`lower::file_hold::held_file`, native's gate): a loop that reads one
/// `File` through fixed-width integer reads keeps the record's cursor in a `loft_fcur` — read
/// once, served from a 4 KB buffer, given back on EVERY exit: the loop's end, a `break` of an
/// outer loop from inside it, a `return` from inside it.  Loft has no exception, so those are
/// all the exits.  Beside it the deep push window (`hoist::deep_window_ok`), which the reading
/// loop of cell 1 pushes through.  The program checks its own hand-computed values — the k-th
/// little-endian i16 of the bytes 0, 1, 2, ... is 514k + 256, the big-endian one 514k + 1 —
/// and the record's position after each exit; the C must print its `ok` in the strict and the
/// verify builds.
#[test]
fn a_held_file_cursor_gives_its_position_back_on_every_exit() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let src = r#"// The k-th little-endian i16 of bytes 0, 1, 2, ... is 514k + 256; big-endian 514k + 1.
fn one(f: File) -> integer { f#read(2) as i16 as integer }

fn first_over(f: File, limit: integer) -> integer {
  k = 0;
  while k < 100 {
    v = f#read(2) as i16 as integer;
    if v > limit { return k; }
    k += 1;
  }
  -1
}

fn main() {
  dir = "{temp_dir() ?? "/tmp"}/loft_fh_{ticks()}";
  assert(mkdir(dir) == FileResult.Ok, "mkdir");
  p = "{dir}/b.bin";
  bytes: vector<u8> = [];
  for i in 0..40 { bytes += [(i & 255) as u8]; }
  assert(write_bytes(p, bytes), "write");

  // 1. A whole loop, then a read through the record: positions 0..4, then 5.
  f1 = file(p);
  f1#format = LittleEndian;
  s1 = 0;
  for _k in 0..5 { s1 += f1#read(2) as i16 as integer; }
  assert(s1 == 514 * 10 + 256 * 5, "1 loop: {s1}");
  assert(one(f1) == 514 * 5 + 256, "1 after: {one(f1)}");

  // 2. A break after three: the record goes on at the fourth.
  f2 = file(p);
  f2#format = LittleEndian;
  n2 = 0;
  for _k in 0..10 { _x = f2#read(2) as i16 as integer; n2 += 1; if n2 == 3 { break; } }
  assert(one(f2) == 514 * 3 + 256, "2 after a break");

  // 3. A return from inside the loop: values 256, 770, 1284, ... the first over 1500 is k = 3
  //    (1798), and the caller reads on at the fifth.
  f3 = file(p);
  f3#format = LittleEndian;
  assert(first_over(f3, 1500) == 3, "3 return");
  assert(one(f3) == 514 * 4 + 256, "3 after a return");

  // 4. A break of the OUTER loop from the inner one, which alone holds the file (the outer
  //    loop names the file outside a read): two rounds of two reads, the third round's first
  //    read breaks out — five reads, and the record goes on at the sixth.
  f4 = file(p);
  f4#format = LittleEndian;
  rounds = 0;
  for r in 0..5 {
    rounds += 1;
    if f4#format != LittleEndian { break; }
    for k in 0..2 {
      _y = f4#read(2) as i16 as integer;
      if r == 2 && k == 0 { r#break; }
    }
  }
  assert(rounds == 3, "4 rounds: {rounds}");
  assert(one(f4) == 514 * 5 + 256, "4 after an outer break");

  // 5. Past the end: 20 values, the 21st read answers null and the cursor stays.
  f5 = file(p);
  f5#format = LittleEndian;
  got = 0;
  nulls = 0;
  for _k in 0..22 { v = f5#read(2) as i16; if v == null { nulls += 1; } else { got += 1; } }
  assert(got == 20 && nulls == 2, "5 end: {got} {nulls}");

  // 6. Big-endian, the file's default.
  f6 = file(p);
  s6 = 0;
  for _k in 0..4 { s6 += f6#read(2) as i16 as integer; }
  assert(s6 == 514 * 6 + 4, "6 big-endian: {s6}");

  // 7. Across the cursor's 4096-byte block: one byte, then 2499 i16s at odd offsets, one of
  //    them straddling byte 4096; the expected sum is taken from the byte vector itself.
  p7 = "{dir}/c.bin";
  big: vector<u8> = [];
  for i in 0..5000 { big += [((i * 7) & 255) as u8]; }
  assert(write_bytes(p7, big), "write 7");
  want = 0;
  for k in 0..2499 {
    lo = (big[1 + 2 * k] ?? 0) as integer;
    hi = (big[2 + 2 * k] ?? 0) as integer;
    v = lo + hi * 256;
    if v >= 32768 { v = v - 65536; }
    want += v;
  }
  f7 = file(p7);
  f7#format = LittleEndian;
  first = f7#read(1) as u8 as integer;
  s7 = 0;
  for _k in 0..2499 { s7 += f7#read(2) as i16 as integer; }
  assert(first == 0 && s7 == want, "7 across the block: {first} {s7} {want}");
  assert(delete(p7) == FileResult.Ok, "cleanup 7");

  assert(delete(p) == FileResult.Ok && rmdir(dir) == FileResult.Ok, "cleanup");
  println("ok");
}
"#;
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("file-hold");
    let tmp = dir.join("tmp");
    fa::create_dir_all(&tmp).expect("make the temporary directory");
    let file = dir.join("hold.loft");
    fa::write(&file, src).expect("write program");
    let interp = loft::platform::process::harness_command(loft)
        .arg("--interpret")
        .arg(&file)
        .env("TMPDIR", &tmp)
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&interp.stdout),
        "ok\n",
        "the interpreter"
    );
    let c = dir.join("hold.c");
    let emit = loft::platform::process::harness_command(loft)
        .arg("--emit-c")
        .arg(&c)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emit.status.success(),
        "{}",
        String::from_utf8_lossy(&emit.stderr)
    );
    let text = fa::read_to_string(&c).expect("read the C");
    let holds = text.matches("loft_fcur_hold(").count();
    let releases = text.matches("loft_fcur_release(").count();
    assert!(holds >= 6, "the reading loops hold their file: {holds}");
    assert!(
        releases > holds,
        "the return and the outer break give the cursor back too: {releases} for {holds}"
    );
    for (mode, flags) in [
        ("strict", &["-DLOFT_STRICT", "-pedantic", "-Werror"][..]),
        ("verify", &["-DLOFT_VERIFY", "-w"][..]),
    ] {
        let exe = dir.join(mode);
        let cc = loft::platform::process::harness_command("cc")
            .args(["-std=c11", "-O1"])
            .args(flags)
            .arg(&c)
            .arg("-o")
            .arg(&exe)
            .arg("-lm")
            .output()
            .expect("run cc");
        assert!(
            cc.status.success(),
            "{mode}: {}",
            String::from_utf8_lossy(&cc.stderr)
        );
        let run = loft::platform::process::harness_command(&exe)
            .env("TMPDIR", &tmp)
            .output()
            .expect("run the C");
        assert_eq!(
            String::from_utf8_lossy(&run.stdout),
            "ok\n",
            "{mode}: {}",
            String::from_utf8_lossy(&run.stderr)
        );
    }
}

/// @PLN203 C4 tier 2 — `par` whose worker answers a RECORD runs on threads in the C: each worker
/// makes its records in stores of its own table, and after it joined the caller copies each row
/// it computed into one result store — the record's bytes and the claims it owns, as
/// `Stores::copy_from_worker` does — before the worker's stores go (`loft_par_adopt`).  The rows:
/// a struct of scalars, one that owns a text and a vector (the claims), a struct-enum, a
/// pass-through of the input element (a store the caller had, not copied), and `par(…, 1)`.
/// Four workers ran each threaded loop, one the last, so the instrument can fail.  Hand-computed:
/// Σ(a + b) = 3·Σx = 3·499500 = 1498500; the names `q0`…`q999` are 10·2 + 90·3 + 900·4 = 3890
/// characters; each `xs` sums to 3x + 3, so 1498500 + 3000 = 1501500; Σk = 1498500; the even
/// rows' Dots sum to 249500, the odd rows' Bars are 500 of width 10.
#[test]
fn par_returns_records_from_threads_in_the_c() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let src = r#"struct P { a: integer, b: integer }
struct Q { name: text, xs: vector<integer>, k: integer }
enum Shape { Dot { at: integer }, Bar { lo: integer, hi: integer } }
struct It { n: integer }
fn pair(x: integer) -> P { P { a: x, b: x * 2 } }
fn owned(x: integer) -> Q { Q { name: "q{x}", xs: [x, x + 1, x + 2], k: x * 3 } }
fn shape(x: integer) -> Shape { if x % 2 == 0 { Dot { at: x } } else { Bar { lo: x, hi: x + 10 } } }
fn same(it: const It) -> It { it }
fn main() {
  v: vector<integer> = [];
  for i in 0..1000 { v += [i]; }
  // 1. scalars only: sum of a + b = 3 * sum(0..1000) = 3 * 499500 = 1498500
  s1 = 0;
  for x in v par(r = pair(x), 4) { s1 += r.a + r.b; }
  // 2. owned text and vector: names q0..q999 are 10*2 + 90*3 + 900*4 = 3890 characters;
  //    each xs sums to 3x + 3 -> 3 * 499500 + 3000 = 1501500; k sums to 1498500.
  c2 = 0; x2 = 0; k2 = 0;
  for x in v par(q = owned(x), 4) { c2 += len(q.name); for e in q.xs { x2 += e; } k2 += q.k; }
  // 3. a struct-enum: even x a Dot at x (sum 249500), odd a Bar of width 10 (500 * 10)
  d3 = 0; w3 = 0;
  for x in v par(sh = shape(x), 4) {
    match sh { Dot { at } => { d3 += at; }, Bar { lo, hi } => { w3 += hi - lo; } }
  }
  // 4. a pass-through of the input element: sum of n = 499500
  items: vector<It> = [];
  for i in 0..1000 { items += [It { n: i }]; }
  s4 = 0;
  for it in items par(r = same(it), 4) { s4 += r.n; }
  // 5. one thread
  s5 = 0;
  for x in v par(r = pair(x), 1) { s5 += r.a + r.b; }
  println("{s1} {c2} {x2} {k2} {d3} {w3} {s4} {s5}");
}
"#;
    let want = "1498500 3890 1501500 1498500 249500 5000 499500 1498500\n";
    let dir = scratch("parrecords");
    let file = dir.join("p.loft");
    fa::write(&file, src).expect("write program");
    let loft = env!("CARGO_BIN_EXE_loft");
    let interp = loft::platform::process::harness_command(loft)
        .arg("--interpret")
        .arg(&file)
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&interp.stdout),
        want,
        "the interpreter"
    );
    let out = loft::platform::process::harness_command(loft)
        .arg("--native-c")
        .arg(&file)
        .env("LOFT_TRACE_PAR_WORKERS", "1")
        .output()
        .expect("run loft --native-c");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        want,
        "the C: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let workers: Vec<String> = String::from_utf8_lossy(&out.stderr)
        .lines()
        .filter_map(|l| l.split("distinct_workers=").nth(1).map(str::to_string))
        .collect();
    assert_eq!(workers, ["4", "4", "4", "4", "1"], "workers per par loop");
}

/// The C a program's constants are written into is the same on every run, and the same when
/// the backend reads the program image instead of the program in memory (@PLN205 L0b).  A
/// constant's store is copied into the unit word for word, so a stale byte from a reused store
/// made two runs differ (heap addresses move between runs), and the image carried no built
/// constants at all until they were rebuilt from its IR.
#[test]
fn a_programs_constants_are_written_the_same_every_run_and_from_the_image() {
    let dir = scratch("consts");
    let file = dir.join("consts.loft");
    fa::write(
        &file,
        "struct Row { id: integer, name: text, on: boolean }\n\
         const ROWS: vector<Row> = [Row { id: 1, name: \"one\", on: true }, Row { id: 2, name: \"two\", on: false }];\n\
         const PRIMES: vector<integer> = [2, 3, 5, 7, 11];\n\
         fn main() {\n  println(\"{ROWS[1].name} {PRIMES[4]} {ROWS.len()}\");\n}\n",
    )
    .expect("write program");
    let emit = |out: &str, image: bool| -> Vec<u8> {
        let target = dir.join(out);
        let mut cmd = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
        cmd.arg("--emit-c").arg(&target).arg(&file);
        if image {
            cmd.env("LOFT_EMIT_FROM_IMAGE", "1");
        } else {
            cmd.env_remove("LOFT_EMIT_FROM_IMAGE");
        }
        let o = cmd.output().expect("run loft");
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        fa::read(&target).expect("the unit")
    };
    let first = emit("a.c", false);
    assert!(
        String::from_utf8_lossy(&first).contains("loft_cwords"),
        "the unit carries the constants' words"
    );
    assert!(first == emit("b.c", false), "two runs write the same C");
    assert!(
        first == emit("c.c", true),
        "the image writes the same C as memory"
    );
}

/// Run `src` as `name` on the interpreter and as C (strict C99, `-Werror`), each answering
/// `want`; answers the C the emitter wrote.
fn both_answer(name: &str, src: &str, want: &str) -> String {
    let dir = scratch(name);
    let file = dir.join(format!("{name}.loft"));
    fa::write(&file, src).expect("write program");
    let loft = env!("CARGO_BIN_EXE_loft");
    let interp = loft::platform::process::harness_command(loft)
        .arg("--interpret")
        .arg(&file)
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&interp.stdout),
        want,
        "the interpreter: {}",
        String::from_utf8_lossy(&interp.stderr)
    );
    let c = dir.join(format!("{name}.c"));
    let emit = loft::platform::process::harness_command(loft)
        .arg("--emit-c")
        .arg(&c)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emit.status.success(),
        "{name} is carried: {}",
        String::from_utf8_lossy(&emit.stderr)
    );
    let exe = dir.join(name);
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-O1", "-DLOFT_STRICT", "-pedantic", "-Werror"])
        .arg(&c)
        .arg("-o")
        .arg(&exe)
        .arg("-lm")
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "cc rejected {name}:\n{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let out = loft::platform::process::harness_command(&exe)
        .output()
        .expect("run the C program");
    assert_eq!(String::from_utf8_lossy(&out.stdout), want, "the C program");
    fa::read_to_string(&c).expect("read the C")
}

/// A small integer in a `vector<i32>` literal is a value, not a function: the reachability walk
/// read `20` written into a 4-byte element as the definition number of an interface stub, and
/// the C backend refused a stub it cannot write (`iface_18#2_compare`).  The three values are
/// the ones that named stubs; the program prints them back and their sum.
#[test]
fn a_small_integer_in_a_narrow_vector_is_not_a_function() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let src = r#"
fn main() {
  v: vector<i32> = [30, 10, 20];
  t = 0;
  for e in v { t += e; }
  println("{v} {t}");
}
"#;
    both_answer("narrow_vec", src, "[30,10,20] 60\n");
}

/// @PLN204 — a `#width 32` file's arithmetic is 32-bit on the C backend too: the loop's locals
/// are `int32_t` and its sum is `loft_add32`, and a sum that leaves the `i32` range reads null
/// as the interpreter's `OpNarrow32` answers it.  0+1+2+3 = 6; 0+..+69999 = 2449965000 > i32::MAX.
#[test]
fn a_width32_loop_is_written_in_int32() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let src = r#"#width 32
fn sum_to(n: integer) -> integer {
  t = 0;
  for i in 0..n { t += i; }
  t
}
fn main() {
  println("{sum_to(4)} {sum_to(70000)}");
}
"#;
    let c = both_answer("width32_loop", src, "6 null\n");
    // The body that holds the loop (the frame-keeping wrapper, where there is one, only calls
    // it).  A parameter and a result cross 64-bit; the body's locals are 32-bit.
    let body = c
        .split("n_sum_to")
        .skip(1)
        .find(|b| b.contains("for (;;)"))
        .and_then(|b| b.split("\n}\n").next())
        .unwrap_or_else(|| panic!("sum_to with its loop in:\n{c}"));
    assert!(
        body.contains("int32_t v4_t"),
        "a 32-bit accumulator:\n{body}"
    );
    assert!(
        body.contains("int32_t v3_i_index"),
        "a 32-bit loop index:\n{body}"
    );
    assert!(
        body.contains("loft_add32(cx, v4_t, "),
        "a 32-bit sum:\n{body}"
    );
}

/// A C build never builds a library's Rust native crate: the C links `[c] shim`s and loft's
/// components only, and a library declaring a crate of its own is refused at its manifest.  The
/// library's crate here cannot compile; a build of it would leave `native-auto/` or
/// `native/target` behind.
#[test]
fn a_c_build_builds_no_rust_native_crate() {
    let dir = scratch("c_target_no_crate");
    let lib = dir.join("libs/rustlib");
    fa::create_dir_all(lib.join("src")).expect("lib dir");
    fa::create_dir_all(lib.join("native/src")).expect("crate dir");
    fa::write(
        lib.join("loft.toml"),
        "[package]\nname = \"rustlib\"\nversion = \"0.1.0\"\nloft = \">=2026.10.0\"\n\n\
         [library]\nentry = \"src/rustlib.loft\"\n\n[native]\ncrate = \"rustlib-native\"\n",
    )
    .expect("manifest");
    fa::write(
        lib.join("src/rustlib.loft"),
        "pub fn twice(x: integer) -> integer { x * 2 }\n",
    )
    .expect("library");
    fa::write(
        lib.join("native/Cargo.toml"),
        "[package]\nname = \"rustlib-native\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
         [lib]\ncrate-type = [\"cdylib\"]\n",
    )
    .expect("crate manifest");
    fa::write(lib.join("native/src/lib.rs"), "this is not rust\n").expect("crate source");
    let prog = dir.join("p.loft");
    fa::write(
        &prog,
        "use rustlib;\nfn main() { println(\"{rustlib::twice(21)}\"); }\n",
    )
    .expect("program");
    let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .arg("--emit-c")
        .arg(dir.join("p.c"))
        .arg("--lib")
        .arg(dir.join("libs"))
        .arg(&prog)
        .current_dir(&dir)
        .env("LOFT_NO_CACHE", "1")
        .env("LOFT_TIMEOUT", "300")
        .output()
        .expect("loft runs");
    // @PLN225 — the library declares a native library of its own in Rust, which is refused at
    // its manifest: the C build stops there and builds nothing.
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && err.contains(loft::manifest::RUST_NATIVE_REFUSED),
        "--emit-c refuses the library's Rust crate:\n{err}"
    );
    assert!(
        !fa::exists(lib.join("native-auto")) && !fa::exists(lib.join("native/target")),
        "a C build started a build of the library's Rust crate"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// What the C releases where the interpreter does, measured as BOUNDED growth: each program runs
/// a release path many times, built as C and run under a cap that a per-iteration leak crosses
/// and the released program stays far under (measured: ~2 MB resident against the cap's 32 MB
/// of address space, 64 descriptors).  KEEP: `@FR-R-Compact`'s in-place truncation, whose
/// dropped elements' texts and vectors were never released (`loft_keep_vector_range`); WRAP: a
/// returned vector literal minted into a field (`@FR-R-Place`), whose old collection was never
/// released (`loft_database_wrapper`); FILE: a `File` record that dies without a close returns
/// its lease and its handle closes (`@FR-H-Handle`), while a copy keeps its handle open.  Each
/// ran out of memory or descriptors on the build before.  The caps are a POSIX shell's
/// `ulimit`; where no `sh` can set one the test skips, as it does without `cc` — and on Windows,
/// whose `sh` (Git's) accepts `ulimit` but cannot apply it to a native program, so the run there
/// would pass whatever the C leaked.
#[test]
fn a_released_path_stays_bounded_where_it_used_to_leak() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let can_cap = loft::platform::shell_ulimit_applies()
        && loft::platform::process::harness_command("sh")
            .args(["-c", "ulimit -v 32768 && ulimit -n 64"])
            .output()
            .is_ok_and(|o| o.status.success());
    if !can_cap {
        eprintln!("skipped: no sh that sets ulimit caps");
        return;
    }
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("bounded");
    for (name, src, limit, expect) in [
        ("keep", KEEP_BOUNDED, "ulimit -v 32768", "keep 1200000 2\n"),
        (
            "wrap",
            WRAP_BOUNDED,
            "ulimit -v 32768",
            "wrap 80000200000\n",
        ),
        ("file", FILE_BOUNDED, "ulimit -n 64", "file 1400 a=7 c=9\n"),
    ] {
        let file = dir.join(format!("{name}.loft"));
        let c = dir.join(format!("{name}.c"));
        let exe = dir.join(name);
        fa::write(&file, src).expect("write program");
        let emit = loft::platform::process::harness_command(loft)
            .arg("--emit-c")
            .arg(&c)
            .arg(&file)
            .output()
            .expect("run loft --emit-c");
        assert!(
            emit.status.success(),
            "{name}: emit: {}",
            String::from_utf8_lossy(&emit.stderr)
        );
        let cc = loft::platform::process::harness_command("cc")
            .args(["-std=c11", "-O2", "-w", "-pthread", "-o"])
            .arg(&exe)
            .arg(&c)
            .args(["-lm", "-ldl"])
            .output()
            .expect("run cc");
        assert!(
            cc.status.success(),
            "{name}: cc: {}",
            String::from_utf8_lossy(&cc.stderr)
        );
        let run = loft::platform::process::harness_command("sh")
            .arg("-c")
            .arg(format!("{limit}; exec \"$0\"",))
            .arg(&exe)
            .current_dir(&dir)
            .output()
            .expect("run the program");
        assert_eq!(
            String::from_utf8_lossy(&run.stdout),
            expect,
            "{name} under `{limit}`: {}",
            String::from_utf8_lossy(&run.stderr)
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-F-Render-Child` — a document nested deeper than one stack carries, read or rendered by a
/// process that can start no thread for the next stack, ends in a parse error or in a message.
///
/// It went on in the stack it had.  A limit of one process lets the program start and no thread after it.
/// 400 levels fit the first stack; 40 000 do not fit any one.
///
/// Expected, fixed in advance: 400 levels read, on C and on the interpreter; 40 000 answer
/// null, as any text that `as T?` cannot read, with an error saying why; 3 000 levels rendered on C end with the message, exit by abort.
///
/// @falsified-at: 262579ec0c — the read of 40 000 levels ended in SIGSEGV on C.
#[test]
fn a_nest_with_no_thread_for_its_next_stack_is_refused() {
    // Root is not held to the limit: a shell that can still fork under it proves nothing.
    let holds = loft::platform::shell_ulimit_applies()
        && loft::platform::process::harness_command("sh")
            .args([
                "-c",
                format!("{NO_THREADS}; (true) && exit 0; exit 3").as_str(),
            ])
            .output()
            .is_ok_and(|o| !o.status.success());
    if !have_cc() || !holds {
        eprintln!("skipped: no cc, or no sh whose process limit holds");
        return;
    }
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("nest_no_thread");
    // A limit of processes counts threads on Linux; macOS holds no program to a number of them.
    if starts_a_thread(&dir) {
        eprintln!("skipped: a program under a limit of one process starts a thread here");
        let _ = fa::remove_dir_all(&dir);
        return;
    }
    let build = |name: &str, src: &str| {
        let (file, c, exe) = (
            dir.join(format!("{name}.loft")),
            dir.join(format!("{name}.c")),
            dir.join(name),
        );
        fa::write(&file, src).expect("write program");
        let emit = loft::platform::process::harness_command(loft)
            .arg("--emit-c")
            .arg(&c)
            .arg(&file)
            .output()
            .expect("run loft --emit-c");
        assert!(
            emit.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&emit.stderr)
        );
        let cc = loft::platform::process::harness_command("cc")
            .args(["-std=c11", "-O2", "-w", "-pthread", "-o"])
            .arg(&exe)
            .arg(&c)
            .args(["-lm", "-ldl"])
            .output()
            .expect("run cc");
        assert!(
            cc.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&cc.stderr)
        );
        (exe, file)
    };
    let run = |command: &str, exe: &std::path::Path, file: &std::path::Path, depth: &str| {
        let out = loft::platform::process::harness_command("sh")
            .arg("-c")
            .arg(format!("ulimit -c 0; {NO_THREADS}; exec {command}"))
            .arg(exe)
            .arg(file)
            .env("DEPTH", depth)
            .current_dir(&dir)
            .output()
            .expect("run the program");
        (
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    };
    let (read, read_src) = build("read", NEST_READ);
    let (on_c, on_rust) = ("\"$0\"", "\"$0\" --interpret --no-warnings \"$1\"");
    for (name, command, exe) in [
        ("C", on_c, read.as_path()),
        ("interpreter", on_rust, std::path::Path::new(loft)),
    ] {
        let (out, err) = run(command, exe, &read_src, "400");
        assert_eq!(out, "read 400\n", "{name}: {err}");
        let (out, err) = run(command, exe, &read_src, "40000");
        assert_eq!(
            out, "-1 a document nested this deep could not be given a stack to read it in\n",
            "{name}: {err}"
        );
    }
    let (render, render_src) = build("render", NEST_RENDER);
    let (out, err) = run(on_c, &render, &render_src, "3000");
    assert!(
        out.is_empty() && err.contains("no stack to render a value nested this deep"),
        "{out}{err}"
    );
    let _ = fa::remove_dir_all(&dir);
}

/// A shell's limit of one process: `-u` in bash, `-p` in dash.
const NO_THREADS: &str = "{ ulimit -u 1 || ulimit -p 1; } 2>/dev/null";

/// Whether a program under [`NO_THREADS`] can still start a thread, asked of a small one in `dir`.
fn starts_a_thread(dir: &std::path::Path) -> bool {
    let (src, exe) = (dir.join("thread.c"), dir.join("thread"));
    fa::write(
        &src,
        "#include <pthread.h>\nstatic void *run(void *p) { return p; }\nint main(void) {\n    pthread_t t;\n    if (pthread_create(&t, 0, run, 0)) return 3;\n    return pthread_join(t, 0);\n}\n",
    )
    .expect("write C");
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-pthread", "-o"])
        .arg(&exe)
        .arg(&src)
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "thread: {}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let ran = loft::platform::process::harness_command("sh")
        .arg("-c")
        .arg(format!("{NO_THREADS}; exec \"$0\""))
        .arg(&exe)
        .output()
        .expect("run the thread program");
    ran.status.success()
}

const NEST_READ: &str = r#"struct T { n: integer, k: vector<T> }
fn main() {
  d = (env_variable("DEPTH") ?? "") as integer ?? 0;
  s = "";
  for _ in 0..d { s += "{{\"k\":["; }
  s += "{{\"n\":7}}";
  for _ in 0..d { s += "]}}"; }
  t = s as T?;
  e = json_errors() ?? "";
  if e == "" { println("read {d}"); } else { println("{t.n ?? -1} {e}"); }
}
"#;

const NEST_RENDER: &str = r#"struct T { n: integer, k: vector<T> }
fn main() {
  d = (env_variable("DEPTH") ?? "") as integer ?? 0;
  t = T { n: 7, k: [] };
  for i in 0..d { u = T { n: i, k: [] }; u.k += [t]; t = u; }
  println("{len("{t}")}");
}
"#;

const KEEP_BOUNDED: &str = "struct Stroke { pts: vector<integer>, name: text }
struct H { entries: vector<Stroke>, cursor: integer }
fn main() {
  h = H { entries: [], cursor: 0 };
  total = 0;
  for k in 0..400000 {
    for j in 0..4 { h.entries += [Stroke { pts: [k, j, k + j, 1, 2, 3, 4, 5], name: \"stroke number {k} {j} with a longer name\" }]; }
    c = 2;
    t: vector<Stroke> = [];
    for i in 0..c { t += [h.entries[i]?]; }
    h.entries = t;
    total += len(h.entries) + (h.entries[1]?.pts[2] ?? 0);
  }
  println(\"keep {total} {len(h.entries)}\");
}
";

const WRAP_BOUNDED: &str = "struct S { name: text, xs: vector<integer> }
struct H { v: vector<S>, n: integer }
fn mk(k: integer) -> vector<S> { [S { name: \"made {k} with a long enough name to claim\", xs: [k, 1, 2, 3, 4, 5, 6, 7] }] }
fn main() {
  h = H { v: [], n: 0 };
  total = 0;
  for k in 0..400000 {
    h.v = mk(k);
    total += len(h.v) + (h.v[0]?.xs[0] ?? 0);
  }
  println(\"wrap {total}\");
}
";

const FILE_BOUNDED: &str = "fn read_one(p: text) -> integer {
  f = file(p);
  f#format = LittleEndian;
  x = f#read(4) as i32;
  x ?? -1
}
fn main() {
  p = \"leakfile_{ticks()}.bin\";
  b: vector<u8> = [7, 0, 0, 0, 9, 0, 0, 0];
  assert(write_bytes(p, b), \"write\");
  total = 0;
  for k in 0..200 { total += read_one(p); }
  // a copy keeps the handle alive after the original dies
  g = file(p);
  g#format = LittleEndian;
  a = g#read(4) as i32;
  h = g;
  g = file(p);
  c = h#read(4) as i32;
  println(\"file {total} a={a ?? -1} c={c ?? -1}\");
  delete(p);
}
";

/// A library whose native part is only a Rust crate is refused at BUILD on the C, never compiled
/// into a stub that halts at the call: its manifest is refused where it is read (@PLN225), such
/// a release being deprecated (PKG_REGISTRY.md § Deprecation).  The refusal names the library's
/// manifest and the cure, not the interpreter's "cdylib missing or stale / a poisoned call
/// index" reading, which a call the C makes by name cannot be.
#[test]
fn a_rust_crate_native_is_named_as_such_on_the_c() {
    if !have_cc() {
        eprintln!("skipped: no C compiler");
        return;
    }
    let dir = scratch("rustcrate");
    let lib = dir.join("libs/rustlib");
    fa::create_dir_all(lib.join("src")).expect("the library directory");
    fa::create_dir_all(lib.join("native/src")).expect("the crate directory");
    fa::write(
        lib.join("loft.toml"),
        "[package]\nname = \"rustlib\"\nversion = \"0.1.0\"\nloft = \">=0.8\"\n\n\
         [library]\nentry = \"src/rustlib.loft\"\nnative = \"loft_rustlib\"\n\n\
         [native]\ncrate = \"loft-rustlib\"\n",
    )
    .expect("write the manifest");
    fa::write(
        lib.join("src/rustlib.loft"),
        "pub fn twice(x: integer) -> integer;\n#native \"n_rustlib_twice\"\n",
    )
    .expect("write the library");
    fa::write(
        lib.join("native/Cargo.toml"),
        "[package]\nname = \"loft-rustlib\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
         [lib]\nname = \"loft_rustlib\"\ncrate-type = [\"cdylib\"]\n",
    )
    .expect("write the crate manifest");
    fa::write(lib.join("native/src/lib.rs"), "").expect("write the crate");
    let file = dir.join("p.loft");
    fa::write(
        &file,
        "use rustlib;\nfn main() { println(\"{rustlib::twice(21)}\"); }\n",
    )
    .expect("write the program");
    let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .args(["--native-c", "--no-warnings", "--lib"])
        .arg(dir.join("libs"))
        .arg(&file)
        .env("LOFT_TIMEOUT", "120")
        .output()
        .expect("run loft --native-c");
    let err = String::from_utf8_lossy(&out.stderr);
    let printed = String::from_utf8_lossy(&out.stdout);
    assert!(!out.status.success(), "the build is refused\n{err}");
    assert!(
        !printed.contains("42"),
        "nothing was compiled and run\n{printed}"
    );
    assert!(
        err.contains(loft::manifest::RUST_NATIVE_REFUSED)
            && err.replace('\\', "/").contains("rustlib/loft.toml"),
        "the refusal names the library, why, and the cure\n{err}"
    );
    assert!(
        !err.contains("cargo") && !err.contains("poisoned"),
        "no advice that does not apply to a C build\n{err}"
    );
}

/// A library function under a standard-library native's name keeps its own body on the C: only
/// a program's own file is refused a stdlib name, so `shl::ticks()` is the library's, and the C
/// generator routed it by name to `loft_ticks` — the clock, not 42 — while a stdlib name with a
/// different arity (`hash_sorted`) did not compile.  `42` and `1 + 2 + 3` by hand.
#[test]
fn a_library_function_under_a_stdlib_name_keeps_its_own_body() {
    if !have_cc() {
        eprintln!("skipped: no `cc` on PATH");
        return;
    }
    let dir = scratch("stdlib_name");
    let lib = dir.join("lib");
    fa::create_dir_all(&lib).expect("lib dir");
    fa::write(
        lib.join("shl.loft"),
        "pub fn ticks() -> integer { 42 }\n\
         pub fn hash_sorted(a: integer, b: integer, c: integer) -> integer { a + b + c }\n",
    )
    .expect("write library");
    let file = dir.join("p.loft");
    fa::write(
        &file,
        "use shl;\nfn main() { println(\"{shl::ticks()} {shl::hash_sorted(1, 2, 3)}\"); }\n",
    )
    .expect("write program");
    let loft = env!("CARGO_BIN_EXE_loft");
    for backend in ["--native-c", "--interpret"] {
        let out = loft::platform::process::harness_command(loft)
            .arg(backend)
            .arg("--lib")
            .arg(&lib)
            .arg(&file)
            .env("LOFT_TIMEOUT", "120")
            .output()
            .expect("run loft");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "42 6\n",
            "{backend}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// A program is emitted ONE way (loft#2250).  A value-record call's tuple arguments were written
/// in a map's order, which changed from run to run (six orders in eight runs of this program),
/// and so was the numbering of the `loft_tupN` types, interned as a function's tuple parameters
/// and value locals were walked.  Four emissions must agree and pass `mk(1)`..`mk(4)` as
/// `t2`..`t5`, in order — under the defect that holds for one run in 24.  `1234` by hand.
#[test]
fn a_programs_c_is_the_same_on_every_emission() {
    if !have_cc() {
        eprintln!("skipped: no `cc` on PATH");
        return;
    }
    let dir = scratch("emit_order");
    let file = dir.join("p.loft");
    fa::write(
        &file,
        "struct P { x: integer }\nfn mk(v: integer) -> P { P { x: v } }\n\
         fn mix(a: P, b: P, c: P, d: P) -> integer { a.x * 1000 + b.x * 100 + c.x * 10 + d.x }\n\
         fn main() { println(\"{mix(mk(1), mk(2), mk(3), mk(4))}\"); }\n",
    )
    .expect("write program");
    let loft = env!("CARGO_BIN_EXE_loft");
    let mut first: Option<String> = None;
    for run in 0..4 {
        let c = dir.join(format!("p{run}.c"));
        let out = loft::platform::process::harness_command(loft)
            .arg("--emit-c")
            .arg(&c)
            .arg(&file)
            .env("LOFT_NO_CACHE", "1")
            .output()
            .expect("run loft --emit-c");
        assert!(
            out.status.success(),
            "emit-c: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let unit = fa::read_to_string(&c).expect("read the C");
        assert!(
            unit.contains("= n_mix(cx, t1, t2, t3, t4);")
                && unit.find("t1 = v0___lift;") < unit.find("t4 = v6___lift;"),
            "the arguments in order"
        );
        match &first {
            None => first = Some(unit),
            Some(f) => assert!(*f == unit, "emission {run} differs from the first"),
        }
    }
    let out = loft::platform::process::harness_command(loft)
        .arg("--native-c")
        .arg(&file)
        .env("LOFT_TIMEOUT", "120")
        .output()
        .expect("run loft --native-c");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "1234\n");
}

/// loft#2250's numbering half on a corpus program whose functions take and return three value
/// record types: its tuple types were named three ways in twelve emissions.  Ten emissions
/// must agree (under the defect, about one chance in a thousand that they do).
#[test]
fn a_programs_tuple_types_are_numbered_the_same_on_every_emission() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(
        "tests/scripts/1990-a-nullable-result-that-joins-a-dense-leaf-returns-in-registers.loft",
    );
    let dir = scratch("tuple_numbers");
    let loft = env!("CARGO_BIN_EXE_loft");
    let mut first: Option<String> = None;
    for run in 0..10 {
        let c = dir.join(format!("p{run}.c"));
        let out = loft::platform::process::harness_command(loft)
            .arg("--emit-c")
            .arg(&c)
            .arg(&src)
            .env("LOFT_NO_CACHE", "1")
            .output()
            .expect("run loft --emit-c");
        assert!(
            out.status.success(),
            "emit-c: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let unit = fa::read_to_string(&c).expect("read the C");
        assert!(
            unit.matches("} loft_tup_").count() >= 3,
            "the program has three tuple types"
        );
        match &first {
            None => first = Some(unit),
            Some(f) => assert!(*f == unit, "emission {run} differs from the first"),
        }
    }
}

/// `@FR-R-Transient`'s arena (`loft_ta_*`, `loft_rt.h`): a mark, allocations after it, and the
/// mark given back — the space is the same space again, nested marks give back in order, and
/// an allocation past the base block spills into a block of its own that the give-back frees.
/// Each allocation comes back zeroed and 8-aligned.
#[test]
fn the_transient_arena_gives_back_what_a_mark_took() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let mut c = String::new();
    for part in [
        include_str!("../src/c/loft_os.h"),
        include_str!("../src/c/loft_width.h"),
        include_str!("../src/c/loft_cc.h"),
        include_str!("../src/c/loft_cx.h"),
        include_str!("../src/c/loft_text.h"),
        include_str!("../src/c/loft_store.h"),
        include_str!("../src/c/loft_rt.h"),
    ] {
        c.push_str(part);
    }
    c.push_str(
        r#"
static void loft_init(loft_cx *cx) { (void) cx; }

static int fails = 0;
#define CHECK(c, what) do { if (!(c)) { printf("FAIL %s\n", what); fails++; } } while (0)

int main(void) {
    loft_cx *cx = &loft_main_cx;
    /* one mark: the same place again after the give-back */
    loft_ta_mark_t m0 = loft_ta_mark(cx);
    unsigned char *a = (unsigned char *) loft_ta_alloc(cx, 3);
    unsigned char *b = (unsigned char *) loft_ta_alloc(cx, 10);
    CHECK(b == a + 8, "3 bytes take 8");
    CHECK(((uintptr_t) a & 7) == 0 && ((uintptr_t) b & 7) == 0, "8-aligned");
    memset(a, 0xAB, 3);
    memset(b, 0xCD, 10);
    loft_ta_back(cx, m0);
    unsigned char *a2 = (unsigned char *) loft_ta_alloc(cx, 3);
    CHECK(a2 == a, "the mark's space is reused");
    CHECK(a2[0] == 0 && a2[1] == 0 && a2[2] == 0, "a reused allocation is zeroed");
    loft_ta_back(cx, m0);
    /* nested marks */
    loft_ta_mark_t outer = loft_ta_mark(cx);
    void *o1 = loft_ta_alloc(cx, 16);
    loft_ta_mark_t inner = loft_ta_mark(cx);
    void *i1 = loft_ta_alloc(cx, 16);
    loft_ta_back(cx, inner);
    void *i2 = loft_ta_alloc(cx, 16);
    CHECK(i2 == i1, "the inner mark's space");
    loft_ta_back(cx, outer);
    CHECK(loft_ta_alloc(cx, 16) == o1, "the outer mark's space");
    loft_ta_back(cx, outer);
    /* spill: past the base block, into blocks of their own */
    loft_ta_mark_t s0 = loft_ta_mark(cx);
    void *base = loft_ta_alloc(cx, LOFT_TA_BASE - 64);
    CHECK(cx->ta_spill == 0, "the base block holds it");
    unsigned char *sp = (unsigned char *) loft_ta_alloc(cx, 128);
    CHECK(cx->ta_spill != 0, "a spill block");
    CHECK(((uintptr_t) sp & 7) == 0, "a spill is 8-aligned");
    loft_ta_mark_t sm = loft_ta_mark(cx);
    unsigned char *same = (unsigned char *) loft_ta_alloc(cx, 64);
    CHECK(same == sp + 128, "the same spill block");
    loft_ta_back(cx, sm);
    CHECK(loft_ta_alloc(cx, 64) == same, "a mark inside a spill block gives its top back");
    loft_ta_back(cx, sm);
    loft_ta_mark_t s1 = loft_ta_mark(cx);
    unsigned char *big = (unsigned char *) loft_ta_alloc(cx, 3 * LOFT_TA_BASE);
    big[3 * LOFT_TA_BASE - 1] = 1;
    CHECK(cx->ta_spill->cap >= 3 * LOFT_TA_BASE, "a block as big as the allocation");
    loft_ta_back(cx, s1);
    CHECK(loft_ta_alloc(cx, 8) == sp + 128, "back to the first spill, its top kept");
    loft_ta_back(cx, s0);
    CHECK(cx->ta_spill == 0, "every spill freed");
    CHECK(loft_ta_alloc(cx, 8) == base, "back in the base block");
    loft_ta_back(cx, s0);
    printf("%s\n", fails ? "failed" : "ok");
    return fails;
}
"#,
    );
    let dir = scratch("arena");
    let (src, exe) = (dir.join("arena.c"), dir.join("arena"));
    fa::write(&src, &c).expect("write C");
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-O1", "-Wno-unused-function"])
        .arg(&src)
        .arg("-o")
        .arg(&exe)
        .arg("-lm")
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "cc rejected the arena:\n{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let run = loft::platform::process::harness_command(&exe)
        .output()
        .expect("run the arena");
    let out = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success() && out.trim() == "ok", "{out}");
}

/// `@FR-R-Inline`'s twin clause: an `__inv` twin — called only from a loop that holds its
/// inputs — is hinted `static inline` up to 64 statements, past the twelve-statement bound,
/// and so is a plain helper the twin calls (`inside`, 24 statements); `count`, which holds the
/// loop but runs outside it, keeps the bound.  `LOFT_NO_INLINE_TWIN=1` is the
/// build without the clause: twin and helper go out of line again.  The program's answer is
/// the same either way (hand-computed: cells 0..11 summed over the 4×3 grid = 66).
#[test]
fn a_loop_twin_past_the_size_bound_is_declared_inline() {
    let src = r#"
struct Grid { w: integer, h: integer, x0: integer, y0: integer, cells: vector<integer> }
fn inside(v: integer, lo: integer, n: integer) -> boolean {
  d = v - lo;
  if d < 0 { return false; }
  if d >= n { return false; }
  e = d * 3;
  f = e / 3;
  if f != d { return false; }
  h = f + lo;
  if h != v { return false; }
  k = h - v;
  if k != 0 { return false; }
  m = k + 1;
  m == 1
}
fn slot(g: Grid, x: integer, y: integer) -> integer {
  dx = x - g.x0;
  dy = y - g.y0;
  if !inside(x, g.x0, g.w) { return -1; }
  if dx < 0 { return -1; }
  if dy < 0 { return -1; }
  if dx >= g.w { return -1; }
  if dy >= g.h { return -1; }
  s = dy * g.w + dx;
  if s < 0 { return -1; }
  t = s * 2;
  u = t / 2;
  v = u + 0;
  if v != s { return -1; }
  s
}
fn count(g: Grid) -> integer {
  n = 0;
  for y in 0..g.h + 2 {
    for x in 0..g.w + 2 {
      i = slot(g, x + g.x0 - 1, y + g.y0 - 1);
      if i >= 0 { n += g.cells[i] ?? 0; }
    }
  }
  n
}
fn main() {
  c: vector<integer> = [];
  for i in 0..12 { c += [i]; }
  g = Grid { w: 4, h: 3, x0: 10, y0: 20, cells: c };
  println("{count(g)}");
}
"#;
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("inline-twin");
    let file = dir.join("twin.loft");
    fa::write(&file, src).expect("write program");
    for (mode, switch, twin_inline) in [("on", "", true), ("off", "LOFT_NO_INLINE_TWIN", false)] {
        let c = dir.join(format!("{mode}.c"));
        let mut emit = loft::platform::process::harness_command(loft);
        if !switch.is_empty() {
            emit.env(switch, "1");
        }
        let out = emit
            .arg("--emit-c")
            .arg(&c)
            .arg(&file)
            .output()
            .expect("run loft --emit-c");
        assert!(
            out.status.success(),
            "{mode}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = fa::read_to_string(&c).expect("read the C");
        assert_eq!(
            text.contains("\nstatic inline int64_t n_slot__inv("),
            twin_inline,
            "{mode}: the loop twin's hint"
        );
        assert_eq!(
            text.contains("\nstatic inline uint8_t n_inside("),
            twin_inline,
            "{mode}: the twin's helper's hint"
        );
        assert!(
            text.contains("\nstatic int64_t n_count("),
            "{mode}: the loop's own function keeps the size bound"
        );
    }
    let run = loft::platform::process::harness_command(loft)
        .arg("--interpret")
        .arg(&file)
        .output()
        .expect("run loft");
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        "66\n",
        "the interpreter"
    );
}

/// `@FR-R-NoThreads`: a unit that runs no `par` loop on threads and reaches no engine kernel is
/// compiled with `LOFT_NO_THREADS` — its runtime tables are plain statics; one with a `par` loop
/// is not.  `LOFT_NO_THREAD_FACT=1` keeps the thread-locals everywhere.  The answer is the same
/// either way (hand-computed: 1+2+3+4 doubled = 20).
#[test]
fn a_unit_that_starts_no_thread_keeps_no_thread_locals() {
    let plain =
        "fn main() {\n  s = 0;\n  for x in [1, 2, 3, 4] { s += 2 * x; }\n  println(\"{s}\");\n}\n";
    let par = "fn dbl(x: integer) -> integer { 2 * x }\nfn main() {\n  v = [1, 2, 3, 4];\n  s = 0;\n  for x in v par(d = dbl(x), 2) { s += d; }\n  println(\"{s}\");\n}\n";
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("no-threads");
    for (name, src, switch, fact) in [
        ("plain", plain, "", true),
        ("plain-off", plain, "LOFT_NO_THREAD_FACT", false),
        ("par", par, "", false),
    ] {
        let file = dir.join(format!("{name}.loft"));
        fa::write(&file, src).expect("write program");
        let c = dir.join(format!("{name}.c"));
        let mut emit = loft::platform::process::harness_command(loft);
        if !switch.is_empty() {
            emit.env(switch, "1");
        }
        let out = emit
            .arg("--emit-c")
            .arg(&c)
            .arg(&file)
            .output()
            .expect("run loft --emit-c");
        assert!(
            out.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = fa::read_to_string(&c).expect("read the C");
        let defined = text.lines().any(|l| l == "#define LOFT_NO_THREADS 1");
        assert_eq!(defined, fact, "{name}: the fact");
        let run = loft::platform::process::harness_command(loft)
            .arg("--native-c")
            .arg(&file)
            .output()
            .expect("run loft --native-c");
        assert_eq!(
            String::from_utf8_lossy(&run.stdout),
            "20\n",
            "{name}: the answer"
        );
    }
}

/// loft#2313 — a `return` frees every text the function holds, including the temporaries a
/// LATER statement of the same loop declares: they hold the previous round's buffer when a
/// return in an earlier statement is taken.  Read off the emitted C: before each `return` of
/// the function, the frees name every text temporary it declares.
#[test]
fn a_return_inside_a_loop_frees_the_texts_a_later_statement_declares() {
    let p = parsed(
        "fn f(name: text) -> integer {\n  for stem in [\"a\", \"b\"] {\n    \
         if name == \"{stem}x\" { return 1; }\n    if name == \"{stem}y\" { return 2; }\n  }\n  0\n}\n",
    );
    let c = loft::c::emit_unit(&p.data, &p.database, &[p.data.def_nr("n_f")])
        .unwrap_or_else(|r| panic!("f is carried: {r}"));
    // The definition that holds the body: the frame-carrying `__fr` twin where there is one,
    // the line that opens a brace (a prototype ends in `;`).
    let lines: Vec<&str> = c.lines().collect();
    let opens = |name: &str| {
        lines
            .iter()
            .position(|l| l.starts_with(&format!("static int64_t {name}(")) && l.ends_with('{'))
    };
    let start = opens("n_f__fr")
        .or_else(|| opens("n_f"))
        .expect("the function's body");
    let body: Vec<&str> = lines[start..]
        .iter()
        .take_while(|l| **l != "}")
        .copied()
        .collect();
    let temps: Vec<String> = body
        .iter()
        .filter_map(|l| l.trim().strip_prefix("loft_text "))
        .filter_map(|r| r.split(' ').next())
        .filter(|n| n.starts_with('t'))
        .map(str::to_string)
        .collect();
    assert!(temps.len() >= 2, "two text temporaries, one per `if`\n{c}");
    // An exit is a `return`, or a jump into a release tail another exit wrote
    // (`@FR-R-CTail`): what it frees is its own run before the jump and the shared run from
    // the label to the `return` that ends it.
    let mut returns = 0;
    for (i, l) in body.iter().enumerate() {
        let t = l.trim_start();
        let label = t
            .strip_prefix("goto ")
            .and_then(|g| g.strip_suffix(';'))
            .filter(|g| g.starts_with("loft_rt"));
        if !t.starts_with("return ") && label.is_none() {
            continue;
        }
        returns += 1;
        let mut freed: Vec<&str> = body[..i]
            .iter()
            .rev()
            .take_while(|p| p.contains("loft_text_free(cx, &") || p.starts_with("#line "))
            .copied()
            .collect();
        if let Some(label) = label {
            let at = body
                .iter()
                .position(|p| *p == format!("{label}:"))
                .expect("the jump's label");
            freed.extend(
                body[at..]
                    .iter()
                    .take_while(|p| !p.trim_start().starts_with("return "))
                    .copied(),
            );
        }
        for t in &temps {
            assert!(
                freed
                    .iter()
                    .any(|f| f.contains(&format!("loft_text_free(cx, &{t});"))),
                "return {returns} frees {t}\n{}",
                body.join("\n")
            );
        }
    }
    assert!(
        returns >= 3,
        "the two returns in the loop and the tail\n{c}"
    );
}

/// The C the backend writes compiles without a lint warning (`LOFT_C_LINT=strict`: `-Wall
/// -Wextra` as errors, a local or label nothing names included) — over units that reach the
/// runtime's store converter and its drain, the engine host with its build swap and rebuild, a
/// `par` loop and slice bounds.  A positional `loft_ref` initializer that leaves out its pad is
/// the warning this held at zero first; the census across the corpus is the same compile.  On
/// Linux only, where it is measured: each compiler warns its own set, so another host's `cc`
/// is no evidence about this one's.
#[test]
// approved exemption: a compiler's lint set is its own, so another host's `cc` warning list is no evidence about gcc's; Windows substitute: the nightly MSVC and MinGW C sweeps compile every corpus program, and `scripts/c_lint_census.py` runs under any LOFT_CC
#[cfg(target_os = "linux")]
fn the_written_c_compiles_without_a_lint_warning() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let loft = env!("CARGO_BIN_EXE_loft");
    let lib = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("lib");
    let dir = scratch("lint");
    let programs = [
        (
            "upgrade",
            "struct T { k: integer, n: text, m: integer = len($.n) }\n\
             struct W { a: integer, items: vector<T>, h: hash<T[k]> }\n\
             fn main() {\n  w = W {};\n  if !store_load(w, \"a.store\") { println(\"not loaded\"); return; }\n  \
             println(\"{len(w.items)} {store_persist_copy(w, \\\"b.store\\\")}\");\n}\n",
        ),
        (
            "swap",
            "use engine_host;\nstruct W { n: integer }\nfn main() {\n  w = W { n: 0 };\n  \
             r = engine_host::swap_world(w);\n  \
             println(\"{r} {engine_host::rebuild_status()} {engine_host::rebuild_artifact()} {engine_host::swap_retired()}\");\n  \
             if r { println(\"{engine_host::rebuild_start()} {engine_host::swap_start(\\\"x\\\")}\"); }\n}\n",
        ),
        (
            "par",
            "fn sq(x: integer) -> integer { x * x }\nfn main() {\n  v = [1, 2, 3, 4, 5];\n  s = 0;\n  \
             for x in v par(r = sq(x), 2) { s += r; }\n  w = v[1..-1];\n  println(\"{s} {len(w)} {v[-2..]}\");\n}\n",
        ),
    ];
    for (name, src) in programs {
        let file = dir.join(format!("{name}.loft"));
        fa::write(&file, src).expect("write program");
        let out = loft::platform::process::harness_command(loft)
            .args(["--no-warnings", "--check", "--native-c", "--lib"])
            .arg(&lib)
            .arg(&file)
            .env("LOFT_C_LINT", "strict")
            .env("LOFT_TIMEOUT", "300")
            .output()
            .expect("run loft");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success() && !err.contains("warning:") && !err.contains("error:"),
            "{name}: the C did not compile cleanly under the lint:\n{err}"
        );
    }
}

/// The functions of the C unit `text` whose body holds `needle`, by base name: a twin's suffix
/// (`__fr`, `__rg`) is dropped, so a function and its ranged twin count once.
fn functions_containing(text: &str, needle: &str) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    let mut current: Option<String> = None;
    for line in text.lines() {
        if (line.starts_with("static ") || line.starts_with("LOFT_HOT_INLINE "))
            && line.ends_with('{')
        {
            current = line
                .split('(')
                .next()
                .and_then(|h| h.split_whitespace().last())
                .map(|n| n.replace("__fr", "").replace("__rg", ""));
        }
        if line.contains(needle)
            && let Some(f) = &current
        {
            out.insert(f.clone());
        }
    }
    out
}

/// A not-null test's else keeps `LOFT_COLD_PATH()` (a predicted jump) where the fallback is a
/// float, and drops it where an integer falls back to a literal (`v[i] ?? 0`), which the
/// compiler then turns into a select: hex_form `boundary_loops` −36 % (clang), −9 % (gcc);
/// a float discharge without the marker cost bench 11 `par` 23–49 %.  In a STRAIGHT loop over
/// the element the turn reads, `@FR-R-NullSelect` writes the float's discharge as a mask select
/// instead (`fsum`); one in a loop with an `if` of its own keeps the marker (`fpick`).  Values
/// hand-computed: 10 + 20 + 30 + 0 (index 3 past the end) = 60, 1.5 + 0.0 = 1.5, and of 1.5 and
/// 0.0 only 1.5 is over 1.
#[test]
fn an_integer_literal_fallback_is_unmarked_and_a_float_one_keeps_its_cold_path() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let dir = scratch("cold_int");
    let file = dir.join("cold.loft");
    fa::write(
        &file,
        "fn isum(v: vector<integer>) -> integer { s = 0; for i in 0..4 { s += v[i] ?? 0; } s }\n\
         fn fsum(v: vector<float>) -> float { s = 0.0; for i in 0..2 { s += v[i] ?? 0.0; } s }\n\
         fn fpick(v: vector<float>) -> float { s = 0.0; \
         for i in 0..2 { x = v[i] ?? 0.0; if x > 1.0 { s += x; } } s }\n\
         fn main() { println(\"{isum([10, 20, 30])} {fsum([1.5])} {fpick([1.5])}\"); }\n",
    )
    .expect("write program");
    let c = dir.join("cold.c");
    let emitted = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .arg("--emit-c")
        .arg(&c)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emitted.status.success(),
        "{}",
        String::from_utf8_lossy(&emitted.stderr)
    );
    let text = fa::read_to_string(&c).expect("read the C");
    // The body of `name`'s frame-free form: from its definition line (the one that opens a
    // brace) to its closing brace.
    let body = |name: &str| -> String {
        let mut at = 0;
        let mut pos = 0;
        for line in text.split_inclusive('\n') {
            if line.contains(&format!(" {name}__fr(")) && line.trim_end().ends_with('{') {
                at = pos;
                break;
            }
            pos += line.len();
        }
        assert!(at > 0, "{name} has no body");
        let end = text[at..].find("\n}\n").map_or(text.len(), |e| at + e);
        text[at..end].to_string()
    };
    assert!(
        !body("n_isum").contains("LOFT_COLD_PATH"),
        "an integer `?? 0` stays a plain branch:\n{}",
        body("n_isum")
    );
    assert!(
        body("n_fsum").contains("loft_nn_or_float(") && !body("n_fsum").contains("LOFT_COLD_PATH"),
        "a float `?? 0.0` in a straight loop is a select:\n{}",
        body("n_fsum")
    );
    assert!(
        body("n_fpick").contains("LOFT_COLD_PATH"),
        "a float `?? 0.0` in a loop with an `if` keeps its cold path:\n{}",
        body("n_fpick")
    );
    let exe = dir.join("cold");
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-O2"])
        .arg(&c)
        .arg("-o")
        .arg(&exe)
        .arg("-lm")
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let out = loft::platform::process::harness_command(&exe)
        .output()
        .expect("run");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "60 1.5 1.5\n");
}

/// `@FR-R-Version` over narrow elements: a leaf that reads a `u32` and a `u8` element and
/// writes the `u32` back — graphics' `blend_pixel` shape — gets its fast twin, whose accesses
/// are the plain ones (`loft_vh_at_addr`, `loft_vh_put_u32`) and whose range tests the loop
/// asks once.  Without it the `u32` canvas's blend checked every pixel's bounds (`blend_pixel`
/// 1.22x → 1.35x its Rust twin).  Values hand-computed: 4294967290 + i + 1 over 32 elements,
/// masked to 32 bits — 4294967291, 4294967295, then 0 at i = 5, 26 at i = 31.
/// @falsified-at cc122f1df + this change: `opt::version` not admitting `OpSetInt4Raw` fails the
/// fast-twin assertion.
#[test]
fn a_leaf_over_narrow_elements_gets_its_fast_twin() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let dir = scratch("narrow_version");
    let file = dir.join("narrow.loft");
    fa::write(
        &file,
        "struct C { w: integer, h: integer, d: vector<u32>, m: vector<u8> }\n\
         fn bl(self: C, x: integer, y: integer, k: integer) {\n\
           if x >= 0 and x < self.w and y >= 0 and y < self.h {\n\
             i = y * self.w + x;\n\
             d = &self.d;\n\
             if i < len(d) { d[i] = ((d[i] ?? 0) + (self.m[i] ?? 0) + k) & 4294967295; }\n\
           }\n\
         }\n\
         fn sweep(c: C, k: integer) { for y in 0..2 { for x in 0..16 { c.bl(x, y, k); } } }\n\
         fn main() {\n\
           mm: vector<u8> = [];\n\
           for i in 0..32 { mm += [(i & 255) as u8]; }\n\
           c = C { w: 16, h: 2, d: [4294967290 as u32; 32], m: mm };\n\
           sweep(c, 1);\n\
           println(\"{c.d[0]} {c.d[4]} {c.d[5]} {c.d[31]} {len(c.d)}\");\n\
         }\n",
    )
    .expect("write program");
    let c = dir.join("narrow.c");
    let emitted = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .arg("--emit-c")
        .arg(&c)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emitted.status.success(),
        "{}",
        String::from_utf8_lossy(&emitted.stderr)
    );
    let text = fa::read_to_string(&c).expect("read the C");
    let start = text
        .split_inclusive('\n')
        .scan(0, |pos, line| {
            let at = *pos;
            *pos += line.len();
            Some((at, line))
        })
        .find(|(_, line)| {
            line.contains(" t_1C_bl__")
                && line.contains("__vf__fr(")
                && line.trim_end().ends_with('{')
        })
        .map(|(at, _)| at);
    let Some(start) = start else {
        panic!("`bl` has no fast twin:\n{text}");
    };
    let end = text[start..]
        .find("\n}\n")
        .map_or(text.len(), |e| start + e);
    let fast = &text[start..end];
    assert!(
        fast.contains("loft_vh_put_u32(") && fast.matches("loft_vh_at_addr(").count() == 2,
        "the fast twin's u32 write and its two narrow reads are the plain forms:\n{fast}"
    );
    let exe = dir.join("narrow");
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-O2"])
        .arg(&c)
        .arg("-o")
        .arg(&exe)
        .arg("-lm")
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let out = loft::platform::process::harness_command(&exe)
        .output()
        .expect("run");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "4294967291 4294967295 0 26 32\n"
    );
}

/// A `u32` element written through a held vector header is one 4-byte store
/// (`loft_vh_set_u32*`), and a counted loop writing one value over a run of them is one fill
/// (`loft_vh_fill_u32`, `@FR-R-Fill`'s guarded clause here) — the forms an 8-byte integer
/// element already had; without them graphics' `u32` canvas wrote each pixel through a record
/// reference and a store lookup (`clear` 2.0x → 4.7x its Rust twin).  Values hand-computed:
/// the span writes indices 2..11 of 12; the ramp's last element is 4500000000 masked to 32
/// bits, 205032704.
/// @falsified-at b9d1ef41c: `fill_loop` declining `OpSetInt4Raw` fails the fill assertion;
/// `loft_vh_store_u32` writing `v + 1` fails the values (`[1,1500000001,…]`).
#[test]
fn a_u32_element_write_is_a_held_store_and_a_run_of_them_is_one_fill() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let dir = scratch("u32_store");
    let file = dir.join("u32.loft");
    fa::write(
        &file,
        "fn span(v: vector<u32>, lo: integer, hi: integer, c: integer) {\n\
           n = len(v); cc: u32 = c & 4294967295;\n\
           for x in lo..hi { t = x; if t < n { v[t] = cc; } }\n\
         }\n\
         fn ramp(v: vector<u32>, k: integer) { for i in 0..len(v) { v[i] = (i * k) & 4294967295; } }\n\
         fn main() {\n\
           v: vector<u32> = [0 as u32; 12]; span(v, 2, 30, 4294967295);\n\
           w: vector<u32> = [0 as u32; 4]; ramp(w, 1500000000);\n\
           println(\"{v[1]} {v[2]} {v[11]} {len(v)} {w}\");\n\
         }\n",
    )
    .expect("write program");
    let c = dir.join("u32.c");
    let emitted = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .arg("--emit-c")
        .arg(&c)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emitted.status.success(),
        "{}",
        String::from_utf8_lossy(&emitted.stderr)
    );
    let text = fa::read_to_string(&c).expect("read the C");
    let body = |name: &str| -> String {
        let mut at = 0;
        let mut pos = 0;
        for line in text.split_inclusive('\n') {
            if line.contains(&format!(" {name}__fr(")) && line.trim_end().ends_with('{') {
                at = pos;
                break;
            }
            pos += line.len();
        }
        assert!(at > 0, "{name} has no body");
        let end = text[at..].find("\n}\n").map_or(text.len(), |e| at + e);
        text[at..end].to_string()
    };
    assert!(
        body("n_span").contains("loft_vh_fill_u32("),
        "the guarded run of one u32 is a fill:\n{}",
        body("n_span")
    );
    // `ramp` writes at the counter of a range over the vector's own length: the held store,
    // through the proven put (`@FR-R-Base`'s counter clause for a write, @C178).
    assert!(
        body("n_ramp").contains("loft_vh_put_u32("),
        "a u32 element write is the held store:\n{}",
        body("n_ramp")
    );
    let exe = dir.join("u32");
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-O2"])
        .arg(&c)
        .arg("-o")
        .arg(&exe)
        .arg("-lm")
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let out = loft::platform::process::harness_command(&exe)
        .output()
        .expect("run");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "0 4294967295 4294967295 12 [0,1500000000,3000000000,205032704]\n"
    );
}

/// `@FR-R-BufferReturn`: a call to a function that answers its `&text` work buffer goes to the
/// callee's `__wr` twin and is read from the buffer — no copy on the way out — and a text local
/// bound from it takes the call site's buffer.
#[test]
fn a_text_call_result_is_read_from_its_work_buffer() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let dir = scratch("buffer_return");
    let file = dir.join("br.loft");
    fa::write(
        &file,
        "fn built(s: text) -> text { s + \"!\" }\n\
         fn keep(s: text) -> integer { t = built(s); len(t) }\n\
         fn pass(s: text) -> integer { len(built(s)) }\n\
         fn main() { println(\"{keep(\"ab\")} {pass(\"abc\")} {built(\"x\")}\"); }\n",
    )
    .expect("write program");
    let c = dir.join("br.c");
    let emitted = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .arg("--emit-c")
        .arg(&c)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emitted.status.success(),
        "{}",
        String::from_utf8_lossy(&emitted.stderr)
    );
    let text = fa::read_to_string(&c).expect("read the C");
    let body = |name: &str| -> String {
        let mut at = None;
        let mut pos = 0;
        for line in text.split_inclusive('\n') {
            if line.contains(&format!(" {name}__fr(")) && line.trim_end().ends_with('{') {
                at = Some(pos);
                break;
            }
            pos += line.len();
        }
        let at = at.unwrap_or_else(|| panic!("{name} has no body"));
        let end = text[at..].find("\n}\n").map_or(text.len(), |e| at + e);
        text[at..end].to_string()
    };
    let keep = body("n_keep");
    assert!(
        keep.contains("n_built__wr(") && keep.contains("loft_text_move(cx, &v1_t, &"),
        "a bound result takes the call site's buffer:\n{keep}"
    );
    let pass = body("n_pass");
    assert!(
        pass.contains("n_built__wr(") && !pass.contains("= n_built("),
        "a result read in place is the buffer:\n{pass}"
    );
    let exe = dir.join("br");
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-O2"])
        .arg(&c)
        .arg("-o")
        .arg(&exe)
        .arg("-lm")
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let out = loft::platform::process::harness_command(&exe)
        .output()
        .expect("run");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "3 4 x!\n");
}

/// `@FR-R-Cold`'s loft clause: an `if` arm that builds a text and returns a literal is written
/// as a `LOFT_NOINLINE LOFT_COLD` helper, and the function keeps no work text of its own.
#[test]
fn an_early_exit_that_builds_a_text_is_a_cold_helper() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let dir = scratch("cold_exit");
    let file = dir.join("cold.loft");
    fa::write(
        &file,
        "struct S { pos: integer, fault: text }\n\
         fn has(s: S, n: integer) -> boolean {\n\
           if s.pos < 0 || s.pos + n > 10 {\n\
             if s.fault == \"\" { s.fault = \"position {s.pos} past 10\"; }\n\
             return false;\n\
           }\n\
           true\n\
         }\n\
         fn main() { s = S { pos: 4, fault: \"\" }; a = has(s, 2); s.pos = 9;\n\
           println(\"{a} {has(s, 3)} {s.fault}\"); }\n",
    )
    .expect("write program");
    let c = dir.join("cold.c");
    let emitted = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .arg("--emit-c")
        .arg(&c)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emitted.status.success(),
        "{}",
        String::from_utf8_lossy(&emitted.stderr)
    );
    let text = fa::read_to_string(&c).expect("read the C");
    let mut at = None;
    let mut pos = 0;
    for line in text.split_inclusive('\n') {
        if line.contains(" n_has__fr(") && line.trim_end().ends_with('{') {
            at = Some(pos);
            break;
        }
        pos += line.len();
    }
    let at = at.expect("n_has has no body");
    let end = text[at..].find("\n}\n").map_or(text.len(), |e| at + e);
    let body = &text[at..end];
    assert!(
        body.contains("n_has__cold0(") && !body.contains("loft_wpark_take"),
        "the arm is a helper and the function holds no work text:\n{body}"
    );
    assert!(
        text.contains("static LOFT_NOINLINE LOFT_COLD void n_has__cold0("),
        "the helper is cold and never inlined"
    );
    let exe = dir.join("cold");
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-O2"])
        .arg(&c)
        .arg("-o")
        .arg(&exe)
        .arg("-lm")
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let out = loft::platform::process::harness_command(&exe)
        .output()
        .expect("run");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "true false position 9 past 10\n"
    );
}

/// loft#2603 — a `#c` binding that declares a libc function with pointer types other than its
/// system header's is refused by `cc` (C allows no second, different declaration), and the
/// refusal names the binding, the header's declaration and the cure, not "a defect of the C
/// backend".  The interpreter, which looks the symbol up by name, runs it.
#[test]
fn a_binding_with_other_pointer_types_than_the_header_is_named() {
    if !have_cc() {
        return;
    }
    let dir = scratch("binding-clash");
    let src = dir.join("clash.loft");
    fa::write(
        &src,
        "fn c_memcmp(a: text, b: text, n: integer) -> integer;\n\
         #c \"memcmp\" \"int(const char*, const char*, size_t)\"\n\
         fn main() {\n  println(\"same {c_memcmp(\"abcd\", \"abcd\", 4)}\");\n}\n",
    )
    .expect("write the program");
    let run = |args: &[&str]| {
        let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .args(args)
            .arg(&src)
            .env("LOFT_TIMEOUT", "120")
            .output()
            .expect("run loft");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let (ok, stdout, _) = run(&["--interpret"]);
    assert!(
        ok && stdout.contains("same 0"),
        "the interpreter runs it: {stdout}"
    );
    let (ok, _, stderr) = run(&["--native-c"]);
    assert!(!ok, "cc refuses the clashing declaration");
    assert!(
        stderr.contains("`#c` binding `c_memcmp` declares `memcmp`")
            && stderr.contains("header's types")
            && !stderr.contains("a defect of the C backend"),
        "the refusal names the binding and the cure: {stderr}"
    );
}

/// @PLN229 B2 — a split build (`LOFT_C_UNITS=1`) caches each unit's object by its C: an edit to
/// one function's body compiles that file's unit alone, and a change to a struct another file
/// reads rebuilds the units that carry it.  The values are the check that no object is stale:
/// with `z` added before `a`, a `main` unit linked from before the change reads `a` where the
/// float now is.
#[test]
fn a_split_build_compiles_only_the_units_a_change_reaches() {
    if !have_cc() {
        return;
    }
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("split-cache");
    let _ = fa::remove_dir_all(dir.join(".loft"));
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let geo = dir.join("lib").join("geo.loft");
    let main = dir.join("main.loft");
    fa::write(
        &main,
        "use geo;\nfn show(p: geo::P) -> text { \"{p.a} {p.b}\" }\n\
         fn main() {\n  p = geo::mk(3);\n  println(\"{show(p)} {geo::label(5)}\");\n}\n",
    )
    .expect("write main");
    let lib = |fields: &str, build: &str, label: &str| {
        fa::write(
            &geo,
            format!(
                "pub struct P {{ {fields} }}\npub fn mk(x: integer) -> P {{ P {{ {build} }} }}\n\
                 pub fn label(x: integer) -> text {{ \"{label}\" }}\n"
            ),
        )
        .expect("write geo");
    };
    let run = |want: &str| {
        let out = loft::platform::process::harness_command(loft)
            .current_dir(&dir)
            .env("LOFT_C_UNITS", "1")
            // This test reads the cache beside the program, not the harness's shared one.
            .env_remove("LOFT_NATIVE_CACHE_DIR")
            .env_remove("LOFT_NO_CACHE")
            .env_remove("LOFT_C_LINT")
            .arg("--native-c")
            .arg(&main)
            .output()
            .expect("run loft --native-c");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            want,
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    let objects = || {
        fa::read_dir(fa::PathText::from_os(
            &dir.join(".loft").join("cache").join("units"),
        ))
        .map(|e| e.len())
        .unwrap_or(0)
    };
    lib(
        "pub a: integer, pub b: integer",
        "a: x * 10, b: x + 7",
        "geo{x}",
    );
    run("30 10 geo5\n");
    let cold = objects();
    assert!(cold >= 3, "every unit is cached: {cold}");
    lib(
        "pub a: integer, pub b: integer",
        "a: x * 10, b: x + 7",
        "geo-{x}!",
    );
    run("30 10 geo-5!\n");
    assert_eq!(
        objects(),
        cold + 1,
        "a body edit compiles its own unit only"
    );
    lib(
        "pub z: float, pub a: integer, pub b: integer",
        "z: 1.5, a: x * 10, b: x + 7",
        "geo-{x}!",
    );
    run("30 10 geo-5!\n");
    assert!(
        objects() >= cold + 3,
        "the struct change rebuilt geo's unit and main's: {} after {}",
        objects(),
        cold + 1
    );
    let _ = fa::remove_dir_all(&dir);
}

/// @PLN255 E7 — builds that run at the same time and share a cache compile each C file they
/// have in common once: three programs over one set of libraries, started together, compile
/// the runtime's unit and each library's once between them, and each program answers.  By
/// hand: `n * 1 + n * 2 + … + n * 6` is 21n, for n = 1, 2, 3.
/// @falsified-at 62af339a4d — a unit was compiled by all three
#[test]
fn builds_at_the_same_time_compile_a_shared_unit_once() {
    if !have_cc() {
        return;
    }
    let dir = scratch("shared-units");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    let libs = ["la", "lb", "lc", "ld", "le", "lf"];
    for (i, lib) in libs.iter().enumerate() {
        fa::write(
            dir.join("lib").join(format!("{lib}.loft")),
            format!(
                "pub fn part(n: integer) -> integer {{\n  v: vector<integer> = [];\n  \
                 for _ in 0..{0} {{ v += [n]; }}\n  t = 0;\n  for x in v {{ t += x; }}\n  t\n}}\n",
                i + 1
            ),
        )
        .expect("write a library");
    }
    let uses: String = libs.iter().map(|l| format!("use {l};\n")).collect();
    let sum: Vec<String> = libs.iter().map(|l| format!("{l}::part(n)")).collect();
    let builds: Vec<_> = (1..=3)
        .map(|n| {
            let main = dir.join(format!("p{n}.loft"));
            fa::write(
                &main,
                format!(
                    "{uses}fn main() {{\n  n = {n};\n  println(\"{{{}}}\");\n}}\n",
                    sum.join(" + ")
                ),
            )
            .expect("write a program");
            loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
                .current_dir(&dir)
                .env("LOFT_C_UNITS", "1")
                .env("LOFT_C_UNITS_JOBS", "2")
                .env("LOFT_TRACE_PER_FILE", "1")
                .env("LOFT_NATIVE_CACHE_DIR", dir.join("shared"))
                .env_remove("LOFT_NO_CACHE")
                .env_remove("LOFT_C_LINT")
                .arg("--native-c")
                .arg(&main)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("run loft --native-c")
        })
        .collect();
    let mut compiled: Vec<String> = Vec::new();
    for (i, build) in builds.into_iter().enumerate() {
        let out = build.wait_with_output().expect("the build ends");
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            format!("{}\n", 21 * (i + 1)),
            "{err}"
        );
        compiled.extend(
            err.lines()
                .filter_map(|l| l.strip_prefix("per-file: compile "))
                .map(str::to_string),
        );
    }
    let of = |name: &str| compiled.iter().filter(|c| c.ends_with(name)).count();
    for lib in libs {
        assert_eq!(of(&format!("{lib}.loft")), 1, "{lib}: {compiled:?}");
    }
    assert_eq!(of("runtime"), 1, "{compiled:?}");
    let _ = fa::remove_dir_all(&dir);
}

/// @PLN249 B8 — a file's C unit is a function of its own source and the headers of the files
/// it uses: built with its libraries placed from their headers, the program's unit equals the
/// one cut from the whole split build.  The program names a library's record types and its own
/// (type numbers), a function value with a closure (its number and dispatcher), a library
/// function that writes a parameter (a body fact the header carries), a store load (the
/// runtime's feature set), and a library enum read through a chain of fields, whose record
/// store the unit makes by type number, and a library function whose body a rewrite roots in
/// a sequence rather than a block (`twice`, answered in the caller's buffer): its header says it
/// has a body, so the unit calls it as a loft function and judges its own frame by it.  And
/// a program function whose work buffer is lifted from a library function's body (`run`'s
/// `vector<character>` from `count`): the unit mints that buffer's store by its wrapper type,
/// which only the library's parse made.  And calls of a library function that answers its
/// result buffer on every exit (`rec`), rebound and lifted: whether the caller keeps or frees
/// that buffer's store is a fact of the callee's body, which its header carries.
/// @falsified-at 7032af3861 with `Cx::type_number` answering the literal: the unit read
/// `loft_database_typed(cx, &v0_b, 16, 106)` where the cut reads `107`.
/// @falsified-at 0e026b4bb6 four ways: `Data::has_loft_body` reading a block only (the placed
/// build refused `twice` as native); no wrapper made at placement (`run`'s buffer minted as type
/// 65535); the header's buffer verdicts unread (a `loft_free_var_distinct` of `q` and of a lift
/// the cut does not have); the rebind witness asking whether the callee has code (the buffer
/// dropped from a rebind's kept stores).
#[test]
fn a_file_unit_built_from_headers_equals_the_whole_builds_cut() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("unit-from-headers");
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("lib dir");
    fa::create_dir_all(dir.join("hdr")).expect("header dir");
    let files = [
        (
            "lib/g.loft",
            "pub struct Def { pub name: text, pub code: vector<integer> }\n\
             pub struct Data { pub defs: vector<Def> }\n\
             pub struct Bundle { pub data: Data, pub tag: integer }\n\
             pub fn walk(xs: vector<integer>, f: fn(integer)) {\n  for x in xs { f(x); }\n}\n\
             pub fn mark(d: Def) {\n  d.code += [9];\n}\n",
        ),
        (
            "lib/ld.loft",
            "pub struct Box {\n  pub n: integer,\n  pub ks: vector<integer> = [],\n  \
             pub name: text = \"box{$.n}\"\n}\n\
             pub fn mk(n: integer) -> Box { Box { n: n } }\n\
             pub enum Tok { Gt, Shr, Id { pub name: text } }\n\
             pub struct Toks { pub src: vector<Tok>, pub pos: integer }\n\
             pub fn twice(t: Toks) -> Toks {\n  p = Toks { src: [], pos: 0 };\n  \
             for i in 0..len(t.src) {\n    k = t.src[i];\n    if k is Shr {\n      \
             p.src += [Gt, Gt];\n    } else {\n      p.src += [k];\n    }\n  }\n  p\n}\n\
             pub struct Rec { pub n: integer, pub v: vector<integer> }\n\
             pub fn rec(n: integer) -> Rec {\n  r = Rec { n: n, v: [] };\n  \
             for i in 0..n {\n    r.v += [i];\n  }\n  r\n}\n\
             pub fn count(t: text) -> integer {\n  r: vector<character> = [];\n  \
             for c in t {\n    r += [c];\n  }\n  len(r)\n}\n\
             pub fn load_into(b: Box, path: text) -> boolean { store_load(b, path) }\n",
        ),
        (
            "lib/h.loft",
            "pub enum Ty {\n  TyVoid,\n  TyInt { pub bits: integer },\n  \
             TyRef { pub n: integer, pub dep: vector<integer> }\n}\n\
             pub struct Attr { pub name: text, pub typedef: vector<Ty> }\n\
             pub struct Def { pub name: text, pub attributes: vector<Attr> }\n\
             pub struct Data { pub definitions: vector<Def> }\n\
             pub struct Bundle { pub data: Data }\npub struct Store { pub b: Bundle }\n\
             pub fn def(st: Store, d: integer) -> Def {\n  st.b.data.definitions[d]!\n}\n",
        ),
        (
            "main.loft",
            "use g;\nuse h;\nuse ld;\n\nstruct Local { a: integer, b: text }\n\n\
             fn value_of(st: h::Store, d: integer) -> h::Ty {\n  \
             h::def(st, d).attributes[0]!.typedef[0] ?? h::TyVoid\n}\n\n\
             fn bits(t: h::Ty) -> integer {\n  match t {\n    TyInt { bits } => bits,\n    \
             _ => 0\n  }\n}\n\n\
             fn total(b: g::Bundle) -> integer {\n  defs = b.data.defs;\n  state = [0, 0];\n  \
             g::walk(defs[0].code, fn(n: integer) {\n    state[0] = state[0]! + n;\n    \
             state[1] = len(defs);\n  });\n  state[0]! + state[1]! * 0\n}\n\n\
             fn marked(b: g::Bundle) -> integer {\n  kept = b.data.defs;\n  g::mark(kept[0]!);\n  \
             len(kept[0]!.code) * 10 + len(b.data.defs[0]!.code)\n}\n\n\
             fn run(t: text) -> integer {\n  ld::count(t)\n}\n\n\
             fn sizes() -> integer {\n  r = ld::rec(1);\n  s = 0;\n  for i in 0..4 {\n    \
             r = ld::rec(i);\n    s += len(ld::rec(i).v);\n    q = ld::rec(i);\n    \
             s += q.n;\n  }\n  s + r.n\n}\n\n\
             fn main() {\n  n = 0;\n  for t in [\"ab\", \"xyz\"] {\n    n += run(t);\n  }\n  b = g::Bundle { data: g::Data { defs: [g::Def { name: \"a\", code: [3, 4] }, \
             g::Def { name: \"b\", code: [] }] }, tag: 1 };\n  \
             ls = [Local { a: 1, b: \"x\" }, Local { a: 2, b: \"y\" }];\n  x = ld::mk(3);\n  \
             if len(arguments()) > 5 && !ld::load_into(x, \"absent.store\") {\n    \
             println(\"no image\");\n  }\n  \
             st = h::Store { b: h::Bundle { data: h::Data { definitions: [h::Def { name: \"a\", \
             attributes: [h::Attr { name: \"x\", typedef: [h::TyInt { bits: 32 }] }] }] } } };\n  \
             println(\"{total(b)} {marked(b)} {len(ls)} {ls[1].b} {x.name} {bits(value_of(st, 0))} {len(ld::twice(ld::Toks { src: [ld::Shr, ld::Id { name: \"a\" }], pos: 0 }).src)} {n} {sizes()}\");\n}\n",
        ),
    ];
    for (name, text) in files {
        fa::write(dir.join(name), text).expect("write a source");
    }
    let emit = |out: &str, headers: (&str, &std::path::Path)| {
        let c = dir.join(out);
        let run = loft::platform::process::harness_command(loft)
            .current_dir(&dir)
            .env("LOFT_NO_CACHE", "1")
            .env("LOFT_C_UNITS", "1")
            .env(headers.0, headers.1)
            .env("LOFT_TRACE_HEADERS", "1")
            .arg("--lib")
            .arg(dir.join("lib"))
            .arg("--native-emit")
            .arg(&c)
            .arg(dir.join("main.loft"))
            .output()
            .expect("run loft --native-emit");
        let err = String::from_utf8_lossy(&run.stderr).to_string();
        assert!(run.status.success(), "{out}: {err}");
        (fa::read_to_string(&c).expect("read the C"), err)
    };
    let hdr = dir.join("hdr");
    let (whole, _) = emit("whole.c", ("LOFT_WRITE_HEADERS", &hdr));
    let (placed, trace) = emit("placed.c", ("LOFT_HEADERS", &hdr));
    assert_eq!(
        trace.matches("placed from").count(),
        3,
        "the libraries are placed from their headers: {trace}"
    );
    let unit = |text: &str| -> String {
        text.split(loft::c::SPLIT_UNIT)
            .find(|u| {
                u.starts_with("file ") && u[..u.find("*/").unwrap_or(0)].ends_with("main.loft")
            })
            .map(str::to_string)
            .unwrap_or_default()
    };
    let (cut, own) = (unit(&whole), unit(&placed));
    assert!(
        cut.contains("n_main"),
        "the whole build has the program's unit"
    );
    let differ: Vec<(&str, &str)> = cut
        .lines()
        .zip(own.lines())
        .filter(|(a, b)| a != b)
        .take(4)
        .collect();
    assert!(
        cut == own,
        "the unit differs from the cut ({} lines against {}): {differ:?}",
        own.lines().count(),
        cut.lines().count()
    );
    let _ = fa::remove_dir_all(&dir);
}

/// @PLN249 B8 — a split build answers as the one-unit build where a unit carries a static table
/// that names the type table (an image's sidecar), where nothing parses JSON though every split
/// unit carries the JSON reader, and where the program names no type at all: the type table is
/// one unit's, declared by the others, and the reader falls back on the runtime's copy.
/// @falsified-at b94b47e535 + the feature flags of this change: the split build of the image
/// program failed to compile (`loft_types` read through a variable in `loft_sidecar104`'s
/// initializer).
#[test]
fn a_split_build_answers_as_one_unit_with_a_sidecar_and_no_parse() {
    if !have_cc() {
        return;
    }
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("split-answers");
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    for prog in [
        "scripts/1064-load-keys-text.loft",
        "scripts/a-json-value-formats-as-its-json-on-every-backend.loft",
        "docs/33-features.loft",
    ] {
        let run = |split: bool| {
            let mut cmd = loft::platform::process::harness_command(loft);
            cmd.current_dir(&dir)
                .env("LOFT_NO_CACHE", "1")
                .env_remove("LOFT_PERSIST_TEST_PATH")
                .arg("--native-c")
                .arg(root.join(prog));
            if split {
                cmd.env("LOFT_C_UNITS", "1");
            } else {
                cmd.env_remove("LOFT_C_UNITS");
            }
            let out = cmd.output().expect("run loft --native-c");
            (
                out.status.success(),
                String::from_utf8_lossy(&out.stdout).to_string(),
                String::from_utf8_lossy(&out.stderr).to_string(),
            )
        };
        let one = run(false);
        let split = run(true);
        assert!(one.0, "{prog} as one unit: {}", one.2);
        assert!(split.0, "{prog} split: {}", split.2);
        assert_eq!(
            one.1, split.1,
            "{prog}: the split build answers as one unit"
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// @PLN229 B0 — a tuple struct is named from its members' shapes (`loft_tup_<code>`), never
/// numbered by first use: a program that meets another tuple first still names `pair`'s
/// `(integer, float)` the same, so the units that use it are unchanged.
#[test]
fn a_tuple_struct_is_named_from_its_members_not_its_first_use() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("tuple-names");
    let pair = "fn pair(n: integer) -> (integer, float) { (n * 2, n as float / 4.0) }\n";
    let other = "fn other(x: float) -> (float, boolean) { (x / 2.0, x > 1.0) }\n";
    let names = |name: &str, src: String| -> std::collections::BTreeSet<String> {
        let file = dir.join(format!("{name}.loft"));
        fa::write(&file, src).expect("write program");
        let c = dir.join(format!("{name}.c"));
        let out = loft::platform::process::harness_command(loft)
            .env("LOFT_NO_CACHE", "1")
            .arg("--native-c")
            .arg("--native-emit")
            .arg(&c)
            .arg(&file)
            .output()
            .expect("run loft");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = fa::read_to_string(&c).expect("read the C");
        let mut found = std::collections::BTreeSet::new();
        let mut rest = text.as_str();
        while let Some(at) = rest.find("loft_tup") {
            let tail = &rest[at..];
            let end = tail
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(tail.len());
            found.insert(tail[..end].to_string());
            rest = &tail[end..];
        }
        found
    };
    let alone = names(
        "alone",
        format!("{pair}fn main() {{\n  (a, b) = pair(21);\n  println(\"{{a}} {{b}}\");\n}}\n"),
    );
    let after = names(
        "after",
        format!(
            "{other}{pair}fn main() {{\n  (c, d) = other(3.0);\n  (a, b) = pair(21);\n  \
             println(\"{{a}} {{b}} {{c}} {{d}}\");\n}}\n"
        ),
    );
    assert!(alone.contains("loft_tup_ld"), "{alone:?}");
    assert!(
        after.contains("loft_tup_ld") && after.contains("loft_tup_db"),
        "{after:?}"
    );
    let numbered = |s: &std::collections::BTreeSet<String>| {
        s.iter()
            .any(|n| n["loft_tup".len()..].starts_with(|c: char| c.is_ascii_digit()))
    };
    assert!(
        !numbered(&alone) && !numbered(&after),
        "{alone:?} {after:?}"
    );
}

/// @PLN229 B2b — the shipped tier ignores the split switch: `--ship` with `LOFT_C_UNITS=1`
/// writes ONE unit (no unit marks), as a semantics build with the switch writes several.
#[test]
fn a_shipped_build_is_one_unit_whatever_the_split_switch_says() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("ship-one-unit");
    let file = dir.join("p.loft");
    fa::write(&file, "fn main() {\n  println(\"hi {1 + 2}\");\n}\n").expect("write program");
    let marks = |ship: bool| -> usize {
        let c = dir.join(if ship { "ship.c" } else { "dev.c" });
        let mut cmd = loft::platform::process::harness_command(loft);
        cmd.env("LOFT_C_UNITS", "1").env("LOFT_NO_CACHE", "1");
        if ship {
            cmd.arg("--ship");
        }
        let out = cmd
            .arg("--native-c")
            .arg("--native-emit")
            .arg(&c)
            .arg(&file)
            .output()
            .expect("run loft");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        fa::read_to_string(&c)
            .expect("read the C")
            .matches(loft::c::SPLIT_UNIT)
            .count()
    };
    assert!(marks(false) > 1, "the switch splits a semantics build");
    assert_eq!(marks(true), 0, "a shipped build is one unit");
}

/// `@FR-R-CTable` — a parted function's runs of releases go through a table: a function of
/// twelve vector-delivering calls and an early exit, written in parts (`LOFT_C_SPLIT=12`), has
/// its exits' release runs as `loft_release_run` calls, and answers what its statements answer
/// (hand-computed: `many(1)` = sum of 2 + (1 + i) for twelve calls = 102, `many(200)` returns
/// after eight = 1644), with no leak; `LOFT_NO_C_RELTABLE=1` writes the statements again.
#[test]
fn a_parted_function_releases_through_its_table() {
    if !have_cc() {
        return;
    }
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("reltable");
    let file = dir.join("p.loft");
    let mut src = String::from(
        "fn mk(n: integer) -> vector<integer> { v: vector<integer> = [n, n + 1]; v }\n\
         fn many(a: integer) -> integer {\n  t = 0;\n",
    );
    for i in 0..12 {
        let _ = writeln!(src, "  x{i} = mk(a + {i});\n  t += len(x{i}) + x{i}[0];");
        if i == 7 {
            src.push_str("  if a > 100 { return t; }\n");
        }
    }
    src.push_str("  t\n}\nfn main() {\n  println(\"{many(1)} {many(200)}\");\n}\n");
    fa::write(&file, src).expect("write program");
    let run = |table: bool| -> (String, usize) {
        let mut cmd = loft::platform::process::harness_command(loft);
        cmd.env("LOFT_C_SPLIT", "12")
            .env("LOFT_NO_CACHE", "1")
            .env("LOFT_NATIVE_LEAK_CHECK", "1");
        if !table {
            cmd.env("LOFT_NO_C_RELTABLE", "1");
        }
        let c = dir.join(if table { "t.c" } else { "s.c" });
        let emit = cmd
            .arg("--native-c")
            .arg("--native-emit")
            .arg(&c)
            .arg(&file)
            .output()
            .expect("emit");
        assert!(
            emit.status.success(),
            "{}",
            String::from_utf8_lossy(&emit.stderr)
        );
        let calls = fa::read_to_string(&c)
            .expect("read the C")
            .matches("loft_release_run(loft_fr")
            .count();
        let mut cmd = loft::platform::process::harness_command(loft);
        cmd.env("LOFT_C_SPLIT", "12")
            .env("LOFT_NO_CACHE", "1")
            .env("LOFT_NATIVE_LEAK_CHECK", "1");
        if !table {
            cmd.env("LOFT_NO_C_RELTABLE", "1");
        }
        let out = cmd.arg("--native-c").arg(&file).output().expect("run");
        assert!(
            out.status.success() && out.stderr.is_empty(),
            "a clean run: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        (String::from_utf8_lossy(&out.stdout).into_owned(), calls)
    };
    let (tables, calls) = run(true);
    assert_eq!(tables, "102 1644\n");
    assert!(
        calls > 0,
        "the parted function's release runs go through its table"
    );
    let (statements, none) = run(false);
    assert_eq!(statements, "102 1644\n");
    assert_eq!(none, 0, "the switch writes the statements");
}

/// `@FR-R-CSplit` — a part names the function's context the way the whole body does: a
/// closure's release, called in a part as `loft_drop_closure(loft_fr->cx, …)`, is written (its
/// presence was looked for under the `(cx, ` spelling alone), and a runtime macro that names
/// `cx` in its expansion (`LOFT_WRITE_REFUSED`, a keyed collection's write) finds it in the
/// part.  Both programs, every function of twelve sites in parts (`LOFT_C_SPLIT=12`), compile
/// and answer what the interpreter answers.
#[test]
fn a_part_reaches_the_closure_release_and_the_context_a_macro_names() {
    if !have_cc() {
        return;
    }
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("split-context");
    let closure = "struct E73 { a: integer }\nfn in_frame(p: boolean) -> integer {\n  \
        e: E73 = E73 { a: 2 };\n  g: fn() -> integer = if p { fn() -> integer { 3 + e.a } } \
        else { fn() -> integer { 5 + e.a } };\n  g()\n}\nfn main() {\n  \
        println(\"{in_frame(true)} {in_frame(false)}\");\n}\n";
    let keyed = "struct E { key: integer, val: integer, name: text, link: reference<E>? }\n\
        struct F { key: integer, val: integer }\nstruct H { es: hash<E[key]>, other: hash<F[key]> }\n\
        fn main() {\n  f = H { };\n  q = 41;\n  f.es += [E { key: q, val: 1, name: \"a\" }];\n  \
        m = f.es[q];\n  if m != null { m.val = 77; }\n  r = 40;\n  \
        f.es += [E { key: 42, val: 2, name: \"b\" }];\n  m2 = f.es[r];\n  \
        f.es += [E { key: 41, val: 3, name: \"c\" }];\n  m3 = f.es[q];\n  \
        f.es += [E { key: 50, val: 4, name: \"d\" }];\n  f.es[50] = null;\n  w = 50;\n  \
        m4 = f.es[w];\n  m5 = f.other[q];\n  \
        println(\"{m3!.val} {len(f.es)} {m2 == null} {m4 == null} {m5 == null}\");\n}\n";
    for (name, src, want) in [
        ("closure", closure, "5 7\n"),
        ("keyed", keyed, "3 2 true true true\n"),
    ] {
        let file = dir.join(format!("{name}.loft"));
        fa::write(&file, src).expect("write program");
        let out = loft::platform::process::harness_command(loft)
            .env("LOFT_C_SPLIT", "12")
            .env("LOFT_NO_CACHE", "1")
            .arg("--native-c")
            .arg(&file)
            .output()
            .expect("run loft");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            want,
            "{name}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// `@FR-R-Destination` — early-exit guard loops (`if !sub.ok { aok = false; break; }` for 1-call
/// list and 2-call map chains, including failure on the second call after the first placed heap
/// text into the unfinished element, plus `continue` guards) are admitted by destination passing
/// and release every partial or completed store cleanly across `--interpret`, `--native`, and
/// `LOFT_NO_DESTINATION=1`.  Also verifies `LOFT_RELEASE_PASS_PROBE=1` writes shipped C units
/// without `#define LOFT_MAX_CALL_DEPTH`.
#[test]
fn destination_admits_early_exit_guard_loops_and_release_probe_omits_call_depth_cap() {
    if !have_cc() {
        return;
    }
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("dest-early-exit");
    let file = dir.join("dest_guard.loft");
    let src = r#"
enum Item {
  INone,
  IInt { n: integer },
  IText { s: text },
  IList { xs: vector<Item> },
  IMap { pairs: vector<Pair> },
}
struct Pair { k: Item, v: Item }
struct Res { value: Item, next: integer, ok: boolean }

fn dec_one(b: vector<u8>, pos: integer) -> Res {
  if pos + 1 >= len(b) { return Res { value: INone, next: pos, ok: false }; }
  tag = b[pos] ?? 0;
  arg = b[pos + 1] ?? 0;
  at = pos + 2;
  if tag == 1 {
    if at + arg > len(b) { return Res { value: INone, next: pos, ok: false }; }
    return Res { value: IText { s: text_from_byte_range(b, at, at + arg) }, next: at + arg, ok: true };
  }
  if tag == 2 {
    xs: vector<Item> = [];
    p = at;
    aok = true;
    for _ in 0..arg {
      sub = dec_one(b, p);
      if !sub.ok { aok = false; break; }
      xs += [sub.value];
      p = sub.next;
    }
    if !aok { return Res { value: INone, next: pos, ok: false }; }
    return Res { value: IList { xs: xs }, next: p, ok: true };
  }
  if tag == 3 {
    pairs: vector<Pair> = [];
    p = at;
    mok = true;
    for _ in 0..arg {
      kd = dec_one(b, p);
      if !kd.ok { mok = false; break; }
      vd = dec_one(b, kd.next);
      if !vd.ok { mok = false; break; }
      pairs += [Pair { k: kd.value, v: vd.value }];
      p = vd.next;
    }
    if !mok { return Res { value: INone, next: pos, ok: false }; }
    return Res { value: IMap { pairs: pairs }, next: p, ok: true };
  }
  return Res { value: INone, next: pos, ok: false };
}

fn summary(r: Res) -> text {
  if !r.ok { return "err"; }
  match r.value {
    IList { xs } => { return "list:{len(xs)}"; },
    IMap { pairs } => { return "map:{len(pairs)}"; },
    IText { s } => { return "txt:{s}"; },
    IInt { n } => { return "int:{n}"; },
    INone => { return "none"; }
  }
}

fn main() {
  ok_list: vector<u8> = [2, 2, 1, 3, 97 as u8, 98 as u8, 99 as u8, 1, 2, 120 as u8, 121 as u8];
  bad_list: vector<u8> = [2, 3, 1, 2, 97 as u8, 98 as u8, 1, 9, 99 as u8];
  ok_map: vector<u8> = [3, 2, 1, 1, 107 as u8, 1, 2, 118 as u8, 49 as u8, 1, 1, 113 as u8, 1, 2, 118 as u8, 50 as u8];
  // Fails on the SECOND call (`vd`) of entry 2 after `kd` placed heap text "key2" into the element:
  bad_map_vd: vector<u8> = [3, 2, 1, 1, 107 as u8, 1, 1, 118 as u8, 1, 4, 107 as u8, 101 as u8, 121 as u8, 50 as u8, 1, 9, 120 as u8];
  println("{summary(dec_one(ok_list, 0))} {summary(dec_one(bad_list, 0))} {summary(dec_one(ok_map, 0))} {summary(dec_one(bad_map_vd, 0))}");
}
"#;
    fa::write(&file, src).expect("write program");

    let dev_c = dir.join("dev.c");
    let ship_c = dir.join("ship.c");
    let emit_dev = loft::platform::process::harness_command(loft)
        .env("LOFT_TRACE_DESTINATION", "1")
        .env("LOFT_NO_TRANSIENT", "1")
        .arg("--emit-c")
        .arg(&dev_c)
        .arg(&file)
        .output()
        .expect("emit dev C");
    assert!(
        emit_dev.status.success(),
        "{}",
        String::from_utf8_lossy(&emit_dev.stderr)
    );
    let trace = String::from_utf8_lossy(&emit_dev.stderr);
    assert!(
        trace.contains("destination: n_dec_one builds 1 call(s) of n_dec_one")
            && trace.contains("destination: n_dec_one builds 2 call(s) of n_dec_one"),
        "expected both 1-call list and 2-call map early-exit loops admitted by R-Destination, got:\n{trace}"
    );
    let dev_unit = fa::read_to_string(&dev_c).expect("read dev C");
    assert!(
        dev_unit.contains("#define LOFT_MAX_CALL_DEPTH"),
        "checked --emit-c unit must keep LOFT_MAX_CALL_DEPTH"
    );

    let emit_ship = loft::platform::process::harness_command(loft)
        .env("LOFT_RELEASE_PASS_PROBE", "1")
        .arg("--emit-c")
        .arg(&ship_c)
        .arg(&file)
        .output()
        .expect("emit ship C");
    assert!(
        emit_ship.status.success(),
        "{}",
        String::from_utf8_lossy(&emit_ship.stderr)
    );
    let ship_unit = fa::read_to_string(&ship_c).expect("read ship C");
    assert!(
        !ship_unit.contains("#define LOFT_MAX_CALL_DEPTH"),
        "LOFT_RELEASE_PASS_PROBE=1 --emit-c must emit shipped unit without LOFT_MAX_CALL_DEPTH"
    );

    let want = "list:2 err map:2 err\n";
    for (label, args, no_tr, no_dest) in [
        ("interpret", &["--interpret"][..], false, false),
        ("native-default", &["--native-c"][..], false, false),
        ("native-dest-on", &["--native-c"][..], true, false),
        ("native-dest-off", &["--native-c"][..], true, true),
    ] {
        let mut cmd = loft::platform::process::harness_command(loft);
        cmd.env("LOFT_NO_CACHE", "1")
            .env("LOFT_NATIVE_LEAK_CHECK", "1")
            .env("LOFT_STRICT_STORES", "1");
        if no_tr {
            cmd.env("LOFT_NO_TRANSIENT", "1");
        }
        if no_dest {
            cmd.env("LOFT_NO_DESTINATION", "1");
        }
        let out = cmd.args(args).arg(&file).output().expect("run loft");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success() && stdout == want && !stderr.contains("[strict-store]"),
            "{label} failed (exit {:?}): stdout={stdout:?}\nstderr={stderr}",
            out.status
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-R-WorkPark`'s bind clause: a local that takes a work text's buffer at
/// `@FR-R-BufferReturn`'s bind (`out = body(n)`, `body` answering its work buffer) parks that
/// buffer at its release instead of freeing it, so the next call does not grow the text again
/// from nothing.  The values are the same either way — three calls of different lengths, the
/// shorter after the longer.
#[test]
fn a_local_bound_to_a_work_buffer_parks_it_at_its_release() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let dir = scratch("bind_park");
    let file = dir.join("bind.loft");
    fa::write(
        &file,
        "fn body(n: integer) -> text {\n\
           out = \"\";\n\
           for i in 0..n { out = out + \"{i}\"; }\n\
           out\n\
         }\n\
         fn count_of(n: integer) -> integer {\n\
           out = body(n);\n\
           size(out)\n\
         }\n\
         fn main() { println(\"{count_of(5)} {count_of(12)} {count_of(3)}\"); }\n",
    )
    .expect("write program");
    let c = dir.join("bind.c");
    let emitted = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .arg("--emit-c")
        .arg(&c)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emitted.status.success(),
        "{}",
        String::from_utf8_lossy(&emitted.stderr)
    );
    let text = fa::read_to_string(&c).expect("read the C");
    let mut at = None;
    let mut pos = 0;
    for line in text.split_inclusive('\n') {
        if line.contains(" n_count_of__fr(") && line.trim_end().ends_with('{') {
            at = Some(pos);
            break;
        }
        pos += line.len();
    }
    let at = at.expect("n_count_of has no body");
    let end = text[at..].find("\n}\n").map_or(text.len(), |e| at + e);
    let body = &text[at..end];
    let bound = |l: &&str| l.contains("_out);") && !l.contains("__work");
    assert!(
        body.lines()
            .filter(bound)
            .any(|l| l.contains("loft_wpark_put(cx, &loft_wp_n_count_of_")),
        "the bound local parks the work text's buffer:\n{body}"
    );
    assert!(
        !body
            .lines()
            .filter(bound)
            .any(|l| l.contains("loft_text_free(")),
        "the bound local is never freed:\n{body}"
    );
    let exe = dir.join("bind");
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-O2"])
        .arg(&c)
        .arg("-o")
        .arg(&exe)
        .arg("-lm")
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let out = loft::platform::process::harness_command(&exe)
        .output()
        .expect("run");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "5 14 3\n");
}

/// `@FR-R-Base`'s counter clause for a WRITE (@C178): in `for i in 0..len(v)` with `v` held for
/// the loop, `v[i] = …` writes through the proven put, as `v[i]` reads through the proven read.
/// A range over ANOTHER vector's length proves nothing about `v`, so that write keeps its test
/// and ignores the indices past `v`'s end — except in the stretch `(R-Base)`'s split clause
/// proves: split, the write below `len(v)` is the proven put and the rest keeps its test
/// (`other`); unsplit (`LOFT_NO_COUNTER_SPLIT`), every write keeps it.  Each program's answer
/// is hand-computed.
#[test]
fn a_counter_write_inside_its_vector_takes_no_index_test() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let dir = scratch("counter_write");
    let other = "fn main() { v = [1, 2]; w = [5, 5, 5, 5]; for i in 0..len(w) { v[i] = 7; } \
                 println(\"{v} {len(v)}\"); }\n";
    let cases = [
        (
            "own",
            "fn main() { v = [9, 9, 9, 9]; for i in 0..len(v) { v[i] = i * 2 + 1; } println(\"{v}\"); }\n",
            true,
            "[1,3,5,7]\n",
            false,
        ),
        ("other", other, true, "[7,7] 2\n", false),
        ("other-unsplit", other, false, "[7,7] 2\n", true),
    ];
    for (name, src, proven, want, unsplit) in cases {
        let file = dir.join(format!("{name}.loft"));
        fa::write(&file, src).expect("write program");
        let c = dir.join(format!("{name}.c"));
        let mut emit = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
        if unsplit {
            emit.env("LOFT_NO_COUNTER_SPLIT", "1");
        }
        let emitted = emit
            .arg("--emit-c")
            .arg(&c)
            .arg(&file)
            .output()
            .expect("run loft --emit-c");
        assert!(
            emitted.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&emitted.stderr)
        );
        let text = fa::read_to_string(&c).expect("read the C");
        assert_eq!(
            text.contains("loft_vh_put_int(cx, h"),
            proven,
            "{name}: the write is {}proven",
            if proven { "" } else { "not " }
        );
        let exe = dir.join(name);
        let cc = loft::platform::process::harness_command("cc")
            .args(["-std=c11", "-O2"])
            .arg(&c)
            .arg("-o")
            .arg(&exe)
            .arg("-lm")
            .output()
            .expect("run cc");
        assert!(
            cc.status.success(),
            "{}",
            String::from_utf8_lossy(&cc.stderr)
        );
        let out = loft::platform::process::harness_command(&exe)
            .output()
            .expect("run");
        assert_eq!(String::from_utf8_lossy(&out.stdout), want, "{name}");
    }
}

/// `@FR-R-InlineLeaf`'s lambda clause: the native live tier keeps its program open (live
/// reload), and still inlines a lambda literal into the one function that writes it, so
/// `v.map(|x| …)` and `v.filter(|x| …)` cost their comprehension there instead of a framed call
/// per element.  `LOFT_NO_INLINE_OPEN_LAMBDA=1` keeps the calls: the falsifier.
#[test]
fn the_native_live_tier_inlines_a_lambda_literal_into_its_function() {
    let dir = scratch("open_lambda");
    let file = dir.join("lam.loft");
    fa::write(
        &file,
        "fn main() {\n\
           v: vector<integer> = [1, 2, 3, 4];\n\
           w = v.map(|x| { x * 2 });\n\
           f = v.filter(|x| { x % 2 == 0 });\n\
           println(\"{w} {f}\");\n\
         }\n",
    )
    .expect("write program");
    let emit = |off: bool| {
        let c = dir.join(if off { "lam_off.c" } else { "lam.c" });
        let mut cmd = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
        cmd.arg("--native-c")
            .arg("--native-emit")
            .arg(&c)
            .arg(&file)
            .env("LOFT_NO_CACHE", "1");
        if off {
            cmd.env("LOFT_NO_INLINE_OPEN_LAMBDA", "1");
        }
        let out = cmd.output().expect("run loft --native-c --native-emit");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = fa::read_to_string(&c).expect("read the unit");
        let body_fn = reached_body(&text, "n_main");
        let at = definition_of(&text, &body_fn).expect("n_main's body is written");
        let end = text[at..].find("\n}\n").map_or(text.len(), |e| at + e);
        text[at..end].contains("n___lambda_main_")
    };
    assert!(
        !emit(false),
        "the open native tier still calls a lambda literal from n_main"
    );
    assert!(
        emit(true),
        "LOFT_NO_INLINE_OPEN_LAMBDA=1 should keep the lambda calls"
    );
}

/// `@FR-I-Item`: a generic body's loop item typed by a type variable is not split.  The
/// instances clone the body, so a split there reached an instance at `text` as a `__cur_` step
/// copy of each element that nothing freed (16 bytes per walk under valgrind, interpreter and C
/// alike).  The record instances walk as the generic body always did.
#[test]
fn a_generic_loop_at_text_takes_no_step_copy() {
    let dir = scratch("generic_text_item");
    let file = dir.join("keep.loft");
    fa::write(
        &file,
        "fn keep<T>(v: vector<T>, f: fn(T) -> boolean) -> vector<T> { v.filter(f) }\n\
         fn main() {\n\
           t = [\"p\", \"qq\"];\n\
           println(\"{keep(t, |x| { len(x) > 1 })}\");\n\
         }\n",
    )
    .expect("write program");
    let c = dir.join("keep.c");
    let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .arg("--emit-c")
        .arg(&c)
        .arg(&file)
        .env("LOFT_NO_CACHE", "1")
        .output()
        .expect("run loft --emit-c");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = fa::read_to_string(&c).expect("read the unit");
    let body_fn = reached_body(&text, "i_4text_n_keep");
    let at = definition_of(&text, &body_fn).expect("the text instance is written");
    let end = text[at..].find("\n}\n").map_or(text.len(), |e| at + e);
    assert!(
        // The step variable is `v<n>___cur`; `__cursor_vector` is the call that starts the walk.
        !text[at..end]
            .match_indices("__cur")
            .any(|(i, _)| !text[at + i..].starts_with("__cursor")),
        "the instance at text copies each element into a step variable"
    );
}

/// A `single` element write goes through the held header as a `float` one does: at a range
/// counter inside its vector the proven put (`loft_vh_put_single`), elsewhere the checked one
/// (`loft_vh_set_single…`) — never a record reference and the store's own setter, which made
/// `v[i] = v[i] * a + b` 2.3x slower in `single` than in `float`.  Values hand-computed:
/// `[1,2,3,4] * 0.5 + 0.25` is `[0.75,1.25,1.75,2.25]`; the other-length loop writes indices
/// 0 and 1 of a two-element vector and ignores 2 and 3.
#[test]
fn a_single_element_write_is_a_held_store() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let dir = scratch("single_store");
    let file = dir.join("single.loft");
    fa::write(
        &file,
        "fn scale(v: vector<single>, a: single, b: single) { for i in 0..len(v) { v[i] = v[i] * a + b; } }\n\
         fn other(v: vector<single>, w: vector<single>) { for i in 0..len(w) { v[i] = 7.5f; } }\n\
         fn main() {\n\
           v: vector<single> = [1.0f, 2.0f, 3.0f, 4.0f]; scale(v, 0.5f, 0.25f);\n\
           u: vector<single> = [1.0f, 2.0f]; w: vector<single> = [0.0f; 4]; other(u, w);\n\
           println(\"{v} {u} {len(u)}\");\n\
         }\n",
    )
    .expect("write program");
    let c = dir.join("single.c");
    let emitted = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .arg("--emit-c")
        .arg(&c)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emitted.status.success(),
        "{}",
        String::from_utf8_lossy(&emitted.stderr)
    );
    let text = fa::read_to_string(&c).expect("read the C");
    assert!(
        text.contains("loft_vh_put_single(cx, h"),
        "the counter write is the proven held store"
    );
    assert!(
        text.contains("loft_vh_set_single"),
        "the other-length write is the checked held store"
    );
    assert!(
        !text.contains("loft_set_single_at(cx, t"),
        "no single element write goes through a record reference"
    );
    let exe = dir.join("single");
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-O2"])
        .arg(&c)
        .arg("-o")
        .arg(&exe)
        .arg("-lm")
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let out = loft::platform::process::harness_command(&exe)
        .output()
        .expect("run");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "[0.75,1.25,1.75,2.25] [7.5,7.5] 2\n"
    );
}

/// `@FR-L-CapKeep`: the kept-record hand-over is emitted only for a closure built in a loop.
/// Only such a site builds twice in one frame, so only its records coexist; for a site built
/// once the displaced record and every taker are one record, and the hand-over is dead code
/// that grew with the frame's fn-refs times their rebinds (a closure test's C doubled and its
/// compile time rose tenfold).  `LOFT_NO_LOOP_ONLY_HANDOVER=1` emits it for every site: the
/// falsifier.
#[test]
fn a_closure_built_outside_a_loop_takes_no_kept_record_handover() {
    let dir = scratch("handover_loop_only");
    let file = dir.join("keep.loft");
    fa::write(
        &file,
        "struct E { a: integer }\n\
         fn write_through(out: &fn() -> integer) {\n\
           d: E = E { a: 88 };\n\
           out = fn() -> integer { d.a };\n\
         }\n\
         fn main() {\n\
           c: E = E { a: 99 };\n\
           g: fn() -> integer = fn() -> integer { c.a };\n\
           write_through(g);\n\
           k: E = E { a: 7 };\n\
           f: fn() -> integer = fn() -> integer { k.a };\n\
           f = fn() -> integer { 100 + k.a };\n\
           println(\"{g()} {f()}\");\n\
         }\n",
    )
    .expect("write program");
    let emit = |handover_everywhere: bool| {
        let c = dir.join(if handover_everywhere {
            "all.c"
        } else {
            "loop.c"
        });
        let mut cmd = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
        cmd.arg("--emit-c")
            .arg(&c)
            .arg(&file)
            .env("LOFT_NO_CACHE", "1");
        if handover_everywhere {
            cmd.env("LOFT_NO_LOOP_ONLY_HANDOVER", "1");
        }
        let out = cmd.output().expect("run loft --emit-c");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        fa::read_to_string(&c).expect("read the unit")
    };
    assert!(
        !emit(false).contains("___kept"),
        "a closure built once per frame takes the kept-record hand-over"
    );
    assert!(
        emit(true).contains("___kept"),
        "the falsifier: with the hand-over at every site the frame names a kept view"
    );
}

/// `@FR-L-CapKeep`: a kept-record hand-over names only the fn-refs that can hold the record.
/// `a`, `b`, `d` and `y` hold closures built ahead of the loop, never the one it builds, so neither
/// their binds nor the binds of `found` and `g` ask about them.  Asked of every fn-ref, the code
/// grew with their number squared times the captures, and MSVC passed its compile limit on one
/// function.  `LOFT_NO_HELD_RECORDS=1` asks every one: the falsifier.
#[test]
fn a_kept_record_handover_asks_only_the_names_that_can_hold_the_record() {
    let dir = scratch("handover_held");
    let file = dir.join("chosen.loft");
    fa::write(
        &file,
        "fn chosen(k: integer, c: boolean) -> fn(integer) -> integer {\n\
           found = fn(q: integer) -> integer { q };\n\
           a = fn(q: integer) -> integer { q + k };\n\
           b = fn(q: integer) -> integer { q * k };\n\
           d = fn(q: integer) -> integer { q - k };\n\
           y = if c { b } else { d };\n\
           n = y(1);\n\
           for i in 0..3 {\n\
             g = fn(q: integer) -> integer { a(q) * 10 + n + i };\n\
             if i == 1 { found = g; }\n\
           }\n\
           found\n\
         }\n\
         fn main() { f = chosen(4, true); println(\"{f(3)}\"); }\n",
    )
    .expect("write program");
    let views = |every_name: bool| {
        let c = dir.join(if every_name { "all.c" } else { "held.c" });
        let mut cmd = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
        cmd.arg("--emit-c")
            .arg(&c)
            .arg(&file)
            .env("LOFT_NO_CACHE", "1");
        if every_name {
            cmd.env("LOFT_NO_HELD_RECORDS", "1");
        }
        let out = cmd.output().expect("run loft --emit-c");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = fa::read_to_string(&c).expect("read the unit");
        let mut names: Vec<&str> = text
            .match_indices("___kept")
            .map(|(at, _)| {
                let from = text[..at]
                    .rfind(|ch: char| !ch.is_ascii_digit())
                    .unwrap_or(0);
                &text[from..at]
            })
            .collect();
        names.sort_unstable();
        names.dedup();
        names.len()
    };
    assert_eq!(views(false), 2, "one kept view each for `found` and `g`");
    assert_eq!(views(true), 6, "the falsifier: every fn-ref is asked");
}

/// The lowering census reads only what the C writer emitted: a writer attempt it declines (here
/// `make_db`'s transient twin, which cannot hold `OpReplaceKeyed`) leaves no `LOFT_TRACE_BIND_C`
/// rows (`Cx::trace_attempt`).  Its rows for the statements it reached used to stay, so line
/// `Db { … }` read R3, R3, B0 against the interpreter's R3, B0 and the census paired B0 with
/// the stray R3.  Falsified by writing the rows straight through inside an attempt: the
/// repeated R3 row comes back.
#[test]
fn a_declined_writer_attempt_leaves_no_bind_trace_rows() {
    let dir = scratch("trace_attempt");
    let file = dir.join("mk.loft");
    fa::write(
        &file,
        "struct ES { k: text, v: integer }\n\
         struct EH { k: text, v: integer }\n\
         struct EI { k: text, v: integer }\n\
         struct EV { k: text, v: integer }\n\
         struct Db { tag: text, by_sorted: sorted<ES[k]>, by_hash: hash<EH[k]>, by_index: index<EI[k]>, vec: vector<EV> }\n\
         fn make_sorted() -> sorted<ES[k]> { [ES { k: \"b\", v: 20 }, ES { k: \"a\", v: 10 }] }\n\
         fn make_hash() -> hash<EH[k]> { [EH { k: \"b\", v: 20 }, EH { k: \"a\", v: 10 }] }\n\
         fn make_index() -> index<EI[k]> { [EI { k: \"b\", v: 20 }, EI { k: \"a\", v: 10 }] }\n\
         fn make_db() -> Db {\n\
           Db { tag: \"live\", by_sorted: make_sorted(), by_hash: make_hash(), by_index: make_index(), vec: [EV { k: \"x\", v: 7 }] }\n\
         }\n\
         fn main() {\n\
           db = make_db();\n\
           println(\"{db.tag} {len(db.vec)}\");\n\
         }\n",
    )
    .expect("write program");
    let trace = dir.join("bind_c.tsv");
    let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .arg("--native-c")
        .arg(&file)
        .env("LOFT_NO_CACHE", "1")
        .env("LOFT_TRACE_BIND_C", &trace)
        .output()
        .expect("run loft --native-c");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "live 1\n");
    let text = fa::read_to_string(&trace).expect("read the trace");
    let mut seen = std::collections::HashMap::new();
    for row in text.lines().filter(|l| l.starts_with("n_make_db\t")) {
        *seen.entry(row.to_string()).or_insert(0) += 1;
    }
    assert!(!seen.is_empty(), "the trace names make_db's binds:\n{text}");
    let repeated: Vec<&String> = seen
        .iter()
        .filter(|(_, n)| **n > 1)
        .map(|(r, _)| r)
        .collect();
    assert!(
        repeated.is_empty(),
        "a declined attempt's rows stayed in the trace: {repeated:?}"
    );
}

/// `--emit-c-lines` writes the unit `--emit-c` writes, with a `#line` before each statement
/// that has a loft line: the code is the same text, so a build of either is the same program,
/// and only the marked one's debug information names the loft source.
#[test]
fn a_unit_with_loft_lines_is_the_plain_unit_plus_its_line_markers() {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch("emit-lines");
    let file = dir.join("lines.loft");
    fa::write(
        &file,
        "fn twice(t: text) -> text {\n  \"{t}{t}\"\n}\n\
         fn main() {\n  v = [for i in 0..3 { twice(\"{i}\") }];\n  \
         for s in v {\n    println(s);\n  }\n}\n",
    )
    .expect("write program");
    let emit = |out: &std::path::Path, lines: bool| {
        let mut cmd = loft::platform::process::harness_command(loft);
        cmd.arg("--emit-c").arg(out);
        if lines {
            cmd.arg("--emit-c-lines");
        }
        let run = cmd.arg(&file).output().expect("run loft --emit-c");
        assert!(
            run.status.success(),
            "the program is carried: {}",
            String::from_utf8_lossy(&run.stderr)
        );
        fa::read_to_string(out).expect("read the unit")
    };
    let plain = emit(&dir.join("plain.c"), false);
    let marked = emit(&dir.join("marked.c"), true);
    assert!(
        marked
            .lines()
            .any(|l| l.starts_with("#line 2 ") && l.contains("lines.loft")),
        "the marked unit names line 2 of the program"
    );
    assert!(
        !plain.lines().any(|l| l.starts_with("#line ")),
        "the plain unit carries no line marker"
    );
    let unmarked: String = marked
        .lines()
        .filter(|l| !l.starts_with("#line "))
        .flat_map(|l| [l, "\n"])
        .collect();
    assert_eq!(
        unmarked, plain,
        "without its markers the marked unit is the plain unit"
    );
    // The flag marks a unit `--emit-c` writes: alone it is refused, and writes nothing.
    let alone = loft::platform::process::harness_command(loft)
        .arg("--emit-c-lines")
        .arg(&file)
        .output()
        .expect("run loft --emit-c-lines");
    assert_eq!(alone.status.code(), Some(2), "the flag alone is refused");
    assert!(
        String::from_utf8_lossy(&alone.stderr).contains("--emit-c <out.c>"),
        "the refusal names the flag it belongs to"
    );
}

/// Emit `src` as C, compile it with `flags` and run it with `args`: its standard output.
fn c_run(name: &str, src: &str, flags: &[&str], args: &[&str]) -> (String, String) {
    let loft = env!("CARGO_BIN_EXE_loft");
    let dir = scratch(name);
    let file = dir.join(format!("{name}.loft"));
    fa::write(&file, src).expect("write program");
    let c = dir.join(format!("{name}.c"));
    let emit = loft::platform::process::harness_command(loft)
        .arg("--emit-c")
        .arg(&c)
        .arg(&file)
        .output()
        .expect("run loft --emit-c");
    assert!(
        emit.status.success(),
        "{name} is carried: {}",
        String::from_utf8_lossy(&emit.stderr)
    );
    let exe = dir.join(format!("{name}-{}", flags.len()));
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=gnu11", "-O2"])
        .args(flags)
        .arg(&c)
        .arg("-o")
        .arg(&exe)
        .arg("-lm")
        .args(loft::platform::c_thread_link_args())
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "{name}: cc rejected the C:\n{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let out = loft::platform::process::harness_command(&exe)
        .args(args)
        .current_dir(&dir)
        .output()
        .expect("run the C program");
    assert!(out.status.success(), "{name}: the C program failed");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        fa::read_to_string(&c).expect("read the unit"),
    )
}

/// plans/244 C2's sanitizer clause: the context's kept blocks (`loft_keep_take` /
/// `loft_keep_give`, `loft_text.h`) are off wherever a read of a freed buffer must be reported —
/// under AddressSanitizer, `-DLOFT_POISON`, `-DLOFT_NO_TEXT_POOL` and `-DLOFT_NO_KEEP` — so a
/// block given back is freed, not held for the next taker.  The plain build is the positive
/// control: there the block is kept and the next take is served by it.  Under ASan a read of
/// the given-back block must be reported as a heap use after free.
///
/// @falsified-at: 5dd6a246bd + this change — by hand: with `LOFT_KEEP_OFF` no longer defined
/// under `LOFT_TP_OFF` (the sanitizer and poison builds), the test fails at its first switched
/// build: `-DLOFT_POISON: kept 1 same 1`.
#[test]
fn a_kept_block_is_freed_where_a_read_after_free_must_be_reported() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let mut c = String::new();
    for part in [
        include_str!("../src/c/loft_os.h"),
        include_str!("../src/c/loft_width.h"),
        include_str!("../src/c/loft_cc.h"),
        include_str!("../src/c/loft_cx.h"),
        include_str!("../src/c/loft_text.h"),
        include_str!("../src/c/loft_store.h"),
        include_str!("../src/c/loft_rt.h"),
    ] {
        c.push_str(part);
    }
    c.push_str(
        r#"
static void loft_init(loft_cx *cx) { (void) cx; }

int main(int argc, char **argv) {
    (void) argv;
    loft_cx *cx = &loft_main_cx;
    size_t got = 0;
    char *a = (char *) loft_keep_take(cx, 8192, &got);
    memset(a, 'x', got);
    loft_keep_give(cx, a, got);
    unsigned kept = cx->keep_n;
    if (argc > 1) {
        /* the read a sanitizer build must report */
        volatile char ch = a[100];
        printf("read %d\n", (int) ch);
        return 0;
    }
    char *b = (char *) loft_keep_take(cx, 8192, &got);
    printf("kept %u same %d\n", kept, b == a);
    loft_keep_give(cx, b, got);
    loft_keep_end(cx);
    return 0;
}
"#,
    );
    let dir = scratch("keep-off");
    let src = dir.join("keep.c");
    fa::write(&src, &c).expect("write C");
    let build = |name: &str, flags: &[&str]| {
        let exe = dir.join(name);
        let cc = loft::platform::process::harness_command("cc")
            .args(["-std=c11", "-O1", "-g", "-Wno-unused-function", "-pthread"])
            .args(flags)
            .arg(&src)
            .arg("-o")
            .arg(&exe)
            .arg("-lm")
            .output()
            .expect("run cc");
        assert!(
            cc.status.success(),
            "cc rejected the {name} build:\n{}",
            String::from_utf8_lossy(&cc.stderr)
        );
        exe
    };
    let answer = |exe: &std::path::Path| {
        let run = loft::platform::process::harness_command(exe)
            .output()
            .expect("run");
        assert!(run.status.success(), "{}", exe.display());
        String::from_utf8_lossy(&run.stdout).trim().to_string()
    };
    assert_eq!(answer(&build("plain", &[])), "kept 1 same 1", "the control");
    for (name, flag) in [
        ("poison", "-DLOFT_POISON"),
        ("nopool", "-DLOFT_NO_TEXT_POOL"),
        ("nokeep", "-DLOFT_NO_KEEP"),
    ] {
        let out = answer(&build(name, &[flag]));
        assert!(out.starts_with("kept 0 "), "{flag}: {out}");
    }
    if have_asan(&dir) {
        let exe = build("asan", &["-fsanitize=address", "-fno-omit-frame-pointer"]);
        let run = loft::platform::process::harness_command(&exe)
            .arg("read")
            .env("ASAN_OPTIONS", "detect_leaks=0")
            .output()
            .expect("run asan");
        let err = String::from_utf8_lossy(&run.stderr);
        assert!(
            !run.status.success() && err.contains("heap-use-after-free"),
            "ASan did not report the read of a given-back block:\n{err}"
        );
    }
}

/// plans/244 C3: a `par` loop's parts are kept by the context that starts it, and a row's text
/// result is a view of a slab its worker filled, given back when the rows' buffer is dropped
/// (`loft_par_text_in`, `loft_slab_back`).  The program crosses what the slab must survive: a
/// `par` loop nested in the reading loop of another (its drop gives back only its own texts),
/// a `par` inside each worker (`@FR-C-Nest`), texts past the text pool's 4 KiB, empty texts,
/// one thread and four, three rounds so every kept part is reused — and each answer is the
/// sequential one (`@FR-C-Det`).  Run plain, under AddressSanitizer (the kept blocks off, so a
/// text read after its slab went back is reported), ThreadSanitizer and `-DLOFT_POISON`.
///
/// Hand-computed: of `0..40`, the 8 multiples of 5 are empty, the 11 other multiples of 3 are
/// `4100 + i` bytes (45,328 together) and the other 21 are `w{i + salt}`, 58 bytes together at
/// salts 0 and 1 and 59 at 2 — `one` is 45,386, 45,386, 45,387; `total` adds the 40 rows again
/// at salt 100 twice over and the `nested` texts, `n{inner}:` before each row.
///
/// @falsified-at: cbc69223c0 + this change — by hand: with `loft_slab_back` giving back every
/// block, not only those above the mark, the inner loop's drop gives back the outer rows' texts,
/// the next loop's slab reuses the block, and the plain build already answers `0 181829 …`.
#[test]
fn a_par_loops_text_results_outlive_a_nested_loop_and_its_parts_are_kept() {
    if !have_cc() {
        return;
    }
    let src = "fn word(i: integer, salt: integer) -> text {\n\
        \x20 if i % 5 == 0 { return \"\"; }\n\
        \x20 if i % 3 == 0 {\n    r = \"\";\n    for _ in 0..(4100 + i) { r += \"x\"; }\n    return r;\n  }\n\
        \x20 \"w{i + salt}\"\n}\n\
        fn inner(i: integer) -> integer {\n  v = [1, 2, 3, 4];\n  acc = 0;\n  \
          for x in v par(s = word(x, i), 2) { acc += len(s); }\n  acc\n}\n\
        fn nested(i: integer, salt: integer) -> text { \"n{inner(i)}:{word(i, salt)}\" }\n\
        fn main() {\n  vals: vector<integer> = [];\n  for k in 0..40 { vals += [k]; }\n  \
          for round in 0..3 {\n    total = 0;\n    seen = 0;\n    firsts = \"\";\n    \
            for x in vals par(t = word(x, round), 4) {\n      total += len(t);\n      \
              if seen < 3 { firsts += \"{t}|\"; }\n      seen += 1;\n      \
              if seen == 10 { for y in vals par(w = word(y, 100), 3) { total += len(w) * 2; } }\n    }\n    \
            for x in vals par(t = nested(x, round), 4) { total += len(t); }\n    \
            one = 0;\n    for x in vals par(t = word(x, round), 1) { one += len(t); }\n    \
            println(\"{round} {total} {one} {firsts}\");\n  }\n}\n";
    let want = "0 181836 45386 |w1|w2|\n1 181836 45386 |w2|w3|\n2 181838 45387 |w3|w4|\n";
    let (out, unit) = c_run("par-slab", src, &[], &[]);
    assert_eq!(out, want, "plain");
    assert!(
        unit.contains("loft_par_text_in(cx, "),
        "a text result goes through the slab"
    );
    let dir = scratch("par-slab-probe");
    let mut builds: Vec<(&str, Vec<&str>)> = vec![("poison", vec!["-DLOFT_POISON"])];
    if have_asan(&dir) {
        builds.push((
            "asan",
            vec!["-fsanitize=address", "-fno-omit-frame-pointer"],
        ));
    }
    fa::write(dir.join("tsan.c"), "int main(void) { return 0; }\n").expect("write probe");
    if loft::platform::process::harness_command("cc")
        .arg("-fsanitize=thread")
        .arg(dir.join("tsan.c"))
        .arg("-o")
        .arg(dir.join("tsan"))
        .output()
        .is_ok_and(|o| o.status.success())
        && loft::platform::process::harness_command(dir.join("tsan"))
            .output()
            .is_ok_and(|o| o.status.success())
    {
        builds.push(("tsan", vec!["-fsanitize=thread"]));
    }
    for (name, flags) in builds {
        let (out, _) = c_run(&format!("par-slab-{name}"), src, &flags, &[]);
        assert_eq!(out, want, "{name}");
    }
}

/// plans/244 C1 and C2: a call's scratch is in its frame up to a bound — a split table's 32
/// pieces, a struct parse's 8 frames, a prepend's 256 bytes, a `#c` text argument's 512 — and a
/// buffer past it comes from the context's kept blocks, at the block's real size.  Each case
/// runs just below, at and past its bound, three times over, so the later rounds are served by
/// blocks the first ones gave back; the answers are hand-computed, with the kept blocks on and
/// with them off (`-DLOFT_POISON` turns them off, as it turns off the text pool).
#[test]
fn a_scratch_past_its_frame_room_and_a_kept_block_answer_as_the_heap_did() {
    if !have_cc() {
        return;
    }
    let src = "pub fn c_strlen(s: text) -> integer;   #c \"strlen\" \"size_t(const char*)\"\n\
        struct N1 { x: integer, n: N2 }\n struct N2 { x: integer, n: N3 }\n\
        struct N3 { x: integer, n: N4 }\n struct N4 { x: integer, n: N5 }\n\
        struct N5 { x: integer, n: N6 }\n struct N6 { x: integer, n: N7 }\n\
        struct N7 { x: integer, n: N8 }\n struct N8 { x: integer, n: N9 }\n\
        struct N9 { x: integer, n: N10 }\n struct N10 { x: integer }\n\
        pub enum Op { Ins { pub at: integer, pub str: text }, Del { pub from: integer } }\n\
        fn reps(k: integer) -> text {\n  r = \"\";\n  for _ in 0..k { r += \"a\"; }\n  return r;\n}\n\
        fn pieces(k: integer) -> text {\n  r = \"\";\n  for i in 0..k {\n    if i > 0 { r += \",\"; }\n    r += \"p{i}\";\n  }\n  return r;\n}\n\
        fn split_ends(t: text) -> text {\n  parts = t.split(',');\n  return \"{len(parts)}:{parts[0]}:{parts[-1]}\";\n}\n\
        fn grp(k: integer, base: integer) -> vector<Op> {\n  ops: vector<Op> = [];\n  \
          for i in 0..k { ops += [Ins { at: base + i, str: \"s{base + i}\" }]; }\n  ops\n}\n\
        fn at_of(o: Op) -> integer {\n  if o is Ins { at } { return at; }\n  -1\n}\n\
        fn prepend(k: integer) -> text {\n  result: vector<Op> = [];\n  for round in 0..2 {\n    \
          g = grp(if round == 0 { 3 } else { k }, if round == 0 { 1000 } else { 0 });\n    \
          tmp: vector<Op> = [];\n    tmp += g;\n    tmp += result;\n    result = tmp;\n  }\n  \
          return \"{len(result)}:{at_of(result[0])}:{at_of(result[k - 1])}:{at_of(result[k])}:{at_of(result[-1])}\";\n}\n\
        fn nest(depth: integer, k: integer) -> text {\n  \
          if k == depth { return \"{{\\\"x\\\":{k}}}\"; }\n  \
          return \"{{\\\"x\\\":{k},\\\"n\\\":\" + nest(depth, k + 1) + \"}}\";\n}\n\
        fn main() {\n  for _ in 0..3 {\n    \
          for k in [0, 511, 512, 513, 9000] { println(\"strlen {k} {c_strlen(reps(k))}\"); }\n    \
          for k in [31, 32, 33, 65, 700] { println(\"split {k} {split_ends(pieces(k))}\"); }\n    \
          for k in [1, 33, 200] { println(\"prepend {k} {prepend(k)}\"); }\n    \
          v = N1.parse(nest(10, 1));\n    \
          println(\"nest {v.x} {v.n.x} {v.n.n.n.n.n.n.n.n.x} {v.n.n.n.n.n.n.n.n.n.x}\");\n  }\n}\n";
    let mut want = String::new();
    for _ in 0..3 {
        for k in [0, 511, 512, 513, 9000] {
            let _ = writeln!(want, "strlen {k} {k}");
        }
        for k in [31, 32, 33, 65, 700] {
            let _ = writeln!(want, "split {k} {k}:p0:p{}", k - 1);
        }
        for k in [1, 33, 200] {
            let _ = writeln!(want, "prepend {k} {}:0:{}:1000:1002", k + 3, k - 1);
        }
        want.push_str("nest 1 2 9 10\n");
    }
    for flags in [&[][..], &["-DLOFT_POISON"][..]] {
        let (out, unit) = c_run("frame-scratch", src, flags, &[]);
        assert_eq!(out, want, "{flags:?}");
        // Each bound is reached through the path it guards, or the case proves nothing.
        for path in [
            "loft_cstr_in(cx",
            "loft_stab_fill(cx",
            "loft_vec_prepend(cx",
            "loft_record_from_text(cx",
        ] {
            assert!(unit.contains(path), "the unit reaches {path}");
        }
    }
}

/// `(R-Transient)`: a site that marks the arena gives the mark back when it returns.  The IR
/// frees a root's backing store, not the root, so the release at the root's free never came,
/// and every call left its runs in the arena: a function called once per frame grew the
/// process by a block each call.  Read from the written C: in a function that takes the mark,
/// every `return` follows the give-back.  The blocks themselves are counted by the allocation
/// census (`bench/portal/alloc_steady.py`, its `L` column, gated on Linux), where the in-repo
/// `catalog_churn` and `truncate_to` left blocks behind until the fix.  Hand-computed:
/// `straight` answers 3000 and `in_if` 3000 + 2999, so 8999 a round.
#[test]
fn a_site_gives_its_arena_back_when_it_returns() {
    if !have_cc() {
        return;
    }
    let src = "struct Run { str: text, style: integer }\n\
        fn runs(k: integer) -> vector<Run> {\n  out: vector<Run> = [];\n  \
          for i in 0..k { out += [Run { str: \"r{i}\", style: i }]; }\n  return out;\n}\n\
        fn straight(k: integer) -> integer {\n  r = runs(k);\n  return len(r);\n}\n\
        fn in_if(k: integer) -> integer {\n  t = 0;\n  if k > 0 {\n    r = runs(k);\n    \
          t = len(r) + (r[k - 1]?).style;\n  }\n  return t;\n}\n\
        fn main(args: vector<text>) {\n  n = (args[0] as integer?) ?? 0;\n  s = 0;\n  \
          for _ in 0..n { s += straight(3000) + in_if(3000); }\n  println(\"{s}\");\n}\n";
    let (out, unit) = c_run("arena-back", src, &[], &["10"]);
    assert_eq!(out, format!("{}\n", 8999 * 10));
    // The `return`s of each function that takes the mark, and whether each follows the
    // give-back.  A function's body is the lines up to its closing `}` at column 0.
    let returns = |unit: &str| -> Vec<bool> {
        let mut seen = Vec::new();
        let mut marked = false;
        let mut prev = "";
        for line in unit.lines() {
            let t = line.trim();
            if line == "}" {
                marked = false;
            } else if t == "loft_ta_mark_t loft_tmf = loft_ta_mark(cx);" {
                marked = true;
            } else if marked && t.starts_with("return") {
                seen.push(prev == "loft_ta_back(cx, loft_tmf);");
            }
            if !t.is_empty() {
                prev = t;
            }
        }
        seen
    };
    let now = returns(&unit);
    assert_eq!(
        unit.matches("loft_ta_mark_t loft_tmf").count(),
        2,
        "both sites read their runs from the arena"
    );
    assert!(
        !now.is_empty() && now.iter().all(|b| *b),
        "a marking site returns without giving the mark back: {now:?}"
    );
    // The check fails on the unit as it was written before the fix.
    let before = unit.replace("loft_ta_back(cx, loft_tmf);\n    return", "return");
    assert!(
        returns(&before).contains(&false),
        "the check cannot see a missing give-back"
    );
}

/// plans/244 F9: a resolved path is built in a block the text pool keeps, and the resolver's
/// scratch — the names, their offsets, the Windows prefix, the case-clash walk — is in its frame
/// up to a bound (`loft_normalize`, `loft_case_clash`).  Each bound is crossed: a relative path of
/// `305` characters (past the `256 B` name room and the `96` offsets), a path past the `4 KiB`
/// room (its own heap block, and a case-clash walk past `512 B`), a second spelling of a
/// directory (the walk's missing name), a refused name (a result released before anything was
/// written into it) and a mapped read (its owner from the pool).  Three rounds, so the later ones
/// take the blocks the first gave back; the answers are hand-computed, plain, with the pool off
/// (`-DLOFT_POISON`) and under ASan.
///
/// @falsified-at: 37ba8196fd + this change — by hand: `loft_normalize`'s name scratch told
/// `loft_scratch` its room was `1024` bytes (it is `256`); the plain and poison builds still
/// answer right, the ASan build fails (`path-room-asan`).
#[test]
fn a_resolved_paths_scratch_and_block_answer_as_the_heap_did() {
    if !have_cc() {
        return;
    }
    let src = "fn rep(s: text, n: integer) -> text { r = \"\"; for _ in 0..n { r += s; } r }\n\
        fn main() {\n  d = \"a4p\";\n  deep = \"{d}/{rep(\"abcdefghi/\", 30)}z\";\n  \
          huge = rep(\"q/\", 2100);\n  for round in 0..3 {\n    m = mkdir_all(deep).ok();\n    \
            f = file(\"{deep}/x.txt\");\n    f.write(\"r{round}\");\n    \
            g = file(\"{d}/./{rep(\"abcdefghi/\", 30)}z/y/../x.txt\");\n    \
            s = file(\"{deep}/x.txt\").size;\n    \
            println(\"{round} {m} {g.content()} {s} {exists(deep)} {is_dir(deep)} {exists(huge)} \
            {exists(\"{d}/{huge}\")} {exists(\"{d}/Abcdefghi\")}\");\n    \
            mp = file_map(\"{deep}/x.txt\");\n    ml = -1;\n    if mp != null { ml = len(mp); }\n    \
            println(\"  {ml} {exists(\"{d}/a<b\")}\");\n    delete(\"{deep}/x.txt\");\n  }\n}\n";
    let want = "0 true r0 2 true true false false false\n  2 false\n\
                1 true r1 2 true true false false false\n  2 false\n\
                2 true r2 2 true true false false false\n  2 false\n";
    let (out, unit) = c_run("path-room", src, &[], &[]);
    assert_eq!(out, want, "plain");
    assert!(
        unit.contains("loft_path_take("),
        "the unit carries the path block"
    );
    let dir = scratch("path-room-probe");
    let mut builds: Vec<(&str, Vec<&str>)> = vec![("poison", vec!["-DLOFT_POISON"])];
    if have_asan(&dir) {
        builds.push((
            "asan",
            vec!["-fsanitize=address", "-fno-omit-frame-pointer"],
        ));
    }
    for (name, flags) in builds {
        let (out, _) = c_run(&format!("path-room-{name}"), src, &flags, &[]);
        assert_eq!(out, want, "{name}");
    }
}

/// `@FR-B-View` — a list bound plainly is read in place beside a call that gives a part of its
/// record to a lambda written out there and only reading it, also round a recursion; beside one
/// that writes its parameter the bind takes its copy.
#[test]
fn a_bind_beside_a_reading_lambda_is_a_view() {
    let src = r#"struct Item { k: integer, t: text }
struct Box { l: vector<Item> }
struct Outer { b: Box }
fn give(i: Item, depth: integer, f: fn(Item)) { f(i); if depth > 0 { give(i, depth - 1, f); } }
fn reads(b: Box) { n = [0]; give(b.l[0]!, 2, |x| { n += [x.k]; }); print("{n}"); }
fn writes(b: Box) { give(b.l[0]!, 2, |x| { x.k = 9; }); }
fn beside_reads(o: Outer) -> integer { l = o.b.l; reads(o.b); l[0]!.k + len(l) }
fn beside_writes(o: Outer) -> integer { l = o.b.l; writes(o.b); l[0]!.k + len(l) }
fn main() {
  o = Outer { b: Box { l: [Item { k: 1, t: "a" }, Item { k: 2, t: "b" }] } };
  println(" {beside_reads(o)} {beside_writes(o)} {o.b.l[0]!.k}");
}
"#;
    let c = both_answer("reading-lambda", src, "[0,1,1,1] 3 3 9\n");
    let body = |name: &str| {
        let from = definition_of(&c, &reached_body(&c, name)).expect("the function is written");
        let to = from + c[from..].find("\n}").expect("its end");
        &c[from..to]
    };
    assert!(
        !body("n_beside_reads").contains("loft_vec_replace"),
        "a copy beside a lambda that reads"
    );
    assert!(
        body("n_beside_writes").contains("loft_vec_replace"),
        "no copy beside a lambda that writes"
    );
}
