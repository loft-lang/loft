// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! @PLN164 B2 (`@FR-R-Place`, `@FR-R-MoveLast`) — A RESULT BUILT WHERE IT WILL LIVE: a call
//! result whose one owning destination on every path that keeps it is a record-literal field
//! inside an element appended to a PARAMETER's collection gets its return buffer claimed in
//! that parameter's store, the field takes it by relocation at its last use, and the exit
//! releases the placed record alone.  The cell corpus
//! (`plans/164-activation-arena/bytecode-comparisons/B2-place-move-cells.loft`) says the
//! VALUES hold on both backends; this pins the IR SHAPE of the parse library's `add_poly`
//! (`OpPlaceRecord` at the buffer's init, `OpMoveRecord` at every field store, one
//! `OpFreeRecordIn` on the exit that still holds the record and none after a move, no copy
//! and no witness-guarded free left), that the switch
//! restores the copy shape, that the copy notice is silent on a relocated field and back
//! under the switch, and that the store census drops by exactly one per admitted call.
use std::path::{Path, PathBuf};
use std::process::Command;

const CELLS: &str =
    "doc/claude/plans/164-activation-arena/bytecode-comparisons/B2-place-move-cells.loft";

fn cells() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(CELLS)
}

fn loft() -> Command {
    let mut cmd =
        loft::platform::process::harness_command(PathBuf::from(env!("CARGO_BIN_EXE_loft")));
    cmd.env("LOFT_TIMEOUT", "200")
        .env_remove("LOFT_NO_PLACE_RESULT")
        .env_remove("LOFT_NO_LITERAL_EXIT_BUFFER")
        .env_remove("LOFT_NO_ADOPT_FIRST_BIND")
        .env_remove("LOFT_NO_VALUE_RETURN");
    cmd
}

