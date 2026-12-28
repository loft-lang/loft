// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! @PLN162 step 14 — `@FR-Disp-World` in the OPEN profile (`LOFT_LIVE_RELOAD=1`), end to end: a
//! RUNNING program whose loop calls an overload set, and the set changed under it.
//!
//! The rule: a specialisation selected in an earlier world must not run once a definition
//! added in a later world would change `Disp-Select` for a call it serves.  Here every call
//! into a set is a per-spelling specialisation — a `__sel_` stub at a static site, a `__dyn_`
//! dispatcher at a dynamic one — rebuilt in the world that invalidates it and swapped in
//! through tier 0's own patch.  The matrix (IMPL.md step 14):
//!
//! (a) a static site at the variants and (b) a dynamic site held at the enum both take an
//!     added more-specific definition from the next round on, and the old answer never
//!     appears again for that pair, while (c) a pair the add does not serve is unchanged;
//! (d) an add that ties a served pair is refused and the world is unchanged;
//! (e) a body edit of the FIRST overload of the name reaches that overload;
//! (f) a re-signatured overload is refused, the last good body serves;
//! (g) a brand-new name is skipped, as tier 0 always did;
//! (h) an added overload is taken whatever its set answers — a literal text, a record, a
//!     list — and so is an edit of a caller of the set after it;
//! (i) a body that brings a closure or a list of its own is taken, and a closure that was
//!     made before the edit keeps the body it was made with;
//! (j) a type that changed is named, and the program goes on with the one it has;
//! (k) a fault in a replaced function or an added overload is placed in the file as it is after
//!     the edit.
use loft::file_access as fa;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

fn loft_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_loft"))
}

/// Disk-backed scratch (`target/` lives on disk; `std::env::temp_dir()` is a small tmpfs).
fn test_tmp() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
    let _ = fa::create_dir_all(&dir);
    dir
}

/// Generous: CI runners are contended, and a round is a few hundred thousand ops.
const WAIT: Duration = Duration::from_secs(40);

const ENUM: &str = "enum Entity {\n  Fireball { n: integer },\n  IceWall { n: integer },\n  Slime { n: integer },\n}\n";

/// The running program: four cells per round.  A = a static site at the variants (Slime,
/// IceWall); B = a dynamic site, two positions held at the enum, holding (Slime, IceWall);
/// C = the control, a dynamic site holding (Fireball, Slime); D = a static site (Fireball,
/// IceWall).  Every definition returns text, so the buffers a text return forwards ride the
/// swap too.
fn program(defs: &str) -> String {
    format!(
        "{ENUM}\n{defs}\nfn spin() -> integer {{\n  s = 0;\n  for i in 0..300000 {{ s += i % 3; }}\n  s\n}}\n\nfn main() {{\n  sl = Slime {{ n: 1 }};\n  iw = IceWall {{ n: 2 }};\n  fb = Fireball {{ n: 3 }};\n  es: Entity = Slime {{ n: 4 }};\n  ew: Entity = IceWall {{ n: 5 }};\n  ef: Entity = Fireball {{ n: 6 }};\n  round = 0;\n  while round < 400 {{\n    z = spin();\n    print(\"round {{round}} {{z}}: A={{hit(sl, iw)}} B={{hit(es, ew)}} C={{hit(ef, es)}} D={{hit(fb, iw)}}\\n\");\n    round += 1;\n  }}\n}}\n"
    )
}

const SET: &str = "fn hit(f: Fireball, w: IceWall) -> text {\n  \"fire-wall {f.n}{w.n}\"\n}\n\nfn hit(a: Entity, b: Entity) -> text {\n  \"any-any {a.n}{b.n}\"\n}\n";

const ADDED: &str = "\nfn hit(s: Slime, w: IceWall) -> text {\n  \"slime-wall {s.n}{w.n}\"\n}\n";

struct Session {
    child: Child,
    prog: PathBuf,
    dir: PathBuf,
    out: Receiver<String>,
    err: Receiver<String>,
    seen_err: Vec<String>,
}

