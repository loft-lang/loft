// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! @PLN249 — what a file built apart says of a function in its header, and what the link unit
//! gives back to it, is enough for the files that call it: each program here answers the same when
//! all its files are built together, when a first build cuts them apart, and when every library
//! file is built by a job of its own.  None of them may be refused, which would hide the fault
//! behind a build of the whole program.
//!
//! `LOFT_CARRY_EXE` names the `loft` to score: the suite's own by default.
//!
//! @falsified-at: eae5f7867a — every test here fails in its second or third build.
//!   CHANNEL: the program's output; the per-file trace; the strict store check.
//!   WITNESS: `per-file: refused (the C backend does not carry this program yet: …)`.
//!   HOLDS: the whole build, which comes first and answers right there.
//! @falsified-at: 1e20e39a14 — the two tests of a function field that several files write: refused
//!   in their first per-file build.
//! @falsified-at: 764d36f28b — the closure's test, whose whole build is wrong before that one.

use loft::file_access as fa;
use std::path::Path;

/// The answer of `main.loft` in `dir`, under `env`.
fn run(dir: &Path, env: (&str, &str)) -> Vec<String> {
    let exe = std::env::var("LOFT_CARRY_EXE").unwrap_or(env!("CARGO_BIN_EXE_loft").to_string());
    let out = loft::platform::process::harness_command(exe)
        .current_dir(dir)
        .env_remove("LOFT_NATIVE_CACHE_DIR")
        .env("LOFT_NO_CACHE", "1")
        .env("LOFT_STRICT_STORES", "1")
        .env("LOFT_TRACE_PER_FILE", "1")
        .env("LOFT_TIMEOUT", "300")
        .env("LOFT_PER_FILE", "1")
        .env(env.0, env.1)
        .args(["--native", "--lib", "lib", "main.loft"])
        .output()
        .expect("loft runs");
    let err = String::from_utf8_lossy(&out.stderr).to_string();
    let refused = err.lines().find(|l| l.contains("per-file: refused"));
    assert!(
        out.status.success() && refused.is_none(),
        "{env:?}: {}",
        refused.unwrap_or(&err)
    );
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_string)
        .collect()
}

