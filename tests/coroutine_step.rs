// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-R-GenFrame`, `@FR-R-GenStep` — a generator that is stepped: a `yield` writes to the
//! frame only what a later step reads, and a `for` over a cursor steps and tests it in one
//! call.  The cases below keep every generator a generator (`LOFT_NO_GEN_INLINE`) and run on
//! the interpreter and `--native`, with each rule on and off: every run answers the
//! hand-computed staged answers and frees every store.  Each case is a way a save left out
//! would show: a local read on a later turn (`acc`), after a second `yield` of the same turn
//! (`after`), on the other arm (`alt`), past a `continue` and a `break` (`skip`), across an
//! inner loop (`grid`), a float and a boolean (`fl`), a cursor stepped by the loop and by
//! hand (`pairs`), yields after a walk's end (`then_more`), a frame stopped before its end
//! (`then_more_stopped`, `stopped_in_walk`, `filter_stopped`), a text local (`words`),
//! straight-line code (`late`), a cursor stepped by hand, past its end and as a chain.
//! And each way the one-call step must still do a step's bookkeeping: a cursor that counts
//! its items (`count`, `count_end`), one that keeps the position of the item last taken
//! (`index`, `index_end`), and one whose next item was looked at (`peek`).
//! A second test reads the emitted C: the rules fire where they are on and nowhere where off.

use loft::file_access as fa;

