// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! Closure records: what a lambda captures, the record that carries its captures, the
//! parameters a callee may write through a fn-ref, and the closures a stored type carries
//! and must release.

use super::{
    Data, DefType, HashMap, HashSet, Level, Parser, Type, Value, diagnostic_format,
    find_written_vars, v_block, v_set,
};

/// The block of an assignment's capturing write into a fn field — `fn_ref_field_set` is a
/// struct literal's, which initialises the field and replaces nothing.
pub(crate) const FN_FIELD_REPLACE: &str = "fn_ref_field_replace";

/// `@FR-L-Escape` — the cure every refusal of a non-inline closure source into a fn-ref struct
/// field names: the field owns the record a lambda written in place builds, and only that one.
pub(crate) const FN_FIELD_CURE: &str = "write the lambda inline in the struct literal or the \
     field assignment, or keep the state it needs in a field beside a plain fn";

/// The endings of the slots that go with a capture's, and stand beside it.
const BESIDE_A_CAPTURE: [&str; 4] = ["__clos", "__own", crate::data::EXIT_SLOT, LINK_SLOT];

/// The ending of the slot that holds a captured link itself, beside the record its list lies in:
/// which of the record's lists it names is not known.
pub(super) const LINK_SLOT: &str = "#link";

/// A slot name split into the capture's and the ending that says what stands beside it.
fn slot_ending(name: &str) -> (&str, &'static str) {
    BESIDE_A_CAPTURE
        .iter()
        .find_map(|end| name.strip_suffix(end).map(|capture| (capture, *end)))
        .unwrap_or((name, ""))
}

/// loft#1874 — for a lambda whose closure record is a fn field's UNION, the capture slots its
/// build does NOT write: the new record is claimed with whatever bytes the store held there
/// (C137), and its cascade reads every capture slot of the union, so each starts empty.
pub(super) fn unwritten_union_slots(
    p: &Parser,
    lambda_d: u32,
    ops: &[Value],
    w_var: u16,
) -> Vec<i32> {
    let record = p.data.def(lambda_d).closure_record();
    if record == u32::MAX || !p.data.def(record).is_union_record() {
        return Vec::new();
    }
    let set_dbref = p.data.def_nr("OpSetDbRef");
    let mut written: Vec<i32> = Vec::new();
    for op in ops {
        op.walk(&mut |n| {
            if let Value::Call(d, args) = n.unspan()
                && *d == set_dbref
                && matches!(args.first().map(Value::unspan), Some(Value::Var(x)) if *x == w_var)
                && let Some(Value::Int(pos)) = args.get(1).map(Value::unspan)
            {
                written.push(*pos);
            }
        });
    }
    let kt = p.data.def(record).known_type();
    p.data
        .def(record)
        .attributes()
        .iter()
        .filter(|a| matches!(a.typedef.base(), Type::Reference(_, deps) if !deps.is_empty()))
        .map(|a| i32::from(p.database.position(kt, &a.name)))
        .filter(|pos| *pos != i32::from(u16::MAX) && !written.contains(pos))
        .collect()
}

/// loft#2884, `@FR-L-CapOwn` — the lambda build's release of the store a capture slot
/// displaces, `OpFreeRefIfDistinct(slot, new)`, in a write into a fn field: the slot is
/// emptied after it, because the displaced record's cascade (`___oldrec`) runs next and
/// releases every slot it owns — this one is released once, here, or kept where the new
/// capture is the store it already held.
fn detach_refilled_slot(p: &mut Parser, op: &mut Value) {
    let free_if = p.data.def_nr("OpFreeRefIfDistinct");
    let get_dbref = p.data.def_nr("OpGetDbRef");
    if let Value::If(_, then, _) = op.unspan_mut()
        && let Value::Call(d, args) = then.unspan()
        && *d == free_if
        && let [held, _] = args.as_slice()
        && let Value::Call(g, ga) = held.unspan()
        && *g == get_dbref
        && let [rec, pos] = ga.as_slice()
    {
        let (rec, pos) = (rec.clone(), pos.clone());
        let null = p.cl("OpNullRefSentinel", &[]);
        let detach = p.cl("OpSetDbRef", &[rec, pos, null]);
        let release = (**then).clone();
        **then = Value::Insert(vec![release, detach]);
    }
}

/// Every read of variable `v` in `code` becomes `with`.
pub(super) fn replace_var(code: &mut Value, v: u16, with: &Value) {
    if matches!(code.unspan(), Value::Var(x) if *x == v) {
        *code = with.clone();
        return;
    }
    code.for_each_child_mut(&mut |c| replace_var(c, v, with));
}

