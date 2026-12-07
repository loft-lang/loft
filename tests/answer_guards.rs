// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! @PLN239 P4 S1, the XS step (`@FR-O-Buffer`, `@FR-H-FreeNull`): two call-buffer guards over
//! the answer whose answer the IR states, decided by `opt::buffer_guards`.
//!
//! - The answer IS the buffer: `_comp_1 = {…; __ref_p2_1}` (a construction into the reuse
//!   buffer) and then `OpFreeRefIfDistinct(_comp_1, __ref_p2_1)` with neither slot written
//!   between never frees, and goes.
//! - The answer is minted and the witness never holds it: `cv = null; OpDatabase(cv, …)` guarded
//!   against the function's own buffer parameter always frees, and is the plain free.
//!
//! - The answer is the live buffer: `m = lit(t, __ref_1)` over the pooled buffer, made live just
//!   before, from a callee whose every exit answers its buffer (`answers_live_buffer`), so
//!   `OpFreeRefIfDistinct(m, __ref_1)` never frees, and goes; an exit that answers another store
//!   keeps it.
//!
//! - A rebound parameter's store is owned by its entry witness (`opt::param_rebind`): the
//!   entry put goes, each `OpFreeRefIfDistinct(c, w)` is `OpFreeRef(w)`, and `OpPutRef(w, c)`
//!   follows each rebind; a rebind to another parameter keeps the guards.
//!
//! - The read use (@PLN239 P4 S3): the same live-buffer guard where the call sits inside a
//!   statement (a format string, an `if` condition, an inline container) and the pooled buffer
//!   is made live in an enclosing list; a buffer still null at the call keeps its guard.
//!
//! `LOFT_NO_ANSWER_GUARDS=1` keeps the first two guards, `LOFT_NO_LIVE_BUFFER_GUARDS=1` the
//! third, `LOFT_NO_BUFFER_AT_CALL=1` the read use's and `LOFT_NO_PARAM_REBIND_OWNER=1` the fourth; the values and the store census of both cells are
//! the scripts' own (`158-mint-window.loft`, `1550-a-view-of-one-of-several-arguments-is-copied.loft`).
use std::path::{Path, PathBuf};

fn script(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/scripts")
        .join(name)
}

fn introspect(file: &str, env: &[(&str, &str)]) -> String {
    let mut cmd =
        loft::platform::process::harness_command(PathBuf::from(env!("CARGO_BIN_EXE_loft")));
    cmd.env("LOFT_TIMEOUT", "120")
        .env("LOFT_NO_CACHE", "1")
        .env_remove("LOFT_NO_ANSWER_GUARDS")
        .env_remove("LOFT_NO_BUFFER_GUARDS")
        .env_remove("LOFT_NO_LIVE_BUFFER_GUARDS")
        .env_remove("LOFT_NO_BUFFER_AT_CALL")
        .env_remove("LOFT_NO_PARAM_REBIND_OWNER")
        .arg("introspect")
        .arg(script(file));
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("spawn loft introspect");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The IR listing of one function.
fn ir_section<'a>(listing: &'a str, name: &str) -> &'a str {
    let start = listing
        .find(&format!("\nfn {name}("))
        .unwrap_or_else(|| panic!("{name} is not in the introspect listing"));
    let rest = &listing[start + 1..];
    let end = rest.find("\n}").map_or(rest.len(), |i| i + 2);
    &rest[..end]
}

const OFF: &[(&str, &str)] = &[("LOFT_NO_ANSWER_GUARDS", "1")];

#[test]
fn a_guard_over_an_answer_that_is_the_buffer_goes() {
    let file = "158-mint-window.loft";
    let guard = "OpFreeRefIfDistinct(_comp_1(6), __ref_p2_1(1));";
    let kept = introspect(file, OFF);
    assert!(
        ir_section(&kept, "n_m4b").contains(guard),
        "m4b IR under the switch: the scope pass's guard"
    );
    let on = introspect(file, &[]);
    let m4b = ir_section(&on, "n_m4b");
    assert!(
        m4b.contains("_comp_1(6):ref(P) = {#block"),
        "m4b IR: the construction into the reuse buffer\n{m4b}"
    );
    assert!(
        !m4b.contains("OpFreeRefIfDistinct(_comp_1(6)"),
        "m4b IR: the guard that never frees is gone\n{m4b}"
    );
    assert!(
        !m4b.contains("OpFreeRef(_comp_1(6))"),
        "m4b IR: and no plain free took its place\n{m4b}"
    );
}

#[test]
fn a_guard_over_a_minted_answer_is_the_plain_free() {
    let file = "1550-a-view-of-one-of-several-arguments-is-copied.loft";
    let guard = "OpFreeRefIfDistinct(cv(1), __ref_2(0));";
    let kept = introspect(file, OFF);
    assert!(
        ir_section(&kept, "n_pick_one").contains(guard),
        "pick_one IR under the switch: the scope pass's guard"
    );
    let on = introspect(file, &[]);
    let pick = ir_section(&on, "n_pick_one");
    assert!(
        pick.contains("OpDatabase(cv(1), "),
        "pick_one IR: cv is minted in place\n{pick}"
    );
    assert!(
        !pick.contains(guard) && pick.contains("OpFreeRef(cv(1));"),
        "pick_one IR: the guard that always frees is the plain free\n{pick}"
    );
    // The answer bound from a call returning a parameter is the 606 row, not this step's.
    assert!(
        pick.contains("OpFreeRefIfDistinct(pick(1), __ref_2(0));"),
        "pick_one IR: the guard over `either`'s answer stays\n{pick}"
    );
}

