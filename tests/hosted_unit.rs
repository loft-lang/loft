// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@PLN206 P4` — a library adopted as a hosted C unit works on the interpreter's own stores
//! (`doc/claude/plans/206-one-store-model/p3-p4-design.md`).  `tests/lib/hostedlib` answers a
//! record through the caller's buffer, grows a vector field in the caller's store two hundred
//! times, walks it, reads a text: the program that uses it must answer as it does interpreted,
//! under `LOFT_POISON`, with every call dispatched into the C (`LOFT_REQUIRE_NATIVE`), and the
//! profiler counting those calls, which proves they ran there.
//!
//! @falsified-at: none — the route is new, so the receipt is a SABOTAGE (2026-11-22): with
//!   `loft_store_make`'s `loft_host_sync()` struck (`src/c/loft_rt.h`), the unit keeps the table it
//!   read before the interpreter added the store; `deep(400)` makes it move.
//!   CHANNEL: the exit status.  WITNESS: "hosted: error: write to a locked store".
//!   HOLDS: the interpreted run.  Without `deep` the table never moved and the sabotage passed:
//!   a stale length only skipped frees, which `LOFT_STRICT_STORES` now fails too.
//!   A second SABOTAGE (2026-11-22): with `hosted::bridge` carrying an iterator again, the unit
//!   answers `upto` from its own coroutine table.  WITNESS: "assertion failed: upto 0" and a
//!   refused free of store #65534.
use loft::file_access as fa;
use loft::platform::process::harness_command;

const SCRIPT: &str = "tests/lib/hostedlib_main.loft";

fn have_cc() -> bool {
    harness_command("cc")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// A private copy of the package, so the artifact this run builds is its own.
fn private_lib(tag: &str) -> std::path::PathBuf {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let lib = std::env::temp_dir().join(format!("loft-hosted-unit-{tag}-{}", std::process::id()));
    let _ = fa::remove_dir_all(&lib);
    let pkg = lib.join("hostedlib");
    fa::create_dir_all(pkg.join("src")).expect("package dir");
    for f in ["loft.toml", "src/hostedlib.loft"] {
        let text = fa::read_to_string(root.join("tests/lib/hostedlib").join(f)).expect("read");
        fa::write(pkg.join(f), text).expect("write");
    }
    lib
}

fn run(lib: &std::path::Path, hosted: bool) -> (bool, String, String) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut cmd = harness_command(env!("CARGO_BIN_EXE_loft"));
    cmd.arg("--interpret")
        .arg("--lib")
        .arg(lib)
        .arg(root.join(SCRIPT))
        .env("LOFT_NO_CACHE", "1");
    if hosted {
        cmd.env("LOFT_REQUIRE_NATIVE", "1")
            .env("LOFT_POISON", "1")
            .env("LOFT_STRICT_STORES", "1")
            .env("LOFT_PROFILE", "1");
    } else {
        cmd.env("LOFT_NO_NATIVE_LIBS", "1");
    }
    let out = cmd.output().expect("run loft");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn a_hosted_c_library_works_on_the_interpreters_stores() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let lib = private_lib("answers");
    let (ok, want, err) = run(&lib, false);
    assert!(ok, "interpreted: {err}");
    assert_eq!(want, "alpha 27 54 20100 201 2 32\n");
    let (ok, got, err) = run(&lib, true);
    assert!(ok, "hosted: {err}");
    assert_eq!(got, want, "the hosted unit answers as the interpreter does");
    // The positive control: the calls ran in the C (the profiler counts each one that left the
    // interpreter), and what was built is a C unit.
    let calls: u32 = err
        .split("LIBRARIES (")
        .nth(1)
        .and_then(|r| r.split(' ').next())
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    assert!(calls >= 8, "the library's calls ran in the unit: {err}");
    let built = fa::read_dir(lib.join("hostedlib/native-auto"))
        .expect("native-auto")
        .iter()
        .any(|e| fa::has_extension(e.os_spelling(), "c"));
    assert!(built, "a hosted C unit was built");
    let _ = fa::remove_dir_all(&lib);
}