/// Emit the IR for writing a fn-ref to a struct field.
///
/// Three cases:
/// - Inline non-capturing lambda (`Value::FnRef(d, MAX, _)`): write
///   `OpSetInt4(d_nr)`; the `__closure_rec` vector stays empty.
/// - Inline capturing lambda (a `fn_ref_with_closure` Block ending in
///   `Value::FnRef(d, w, _)`): run the lambda's `alloc_steps` to allocate
///   the closure record in the parent's `Store` under `var(w)`, write
///   `OpSetInt4(d_nr)`, then `OpAppendVector` deep-copies that closure
///   record into element `[0]` of the host's `__closure_rec` vector field.
///   Parent-scope `OpFreeRef(w)` frees the parent's record; the host owns
///   its copy.
/// - Non-inline source (`Var` / `Call` returning a fn-ref) or unrecognised
///   shape: emit a placeholder `OpSetInt4(0)` write and a second-pass
///   parse diagnostic when the shape is unsupported.
#[expect(clippy::too_many_lines, reason = "inherited")]
pub(super) fn emit_fn_ref_field_write(
    p: &mut Parser,
    d_nr: u32,
    f_nr: usize,
    ref_code: Value,
    pos_val: Value,
    val_code: &Value,
) -> Value {
    let unspanned = val_code.unspan().clone();
    match unspanned {
        Value::FnRef(d, w, tp) if w == u16::MAX => {
            // Non-capturing inline lambda — just write the d_nr.
            p.fn_number_write(ref_code, pos_val, d, &tp)
        }
        Value::Block(bl) if bl.name == "fn_ref_with_closure" => {
            // Capturing inline lambda.  bl.operators = [
            //   alloc_steps...,
            //   FnRef(d, w, _)  // last element
            // ].
            let last = bl.operators.last().cloned().unwrap_or(Value::Null);
            let Value::FnRef(d, w, lambda_tp) = last.unspan() else {
                if !p.first_pass {
                    diagnostic!(
                        p.lexer,
                        Level::Error,
                        "internal: fn_ref_with_closure block did not end in FnRef"
                    );
                }
                return Value::Null;
            };
            let (lambda_d, w_var, lambda_tp) = (*d, *w, lambda_tp.as_ref().clone());
            let mut ops: Vec<Value> = bl
                .operators
                .iter()
                .take(bl.operators.len() - 1)
                .cloned()
                .collect();
            // `@FR-L-Escape`, `@FR-L-CapOwn` — the record is built IN PLACE in the host's child
            // slot (`OpChildRec`): `w` names that slot's record, the captures are
            // written straight into it, and it is the HOST's, released with it and by its
            // cascade.  Built apart and copied in, the frame then released the record it had
            // built, and its cascade released the captures the copy still named.
            let in_place = if w_var != u16::MAX && f_nr != usize::MAX && !p.first_pass {
                let closure_rec_d = p.data.def(lambda_d as u32).closure_record();
                (closure_rec_d != u32::MAX).then(|| {
                    let kt = p.data.def(closure_rec_d).known_type();
                    let crec_pos = match &pos_val {
                        Value::Int(pi) => Value::Int(pi + 4),
                        _ => Value::Int(0),
                    };
                    let field = p.cl(
                        "OpGetField",
                        &[ref_code.clone(), crec_pos, Value::Int(i32::from(kt))],
                    );
                    (kt, field)
                })
            } else {
                None
            };
            if let Some((kt, field)) = &in_place {
                let database = p.data.def_nr("OpDatabase");
                // The release of what the record held before reads that record where it lives,
                // in the field: the local names the record this SITE built last, which may sit
                // in another host or be gone.
                let old = p.cl("OpRefFromChildRec", std::slice::from_ref(field));
                let build_at = ops.iter().position(|op| {
                    matches!(op.unspan(), Value::Call(d, args) if *d == database
                        && matches!(args.first().map(Value::unspan), Some(Value::Var(x)) if *x == w_var))
                });
                let displaces = p.fn_field_displaces && crate::keys::field_write_release();
                if let Some(at) = build_at {
                    for op in &mut ops[..at] {
                        replace_var(op, w_var, &old);
                        if displaces {
                            detach_refilled_slot(p, op);
                        }
                    }
                    // `@FR-L-CapOwn` — replacing the record releases it: the record the field held
                    // is bound as `___oldrec`, a view of the host, and the scope pass runs its
                    // cascade right after the bind, once adoption has decided which slots it
                    // OWNS (a captured parameter's it only borrows) and unless it is one this
                    // frame built, whose captures the frame releases at its end (loft#2284).
                    // So every slot it owns is released, the ones this build writes too
                    // (loft#2884), whichever lambda and frame built it.
                    let record = p.data.def(lambda_d as u32).closure_record();
                    let unwritten = unwritten_union_slots(p, lambda_d as u32, &ops, w_var);
                    // A struct literal's initialising write displaces nothing: the bind is an
                    // assignment's alone (`Parser::fn_field_displaces`).
                    let bound = usize::from(displaces);
                    if displaces {
                        ops.insert(
                            at,
                            p.bind_displaced_closure(&ref_code, field.clone(), record),
                        );
                    }
                    // …and the slots it does not write start as nothing (loft#1874).
                    let null = p.data.def_nr("OpNullRefSentinel");
                    for (i, pos) in unwritten.into_iter().enumerate() {
                        let clear = p.cl(
                            "OpSetDbRef",
                            &[
                                Value::Var(w_var),
                                Value::Int(pos),
                                Value::Call(null, Vec::new()),
                            ],
                        );
                        ops.insert(at + bound + 1 + i, clear);
                    }
                }
                for op in &mut ops {
                    if matches!(op.unspan(), Value::Call(d, args) if *d == database
                        && matches!(args.first().map(Value::unspan), Some(Value::Var(x)) if *x == w_var))
                    {
                        let child =
                            p.cl("OpChildRec", &[field.clone(), Value::Int(i32::from(*kt))]);
                        *op = v_set(w_var, child);
                    }
                }
                p.vars.set_skip_free(w_var);
            }
            // Write the d_nr at the loft-attribute position (which maps
            // to the database-side `<attr>` field — the d_nr half).
            ops.push(p.fn_number_write(ref_code.clone(), pos_val.clone(), lambda_d, &lambda_tp));
            // Deep-copy the parent-Store closure record into the host's
            // `__closure_rec` vector at pos+4.  We need the host's
            // closure_rec field as a DbRef + the closure record's
            // known_type for `OpAppendVector`'s type parameter.
            // An assignment's write is `fn_ref_field_replace`: it replaces the record the field
            // held, which the store records hold to its `___oldrec` release (loft#2884).
            let name = if p.fn_field_displaces {
                FN_FIELD_REPLACE
            } else {
                "fn_ref_field_set"
            };
            v_block(ops, Type::Void, name)
        }
        Value::Var(v) => {
            // Allow variable-to-field writes when both sides are non-capturing:
            // the target field uses the unsplit 4-byte `d_nr` layout
            // (`!fn_ref_field_is_split`, queried from the database layout rather
            // than a parse-order-dependent flag, #313) and the source variable is
            // not in `closure_vars`. Writing `d_nr` alone is lossless because the
            // source carries a null closure sentinel and the target has no
            // `__closure_rec` companion field (including closure-record-internal
            // fn-ref fields capturing an outer non-capturing fn-ref).
            let target_is_4b = (d_nr as usize) < p.data.definitions.len()
                && f_nr < p.data.def(d_nr).attributes().len()
                && !p.fn_ref_field_is_split(d_nr, f_nr);
            let source_is_noncapturing =
                matches!(p.vars.tp(v), Type::Function(..)) && !p.fn_local_captures(v);
            if target_is_4b && source_is_noncapturing {
                return p.cl("OpSetInt4", &[ref_code, pos_val, Value::FnRefDnr(v)]);
            }
            // `@FR-L-Escape` — a fn PARAMETER kept in a field that can hold a closure: the write
            // keeps the function number and leaves the closure half as it is, as a named
            // function's does.  Writing it is what makes the function KEEP the parameter
            // (`closure_flow::kept_here`), and a capturing argument is refused at its call, so the
            // value has no closure half to lose.  Without this, the line was legal or refused by
            // whether some caller stored a capturing closure in the same field (P17-G5).
            if !target_is_4b
                && source_is_noncapturing
                && p.vars.is_argument(v)
                && !crate::env_once!(std::env::var_os("LOFT_NO_KEPT_PARAM_FIELD").is_some())
            {
                return p.cl("OpSetInt4", &[ref_code, pos_val, Value::FnRefDnr(v)]);
            }
            // loft#1869, `@FR-L-Fn` — a closure record's capture of a fn-ref keeps the d_nr here
            // and the closure half in the `<name>__clos` capture beside it.
            if target_is_4b
                && p.data
                    .attr(d_nr, &format!("{}__clos", p.data.attr_name(d_nr, f_nr)))
                    != usize::MAX
            {
                return p.cl("OpSetInt4", &[ref_code, pos_val, Value::FnRefDnr(v)]);
            }
            if !p.first_pass {
                diagnostic!(
                    p.lexer,
                    Level::Error,
                    "a closure held in a variable cannot be stored in a struct field: {}",
                    FN_FIELD_CURE
                );
            }
            // Emit a no-op so the rest of construction proceeds.
            p.cl("OpSetInt4", &[ref_code, pos_val, Value::Int(0)])
        }
        Value::Call(_, _) => {
            // P213-deferred: non-inline source.  Capturing-call
            // sources need closure-DbRef copy; deferred.
            if !p.first_pass {
                diagnostic!(
                    p.lexer,
                    Level::Error,
                    "a closure answered by a call cannot be stored in a struct field: {}",
                    FN_FIELD_CURE
                );
            }
            p.cl("OpSetInt4", &[ref_code, pos_val, Value::Int(0)])
        }
        other => {
            // The INTERNAL shapes construction produces: a default-init `Null`, a raw
            // d_nr already lowered to an `Int`, and a `FnRef` with no closure half.  Each
            // really is four bytes wide, so writing four bytes is right for them.
            //
            // Anything ELSE reaching here is a non-inline SOURCE — an `if` or `match` arm,
            // a `??` — and it takes the same refusal `Var` and `Call` take above.  It used
            // to fall through and write four bytes of a value that is twenty wide: the
            // closure half was dropped, and calling through the field then SIGSEGV'd on
            // `--interpret` and hit `unreachable!("invalid fn-ref")` on `--native`, at
            // different arms of the same program.  The two spellings that WERE enumerated
            // got a diagnostic; the ones nobody thought of got the crash, which is the
            // difference this arm removes.
            let d_nr_only = match other {
                // A fn read out of another struct's field: a plain one is four bytes, and one
                // that can hold a closure was refused where it was read (`@FR-L-FieldCall`).
                Value::Block(bl) if bl.name == "fn_ref_field_read" && !bl.operators.is_empty() => {
                    bl.operators[0].clone()
                }
                Value::FnRef(d, _, tp) => return p.fn_number_write(ref_code, pos_val, d, &tp),
                Value::Int(n) if n != 0 => {
                    let tp = p.data.attr_type(d_nr, f_nr);
                    return p.fn_number_write(ref_code, pos_val, n, &tp);
                }
                Value::Int(n) => Value::Int(n),
                Value::Null => Value::Int(0),
                _ => {
                    if !p.first_pass {
                        diagnostic!(
                            p.lexer,
                            Level::Error,
                            "a closure chosen by an `if`, `match` or `??` cannot be stored \
                             in a struct field: {}",
                            FN_FIELD_CURE
                        );
                    }
                    // Emit a no-op so the rest of construction proceeds, exactly as the
                    // `Var` and `Call` refusals above do.
                    Value::Int(0)
                }
            };
            p.cl("OpSetInt4", &[ref_code, pos_val, d_nr_only])
        }
    }
}

/// The type of an `if`/`else` whose arms have been unified: the THEN arm's shape,
/// carrying what EITHER arm can alias.
///
/// The shape comes from `a` because the arms are already unified by the time this
/// runs; only the borrow list has two answers to merge.  It is a UNION, not a
/// pick: an arm yielding a fresh record has an empty dep list, which every free
/// site reads as owned, so taking that arm's answer for the whole join freed a
/// container view the other arm had delivered (loft#978 — silent, both backends).
/// Text was the only type this merged until then, so the rule existed but reached
/// one variant of the many that carry deps.
pub(super) fn merge_dependencies(a: &Type, b: &Type) -> Type {
    // Never (return/break/continue) defers to the other branch's type.
    if matches!(a, Type::Never) {
        return b.clone();
    }
    if matches!(b, Type::Never) {
        return a.clone();
    }
    a.joined_deps(b)
}

/// Collect all `Value::Var` indices reachable anywhere in `val`.
pub(super) fn collect_vars_in(val: &Value, result: &mut crate::fxhash::FxHashSet<u16>) {
    match val {
        // A tuple MEMBER names its tuple (`bump(t.0)` hands a place inside `t`).
        Value::Var(v) | Value::TupleGet(v, _) => {
            result.insert(*v);
        }
        Value::Set(_, body) => collect_vars_in(body, result),
        Value::Call(_, args) => {
            for a in args {
                collect_vars_in(a, result);
            }
        }
        Value::Block(b) | Value::Loop(b) => {
            for op in &b.operators {
                collect_vars_in(op, result);
            }
        }
        Value::Insert(list) => {
            for item in list {
                collect_vars_in(item, result);
            }
        }
        Value::If(c, t, e) => {
            collect_vars_in(c, result);
            collect_vars_in(t, result);
            collect_vars_in(e, result);
        }
        Value::Return(v) | Value::Drop(v) => collect_vars_in(v, result),
        Value::Iter(_, a, b, c) => {
            collect_vars_in(a, result);
            collect_vars_in(b, result);
            collect_vars_in(c, result);
        }
        Value::Span(b) => collect_vars_in(&b.1, result),
        _ => {}
    }
}

