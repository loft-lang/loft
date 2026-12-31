// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I64 — Bytecode compiler (IR to bytecode): the analyses every backend asks

//! `@FR-R-CompleteWrite` — does a literal group, a mint or a callee write EVERY field of the
//! record it is given ([`complete_writes`], [`buffer_complete`])?  Read from the IR and the
//! schema alone: the scope pass places the answer in a callee's header, and the optimiser and
//! both writers read it to leave out a prefill nothing would see.

use crate::data::{Data, Value};
use crate::database::Stores;
use crate::ir_shape::call_named;
use std::collections::{HashMap, HashSet};

/// @PLN157 § V-y — what [`complete_writes`] admitted: `db_vars` are locals whose EVERY
/// `OpDatabase` site heads a covering literal group (the emitter calls `OpDatabaseNP`);
/// `mint_tps` are element types whose every `OpNewRecord` site in this function does
/// (the emitter calls `OpNewRecordNP`).
#[derive(Default)]
pub struct CompleteWrites {
    pub db_vars: HashSet<u16>,
    pub mint_tps: HashSet<u16>,
    /// `@C137`'s fresh-field arm: each record copy into a FIELD of a record a literal group
    /// is building (`OpCopyRecord(src, OpGetField(…e…, off, Sub), Sub)`), by argument-slice
    /// address, with the type it writes.  The destination was just created, so a null source
    /// leaves it what the prefill writes — the emitter writes `Sub`'s default in the copy's
    /// null arm, which a prefilled element already holds and an element minted without the
    /// prefill does not (`@FR-R-CompleteWrite`).  Computed whatever the switches say: it is not an
    /// optimisation.
    pub fresh_fields: HashMap<usize, u16>,
}

/// The variable a field chain `OpGetField(…OpGetField(Var(t), a, _)…, b, _)` is rooted at,
/// and whether it IS that variable (no field step).
fn field_chain_root(v: &Value, data: &Data) -> Option<(u16, bool)> {
    if let Value::Var(t) = v.unspan() {
        return Some((*t, true));
    }
    let args = call_named(v, data, "OpGetField")?;
    field_chain_root(args.first()?, data).map(|(t, _)| (t, false))
}

/// A record copy into a field reached from `target`: its argument slice's address and the
/// type it writes.  A copy flagged FRESH already writes a null source absent
/// (`Stores::copy_null_into`) and needs no arm of its own.
fn fresh_field_copy(stmt: &Value, target: u16, data: &Data) -> Option<(usize, u16)> {
    let args = call_named(stmt, data, "OpCopyRecord")?;
    let (root, whole) = field_chain_root(args.get(1)?, data)?;
    let Value::Int(raw) = args.get(2)?.unspan() else {
        return None;
    };
    let raw = u16::try_from(*raw).ok()?;
    (root == target && !whole && raw & crate::keys::COPY_FRESH_DEST == 0)
        .then_some((args.as_ptr() as usize, raw & crate::keys::COPY_TP_MASK))
}

/// The record copies into fields of the element `target` that the MINT at index `at - 1`
/// builds ([`CompleteWrites::fresh_fields`]): every statement up to the `OpFinishRecord`
/// that closes the element builds that one record, and nothing outside the literal names
/// its compiler temporary.  A declared local's literal is not read here: a later
/// `x.prev = p` writes a record that exists, and the IR does not tell the two apart.
fn collect_fresh_fields(
    ops: &[Value],
    at: usize,
    target: u16,
    data: &Data,
    out: &mut HashMap<usize, u16>,
) {
    for stmt in ops.iter().skip(at) {
        if let Some((addr, sub)) = fresh_field_copy(stmt, target, data) {
            out.insert(addr, sub);
        } else if let Value::If(_, _, absent) = stmt.unspan()
            && let Some((addr, sub)) = fresh_field_copy(single_op(absent), target, data)
        {
            // `@FR-R-ValueRecord`'s copy out of a nullable value record into a field of the
            // element (`vr_copy`): its absent arm is a record copy into that field, as fresh as
            // a bare one — the literal writes the field once, in one arm or the other.
            out.insert(addr, sub);
        } else if call_named(stmt, data, "OpFinishRecord")
            .and_then(|a| a.get(1))
            .is_some_and(|e| matches!(e.unspan(), Value::Var(v) if *v == target))
        {
            return;
        }
    }
}