/// `@PLN206 P4d` — `LOFT_HOSTED_VERIFY` runs each adopted call compiled and interpreted and finds
/// the two worlds alike; with a write planted in the unit (`LOFT_HOSTED_PLANT`) it stops at the
/// call that made it, naming the function and the record.
///
/// @falsified-at: none — the receipt is the plant itself: without the verify the planted byte
///   surfaces three statements later as a wrong total; with it, at `fill`.
///   CHANNEL: the exit status and the message.  WITNESS: "`fill` leaves another world".
///   A SABOTAGE (2026-11-22): with a unit's text answers one byte short (`loft_la_set_text`),
///   the run stops at `label_of`.  WITNESS: "the answer is \"hosted:4\" interpreted,
///   \"hosted:\" compiled".
///   A SABOTAGE (2026-11-22): with the file layer struck from what reaches outside the stores
///   (`hosted_verify::reaches_outside`), `append_word` runs twice.  WITNESS: "file 16 bytes".
///   A SABOTAGE (2026-11-22): with the comparison by value struck (`hosted_verify.rs`), the
///   sound run stops at `rename`.  WITNESS: "`rename` leaves another world".
///   A SABOTAGE (2026-11-23): with a text answer written into whatever destination the shared
///   field holds after the call (`extensions.rs`, `bridge_text_dest.take()`), a nested call
///   inside the interpreted twin takes the outer call's.  WITNESS: "`to_text` leaves another
///   world compiled than interpreted: the answer is \"\" interpreted".
///   A SABOTAGE (2026-11-23): with every text work slot of a bridge call handed one buffer
///   (`hosted::bridge`), `framed`'s local is emptied while its answer is built.  WITNESS: "the
///   answer is \"ab:4\\n#4\" interpreted, \"\\n#0\" compiled".
///   A SABOTAGE (2026-11-23): with a constant's store left holding an earlier store's words
///   past the constant's (`loft_const_store`), the unit's first call walks them as blocks.
///   WITNESS: "SIGBUS caught" (`hostedlib_main.loft`'s `churn`).
///   A SABOTAGE (2026-11-23): with `exp` a power of E again (`default/01_code.loft`), the unit's
///   C `pow` and the interpreter answer `decay` apart.  WITNESS: "the answer's bits are
///   0x3f98a9fb43afe516 interpreted, 0x3f98a9fb43afe518 compiled".
///   A SABOTAGE (2026-11-23): with every leaf of a tuple argument read from its first slot
///   (`hosted::bridge`), `spread` answers wrong.  WITNESS: "assertion failed: spread".
///   A SABOTAGE (2026-11-23): with a `&` argument's slot not written back after the call
///   (`hosted::bridge`).  WITNESS: "the `&` argument `x` holds 2a00000000000000 interpreted,
///   2800000000000000 compiled", and without the verify "assertion failed: bump 40".
///   A SABOTAGE (2026-11-23): with the twin started from the slot the compiled call left
///   (`hosted_verify.rs`, the restore struck), `bump` adds twice.  WITNESS: "holds
///   2c00000000000000 interpreted".
///   A SABOTAGE (2026-11-23): with a function value the program hands in left untagged
///   (`loft_la_fn`), the unit looks the program's number up among its own functions.
///   WITNESS: "`twice_by` … the answer's bits are 0x8 interpreted, 0x8000000000000000 compiled",
///   and without the verify "assertion failed: twice_by null".
///   A SABOTAGE (2026-11-23): with a unit parking stores across calls (`loft_host_enter`
///   leaving `cx->no_park` off), `styled`'s lifted record is never freed.  WITNESS:
///   "[strict-store] NEVER FREED: 1 stores not freed at program exit: kt=100 Bag×1".
///   A SABOTAGE (2026-11-23): with the unit's generator step answering "ended" after every
///   step (`loft_shared_gen_next`), `upto` yields nothing.  WITNESS: "assertion failed: upto 0".
///   And a SABOTAGE (2026-11-22): with the verify going on in the compiled COPY of the world
///   (`hosted_verify.rs` before the twin ran on the copy), the caller's loop text points into
///   a buffer the swap freed.  WITNESS: the "nested views" assertion of `hostedlib_main.loft`.
#[test]
fn the_hosted_verify_passes_a_sound_unit_and_names_a_planted_write() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let run_verify = |plant: bool| {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let lib = private_lib(if plant { "plant" } else { "verify" });
        let mut cmd = harness_command(env!("CARGO_BIN_EXE_loft"));
        cmd.env("LOFT_REQUIRE_NATIVE", "1");
        cmd.arg("--interpret")
            .arg("--lib")
            .arg(&lib)
            .arg(root.join(SCRIPT))
            .env("LOFT_NO_CACHE", "1")
            .env("LOFT_POISON_CLAIM", "1")
            .env("LOFT_STRICT_STORES", "1")
            .env("LOFT_HOSTED_VERIFY", "1");
        if plant {
            cmd.env("LOFT_HOSTED_PLANT", "1");
        }
        let out = cmd.output().expect("run loft");
        let _ = fa::remove_dir_all(&lib);
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let (ok, out, err) = run_verify(false);
    assert!(ok, "a sound unit verifies: {err}");
    assert_eq!(out, "alpha 27 54 20100 201 2 32\n");
    // `rename` writes a text the interpreter writes in place and the open unit writes anew:
    // the same value placed otherwise, accepted by value (`@FR-H-TextReplace`).
    assert!(
        err.contains("alike in value, placed otherwise"),
        "the verify compares a store by value when its bytes differ: {err}"
    );
    let (ok, _, err) = run_verify(true);
    assert!(!ok, "a planted write is caught");
    assert!(
        err.contains("`fill` leaves another world compiled than interpreted"),
        "the verify names the call that wrote it: {err}"
    );
}