/// Collect the capture names written inside any lambda defined in `code`.
///
/// `find_written_vars` walks one function's body without descending into separate
/// lambda definitions, so a `&` parameter mutated only inside a closure must also
/// consult `Definition::mutated_captures` to avoid false "never modified" diagnostics
/// (loft#1276). Returns variable names so the caller can match them against its own
/// parameters.
pub(super) fn lambda_mutated_captures(code: &Value, data: &Data, names: &mut HashSet<String>) {
    match code.unspan() {
        Value::FnRef(d_nr, _, _) if *d_nr >= 0 && (*d_nr as usize) < data.definitions.len() => {
            for n in data.def(*d_nr as u32).mutated_captures() {
                names.insert(n.clone());
            }
        }
        Value::Call(_, args) => {
            for a in args {
                lambda_mutated_captures(a, data, names);
            }
        }
        Value::Block(block) | Value::Loop(block) => {
            for item in &block.operators {
                lambda_mutated_captures(item, data, names);
            }
        }
        Value::Insert(list) | Value::Tuple(list) | Value::Parallel(list) => {
            for item in list {
                lambda_mutated_captures(item, data, names);
            }
        }
        Value::If(cond, then, els) => {
            lambda_mutated_captures(cond, data, names);
            lambda_mutated_captures(then, data, names);
            lambda_mutated_captures(els, data, names);
        }
        Value::Set(_, v)
        | Value::Return(v)
        | Value::Drop(v)
        | Value::Yield(v)
        | Value::TuplePut(_, _, v) => lambda_mutated_captures(v, data, names),
        Value::Iter(_, create, next, extra) => {
            lambda_mutated_captures(create, data, names);
            lambda_mutated_captures(next, data, names);
            lambda_mutated_captures(extra, data, names);
        }
        _ => {}
    }
}

/// for the given user-defined function, return a boolean per
/// parameter indicating whether its body writes that parameter
/// (directly or through a transitive call).  Results are memoised
/// in `cache`; a placeholder (all-false) is inserted before recursive
/// analysis so cycles are broken.  Caller should iterate to fixpoint
/// if precise transitive effects across recursion chains are needed;
/// for linear forwarding (the common case) one pass suffices.
pub(super) fn callee_param_writes(
    fn_nr: u32,
    data: &Data,
    cache: &mut crate::fxhash::FxHashMap<u32, Vec<bool>>,
) -> Vec<bool> {
    data.trace_row_read(fn_nr, "code", "callee_param_writes");
    if let Some(v) = cache.get(&fn_nr) {
        return v.clone();
    }
    if let Some(v) = summarised_param_writes(data, fn_nr) {
        return v;
    }
    let def = data.def(fn_nr);
    let def_body = data.body(fn_nr);
    let n = def.attributes().len();
    // A function placed from its header has no body here: the header says what it writes
    // (`Data::written_elsewhere`), as `use_analysis::callee_written_params` reads it.
    if data.bodied_elsewhere.contains(&fn_nr) {
        let w = data.written_elsewhere.get(&fn_nr);
        return (0..n)
            .map(|i| w.is_some_and(|w| w.contains(&(i as u16))))
            .collect();
    }
    // Break recursion: insert a placeholder before walking the body.
    cache.insert(fn_nr, vec![false; n]);
    if *def_body.code() == Value::Null || n == 0 {
        return vec![false; n];
    }
    // Walked in place: every borrow here is shared, and a clone of each callee's whole body
    // per question was most of `loft check`'s time on a large program.
    let mut written = crate::fxhash::FxHashSet::default();
    find_written_vars(
        def_body.code(),
        data,
        def_body.variables(),
        &mut written,
        cache,
    );
    let result: Vec<bool> = (0..n).map(|i| written.contains(&(i as u16))).collect();
    // Monotone merge with any prior placeholder entry.
    let prev = cache.get(&fn_nr).cloned().unwrap_or_else(|| vec![false; n]);
    let merged: Vec<bool> = prev
        .iter()
        .zip(result.iter())
        .map(|(a, b)| *a || *b)
        .collect();
    cache.insert(fn_nr, merged.clone());
    merged
}

/// For each parameter of `fn_nr`, is the WHOLE value written — the binding reassigned
/// (`p = …`), or a record copied INTO the place a `&R` parameter names (@C185) — here or by
/// a callee it is handed on to?  What the `slow-reference-parameter` advice asks: either is
/// what `&` is for.  [`callee_param_reassigns`] stays the narrower question its scope users
/// ask, what a callee DISPLACES, and a write into the place displaces nothing.
pub(crate) fn callee_param_whole_writes(
    fn_nr: u32,
    data: &Data,
    walk: &mut ParamWalk,
) -> Vec<bool> {
    data.trace_row_read(fn_nr, "code", "callee_param_whole_writes");
    walk.query(fn_nr, data, ParamKind::WholeWrites)
}

/// The three interprocedural parameter questions [`ParamWalk`] answers: is a parameter
/// reassigned ([`crate::parser::callee_param_reassigns`]), rebound to a store the callee owns
/// ([`crate::parser::callee_param_rebinds_owned`]), or written whole
/// ([`callee_param_whole_writes`]) — here or by a callee it is handed on to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ParamKind {
    Reassigns,
    RebindsOwned,
    WholeWrites,
}

/// One kind's answers for every function a pass asks about.  A function's answer is what its
/// own body does to each parameter, joined with what each callee's answer does to the argument
/// it is handed — "here or by a callee it is handed on to".  Over a cycle of calls that is a
/// least fixpoint: the functions of one cycle (Tarjan's strongly connected components, found
/// as the walk goes) are walked again until no answer grows, so every answer is final and the
/// same from whichever function the question entered the cycle.  A walk that read an
/// unfinished member as "writes nothing" and stopped missed a write that came back through
/// the cycle, and its answer depended on where it entered — so no pass could keep it, and
/// every question walked the whole cycle again.
#[derive(Default)]
pub(crate) struct ParamWalk {
    /// Final answers.
    done: HashMap<u32, Vec<bool>>,
    /// The functions still on the walk's stack: their Tarjan index and their answer so far.
    open: HashMap<u32, (usize, Vec<bool>)>,
    stack: Vec<u32>,
    /// Per open frame, the lowest index its walk reached (Tarjan's low-link).
    lows: Vec<usize>,
    next: usize,
    /// The open functions a walk asked about while they were open: a cycle through them.
    looped: crate::fxhash::FxHashSet<u32>,
    /// Set while a cycle is walked again to its fixpoint: its members answer from `open`, and
    /// no frame's low-link moves.
    settling: bool,
    /// The one question this walk answers: its answers are kept by function alone.
    kind: Option<ParamKind>,
}

impl ParamWalk {
    pub(crate) fn query(&mut self, fn_nr: u32, data: &Data, kind: ParamKind) -> Vec<bool> {
        debug_assert!(
            self.kind.is_none_or(|k| k == kind),
            "one ParamWalk answers one question"
        );
        self.kind = Some(kind);
        if let Some(v) = self.done.get(&fn_nr) {
            return v.clone();
        }
        if let Some((idx, approx)) = self.open.get(&fn_nr) {
            if !self.settling
                && let Some(low) = self.lows.last_mut()
            {
                *low = (*low).min(*idx);
            }
            self.looped.insert(fn_nr);
            return approx.clone();
        }
        let def = data.def(fn_nr);
        let def_body = data.body(fn_nr);
        let n = def.attributes().len();
        let field = match kind {
            ParamKind::Reassigns => crate::data::PARAMS_REASSIGNS,
            ParamKind::RebindsOwned => crate::data::PARAMS_REBINDS_OWNED,
            ParamKind::WholeWrites => crate::data::PARAMS_WHOLE_WRITES,
        };
        if let Some(v) = data.placed_params(fn_nr, field, n) {
            return v;
        }
        if *def_body.code() == Value::Null || n == 0 {
            let none = vec![false; n];
            self.done.insert(fn_nr, none.clone());
            return none;
        }
        let idx = self.next;
        self.next += 1;
        self.open.insert(fn_nr, (idx, vec![false; n]));
        self.stack.push(fn_nr);
        self.lows.push(idx);
        let out = self.local(fn_nr, data, kind);
        let low = self.lows.pop().unwrap_or(idx);
        let answer = self.grow(fn_nr, &out);
        if let Some(parent) = self.lows.last_mut() {
            *parent = (*parent).min(low);
        }
        if low < idx {
            // Inside a cycle whose first function is still open: that one settles it.
            return answer;
        }
        let at = self.stack.iter().rposition(|&f| f == fn_nr).unwrap_or(0);
        let members: Vec<u32> = self.stack.split_off(at);
        if members.len() > 1 || self.looped.contains(&fn_nr) {
            let was = std::mem::replace(&mut self.settling, true);
            loop {
                let mut grew = false;
                for &m in &members {
                    let out = self.local(m, data, kind);
                    let before = self
                        .open
                        .get(&m)
                        .map(|(_, a)| a.clone())
                        .unwrap_or_default();
                    grew |= self.grow(m, &out) != before;
                }
                if !grew {
                    break;
                }
            }
            self.settling = was;
        }
        for m in members {
            self.looped.remove(&m);
            if let Some((_, a)) = self.open.remove(&m) {
                self.done.insert(m, a);
            }
        }
        self.done.get(&fn_nr).cloned().unwrap_or_default()
    }

    /// Join `out` into `fn_nr`'s answer so far; the joined answer.
    fn grow(&mut self, fn_nr: u32, out: &[bool]) -> Vec<bool> {
        let entry = self.open.get_mut(&fn_nr).map(|(_, a)| a);
        let Some(a) = entry else {
            return out.to_vec();
        };
        for (slot, w) in a.iter_mut().zip(out) {
            *slot |= *w;
        }
        a.clone()
    }

    /// What `fn_nr`'s own body does, its callees asked through this walk.
    fn local(&mut self, fn_nr: u32, data: &Data, kind: ParamKind) -> Vec<bool> {
        let def = data.def(fn_nr);
        let def_body = data.body(fn_nr);
        let n = def.attributes().len();
        let mut out = vec![false; n];
        match kind {
            ParamKind::Reassigns => {
                collect_param_reassigns(def_body.code(), data, n, &mut out, self)
            }
            ParamKind::RebindsOwned => {
                collect_param_rebinds_owned(def_body.code(), fn_nr, data, n, &mut out, self);
            }
            ParamKind::WholeWrites => {
                collect_param_whole_writes(def_body.code(), data, n, &mut out, self);
                // The link binds are the body's, whichever parameter they reach: collected
                // once.
                let binds = if out.iter().all(|w| *w) {
                    Vec::new()
                } else {
                    var_link_binds(def_body.code(), data)
                };
                for (p, slot) in out.iter_mut().enumerate() {
                    if !*slot {
                        let links = links_of(&binds, p as u16);
                        if !links.is_empty() {
                            def_body.code().walk(&mut |node| {
                                if writes_whole_through(node, data, &links) {
                                    *slot = true;
                                }
                            });
                        }
                    }
                }
            }
        }
        out
    }
}