/// An `If` arm as the one statement it holds: a block of one statement (lines aside) is that
/// statement, anything else is itself — as `FnWriter::arm_value` reads an arm in the C writer.
fn single_op(arm: &Value) -> &Value {
    if let Value::Block(b) = arm.unspan() {
        let mut ops = b
            .operators
            .iter()
            .filter(|o| !matches!(o.unspan(), Value::Line(_)));
        if let (Some(only), None) = (ops.next(), ops.next()) {
            return only;
        }
    }
    arm
}

/// An element handed to a call AS ITS RETURN BUFFER, and copied from the call's answer when
/// that is another record: `r = f(…, e)` then `if OpDistinctStore(r, e) OpCopyRecord(r, e,
/// FRESH | tp) else null`.  The element is written whole on both arms when `f` writes every
/// field of the buffer it is handed ([`buffer_complete`]) — the answer is then `e` itself —
/// and the copy, flagged FRESH for the element's type, writes every byte of `e` otherwise.
fn call_pair_covers(
    ops: &[Value],
    at: usize,
    target: u16,
    tp: u16,
    data: &Data,
    stores: &Stores,
) -> bool {
    let mut rest = ops
        .iter()
        .skip(at)
        .filter(|o| !matches!(o.unspan(), Value::Line(_)));
    let Some(Value::Set(r, call)) = rest.next().map(Value::unspan) else {
        return false;
    };
    let Value::Call(f, args) = call.unspan() else {
        return false;
    };
    if (*f as usize) >= data.definitions.len() {
        return false;
    }
    let Some(rb) = data.def(*f).hidden_return_buffer_attr() else {
        return false;
    };
    let names_target = |v: &Value| v.any_node(&mut |n| matches!(n, Value::Var(u) if *u == target));
    let handed = args.iter().enumerate().all(|(i, a)| {
        if i == rb {
            matches!(a.unspan(), Value::Var(u) if *u == target)
        } else {
            !names_target(a)
        }
    });
    if !handed {
        return false;
    }
    let Some(Value::If(test, copy, other)) = rest.next().map(Value::unspan) else {
        return false;
    };
    let pair = |v: &Value, name: &str| {
        call_named(v, data, name).is_some_and(|a| {
            matches!(a.first().map(Value::unspan), Some(Value::Var(u)) if u == r)
                && matches!(a.get(1).map(Value::unspan), Some(Value::Var(u)) if *u == target)
        })
    };
    let fresh = call_named(copy, data, "OpCopyRecord").is_some_and(|a| {
        matches!(a.get(2).map(Value::unspan), Some(Value::Int(n)) if u16::try_from(*n)
            .is_ok_and(|n| n & crate::keys::COPY_FRESH_DEST != 0 && n & crate::keys::COPY_TP_MASK == tp))
    });
    pair(test, "OpDistinctStore")
        && pair(copy, "OpCopyRecord")
        && fresh
        && matches!(other.unspan(), Value::Null)
        && buffer_complete(data, stores, *f)
}

/// Does `f` write every field of the return buffer it is handed before it answers it?  Every
/// mint of the buffer heads a covering literal ([`complete_writes`]'s `db_vars`), and every
/// `return` of the buffer follows such a mint in its own block.  A recursive chain answers no
/// past two levels.
pub(crate) fn buffer_complete(data: &Data, stores: &Stores, f: u32) -> bool {
    // A callee placed from its header answers what its body answered where it was read.
    if let Some(answer) = crate::scopes::placed_fact(data, f, crate::scopes::FACT_BUFFER_COMPLETE) {
        return answer.is_some();
    }
    let def = data.def(f);
    let def_body = data.body(f);
    let Some(rb) = def
        .hidden_return_buffer_attr()
        .map(|i| def_body.variables().var(def.attributes()[i].var_name()))
    else {
        return false;
    };
    if data.buffer_complete_depth.with(|d| *d) >= 2 {
        return false;
    }
    data.buffer_complete_depth.with(|d| *d += 1);
    let complete = complete_writes(data, stores, f).db_vars.contains(&rb);
    data.buffer_complete_depth.with(|d| *d -= 1);
    if !complete {
        return false;
    }
    let mut ok = true;
    def_body.code().any_node(&mut |n| {
        if let Value::Block(bl) = n {
            let mut minted = false;
            for op in &bl.operators {
                if guarded_mint(op, data).is_some_and(|(v, _)| v == rb)
                    || call_named(op, data, "OpDatabase").is_some_and(
                        |a| matches!(a.first().map(Value::unspan), Some(Value::Var(u)) if *u == rb),
                    )
                {
                    minted = true;
                }
                if let Value::Return(x) = op.unspan()
                    && matches!(x.unspan(), Value::Var(u) if *u == rb)
                    && !minted
                {
                    ok = false;
                }
            }
        }
        !ok
    });
    ok
}

