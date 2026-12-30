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
//! - A callee whose result local is renamed onto its buffer answers it (@PLN239 P3 S5): the
//!   summary finds the buffer by the attribute's name, so a loop rebind of its result hands the
//!   local itself as the buffer; a callee with an exit answering another store keeps its own.
//!
//! - The read use (@PLN239 P4 S3): the same live-buffer guard where the call sits inside a
//!   statement (a format string, an `if` condition, an inline container) and the pooled buffer
//!   is made live in an enclosing list; a buffer still null at the call keeps its guard.
//!
//! - The local stored back (@PLN239 P4 S4): `t = f(t)` over a nullable local calls f's moved
//!   variant `f@mv1`, which binds the parameter to an owned local at entry and frees it on the
//!   exit that answers a fresh record, and the caller's bind displaces nothing; where
//!   `@FR-R-Rebind` admits, the call names the plain function with the local as its buffer.
//!
//! - The field stored back (@PLN239 P4 S4): `t.left = f(t.left, k)` admitted by
//!   `@FR-R-HostStore` keeps no `OpDistinctStore` release after its adopt where the host is not
//!   null at the call and the callee never rebinds its argument.
//!
//! `LOFT_NO_ANSWER_GUARDS=1` keeps the first two guards, `LOFT_NO_LIVE_BUFFER_GUARDS=1` the
//! third, `LOFT_NO_BUFFER_AT_CALL=1` the read use's and `LOFT_NO_PARAM_REBIND_OWNER=1` the fourth, `LOFT_NO_MOVED_VARIANT=1` the shared callee, `LOFT_NO_HOST_STORE_STATIC=1` the store test; the values and the store census of both cells are
//! the scripts' own (`158-mint-window.loft`, `1550-a-view-of-one-of-several-arguments-is-copied.loft`).
use std::path::{Path, PathBuf};

fn script(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/scripts")
        .join(name)
}

fn introspect(file: &str, env: &[(&str, &str)]) -> String {
    introspect_path(&script(file), env)
}