impl Session {
    fn start(name: &str, src: &str) -> Session {
        let dir = test_tmp().join(format!("live_world_{name}_{}", std::process::id()));
        fa::create_dir_all(&dir).unwrap();
        let prog = dir.join("world.loft");
        fa::write(&prog, src).unwrap();
        let mut child = loft::platform::process::harness_command(loft_bin())
            .arg("--interpret")
            .arg("--no-warnings")
            .arg(&prog)
            .current_dir(PathBuf::from(env!("CARGO_MANIFEST_DIR")))
            .env("LOFT_LIVE_RELOAD", "1")
            .env("LOFT_TIMEOUT", "120")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn loft");
        let (out_tx, out) = channel();
        let stdout = child.stdout.take().unwrap();
        std::thread::spawn(move || {
            for l in BufReader::new(stdout).lines().map_while(Result::ok) {
                if out_tx.send(l).is_err() {
                    break;
                }
            }
        });
        let (err_tx, err) = channel();
        let stderr = child.stderr.take().unwrap();
        std::thread::spawn(move || {
            for l in BufReader::new(stderr).lines().map_while(Result::ok) {
                if err_tx.send(l).is_err() {
                    break;
                }
            }
        });
        Session {
            child,
            prog,
            dir,
            out,
            err,
            seen_err: Vec::new(),
        }
    }

    fn edit(&self, src: &str) {
        fa::write(&self.prog, src).unwrap();
    }

    /// The next round line whose text satisfies `pred`; every line consumed on the way is
    /// handed to `each`, so a caller can assert what the rounds BEFORE the match said.
    fn round_where(&self, pred: impl Fn(&str) -> bool, mut each: impl FnMut(&str)) -> String {
        let deadline = Instant::now() + WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let l = self
                .out
                .recv_timeout(left)
                .unwrap_or_else(|_| panic!("no matching round within {WAIT:?}"));
            if pred(&l) {
                return l;
            }
            each(&l);
        }
    }

    /// The next `n` round lines, in order.
    fn rounds(&self, n: usize) -> Vec<String> {
        (0..n).map(|_| self.round_where(|_| true, |_| {})).collect()
    }

    /// Wait for a stderr line containing `needle` (the reload host's report).
    fn report(&mut self, needle: &str) -> String {
        let deadline = Instant::now() + WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let l = self.err.recv_timeout(left).unwrap_or_else(|_| {
                panic!(
                    "no stderr line containing {needle:?} within {WAIT:?}; stderr so far:\n{}",
                    self.seen_err.join("\n")
                )
            });
            self.seen_err.push(l.clone());
            if l.contains(needle) {
                return l;
            }
        }
    }

    /// Drain stderr for `for_secs` and return what arrived — for asserting a report did NOT
    /// come, which is only meaningful after the rounds proved the process is alive.
    fn quiet_reports(&mut self, for_secs: u64) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(for_secs);
        let mut got = Vec::new();
        while let Ok(l) = self
            .err
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            self.seen_err.push(l.clone());
            got.push(l);
        }
        got
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fa::remove_dir_all(&self.dir);
    }
}

fn cell<'a>(line: &'a str, name: &str) -> &'a str {
    let key = format!(" {name}=");
    let start = line
        .find(&key)
        .unwrap_or_else(|| panic!("no cell {name} in {line:?}"))
        + key.len();
    let rest = &line[start..];
    let end = rest
        .find(" B=")
        .or_else(|| rest.find(" C="))
        .or_else(|| rest.find(" D="))
        .unwrap_or(rest.len());
    &rest[..end]
}