const PROGRAM: &str = r#"
fn up(a: integer, b: integer) -> iterator<integer> { for i in a..b { yield i; } }
fn acc(n: integer) -> iterator<integer> { s = 0; for i in 0..n { s += i; yield s; } }
fn after(n: integer) -> iterator<integer> { for i in 0..n { a = i * 10; yield i; yield a + i; } }
fn alt(n: integer) -> iterator<integer> { keep = 7; for i in 0..n { if i % 2 == 0 { yield i; } else { yield keep; keep += 1; } } }
fn skip(n: integer) -> iterator<integer> { last = -1; for i in 0..n { if i == 1 { continue; } if i == 4 { break; } yield i + last; last = i; } yield last * 100; }
fn grid(w: integer, h: integer) -> iterator<integer> { for y in 0..h { base = y * 100; for x in 0..w { yield base + x; } } }
fn fl(n: integer) -> iterator<float> { t = 0.5; rise = true; for _i in 0..n { if rise { t += 1.0; } else { t -= 0.25; } rise = !rise; yield t; } }
fn pairs(g: iterator<integer>) -> iterator<integer> { #ends "g ends" for a in g { b = g#next ?? -1; yield a * 10 + b; } }
fn then_more(g: iterator<integer>) -> iterator<integer> { #ends "g ends" for x in g { yield x; } yield -5; yield -6; }
fn words(n: integer) -> iterator<text> { w = ""; for i in 0..n { w += "ab"; yield "{w}{i}"; } }
fn late(n: integer) -> iterator<integer> { a = 3; b = 4; yield a; c = a + b; yield c; yield c * n + b; }
fn total(g: iterator<integer>) -> integer { t = 0; #ends "g ends" for x in g { t += x; } t }

fn kept() {
  c = up(10, 20) as iterator<integer[#count]>;
  first = c#next ?? -1;
  s = 0; #ends "break" for x in c { if x == 14 { break; } s += x; }
  println("count {first} {s} {c#count}");
  #ends "c ends" for x in c { s += x; }
  println("count_end {s} {c#count}");
  v = [5, 6, 7, 8, 9];
  p = v as iterator<integer[#index]>;
  t = 0; for x in p { t += x#index * x; if x == 8 { break; } }
  println("index {t} {p#index}");
  for x in p { t += x; }
  println("index_end {t} {p#index}");
  q = up(3, 6) as iterator<integer[#last]>;
  look = peek(q) ?? -1;
  u = 0; #ends "q ends" for x in q { u = u * 10 + x; }
  println("peek {look} {u}");
}

fn main() {
  println("acc {total(acc(5))}");
  println("after {total(after(3))}");
  println("alt {total(alt(5))}");
  println("skip {total(skip(9))}");
  println("grid {total(grid(3, 2))}");
  t = 0.0; #ends "fl ends" for h in fl(4) { t += h; } println("fl {t}");
  println("pairs {total(pairs(up(1, 6)))}");
  println("then_more {total(then_more(up(0, 3)))}");
  s = 0; #ends "break" for x in then_more(up(0, 3)) { if x == -5 { break; } s += x; } println("then_more_stopped {s}");
  s = 0; #ends "break" for x in then_more(up(0, 3)) { if x == 1 { break; } s += x; } println("stopped_in_walk {s}");
  s = 0; for x in filter(up(1, 100), |x| { x % 5 == 0 }) { if x > 10 { break; } s += x; } println("filter_stopped {s}");
  r = ""; #ends "words ends" for w in words(3) { r += w; r += " "; } println("words {r}");
  println("late {total(late(10))}");
  g = acc(6); a = g#next ?? -1; b = g#next ?? -1; rest = 0; #ends "g ends" for x in g { rest += x; } println("hand {a} {b} {rest}");
  h = up(0, 4); n = 0; #ends "h ends" for x in h { n += x; } e = h#next ?? -9; println("past_end {n} {e}");
  k = map(filter(up(0, 10), |x| { x % 3 == 0 }), |x| { x * 2 }); f1 = k#next ?? -1; f2 = k#next ?? -1; println("chain_by_hand {f1} {f2}");
  kept();
}
"#;

/// Each answer computed by hand from the program text.
const STAGED: &str = "acc 20\n\
after 36\n\
alt 21\n\
skip 306\n\
grid 306\n\
fl 7\n\
pairs 95\n\
then_more -8\n\
then_more_stopped 3\n\
stopped_in_walk 0\n\
filter_stopped 15\n\
words ab0 abab1 ababab2 \n\
late 84\n\
hand 0 1 34\n\
past_end 6 -9\n\
chain_by_hand 0 6\n\
count 10 36 5\n\
count_end 121 10\n\
index 44 3\n\
index_end 53 null\n\
peek 3 345\n";

fn file(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("loft_gen_step_{}", std::process::id()));
    fa::create_dir_all(&dir).expect("temp dir");
    let file = dir.join(format!("gen_step_{tag}.loft"));
    fa::write(&file, PROGRAM).expect("write the program");
    file
}

fn command(args: &[&str], off: &[&str]) -> std::process::Command {
    let mut cmd = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
    // A cached image skips the writer: a switch would read nothing.
    cmd.args(args)
        .env("LOFT_TIMEOUT", "300")
        .env("LOFT_NO_CACHE", "1")
        .env("LOFT_STORES", "warn")
        .env("LOFT_NATIVE_LEAK_CHECK", "1")
        .env("LOFT_NO_GEN_INLINE", "1");
    for name in off {
        cmd.env(name, "1");
    }
    cmd
}

const SWITCHES: &[&[&str]] = &[
    &[],
    &["LOFT_NO_GEN_FRAME"],
    &["LOFT_NO_GEN_STEP"],
    &["LOFT_NO_GEN_FRAME", "LOFT_NO_GEN_STEP"],
];

#[test]
fn every_case_answers_the_staged_answer_on_every_backend() {
    let mut modes = vec!["--interpret"];
    if loft::platform::c_runtime_posix_host() {
        modes.push("--native");
    }
    for mode in modes {
        for (i, off) in SWITCHES.iter().enumerate() {
            // The interpreter reads neither switch: one run of it is every run.
            if mode == "--interpret" && i > 0 {
                continue;
            }
            let path = file(&format!("{}_{i}", mode.trim_start_matches('-')));
            let out = command(&[mode, path.to_str().expect("a utf-8 path")], off)
                .output()
                .expect("run loft");
            let (text, err) = (
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr),
            );
            assert_eq!(text, STAGED, "{mode} (off: {off:?})\n{err}");
            assert!(
                !err.contains("not freed") && !err.contains("leak"),
                "{mode} (off: {off:?}) leaks\n{err}"
            );
        }
    }
}

/// The C the writer emits for the program, with the named rules off.
fn emitted(tag: &str, off: &[&str]) -> String {
    let path = file(tag);
    let c = fa::with_extension(&path, "c");
    let out = command(
        &[
            "--native-emit",
            c.to_str().expect("a utf-8 path"),
            path.to_str().expect("a utf-8 path"),
        ],
        off,
    )
    .output()
    .expect("run loft");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    fa::read_to_string(&c).expect("the emitted C")
}

/// The frame writes of each generator's `yield`, in the order the generators are written.
fn saves(c: &str) -> Vec<usize> {
    c.lines()
        .filter(|l| l.starts_with("#define LOFT_SAVE"))
        .map(|l| l.matches("fr->").count())
        .collect()
}

#[test]
fn the_rules_fire_where_they_are_on() {
    if !loft::platform::c_runtime_posix_host() {
        return;
    }
    let on = emitted("on", &[]);
    let whole = emitted("whole", &["LOFT_NO_GEN_FRAME"]);
    let two = emitted("two", &["LOFT_NO_GEN_STEP"]);
    let (some, all) = (saves(&on), saves(&whole));
    assert_eq!(some.len(), all.len(), "one frame per generator");
    assert!(
        some.iter().zip(&all).all(|(a, b)| a <= b),
        "a trimmed frame writes no more than a whole one: {some:?} against {all:?}"
    );
    // The standard library's `map` and `filter` over a cursor, and `then_more`, change
    // nothing a later step reads: their `yield` writes nothing.
    assert!(
        some.iter().filter(|n| **n == 0).count() >= 3,
        "the generators that write nothing at a yield: {some:?}"
    );
    assert!(
        all.iter().all(|n| *n > 0),
        "a whole frame writes every local: {all:?}"
    );
    // `acc` keeps its sum, its bound and its index, and no more.
    assert!(some.contains(&3), "{some:?}");
    let steps = |c: &str| c.matches("loft_gen_step(cx, v").count();
    assert!(
        steps(&on) >= 10,
        "every `for` over a cursor steps in one call"
    );
    assert_eq!(steps(&two), 0, "LOFT_NO_GEN_STEP keeps the two calls");
}