/// `@PLN206 P5` — a hosted unit runs in any program, not only the one that built it: built by
/// `hostedlib_main.loft`, it is adopted by `hostedlib_shift_main.loft`, which loads
/// `tests/lib/hostedshift` first and so numbers `hostedlib`'s types otherwise.  The unit names
/// a type by the building program's number and translates it by key where it crosses into a
/// store (`loft_tp_out`, `loft_tp_in`); the verify compares every store's root type and the
/// answer's, so a crossing left untranslated stops the run.
///
/// @falsified-at: none — a SABOTAGE (2026-11-22): with `loft_tp_out` answering its argument
///   (`src/c/loft_store.h`), the shifted program stops at the first record answer.
///   CHANNEL: the exit status and the message.  WITNESS: "`bag_new` leaves another world
///   compiled than interpreted: the answer's store holds type 107 interpreted, 100 compiled"
///   (the numbers of that build).  HOLDS: the building program, whose numbers are the unit's.
#[test]
fn a_hosted_unit_built_by_one_program_runs_in_another() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let lib = private_lib("shift");
    let pkg = lib.join("hostedshift");
    fa::create_dir_all(pkg.join("src")).expect("package dir");
    for f in ["loft.toml", "src/hostedshift.loft"] {
        let text = fa::read_to_string(root.join("tests/lib/hostedshift").join(f)).expect("read");
        fa::write(pkg.join(f), text).expect("write");
    }
    let run_one = |script: &str| {
        let out = harness_command(env!("CARGO_BIN_EXE_loft"))
            .env("LOFT_REQUIRE_NATIVE", "1")
            .arg("--interpret")
            .arg("--lib")
            .arg(&lib)
            .arg(root.join(script))
            .env("LOFT_NO_CACHE", "1")
            .env("LOFT_POISON_CLAIM", "1")
            .env("LOFT_STRICT_STORES", "1")
            .env("LOFT_HOSTED_VERIFY", "1")
            .output()
            .expect("run loft");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let (ok, out, err) = run_one(SCRIPT);
    assert!(ok, "the building program: {err}");
    assert_eq!(out, "alpha 27 54 20100 201 2 32\n");
    let units = |lib: &std::path::Path| {
        fa::read_dir(lib.join("hostedlib/native-auto"))
            .map(|d| {
                d.iter()
                    .filter_map(|p| p.file_name())
                    .filter(|n| n.ends_with(".dylib") || n.ends_with(".so") || n.ends_with(".dll"))
                    .count()
            })
            .unwrap_or(0)
    };
    assert_eq!(units(&lib), 1, "the building program built one unit");
    let (ok, out, err) = run_one("tests/lib/hostedlib_shift_main.loft");
    let _ = fa::remove_dir_all(&lib);
    assert!(
        ok,
        "the shifted program adopts the unit and verifies: {err}"
    );
    assert_eq!(out, "alpha 27 54 20100 201 2 32 7\n");
    assert!(
        err.contains("call(s) compiled and interpreted alike") && !err.contains(": 0 call(s)"),
        "calls crossed the unit: {err}"
    );
}

/// `@PLN206 P5` — the C runtime reads and writes a store's root type only through `LOFT_KNOWN`
/// and `LOFT_SET_KNOWN`, which a hosted unit translates by key (`src/c/loft_store.h`); a raw
/// `known` is marked `LOFT_RAW_KNOWN` with why it may see the store as it is in memory.  A raw
/// one unmarked is a crossing the translation never sees: in a program that numbers types
/// otherwise it reads or writes another type, and nothing says so.
///
/// @falsified-at: none — a SABOTAGE (2026-11-22): with `loft_rt.h`'s image mint writing
///   `s->known = tp;` again, the scan names that line.  CHANNEL: the assertion.  WITNESS:
///   "src/c/loft_rt.h:2694: s->known = tp;".
#[test]
fn the_c_runtime_reaches_a_stores_type_only_through_its_translation() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/c");
    let mut raw = Vec::new();
    for p in fa::read_dir(&root).expect("src/c") {
        let Some(name) = p.file_name().map(str::to_string) else {
            continue;
        };
        if !name.ends_with(".h") {
            continue;
        }
        let text = fa::read_to_string(root.join(&name)).expect("read");
        for (i, line) in text.lines().enumerate() {
            let t = line.trim_start();
            if t.starts_with("/*") || t.starts_with('*') || line.contains("LOFT_RAW_KNOWN") {
                continue;
            }
            if t.starts_with("#define LOFT_KNOWN") || t.starts_with("#define LOFT_SET_KNOWN") {
                continue;
            }
            let hit = line.match_indices("known").any(|(at, _)| {
                let before = &line[..at];
                let after = line[at + 5..].chars().next();
                (before.ends_with('.') || before.ends_with("->"))
                    && !after.is_some_and(|c| c.is_alphanumeric() || c == '_')
            });
            if hit {
                raw.push(format!("src/c/{name}:{}: {}", i + 1, line.trim()));
            }
        }
    }
    assert!(
        raw.is_empty(),
        "a store's type reached without LOFT_KNOWN / LOFT_SET_KNOWN (mark a deliberate one \
         LOFT_RAW_KNOWN):\n{}",
        raw.join("\n")
    );
}