/// (a) (b) (c): the added definition is selected from the next round on, at the static site
/// and at the dynamic one; the old answer never appears again for that pair; the control pair
/// is untouched.
#[test]
fn an_added_overload_is_selected_by_the_running_loop() {
    let mut s = Session::start("add", &program(SET));
    let before = s.rounds(2);
    for l in &before {
        assert_eq!(
            cell(l, "A"),
            "any-any 12",
            "before the add, the static (Slime, IceWall) site reaches the fallback: {l}"
        );
        assert_eq!(
            cell(l, "B"),
            "any-any 45",
            "before the add, the dynamic site reaches the fallback: {l}"
        );
    }
    s.edit(&format!("{}{ADDED}", program(SET)));
    let report = s.report("added — world 1");
    assert!(
        report.contains("specialisation(s) of 'hit' rebuilt")
            && report.contains("call site(s) patched"),
        "the report names what moved: {report}"
    );
    // The first round selected in world 1.  Rounds compiled before it may still show the
    // old answer (the loop was mid-round); once the new answer appears it must never revert.
    let first = s.round_where(
        |l| cell(l, "A") == "slime-wall 12",
        |l| {
            assert_eq!(
                cell(l, "A"),
                "any-any 12",
                "a round before the swap reads the old world whole: {l}"
            );
        },
    );
    assert_eq!(
        cell(&first, "B"),
        "slime-wall 45",
        "the dynamic site took the new world in the same round: {first}"
    );
    assert_eq!(
        cell(&first, "C"),
        "any-any 64",
        "the control pair (Fireball, Slime) is unchanged: {first}"
    );
    assert_eq!(
        cell(&first, "D"),
        "fire-wall 32",
        "the untouched static site is unchanged: {first}"
    );
    for l in s.rounds(6) {
        assert_eq!(
            cell(&l, "A"),
            "slime-wall 12",
            "a stale specialisation never runs again: {l}"
        );
        assert_eq!(
            cell(&l, "B"),
            "slime-wall 45",
            "a stale specialisation never runs again: {l}"
        );
        assert_eq!(cell(&l, "C"), "any-any 64", "{l}");
    }
}

/// D-disp-2 across a rebuild: a dispatcher over a NULLABLE enum position declares that position
/// at the static selection's nullability — dense here, `hit(a: Entity, b: Entity)` — so the
/// rebuild must recover what the call ROUTED from the specialisation's spelling, or the rebuilt
/// dispatcher loses the leaf a null takes.  A present pair takes the added definition from the
/// next round on; the null keeps reaching the fallback in both worlds.
#[test]
fn a_nullable_dynamic_site_keeps_its_null_leaf_across_a_rebuild() {
    let src = |defs: &str| {
        format!(
            "{ENUM}\n{defs}\nfn spin() -> integer {{\n  s = 0;\n  for i in 0..300000 {{ s += i % 3; }}\n  s\n}}\n\nfn main() {{\n  ns: Entity? = Slime {{ n: 4 }};\n  nw: Entity? = IceWall {{ n: 5 }};\n  nz: Entity? = null;\n  round = 0;\n  while round < 400 {{\n    z = spin();\n    print(\"round {{round}} {{z}}: A={{hit(ns, nw)}} B={{hit(nz, nw)}}\\n\");\n    round += 1;\n  }}\n}}\n"
        )
    };
    let mut s = Session::start("nullable", &src(SET));
    for l in s.rounds(2) {
        assert_eq!(
            cell(&l, "A"),
            "any-any 45",
            "before the add, a present pair reaches the fallback: {l}"
        );
        assert_eq!(
            cell(&l, "B"),
            "any-any null5",
            "a null reaches the fallback: {l}"
        );
    }
    s.edit(&format!("{}{ADDED}", src(SET)));
    let report = s.report("added — world 1");
    assert!(
        report.contains("specialisation(s) of 'hit' rebuilt"),
        "the nullable site's dispatcher is rebuilt: {report}"
    );
    let first = s.round_where(
        |l| cell(l, "A") == "slime-wall 45",
        |l| {
            assert_eq!(
                cell(l, "A"),
                "any-any 45",
                "a round before the swap reads the old world whole: {l}"
            );
        },
    );
    assert_eq!(
        cell(&first, "B"),
        "any-any null5",
        "the rebuilt dispatcher still sends a null to the fallback: {first}"
    );
    for l in s.rounds(4) {
        assert_eq!(cell(&l, "A"), "slime-wall 45", "{l}");
        assert_eq!(cell(&l, "B"), "any-any null5", "{l}");
    }
}