/// The IR of `n_add_poly` as `loft introspect` prints it.
fn add_poly_ir(env: &[(&str, &str)]) -> String {
    let mut cmd = loft();
    cmd.arg("introspect").arg(cells());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("spawn loft");
    assert!(
        out.status.success(),
        "introspect failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout);
    let start = text.find("fn n_add_poly(").expect("add_poly's IR");
    let rest = &text[start..];
    let end = rest
        .find("}#block(1)")
        .expect("the function's closing block")
        + "}#block(1)".len();
    rest[..end].to_owned()
}

#[test]
fn add_poly_places_its_paint_in_the_scene_and_moves_it_at_every_store() {
    let ir = add_poly_ir(&[]);
    assert_eq!(
        ir.matches("= OpPlaceRecord(sc(0), ").count(),
        1,
        "the buffer's init must claim the record in the parameter's store:\n{ir}"
    );
    assert_eq!(
        ir.matches("OpMoveRecord(pp(").count(),
        2,
        "both stores of `pp` into the appended `Op` must relocate:\n{ir}"
    );
    assert_eq!(
        ir.matches("OpFreeRecordIn(pp(").count(),
        1,
        "only the exit that never stored the record releases it; the two exits after a move free nothing:\n{ir}"
    );
    assert!(
        !ir.contains("OpCopyRecord(pp(")
            && !ir.contains("OpFreeRefIfDistinct(")
            && !ir.contains("OpFreeRef(pp("),
        "no copy of `pp`, no store-level free and no witness-guarded free may remain:\n{ir}"
    );
}

#[test]
fn the_switch_restores_the_copy_shape() {
    // `opt::buffer_guards` off too: it drops the guard over a buffer no path mints, which this
    // copy shape's count reads (pinned in `adopt_first_bind`).
    let ir = add_poly_ir(&[
        ("LOFT_NO_PLACE_RESULT", "1"),
        ("LOFT_NO_BUFFER_GUARDS", "1"),
    ]);
    assert!(
        ir.contains("__ref_1(1):ref(Paint) = null;"),
        "with the switch the buffer keeps its null init:\n{ir}"
    );
    assert_eq!(
        (
            ir.matches("OpCopyRecord(pp(").count(),
            ir.matches("OpFreeRefIfDistinct(__ref_1(1), pp(1))").count(),
            ir.matches("OpPlaceRecord").count()
                + ir.matches("OpMoveRecord").count()
                + ir.matches("OpFreeRecordIn").count(),
        ),
        (2, 3, 0),
        "with the switch off every field store copies and every exit takes the pair:\n{ir}"
    );
}

/// Run the cells in `mode` with `env`; (stdout, stderr) after asserting a clean exit.
fn run(mode: &str, env: &[(&str, &str)]) -> (String, String) {
    let mut cmd = loft();
    cmd.arg(mode).arg(cells());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("spawn loft");
    assert!(
        out.status.success(),
        "{mode} {env:?} failed (exit {:?}):\n{}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

const STRICT: &[(&str, &str)] = &[
    ("LOFT_POISON", "1"),
    ("LOFT_POISON_CLAIM", "1"),
    ("LOFT_STRICT_STORES", "1"),
    ("LOFT_HOIST_VERIFY", "1"),
];
const STRICT_NATIVE: &[(&str, &str)] = &[
    ("LOFT_POISON", "1"),
    ("LOFT_POISON_CLAIM", "1"),
    ("LOFT_STRICT_STORES", "1"),
    ("LOFT_HOIST_VERIFY", "1"),
    ("LOFT_NATIVE_LEAK_CHECK", "1"),
];
const OFF: &[(&str, &str)] = &[("LOFT_NO_PLACE_RESULT", "1")];

#[test]
fn the_cells_hold_on_both_backends_and_under_the_switch() {
    let (on, _) = run("--interpret", STRICT);
    assert!(
        on.trim_end().ends_with("ok"),
        "cells did not reach `ok`:\n{on}"
    );
    let (native, _) = run("--native", STRICT_NATIVE);
    assert_eq!(on, native, "the two backends must print the same");
    let (off, _) = run("--interpret", OFF);
    assert_eq!(on, off, "the switch must not change a value");
    let (native_off, _) = run("--native", OFF);
    assert_eq!(
        on, native_off,
        "native under the switch must print the same"
    );
}

/// The copy notice (`advice[avoidable-copy]`) asks the pass for its verdict, so a field
/// the compiler relocates is no copy row at all — and under the switch the copies are real
/// again and reach the notice.  Counted with `LOFT_TRACE_COPY_ADVICE`, which names the rows the
/// notice silences too: a relocated field's copy is also the source's last use, so the notice
/// itself is quiet either way, and only the rows it weighed show the placement.
#[test]
fn the_copy_notice_is_silent_on_a_relocated_field_and_back_under_the_switch() {
    const TRACE: (&str, &str) = ("LOFT_TRACE_COPY_ADVICE", "1");
    let (_, on) = run("--interpret", &[TRACE]);
    let (_, off) = run("--interpret", &[TRACE, OFF[0]]);
    let count = |s: &str| {
        s.matches("advice[avoidable-copy]").count()
            + s.lines().filter(|l| l.starts_with("copy-advice: ")).count()
    };
    assert!(
        count(&on) < count(&off),
        "a relocated field must leave the copy rows: {} with placement, {} under the switch\n--- on ---\n{on}\n--- off ---\n{off}",
        count(&on),
        count(&off)
    );
}

/// `[db] OpDatabase` lines of `LOFT_TRACE_DB=1`: the store mints.
fn mints(mode: &str, env: &[(&str, &str)]) -> usize {
    let mut all: Vec<(&str, &str)> = vec![("LOFT_TRACE_DB", "1")];
    all.extend_from_slice(env);
    let (_, err) = run(mode, &all);
    err.lines()
        .filter(|l| l.starts_with("[db] ") && l.contains("OpDatabase"))
        .count()
}

/// The three admitted callees (`add_poly` ×64 through b1 and b4, `add_px` ×30, `add_card`
/// ×40) each mint a store per call under the switch and none with the placement, so the
/// interpreter's census drops by exactly their call count.  The interpreter is the oracle
/// here on purpose: native traces only its prefilling mint (`OpDatabase`), not the
/// complete-write `OpDatabaseNP` a no-heap literal such as `mk_rgb`'s takes, so its count
/// under the switch reads 30 low; native's parity is the value equality, the leak gate and
/// the IR shape pinned above.
///
/// Read with the IR's small-record tuples off (@PLN180, `LOFT_NO_IR_VALUE_RECORD`): they
/// remove `mk_rgb`'s buffer whether placement is on or not, so with them on the difference
/// no longer isolates placement.  With them on the census may only drop further.
#[test]
fn the_store_census_drops_by_one_per_admitted_call() {
    const ADMITTED_CALLS: usize = 4 + 60 + 30 + 40;
    const NO_TUPLES: (&str, &str) = ("LOFT_NO_IR_VALUE_RECORD", "1");
    let on = mints("--interpret", &[NO_TUPLES]);
    let mut off_env = OFF.to_vec();
    off_env.push(NO_TUPLES);
    let off = mints("--interpret", &off_env);
    assert_eq!(
        off - on,
        ADMITTED_CALLS,
        "interpreter: {off} mints under the switch, {on} with placement"
    );
    let tuples = mints("--interpret", &[]);
    assert!(
        tuples <= on,
        "the IR's small-record tuples must not add a mint: {tuples} with them, {on} without"
    );
}

/// `@FR-R-Place`'s callee clause, the CHAIN form (2026-09-29): the guard
/// `tests/scripts/a-chain-exit-hands-the-placed-buffer-through.loft` says the values hold;
/// this pins the IR — the chain cell `slot_chain` is placed (an `OpPlaceRecord` at its
/// buffer's init, an `OpMoveRecord` at the field store) exactly like the control `slot_mk`,
/// the three declines (`slot_bound`, `slot_view`, `slot_chain_bound`) keep the copy, and the
/// switch restores the copy shape in the chain cell.
const CHAIN_CELLS: &str = "tests/scripts/a-chain-exit-hands-the-placed-buffer-through.loft";

fn chain_ir(env: &[(&str, &str)]) -> String {
    let mut cmd = loft();
    cmd.arg("introspect")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join(CHAIN_CELLS));
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("spawn loft");
    assert!(
        out.status.success(),
        "introspect failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn fn_ir<'a>(text: &'a str, name: &str) -> &'a str {
    let start = text
        .find(&format!("fn {name}("))
        .unwrap_or_else(|| panic!("{name}'s IR"));
    let rest = &text[start..];
    let end = rest
        .find("}#block(1)")
        .expect("the function's closing block")
        + "}#block(1)".len();
    &rest[..end]
}

#[test]
fn a_chain_exit_is_placed_like_a_literal_and_the_declines_keep_the_copy() {
    let text = chain_ir(&[]);
    for name in ["n_slot_mk", "n_slot_chain"] {
        let ir = fn_ir(&text, name);
        assert_eq!(
            ir.matches("= OpPlaceRecord(").count(),
            1,
            "{name}: one placed buffer"
        );
        assert_eq!(
            ir.matches("OpMoveRecord(").count(),
            1,
            "{name}: the field store is a move"
        );
        assert_eq!(
            ir.matches("OpCopyRecord(").count(),
            0,
            "{name}: no copy left"
        );
    }
    for name in [
        "n_slot_bound",
        "n_slot_view",
        "n_slot_chain_bound",
        "n_add_chain",
    ] {
        let ir = fn_ir(&text, name);
        assert_eq!(
            ir.matches("OpPlaceRecord(").count(),
            0,
            "{name}: declined, no placement"
        );
        assert_eq!(
            ir.matches("OpMoveRecord(").count(),
            0,
            "{name}: declined, no move"
        );
    }
}

#[test]
fn the_switch_keeps_the_chain_cells_copy() {
    let text = chain_ir(&[("LOFT_NO_PLACE_RESULT", "1")]);
    let ir = fn_ir(&text, "n_slot_chain");
    assert_eq!(ir.matches("OpPlaceRecord(").count(), 0);
    assert_eq!(ir.matches("OpMoveRecord(").count(), 0);
    assert_eq!(
        ir.matches("OpCopyRecord(").count(),
        1,
        "the copy is back under the switch"
    );
}

/// `(R-Place)`'s loop clause and `(R-ExitVector)`, on the same matrix: the decoder loop `w1`
/// places its per-turn buffer in the local vector's store and moves the payload FIELD out
/// (`OpPlaceRecord(items`, `OpMoveField`); the local vectors of `v1`, `v9` (two), `w1`
/// and `l3` are claimed in the return buffer's store, taken by a handle move and released
/// as a block (`OpPlaceRecord(__retbuf`, `OpMoveVector`, `OpFreeRecordIn(__vdb`); the
/// declines `v2` (read after the move), `v3` (an alias), `v7` (a rebind), `v10` (read after
/// the move) and `v13` (returned bare) keep the wrapper store; and each switch restores its
/// own shape and no other.
#[test]
fn the_loop_and_exit_vector_clauses_place_the_matrix_cells_predicted() {
    let text = chain_ir(&[]);
    let w1 = fn_ir(&text, "n_w1");
    assert_eq!(
        w1.matches("= OpPlaceRecord(items(").count(),
        1,
        "w1: the turn's buffer is placed in the local vector's store"
    );
    assert_eq!(
        w1.matches("OpMoveField(").count(),
        1,
        "w1: the payload field moves"
    );
    assert_eq!(w1.matches("OpCopyRecord(").count(), 0, "w1: no copy left");
    for (name, moves, frees) in [
        ("n_v1", 1, 1),
        ("n_v9", 2, 2),
        ("n_w1", 1, 1),
        ("n_l3", 1, 1),
        ("n_read_list", 1, 2),
    ] {
        let ir = fn_ir(&text, name);
        assert_eq!(
            ir.matches("= OpPlaceRecord(__retbuf(").count(),
            moves,
            "{name}: the wrapper is placed in the buffer's store"
        );
        assert_eq!(
            ir.matches("OpMoveVector(").count(),
            moves,
            "{name}: the literal takes the vector by a handle move"
        );
        assert_eq!(
            ir.matches("OpFreeRecordIn(__vdb").count(),
            frees,
            "{name}: the wrapper is released as a block"
        );
        assert_eq!(
            ir.matches("OpDatabase(__vdb").count(),
            0,
            "{name}: no wrapper store left"
        );
    }
    // v7's rebind `xs = [n * 10]` mints a second wrapper: two stores stay.
    for (name, wrappers) in [
        ("n_v2", 1),
        ("n_v3", 1),
        ("n_v7", 2),
        ("n_v10", 1),
        ("n_v13", 1),
    ] {
        let ir = fn_ir(&text, name);
        assert_eq!(
            ir.matches("OpMoveVector(").count(),
            0,
            "{name}: declined, no move"
        );
        assert_eq!(
            ir.matches("OpDatabase(__vdb").count(),
            wrappers,
            "{name}: declined, the wrapper store stays"
        );
    }
}

#[test]
fn each_switch_restores_its_own_shape() {
    let text = chain_ir(&[("LOFT_NO_EXIT_VECTOR", "1")]);
    let w1 = fn_ir(&text, "n_w1");
    assert_eq!(
        w1.matches("OpMoveVector(").count(),
        0,
        "no handle move under the exit-vector switch"
    );
    assert_eq!(
        w1.matches("OpDatabase(__vdb").count(),
        1,
        "the wrapper store is back"
    );
    assert_eq!(
        w1.matches("= OpPlaceRecord(items(").count(),
        1,
        "the loop clause is untouched by the exit-vector switch"
    );
    let text = chain_ir(&[("LOFT_NO_PLACE_RESULT", "1")]);
    let w1 = fn_ir(&text, "n_w1");
    assert_eq!(
        w1.matches("OpPlaceRecord(").count(),
        1,
        "under the placement switch only the exit vector is placed"
    );
    assert_eq!(
        w1.matches("OpMoveField(").count(),
        0,
        "no field move under the placement switch"
    );
    assert_eq!(
        w1.matches("OpCopyRecord(").count(),
        1,
        "the field copy is back under the placement switch"
    );
    assert_eq!(
        w1.matches("OpMoveVector(").count(),
        1,
        "the exit vector is untouched by the placement switch"
    );
}