/// `@FR-C-Publish`, loft#3212 — `LOFT_PUB_SET` and its siblings hold the lock of the published data
/// while they work out what they are given, where the compiler has no atomics.  A call there may
/// want that lock itself, and the thread then waits for itself: `loft_now_us` on Windows did, at
/// the first fault a program with threads logged.
///
/// @falsified-at: 4f46e552e7 — the scan names two lines.  CHANNEL: the assertion.  WITNESS:
///   "loft_log.h: LOFT_PUB_SET(loft_lg.checked_us, loft_now_us(cx));".
#[test]
fn a_published_value_is_worked_out_before_the_lock() {
    fn holds_a_call(line: &str) -> bool {
        line.match_indices("LOFT_PUB_").any(|(at, _)| {
            let Some(open) = line[at..].find('(') else {
                return false;
            };
            let given = &line[at + open + 1..];
            let mut depth = 1;
            let mut before = ' ';
            for c in given.chars() {
                match c {
                    '(' if before.is_alphanumeric() || before == '_' => return true,
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    _ => {}
                }
                if depth == 0 {
                    return false;
                }
                before = c;
            }
            false
        })
    }
    assert!(holds_a_call("LOFT_PUB_SET(a, b(c));"));
    assert!(!holds_a_call("LOFT_PUB_SET(a, (long) c); f(d);"));
    let mut calls = Vec::new();
    for p in
        fa::read_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/c")).expect("src/c")
    {
        if p.extension().is_none_or(|e| e != "h") {
            continue;
        }
        for (i, line) in fa::read_to_string(&p).expect("read").lines().enumerate() {
            let t = line.trim_start();
            let prose = ["/*", "*", "//", "#define"]
                .iter()
                .any(|w| t.starts_with(w));
            if !prose && holds_a_call(line) {
                let name = p.file_name().unwrap_or_default();
                calls.push(format!("{name}:{}: {t}", i + 1));
            }
        }
    }
    assert!(
        calls.is_empty(),
        "a call inside LOFT_PUB_…, which holds the lock while it runs (take the value first):\n{}",
        calls.join("\n")
    );
}

/// `@PLN206 P5` — a library's `[c] shim` is one image in the process: the hosted unit links the
/// shim's shared library, the one the interpreter opened for the parse, so a shim's state (a
/// counter, a generator, a device table) is one whichever side calls it.  A copy linked in from
/// the shim's archive is a second state; which copy an interpreted `#c` call then reaches is the
/// platform's lookup order, so the writer's choice is what this holds: the unit names the
/// shared library and carries no archive.  `bump` runs in the unit and `label` interprets.
///
/// @falsified-at: none — a SABOTAGE (2026-11-22): with the hosted branch of `c_libraries`
///   switched off (`src/c/mod.rs`), the unit links `libhostedshim_shim_….a` whole.  CHANNEL:
///   the unit's link lines.  WITNESS: no link line names the shim's shared library.  HOLDS:
///   `9 count 9` (this platform's lookup reached the unit's copy).
#[test]
fn a_hosted_unit_shares_its_shim_with_the_interpreter() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let lib = std::env::temp_dir().join(format!("loft-hosted-unit-shim-{}", std::process::id()));
    let _ = fa::remove_dir_all(&lib);
    let pkg = lib.join("hostedshim");
    for f in ["loft.toml", "src/hostedshim.loft", "c/hostedshim.c"] {
        let to = pkg.join(f);
        fa::create_dir_all(to.parent().expect("parent")).expect("package dir");
        let text = fa::read_to_string(root.join("tests/lib/hostedshim").join(f)).expect("read");
        fa::write(to, text).expect("write");
    }
    let out = harness_command(env!("CARGO_BIN_EXE_loft"))
        .env("LOFT_REQUIRE_NATIVE", "1")
        .arg("--interpret")
        .arg("--lib")
        .arg(&lib)
        .arg(root.join("tests/lib/hostedshim_main.loft"))
        .env("LOFT_NO_CACHE", "1")
        .output()
        .expect("run loft");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let unit: String = fa::read_dir(pkg.join("native-auto"))
        .unwrap_or_default()
        .iter()
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.starts_with("loft_auto") && n.ends_with(".c"))
        })
        .map(|p| fa::read_to_string(p.native()).unwrap_or_default())
        .collect();
    let _ = fa::remove_dir_all(&lib);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(stdout, "9 count 9\n");
    let links: Vec<&str> = unit
        .lines()
        .filter_map(|l| l.strip_prefix("/* link: ")?.strip_suffix(" */"))
        .collect();
    assert!(
        links
            .iter()
            .any(|l| l.contains("hostedshim_shim") && !l.ends_with(".a")),
        "the unit links the shim's shared library: {links:?}"
    );
    assert!(
        !unit.contains("/* shim-archive:") && !links.iter().any(|l| l.ends_with(".a")),
        "the unit carries no copy of the shim: {links:?}"
    );
}

/// `@PLN206 P5` — the verify's interpreted twin answers where an interpreted caller reads: a
/// library of two modules (`tests/lib/hostedmods`, as `mesh3d` is) whose `quad` builds each
/// corner from `geo::v3` answers handed to `vtx`.  The twin interprets those calls too and hands
/// each the caller's hidden buffer (`State::call_back_into`); answered into a store of its own,
/// the interpreted caller read an unwritten buffer.
///
/// @falsified-at: none — a SABOTAGE (2026-11-22): with the twin handed no buffers
///   (`twin_call` passing `&dests[..0]`), the sound run stops.  CHANNEL: the exit status and
///   the message.  WITNESS: "`quad` leaves another world compiled than interpreted: the answer
///   is {name:\"quad\",vs:[{pos:{x:0,y:0,z:0}".  HOLDS: the compiled answer.
#[test]
fn the_verify_twin_answers_where_an_interpreted_caller_reads() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let lib = std::env::temp_dir().join(format!("loft-hosted-unit-mods-{}", std::process::id()));
    let _ = fa::remove_dir_all(&lib);
    let pkg = lib.join("hostedmods");
    for f in [
        "loft.toml",
        "src/hostedmods.loft",
        "src/geo.loft",
        "src/shape.loft",
    ] {
        let to = pkg.join(f);
        fa::create_dir_all(to.parent().expect("parent")).expect("package dir");
        let text = fa::read_to_string(root.join("tests/lib/hostedmods").join(f)).expect("read");
        fa::write(to, text).expect("write");
    }
    let out = harness_command(env!("CARGO_BIN_EXE_loft"))
        .env("LOFT_REQUIRE_NATIVE", "1")
        .arg("--interpret")
        .arg("--lib")
        .arg(&lib)
        .arg(root.join("tests/lib/hostedmods_main.loft"))
        .env("LOFT_NO_CACHE", "1")
        .env("LOFT_POISON_CLAIM", "1")
        .env("LOFT_HOSTED_VERIFY", "1")
        .output()
        .expect("run loft");
    let _ = fa::remove_dir_all(&lib);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "quad -0.5 0.5\n");
    assert!(
        err.contains("call(s) compiled and interpreted alike"),
        "{err}"
    );
}