/// (d): an add that ties a pair the running program serves is refused, naming the tuple, and
/// the world is unchanged — the loop keeps its selections.
#[test]
fn an_add_that_ties_a_served_pair_is_refused() {
    // (Fireball, IceWall) at D and at the dynamic sites is taken by `hit(Fireball, Entity)`;
    // adding `hit(Entity, IceWall)` makes it ambiguous (`Disp-Ambiguous`), so the ADD is
    // refused (Q3) rather than the running call.
    let set = "fn hit(f: Fireball, b: Entity) -> text {\n  \"fire-any {f.n}{b.n}\"\n}\n\nfn hit(a: Entity, b: Entity) -> text {\n  \"any-any {a.n}{b.n}\"\n}\n";
    let mut s = Session::start("tie", &program(set));
    let before = s.rounds(2);
    assert_eq!(cell(&before[1], "D"), "fire-any 32", "{}", before[1]);
    s.edit(&format!(
        "{}\nfn hit(a: Entity, w: IceWall) -> text {{\n  \"any-wall {{a.n}}{{w.n}}\"\n}}\n",
        program(set)
    ));
    let refusal = s.report("is refused");
    assert!(
        refusal.contains("the running world is unchanged"),
        "the refusal says the world did not move: {refusal}"
    );
    assert!(
        s.seen_err
            .iter()
            .any(|l| l.contains("is ambiguous at (Fireball, IceWall)")),
        "the refusal names the tuple the set cannot decide: {:?}",
        s.seen_err
    );
    for l in s.rounds(4) {
        assert_eq!(
            cell(&l, "D"),
            "fire-any 32",
            "the world is unchanged after a refused add: {l}"
        );
        assert_eq!(cell(&l, "A"), "any-any 12", "{l}");
    }
}

/// (e) (f): a body edit of the FIRST overload reaches that overload (the watcher keys blocks
/// by declaration head, not by name); a re-signatured overload is refused and the last good
/// body keeps serving.
#[test]
fn a_body_edit_reaches_its_overload_and_a_resignature_is_refused() {
    let mut s = Session::start("edit", &program(SET));
    let _ = s.rounds(2);
    let edited = SET.replace("\"fire-wall {f.n}{w.n}\"", "\"FIRE-WALL-v2 {f.n}{w.n}\"");
    assert_ne!(edited, SET);
    s.edit(&program(&edited));
    let report = s.report("'hit' v1 live");
    assert!(report.contains("call site(s) patched"), "{report}");
    let first = s.round_where(|l| cell(l, "D") == "FIRE-WALL-v2 32", |_| {});
    assert_eq!(
        cell(&first, "A"),
        "any-any 12",
        "the other overload is untouched by a body edit: {first}"
    );
    // (f) the same overload re-signatured: refused whole, v2 keeps serving.
    let resigned = edited.replace(
        "fn hit(f: Fireball, w: IceWall) -> text",
        "fn hit(f: Fireball, w: IceWall, k: integer) -> text",
    );
    assert_ne!(resigned, edited);
    s.edit(&program(&resigned));
    let refusal = s.report("changed its signature; restart to apply");
    assert!(refusal.contains("'hit'"), "{refusal}");
    for l in s.rounds(3) {
        assert_eq!(
            cell(&l, "D"),
            "FIRE-WALL-v2 32",
            "the last good body keeps serving: {l}"
        );
    }
}

/// (g): a brand-new NAME is skipped, as tier 0 always did — nothing calls it.
#[test]
fn a_new_name_is_still_skipped() {
    let mut s = Session::start("newname", &program(SET));
    let _ = s.rounds(2);
    s.edit(&format!(
        "{}\nfn other(n: integer) -> integer {{\n  n + 1\n}}\n",
        program(SET)
    ));
    let _ = s.rounds(6);
    let got = s.quiet_reports(1);
    assert!(
        got.iter().all(|l| l.contains("watching")),
        "a new name reports nothing and changes nothing: {got:?}"
    );
    for l in s.rounds(2) {
        assert_eq!(cell(&l, "A"), "any-any 12", "{l}");
    }
}