/// `if <test of v> null else OpDatabase(v, tp)` — the mint a struct literal built into a
/// return buffer opens with: the record the caller handed, or a fresh one.  The test names
/// only `v`.
fn guarded_mint(stmt: &Value, data: &Data) -> Option<(u16, u16)> {
    let Value::If(test, then, els) = stmt.unspan() else {
        return None;
    };
    if !matches!(then.unspan(), Value::Null) {
        return None;
    }
    let args = call_named(els, data, "OpDatabase")?;
    let (Some(Value::Var(v)), Some(Value::Int(tp))) = (
        args.first().map(Value::unspan),
        args.get(1).map(Value::unspan),
    ) else {
        return None;
    };
    if test.any_node(&mut |n| matches!(n, Value::Var(u) if u != v)) {
        return None;
    }
    Some((*v, u16::try_from(*tp).ok()?))
}

/// @PLN157 § V-y (`@FR-R-CompleteWrite`) — the literal groups whose write set is
/// COMPLETE, so the default prefill writes nothing that survives: the parser's lowering
/// writes every field explicitly (a named value, the declared default, the interned
/// empty text, the null sentinel, `false`, the variant tag), and the emitter's proof is
/// coverage of every schema field position by the group's contiguous `OpSet*`s.
/// `db_vars` is keyed by the LOCAL (every `OpDatabase(v, …)` site must head a covering
/// group — a var built completely in one branch and partially in another declines);
/// `mint_tps` by the ELEMENT TYPE (every `Set(_, OpNewRecord(…, tp, …))` group in the
/// function must cover it).  The interpreter keeps the prefill and is the oracle.
#[expect(
    clippy::too_many_lines,
    reason = "one scan classifying both group heads (locals and mint types) beside its site counts"
)]
pub fn complete_writes(data: &Data, stores: &Stores, def_nr: u32) -> CompleteWrites {
    let def = data.def(def_nr);
    let def_body = data.body(def_nr);
    let def_body = data.body(def_nr);
    let body = def_body.code();
    let mut out = CompleteWrites::default();
    let mut db_declined: HashSet<u16> = HashSet::new();
    let mut mint_declined: HashSet<u16> = HashSet::new();
    // `@FR-R-CompleteWrite` — complete only when EVERY site heads a covering group: a site the scan below
    // never reaches is neither covered nor declined, so all sites are counted against it.
    let (db_sites, mint_sites) = mint_site_counts(body, data);
    let mut db_covered: HashMap<u16, u32> = HashMap::new();
    let mut mint_covered: HashMap<u16, u32> = HashMap::new();
    body.any_node(&mut |n| {
        // A loop's body is a statement list as a block's is: its groups are classified too.
        if let Value::Block(bl) | Value::Loop(bl) = n {
            let ops = &bl.operators;
            for (i, stmt) in ops.iter().enumerate() {
                match stmt.unspan() {
                    // `OpDatabase(v, tp)` heading a struct-literal group.
                    Value::Call(d, args)
                        if (*d as usize) < data.definitions.len()
                            && data.def(*d).name() == "OpDatabase" =>
                    {
                        let (Some(Value::Var(v)), Some(Value::Int(tp))) = (
                            args.first().map(Value::unspan),
                            args.get(1).map(Value::unspan),
                        ) else {
                            continue;
                        };
                        let Ok(tp) = u16::try_from(*tp) else {
                            db_declined.insert(*v);
                            continue;
                        };
                        if group_covers_type(ops, i + 1, *v, tp, data, stores, &out.fresh_fields) {
                            out.db_vars.insert(*v);
                            *db_covered.entry(*v).or_default() += 1;
                        } else {
                            db_declined.insert(*v);
                        }
                    }
                    // A return buffer's guarded mint, `if <v holds a record> null else
                    // OpDatabase(v, tp)`, heading the literal group: on either arm the group
                    // writes the record the statements after it name.
                    Value::If(_, _, _) if let Some((v, tp)) = guarded_mint(stmt, data) => {
                        if group_covers_type(ops, i + 1, v, tp, data, stores, &out.fresh_fields) {
                            out.db_vars.insert(v);
                            *db_covered.entry(v).or_default() += 1;
                        } else {
                            db_declined.insert(v);
                        }
                    }
                    // `Set(e, OpNewRecord(P, tp, fld))` heading a mint group: the sets
                    // that follow write through `e`.
                    Value::Set(e, inner) => {
                        let Value::Call(d, cargs) = inner.unspan() else {
                            continue;
                        };
                        if (*d as usize) >= data.definitions.len()
                            || data.def(*d).name() != "OpNewRecord"
                        {
                            continue;
                        }
                        collect_fresh_fields(ops, i + 1, *e, data, &mut out.fresh_fields);
                        let Some(Value::Int(ptp)) = cargs.get(1).map(Value::unspan) else {
                            continue;
                        };
                        let Ok(ptp) = u16::try_from(*ptp) else {
                            continue;
                        };
                        // The element's CONTENT type is what the prefill would walk.
                        let fld = match cargs.get(2).map(Value::unspan) {
                            Some(Value::Int(f)) => u16::try_from(*f).unwrap_or(u16::MAX),
                            _ => u16::MAX,
                        };
                        let etp = if fld == u16::MAX {
                            stores.content(ptp)
                        } else {
                            stores.content(stores.field_type(ptp, fld))
                        };
                        if etp != u16::MAX
                            && (group_covers_type(
                                ops,
                                i + 1,
                                *e,
                                etp,
                                data,
                                stores,
                                &out.fresh_fields,
                            ) || call_pair_covers(ops, i + 1, *e, etp, data, stores))
                        {
                            out.mint_tps.insert(ptp);
                            *mint_covered.entry(ptp).or_default() += 1;
                        } else {
                            mint_declined.insert(ptp);
                        }
                    }
                    _ => {}
                }
            }
        }
        false
    });
    if std::env::var("LOFT_TRACE_COMPLETE_WRITE").is_ok_and(|v| v != "0") {
        trace_complete_declines(
            def, def_body,
            &out,
            (&db_covered, &db_sites),
            (&mint_covered, &mint_sites),
        );
    }
    if crate::rewrite_census::declines_wanted() {
        const UNCOVERED: &str = "a literal group leaves a field of the record unwritten";
        const NO_GROUP: &str = "a mint that heads no statement group of a block or loop";
        for v in db_sites.keys() {
            let why = if db_declined.contains(v) {
                UNCOVERED
            } else if db_covered.get(v) == db_sites.get(v) {
                continue;
            } else {
                NO_GROUP
            };
            crate::rewrite_census::declined_in(
                "R-CompleteWrite",
                def.name(),
                def_body.variables().name(*v),
                why,
            );
        }
        for t in mint_sites.keys() {
            let why = if mint_declined.contains(t) {
                UNCOVERED
            } else if mint_covered.get(t) == mint_sites.get(t) {
                continue;
            } else {
                NO_GROUP
            };
            crate::rewrite_census::declined_in(
                "R-CompleteWrite",
                def.name(),
                &format!("type {t}"),
                why,
            );
        }
    }
    out.db_vars
        .retain(|v| !db_declined.contains(v) && db_covered.get(v) == db_sites.get(v));
    out.mint_tps
        .retain(|t| !mint_declined.contains(t) && mint_covered.get(t) == mint_sites.get(t));
    out
}