/// `introspect` of a program anywhere in the tree (a fixture kept for a switch's path).
fn introspect_path(path: &Path, env: &[(&str, &str)]) -> String {
    let mut cmd =
        loft::platform::process::harness_command(PathBuf::from(env!("CARGO_BIN_EXE_loft")));
    cmd.env("LOFT_TIMEOUT", "120")
        .env("LOFT_NO_CACHE", "1")
        .env_remove("LOFT_NO_ANSWER_GUARDS")
        .env_remove("LOFT_NO_BUFFER_GUARDS")
        .env_remove("LOFT_NO_LIVE_BUFFER_GUARDS")
        .env_remove("LOFT_NO_BUFFER_AT_CALL")
        .env_remove("LOFT_NO_PARAM_REBIND_OWNER")
        .env_remove("LOFT_NO_MOVED_VARIANT")
        .env_remove("LOFT_NO_REBIND_PLACE")
        .env_remove("LOFT_NO_HOST_STORE_STATIC")
        .env_remove("LOFT_NO_LAZY_BUFFER")
        .env_remove("LOFT_NO_PRODUCER_OWNED")
        .env_remove("LOFT_NO_FRESH_FNREF_REBIND")
        .env_remove("LOFT_NO_HOST_RESULT_STATIC")
        .env_remove("LOFT_NO_HOST_RESULT")
        .env_remove("LOFT_NO_S1_STASH")
        .env_remove("LOFT_NO_REBIND_AS_BUFFER")
        .env_remove("LOFT_NO_WITNESSED_BUFFER_GUARDS")
        .env_remove("LOFT_NO_BUFFER_ANY_STATE")
        .arg("introspect")
        .arg(path);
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

/// `@FR-O-Buffer` — a promoted buffer's guard stands under its entry witness, and the callee
/// answers that buffer whether it was handed null or a store: the guard goes, its test with it.
#[test]
fn a_witnessed_guard_over_the_functions_own_buffer_goes() {
    let file = "981-split-ownership-return.loft";
    let guard = "if OpDistinctStore(__ref_1(0), __rbw___ref_1(0)) \
                 OpFreeRefIfDistinct(__ref_1(0), __ret_1(1)) else null;";
    let on = introspect(file, &[]);
    let pick = ir_section(&on, "n_i981_pick@cp1");
    assert!(
        pick.contains("return __ret_1(1);") && !pick.contains("OpFreeRefIfDistinct(__ref_1(0)"),
        "i981_pick@cp1 IR: no guard over a callee that answers the buffer\n{pick}"
    );
    for switch in [
        "LOFT_NO_WITNESSED_BUFFER_GUARDS",
        "LOFT_NO_BUFFER_ANY_STATE",
    ] {
        let kept = introspect(file, &[(switch, "1")]);
        let pick = ir_section(&kept, "n_i981_pick@cp1");
        assert!(
            pick.contains(guard),
            "i981_pick@cp1 IR under {switch}: the scope pass's guard\n{pick}"
        );
    }
}

#[test]
fn a_callee_whose_result_local_is_renamed_onto_its_buffer_takes_the_rebound_local() {
    let file = "239-a-callee-whose-result-local-is-renamed-onto-its-buffer-answers-it.loft";
    let handed = "d(1):ref(Cv) = n_fresh(i(3), d(1))";
    let on = introspect(file, &[]);
    let fresh = ir_section(&on, "n_loop_fresh");
    assert!(
        fresh.contains(handed),
        "loop_fresh IR: the renamed-buffer callee answers its buffer, so the rebind hands `d`\n{fresh}"
    );
    let tx = ir_section(&on, "n_loop_tx");
    assert!(
        tx.contains("d(1):ref(Tt) = n_tx(i(3), d(1))"),
        "loop_tx IR: a text field's record is handed too\n{tx}"
    );
    for (f, call) in [
        ("n_loop_el", "n_el(i(3), __ref_2(1))"),
        ("n_loop_rb", "__ref_2(1));"),
    ] {
        let ir = ir_section(&on, f);
        assert!(
            ir.contains(call),
            "{f} IR: a callee with an exit answering another store keeps its buffer\n{ir}"
        );
    }
    let off = introspect(file, &[("LOFT_NO_S1_STASH", "1")]);
    assert!(
        !ir_section(&off, "n_loop_fresh").contains(handed),
        "loop_fresh IR under LOFT_NO_S1_STASH: no callee answers its buffer, the rebind keeps its own"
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

/// The byte code of one function.
fn byte_code<'a>(listing: &'a str, name: &str) -> &'a str {
    let start = listing
        .find(&format!(":{name}("))
        .and_then(|i| listing[..i].rfind("\nbyte-code for ").map(|b| b + 1))
        .unwrap_or_else(|| panic!("{name}'s byte code is not in the introspect listing"));
    let rest = &listing[start..];
    let end = rest[1..]
        .find("\nbyte-code for ")
        .map_or(rest.len(), |i| i + 1);
    &rest[..end]
}

#[test]
fn a_local_stored_back_moves_its_store_into_the_callee() {
    let file = "239-a-local-stored-back-moves-its-store-into-the-callee.loft";
    let calls = [
        "t(1):ref(N)? = n_nbump",
        "r(1):ref(N)? = n_insert",
        "u(1):ref(N)? = n_nset",
    ];
    let shared = introspect(file, &[("LOFT_NO_MOVED_VARIANT", "1")]);
    let on = introspect(file, &[]);
    let (m_shared, m_on) = (
        ir_section(&shared, "n_test_moved"),
        ir_section(&on, "n_test_moved"),
    );
    for call in calls {
        assert!(
            m_shared.contains(&format!("{call}(")),
            "under the switch the call names the shared callee: {call}\n{m_shared}"
        );
        assert!(
            m_on.contains(&format!("{call}@mv1(")),
            "the call names the moved variant: {call}\n{m_on}"
        );
    }
    // The caller's bind displaces nothing: the call is followed by the put of its answer, with
    // no release of the store the local held.
    let bc_shared = byte_code(&shared, "n_test_moved");
    let bc_on = byte_code(&on, "n_test_moved");
    assert!(
        bc_shared.contains("FreeRefUnlessEntry"),
        "under the switch the caller releases the displaced store\n{bc_shared}"
    );
    let after_call: Vec<&str> = bc_on
        .lines()
        .skip_while(|l| !l.contains("fn=n_nbump@mv1)"))
        .skip(1)
        .take_while(|l| !l.contains("GotoWord"))
        .collect();
    assert!(
        after_call.len() == 1 && after_call[0].contains("PutRef("),
        "the moved call is followed by the put of its answer alone\n{bc_on}"
    );
    // The variant owns the store: bound at entry, released on the exit that answers a fresh
    // record, answered on the other.
    let v = ir_section(&on, "n_nbump@mv1");
    assert!(
        v.contains(":ref(N)? = OpRefAlias(t(0));")
            && v.contains("OpFreeRef(_mv_")
            && v.contains("return _mv_"),
        "the variant binds, releases and answers its moved parameter\n{v}"
    );
    // `@FR-R-Rebind` has the first claim: the local's own record is the buffer.
    let r = ir_section(&on, "n_test_rebind_first");
    assert!(
        r.contains("b(1):ref(N) = n_set(b(1), 7i32, b(1));")
            && r.contains("o(1):ref(N) = t_1N_mbump(o(1), 300i32, o(1));")
            && !r.contains("@mv"),
        "where the local's record can be the buffer the call names the plain function\n{r}"
    );
    let k = ir_section(&on, "n_test_shared");
    assert!(
        !k.contains("@mv"),
        "the declined cases name the shared callee\n{k}"
    );
}

/// Every `write_back_call` block of `ir`, and whether it still tests the answer's store.
fn write_backs(ir: &str) -> Vec<bool> {
    ir.split("{#write_back_call(")
        .skip(1)
        .map(|b| {
            b.split("}#write_back_call(")
                .next()
                .unwrap_or("")
                .contains("OpDistinctStore")
        })
        .collect()
}

#[test]
fn a_field_stored_back_in_a_non_null_host_keeps_no_store_test() {
    let file = "239-a-field-stored-back-in-a-non-null-host-keeps-no-store-test.loft";
    let kept = introspect(file, &[("LOFT_NO_HOST_STORE_STATIC", "1")]);
    let on = introspect(file, &[]);
    for f in ["n_insert", "n_test_static"] {
        assert_eq!(
            write_backs(ir_section(&kept, f)),
            vec![true, true],
            "{f} IR under the switch: each write-back tests the answer's store"
        );
        let ir = ir_section(&on, f);
        assert_eq!(
            write_backs(ir),
            vec![false, false],
            "{f} IR: a non-null host's write-back releases nothing\n{ir}"
        );
    }
    for f in ["n_late", "n_rebound", "n_through", "n_test_kept"] {
        let ir = ir_section(&on, f);
        assert!(
            write_backs(ir).iter().all(|&t| t),
            "{f} IR: a host that may be null keeps the store test\n{ir}"
        );
    }
}

/// `@FR-O-LazyBuffer` × `@FR-H-FreeNull`: a vector buffer's null init MINTS its store unless the
/// lazy pass marked it, so under `LOFT_NO_LAZY_BUFFER=1` the call buffer `__ref_1` holds the
/// result `cur` lives in, and the guard against it is no plain free of `cur` — the store would
/// be freed twice, once through `cur` and once at the buffer's own release.
#[test]
fn an_eagerly_minted_vector_buffer_keeps_its_guard() {
    let file = "a-literal-takes-a-dead-vector-into-its-store.loft";
    let eager = introspect(file, &[("LOFT_NO_LAZY_BUFFER", "1")]);
    let c1 = ir_section(&eager, "n_c1");
    assert!(
        c1.contains("OpFreeRefIfDistinct(cur(1), __ref_1(1));")
            && !c1.contains("OpFreeRef(cur(1));"),
        "c1 IR under eager minting: the guard against the minted buffer stays\n{c1}"
    );
}

/// `@FR-O-Owner` (@PLN239 S4, `vector_call_rebind`): a droppable vector local whose producers own
/// its values releases what a rebind displaces by name — the straight-line rebind and the loop's
/// store-back ask no store identity, and the buffer is pointed at the new value by a raw slot
/// write.  `LOFT_NO_PRODUCER_OWNED=1` brings the identity form back: the control that the pin can
/// fail.
#[test]
fn a_droppable_vector_rebind_asks_no_store_identity() {
    let file = "239-a-droppable-vector-rebind-releases-its-producers-by-name.loft";
    let on = introspect(file, &[]);
    for f in ["n_s1", "n_g8", "n_c7"] {
        let ir = ir_section(&on, f);
        assert!(
            !ir.contains("OpDistinctStore") && ir.contains("OpPutRef(__ref_"),
            "{f} IR: the rebind releases by name\n{ir}"
        );
    }
    let off = introspect(file, &[("LOFT_NO_PRODUCER_OWNED", "1")]);
    let s1 = ir_section(&off, "n_s1");
    assert!(
        s1.contains("OpDistinctStore"),
        "s1 IR under LOFT_NO_PRODUCER_OWNED=1: the identity form\n{s1}"
    );
}

/// `ir` without its take-over blocks (`capture_takeover`, @C180).
fn without_takeover(ir: &str) -> String {
    let mut inside = false;
    let mut out = String::new();
    for line in ir.lines() {
        inside |= line.contains("{#capture takeover");
        if !inside {
            out.push_str(line);
            out.push('\n');
        }
        inside &= !line.contains("}#capture takeover");
    }
    out
}

/// `@FR-L-CapOwn` (@PLN239 P4 S4, `fnref_call_rebind`): a fn-ref local rebound from a call asks
/// no store identity — a call handed the local takes the callee's moved body, a call handed
/// nothing that can hold a closure answers another one.  The callee whose answer takes the closure
/// over on one path frees it on the other.  With both switches set the identity form comes back:
/// the control that the pin can fail.
#[test]
fn a_fn_ref_stored_back_asks_no_store_identity() {
    let file = "239-a-fn-ref-stored-back-releases-what-it-displaced-once.loft";
    let on = introspect(file, &[]);
    for f in ["n_k1", "n_k2", "n_k3", "n_k4", "n_k5", "n_k6", "n_k7"] {
        let mut ir = ir_section(&on, f).to_string();
        // `pick` may answer a closure made over the one it is given, so releasing what `f` holds
        // asks whether that closure took it over: M6 of RUNTIME_LIFETIME.md, not the rebind.
        if f == "n_k3" {
            let rebind = without_takeover(&ir);
            assert_ne!(
                rebind, ir,
                "{f} no longer asks after a take-over: drop this case"
            );
            ir = rebind;
        }
        assert!(
            (f == "n_k3" || !ir.contains("OpDistinctStore")) && !ir.contains("OpFnRefDetachShared"),
            "{f} IR: the rebind asks no store identity\n{ir}"
        );
    }
    let pick = ir_section(&on, "n_pick@mv1");
    assert!(
        pick.contains("OpDropFnRef(_mv_")
            && pick.contains("OpSetDbRef(___clos_1(1), 16i32, OpFnRefClosure(_mv_"),
        "pick's moved body frees the closure on one exit and its answer owns it on the other\n{pick}"
    );
    let off = introspect(
        file,
        &[
            ("LOFT_NO_MOVED_VARIANT", "1"),
            ("LOFT_NO_FRESH_FNREF_REBIND", "1"),
        ],
    );
    let k1 = ir_section(&off, "n_k1");
    assert!(
        k1.contains("OpDistinctStore"),
        "k1 IR with both switches set: the identity form\n{k1}"
    );
}

/// `@FR-R-HostStore`'s result clause (@PLN239 P4 S4, `host_result`): the buffer's kind is a
/// compile-time fact.  The store bodies place and release with no run-time kind or identity
/// test, and the entry bodies make the store and call them.  `LOFT_NO_HOST_RESULT_STATIC=1` brings the one body that reads
/// the buffer's kind back: the control that the pin can fail.
#[test]
fn a_recursion_answering_its_own_results_asks_no_store_kind() {
    let file = "239-a-recursion-answering-its-own-results-builds-them-in-one-store.loft";
    let on = introspect(file, &[]);
    for f in ["n_simplify@hs", "n_dbl@hs", "n_simplify", "n_dbl"] {
        let ir = ir_section(&on, f);
        assert!(
            !ir.contains("OpStoreBufOnly") && !ir.contains("OpReleaseRecIfDistinct"),
            "{f} IR: placement and release ask nothing of the buffer at run time\n{ir}"
        );
    }
    let hs = ir_section(&on, "n_simplify@hs");
    assert!(
        hs.contains("OpFreeRecordIn(") && hs.contains("n_simplify@hs("),
        "simplify's store body releases a dropped result as a record and calls itself\n{hs}"
    );
    let entry = ir_section(&on, "n_simplify");
    assert!(
        entry.contains("OpDatabase(") && entry.contains("n_simplify@hs("),
        "the entry body makes the store and hands it to the store body\n{entry}"
    );
    let off = introspect(file, &[("LOFT_NO_HOST_RESULT_STATIC", "1")]);
    let simplify = ir_section(&off, "n_simplify");
    assert!(
        simplify.contains("OpReleaseRecIfDistinct"),
        "simplify IR under LOFT_NO_HOST_RESULT_STATIC=1: the run-time form\n{simplify}"
    );
}

/// @PLN239 P4 S5c (`@FR-R-LoopRecord`, `@FR-O-Move`): the loop cases of the bound move —
/// m2, m4 and m5, whose records `fm_new` builds afresh on every pass — call the shared callee
/// when the program compiles whole (the loop keeps the record) and the moved variant under
/// `--tests` (`@FR-R-CtorLiteral` does not run there, so no loop keeps one).  The choice must
/// not be observable: compiled whole, on both backends, under `LOFT_STRICT_STORES=1` and
/// `LOFT_POISON=1`, the three answer what their asserts expect and leave no store live at
/// exit.  The `--tests` half is the corpus's own run of the cell.
/// @falsified-at: none — a conformance guard over the two compiles of one cell; its decision
///   half is the pin below.  CHANNEL: the run's exit status and output.  HOLDS: the asserts.
#[test]
fn a_loop_record_left_shared_answers_as_the_move_does() {
    let src = loft::file_access::read_to_string(script(
        "239-a-local-bound-from-a-call-moves-its-store-when-dead-after.loft",
    ))
    .expect("read the S5 cell");
    let whole = std::env::temp_dir().join(format!(
        "loft_answer_guards_s5c_{}.loft",
        std::process::id()
    ));
    loft::file_access::write(
        &whole,
        format!(
            "{src}\nfn main() {{\n  test_moved_loop();\n  test_moved_kept_result();\n  \
             test_moved_in_arm();\n  println(\"whole ok\");\n}}\n"
        ),
    )
    .expect("write the whole program");
    for mode in ["--interpret", "--native"] {
        let out =
            loft::platform::process::harness_command(PathBuf::from(env!("CARGO_BIN_EXE_loft")))
                .env("LOFT_TIMEOUT", "300")
                .env("LOFT_NO_CACHE", "1")
                .env("LOFT_STRICT_STORES", "1")
                .env("LOFT_POISON", "1")
                .env_remove("LOFT_NO_MOVED_VARIANT")
                .env_remove("LOFT_NO_CTOR_LITERAL")
                .arg(mode)
                .arg(&whole)
                .output()
                .expect("spawn loft");
        let (stdout, stderr) = (
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        );
        assert!(
            out.status.success() && stdout.contains("whole ok"),
            "{mode}: the loop cases compiled whole answer and free as under --tests\n{stdout}\n{stderr}"
        );
    }
    let _ = loft::file_access::remove_file(&whole);
}

#[test]
fn a_local_bound_from_a_call_moves_its_store_when_dead_after() {
    let file = "239-a-local-bound-from-a-call-moves-its-store-when-dead-after.loft";
    let shared = introspect(file, &[("LOFT_NO_BOUND_MOVE", "1")]);
    let on = introspect(file, &[]);
    for f in ["n_test_moved_straight", "n_test_moved_reused_name"] {
        let (s, o) = (ir_section(&shared, f), ir_section(&on, f));
        assert!(
            !s.contains("@mv"),
            "under the switch {f} calls the shared callee\n{s}"
        );
        assert!(
            o.contains("n_canon@mv1(") && o.contains("{#bound move let-go"),
            "{f} calls the moved variant and lets its argument go\n{o}"
        );
    }
    // S5c: a record a loop declares afresh from a constructor is the one `@FR-R-LoopRecord`
    // keeps across the passes, which the move would free: compiled whole, the call stays the
    // shared callee's.  (Under `--tests`, where `@FR-R-CtorLiteral` does not run, the loop
    // keeps no record and the move is taken: the asserts' values hold both ways.)
    for f in [
        "n_test_moved_loop",
        "n_test_moved_kept_result",
        "n_test_moved_in_arm",
    ] {
        let o = ir_section(&on, f);
        assert!(
            !o.contains("n_canon@mv"),
            "{f} hands its loop record to no moved variant\n{o}"
        );
    }
    // A name bound in an earlier loop too is refilled through a call buffer per pass: the
    // let-go releases that buffer with the local, so the next pass mints afresh.
    let m3 = ir_section(&on, "n_test_moved_reused_name");
    let let_go: Vec<&str> = m3
        .lines()
        .skip_while(|l| !l.contains("{#bound move let-go"))
        .skip(1)
        .take_while(|l| !l.contains("}#bound move let-go"))
        .collect();
    assert!(
        let_go.len() == 2
            && let_go[0].trim_start().starts_with("ef(")
            && let_go[1].trim_start().starts_with("__ref_"),
        "m3's let-go releases the local and its call buffer\n{m3}"
    );
    for f in [
        "n_test_kept_read_after",
        "n_test_kept_answered_read_after",
        "n_test_kept_read_after_loop",
    ] {
        let o = ir_section(&on, f);
        assert!(
            !o.contains("@mv"),
            "{f} reads its argument after the call and keeps the shared callee\n{o}"
        );
    }
}

#[test]
fn a_bound_join_copies_the_parameter_the_callee_answers() {
    let file = "239-a-bound-join-copies-the-parameter-the-callee-answers.loft";
    let joined = introspect(file, &[("LOFT_NO_COPY_VARIANT", "1")]);
    let on = introspect(file, &[]);
    for f in [
        "n_test_copied_answer",
        "n_test_fresh_answer",
        "n_test_loop_then_read",
        "n_via_param",
        "n_test_temporary_argument",
        "n_test_kept_answer",
    ] {
        let (j, o) = (ir_section(&joined, f), ir_section(&on, f));
        assert!(
            j.contains("n_canon(") && !j.contains("@cp"),
            "under the switch {f} calls the shared callee\n{j}"
        );
        assert!(
            o.contains("n_canon@cp1("),
            "{f} calls the copy variant\n{o}"
        );
    }
    // The variant's answering exit copies the parameter into the return buffer, minted only
    // where the caller offered none.  The answer is dense, so `f` is never null: no null test,
    // and every exit answers the buffer (`answers_live_buffer`).
    let cp = ir_section(&on, "n_canon@cp1");
    assert!(
        !cp.contains("OpRefIsNull(f(0))")
            && cp.contains("OpConvBoolFromRef(__retbuf(0)) null else OpDatabase(__retbuf(0)")
            && cp.contains("OpCopyRecord(f(0), __retbuf(0)"),
        "canon@cp1 copies f into its buffer on the exit that answers it\n{cp}"
    );
    // The six calls' run-time joins go; the one left is c6's `hold = r`, a local joined on
    // another local.
    let joins = |listing: &str| listing.matches("BindOrCopy(witness").count();
    assert_eq!(
        (joins(&joined), joins(&on)),
        (7, 1),
        "each call's run-time join goes with the variant"
    );
}

/// The bytecode listing of one function: the bracket and the run-time joins live there, not in
/// the IR (`bracketed_ref_args` is read where the bind is generated).
fn bc_section<'a>(listing: &'a str, name: &str) -> &'a str {
    let start = listing
        .find(&format!(":{name}("))
        .and_then(|i| listing[..i].rfind("byte-code for").map(|_| i))
        .unwrap_or_else(|| panic!("{name}'s bytecode is not in the introspect listing"));
    let rest = &listing[start..];
    // The listing interleaves: the next function's IR (`fn …`) or bytecode ends this one.
    let end = [rest.find("\nbyte-code for"), rest.find("\nfn ")]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(rest.len());
    &rest[..end]
}