/// @PLN165 B7 — `@FR-Disp-World`'s stated limit: a set that holds a GENERIC keeps its static calls
/// direct (no per-spelling stub — `stub_admissible` declines), so an overload added mid-run
/// could reach the dynamic sites and not the static ones.  The add is refused whole and every
/// site keeps answering in the world it started in: the static (Slime, IceWall) site and the
/// dynamic one both keep reaching the generic's instance, the concrete member keeps (Fireball,
/// IceWall).
#[test]
fn an_add_to_a_set_holding_a_generic_is_refused() {
    const SET_G: &str = "fn hit(f: Fireball, w: IceWall) -> text {\n  \"fire-wall {f.n}{w.n}\"\n}\n\nfn hit<T>(a: T, b: Entity) -> text {\n  \"gen {b.n}\"\n}\n";
    let mut s = Session::start("generic", &program(SET_G));
    for l in s.rounds(2) {
        assert_eq!(
            cell(&l, "A"),
            "gen 2",
            "static site at (Slime, IceWall): {l}"
        );
        assert_eq!(
            cell(&l, "B"),
            "gen 5",
            "dynamic site at (Slime, IceWall): {l}"
        );
        assert_eq!(
            cell(&l, "C"),
            "gen 4",
            "dynamic site at (Fireball, Slime): {l}"
        );
        assert_eq!(cell(&l, "D"), "fire-wall 32", "the concrete member: {l}");
    }
    s.edit(&format!("{}{ADDED}", program(SET_G)));
    let report = s.report("is refused");
    assert!(
        report.contains("holds a generic"),
        "the refusal names the limit: {report}"
    );
    for l in s.rounds(4) {
        assert_eq!(cell(&l, "A"), "gen 2", "the world is unchanged: {l}");
        assert_eq!(cell(&l, "B"), "gen 5", "the world is unchanged: {l}");
        assert_eq!(cell(&l, "D"), "fire-wall 32", "{l}");
    }
}

/// A program that says `R <shown>` once a round, for the cells below; `setup` runs once.
fn says(defs: &str, setup: &str, shown: &str) -> String {
    format!(
        "{ENUM}\nstruct Pair {{\n  x: integer,\n  t: text\n}}\n\n{defs}\nfn spin() -> integer {{\n  s = 0;\n  for i in 0..300000 {{ s += i % 3; }}\n  s\n}}\n\nfn main() {{\n  es: Entity = Slime {{ n: 4 }};\n  ew: Entity = IceWall {{ n: 5 }};\n{setup}  round = 0;\n  while round < 400 {{\n    z = spin();\n    if z < 0 {{ print(\"no\"); }}\n    print(\"R {shown}\\n\");\n    round += 1;\n  }}\n}}\n"
    )
}

/// The rounds reach `want`, and stay there.
fn settles(s: &Session, want: &str) {
    let _ = s.round_where(|l| l == want, |_| {});
    for l in s.rounds(3) {
        assert_eq!(l, want);
    }
}

/// (h), loft#3284: a call of the set pushes the buffers its definitions had when the program was
/// parsed.  A definition that answers a literal text has none then and one afterwards, and a
/// record or a list has one from the start; the rebuilt specialisation takes what the running
/// calls push in each case.  The caller is edited after the add: its new body calls the set
/// through the specialisation the program started with.
#[test]
fn an_overload_is_added_whatever_its_set_answers() {
    for (name, answers, slime, any, wall, before, after) in [
        (
            "literal",
            "text",
            "\"slime\"",
            "\"any\"",
            "\"wall\"",
            "slime any",
            "slime wall",
        ),
        (
            "record",
            "Pair",
            "Pair { x: 1, t: \"s\" }",
            "Pair { x: 2, t: \"a\" }",
            "Pair { x: w.n, t: \"w\" }",
            "{x:1,t:\"s\"} {x:2,t:\"a\"}",
            "{x:1,t:\"s\"} {x:5,t:\"w\"}",
        ),
        (
            "list",
            "vector<integer>",
            "[1]",
            "[2, 2]",
            "[w.n, 7, 7]",
            "[1] [2,2]",
            "[1] [5,7,7]",
        ),
    ] {
        let set = format!(
            "fn what(s: Slime) -> {answers} {{\n  {slime}\n}}\n\nfn what(e: Entity) -> {answers} {{\n  {any}\n}}\n"
        );
        let added = format!("\nfn what(w: IceWall) -> {answers} {{\n  {wall}\n}}\n");
        let caller = |mark: &str| {
            format!(
                "\nfn both(a: Entity, b: Entity) -> text {{\n  \"{mark}{{what(a)}} {{what(b)}}\"\n}}\n"
            )
        };
        let prog = |defs: &str| says(defs, "", "{both(es, ew)}");
        let mut s = Session::start(name, &prog(&format!("{set}{}", caller("<"))));
        settles(&s, &format!("R <{before}"));
        s.edit(&prog(&format!("{set}{added}{}", caller("<"))));
        let _ = s.report("added — world 1");
        settles(&s, &format!("R <{after}"));
        s.edit(&prog(&format!("{set}{added}{}", caller(">"))));
        let _ = s.report("'both' v2 live");
        settles(&s, &format!("R >{after}"));
    }
}