/// The program `files` answers `want` in each of the three builds.  The value of `LOFT_C_REFUSE`
/// names no function: it is part of each unit's key, so another value builds every file again,
/// and as their headers are there by then, each in its own job.
fn answers(name: &str, files: &[(&str, &str)], want: &[&str]) {
    let dir = std::env::temp_dir().join(format!("loft-carry-{name}-{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("scratch");
    for (file, text) in files {
        fa::write(dir.join(file), text).expect("a source");
    }
    for env in [
        ("LOFT_PER_FILE", "0"),
        ("LOFT_C_REFUSE", "none"),
        ("LOFT_C_REFUSE", "nobody"),
    ] {
        assert_eq!(run(&dir, env), want, "{env:?}");
    }
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-E-Place` — a `-> &T` function of another file is asked once, and its element is found
/// again behind the value beside it.  By hand: `next` steps `n` to 1 and names `b`; `bump` answers
/// 2; `front` puts an element first and answers `100 + n`.
#[test]
fn a_link_another_file_answers_is_read_and_written_where_it_is_used() {
    answers(
        "link64",
        &[
            (
                "lib/aa.loft",
                r#"pub struct Def { pub name: text, pub vals: vector<integer> }
pub struct El { pub defs: vector<Def>, pub n: integer }

pub fn next(e: El) -> &Def { e.n += 1; e.defs[e.n]! }

pub fn plain(e: El, d: integer) -> &Def { e.defs[d]! }

pub fn slot(e: El, d: integer) -> &integer { e.n += 1; e.defs[d]!.vals[0]! }

pub fn front(e: El) -> integer { e.defs.insert(0, Def { name: "new", vals: [0] }); 100 + e.n }
"#,
            ),
            (
                "lib/ab.loft",
                r#"use aa::*;

fn said(d: Def, x: integer) -> text { "{d.name}:{x}" }

fn put(d: Def, x: integer) { d.vals[0] = x * 10; }

fn bump(e: El) -> integer { e.n += 1; e.n }

// a call reads the element an acting link answers, beside a value that changes the index
pub fn a1(e: El) -> text { said(next(e), bump(e)) }

// a call writes it
pub fn a2(e: El) { put(next(e), bump(e)); }

// the element moves while the value beside it is made
pub fn a3(e: El) { put(plain(e, 1), front(e)); }

// the same, the link acting too
pub fn a4(e: El) { put(next(e), front(e)); }

// a plain write
pub fn a5(e: El) { next(e).vals[0] = front(e); }
"#,
            ),
            (
                "main.loft",
                r#"use aa::*;
use ab;

fn fresh() -> El {
  El { defs: [Def { name: "a", vals: [1] }, Def { name: "b", vals: [2] }, Def { name: "c", vals: [3] }], n: 0 }
}

fn main() {
  e = fresh(); println("a1 {ab::a1(e)}");
  e = fresh(); ab::a2(e); println("a2 {e}");
  e = fresh(); ab::a3(e); println("a3 {e}");
  e = fresh(); ab::a4(e); println("a4 {e}");
  e = fresh(); ab::a5(e); println("a5 {e}");
}
"#,
            ),
        ],
        &[
            "a1 b:2",
            r#"a2 {defs:[{name:"a",vals:[1]},{name:"b",vals:[20]},{name:"c",vals:[3]}],n:2}"#,
            r#"a3 {defs:[{name:"new",vals:[0]},{name:"a",vals:[1]},{name:"b",vals:[1000]},{name:"c",vals:[3]}],n:0}"#,
            r#"a4 {defs:[{name:"new",vals:[0]},{name:"a",vals:[1]},{name:"b",vals:[1010]},{name:"c",vals:[3]}],n:1}"#,
            r#"a5 {defs:[{name:"new",vals:[0]},{name:"a",vals:[1]},{name:"b",vals:[101]},{name:"c",vals:[3]}],n:1}"#,
        ],
    );
}

/// `@FR-E-Place` — the same beside operands that change nothing, which is the shape of the
/// elaborator's own `resume_range`.  By hand: attribute `b` is number 1; the two variables added
/// take the numbers 0 and 1, then 2 and 3 beside the arguments 41 and 42; number 4 is defined.
#[test]
fn a_link_read_beside_an_operand_that_moves_nothing() {
    answers(
        "link48",
        &[
            (
                "lib/ra.loft",
                r#"pub enum Nd { NdNull, NdVar { pub n: integer }, NdCall { pub d: integer, pub args: vector<Nd> } }
pub struct V { pub name: text, pub tp: vector<integer> }
pub struct Vars { pub vars: vector<V>, pub defined: vector<boolean> }
pub struct Attr { pub name: text, pub typedef: vector<integer> }
pub struct Def { pub attributes: vector<Attr> }
pub struct El { pub defs: vector<Def> }

pub fn add_variable(v: Vars, name: text, t: integer) -> integer {
  v.vars += [V { name: name, tp: [t] }];
  v.defined += [false];
  len(v.vars) - 1
}

pub fn set_defined(v: Vars, nr: integer) { v.defined[nr] = true; }

pub fn def(el: El, d: integer) -> &Def { el.defs[d]! }

pub fn v_set(v: integer, x: Nd) -> Nd { NdCall { d: v, args: [x] } }
"#,
            ),
            (
                "lib/rb.loft",
                r#"use ra::*;

fn attr_nr(d: Def, name: text) -> integer {
  for a in d.attributes { if a.name == name { return a#index; } }
  -1
}

pub fn f_read(e: El, d: integer) -> integer { e2 = def(e, d).attributes[0]!.typedef[0]!; e2 }

pub fn f_local(e: El, vars: Vars, args: vector<Nd>, from: integer) -> vector<Nd> {
  na: vector<Nd> = [for a in args { a }];
  for i in 0..2 {
    v = add_variable(vars, "x{i}", 1);
    na[from + i] = NdVar { n: v };
  }
  na
}

pub fn f_setup(vars: Vars, args: vector<Nd>, from: integer) -> vector<Nd> {
  na: vector<Nd> = [for a in args { a }];
  setup: vector<Nd> = [];
  for i in 0..2 {
    v = add_variable(vars, "x{i}", 1);
    setup += [v_set(v, na[from + i]!)];
  }
  setup
}

pub fn f_defined(vars: Vars) { v = add_variable(vars, "y", 2); set_defined(vars, v); }

pub fn f_attr(e: El, d: integer) -> integer { attr_nr(def(e, d), "b") }

pub fn f_beside_index(e: El, d: integer, names: vector<text>, i: integer) -> integer {
  attr_nr(def(e, d), names[i]!)
}

pub fn f_beside_call(e: El, d: integer, names: vector<text>, i: integer) -> integer {
  attr_nr(def(e, d), pick(names, i))
}

fn pick(names: vector<text>, i: integer) -> text { names[i] ?? "" }
"#,
            ),
            (
                "main.loft",
                r#"use ra::*;
use rb;

fn main() {
  e = El { defs: [Def { attributes: [Attr { name: "a", typedef: [7] }, Attr { name: "b", typedef: [8] }] }] };
  vs = Vars { vars: [], defined: [] };
  args = [NdVar { n: 40 }, NdVar { n: 41 }, NdVar { n: 42 }];
  println("{rb::f_read(e, 0)} {rb::f_attr(e, 0)}");
  println("{rb::f_beside_index(e, 0, ["a", "b"], 1)} {rb::f_beside_call(e, 0, ["a", "b"], 1)}");
  println("{rb::f_local(e, vs, args, 1)}");
  println("{rb::f_setup(vs, args, 1)}");
  rb::f_defined(vs);
  println("{len(vs.vars)} {vs.defined}");
}
"#,
            ),
        ],
        &[
            "7 1",
            "1 1",
            "[NdVar {n:40},NdVar {n:0},NdVar {n:1}]",
            "[NdCall {d:2,args:[NdVar {n:41}]},NdCall {d:3,args:[NdVar {n:42}]}]",
            "5 [false,false,false,false,true]",
        ],
    );
}

/// `@FR-G-Mono` — a generic whose body calls another generic of its file, asked for by a third
/// file's generic and by the program, which has a generic of the same name.
#[test]
fn a_generic_of_another_file_reaches_the_generics_it_calls() {
    answers(
        "generic55",
        &[
            (
                "lib/gm.loft",
                r#"pub fn one_up<K: Printable>(k: K) -> text { "{k}!" }

pub fn wrap<A: Printable>(a: A) -> text { one_up(a) }

pub fn pair_up<P: Printable, Q: Printable>(p: P, q: Q) -> text { "{p}/{q}" }

pub fn swap_last<A: Printable, B: Printable>(a: A, bs: vector<B>) -> text { pair_up(bs[len(bs) - 1], a) }
"#,
            ),
            (
                "lib/gt.loft",
                r#"use gm;

pub fn outer<A: Printable>(a: A) -> text { gm::wrap(a) }
"#,
            ),
            (
                "main.loft",
                r#"use gm;
use gt;

// The name `gm::wrap` calls, as the program means it.
fn one_up<K: Printable>(k: K) -> text { "mine {k}" }

fn main() {
  println("{gt::outer(7)} {gt::outer("x")} {gm::wrap(8)} {one_up(9)}");
  println(gm::swap_last(7, ["x", "y"]));
}
"#,
            ),
        ],
        &["7! x! 8! mine 9", "y/7"],
    );
}

/// `@FR-L-Sound` — a file that stores and loads through an untyped `reference` does not know the
/// record: the link unit gives it the layout, of the program's type and of another library's.
#[test]
fn a_store_named_by_an_untyped_reference_is_loaded_from_any_file() {
    answers(
        "store61",
        &[
            (
                "lib/oa.loft",
                r#"pub fn fetch(r: reference, path: text) -> boolean { store_load(r, path) }
pub fn save(r: const reference, path: text) -> boolean { store_persist_copy(r, path) }
pub fn sound(r: const reference) -> boolean { store_verify(r) }
"#,
            ),
            (
                "lib/ob.loft",
                r#"use oa;

struct Inner { z: float, v: vector<integer> }

// A store whose type no other file names.
pub fn round(path: text) -> text {
  a = Inner { z: 1.5, v: [4, 5] };
  ok = oa::save(a, path);
  b = Inner { z: 0.0, v: [] };
  got = oa::fetch(b, path);
  "{ok} {got} {b.z} {b.v} {oa::sound(b)}"
}
"#,
            ),
            (
                "main.loft",
                r#"use oa;
use ob;

struct Rec { a: integer, t: text }

fn main() {
  p = "{temp_dir() ?? "/tmp"}/loft_o_{now()}_{ticks()}";
  println(ob::round("{p}_i"));
  r = Rec { a: 3, t: "hey" };
  ok = oa::save(r, "{p}_r");
  q = Rec { a: 0, t: "" };
  got = oa::fetch(q, "{p}_r");
  println("{ok} {got} {q}");
  for s in ["_i", "_r"] {
    _ = delete("{p}{s}");
    _ = delete("{p}{s}.dschema");
  }
}
"#,
            ),
        ],
        &["true true 1.5 [4,5] true", r#"true true {a:3,t:"hey"}"#],
    );
}

/// `@FR-L-CapOwn` — a function called through a value owns the closure it is handed, whichever
/// file it stands in.  By hand, `f(x)` is `2 + x + n`: `on` twice leaves it, 103; `twice` twice
/// runs it four times, `1 + 4 * 202` = 809.  Then `x + 20` run twice, 41, and `x + 10` at 1 and 2
/// through each function: `21 + 22`, `11 + 12`, `11 + 12`.
#[test]
fn a_closure_handed_over_through_a_function_value_is_freed_once() {
    answers(
        "closure60",
        &[
            (
                "lib/ha.loft",
                r#"// Functions that take a closure and answer one.
pub fn twice(f: fn(integer) -> integer) -> fn(integer) -> integer { fn(x: integer) -> integer { f(f(x)) } }
pub fn keep(f: fn(integer) -> integer) -> fn(integer) -> integer { fn(x: integer) -> integer { f(x) } }
pub fn on(f: fn(integer) -> integer) -> fn(integer) -> integer { g = keep(f); fn(x: integer) -> integer { g(x) } }
"#,
            ),
            (
                "main.loft",
                r#"use ha;
fn through(k: fn(fn(integer) -> integer) -> fn(integer) -> integer, n: integer) -> fn(integer) -> integer {
  t = ["a", "bb", "ccc"];
  f = fn(x: integer) -> integer { len(t[1]!) + x + n };
  g = k(f);
  k(g)
}
fn apply(k: fn(fn(integer) -> integer) -> fn(integer) -> integer, t: vector<integer>) -> integer {
  g = k(fn(x: integer) -> integer { x + t[0]! });
  g(1) + g(2)
}
fn main() {
  a = through(ha::on, 100);
  b = through(ha::twice, 200);
  println("{a(1)} {b(1)}");
  t = [10, 20];
  c = ha::twice(fn(x: integer) -> integer { x + t[1]! });
  println("{c(1)} {apply(ha::twice, t)} {apply(ha::keep, t)} {apply(ha::on, t)} {t}");
}
"#,
            ),
        ],
        &["103 809", "41 43 23 23 [10,20]"],
    );
}

/// `@FR-L-CapOwn`, `@FR-L-Escape` — one function field holds closures that three files write, and
/// the record beside it has room for each: what a closure captured is freed once, by the next
/// write of the field or with the record that holds it, whichever file made it.  The same captured
/// name stands for another type in each closure, and a captured value may itself have a hook.
///
/// By hand, `go(m, n)` is `f(n) + 4`: `4 + 1`; `5 * 2 + 3 + 10`; `3 * 10 + 1`; `2 + 1`;
/// `5 + 3 + 1`; `(1 + 3) * 2`; `10 + 1` and then `11 + 1`; `50 + 1`; `3 + 3 + 1`; `100 + 7 + 1`;
/// `70 + 1`, each with 4 added.  `act` adds 5 and 1; `nought(4)` is -4.
#[test]
fn a_function_field_holds_the_closures_of_every_file_that_writes_one() {
    answers(
        "fills",
        &[
            ("lib/shapes.loft", SHAPES),
            (
                "lib/fill.loft",
                r#"// One captured name with four types: a number, a list handed in, a list of records with a hook.
use shapes;
pub fn flat(m: shapes::Mine, k: integer) { p = shapes::Pt { x: k, y: 3 }; l = k * 2; m.f = fn(n: integer) -> integer { p.x * n + p.y + l }; }
pub fn lent(m: shapes::Mine, l: vector<integer>) { m.f = fn(n: integer) -> integer { l[0]! * 10 + n }; }
pub fn tags(m: shapes::Mine, k: integer) { l = [shapes::Tag { id: k }, shapes::Tag { id: k + 1 }]; m.f = fn(n: integer) -> integer { len(l) + n }; }
pub fn act(k: integer) -> shapes::Act { l = [k]; shapes::Act::Once { id: 1, f: fn(n: integer) -> integer { l[0]! + n } } }
"#,
            ),
            (
                "lib/more.loft",
                r#"// A tuple, a function, a number two closures share, a record with a hook, and absent values.
use shapes;
pub fn tup(m: shapes::Mine, k: integer) { t = (k, "ab{k}"); m.f = fn(n: integer) -> integer { t.0 + t.1.size() + n }; }
pub fn fnp(m: shapes::Mine, g: fn(integer) -> integer) { m.f = fn(n: integer) -> integer { g(n) * 2 }; }
pub fn two(m: shapes::Mine, k: integer) { total = k; m.f = fn(n: integer) -> integer { total += n; total }; }
pub fn rec(m: shapes::Mine, k: integer) { t = shapes::Tag { id: k }; m.f = fn(n: integer) -> integer { t.id + n }; }
pub fn maybe(m: shapes::Mine, k: integer) { o: integer? = if k > 5 { null } else { k }; p: shapes::Pt? = shapes::Pt { x: k, y: 1 }; m.f = fn(n: integer) -> integer { (o ?? 100) + (p?.x ?? 0) + n }; }
"#,
            ),
            (
                "main.loft",
                r#"use shapes; use fill; use more;

// Every closure goes into one field and is released by the next write, or with its record.
fn all() {
  m = shapes::mine(4); w = [3, 4];
  println("own {shapes::go(m, 1)}");
  fill::flat(m, 5); println("flat {shapes::go(m, 2)}");
  fill::lent(m, w); println("lent {shapes::go(m, 1)} {w}");
  fill::tags(m, 30); println("tags {shapes::go(m, 1)}");
  more::tup(m, 5); println("tup {shapes::go(m, 1)}");
  more::fnp(m, fn(n: integer) -> integer { n + w[0]! }); println("fnp {shapes::go(m, 1)}");
  more::two(m, 10); println("two {shapes::go(m, 1)} {shapes::go(m, 1)}");
  more::rec(m, 50); println("rec {shapes::go(m, 1)}");
  more::maybe(m, 3); println("maybe {shapes::go(m, 1)}");
  more::maybe(m, 7); println("maybe {shapes::go(m, 1)}");
  more::rec(m, 70); println("rec {shapes::go(m, 1)} {w}");
}

fn main() {
  all(); println("after");
  a = fill::act(5); println("act {shapes::run(a, 1)} {shapes::run(shapes::twice(1), 4)}");
}
"#,
            ),
        ],
        &[
            "own 9",
            "flat 27",
            "lent 35 [3,4]",
            "tags 7",
            "gone 30",
            "gone 31",
            "tup 13",
            "fnp 12",
            "two 15 16",
            "rec 55",
            "gone 50",
            "maybe 11",
            "maybe 112",
            "rec 75 [3,4]",
            "gone 70",
            "after",
            "act 6 -4",
        ],
    );
}

/// The types of the two tests of a function field that several files write.
const SHAPES: &str = r#"// An enum whose variants declare one field name, and a type this file fills itself.
pub enum Act { Once { pub id: integer, pub f: fn(integer) -> integer }, Twice { pub f: fn(integer) -> integer, pub much: integer } }
pub struct Mine { pub f: fn(integer) -> integer, pub n: integer }
pub value struct Pt { pub x: integer, pub y: u8 }
pub struct Tag { pub id: integer }
pub operator drop(self: Tag) { println("gone {self.id}"); }
pub fn nought(n: integer) -> integer { 0 - n }
pub fn twice(k: integer) -> Act { Twice { f: nought, much: k } }
pub fn run(a: Act, n: integer) -> integer { a.f(n) }
pub fn mine(k: integer) -> Mine { l = [k, k]; Mine { f: fn(n: integer) -> integer { l[0]! + n }, n: k } }
pub fn go(m: Mine, n: integer) -> integer { m.f(n) + m.n }
"#;

/// The C unit of each library file in `dir`, by the file's name.
fn units(dir: &Path) -> Vec<(String, String)> {
    let found = fa::read_dir(dir.join(".loft/per-file/main/units")).expect("the units");
    let mut out = Vec::new();
    for path in found {
        let name = path.file_name().expect("a name").to_string();
        if name.ends_with(".c") {
            let label = name.split('-').next().unwrap_or(&name).to_string();
            out.push((label, fa::read_to_string(&path).expect("a unit's text")));
        }
    }
    out.sort();
    out
}

/// `@FR-L-Escape` — the room beside a function field follows the closures written into it at
/// every edit: the only one stands in the last file built, its captured list gets a hook and loses
/// it again, a second file writes one, and the last is taken away, so the layout goes back.  Each
/// step answers right, builds no more than a file at a time, and leaves the units a fresh build
/// of the same sources writes.
#[test]
fn the_room_for_a_closure_follows_every_edit_of_the_files_that_write_one() {
    const AA: &str = r#"use shapes;
pub fn held(k: integer) -> shapes::Gate { shapes::Gate { f: shapes::nought, n: k } }
"#;
    const GATE: &str = r#"pub struct Gate { pub f: fn(integer) -> integer, pub n: integer }
pub struct Tag { pub id: integer }
pub operator drop(self: Tag) { println("gone {self.id}"); }
pub fn nought(n: integer) -> integer { 0 - n }
"#;
    const NONE: &str = "use shapes;\npub fn fill(g: shapes::Gate, k: integer) { g.n = k; }\n";
    const LIST: &str = r#"use shapes;
pub fn fill(g: shapes::Gate, k: integer) { l = [k, k + 1]; g.f = fn(n: integer) -> integer { len(l) + n }; }
"#;
    const HOOKED: &str = r#"use shapes;
pub fn fill(g: shapes::Gate, k: integer) { l = [shapes::Tag { id: k }]; g.f = fn(n: integer) -> integer { len(l) + n }; }
"#;
    const TEXT: &str = r#"use shapes;
pub fn held(k: integer) -> shapes::Gate { t = "abc{k}"; shapes::Gate { f: fn(n: integer) -> integer { t.size() * n }, n: k } }
"#;
    const MAIN: &str = r#"use shapes; use aa; use zz;
fn all() { g = aa::held(4); println("{g.f(3)}"); zz::fill(g, 7); println("{g.f(3)}"); }
fn main() { all(); println("end"); }
"#;
    let base = std::env::temp_dir().join(format!("loft-carry-fill-edits-{}", std::process::id()));
    let _ = fa::remove_dir_all(&base);
    let write = |dir: &Path, aa: &str, zz: &str| {
        fa::create_dir_all(dir.join("lib")).expect("scratch");
        for (file, text) in [
            ("lib/shapes.loft", GATE),
            ("lib/aa.loft", aa),
            ("lib/zz.loft", zz),
            ("main.loft", MAIN),
        ] {
            fa::write(dir.join(file), text).expect("a source");
        }
    };
    let steps: [(&str, &str, &[&str]); 7] = [
        (AA, NONE, &["-3", "-3", "end"]),
        (AA, LIST, &["-3", "5", "end"]),
        (AA, HOOKED, &["-3", "4", "gone 7", "end"]),
        (AA, LIST, &["-3", "5", "end"]),
        (TEXT, LIST, &["12", "5", "end"]),
        (TEXT, NONE, &["12", "12", "end"]),
        (AA, NONE, &["-3", "-3", "end"]),
    ];
    let edited = base.join("edited");
    for (i, (aa, zz, want)) in steps.iter().enumerate() {
        write(&edited, aa, zz);
        let fresh = base.join(format!("fresh{i}"));
        write(&fresh, aa, zz);
        assert_eq!(run(&edited, ("LOFT_C_REFUSE", "none")), *want, "edit {i}");
        assert_eq!(run(&fresh, ("LOFT_C_REFUSE", "none")), *want, "fresh {i}");
        let (of_edit, of_fresh) = (units(&edited), units(&fresh));
        assert_eq!(of_fresh.len(), 3, "a unit for each library file");
        for (name, text) in &of_fresh {
            assert!(
                of_edit.iter().any(|(n, t)| n == name && t == text),
                "edit {i}: the unit of `{name}` is not a fresh build's"
            );
        }
    }
    let _ = fa::remove_dir_all(&base);
}

/// `@FR-R-LentAnswer`, `@FR-B-Copy` — a list an answer lends is no copy, which an identity test
/// tells.  The test may come into another file later, and the unit that asks for the list is kept
/// then: what it hands to that file it must have copied before.
///
/// @falsified-at: eae5f7867a — none: that build lends no answer.  With `ToldCopies` reading the
///   whole program in a per-file build the second run answers true.
///   CHANNEL: the program's output.  WITNESS: `["true"]` for `["false"]`.
///   HOLDS: the first run, before the file has the test.
#[test]
fn a_list_handed_to_another_file_is_a_copy_before_that_file_asks_which_it_is() {
    let dir = std::env::temp_dir().join(format!("loft-carry-asks-{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(dir.join("lib")).expect("scratch");
    let holds = |test: &str| {
        let text = format!(
            "use aa;\npub fn holds(l: vector<aa::C>, x: aa::C) -> boolean {{\n  \
             for c in l {{ if {test} {{ return true; }} }}\n  false\n}}\n"
        );
        fa::write(dir.join("lib/ab.loft"), text).expect("a source");
    };
    for (file, text) in [
        (
            "lib/aa.loft",
            "pub struct C { pub n: integer }\npub struct H { pub l: vector<C> }\n",
        ),
        (
            "lib/ac.loft",
            "use aa;\nuse ab;\nfn give(h: aa::H) -> vector<aa::C> { h.l }\n\
             pub fn ask(h: aa::H) -> boolean { l = give(h); ab::holds(l, h.l[0]!) }\n",
        ),
        (
            "main.loft",
            "use aa;\nuse ac;\n\
             fn main() { println(\"{ac::ask(aa::H { l: [aa::C { n: 1 }] })}\"); }\n",
        ),
    ] {
        fa::write(dir.join(file), text).expect("a source");
    }
    let env = ("LOFT_C_REFUSE", "none");
    holds("c.n > x.n");
    assert_eq!(run(&dir, env), ["false"], "no test of identity");
    holds("&c == &x");
    assert_eq!(run(&dir, env), ["false"], "the test came in later");
    let _ = fa::remove_dir_all(&dir);
}