/// `link = &src` binding a local link to a whole variable: `OpCreateStack(src)`, or
/// `OpVarRef(src)` when `src` is itself a link (a `&` parameter, another local link).
fn var_link_bind(code: &Value, data: &Data) -> Option<(u16, u16)> {
    let Value::Set(link, rhs) = code.unspan() else {
        return None;
    };
    let Value::Call(op, args) = rhs.unspan() else {
        return None;
    };
    if !matches!(data.def(*op).name(), "OpCreateStack" | "OpVarRef") {
        return None;
    }
    match args.first().map(Value::unspan) {
        Some(Value::Var(src)) => Some((*link, *src)),
        _ => None,
    }
}

/// `@FR-B-Ref-Write` — the local links bound by `&` to the whole variable `v`, through links of
/// links (`c = &v; d = &c`).  A whole write of one of them that is not a (re-)bind writes `v`
/// whole: `cur = &l; cur#remove` rebinds `l` as `l = l.next` does.
pub(crate) fn whole_var_links(code: &Value, data: &Data, v: u16) -> Vec<u16> {
    links_of(&var_link_binds(code, data), v)
}

/// Every link bind in `code` ([`var_link_bind`]): `(link, source)`.
fn var_link_binds(code: &Value, data: &Data) -> Vec<(u16, u16)> {
    let mut binds: Vec<(u16, u16)> = Vec::new();
    code.walk(&mut |n| {
        if let Some(b) = var_link_bind(n, data) {
            binds.push(b);
        }
    });
    binds
}

/// [`whole_var_links`] of `v` over binds already collected.
fn links_of(binds: &[(u16, u16)], v: u16) -> Vec<u16> {
    let mut reach = vec![v];
    let mut at = 0;
    while at < reach.len() {
        let src = reach[at];
        for (link, s) in binds {
            if *s == src && !reach.contains(link) {
                reach.push(*link);
            }
        }
        at += 1;
    }
    reach.remove(0);
    reach
}

/// Is `code` a whole write through one of `links` ([`whole_var_links`]) — a write, not the
/// link's own bind or re-point?
pub(crate) fn writes_whole_through(code: &Value, data: &Data, links: &[u16]) -> bool {
    // One match per node, then the links (as `collect_param_whole_writes`): asking
    // `writes_whole` once per link let the optimiser hoist a call node's `Data::def` lookup
    // above the variant test, and on a node that is no call those bytes are padding.
    let writes = match code.unspan() {
        Value::Set(x, _) => links.contains(x),
        Value::Call(d, args) => {
            data.def(*d).name() == "OpCopyRecord"
                && matches!(args.get(1).map(Value::unspan), Some(Value::Var(x)) if links.contains(x))
        }
        _ => false,
    };
    writes && var_link_bind(code, data).is_none()
}

/// Is `code` a whole write of variable `v`: `v = …`, or a record copied into what `v` names
/// (`OpCopyRecord(src, v, kt)`, a `&R` parameter's whole write, @C185)?
pub(crate) fn writes_whole(code: &Value, data: &Data, v: u16) -> bool {
    match code.unspan() {
        Value::Set(x, _) => *x == v,
        Value::Call(d, args) => {
            data.def(*d).name() == "OpCopyRecord"
                && matches!(args.get(1).map(Value::unspan), Some(Value::Var(x)) if *x == v)
        }
        _ => false,
    }
}

fn collect_param_whole_writes(
    code: &Value,
    data: &Data,
    n_params: usize,
    out: &mut [bool],
    walk: &mut ParamWalk,
) {
    // One match per node.  The walk asked `writes_whole` once per parameter and
    // then matched the node again for a call, and the optimiser hoisted the callee number's
    // load and `Data::def`'s check above the variant test: on a node that is no call those
    // bytes are padding, and memcheck reports the branch as a read of uninitialised memory.
    match code.unspan() {
        Value::Set(x, _) => {
            if let Some(slot) = out.get_mut(*x as usize) {
                *slot = true;
            }
        }
        Value::Call(fn_nr, args) => {
            let def = data.def(*fn_nr);
            if def.name() == "OpCopyRecord"
                && let Some(Value::Var(x)) = args.get(1).map(Value::unspan)
                && let Some(slot) = out.get_mut(*x as usize)
            {
                *slot = true;
            }
            if !data.is_native_callee(*fn_nr) {
                let callee = walk.query(*fn_nr, data, ParamKind::WholeWrites);
                for (arg, _) in args.iter().zip(callee.iter()).filter(|(_, w)| **w) {
                    if let Value::Var(v) = arg.unspan()
                        && (*v as usize) < n_params
                    {
                        out[*v as usize] = true;
                    }
                }
            }
        }
        _ => {}
    }
    code.for_each_child(&mut |child| collect_param_whole_writes(child, data, n_params, out, walk));
}

/// Walk `code` marking every parameter slot that is reassigned — directly by a `Value::Set`,
/// or by being handed on to a callee that reassigns the parameter it lands in.
pub(super) fn collect_param_reassigns(
    code: &Value,
    data: &Data,
    n_params: usize,
    out: &mut [bool],
    walk: &mut ParamWalk,
) {
    if let Value::Set(v, _) = code.unspan()
        && (*v as usize) < n_params
    {
        out[*v as usize] = true;
    }
    if let Value::Call(fn_nr, args) = code.unspan()
        && !data.is_native_callee(*fn_nr)
    {
        let callee = walk.query(*fn_nr, data, ParamKind::Reassigns);
        for (i, arg) in args.iter().enumerate() {
            if i < callee.len()
                && callee[i]
                && let Value::Var(v) = arg.unspan()
                && (*v as usize) < n_params
            {
                out[*v as usize] = true;
            }
        }
    }
    code.for_each_child(&mut |child| collect_param_reassigns(child, data, n_params, out, walk));
}

/// Walk `code` marking every parameter slot rebound to an OWNED value — directly by a
/// `Value::Set`, or by being handed on to a callee that rebinds the parameter it lands in.
/// The VISIBLE parameter — its attribute index — that variable `v` of `fn_nr` is, or `None`
/// for a local or a hidden parameter (a return buffer renamed onto a local, a text work
/// buffer: the caller writes no argument for either).  A parameter's variable is numbered by
/// its attribute index only while every attribute exists before the body's first local: a
/// hidden one added later is numbered after the locals, and a local below the attribute
/// count is no parameter.
fn param_attr(data: &Data, fn_nr: u32, v: u16, n_params: usize) -> Option<usize> {
    let def = data.def(fn_nr);
    let def_body = data.body(fn_nr);
    let vars = def_body.variables();
    if v >= vars.count() || !vars.is_argument(v) {
        return None;
    }
    let name = vars.name(v);
    def.attributes()
        .iter()
        .take(n_params)
        .position(|a| a.name == name)
        .filter(|&a| !def.attributes()[a].hidden)
}

pub(super) fn collect_param_rebinds_owned(
    code: &Value,
    fn_nr: u32,
    data: &Data,
    n_params: usize,
    out: &mut [bool],
    walk: &mut ParamWalk,
) {
    if let Value::Set(v, rhs) = code.unspan()
        && let Some(a) = param_attr(data, fn_nr, *v, n_params)
        && !matches!(rhs.unspan(), Value::Null)
        && matches!(
            crate::use_analysis::ownership_of(data, fn_nr, rhs),
            crate::use_analysis::Own::Owned
        )
    {
        out[a] = true;
    }
    if let Value::Call(callee, args) = code.unspan()
        && !data.is_native_callee(*callee)
    {
        let inner = walk.query(*callee, data, ParamKind::RebindsOwned);
        for (i, arg) in args.iter().enumerate() {
            if i < inner.len()
                && inner[i]
                && let Value::Var(v) = arg.unspan()
                && let Some(a) = param_attr(data, fn_nr, *v, n_params)
            {
                out[a] = true;
            }
        }
    }
    code.for_each_child(&mut |child| {
        collect_param_rebinds_owned(child, fn_nr, data, n_params, out, walk);
    });
}

impl Parser {
    /// #318: does `tp` (transitively) store a capturing closure — a
    /// struct with a capturing-lambda fn field (`assigned_lambda_d_nr`
    /// set), reached through struct fields, vector/keyed-collection
    /// content, or tuple elements?
    ///
    /// Values of such types are frame-bound: the closure record holds
    /// raw DbRefs into the stores of the frame that owns the captures,
    /// and copying the value into storage that outlives that frame (a
    /// return value, another struct's field, a collection element)
    /// leaves dangling DbRefs — silent cross-object corruption once
    /// the store slot is reused.  The three escape sinks reject on
    /// this predicate; locals and downward argument passing stay free.
    /// `@FR-L-CapOwn` — bind `___oldrec`, the closure record a write to `place` displaces, as
    /// a VIEW of `place`: `field` reads the record out of the place's closure slot.  Its one use
    /// is the cascade the scope pass places after the bind, which must release what the record
    /// IN the slot adopted.  Bound with no dep it read as an owner whose deps were stripped, and
    /// a child read is a projection of its host (`@FR-L-OutOfLine`), so `@FR-B-Copy` minted a
    /// copy: the cascade ran on the copy, and the copy — `skip_free` — leaked one record per
    /// write.  The slot is overwritten only after the cascade, so `@FR-B-View` keeps the alias.
    pub(crate) fn bind_displaced_closure(
        &mut self,
        place: &Value,
        field: Value,
        record: u32,
    ) -> Value {
        let deps = crate::use_analysis::place_root(place, &self.data)
            .map_or_else(crate::data::Deps::none, crate::data::Deps::frame1);
        let old = self.create_unique("__oldrec", &Type::Reference(record, deps));
        self.vars.set_skip_free(old);
        v_set(old, self.cl("OpRefFromChildRec", &[field]))
    }