#[test]
fn a_guard_over_a_call_answering_the_live_buffer_goes() {
    let file = "239-a-call-over-a-live-buffer-answers-it.loft";
    let guard = "OpFreeRefIfDistinct(m(5), __ref_1(1));";
    let kept = introspect(file, &[("LOFT_NO_LIVE_BUFFER_GUARDS", "1")]);
    assert!(
        ir_section(&kept, "n_c1").contains(guard),
        "c1 IR under the switch: the scope pass's guard"
    );
    let on = introspect(file, &[]);
    let c1 = ir_section(&on, "n_c1");
    assert!(
        c1.contains("m(5):ref(Canvas) = n_lit(t(3), __ref_1(1));"),
        "c1 IR: the call handed the pooled buffer\n{c1}"
    );
    assert!(
        !c1.contains("OpFreeRefIfDistinct(m(5)") && !c1.contains("OpFreeRef(m(5))"),
        "c1 IR: the guard that never frees is gone, and no plain free took its place\n{c1}"
    );
    let c4 = ir_section(&on, "n_c4");
    assert!(
        c4.contains(guard),
        "c4 IR: a callee with an exit answering another store keeps the guard\n{c4}"
    );
}

#[test]
fn a_read_of_a_call_over_a_live_buffer_frees_nothing() {
    let file = "239-a-read-of-a-call-over-a-live-buffer-frees-nothing.loft";
    let pins = [
        (
            "n_r1",
            "OpFreeRefIfDistinct(__ref_p2_1(6), __ref_2(1));",
            "a format string",
        ),
        (
            "n_r2",
            "OpFreeRefIfDistinct(__lift_1(5), __ref_1(1));",
            "an `if` condition",
        ),
        (
            "n_r3",
            "OpFreeRefIfDistinct(__ref_p2_1(7), __ref_1(1));",
            "an inline container",
        ),
    ];
    let kept = introspect(file, &[("LOFT_NO_BUFFER_AT_CALL", "1")]);
    let on = introspect(file, &[]);
    for (f, guard, shape) in pins {
        assert!(
            ir_section(&kept, f).contains(guard),
            "{f} IR under the switch: the guard over a call in {shape}"
        );
        let ir = ir_section(&on, f);
        assert!(
            ir.contains("= n_promoted(t(3), __ref_") && !ir.contains(guard),
            "{f} IR: the call in {shape} answers the live buffer, and its guard is gone\n{ir}"
        );
    }
    let k1 = ir_section(&on, "n_k1");
    assert!(
        k1.contains("OpFreeRefIfDistinct(__ref_p2_1(7), __ref_1(1));"),
        "k1 IR: a callee with an exit answering another store keeps the guard\n{k1}"
    );
    let k2 = ir_section(&on, "n_k2");
    assert!(
        k2.contains("OpFreeRefIfDistinct(b(2), __ref_2(1));"),
        "k2 IR: a buffer still null at the call keeps the guard over the callee's own store\n{k2}"
    );
}

#[test]
fn a_rebound_parameters_store_is_owned_by_its_witness() {
    let file = "239-a-rebound-parameter-owns-its-store.loft";
    let guard = "OpFreeRefIfDistinct(c(0), __ref_2(1));";
    let kept = introspect(file, &[("LOFT_NO_PARAM_REBIND_OWNER", "1")]);
    let r2_kept = ir_section(&kept, "n_r2");
    assert!(
        r2_kept.contains("OpPutRef(__ref_2(1), c(0));") && r2_kept.contains(guard),
        "r2 IR under the switch: the entry witness and its guards\n{r2_kept}"
    );
    let on = introspect(file, &[]);
    let r2 = ir_section(&on, "n_r2");
    assert!(
        !r2.contains("OpFreeRefIfDistinct"),
        "r2 IR: no guard is left\n{r2}"
    );
    let put = "OpPutRef(__ref_2(1), c(0));";
    let between = r2
        .split_once("c(0):ref(Canvas) = n_lit(")
        .and_then(|(_, after)| after.split_once(put))
        .map(|(mid, _)| mid);
    assert!(
        r2.matches(put).count() == 1 && between.is_some_and(|m| !m.contains("OpFreeRef")),
        "r2 IR: the witness is set once, after the rebind and before any release\n{r2}"
    );
    assert!(
        r2.matches("OpFreeRef(__ref_2(1));").count() == 2,
        "r2 IR: the rebind's and the exit's release are plain frees of the witness\n{r2}"
    );
    let k1 = ir_section(&on, "n_k1");
    assert!(
        !k1.contains("OpFreeRefIfDistinct") && k1.matches("OpFreeRef(__ref_1(1));").count() == 2,
        "k1 IR: a rebind to another parameter is a copy (`@C181`), so its witness owns it\n{k1}"
    );
    let k3 = ir_section(&on, "n_k3");
    assert!(
        k3.contains("OpPutRef(__ref_2(1), c(0));")
            && k3.contains("OpFreeRefIfDistinct(c(0), __ref_2(1));"),
        "k3 IR: a returned parameter keeps the entry witness and its guards\n{k3}"
    );
}