/// A call back from a hosted unit into the interpreter leaves the interpreter's call stack as it
/// found it: `tests/lib/hostedcallback`'s `apply` calls a lambda of the program twice, and
/// `stack_trace()` in the caller still sees every frame.  The callee's `Return` pops the frame the
/// re-entry pushed, and the run's end popped one more — the caller's — once per call-back, and
/// with it the depth the hand-up lists are keyed by (`State::reentry_floor`).  The same answer
/// interpreted and hosted.
///
/// @falsified-at: none — a SABOTAGE (2026-11-24): with `pop_entry_frame` popping regardless of
///   the floor (`src/state/mod.rs`), the hosted run prints `11 16 3 1`.  CHANNEL: stdout.
///   WITNESS: the last depth, 1 against 3.  HOLDS: the interpreted run and both answers.
#[test]
fn a_call_back_into_the_interpreter_keeps_its_callers_frames() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let lib = std::env::temp_dir().join(format!("loft-hosted-unit-cb-{}", std::process::id()));
    let _ = fa::remove_dir_all(&lib);
    let pkg = lib.join("hostedcallback");
    for f in ["loft.toml", "src/hostedcallback.loft"] {
        let to = pkg.join(f);
        fa::create_dir_all(to.parent().expect("parent")).expect("package dir");
        let text = fa::read_to_string(root.join("tests/lib/hostedcallback").join(f)).expect("read");
        fa::write(to, text).expect("write");
    }
    for hosted in [false, true] {
        let mut cmd = harness_command(env!("CARGO_BIN_EXE_loft"));
        cmd.arg("--interpret")
            .arg("--lib")
            .arg(&lib)
            .arg(root.join("tests/lib/hostedcallback_main.loft"))
            .env("LOFT_NO_CACHE", "1");
        if hosted {
            cmd.env("LOFT_REQUIRE_NATIVE", "1");
        } else {
            cmd.env("LOFT_NO_NATIVE_LIBS", "1");
        }
        let out = cmd.output().expect("run loft");
        assert_eq!(
            (
                out.status.success(),
                String::from_utf8_lossy(&out.stdout).as_ref()
            ),
            (true, "11 16 3 3\n"),
            "hosted={hosted}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let _ = fa::remove_dir_all(&lib);
}

/// `@PLN206 P5` — a library adopted with no C compiler: what one run built (the hosted unit, the
/// `[c] shim`) serves a run that cannot run `cc`, as a prebuilt library does.  A shim's name
/// carries the compiler's identity, which a run without one cannot compute: the shim is found by
/// its sources key (`c_shim::source_key`, the `.src` beside it).
///
/// @falsified-at: none — a SABOTAGE (2026-11-22): with the `.src` beside a built shim not written
///   (`c_shim::build`), the run without a compiler stops at the parse.  CHANNEL: the exit status.
///   WITNESS: "`[c] shim` needs a C compiler and `cc` could not be run".
#[test]
fn a_library_built_once_is_adopted_with_no_c_compiler() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let lib = std::env::temp_dir().join(format!("loft-hosted-unit-nocc-{}", std::process::id()));
    let _ = fa::remove_dir_all(&lib);
    let pkg = lib.join("hostedshim");
    for f in ["loft.toml", "src/hostedshim.loft", "c/hostedshim.c"] {
        let to = pkg.join(f);
        fa::create_dir_all(to.parent().expect("parent")).expect("package dir");
        let text = fa::read_to_string(root.join("tests/lib/hostedshim").join(f)).expect("read");
        fa::write(to, text).expect("write");
    }
    let empty = lib.join("no-cc");
    fa::create_dir_all(&empty).expect("empty dir");
    let run = |path: Option<&std::path::Path>| {
        let mut cmd = harness_command(env!("CARGO_BIN_EXE_loft"));
        cmd.arg("--interpret")
            .arg("--lib")
            .arg(&lib)
            .arg(root.join("tests/lib/hostedshim_main.loft"))
            .env("LOFT_NO_CACHE", "1")
            .env("LOFT_REQUIRE_NATIVE", "1");
        // No compiler: none on PATH, and `LOFT_CC` naming one that does not exist.  An emptied
        // PATH alone hides none that `LOFT_CC` names by its whole path: the Windows runners name
        // MSYS2's gcc, which then still ran and failed without its tools, a refusal rather than
        // no compiler; and unset, Windows looks for MSVC's `cl` past PATH.
        if let Some(p) = path {
            cmd.env("PATH", p).env("LOFT_CC", "loft-no-such-c-compiler");
        }
        let out = cmd.output().expect("run loft");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let (ok, out, err) = run(None);
    assert!(ok, "the run that builds: {err}");
    assert_eq!(out, "9 count 9\n");
    let (ok, out, err) = run(Some(&empty));
    let _ = fa::remove_dir_all(&lib);
    assert!(
        ok,
        "the run without a compiler adopts what was built: {err}"
    );
    assert_eq!(out, "9 count 9\n");
}

/// `@PLN206 P5` — a hosted unit is the library's, the same text wherever it is built: generated
/// from the library alone (`native_artifact::parse_library_alone`) and naming its sources from
/// the package's parent directory (`Cx::source_name`), so a unit built by a library's CI is the
/// unit a user's machine would build.  The same package built by `loft build-native` in two
/// directories writes byte-identical C.
///
/// @falsified-at: none — a SABOTAGE (2026-11-22): with `Cx::source_name` answering the file as
///   it was found, the two units differ in every fault site and frame.  CHANNEL: the comparison
///   of the two `.c` files.  WITNESS: "the units differ".
#[test]
fn a_hosted_unit_is_the_same_text_wherever_it_is_built() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let build = |tag: &str| {
        let lib = std::env::temp_dir().join(format!(
            "loft-hosted-unit-text-{tag}-{}",
            std::process::id()
        ));
        let _ = fa::remove_dir_all(&lib);
        let pkg = lib.join("hostedlib");
        fa::create_dir_all(pkg.join("src")).expect("package dir");
        for f in ["loft.toml", "src/hostedlib.loft"] {
            let text = fa::read_to_string(root.join("tests/lib/hostedlib").join(f)).expect("read");
            fa::write(pkg.join(f), text).expect("write");
        }
        let out = harness_command(env!("CARGO_BIN_EXE_loft"))
            .env("LOFT_REQUIRE_NATIVE", "1")
            .arg("build-native")
            .arg(&pkg)
            .env("LOFT_NO_CACHE", "1")
            .output()
            .expect("run loft build-native");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let report = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(report.contains("backend: c"), "a C unit says so: {report}");
        let unit: String = fa::read_dir(pkg.join("native-auto"))
            .unwrap_or_default()
            .iter()
            .filter(|p| {
                p.file_name()
                    .is_some_and(|n| n.starts_with("loft_auto") && n.ends_with(".c"))
            })
            .map(|p| fa::read_to_string(p.native()).unwrap_or_default())
            .collect();
        let _ = fa::remove_dir_all(&lib);
        unit
    };
    let (a, b) = (build("a"), build("b"));
    assert!(!a.is_empty(), "the unit was written");
    assert!(a == b, "the units differ");
}