    /// `@FR-L-CapOwn` — the closure records an overwrite of the place `to` (a
    /// field holding a value of type `tp`) displaces, bound so their cascades run: `to`
    /// itself when the value holds none.  Each fn field of the value, and of every INLINE
    /// struct member of it, keeps its closure record as a child record in the host's store;
    /// the copy that overwrites the place frees those records' bytes, and what they ADOPTED
    /// is released by their cascades, which the scope pass places after each `___oldrec`
    /// bind (`capture_adoption::cascade_before_record_frees`).  Hooks do not run:
    /// `@FR-H-Drop-Not` leaves an overwritten field's droppables to the author, and adopted
    /// captures are not droppables but stores the closure owns.
    ///
    /// Built as the place argument of the overwriting copy, so it runs after the right-hand
    /// side is computed — which may read the old value — and before the copy replaces it.
    pub(crate) fn release_displaced_closures(&mut self, to: &Value, tp: &Type) -> Value {
        fn collect(
            p: &Parser,
            tp: &Type,
            path: &[(u16, u16)],
            out: &mut Vec<(Vec<(u16, u16)>, u16, u32)>,
            seen: &mut Vec<u32>,
        ) {
            let Type::Reference(d, deps) = tp.base() else {
                return;
            };
            if deps.contains(&u16::MAX) || seen.contains(d) {
                return;
            }
            seen.push(*d);
            let kt = p.data.def(*d).known_type();
            for a in p.data.def(*d).attributes() {
                let crec = p.database.position(kt, &format!("{}__closure_rec", a.name));
                if crec != u16::MAX && a.assigned_lambda_d_nr != u32::MAX {
                    let record = p.data.def(a.assigned_lambda_d_nr).closure_record();
                    if record != u32::MAX {
                        out.push((path.to_vec(), crec, record));
                    }
                } else if let Type::Reference(m, mdeps) = a.typedef.base()
                    && !mdeps.contains(&u16::MAX)
                {
                    let pos = p.database.position(kt, &a.name);
                    if pos != u16::MAX {
                        let mut deeper = path.to_vec();
                        deeper.push((pos, p.data.def(*m).known_type()));
                        collect(p, &a.typedef, &deeper, out, seen);
                    }
                }
            }
            seen.pop();
        }
        if self.first_pass || !to.is_place_read(&self.data) {
            return to.clone();
        }
        let mut fields = Vec::new();
        collect(self, tp, &[], &mut fields, &mut Vec::new());
        if fields.is_empty() {
            return to.clone();
        }
        let mut ops = Vec::new();
        for (path, crec, record) in fields {
            let mut place = to.clone();
            for (pos, kt) in path {
                place = self.cl(
                    "OpGetField",
                    &[place, Value::Int(i32::from(pos)), Value::Int(i32::from(kt))],
                );
            }
            let field = self.cl(
                "OpGetField",
                &[place, Value::Int(i32::from(crec)), Value::Int(0)],
            );
            ops.push(self.bind_displaced_closure(to, field, record));
        }
        ops.push(to.clone());
        v_block(ops, tp.clone(), "displaced_closures")
    }

    /// The return deps an instance's `-> T` record return was declared without, from its body.
    ///
    /// @FR-F-Ret / @FR-O-Oracle — a template's `-> T` record return carries NO deps: its
    /// `ref_return` is skipped (the promotion is deferred to instantiation), so the
    /// `MergeAttr` that writes `-> Ctr["x"]` on a concrete twin never ran, and the instance
    /// read as a fresh owner while its body hands the ARGUMENT up.  The caller then bound
    /// the argument's own store and a write through the result wrote the argument, on both
    /// backends.  Ask the ONE derivation the body itself answers to — the oracle's return
    /// summary — and let the
    /// instance's declared return say what its twin's says, so the caller copies a
    /// borrowed return exactly as it does for a named function.
    ///
    /// A pure BORROW only.  A `Join` — a mint on one arm and the argument on the other —
    /// is delivered through a return buffer on a named function (`ref_return`'s per-arm
    /// leg), which a monomorph does not have yet; a dep alone would make the caller copy
    /// the mint arm and orphan the minted store.  That shape stays as it is.
    ///
    /// And only where every return LEAF is the parameter itself.  A local bound from it
    /// (`y: T = x; y`) COPIES at codegen for a record (@FR-B-Copy) — a copy the IR does
    /// not show, so the oracle reads the local as a borrow of `x` — and declaring that a
    /// borrow made the caller decline its lift and free nothing: three corpus generics
    /// leaked one record per call under `LOFT_STRICT_STORES`.  What comes back through a
    /// local is owned, and the caller adopts it as before.
    pub(super) fn derive_monomorph_return_deps(&mut self, d_nr: u32, g_nr: u32) {
        let new_returned = self.data.def(d_nr).returned().clone();
        if !(new_returned.depend().is_empty() && crate::data::has_lifetime_concern(&new_returned)) {
            return;
        }
        if Self::lists_answered_whole(&new_returned) {
            return;
        }
        let attrs_n = self.data.def(d_nr).attributes().len();
        crate::loft_trace!(
            generic,
            "monomorph return deps fn={} oracle={:?}",
            self.data.def(d_nr).name(),
            crate::use_analysis::return_ownership(&self.data, d_nr)
        );
        // loft#1880 — the oracle reads a SELF call as a mint, so a recursive instance that
        // only ever hands its argument's view along (`el(v, i - 1)`, base case `v[0]`)
        // reads as a `Join`; the leaf walk settles it by the induction the recursion is.
        // The self call still names the TEMPLATE here (`instantiate_nested_generics` runs
        // below), and handed the same parameter it can only reach this instance.
        if let crate::use_analysis::Own::Borrowed { base } | crate::use_analysis::Own::Join { base } =
            crate::use_analysis::return_ownership(&self.data, d_nr)
            && (base as usize) < attrs_n
            && !self.data.def(d_nr).attributes()[base as usize].hidden
            && self.param_may_lend(d_nr, base as usize)
            && matches!(&self.data.body(d_nr).code, Value::Block(bl)
            if Self::every_return_leaf_views_one_of_as(
                &self.data,
                &bl.operators,
                &[base],
                g_nr,
                collection_return_views_whole_binds(&new_returned),
                &self.data.body(d_nr).variables,
            ))
        {
            // Written directly: `set_returned` refuses a second write on purpose (a return
            // type must not change), and this does not change it — it adds the deps the
            // type was declared without.
            //
            // ATTR space, not frame: `base` is an attribute index — the guard above tests
            // it against `attributes().len()` — and `Definition.returned` is a DEF-space
            // home, so `Deps::attrs` is what states it.  `Type::depending` builds
            // `Deps::frame1`, which tags the same number as a caller FRAME variable, and
            // `call_dependencies` reads this list with `as_attr_indices`.
            let with_dep = self
                .data
                .def(d_nr)
                .returned()
                .clone()
                .with_deps(&crate::data::Deps::attrs(vec![base]));
            self.data.definitions[d_nr as usize].returned = with_dep;
        } else if let Some(params) = self.monomorph_views_of_params(d_nr, g_nr) {
            // loft#1880 — no ONE parameter, but a SET of them: a recursion that swaps its
            // arguments (`sw(b, a, i - 1)`, base case `a[0]`) hands back a view of `a` or of
            // `b`, which its twin declares `-> T["a", "b"]`.
            let with_dep = self
                .data
                .def(d_nr)
                .returned()
                .clone()
                .with_deps(&crate::data::Deps::attrs(params));
            self.data.definitions[d_nr as usize].returned = with_dep;
        }
    }

    /// Can what `d_nr` answers be a view of its parameter `i`?  A tuple parameter is members in
    /// the frame, never a store, so a tuple answered as its record was minted for the answer.
    fn param_may_lend(&self, d_nr: u32, i: usize) -> bool {
        let def = self.data.def(d_nr);
        let boxed = matches!(def.returned().base(),
            Type::Reference(r, _) if self.data.is_tuple_def(*r));
        !(boxed && matches!(def.attributes()[i].typedef.base(), Type::Tuple(_)))
    }