/// Every `OpDatabase(v, …)` site per local and every `OpNewRecord(…, tp, …)` site
/// per type in `body`, wherever it stands: what [`complete_writes`] compares its covered
/// sites against.
fn mint_site_counts(body: &Value, data: &Data) -> (HashMap<u16, u32>, HashMap<u16, u32>) {
    let mut db_sites: HashMap<u16, u32> = HashMap::new();
    let mut mint_sites: HashMap<u16, u32> = HashMap::new();
    body.any_node(&mut |n| {
        if let Value::Call(d, args) = n
            && (*d as usize) < data.definitions.len()
        {
            match data.def(*d).name() {
                "OpDatabase" => {
                    if let Some(Value::Var(v)) = args.first().map(Value::unspan) {
                        *db_sites.entry(*v).or_default() += 1;
                    }
                }
                "OpNewRecord" => {
                    if let Some(Value::Int(ptp)) = args.get(1).map(Value::unspan)
                        && let Ok(ptp) = u16::try_from(*ptp)
                    {
                        *mint_sites.entry(ptp).or_default() += 1;
                    }
                }
                _ => {}
            }
        }
        false
    });
    (db_sites, mint_sites)
}

/// `LOFT_TRACE_COMPLETE_WRITE=1` — each local and type [`complete_writes`] declines because
/// not every one of its sites heads a covering group, with the counts.
#[allow(clippy::type_complexity)]
fn trace_complete_declines(
    def: &crate::data::Definition, def_body: &crate::data::Body,
    out: &CompleteWrites,
    db: (&HashMap<u16, u32>, &HashMap<u16, u32>),
    mint: (&HashMap<u16, u32>, &HashMap<u16, u32>),
) {
    for v in out.db_vars.iter().filter(|v| db.0.get(v) != db.1.get(v)) {
        eprintln!(
            "complete-write: {} local {} declined: {:?} of {:?} sites covered",
            def.name(),
            def_body.variables().name(*v),
            db.0.get(v),
            db.1.get(v)
        );
    }
    for t in out
        .mint_tps
        .iter()
        .filter(|t| mint.0.get(t) != mint.1.get(t))
    {
        eprintln!(
            "complete-write: {} mint type {t} declined: {:?} of {:?} sites covered",
            def.name(),
            mint.0.get(t),
            mint.1.get(t)
        );
    }
}