/// A library's own function named like a stdlib native is the library's: a unit that reaches
/// `crt::file_map` (the self-hosted front end's library) reaches no mapped file, so it is built
/// without the foreign-store layer a hosted unit cannot carry.  The define is the stdlib's
/// `file_map` only (`c::unit_defines`, `Definition::is_stdlib`).
///
/// @falsified-at: none — a SABOTAGE (2026-11-23): with the test by name alone again
///   (`unit_defines`, `def.is_stdlib()` struck), the unit fails `cc`.  CHANNEL: the exit status.
///   WITNESS: "a hosted unit keeps no store field of its own".
#[test]
fn a_library_function_named_like_a_stdlib_native_builds_as_a_hosted_unit() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let lib = std::env::temp_dir().join(format!("loft-hosted-unit-name-{}", std::process::id()));
    let _ = fa::remove_dir_all(&lib);
    let pkg = lib.join("maplib");
    fa::create_dir_all(pkg.join("src")).expect("package dir");
    fa::write(
        pkg.join("loft.toml"),
        "[package]\nname    = \"maplib\"\nversion = \"0.1.0\"\nloft    = \">=0.8\"\n\n\
         [library]\nentry   = \"src/maplib.loft\"\n",
    )
    .expect("write manifest");
    fa::write(
        pkg.join("src/maplib.loft"),
        "pub fn file_map(out: vector<integer>, n: integer) -> integer {\n  \
         for i in 0..n { out += [i * 3]; }\n  out.len()\n}\n",
    )
    .expect("write library");
    let prog = lib.join("main.loft");
    fa::write(
        &prog,
        "use maplib;\n\nfn main() {\n  v: vector<integer> = [];\n  \
         n = maplib::file_map(v, 5);\n  println(\"{n} {v}\");\n}\n",
    )
    .expect("write program");
    let run = |hosted: bool| {
        let mut cmd = harness_command(env!("CARGO_BIN_EXE_loft"));
        cmd.arg("--interpret")
            .arg("--lib")
            .arg(&lib)
            .arg(&prog)
            .env("LOFT_NO_CACHE", "1");
        if hosted {
            cmd.env("LOFT_LIB_BACKEND", "c")
                .env("LOFT_REQUIRE_NATIVE", "1");
        } else {
            cmd.env("LOFT_NO_NATIVE_LIBS", "1");
        }
        let out = cmd.output().expect("run loft");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let (ok, want, err) = run(false);
    assert!(ok, "interpreted: {err}");
    assert_eq!(want, "5 [0,3,6,9,12]\n");
    let (ok, got, err) = run(true);
    assert!(ok, "hosted: {err}");
    assert_eq!(got, want, "the hosted unit answers as the interpreter does");
    let _ = fa::remove_dir_all(&lib);
}