    /// loft#1880 — the visible heap parameters an instance's every return leaf is a VIEW into
    /// (`v[0]`, `w.h`), with self calls read by induction
    /// ([`Self::every_return_leaf_views_one_of_as`]), or `None`.  A leaf that is a bare parameter
    /// is left to `bind_monomorph_join_return`, which binds that Join into an owned local: the
    /// result is then the instance's own, and declaring it a borrow too would make the caller
    /// copy it and drop the instance's copy.
    pub(super) fn monomorph_views_of_params(&self, d_nr: u32, g_nr: u32) -> Option<Vec<u16>> {
        let def = self.data.def(d_nr);
        let def_body = self.data.body(d_nr);
        let Value::Block(bl) = &def_body.code else {
            return None;
        };
        let params: Vec<u16> = def
            .attributes()
            .iter()
            .enumerate()
            .filter(|(i, a)| {
                !a.hidden
                    && crate::data::has_lifetime_concern(&a.typedef)
                    && self.param_may_lend(d_nr, *i)
            })
            .filter_map(|(i, _)| u16::try_from(i).ok())
            .collect();
        if params.is_empty() {
            return None;
        }
        fn bare_param_leaf(v: &Value, vars: &crate::variables::Function, tail: bool) -> bool {
            match v.unspan() {
                Value::Return(inner) => bare_param_leaf(inner, vars, true),
                Value::If(_, t, e) => {
                    bare_param_leaf(t, vars, tail) || bare_param_leaf(e, vars, tail)
                }
                Value::Block(b) | Value::Loop(b) => {
                    let n = b.operators.len();
                    b.operators
                        .iter()
                        .enumerate()
                        .any(|(i, op)| bare_param_leaf(op, vars, tail && i + 1 == n))
                }
                Value::Var(x) => tail && vars.is_argument(*x),
                _ => false,
            }
        }
        // …a Join only: where no leaf mints (`if c { return a; } b`, a BORROW of one of
        // several parameters), nothing binds an owned local, and the instance declares the set
        // its twin does (`-> F["a", "b"]`) so the caller copies.
        let n = bl.operators.len();
        let borrows_only = matches!(
            crate::use_analysis::return_ownership(&self.data, d_nr),
            crate::use_analysis::Own::Borrowed { .. }
        );
        // …left to `bind_monomorph_join_return`, which binds RECORD returns only: a collection
        // return (a `hash`, a `vector`) has no such binder, so it takes the parameter set its
        // twin declares (`-> hash["a", "b"]`) — undeclared, the caller adopted its own
        // argument's store as fresh and freed it beside the argument (G-Mono/1872).
        let record_return =
            matches!(
                def.returned().base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            ) || crate::env_once!(std::env::var_os("LOFT_NO_TEMPLATE_CALL_VIEW").is_some());
        if !borrows_only
            && record_return
            && bl
                .operators
                .iter()
                .enumerate()
                .any(|(i, op)| bare_param_leaf(op, &def_body.variables, i + 1 == n))
        {
            return None;
        }
        Self::every_return_leaf_views_one_of_as(
            &self.data,
            &bl.operators,
            &params,
            g_nr,
            collection_return_views_whole_binds(def.returned()),
            &def_body.variables,
        )
        .then_some(params)
    }

    /// loft#1874 — point lambda `b` at the closure record lambda `a` already shares with any
    /// other lambda written into the same fn field, growing that union record by `b`'s captures
    /// (by name).  The first union gets a record of its own, `__closure_0u_<a's record>`, so
    /// neither lambda's own record changes shape.  A captured name the two type differently
    /// gets a slot per lambda ([`Self::capture_alias`]).
    pub(super) fn unite_field_closure_records(&mut self, a: u32, b: u32) {
        let ra = self.data.def(a).closure_record();
        let rb = self.data.def(b).closure_record();
        if ra == u32::MAX || rb == u32::MAX || ra == rb {
            return;
        }
        let union = if self.data.def(ra).is_union_record() {
            ra
        } else {
            let name = format!("{}{}", crate::data::UNION_RECORD, self.data.def(ra).name);
            let pos = *self.data.def(ra).position();
            let u = self.data.add_made_def(&name, &pos, DefType::Struct);
            self.merge_closure_attrs(u, ra, a);
            u
        };
        self.merge_closure_attrs(union, rb, b);
        for (l, own) in [(a, ra), (b, rb)] {
            if own != union {
                self.own_closure_record.entry(l).or_insert(own);
            }
            self.data.definitions[l as usize].closure_record = union;
        }
    }

    /// `@FR-L-Enum`, `@FR-L-Escape` — a function field that several variants of an enum declare
    /// is ONE field to `v.field`, whichever variant `v` holds: the closures stored in it share
    /// one record ([`Self::unite_field_closure_records`], as in a struct's field), and every
    /// variant has room for that record.  Kept per variant, a read took each closure by the first
    /// variant's shape and lost its captures (loft#3522).
    pub(super) fn share_variant_closures(&mut self) {
        for e in 0..self.data.definitions() {
            if self.data.def_type(e) != DefType::Enum {
                continue;
            }
            let mut fields: Vec<(String, Type, Vec<(u32, usize)>)> = Vec::new();
            for v in self.data.def(e).attributes() {
                let v = self.data.variant_of(e, &v.name);
                if v == u32::MAX {
                    continue;
                }
                for (a_nr, a) in self.data.def(v).attributes().iter().enumerate() {
                    if !matches!(a.typedef.base(), Type::Function(..)) {
                        continue;
                    }
                    let tp = a.typedef.without_deps();
                    match fields.iter_mut().find(|(n, t, _)| *n == a.name && *t == tp) {
                        Some((_, _, at)) => at.push((v, a_nr)),
                        None => fields.push((a.name.clone(), tp, vec![(v, a_nr)])),
                    }
                }
            }
            for (_, _, at) in fields {
                self.share_field_closure(&at);
            }
        }
    }

    /// One closure record for the fields `at` (variant, attribute), which one name reads.
    fn share_field_closure(&mut self, at: &[(u32, usize)]) {
        let lambda_of =
            |p: &Self, (v, a): (u32, usize)| p.data.def(v).attributes()[a].assigned_lambda_d_nr;
        let Some(first) = at
            .iter()
            .map(|f| lambda_of(self, *f))
            .find(|l| *l != u32::MAX)
        else {
            return;
        };
        for &(v, a) in at {
            let lambda = lambda_of(self, (v, a));
            if lambda == u32::MAX {
                self.data.definitions[v as usize].attributes[a].assigned_lambda_d_nr = first;
                continue;
            }
            let record = self.data.def(lambda).closure_record();
            if record == u32::MAX || record == self.data.def(first).closure_record() {
                continue;
            }
            // Each lambda written into this variant's field joins with the record of its own.
            for l in 0..self.data.definitions() {
                if self.data.def(l).closure_record() == record {
                    if let Some(own) = self.own_closure_record.get(&l) {
                        self.data.definitions[l as usize].closure_record = *own;
                    }
                    self.unite_field_closure_records(first, l);
                }
            }
        }
    }

    /// loft#2889, `@FR-L-CapOwn` — give every heap capture of a fn field's closure record an
    /// EXIT slot beside it, `<slot>#exit`, hidden and owning.
    ///
    /// A frame that hands the struct holding the field to a call cannot know which record the
    /// field holds when the struct leaves: the callee may write the field again and release the
    /// record the frame built.  So that record only borrows what it captured, the frame keeps
    /// each store, and at the store's release the frame writes it into this slot of whatever
    /// record the field holds then (`Scopes::exit_handover`).  That record's cascade frees it,
    /// once, on every run.  A slot nobody hands a store stays null and releases nothing.
    /// Added after every file's field assignments are recorded and before the layout, so the
    /// union record (loft#1874) and a single lambda's record get the same slots.
    pub(super) fn add_field_exit_slots(&mut self) {
        if !self.first_pass || !crate::keys::exit_capture_handover() {
            return;
        }
        let mut records: Vec<u32> = Vec::new();
        for d in 0..self.data.definitions() {
            if !matches!(
                self.data.def(d).def_type,
                DefType::Struct | DefType::EnumValue
            ) {
                continue;
            }
            for a in self.data.def(d).attributes() {
                if a.assigned_lambda_d_nr == u32::MAX
                    || !matches!(a.typedef.base(), Type::Function(..))
                {
                    continue;
                }
                let rec = self.data.def(a.assigned_lambda_d_nr).closure_record();
                if rec != u32::MAX && !records.contains(&rec) {
                    records.push(rec);
                }
            }
        }
        for rec in records {
            let slots: Vec<(String, Type)> = self
                .data
                .def(rec)
                .attributes()
                .iter()
                .filter(|at| {
                    !at.hidden
                        && !at.name.starts_with("__")
                        && !at.name.ends_with("__own")
                        && !at.name.ends_with(crate::data::EXIT_SLOT)
                        && !at.name.ends_with("__clos")
                        && !at.name.ends_with(LINK_SLOT)
                        && matches!(at.typedef.base(), Type::Reference(held, deps)
                            if !deps.is_empty()
                                && !self.data.def(*held).label().starts_with("__cell_")
                                && self.data.def(*held).name != crate::parser::vectors::FN_RECORD)
                })
                .map(|at| (at.name.clone(), at.typedef.clone()))
                .collect();
            for (slot, tp) in slots {
                let exit = format!("{slot}{}", crate::data::EXIT_SLOT);
                if self.data.attr(rec, &exit) != usize::MAX {
                    continue;
                }
                if let Some(frame) = self.union_slot_frames.get(&(rec, slot.clone())).copied() {
                    self.union_slot_frames.insert((rec, exit.clone()), frame);
                }
                let at = self.data.add_attribute(&mut self.lexer, rec, &exit, tp);
                self.data.definitions[rec as usize].attributes[at].hidden = true;
            }
        }
    }

    /// Add closure record `from`'s attributes — lambda `lambda`'s captures — to `into` by name.
    ///
    /// loft#2886, `@FR-L-CapOwn` — a slot belongs to ONE frame, the function whose body builds
    /// the record: whether a capture is owned or borrowed is that frame's verdict, and the
    /// record's one cascade reads it per slot.  So a name `into` already holds for another
    /// frame gets a slot of its own, `f<frame>__<name>` ([`crate::scopes::capture_slot`] finds
    /// it from the frame); lambdas of one frame share the name's slot.  A name `into` holds as
    /// another type in the same frame gets `<name>__<lambda>`.  Both are recorded in
    /// [`Self::capture_alias`].
    ///
    /// `@FR-L-Fn` — a slot that goes with a capture (`<name>__clos`, the closure half of a
    /// captured fn-ref; `<name>__own`, `<name>#exit`) is found beside it, by the capture's slot
    /// name and the same ending, so it is named after that slot and never on its own: a name
    /// free in `into` for the half alone would part the two, and the closure read null.
    pub(super) fn merge_closure_attrs(&mut self, into: u32, from: u32, lambda: u32) {
        let frame = self.lambda_frames.get(&lambda).copied().unwrap_or(u32::MAX);
        let attrs: Vec<(String, Type, bool)> = self
            .data
            .def(from)
            .attributes()
            .iter()
            .map(|a| (a.name.clone(), a.typedef.clone(), a.value_const))
            .collect();
        self.merge_closure_slots(into, attrs, lambda, frame, from);
    }