/// `@FR-R-CompleteWrite` — do the statements FOLLOWING index `at` in `ops` cover every field
/// position of `tp` with contiguous `OpSet*`s on `target` (@PLN157 § V-y)?  Coverage is by BYTE OFFSET
/// against the schema's field list, the variant tag included (its field sits at
/// position 0 and the literal's `OpSetEnum` writes it), and by WIDTH: a write narrower than
/// its field ([`set_width`] against the field type's size) leaves the field's other bytes to
/// the prefill.  A field the run never reaches
/// — a nested struct arriving by `OpCopyRecord`, a vector field bound by an append —
/// leaves the group incomplete, and the prefill stays: the check can only DECLINE the
/// elision, never miscompile it.  A struct-ENUM element is covered where the group writes
/// every field position of every variant (`variant_union`): whichever variant the literal
/// builds, no byte a variant's field reads is left to the prefill.
#[expect(clippy::too_many_lines)]
pub(crate) fn group_covers_type(
    ops: &[Value],
    at: usize,
    target: u16,
    tp: u16,
    data: &Data,
    stores: &Stores,
    fresh: &HashMap<usize, u16>,
) -> bool {
    if (tp as usize) >= stores.types.len() {
        return false;
    }
    let union;
    let fields: &[crate::database::Field] = match &stores.types[tp as usize].parts {
        crate::database::Parts::Struct(f) | crate::database::Parts::EnumValue(_, f) => f,
        crate::database::Parts::Enum(variants) => match variant_union(stores, variants) {
            Some(u) => {
                union = u;
                &union
            }
            None => return false,
        },
        _ => return false,
    };
    if fields.is_empty() {
        return false;
    }
    // Field position → the bytes a write there stored.  A field is covered only by a write as
    // wide as the field: the parser primes an inline struct-ENUM field with a 4-byte
    // `OpSetInt4(e, pos, 0)`, and the variant's out-of-line child slot past those four bytes is
    // READ by the `OpSetChildRec` that fills it — an elided prefill handed it a garbage record
    // number to release.
    let mut written: HashMap<u16, u16> = HashMap::new();
    // An inline record field written member by member: field position → member position → the
    // bytes written there.
    let mut members: HashMap<u16, HashMap<u16, u16>> = HashMap::new();
    let mut stop: Option<&Value> = None;
    for stmt in ops.iter().skip(at) {
        match stmt.unspan() {
            Value::Line(_) => {}
            // A bind of another variable whose value never names the record — the value a
            // later set stores, `__lift = f(…)` — reads nothing the prefill would write.
            Value::Set(x, rhs)
                if *x != target
                    && !rhs.any_node(&mut |n| matches!(n, Value::Var(u) if *u == target)) => {}
            // The declaration's own bind (`v = OpGetField(target, 0, tp)`) interleaves
            // a VECTOR store's group between the OpDatabase and the length reset — a
            // member that covers nothing.  (The collection-field prefill is ONE u32
            // zero at the field position, exactly the group's `OpSetInt4`'s width, so
            // admitting the shape is width-equal, not width-blind.)
            Value::Set(_, x)
                if matches!(x.unspan(), Value::Call(d, cargs)
                    if (*d as usize) < data.definitions.len()
                        && data.def(*d).name() == "OpGetField"
                        && matches!(cargs.first().map(Value::unspan),
                            Some(Value::Var(u)) if *u == target)) => {}
            // A WHOLE-record copy into the element (`self.items += [p]`, `p` a value of the
            // element type delivered field by field) writes every field: it covers the type
            // when the element owns no heap.  A heap-owning element is covered too when the
            // copy is flagged FRESH (`keys::COPY_FRESH_DEST`) for this very type: such a copy
            // never reads its destination — no `remove_claims`, then `copy_block` over every
            // byte and fresh handles from `copy_claims`, or every byte zeroed for a null
            // source (`Stores::copy_null_into`) — so the prefill's zeroed handles are read by
            // nothing.  Unflagged, the copy releases what the destination holds, and only the
            // prefill makes that nothing.
            Value::Call(d, args)
                if (*d as usize) < data.definitions.len()
                    && data.def(*d).name() == "OpCopyRecord"
                    && matches!(args.get(1).map(Value::unspan), Some(Value::Var(w)) if *w == target) =>
            {
                return whole_copy_covers(args, tp, stores);
            }
            // `@FR-R-ValueRecord`'s copy out of a NULLABLE carrier (`value_record`, `vr_copy`):
            // `if <present> { the tuple's fields, set one by one } else <whole copy>` — the
            // present arm covers when its own statements do, the absent arm by the whole-copy
            // rule above, so either way every byte is written.  The test names no field of
            // `target`.
            Value::If(cond, then, els)
                if !cond.any_node(&mut |n| matches!(n, Value::Var(u) if *u == target))
                    && let Some(cargs) = call_named(els, data, "OpCopyRecord")
                    && matches!(cargs.get(1).map(Value::unspan), Some(Value::Var(w)) if *w == target)
                    && let Value::Block(b) = then.unspan() =>
            {
                return whole_copy_covers(cargs, tp, stores)
                    && group_covers_type(&b.operators, 0, target, tp, data, stores, fresh);
            }
            // The same `vr_copy` aimed at one of the element's FIELDS (`e.prev = p`, `p` a
            // nullable value record): `if <present> { each member set through
            // `OpGetField(target, off)` } else <copy into that field>`.  The present arm covers
            // the field when its sets write every member of the field's type; the absent arm
            // when the copy is the field-copy arm's below — FRESH, of the field's own type — so
            // either way the field is written whole and the scan goes on past it.
            Value::If(cond, then, els)
                if !cond.any_node(&mut |n| matches!(n, Value::Var(u) if *u == target))
                    && let Some(cargs) = call_named(els, data, "OpCopyRecord")
                    && let Some(f) =
                        cargs.get(1).and_then(|a| call_named(a, data, "OpGetField"))
                    && matches!(f.first().map(Value::unspan), Some(Value::Var(w)) if *w == target)
                    && let Value::Block(b) = then.unspan() =>
            {
                let Some(off) = vr_field_copy_covers(
                    &b.operators,
                    cargs,
                    f,
                    target,
                    fields,
                    data,
                    stores,
                    fresh,
                ) else {
                    stop = Some(stmt);
                    break;
                };
                note_write(&mut written, off, u16::MAX);
            }
            // A record copy into one of the element's FIELDS writes that field whole: its
            // null arm writes the field's default (`CompleteWrites::fresh_fields`, the same
            // scan's members), a present source every byte.  A field type that owns heap is
            // covered only by a FRESH copy, for the reason the whole-record arm gives.
            Value::Call(d, args)
                if (*d as usize) < data.definitions.len()
                    && data.def(*d).name() == "OpCopyRecord"
                    && let Some(f) =
                        args.get(1).and_then(|a| call_named(a, data, "OpGetField"))
                    && matches!(f.first().map(Value::unspan), Some(Value::Var(w)) if *w == target) =>
            {
                let (Some(Value::Int(off)), Some(Value::Int(n))) =
                    (f.get(1).map(Value::unspan), args.get(2).map(Value::unspan))
                else {
                    stop = Some(stmt);
                    break;
                };
                let (Ok(off), Ok(n)) = (u16::try_from(*off), u16::try_from(*n)) else {
                    stop = Some(stmt);
                    break;
                };
                let sub = n & crate::keys::COPY_TP_MASK;
                let field = fields.iter().find(|fd| fd.position == off);
                if field.is_none_or(|fd| fd.content != sub)
                    || (n & crate::keys::COPY_FRESH_DEST == 0
                        && !fresh.contains_key(&(args.as_ptr() as usize)))
                    || (stores.owns_heap(sub) && n & crate::keys::COPY_FRESH_DEST == 0)
                {
                    stop = Some(stmt);
                    break;
                }
                // The copy writes the field whole: its type is the field's.
                note_write(&mut written, off, u16::MAX);
            }
            Value::Call(d, args) if (*d as usize) < data.definitions.len() => {
                let name = data.def(*d).name();
                if name.starts_with("OpSet")
                    && matches!(args.first().map(Value::unspan), Some(Value::Var(w)) if *w == target)
                    && let Some(Value::Int(off)) = args.get(1).map(Value::unspan)
                    && let Ok(off) = u16::try_from(*off)
                {
                    note_write(&mut written, off, set_width(name));
                } else if name.starts_with("OpSet")
                    && let Some(f) = args.first().and_then(|a| call_named(a, data, "OpGetField"))
                    && matches!(f.first().map(Value::unspan), Some(Value::Var(w)) if *w == target)
                    && let Some(Value::Int(off)) = f.get(1).map(Value::unspan)
                    && let Ok(off) = u16::try_from(*off)
                    && let Some(Value::Int(m)) = args.get(1).map(Value::unspan)
                    && let Ok(m) = u16::try_from(*m)
                {
                    note_write(members.entry(off).or_default(), m, set_width(name));
                } else {
                    stop = Some(stmt);
                    break;
                }
            }
            _ => {
                stop = Some(stmt);
                break;
            }
        }
    }
    let whole = |w: &HashMap<u16, u16>, f: &crate::database::Field| {
        w.get(&f.position)
            .is_some_and(|n| *n >= stores.size(f.content))
    };
    let covered = |f: &crate::database::Field| {
        whole(&written, f)
            || leaves_written(stores, &written, f.position, f.content)
            || members.get(&f.position).is_some_and(|m| {
                let sub = f.content as usize;
                sub < stores.types.len()
                    && matches!(&stores.types[sub].parts,
                        crate::database::Parts::Struct(sf)
                            if !sf.is_empty() && sf.iter().all(|x| whole(m, x)))
            })
    };
    let all = fields.iter().all(covered);
    // `LOFT_TRACE_COMPLETE_WRITE=1`: a group that leaves a field to the prefill names it, and
    // the statement its scan stopped at.
    if !all && std::env::var("LOFT_TRACE_COMPLETE_WRITE").is_ok_and(|v| v != "0") {
        let missing: Vec<&str> = fields
            .iter()
            .filter(|f| !covered(f))
            .map(|f| f.name.as_str())
            .collect();
        let mut at_stmt = stop.map_or_else(|| "the block's end".to_string(), |v| format!("{v:?}"));
        at_stmt.truncate(300);
        eprintln!(
            "complete-write: type {} leaves {missing:?} to the prefill; stopped at {at_stmt}",
            stores.types[tp as usize].name
        );
    }
    all
}