/// A hosted unit works on the interpreter's own `Store` structs, so the byte that says a store
/// is locked must mean the same on both sides: the C writes the lock's KIND there
/// (`LOFT_RO_*`, read back for its locked-write advice), and the interpreter reads the same
/// values (`Store::RO_*`).  Held as a `bool` on the Rust side, a constant's kind 2 was
/// undefined behaviour that a release build read as "not locked", so the strict-store check
/// reported the unit's constant store as never freed.
#[test]
fn the_lock_byte_names_the_same_kinds_in_the_interpreter_and_the_c() {
    let header = fa::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/c/loft_rt.h"),
    )
    .expect("loft_rt.h");
    let define = |name: &str| -> u8 {
        header
            .lines()
            .find_map(|l| l.strip_prefix(&format!("#define {name} ")))
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or_else(|| panic!("{name} is defined in loft_rt.h"))
    };
    assert_eq!(define("LOFT_RO_LOCK"), loft::store::Store::RO_LOCK);
    assert_eq!(define("LOFT_RO_CONST"), loft::store::Store::RO_CONST);
    assert_eq!(define("LOFT_RO_FOREIGN"), loft::store::Store::RO_FOREIGN);
}

/// `@PLN231 W8b` (`@FR-G-Iface` × `@F128`) — a `use`d package declaring `pub interface`
/// superbounds, associated types, default `fn` templates, and `pub` generic functions builds its
/// hosted C unit cleanly (`3 of 3` concrete functions carried) without mistaking interface member
/// stubs, bound-holder stubs, or caller-minted monomorphs for missing native exports, and verifies
/// byte-for-byte under `LOFT_REQUIRE_NATIVE=1 LOFT_HOSTED_VERIFY=1`.
#[test]
fn a_library_declaring_interfaces_and_generics_builds_and_verifies_its_hosted_unit() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let lib = std::env::temp_dir().join(format!("loft-hosted-iface-{}", std::process::id()));
    let _ = fa::remove_dir_all(&lib);
    let pkg = lib.join("w67lib");
    fa::create_dir_all(pkg.join("src")).expect("package dir");
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let probes = root.join("doc/claude/plans/231-against-rust/probes");
    fa::write(
        pkg.join("loft.toml"),
        fa::read_to_string(probes.join("lib92/w67lib/loft.toml")).expect("read manifest"),
    )
    .expect("write manifest");
    fa::write(
        pkg.join("src/w67lib.loft"),
        fa::read_to_string(probes.join("lib92/w67lib/src/w67lib.loft")).expect("read library"),
    )
    .expect("write library");
    let mut cmd = harness_command(env!("CARGO_BIN_EXE_loft"));
    cmd.arg("--interpret")
        .arg("--lib")
        .arg(&lib)
        .arg(probes.join("92-lib-crossing.loft"))
        .env("LOFT_NO_CACHE", "1")
        .env("LOFT_REQUIRE_NATIVE", "1")
        .env("LOFT_STRICT_STORES", "1")
        .env("LOFT_POISON_CLAIM", "1")
        .env("LOFT_HOSTED_VERIFY", "1");
    let out = cmd.output().expect("run loft");
    let err = String::from_utf8_lossy(&out.stderr);
    let _ = fa::remove_dir_all(&lib);
    assert!(
        out.status.success(),
        "hosted interface+generic library must build and verify: {err}"
    );
    assert!(
        err.contains("the unit carries 3 of 3 function(s)"),
        "expected 3 concrete functions carried: {err}"
    );
    assert!(
        err.contains("compiled and interpreted alike"),
        "expected hosted verify agreement: {err}"
    );
}