/// @PLN239 P4 S5c (`@FR-R-Rebind`, `@FR-R-LoopRecord`, `@FR-O-Move`): a variant takes a call
/// only where it costs less than what it displaces.  `dd = cut(dd, …)` stored back into a
/// local first bound from a call that may answer its argument stays the shared callee's,
/// which `@FR-R-Rebind` hands `dd`'s own record as its buffer (the copy variant would copy the
/// whole record into a buffer of its own on every call), while the first bind, a join, takes
/// the copy variant.  `cf = canon(ef)` with `ef` built afresh on every pass of a loop does not
/// hand `ef` to the moved variant, which would free the record `@FR-R-LoopRecord` keeps.
/// @falsified-at: 5eaddd59b3 — each half switched off FAILS: the rebind ahead of the ownership
///   questions (edits' rebind calls `cut@cp1`) and the loop record left to its loop (upto calls
///   `canon@mv1`).  CHANNEL: the bytecode listing.  HOLDS: the program's own asserts.
#[test]
fn a_variant_leaves_a_rebind_and_a_loop_record() {
    let on = introspect("239-a-variant-leaves-a-rebind-and-a-loop-record.loft", &[]);
    let e = bc_section(&on, "n_edits");
    assert!(
        e.matches("fn=n_cut@cp1)").count() == 1 && e.matches("fn=n_cut)").count() == 1,
        "edits' first bind calls cut@cp1 and its rebind the shared cut\n{e}"
    );
    let u = bc_section(&on, "n_upto");
    assert!(
        !u.contains("fn=n_canon@mv"),
        "upto hands no loop record to canon's moved variant\n{u}"
    );
}