    /// [`Self::merge_closure_attrs`] with the slots `attrs` of record `from`, which is no record
    /// of this process where another file's closure fills them (`field_fills`).
    pub(super) fn merge_closure_slots(
        &mut self,
        into: u32,
        attrs: Vec<(String, Type, bool)>,
        lambda: u32,
        frame: u32,
        from: u32,
    ) {
        let captures: std::collections::HashSet<String> =
            attrs.iter().map(|(name, ..)| name.clone()).collect();
        for (name, tp, value_const) in attrs {
            let spelled = self.spelled_slot(lambda, &name);
            let beside = BESIDE_A_CAPTURE.iter().find_map(|end| {
                let capture = name.strip_suffix(end)?;
                let slot = self
                    .capture_alias
                    .get(&(lambda, self.spelled_slot(lambda, capture)))?;
                captures.contains(capture).then(|| format!("{slot}{end}"))
            });
            if let Some(slot) = &beside {
                self.capture_alias
                    .insert((lambda, spelled.clone()), slot.clone());
                if self.data.attr(into, slot) != usize::MAX {
                    continue;
                }
            }
            let at = self.data.attr(into, &name);
            let other_frame = at != usize::MAX
                && crate::keys::frame_capture_slots()
                && frame != u32::MAX
                && self
                    .union_slot_frames
                    .get(&(into, name.clone()))
                    .is_some_and(|f| *f != frame);
            let framed = format!("f{frame}__{name}");
            let slot = if let Some(slot) = beside {
                slot
            } else if at == usize::MAX {
                name.clone()
            } else if other_frame {
                let fa = self.data.attr(into, &framed);
                if fa != usize::MAX && self.data.attr_type(into, fa) == tp {
                    self.capture_alias.insert((lambda, spelled), framed);
                    continue;
                }
                let alias = if fa == usize::MAX {
                    framed
                } else {
                    format!("{name}__{lambda}")
                };
                self.capture_alias.insert((lambda, spelled), alias.clone());
                alias
            } else if self.data.attr_type(into, at) == tp {
                continue;
            } else {
                let alias = format!("{name}__{lambda}");
                self.capture_alias.insert((lambda, spelled), alias.clone());
                alias
            };
            self.union_slot_frames.insert((into, slot.clone()), frame);
            let at = self.data.add_attribute(&mut self.lexer, into, &slot, tp);
            self.data.definitions[into as usize].attributes[at].value_const = value_const;
            if let Some(shared) = self
                .data
                .closure_shared_vectors
                .get(&(from, name.clone()))
                .cloned()
            {
                self.data
                    .closure_shared_vectors
                    .insert((into, slot), shared);
            }
        }
    }

    /// The attribute of closure record `rec` that holds lambda `lambda`'s capture `name` —
    /// the captured variable's own name, or the alias a fn field's union record gave it
    /// (loft#1874).
    pub(crate) fn capture_attr(&self, lambda: u32, rec: u32, name: &str) -> usize {
        match self.capture_alias.get(&(lambda, name.to_string())) {
            Some(alias) => self.data.attr(rec, alias),
            None => self.data.attr(rec, &self.own_slot(lambda, name)),
        }
    }

    /// The slot name of lambda `lambda`'s capture spelled `name`: the captured variable's own name
    /// (`@FR-B-Scope`, loft#3017), which is the spelling unless that named another variable first.
    /// `name` may carry the ending of a slot beside a capture ([`Self::merge_closure_attrs`]).
    pub(crate) fn own_slot(&self, lambda: u32, name: &str) -> String {
        let (capture, end) = slot_ending(name);
        match self.captured_own_name(lambda, capture) {
            Some(own) => format!("{own}{end}"),
            None => name.to_string(),
        }
    }

    /// The inverse of [`Self::own_slot`]: how lambda `lambda` spells the capture of slot `slot`.
    pub(crate) fn spelled_slot(&self, lambda: u32, slot: &str) -> String {
        let (own, end) = slot_ending(slot);
        match self.captured_as(lambda, own) {
            Some(spelled) if spelled != own => format!("{spelled}{end}"),
            _ => slot.to_string(),
        }
    }

    pub(crate) fn type_carries_closure(&self, tp: &Type) -> bool {
        self.closure_field_in(tp).is_some()
    }

    /// The field a value of `tp` stores a capturing closure in, at any depth: the struct or
    /// variant that declares it, and its name.
    pub(crate) fn closure_field_in(&self, tp: &Type) -> Option<(u32, String)> {
        // Like `fn_ref_field_is_split`, derive from the registered
        // database layout (built from the COMPLETE first pass) rather
        // than `assigned_lambda_d_nr`, so the answer is independent of
        // pass-2 body-parse order.
        fn walk_def(
            data: &Data,
            db: &crate::database::Stores,
            d: u32,
            seen: &mut std::collections::HashSet<u32>,
        ) -> Option<(u32, String)> {
            if d == u32::MAX || (d as usize) >= data.definitions.len() || !seen.insert(d) {
                return None;
            }
            let kt = data.def(d).known_type();
            data.def(d).attributes().iter().find_map(|a| {
                if db.position(kt, &format!("{}__closure_rec", a.name)) == u16::MAX {
                    walk(data, db, &a.typedef, seen)
                } else {
                    Some((d, a.name.clone()))
                }
            })
        }
        fn walk(
            data: &Data,
            db: &crate::database::Stores,
            tp: &Type,
            seen: &mut std::collections::HashSet<u32>,
        ) -> Option<(u32, String)> {
            match tp.base() {
                // #328: a `reference<T>` POINTER field (the u16::MAX share
                // marker) copies only a 12-byte DbRef, never the record —
                // it cannot smuggle a closure record's bytes, so the
                // carrying-walk stops at the pointer boundary.  (Escaping
                // a pointer to frame-local state is the generic, documented
                // reference<T> borrow hazard — not the #318 copy class.)
                Type::Reference(_, deps) if deps.contains(&u16::MAX) => None,
                Type::Reference(d, _) => walk_def(data, db, *d, seen),
                Type::Vector(c, _) => walk(data, db, c, seen),
                Type::Hash(d, _, _)
                | Type::Sorted(d, _, _)
                | Type::Index(d, _, _)
                | Type::Radix(d, _, _)
                | Type::Trie(d, _, _) => walk_def(data, db, *d, seen),
                Type::Tuple(elems) => elems.iter().find_map(|e| walk(data, db, e, seen)),
                // A value of an enum may be any of its variants (loft#3523).
                Type::Enum(d, true, _) => data
                    .def(*d)
                    .attributes()
                    .iter()
                    .find_map(|v| walk_def(data, db, data.variant_of(*d, &v.name), seen)),
                _ => None,
            }
        }
        walk(
            &self.data,
            &self.database,
            tp,
            &mut std::collections::HashSet::new(),
        )
    }
}

/// `@FR-F-Ret`, `@FR-B-Copy` — does a whole-variable bind inside an instance returning `ret`
/// VIEW its source?  For a collection (a vector, a keyed collection) it does: the bind shares
/// the store, and the concrete twin declares the borrow (`-> hash["x"]`); for a record it
/// copies.  Undeclared, the caller lifted a collection answer as fresh and freed its own
/// argument's store beside the argument.  `LOFT_NO_COLLECTION_LOCAL_VIEW=1` answers no.
pub(super) fn collection_return_views_whole_binds(ret: &Type) -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_COLLECTION_LOCAL_VIEW").is_some())
        && !matches!(ret.base(), Type::Reference(_, _) | Type::Enum(_, true, _))
        && crate::data::has_lifetime_concern(ret)
}

/// Whole-program parameter-write facts for the scope pass: per function, the
/// [`callee_param_writes`] answer as the LEAST FIXPOINT over the call graph, computed once from
/// the bodies as the scope pass receives them.
///
/// Asked per question with an empty cache, every answer re-walked the callee's whole call graph
/// — the scope pass asks per function and per rewrite candidate, so a check of a 167-module
/// program spent a large part of its cold minute in these walks — and the answer depended on
/// the order the pass happened to reach functions in: a callee already scanned answered from
/// its rewritten body, one not yet from the parser's, and a recursion cycle answered from
/// whichever member was asked first.  The summary is one answer per function: the parser's
/// bodies as the scope pass starts, and for a cycle every write any member makes through the
/// cycle.  A program without recursion gets the same answer a fresh walk gave.
pub(crate) type ParamWritesSummary = crate::data::ScopedSpan;

/// Per function, which of its parameters it writes (`Data::param_writes`).
pub(crate) type ParamWrites = crate::fxhash::FxHashMap<u32, Vec<bool>>;

/// Compute the summary for `data` and answer [`callee_param_writes`] from it until dropped.
pub(crate) fn param_writes_summary(data: &Data) -> ParamWritesSummary {
    data.param_writes
        .open(crate::data::Lazy::Ready(param_writes_of(data)))
}