/// Does a whole-record copy (`OpCopyRecord(src, target, n)`) write every field of `tp`?  It
/// does for an element that owns no heap; a heap-owning one only when the copy is flagged
/// FRESH for this very type (the reason is at the whole-record arm of [`group_covers_type`]).
fn whole_copy_covers(args: &[Value], tp: u16, stores: &Stores) -> bool {
    let fresh_same_type = matches!(args.get(2).map(Value::unspan),
        Some(Value::Int(n)) if u16::try_from(*n).is_ok_and(|n|
            n & crate::keys::COPY_FRESH_DEST != 0
                && n & crate::keys::COPY_TP_MASK == tp));
    fresh_same_type || !stores.owns_heap(tp)
}

/// Is the INLINE record `tp` at byte `base` written whole by `w`'s flat writes — each of its
/// fields written at `base + position` as wide as the field, or itself an inline record whose
/// fields are?  The IR's value records spell a nested record's fields at their flat offsets
/// (`OpSetFloat(e, 8, …)` for `pos.y`), which no top-level field position names.
fn leaves_written(stores: &Stores, w: &HashMap<u16, u16>, base: u16, tp: u16) -> bool {
    let Some(crate::database::Parts::Struct(fields)) =
        stores.types.get(tp as usize).map(|t| &t.parts)
    else {
        return false;
    };
    !fields.is_empty()
        && fields.iter().all(|f| {
            let at = base.saturating_add(f.position);
            w.get(&at).is_some_and(|n| *n >= stores.size(f.content))
                || leaves_written(stores, w, at, f.content)
        })
}