/// (i): the new body's closure has a record type and a function the running program did not
/// start with, and its list is a local of its own.  `held` was made by the first body.
#[test]
fn a_new_body_brings_a_closure_and_a_list() {
    let prog = |add: &str, body: &str| {
        says(
            &format!(
                "fn mk(n: integer) -> fn() -> integer {{\n  fn() -> integer {{ n + {add} }}\n}}\n\nfn calc(n: integer) -> integer {{\n{body}}}\n"
            ),
            "  held = mk(4);\n",
            "{held()} {mk(4)()} {calc(4)}",
        )
    };
    let s = Session::start("closure", &prog("1", "  n\n"));
    settles(&s, "R 5 5 4");
    s.edit(&prog(
        "2",
        "  k = n * 3;\n  h = fn() -> integer { k + 1 };\n  h()\n",
    ));
    settles(&s, "R 5 6 13");
    s.edit(&prog(
        "2",
        "  xs = [n, 20];\n  xs += [300];\n  t = 0;\n  for x in xs { t += x; }\n  t\n",
    ));
    settles(&s, "R 5 6 324");
}

/// (j): the variant that is new to the program is named; the function beside it is taken.
#[test]
fn a_changed_type_is_named_and_the_functions_go_on() {
    let calc = |body: &str| {
        says(
            &format!("fn calc() -> integer {{ {body} }}\n"),
            "",
            "{calc()}",
        )
    };
    let mut s = Session::start("type", &calc("1"));
    settles(&s, "R 1");
    s.edit(&calc("2").replace(
        "  Slime { n: integer },\n",
        "  Slime { n: integer },\n  Bat { n: integer },\n",
    ));
    let report = s.report("changed outside a function");
    assert!(report.contains("'Bat'"), "it says what changed: {report}");
    settles(&s, "R 2");
}

/// (k), loft#3285: each program faults at `<<`, and says so with the file and that line.  The
/// edit puts a comment and a function above everything, so no line stays where it was.
#[test]
fn a_fault_after_an_edit_is_placed_in_the_file() {
    const TOP: &str = "// one line more\nfn first() -> integer {\n  1\n}\n\n";
    let fault = "  assert(round < 0, \"too far\"); // <<\n";
    for (name, before, after) in [
        (
            "replaced",
            "fn say(e: Entity, round: integer) -> text {\n  \"a\"\n}\n".to_string(),
            format!("fn say(e: Entity, round: integer) -> text {{\n{fault}  \"b\"\n}}\n"),
        ),
        (
            "added",
            "fn say(s: Slime, round: integer) -> text {\n  \"s\"\n}\n\nfn say(e: Entity, round: integer) -> text {\n  \"a\"\n}\n".to_string(),
            format!("fn say(s: Slime, round: integer) -> text {{\n  \"s\"\n}}\n\nfn say(e: Entity, round: integer) -> text {{\n  \"a\"\n}}\n\nfn say(w: IceWall, round: integer) -> text {{\n{fault}  \"b\"\n}}\n"),
        ),
    ] {
        let mut s = Session::start(name, &says(&before, "", "{say(ew, round)}"));
        settles(&s, "R a");
        let edited = format!("{TOP}{}", says(&after, "", "{say(ew, round)}"));
        s.edit(&edited);
        let at = s.report("-->");
        let line = edited.lines().position(|l| l.contains("<<")).unwrap() + 1;
        assert!(
            at.contains(&format!("world.loft:{line}:")),
            "{name}: the fault stands at line {line}: {at}"
        );
    }
}