/// @PLN239 P4 S6b (`@FR-O-Move`, `@FR-B-Copy`): a bind that copied its call's answer at run
/// time (a store compare guarding the copy's source-free) — one of several parameters, or a field or checked element of one, else a record the
/// callee made, also in an arm of a value `if` — calls the callee's copy variant and adopts its
/// buffer: no run-time join, no copy at the caller.  A self tail call answering
/// either parameter stays shared.
/// @falsified-at: none — the receipt is the switch the test runs itself:
///   `LOFT_NO_COPY_BRACKET=1` brings back `several`'s run-time copy and `inner`'s and
///   `elem`'s run-time join.  CHANNEL: the bytecode listing.  HOLDS: the program's own asserts.
#[test]
fn a_bracketed_bind_takes_the_copy_variant() {
    let file = "239-a-bracketed-bind-takes-the-copy-variant.loft";
    let off = introspect(file, &[("LOFT_NO_COPY_BRACKET", "1")]);
    let on = introspect(file, &[]);
    let count = |bc: &str, op: &str| bc.matches(op).count();
    let runtime = |bc: &str| {
        count(bc, "BindOrCopy(") + count(bc, "CopyRefOrNull(") + count(bc, "FreeRefIfDistinct(")
    };
    for (f, callee) in [
        ("n_several", "fn=n_pick2@cp3"),
        ("n_inner", "fn=n_inner_or_new@cp1"),
        ("n_elem", "fn=n_elem_or_new@cp1"),
    ] {
        let (o, n) = (bc_section(&off, f), bc_section(&on, f));
        assert!(
            runtime(o) > 0 && !o.contains("@cp"),
            "under the switch {f} copies or joins its call's answer at run time\n{o}"
        );
        assert!(
            n.contains(callee) && runtime(n) == 0,
            "{f} calls {callee} and decides nothing at run time\n{n}"
        );
    }
    // A parameter answered in an arm of a value `if`: each arm copies into the buffer.  The
    // arm that makes a record builds it in a work buffer of its own (placed by the parser for
    // the shared callee), so the caller keeps its guard over the answer: no join,
    // no copy.
    let (o, n) = (bc_section(&off, "n_arms"), bc_section(&on, "n_arms"));
    assert!(
        count(o, "CopyRefOrNull(") > 0 && !o.contains("@cp"),
        "under the switch arms copies its call's answer\n{o}"
    );
    assert!(
        n.contains("fn=n_arm_or_new@cp3") && runtime(n) == count(n, "FreeRefIfDistinct("),
        "arms calls arm_or_new@cp3 with no join or copy\n{n}"
    );
    let t = bc_section(&on, "n_tail");
    assert!(
        !t.contains("@cp") && count(t, "CopyRefOrNull(") > 0,
        "the self tail call stays shared and copies its answer\n{t}"
    );
    // A call answer handed to a function answering a scalar: the statement's temporary owns
    // the copy as a bound local does.  A struct-enum answered or made, bound, and stored back
    // through the arms of a `match`.
    for (f, callee) in [
        ("n_handed", "fn=n_pick2@cp3"),
        ("n_shapes", "fn=n_shape_or_new@cp1"),
        ("n_shapes", "fn=n_widen@cp2"),
    ] {
        let (o, n) = (bc_section(&off, f), bc_section(&on, f));
        assert!(
            count(o, "CopyRefOrNull(") > 0 && !o.contains("@cp"),
            "under the switch {f} copies its call's answer\n{o}"
        );
        assert!(
            n.contains(callee) && count(n, "CopyRefOrNull(") == 0,
            "{f} calls {callee} with no copy of its answer\n{n}"
        );
    }
    // An element of the one parameter answered in an arm, joined on that parameter: the bind is
    // the run-time join, which copies nothing, so no variant is made.
    let t = ir_section(&on, "n_rows");
    assert!(
        !on.contains("fn n_row_or_none@cp") && t.contains("n_row_or_none("),
        "a join on one base stays shared\n{t}"
    );
    // A struct-enum answer is a record: the view of the parameter is copied into the buffer.
    let cp = ir_section(&on, "n_shape_or_new@cp1");
    assert!(
        cp.contains("OpCopyRecord(OpGetField(c(0)"),
        "shape_or_new@cp1 copies c.shape into its buffer\n{cp}"
    );
    // A struct-enum self tail call: the parser's `return_source` exit re-makes the buffer and
    // copies the call's answer into it, so a variant filling the caller's live buffer would
    // answer another store.  No variant is made, and the loop's bind calls the shared body.
    let t = ir_section(&on, "n_shape_tails");
    assert!(
        !on.contains("fn n_shape_tail@cp") && t.contains("n_shape_tail("),
        "the struct-enum self tail call stays shared\n{t}"
    );
    // A dense answer is never null: the view is copied with no null test.
    let cp = ir_section(&on, "n_inner_or_new@cp1");
    assert!(
        cp.contains("OpCopyRecord(OpGetField(b(0)") && !cp.contains("OpRefIsNull(OpGetField"),
        "inner_or_new@cp1 copies b.r into its buffer with no null test\n{cp}"
    );
}