/// `@FR-R-CompleteWrite`'s field arm for a `vr_copy` (`group_covers_type`): the field offset
/// when the absent arm's copy (`cargs`, into `OpGetField(target, off)` as `f` spells it) is a
/// fresh copy of the field's own type — flagged, or one the literal builds (`fresh`), and
/// flagged where the type owns heap, as for a bare field copy — and the present arm's every
/// statement sets a member of that same field, together writing every member as wide as it
/// is.  `None` for any other shape: the scan stops there and the prefill stays.
#[expect(
    clippy::too_many_arguments,
    reason = "the scan's own state, passed down rather than rebuilt"
)]
fn vr_field_copy_covers(
    present: &[Value],
    cargs: &[Value],
    f: &[Value],
    target: u16,
    fields: &[crate::database::Field],
    data: &Data,
    stores: &Stores,
    fresh: &HashMap<usize, u16>,
) -> Option<u16> {
    let off = u16::try_from(match f.get(1).map(Value::unspan) {
        Some(Value::Int(o)) => *o,
        _ => return None,
    })
    .ok()?;
    let n = u16::try_from(match cargs.get(2).map(Value::unspan) {
        Some(Value::Int(n)) => *n,
        _ => return None,
    })
    .ok()?;
    let sub = n & crate::keys::COPY_TP_MASK;
    let flagged = n & crate::keys::COPY_FRESH_DEST != 0;
    let field = fields.iter().find(|fd| fd.position == off)?;
    if field.content != sub
        || (!flagged && !fresh.contains_key(&(cargs.as_ptr() as usize)))
        || (stores.owns_heap(sub) && !flagged)
    {
        return None;
    }
    let mut members: HashMap<u16, u16> = HashMap::new();
    for stmt in present {
        if matches!(stmt.unspan(), Value::Line(_)) {
            continue;
        }
        let Value::Call(d, args) = stmt.unspan() else {
            return None;
        };
        let name = data.def(*d).name();
        let sf = args
            .first()
            .and_then(|a| call_named(a, data, "OpGetField"))?;
        if !name.starts_with("OpSet")
            || !matches!(sf.first().map(Value::unspan), Some(Value::Var(w)) if *w == target)
            || !matches!(sf.get(1).map(Value::unspan), Some(Value::Int(o)) if i64::from(*o) == i64::from(off))
        {
            return None;
        }
        let Some(Value::Int(m)) = args.get(1).map(Value::unspan) else {
            return None;
        };
        note_write(&mut members, u16::try_from(*m).ok()?, set_width(name));
    }
    let crate::database::Parts::Struct(sub_fields) = &stores.types.get(sub as usize)?.parts else {
        return None;
    };
    (!sub_fields.is_empty()
        && sub_fields.iter().all(|x| {
            members
                .get(&x.position)
                .is_some_and(|w| *w >= stores.size(x.content))
        }))
    .then_some(off)
}