/// loft#2758, `@FR-H-FreeAll` — the residue at exit is the stores the program did not free, and
/// the JNull sentinel a JSON lookup that misses answers is not one: it lives for the run.  A
/// library's hosted unit made its own sentinel `pinned` only, which the C leak scan skips and the
/// interpreter's does not (that one skips LOCKED stores, as its own sentinel is), so a program
/// whose library looked up a missing field was told one store was never freed: `kt=65535 ?×1`.
///
/// @falsified-at: c8527ba0e — the hosted run exit 1 -> 0 under `LOFT_STRICT_STORES`.
///   CHANNEL: the exit status and stderr.  WITNESS: "1 stores not freed at program exit:
///   kt=65535".  HOLDS: the interpreted run (`LOFT_NO_NATIVE_LIBS`), clean before and after.
#[test]
fn a_json_lookup_that_misses_in_a_hosted_unit_leaves_no_store_at_exit() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let lib = std::env::temp_dir().join(format!("loft-hosted-jnull-{}", std::process::id()));
    let _ = fa::remove_dir_all(&lib);
    let pkg = lib.join("jtree");
    fa::create_dir_all(pkg.join("src")).expect("package dir");
    fa::write(
        pkg.join("loft.toml"),
        "[package]\nname = \"jtree\"\nversion = \"0.1.0\"\nloft = \">=2026.11.0\"\n\n\
         [library]\nentry = \"src/jtree.loft\"\n",
    )
    .expect("write manifest");
    fa::write(
        pkg.join("src/jtree.loft"),
        "// Counts the nodes under node `ni`; a node without `children` is a lookup that misses.\n\
         pub fn walk(doc: const JsonValue, ni: integer) -> integer {\n\
         \x20 nd = doc.field(\"nodes\").item(ni);\n\
         \x20 n = 1;\n\
         \x20 kids = nd.field(\"children\");\n\
         \x20 for k in 0..kids.len() { n += walk(doc, kids.item(k).as_long() as integer ?? 0); }\n\
         \x20 n\n\
         }\n",
    )
    .expect("write library");
    let main = lib.join("main.loft");
    fa::write(
        &main,
        "use jtree::*;\nfn main() {\n\
         \x20 doc = json_parse(\"{{\\\"nodes\\\":[{{\\\"children\\\":[1]}},{{}}]}}\");\n\
         \x20 println(\"nodes: {walk(doc, 0)}\");\n}\n",
    )
    .expect("write program");
    let run = |hosted: bool| {
        let mut cmd = harness_command(env!("CARGO_BIN_EXE_loft"));
        cmd.arg("--interpret")
            .arg("--lib")
            .arg(&lib)
            .arg(&main)
            .env("LOFT_NO_CACHE", "1")
            .env("LOFT_STRICT_STORES", "1");
        if hosted {
            cmd.env("LOFT_REQUIRE_NATIVE", "1");
        } else {
            cmd.env("LOFT_NO_NATIVE_LIBS", "1");
        }
        let out = cmd.output().expect("run loft");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let (ok, out, err) = run(false);
    assert!(ok && out == "nodes: 2\n", "interpreted: {out}{err}");
    let (ok, out, err) = run(true);
    let _ = fa::remove_dir_all(&lib);
    assert!(ok, "hosted: {err}");
    assert_eq!(
        out, "nodes: 2\n",
        "the hosted unit answers as the interpreter does"
    );
    assert!(
        !err.contains("not freed"),
        "no store is reported at exit: {err}"
    );
}

/// `@FR-L-Escape` (loft#2749) — a hosted unit is built from its library parsed alone, where a fn
/// field no capturing closure is written into has no closure half; the program that stores one
/// there lays the record out with it.  The sources that read such a record — the declaring
/// library and one that depends on it — interpret in that program, so a call through the field
/// keeps its captures.  The same answer interpreted and with the units adopted, and the verify
/// names why the unit carries neither function.
///
/// @falsified-at: none — a SABOTAGE (2026-12-05): with `c::hosted::program_laid_out_sources`
///   answering no source, the adopted run prints `8.5 null null t` and exits 0, and the verified
///   run fails (`run` answers NaN compiled against 12.5 interpreted).  CHANNEL: stdout, exit.
///   WITNESS: the two library answers.  HOLDS: the interpreted run.
#[test]
fn a_unit_never_reads_a_struct_the_program_lays_out() {
    if !have_cc() {
        eprintln!("skipped: no cc on PATH");
        return;
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let lib = std::env::temp_dir().join(format!("loft-hosted-unit-field-{}", std::process::id()));
    let _ = fa::remove_dir_all(&lib);
    for (pkg, f) in [
        ("hostedfield", "loft.toml"),
        ("hostedfield", "src/hostedfield.loft"),
        ("hostedfielduse", "loft.toml"),
        ("hostedfielduse", "src/hostedfielduse.loft"),
    ] {
        let to = lib.join(pkg).join(f);
        fa::create_dir_all(to.parent().expect("parent")).expect("package dir");
        let text = fa::read_to_string(root.join("tests/lib").join(pkg).join(f)).expect("read");
        fa::write(to, text).expect("write");
    }
    // Interpreted, the units adopted, and the units adopted under the verify.
    for (mode, hosted) in [
        ("interpreted", false),
        ("adopted", false),
        ("verified", true),
    ] {
        let mut cmd = harness_command(env!("CARGO_BIN_EXE_loft"));
        cmd.env("LOFT_REQUIRE_NATIVE", "1");
        cmd.arg("--interpret")
            .arg("--lib")
            .arg(&lib)
            .arg(root.join("tests/lib/hostedfield_main.loft"))
            .env("LOFT_NO_CACHE", "1");
        match mode {
            "interpreted" => cmd.env("LOFT_NO_NATIVE_LIBS", "1"),
            "verified" => cmd.env("LOFT_HOSTED_VERIFY", "1"),
            _ => &mut cmd,
        };
        let out = cmd.output().expect("run loft");
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            (
                out.status.success(),
                String::from_utf8_lossy(&out.stdout).as_ref()
            ),
            (true, "8.5 12.5 16 t\n"),
            "{mode}: {err}"
        );
        if hosted {
            for name in ["(run)", "(twice)"] {
                assert!(
                    err.contains("`Ctx` holds a capturing closure the program stores")
                        && err.contains(name),
                    "the verify names why {name} interprets: {err}"
                );
            }
        }
    }
    let _ = fa::remove_dir_all(&lib);
}