/// [`param_writes_summary`], computed on the span's first read: for a span whose code holds
/// the `Data` shared, where a phase that never asks should not pay for it.
pub(crate) fn param_writes_summary_lazy(data: &Data) -> ParamWritesSummary {
    data.param_writes
        .open(crate::data::Lazy::<ParamWrites>::Pending)
}

/// Compute a lazy [`param_writes_summary_lazy`] span now, if it is still pending: a pass that
/// changes bodies calls it before its first change, so the summary describes the bodies the
/// pass found, as an eager one would.
pub(crate) fn settle_param_writes(data: &Data) {
    data.param_writes
        .with_lazy(|| param_writes_of(data), |_: Option<&mut ParamWrites>| ());
}

fn param_writes_of(data: &Data) -> ParamWrites {
    let mut cur: crate::fxhash::FxHashMap<u32, Vec<bool>> = crate::fxhash::FxHashMap::default();
    let fns: Vec<u32> = (0..data.definitions())
        .filter(|&d| *data.body(d).code() != Value::Null && !data.def(d).attributes().is_empty())
        .collect();
    for d in 0..data.definitions() {
        let n = data.def(d).attributes().len();
        // @PLN249 — a function placed from its header writes what the header says
        // (`Data::written_elsewhere`); no walk reaches it, so its entry starts there.
        let placed = data
            .bodied_elsewhere
            .contains(&d)
            .then(|| data.written_elsewhere.get(&d));
        let entry = match placed {
            Some(w) => (0..n)
                .map(|i| w.is_some_and(|w| w.contains(&(i as u16))))
                .collect(),
            None => vec![false; n],
        };
        cur.insert(d, entry);
    }
    // Monotone: a walk only adds writes, so it stops; each walk reads the facts so far.  The
    // first pass walks every body; after it only the CALLERS of a function whose facts grew are
    // walked again (a worklist), since a body's answer reads its callees' facts and nothing else.
    let mut callers: Vec<(u32, u32)> = Vec::new();
    let mut seen = crate::fxhash::FxHashSet::default();
    for &d in &fns {
        seen.clear();
        data.body(d).code().any_node(&mut |n| {
            if let Value::Call(c, _) = n
                && *c != d
                && seen.insert(*c)
            {
                callers.push((*c, d));
            }
            false
        });
    }
    callers.sort_unstable();
    let mut queue: std::collections::VecDeque<u32> = fns.iter().copied().collect();
    let mut queued: crate::fxhash::FxHashSet<u32> = fns.iter().copied().collect();
    while let Some(d) = queue.pop_front() {
        queued.remove(&d);
        let def_body = data.body(d);
        let mut written = crate::fxhash::FxHashSet::default();
        find_written_vars(
            def_body.code(),
            data,
            def_body.variables(),
            &mut written,
            &mut cur,
        );
        let entry = cur.get_mut(&d).expect("every definition has an entry");
        let mut grew = false;
        for (i, w) in entry.iter_mut().enumerate() {
            if !*w && written.contains(&(i as u16)) {
                *w = true;
                grew = true;
            }
        }
        if grew {
            // A self call reads its own facts too.
            if queued.insert(d) {
                queue.push_back(d);
            }
            let from = callers.partition_point(|&(callee, _)| callee < d);
            for &(_, c) in callers[from..]
                .iter()
                .take_while(|&&(callee, _)| callee == d)
            {
                if queued.insert(c) {
                    queue.push_back(c);
                }
            }
        }
    }
    cur
}

/// The summary's answer for `fn_nr`, when one is open for this `Data` and holds it.
fn summarised_param_writes(data: &Data, fn_nr: u32) -> Option<Vec<bool>> {
    data.param_writes.with_lazy(
        || param_writes_of(data),
        |m: Option<&mut ParamWrites>| m.as_ref()?.get(&fn_nr).cloned(),
    )
}

impl Parser {
    /// `@FR-L-CapScalar` (@C198) — a closure that reads a value struct answers the value the
    /// variable had at the build.  Where nothing can change the variable from the build on, the
    /// variable's own store holds exactly that value for as long as the closure can be called,
    /// so the record shares it instead of holding a copy (GOALS.md § No gun to shoot yourself
    /// in the foot with: the code says what is wanted, how is loft's).  At `parent_d`'s pass-1
    /// body end, before `fill_all` lays the records out.
    ///
    /// The copy stays where the variable can change: a write that can run after a build that
    /// captures it ([`writes_after_build`]: a later statement, anything in a loop around the
    /// build), a closure that writes it, a parameter (whose store is the caller's while the
    /// call runs and after a closure escapes it), a variable that is a view of another place
    /// (its type carries deps), and one a written view depends on.  A rebind counts as a write.
    pub(crate) fn share_unchanged_value_captures(&mut self, parent_d: u32) {
        if !self.first_pass
            || parent_d == u32::MAX
            || (parent_d as usize) >= self.data.definitions.len()
            || crate::keys::value_capture_share_off()
        {
            return;
        }
        let Some(direct) = self.fn_lambdas.get(&parent_d).cloned() else {
            return;
        };
        let mut nested: Vec<u32> = Vec::new();
        let mut todo: Vec<u32> = direct
            .iter()
            .filter_map(|d| self.fn_lambdas.get(d).cloned())
            .flatten()
            .collect();
        while let Some(lam) = todo.pop() {
            if nested.contains(&lam) || direct.contains(&lam) {
                continue;
            }
            nested.push(lam);
            if let Some(inner) = self.fn_lambdas.get(&lam) {
                todo.extend(inner.iter().copied());
            }
        }
        let code = self.data.body(parent_d).code().clone();
        let closure_writes = self
            .value_capture_writes
            .get(&parent_d)
            .cloned()
            .unwrap_or_default();
        // (lambda, attribute, name) of every inline value-struct capture of a direct lambda.
        let mut inline: Vec<(u32, String)> = Vec::new();
        for lam in &direct {
            let rec = self.data.def(*lam).closure_record();
            if rec == u32::MAX {
                continue;
            }
            for a in 0..self.data.attributes(rec) {
                if self.data.inline_value_capture(&self.data.attr_type(rec, a)) {
                    inline.push((*lam, self.data.attr_name(rec, a)));
                }
            }
        }
        let mut names: Vec<String> = inline.iter().map(|(_, n)| n.clone()).collect();
        names.sort();
        names.dedup();
        for name in names {
            let v = self.vars.var(crate::variables::VarName::written(&name));
            // @FR-O-Proxy asks copy — a view of another place may change with it: keep the copy.
            if v == u16::MAX
                || self.vars.is_argument(v)
                || self.vars.is_value_param_shadow(v)
                || closure_writes.contains(&name)
                || !self.vars.tp(v).depend().is_empty()
            {
                continue;
            }
            let mut unchanged = true;
            for (lam, _) in inline.iter().filter(|(_, n)| *n == name) {
                // A build this body does not show is no proof of anything: the copy stays.
                if !builds_lambda(&code, *lam) {
                    unchanged = false;
                    break;
                }
                let after = writes_after_build(&code, *lam, &self.data, &self.vars);
                if after.contains(&v)
                    || after
                        .iter()
                        .any(|w| *w != v && self.vars.tp(*w).depend().contains(&v))
                {
                    unchanged = false;
                    break;
                }
            }
            if !unchanged {
                continue;
            }
            let shared = self.closure_attr_type(&self.vars.tp(v).clone());
            for lam in direct.iter().chain(nested.iter()) {
                let rec = self.data.def(*lam).closure_record();
                if rec == u32::MAX {
                    continue;
                }
                let a = self.capture_attr(*lam, rec, &name);
                if a != usize::MAX && self.data.inline_value_capture(&self.data.attr_type(rec, a)) {
                    self.data.retype_capture_attr(rec, a, shared.clone());
                }
            }
        }
    }
}

/// Does `code` build lambda `lambda`'s closure — hold its `FnRef`?
fn builds_lambda(code: &Value, lambda: u32) -> bool {
    if let Value::FnRef(d, _, _) = code
        && u32::try_from(*d) == Ok(lambda)
    {
        return true;
    }
    let mut found = false;
    code.for_each_child(&mut |c| found = found || builds_lambda(c, lambda));
    found
}

/// The variables a write can reach after lambda `lambda`'s closure is built in `code`: every
/// later statement of each block around the build, everything in a loop around it (a later pass
/// runs after it), and the rest of the statement that holds it.  An over-count only keeps a
/// copy, so a statement whose order inside is not followed counts whole.
fn writes_after_build(
    code: &Value,
    lambda: u32,
    data: &Data,
    vars: &crate::variables::Function,
) -> crate::fxhash::FxHashSet<u16> {
    let mut out = crate::fxhash::FxHashSet::default();
    let mut cache = crate::fxhash::FxHashMap::default();
    collect_after(code, lambda, data, vars, &mut out, &mut cache);
    out
}

fn collect_after(
    code: &Value,
    lambda: u32,
    data: &Data,
    vars: &crate::variables::Function,
    out: &mut crate::fxhash::FxHashSet<u16>,
    cache: &mut crate::fxhash::FxHashMap<u32, Vec<bool>>,
) -> bool {
    if !builds_lambda(code, lambda) {
        return false;
    }
    match code {
        Value::Block(block) => {
            let mut built = false;
            for item in &block.operators {
                if built {
                    find_written_vars(item, data, vars, out, cache);
                } else {
                    built = collect_after(item, lambda, data, vars, out, cache);
                }
            }
        }
        Value::If(cond, then, els) if !builds_lambda(cond, lambda) => {
            collect_after(then, lambda, data, vars, out, cache);
            collect_after(els, lambda, data, vars, out, cache);
        }
        Value::Span(b) => {
            collect_after(&b.1, lambda, data, vars, out, cache);
        }
        _ => find_written_vars(code, data, vars, out, cache),
    }
    true
}