/// Record a write of `width` bytes at `pos`, keeping the widest write seen there.
fn note_write(w: &mut HashMap<u16, u16>, pos: u16, width: u16) {
    let at = w.entry(pos).or_default();
    *at = (*at).max(width);
}

/// `@FR-R-CompleteWrite` — the bytes a field write `OpSet*(rec, pos, …)` stores at `pos`, as
/// each operator's `#rust` template in `default/01_code.loft` writes them.  An operator this
/// does not size answers 0: it covers no field, so the group keeps the prefill — a missing
/// row costs the elision, never correctness.
fn set_width(name: &str) -> u16 {
    match name {
        "OpSetBoolean" | "OpSetByte" | "OpSetByteNullable" | "OpSetEnum" => 1,
        "OpSetShort" | "OpSetShortRaw" => 2,
        "OpSetInt4" | "OpSetInt4Raw" | "OpSetSingle" | "OpSetCharacter" | "OpSetText"
        | "OpSetTextReplace" | "OpSetRef" => 4,
        "OpSetInt" | "OpSetFloat" => 8,
        "OpSetDbRef" => 12,
        _ => 0,
    }
}

/// `@FR-R-CompleteWrite`'s struct-enum condition: the fields of every variant of a struct-enum,
/// one per position — the positions a covering
/// group must write — or `None` where two variants put fields of different widths at one
/// position (a write of the narrower would leave bytes of the wider to the prefill).
fn variant_union(
    stores: &Stores,
    variants: &[(u16, String)],
) -> Option<Vec<crate::database::Field>> {
    let mut out: Vec<crate::database::Field> = Vec::new();
    for (vt, _) in variants {
        let Some(crate::database::Parts::EnumValue(_, fields)) =
            stores.types.get(*vt as usize).map(|t| &t.parts)
        else {
            continue;
        };
        for f in fields {
            match out.iter().find(|u| u.position == f.position) {
                Some(u) if stores.size(u.content) != stores.size(f.content) => return None,
                Some(_) => {}
                None => out.push(f.clone()),
            }
        }
    }
    Some(out)
}
