// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)
//! `@FR-R-Rebind` — `x = f(x, …)` hands the callee x's OWN record as its return buffer.
//!
//! The immutable-update idiom, `doc = delete_range(doc, a, b)`: the callee reads its
//! by-value parameter, builds `Doc { buf: d.buf, pieces: np }` and the caller copies that
//! record over the local it came from — the buffer copied whole, twice, for a piece list
//! that changed.  With the local's own record handed in as the hidden `__retbuf`, the
//! parameter and the buffer are ONE record: the callee's reads land where they always did,
//! its exit literal writes the fields in place — a field whose value views that same field
//! (`buf: d.buf`) is `@FR-H-CopySelf` and costs nothing, a field built in a store of its
//! own is copied in after the old field's owned heap is released (`@FR-H-ClearRelease`) —
//! and an exit `return d` answers the buffer itself.  The call site keeps its `Set`: the
//! result IS x's record, and the bind's own identity test (`FreeRefIfDistinct` of the old
//! store against the new one) already frees nothing when the two are one.
//!
//! ONE IR site changes: the hidden buffer argument of the call, the caller's `__ref_N`,
//! becomes `x`.  The buffer variable stays null for the rest of the frame and its exit free
//! is a no-op; the callee's guarded mint sees a record offered and mints nothing.
//!
//! The admission is `(R-Rebind)`'s decline list read off the IR, and every doubt DECLINES —
//! a wrong admission is silent-wrong, a wrong decline is the copy the program already
//! pays.  The caller's half: x is a plain owned dense record local (never a parameter, a
//! compiler temp, a view, a witnessed or view-elided local, nor a `τ?`), x is exactly one
//! by-value argument of the call and no other argument reaches its store, and the callee
//! is a loft-bodied function that is not this one.  The callee's half is read off ITS
//! lowered IR (`Parser::rebind_safe_literal`):
//! every exit answers the parameter that receives x or is a literal built into the
//! unpromoted `__retbuf` whose writes consult the parameter only through the staged temps
//! that precede them or the self-view replace of the same vector field, and no vector
//! field keeps a zeroing default.  An update of that parameter, `S { f: e, ..p }`, is such a
//! literal: its base copy, ahead of every write, is a record copied onto itself here.  A
//! branch exit is judged arm by arm.  A chain exit `g(…, a, …, buffer)` answers what `g`
//! writes into the buffer: admitted where `g` is safe with its parameter as its buffer and
//! `a` is the parameter or an inner call the composition clause handed the same buffer
//! (`compose`, which also runs at every call of such a function: the inner call fills the
//! buffer and the outer one updates it in place).  A text or reference field read off the
//! parameter, a vector read at another of its fields and a promoted buffer each decline.
//! A nullable local is handed too where the parameter receiving it is nullable: on its null
//! path the buffer is null and the callee mints.  A call whose result an out-of-line child
//! field of the buffer takes is handed that child as its buffer (`hand_children`, at every
//! call), so at a rebind a persistent insert's recursion writes the parameter's path in
//! place; `Cx::handed_ok` asks the call to be safe for the child it then rebinds.
//!
//! `LOFT_NO_REBIND_PLACE=1` keeps every copy (the switch, read by the parser too);
//! `LOFT_TRACE_REBIND=1` names each admission and each decline.

use std::collections::HashSet;

use crate::data::{Block, Data, DefType, Type, Value};
use crate::database::Stores;
use crate::variables::Function;
use crate::variables::VarName;

/// Rewrite every admitted rebind of function `d_nr`; a no-op under the switch.
pub fn rewrite(data: &mut Data, database: &Stores, d_nr: u32) {
    if !crate::keys::rebind_place_enabled() || data.def_type(d_nr) != DefType::Function {
        return;
    }
    compose(data, database, d_nr);
    hand_children(data, database, d_nr);
    // Both facts below are read off the body BEFORE it is taken out for the rewrite: the
    // oracle's definitions (asked on an empty body it answers its fail-open default), and
    // which locals a binding makes a view of a place.
    let defs = crate::use_analysis::function_defs(data, d_nr);
    let projected = projected_locals(data, d_nr);
    // Numbered only where a call rebinds a local it is handed — the one question it answers;
    // a body of loop counters (`i = OpAddInt(i, 1)`) is not worth an allocation per function.
    let mut order = Order::default();
    if has_candidate(data, data.body(d_nr).code()) {
        number(data.body(d_nr).code(), &mut 0, &mut order);
    }
    let facts = Facts {
        database,
        defs: &defs,
        projected: &projected,
        order: &order,
    };
    let mut code = std::mem::replace(&mut data.bodies[d_nr as usize].code, Value::Null);
    visit(&mut code, data, d_nr, &facts, &mut 0);
    data.bodies[d_nr as usize].code = code;
}

/// What the rewrite reads off the whole body before it walks it.
struct Facts<'a> {
    database: &'a Stores,
    defs: &'a crate::use_analysis::Defs,
    projected: &'a HashSet<u16>,
    order: &'a Order,
}

/// The body numbered in pre-order — the order [`visit`] walks it — with every variable read
/// and the span of every loop, so "is this view read after the call?" is a lookup.
#[derive(Default)]
struct Order {
    reads: Vec<(usize, u16)>,
    loops: Vec<(usize, usize)>,
    /// `@FR-I-Replace` — the node range of each statement a `walk replace` block stands
    /// before, with the walk views its switch re-points onto the walk's copy: inside that
    /// statement each of them names the copy, on every path (the guard skips the switch only
    /// where an earlier pass made it).
    switched: Vec<(usize, usize, Vec<u16>)>,
}

/// Does `code` hold an `x = f(…, x, …)` with `f` a loft-bodied function, here or in the file its
/// header was written from ([`admit_callee`] admits both)?
fn has_candidate(data: &Data, code: &Value) -> bool {
    code.any_node(&mut |n| {
        let Value::Set(x, val) = n else {
            return false;
        };
        let Value::Call(f, args) = val.unspan() else {
            return false;
        };
        (*f as usize) < data.definitions.len()
            && data.def(*f).rust().is_empty()
            && (*data.body(*f).code() != Value::Null || placed_with_answer(data, *f))
            && args
                .iter()
                .any(|a| matches!(a.unspan(), Value::Var(v) if v == x))
    })
}

fn number(v: &Value, pos: &mut usize, order: &mut Order) {
    let here = *pos;
    *pos += 1;
    if let Value::Var(x) = v {
        order.reads.push((here, *x));
    }
    // A `Value::Span` is a node of its own here, numbered before the node it wraps, as
    // `visit` meets it; so the statement lists are read off the node itself, not its unspan.
    let stmts = match v {
        Value::Block(b) | Value::Loop(b) => Some(&b.operators),
        Value::Insert(ops) => Some(ops),
        _ => None,
    };
    if let Some(stmts) = stmts {
        // The same pre-order `for_each_child` gives, one statement at a time.
        let mut switched: Option<Vec<u16>> = None;
        for stmt in stmts {
            let start = *pos;
            number(stmt, pos, order);
            if let Some(views) = switched.take() {
                order.switched.push((start, *pos, views));
            }
            switched = walk_switch_views(stmt);
        }
    } else {
        v.for_each_child(&mut |c| number(c, pos, order));
    }
    if matches!(v, Value::Loop(_)) {
        order.loops.push((here, *pos));
    }
}

/// The views a `walk replace` block's switch re-points onto the walk's copy (`view = copy`).
fn walk_switch_views(stmt: &Value) -> Option<Vec<u16>> {
    let Value::Block(b) = stmt.unspan() else {
        return None;
    };
    if b.name != "walk replace" {
        return None;
    }
    let mut views = Vec::new();
    stmt.any_node(&mut |n| {
        if let Value::Block(sw) = n.unspan()
            && sw.name == "walk switch"
        {
            for op in &sw.operators {
                if let Value::Set(view, cp) = op.unspan()
                    && matches!(cp.unspan(), Value::Var(_))
                {
                    views.push(*view);
                }
            }
        }
        false
    });
    (!views.is_empty()).then_some(views)
}

impl Order {
    /// Is one of `views` read after the node at `site`, or anywhere in a loop around it — where
    /// the next iteration reads what this one's call left behind?
    /// The walk views re-pointed onto their copy before the statement holding `site`.
    fn switched_at(&self, site: usize) -> HashSet<u16> {
        self.switched
            .iter()
            .filter(|(s, e, _)| *s <= site && site < *e)
            .flat_map(|(_, _, v)| v.iter().copied())
            .collect()
    }

    /// Is one of `views` read after the node at `site`, in the order the body is written?
    fn read_after(&self, site: usize, views: &HashSet<u16>) -> bool {
        self.reads
            .iter()
            .any(|&(p, w)| views.contains(&w) && p > site)
    }

    fn read_across(&self, site: usize, views: &HashSet<u16>) -> bool {
        self.reads.iter().any(|&(p, w)| {
            views.contains(&w)
                && (p > site
                    || self
                        .loops
                        .iter()
                        .any(|&(s, e)| s < site && site < e && s < p && p < e))
        })
    }
}

/// The locals one of whose bindings is a PROJECTION — `v[i]`, `o.f`, `t.0` — and so a
/// view of that place, whatever the other bindings did.
fn projected_locals(data: &Data, d_nr: u32) -> HashSet<u16> {
    let mut out = HashSet::new();
    data.body(d_nr).code().walk(&mut |n| {
        if let Value::Set(v, rhs) = n {
            let rhs = match rhs.unspan() {
                Value::Insert(steps) => steps.last().map(Value::unspan),
                other => Some(other),
            };
            match rhs {
                Some(Value::TupleGet(..)) => {
                    out.insert(*v);
                }
                Some(Value::Call(d, _))
                    if (*d as usize) < data.definitions.len()
                        && crate::use_analysis::is_projection_op(data, *d) =>
                {
                    out.insert(*v);
                }
                _ => {}
            }
        }
    });
    out
}

/// The answers of [`admit`] that say the statement is not this rule's pattern at all: they
/// are traced and not counted as refusals.
const NOT_THE_PATTERN: [&str; 4] = [
    NOT_A_RECORD,
    NOT_A_FUNCTION,
    NO_LOFT_BODY,
    NO_BUFFER_ARGUMENT,
];
const NOT_A_RECORD: &str = "the local is not a dense record";
const NOT_A_FUNCTION: &str = "the callee is not a function";
const NO_LOFT_BODY: &str = "the callee has no loft body";
const NO_BUFFER_ARGUMENT: &str = "the call carries no buffer argument";

fn visit(v: &mut Value, data: &Data, d_nr: u32, facts: &Facts, pos: &mut usize) {
    let here = *pos;
    *pos += 1;
    if let Value::Set(x, val) = v {
        let x = *x;
        if let Value::Call(f, args) = val.unspan_mut() {
            let f = *f;
            let candidate = args
                .iter()
                .any(|a| matches!(a.unspan(), Value::Var(v) if *v == x));
            match admit(data, d_nr, here, x, f, args, facts) {
                Ok(b) => {
                    crate::rewrite_census::fired("R-Rebind", 1);
                    if crate::keys::trace_rebind() {
                        eprintln!(
                            "[rebind] fn={} x={} callee={} ADMITTED: the local's record is the buffer",
                            data.def(d_nr).name(),
                            data.body(d_nr).variables().name(x),
                            data.def(f).name()
                        );
                    }
                    args[b] = Value::Var(x);
                }
                Err(reason) => {
                    // Only `x = f(.., x, ..)` over a record local and a loft callee that
                    // answers through a buffer is the rule's pattern: another bind, and a
                    // call of an operator or a native, is no refusal.
                    if candidate
                        && !NOT_THE_PATTERN.contains(&reason)
                        && crate::rewrite_census::declines_wanted()
                    {
                        let def = data.def(d_nr);
                        let def_body = data.body(d_nr);
                        let site = format!("{}:{}", def.name(), def_body.variables().name(x));
                        crate::rewrite_census::declined("R-Rebind", &site, reason);
                    }
                    if candidate && crate::keys::trace_rebind() {
                        eprintln!(
                            "[rebind] fn={} x={} callee={} DECLINED: {reason}",
                            data.def(d_nr).name(),
                            data.body(d_nr).variables().name(x),
                            data.def(f).name()
                        );
                    }
                }
            }
        }
    }
    v.for_each_child_mut(&mut |c| visit(c, data, d_nr, facts, pos));
}

/// The caller's half of the admission; `Ok` carries the hidden buffer's argument index.
fn admit(
    data: &Data,
    d_nr: u32,
    site: usize,
    local: u16,
    callee_nr: u32,
    args: &[Value],
    facts: &Facts,
) -> Result<usize, &'static str> {
    let buf_idx = admit_callee(data, d_nr, callee_nr, args)?;
    let callee = data.def(callee_nr);
    let func: &Function = data.body(d_nr).variables();
    // The frame's OWN return buffer, promoted onto a named local (`fn build() -> Doc { d =
    // empty(); for … { d = step(d, …) }; d }`): the record the caller handed in to be filled,
    // which this frame writes as it writes a local of its own — so it is the one argument
    // that may stand as x.  Every other parameter is somebody else's.
    let own_buffer = func.is_argument(local)
        && crate::keys::rebind_own_buffer_enabled()
        && data
            .def(d_nr)
            .hidden_return_buffer_attr()
            .is_some_and(|i| func.var(data.def(d_nr).attributes()[i].var_name()) == local);
    if (func.is_argument(local) && !own_buffer) || func.is_compiler_generated(local) {
        return Err("the local is a parameter or a compiler temp");
    }
    let Type::Reference(td, _) = func.tp(local).base() else {
        return Err(NOT_A_RECORD);
    };
    let td = *td;
    // `@FR-O-Owner` — the local must OWN the store the callee is about to write.  A plain
    // local bound by a whole-value bind owns what it was handed whatever the value's own
    // verdict was: a minted store is adopted, a BORROWED result — `do_d = delete_range(d,
    // 0, 0)`, a callee that may answer its argument — is copied at the bind (`@FR-B-Copy`,
    // the interpreter's `CopyRefOrNull`, native's `OpCopyRecord`), and a JOIN adopts or
    // copies per execution (`OpBindOrCopy`).  So the oracle's VERDICT on the value is not
    // the question (it joins `Owned` with `Borrowed` to `Unknown` for exactly this shape);
    // its EVIDENCE is read, to rule out a local with no derived binding — the fail-open
    // default, a parameter, a delivery buffer — and the bindings themselves are read: one
    // whose right-hand side is a PROJECTION (`v[i]`, `o.f`, `t.0`) makes the local a view
    // of that place, and a bind that did not copy is `is_view_elided` below.
    let (own, evidence) =
        crate::use_analysis::ownership_evidence_with(data, d_nr, local, facts.defs);
    if crate::keys::trace_rebind() {
        eprintln!(
            "[rebind]   oracle for {}: {own:?} by {evidence:?}",
            func.name(local)
        );
    }
    // The oracle answers its parameter default for the buffer; what the frame owns there is
    // settled above, and its bindings are read below like any local's.
    if !own_buffer
        && !matches!(
            evidence,
            crate::use_analysis::OwnEvidence::Derived | crate::use_analysis::OwnEvidence::Minted
        )
    {
        return Err("the local has no derived binding");
    }
    if facts.projected.contains(&local) {
        return Err("a binding of the local views a place");
    }
    // @FR-O-Proxy asks copy — chooses alias-vs-copy (hand the local's own record in, or
    // keep the copy); authorises no free.  A dep on another place is a view whatever the
    // oracle joined for the binding.
    if !func.tp(local).depend().is_empty() {
        return Err("the local views another place");
    }
    if func.is_view_elided(local) {
        return Err("the local's bind was elided to a view");
    }
    if func.var(VarName::made(&format!("__own_{}", func.name(local)))) != u16::MAX {
        return Err("the local carries an owner witness");
    }
    if callee.attributes()[buf_idx].typedef.base().heap_def_nr() != Some(td) {
        return Err("the buffer's record type is not the local's");
    }
    // The own buffer shares no store with a sibling parameter — every road that hands a
    // buffer in refuses one that does (a fresh `__ref_N`; `@FR-R-Rebind`'s and `@FR-R-Place`'s
    // argument conditions) — so its viewers are the locals that view IT, never the
    // parameters `store_viewers` must assume of an argument in general.
    let viewers = if own_buffer {
        own_buffer_viewers(func, local)
    } else {
        func.store_viewers_now(local)
    };
    let mut param_idx: Option<usize> = None;
    for (i, arg) in args.iter().enumerate() {
        if i == buf_idx {
            continue;
        }
        if matches!(arg.unspan(), Value::Var(v) if *v == local) {
            if param_idx.is_some() {
                return Err("the local is handed in twice");
            }
            param_idx = Some(i);
            continue;
        }
        if arg.reads_var(local) || viewers.iter().any(|&w| arg.reads_var(w)) {
            return Err("another argument reaches the local's store");
        }
    }
    let param_idx = param_idx.ok_or("the local is not an argument of the call")?;
    // `@FR-B-Disturb` — "no view of x is live across the call": the CALL is now where x's
    // store changes, so a view of it read after the call — a loop variable over one of its
    // fields, read after the body rebinds x — would read the record the callee rewrote in
    // place.  The call's own arguments are asked above; this asks every other reader.
    //
    // `@FR-I-Replace` — a walk view the `walk replace` before this statement re-pointed
    // names the walk's copy here and from here on: no view of the local.  A compiler temp
    // that reaches the local only through such a view (the walk's element, bound from the
    // view at the head of each pass) is read across the call only where it is read later
    // in this pass; the next pass binds it again, from the copy, before reading it.  A user
    // local keeps the whole question: it may hold an element from before the switch.
    let switched = facts.order.switched_at(site);
    let (viewers, later) = if switched.is_empty() {
        (viewers, HashSet::new())
    } else {
        let (through_switch, viewers): (HashSet<u16>, HashSet<u16>) =
            viewers.into_iter().partition(|&w| {
                switched.contains(&w)
                    || (func.is_compiler_generated(w)
                        && !reaches_avoiding(func, w, local, &switched))
            });
        let later: HashSet<u16> = through_switch
            .into_iter()
            .filter(|w| !switched.contains(w))
            .collect();
        (viewers, later)
    };
    if facts.order.read_across(site, &viewers) || facts.order.read_after(site, &later) {
        return Err("a view of the local is read across the call");
    }
    let attr = &callee.attributes()[param_idx];
    if attr.hidden || matches!(attr.typedef.base(), Type::RefVar(_)) {
        return Err("the parameter receiving the local is not by value");
    }
    if attr.typedef.base().heap_def_nr() != Some(td) {
        return Err("the parameter's record type is not the local's");
    }
    // A NULLABILITY question, spelled (`@FR-N-Shape`): a nullable local holds no record on
    // its null path, so there it hands the callee a null buffer, which every literal exit
    // mints (`callee_safe`) and the local adopts, as it adopted the minted work-ref before.
    // The parameter receiving it must be nullable too, so the callee meets the null it
    // would have met.
    if func.tp(local).peel_optional().1 && !attr.typedef.peel_optional().1 {
        return Err("the local is nullable and the parameter is not");
    }
    callee_safe(data, facts.database, callee_nr, Some(param_idx), td, 0)?;
    Ok(buf_idx)
}

/// The callee's half of `admit`: a loft function with a hidden return buffer that this call
/// fills from the caller's own work-ref.  `Ok` carries the buffer's argument index.
fn admit_callee(
    data: &Data,
    d_nr: u32,
    callee_nr: u32,
    args: &[Value],
) -> Result<usize, &'static str> {
    if callee_nr == d_nr {
        return Err("a recursive call");
    }
    if data.def_type(callee_nr) != DefType::Function {
        return Err(NOT_A_FUNCTION);
    }
    let callee = data.def(callee_nr);
    let callee_body = data.body(callee_nr);
    // A callee placed from its header: its answer there says its body passed these tests.
    let placed = matches!(
        crate::scopes::placed_fact(data, callee_nr, crate::scopes::FACT_REBIND_SAFE),
        Some(Some(_))
    );
    if !placed
        && (*callee_body.code() == Value::Null
            || !callee.rust().is_empty()
            || !callee.native().is_empty())
    {
        return Err(NO_LOFT_BODY);
    }
    if callee.name().contains("__lambda") {
        return Err("the callee is a lambda");
    }
    let buf_idx = callee
        .hidden_return_buffer_attr()
        .ok_or("the callee has no hidden return buffer")?;
    if !placed && buffer_var(data, callee_nr).is_none() {
        return Err("the callee's buffer was promoted onto a local");
    }
    if args.len() <= buf_idx {
        return Err(NO_BUFFER_ARGUMENT);
    }
    let func: &Function = data.body(d_nr).variables();
    let Value::Var(buf) = args[buf_idx].unspan() else {
        return Err("the buffer argument is not the caller's work-ref");
    };
    if !func.is_compiler_generated(*buf) || !func.label(*buf).starts_with("__ref_") {
        return Err("the buffer argument is not the caller's work-ref");
    }
    Ok(buf_idx)
}

/// The locals whose deps close over `buffer`, through any number of views.
/// Does `w` view `local` — or a place `local` views — by a chain of deps that passes
/// through none of `avoid`?
fn reaches_avoiding(func: &Function, w: u16, local: u16, avoid: &HashSet<u16>) -> bool {
    let mut targets: HashSet<u16> = HashSet::new();
    let mut stack = vec![local];
    while let Some(v) = stack.pop() {
        if targets.insert(v) {
            stack.extend(
                func.tp(v)
                    .depend()
                    .into_iter()
                    .filter(|&d| d < func.count()),
            );
        }
    }
    let mut seen: HashSet<u16> = HashSet::new();
    let mut stack = vec![w];
    while let Some(v) = stack.pop() {
        for d in func.tp(v).depend() {
            if avoid.contains(&d) || d >= func.count() || !seen.insert(d) {
                continue;
            }
            if targets.contains(&d) {
                return true;
            }
            stack.push(d);
        }
    }
    false
}

fn own_buffer_viewers(func: &Function, buffer: u16) -> HashSet<u16> {
    (0..func.count())
        .filter(|&w| w != buffer)
        .filter(|&w| {
            let mut seen: HashSet<u16> = HashSet::new();
            let mut stack = vec![w];
            while let Some(v) = stack.pop() {
                for d in func.tp(v).depend() {
                    if d == buffer {
                        return true;
                    }
                    if d < func.count() && seen.insert(d) {
                        stack.push(d);
                    }
                }
            }
            false
        })
        .collect()
}

/// The variable that receives `f`'s parameter `k`: a record of type `td` handed by value.
fn param_var(data: &Data, f: u32, k: usize, td: u32) -> Result<u16, &'static str> {
    let callee = data.def(f);
    let callee_body = data.body(f);
    let vars = callee_body.variables();
    let attr = &callee.attributes()[k];
    if attr.hidden
        || matches!(attr.typedef.base(), Type::RefVar(_))
        || attr.typedef.base().heap_def_nr() != Some(td)
    {
        return Err("the parameter receiving the local is not by value");
    }
    // `@FR-F-ParamValue` — while the copy stands the name names the parameter's shadow.
    let p = match vars.var(attr.var_name()) {
        v if v != u16::MAX && vars.promoted_from(v) != u16::MAX => vars.promoted_from(v),
        v => v,
    };
    if p == u16::MAX || !vars.is_argument(p) {
        return Err("the callee's parameter has no variable");
    }
    Ok(p)
}

/// The callee's half: every exit answers parameter `k` or a literal built into `__retbuf`
/// that is safe when the two are one record.
fn callee_safe(
    data: &Data,
    database: &Stores,
    f: u32,
    k: Option<usize>,
    td: u32,
    depth: u8,
) -> Result<(), &'static str> {
    if depth > MAX_CHAIN_DEPTH {
        return Err("a chain of callees deeper than this pass reads");
    }
    let callee = data.def(f);
    let callee_body = data.body(f);
    // A callee placed from its header answers what its body answered where it was read.
    if let Some(answer) = crate::scopes::placed_fact(data, f, crate::scopes::FACT_REBIND_SAFE) {
        return placed_safe(data, answer, f, k, td, depth);
    }
    if *callee_body.code() == Value::Null || !callee.rust().is_empty() || !callee.native().is_empty() {
        return Err(NO_LOFT_BODY);
    }
    let vars = callee_body.variables();
    let Some(buf_var) = buffer_var(data, f) else {
        return Err("the callee's buffer is not its `__retbuf` argument");
    };
    if vars.tp(buf_var).base().heap_def_nr() != Some(td) {
        return Err("the buffer's record type is not the local's");
    }
    // No parameter: the question is whether every exit answers the buffer (`compose`).
    let p_var = match k {
        Some(k) => param_var(data, f, k, td)?,
        None => u16::MAX,
    };
    let struct_tp = data.def(td).known_type();
    let vec_offs: HashSet<i32> = (0..data.attributes(td))
        .filter(|&aid| matches!(data.attr_type(td, aid).base(), Type::Vector(_, _)))
        .map(|aid| i32::from(database.position(struct_tp, &data.attr_name(td, aid))))
        .collect();
    let viewers = if p_var == u16::MAX {
        HashSet::new()
    } else {
        vars.param_record_readers(p_var)
    };
    let Value::Block(body) = callee_body.code().unspan() else {
        return Err("the callee's body is not a block");
    };
    if let Some((at, q)) = param_copy(data, f, buf_var) {
        param_copy_ok(vars, body, buf_var, p_var, at, q)?;
    }
    let cx = Cx {
        data,
        database,
        f,
        td,
        depth,
        vars,
        body,
        buf_var,
        p_var,
        slot: k,
        viewers,
        vec_offs,
        get_field: data.def_nr("OpGetField"),
    };
    // Every `return`, wherever it stands.
    let mut err: Option<&'static str> = None;
    callee_body.code().walk(&mut |n| {
        if err.is_none()
            && let Value::Return(inner) = n
            && let Err(r) = cx.exit_ok(inner)
        {
            err = Some(r);
        }
    });
    if let Some(r) = err {
        return Err(r);
    }
    // The bare tail, where the body's last statement is not a `return`.
    match body.operators.last() {
        None => return Err("the callee's body is empty"),
        Some(last) if !matches!(last.unspan(), Value::Return(_)) => cx.exit_ok(last)?,
        Some(_) => {}
    }
    // Every literal that yields the buffer, whichever spelling its exit took.
    let mut err: Option<&'static str> = None;
    callee_body.code().walk(&mut |n| {
        if err.is_none()
            && let Value::Block(bl) = n
            && bl.name == "Object"
            && cx.yields_buffer(bl)
            && let Err(r) = cx.object_ok(bl)
        {
            err = Some(r);
        }
    });
    if let Some(r) = err {
        return Err(r);
    }
    if p_var != u16::MAX {
        cx.whole_writes_ok(callee_body.code())?;
    }
    Ok(())
}

/// [`callee_safe`] for a callee whose body is in another file's unit: the answer its header
/// carries ([`rebind_safe_fact`]).  A token `<k>:<n>` says the call is safe for parameter `k`
/// (`-`: no parameter) asked up to `n` callees deep.
fn placed_safe(
    data: &Data,
    answer: Option<&str>,
    f: u32,
    k: Option<usize>,
    td: u32,
    depth: u8,
) -> Result<(), &'static str> {
    let callee = data.def(f);
    let buf = callee.hidden_return_buffer_attr().ok_or(NO_LOFT_BODY)?;
    if callee.attributes()[buf].typedef.base().heap_def_nr() != Some(td) {
        return Err("the buffer's record type is not the local's");
    }
    let key = k.map_or_else(|| "-".to_string(), |k| k.to_string());
    let slack = answer
        .into_iter()
        .flat_map(|t| t.split(' '))
        .find_map(|tok| {
            let (p, n) = tok.split_once(':')?;
            (p == key).then(|| n.parse::<u8>().ok())?
        });
    match slack {
        Some(n) if depth <= n => Ok(()),
        Some(_) => Err("a chain of callees deeper than this pass reads"),
        None => Err(NO_LOFT_BODY),
    }
}

/// `scopes::FACT_REBIND_SAFE` of `f`: for no parameter and for each by-value parameter of the
/// buffer's record type, how deep in a chain of callees [`callee_safe`] still answers yes.
pub(crate) fn rebind_safe_fact(data: &Data, database: &Stores, f: u32) -> Option<String> {
    let callee = data.def(f);
    let callee_body = data.body(f);
    if *callee_body.code() == Value::Null || !callee.rust().is_empty() || !callee.native().is_empty() {
        return None;
    }
    callee.hidden_return_buffer_attr()?;
    let td = callee_body.variables()
        .tp(buffer_var(data, f)?)
        .base()
        .heap_def_nr()?;
    let keys = std::iter::once(None).chain((0..callee.attributes().len()).map(Some));
    let toks: Vec<String> = keys
        .filter_map(|k| {
            let n = (0..=MAX_CHAIN_DEPTH)
                .rev()
                .find(|&d| callee_safe(data, database, f, k, td, d).is_ok())?;
            Some(format!(
                "{}:{n}",
                k.map_or_else(|| "-".to_string(), |k| k.to_string())
            ))
        })
        .collect();
    (!toks.is_empty()).then(|| toks.join(" "))
}

/// The bind form's own half of `callee_safe`: a buffer whose one bind copies parameter `q`
/// into it (`param_copy`, at statement `at`) is the parameter's record at a rebind site, so
/// the copy must be of the parameter that receives the local, nothing before it may name the
/// buffer (its entry alias aside), and nothing after it may read the parameter or a view of
/// it: such a read would see the writes the body makes to the buffer.
fn param_copy_ok(
    vars: &Function,
    body: &Block,
    buf: u16,
    p: u16,
    at: usize,
    q: u16,
) -> Result<(), &'static str> {
    if p == u16::MAX || q != p {
        return Err("the buffer's bind copies another parameter than the one receiving the local");
    }
    let alias = |s: &Value| {
        matches!(s.unspan(), Value::Set(w, val) if vars.is_compiler_generated(*w)
            && matches!(val.unspan(), Value::Call(_, a)
                if matches!(a.first().map(Value::unspan), Some(Value::Var(b)) if *b == buf)))
    };
    if body.operators[..at - 1]
        .iter()
        .any(|s| s.reads_var(buf) && !alias(s))
    {
        return Err("the buffer is named before its bind copies the parameter into it");
    }
    let mut read_after = false;
    for s in &body.operators[at + 1..] {
        s.walk(&mut |n| {
            if let Some(w) = n.var_named_here()
                && (w == p || (w < vars.count() && views_var(vars, w, p)))
            {
                read_after = true;
            }
        });
    }
    if read_after {
        return Err("the parameter is read after its copy into the buffer");
    }
    Ok(())
}

/// How many chain callees deep `callee_safe` follows before it declines.
const MAX_CHAIN_DEPTH: u8 = 4;

/// The variable of `f`'s hidden return buffer, while it is a buffer the caller handed in:
/// the unpromoted `__retbuf`, or the `__ref_N` a chain exit renamed it to.  `None` for a
/// buffer promoted onto a named local or an inline container (`__ref_p2_N`), whose writes
/// are not exits.
fn buffer_var(data: &Data, f: u32) -> Option<u16> {
    let def = data.def(f);
    let def_body = data.body(f);
    let attr = &def.attributes()[def.hidden_return_buffer_attr()?];
    let name = attr.label();
    if !name.starts_with("__") {
        // A named local the buffer was promoted onto: admitted where its one bind copies a
        // parameter into it (`param_copy`); `callee_safe` judges the rest.
        let v = def_body.variables().var(attr.var_name());
        return (v != u16::MAX
            && def_body.variables().is_argument(v)
            && param_copy(data, f, v).is_some())
        .then_some(v);
    }
    if name != "__retbuf" && (!name.starts_with("__ref_") || name.starts_with("__ref_p2_")) {
        return None;
    }
    let vars = def_body.variables();
    let v = vars.var(VarName::made(name));
    (v != u16::MAX && vars.is_argument(v) && (name == "__retbuf" || vars.is_compiler_generated(v)))
        .then_some(v)
}

/// `@FR-R-Rebind` (U4, the bind form) — where `f`'s buffer `buf` is a named local whose one bind
/// copies a parameter into it (`r = p`, built in the buffer by the parser's `param_copy_bind`):
/// the index of that copy among the body's statements and the parameter copied.  The copy
/// follows the buffer's guarded mint, so at a rebind site, where the buffer is the
/// parameter's record, neither does anything (`@FR-H-CopySelf`).
fn param_copy(data: &Data, f: u32, buf: u16) -> Option<(usize, u16)> {
    let Value::Block(body) = data.body(f).code().unspan() else {
        return None;
    };
    let ops = &body.operators;
    (1..ops.len()).find_map(|i| {
        if !is_guarded_mint(data, &ops[i - 1], buf) {
            return None;
        }
        let Value::Call(d, args) = ops[i].unspan() else {
            return None;
        };
        if data.def(*d).name() != "OpCopyRecord"
            || !matches!(args.get(1).map(Value::unspan), Some(Value::Var(b)) if *b == buf)
        {
            return None;
        }
        match args.first().map(Value::unspan) {
            Some(Value::Var(q)) => Some((i, *q)),
            _ => None,
        }
    })
}

/// `if <present> { null } else { OpDatabase(buf, …) }` (either arm order): the buffer's mint
/// where no record was handed in.
fn is_guarded_mint(data: &Data, v: &Value, buf: u16) -> bool {
    let Value::If(_, then_arm, else_arm) = v.unspan() else {
        return false;
    };
    let is_mint = |v: &Value| {
        matches!(v.unspan(), Value::Call(d, args)
            if data.def(*d).name() == "OpDatabase"
            && matches!(args.first().map(Value::unspan), Some(Value::Var(w)) if *w == buf))
    };
    (is_mint(else_arm) && matches!(then_arm.unspan(), Value::Null))
        || (is_mint(then_arm) && matches!(else_arm.unspan(), Value::Null))
}

/// Does `w` view `p`, through any number of deps?
fn views_var(func: &Function, w: u16, p: u16) -> bool {
    let mut seen: HashSet<u16> = HashSet::new();
    let mut stack = vec![w];
    while let Some(v) = stack.pop() {
        for d in func.tp(v).depend() {
            if d == p {
                return true;
            }
            if d < func.count() && seen.insert(d) {
                stack.push(d);
            }
        }
    }
    false
}

/// `f` is placed from a header that answers `FACT_REBIND_SAFE`: its body, in its own file,
/// is a loft function whose buffer is one a caller hands in (`rebind_safe_fact`).
fn placed_with_answer(data: &Data, f: u32) -> bool {
    matches!(
        crate::scopes::placed_fact(data, f, crate::scopes::FACT_REBIND_SAFE),
        Some(Some(_))
    )
}

/// The record type of the buffer `f` is handed: off its buffer variable, or for a placed
/// function off the hidden attribute its declaration carries.
fn buffer_td(data: &Data, f: u32) -> Option<u32> {
    if placed_with_answer(data, f) {
        let def = data.def(f);
        return def.attributes()[def.hidden_return_buffer_attr()?]
            .typedef
            .base()
            .heap_def_nr();
    }
    buffer_var(data, f).and_then(|b| data.body(f).variables().tp(b).base().heap_def_nr())
}

/// A loft-bodied function, not a lambda.
fn is_loft_fn(data: &Data, f: u32) -> bool {
    data.def_type(f) == DefType::Function
        && (*data.body(f).code() != Value::Null || placed_with_answer(data, f))
        && data.def(f).rust().is_empty()
        && data.def(f).native().is_empty()
        && !data.def(f).name().contains("__lambda")
}

/// The argument index of `f`'s hidden return buffer in the call `f(args)`.
fn buffer_index(data: &Data, f: u32, args: &[Value]) -> Option<usize> {
    if !is_loft_fn(data, f) {
        return None;
    }
    let b = data.def(f).hidden_return_buffer_attr()?;
    (b < args.len()).then_some(b)
}

/// The one top-level `v = g(args)` of `body`; `v`'s `null` initialisation aside, any other
/// bind of `v` answers `None`.
fn top_level_call(body: &Block, v: u16) -> Option<(u32, &[Value])> {
    let mut found = None;
    for op in &body.operators {
        if let Value::Set(x, val) = op.unspan()
            && *x == v
            && !matches!(val.unspan(), Value::Null)
        {
            if found.is_some() {
                return None;
            }
            match val.unspan() {
                Value::Call(g, args) => found = Some((*g, args.as_slice())),
                _ => return None,
            }
        }
    }
    found
}

/// `@FR-R-Rebind`'s composition clause — `g(f(…), …)` as a function's exit, lowered
/// `L = f(…, W); R = g(…, L, …, B)`, hands the inner call this frame's buffer `B` in place
/// of its own work-ref `W`: `f` fills `B` and answers it, and `g`, handed `B` as its
/// parameter and as its buffer, writes the fields in place.  One copy of the record where
/// there were two, at every call; and at a rebind site of this function, where `B` is the
/// caller's record, none (`Cx::chain_ok`).  Admitted only where
/// - `f` answers its buffer on every exit, so `L` is `B` (`callee_safe` with no parameter);
/// - `g` is safe with its parameter as its buffer where it receives `L`;
/// - nothing before the inner call names `B` but the scope pass's alias of it, so `B` holds
///   what the caller handed in, and no other argument of either call reads `B` or `L`;
/// - `W` is named nowhere else.
///
/// Every doubt declines: the inner call keeps its own work-ref and the copy.
fn compose(data: &mut Data, database: &Stores, d_nr: u32) {
    let Some(buf) = buffer_var(data, d_nr) else {
        return;
    };
    let Some(td) = data.body(d_nr).variables().tp(buf).base().heap_def_nr() else {
        return;
    };
    let Value::Block(body) = data.body(d_nr).code().unspan() else {
        return;
    };
    let site = (0..body.operators.len().saturating_sub(1)).find_map(|i| {
        match compose_at(data, database, d_nr, &body.operators, i, buf, td) {
            Ok(Some(fb)) => Some((i, fb)),
            Ok(None) => None,
            Err((outer, inner, reason)) => {
                if crate::keys::trace_rebind() {
                    eprintln!(
                        "[rebind] fn={} compose {}({}) DECLINED: {reason}",
                        data.def(d_nr).name(),
                        data.def(outer).name(),
                        data.def(inner).name()
                    );
                }
                None
            }
        }
    });
    let Some((i, fb)) = site else {
        return;
    };
    crate::rewrite_census::fired("R-Rebind", 1);
    if crate::keys::trace_rebind() {
        eprintln!(
            "[rebind] fn={} COMPOSED: the inner call fills the buffer",
            data.def(d_nr).name()
        );
    }
    if let Value::Block(body) = data.bodies[d_nr as usize].code.unspan_mut()
        && let Value::Set(_, lv) = body.operators[i].unspan_mut()
        && let Value::Call(_, fargs) = lv.unspan_mut()
    {
        fargs[fb] = Value::Var(buf);
    }
}

/// [`compose`]'s judgement of the statements `ops[i]`, `ops[i + 1]`: `Ok(Some(fb))` — the
/// inner call's buffer argument index — where they are the composition and admitted,
/// `Ok(None)` where they are not the pattern, `Err` with the two callees and the reason where
/// they are and decline.
fn compose_at(
    data: &Data,
    database: &Stores,
    d_nr: u32,
    ops: &[Value],
    i: usize,
    buf: u16,
    td: u32,
) -> Result<Option<usize>, (u32, u32, &'static str)> {
    let vars = data.body(d_nr).variables();
    let (Value::Set(inner, lv), Value::Set(_, rv)) = (ops[i].unspan(), ops[i + 1].unspan()) else {
        return Ok(None);
    };
    let (Value::Call(inner_fn, fargs), Value::Call(outer_fn, gargs)) = (lv.unspan(), rv.unspan())
    else {
        return Ok(None);
    };
    let (Some(fb), Some(gb)) = (
        buffer_index(data, *inner_fn, fargs),
        buffer_index(data, *outer_fn, gargs),
    ) else {
        return Ok(None);
    };
    let Value::Var(work) = fargs[fb].unspan() else {
        return Ok(None);
    };
    let work = *work;
    if *inner_fn == d_nr
        || *outer_fn == d_nr
        || !matches!(gargs[gb].unspan(), Value::Var(x) if *x == buf)
        || !vars.is_compiler_generated(*inner)
        || !vars.is_compiler_generated(work)
        || vars.is_argument(work)
        || !vars.label(work).starts_with("__ref_")
    {
        return Ok(None);
    }
    let slots: Vec<usize> = (0..gargs.len())
        .filter(|&j| j != gb && matches!(gargs[j].unspan(), Value::Var(x) if *x == *inner))
        .collect();
    let [slot] = slots[..] else {
        return Ok(None);
    };
    let fail = |reason| Err((*outer_fn, *inner_fn, reason));
    let clean_args = fargs
        .iter()
        .enumerate()
        .all(|(j, a)| j == fb || !a.reads_var(buf))
        && gargs
            .iter()
            .enumerate()
            .all(|(j, a)| j == gb || j == slot || (!a.reads_var(buf) && !a.reads_var(*inner)));
    if !clean_args {
        return fail("an argument reads the buffer or the inner result");
    }
    let alias = data.def_nr("OpRefAlias");
    let buf_untouched = ops[..i].iter().all(|op| match op.unspan() {
        Value::Set(_, v) if matches!(v.unspan(), Value::Call(d, a)
            if *d == alias && matches!(a.first().map(Value::unspan), Some(Value::Var(x)) if *x == buf)) =>
        {
            true
        }
        other => !other.reads_var(buf),
    });
    if !buf_untouched {
        return fail("the buffer is named before the inner call");
    }
    // Besides the inner call, `W` may be named only as what a free releases: never handed
    // in, it stays null, and freeing it releases nothing.
    let (mut named, mut freed) = (0usize, 0usize);
    data.body(d_nr).code().walk(&mut |n| match n {
        Value::Call(d, a)
            if data.def(*d).name().starts_with("OpFreeRef")
                && matches!(a.first().map(Value::unspan), Some(Value::Var(x)) if *x == work)
                && !a[1..].iter().any(|x| x.reads_var(work)) =>
        {
            freed += 1;
        }
        Value::Var(x) if *x == work => named += 1,
        _ => {}
    });
    if named.saturating_sub(freed) != 1 {
        return fail("the inner call's work-ref is named elsewhere");
    }
    if let Err(reason) = callee_safe(data, database, *inner_fn, None, td, 1)
        .and_then(|()| callee_safe(data, database, *outer_fn, Some(slot), td, 1))
    {
        return fail(reason);
    }
    // `@FR-O-Buffer` — the composition makes the inner result the CALLER's buffer, and the
    // inner result's own free (`OpFreeRefIfDistinct(inner, result)`) declines only where the
    // outer call answers that same store.  An outer callee that answers a view of a
    // parameter (`fn id(r: R) -> R { r }`) is copied out into a store of the caller's
    // own, so that free would release the caller's buffer while the caller still holds it.
    let outer = data.def(*outer_fn);
    if crate::keys::compose_view_decline_enabled()
        && outer.returned().depend().iter().any(|&d| {
            d != u16::MAX
                && !outer
                    .attributes()
                    .get(usize::from(d))
                    .is_some_and(|a| a.hidden)
        })
    {
        return fail("the outer callee answers a view of a parameter, which the caller copies");
    }
    Ok(Some(fb))
}

/// `@FR-R-Rebind`'s child clause — inside a literal built into this frame's buffer `B`, a
/// call whose result is written to an out-of-line child field,
///
/// ```text
/// L = g(…, W);  OpSetChildRec(OpGetField(B, off, tp), L, tp | free)
/// ```
///
/// — the write giving the result up (`COPY_FREE_SOURCE`) — is handed that child,
/// `OpRefFromChildRec(OpGetField(B, off, tp))`, as its buffer in place
/// of its own work-ref `W`.  `g` answers its buffer on every exit (`callee_safe` with no
/// parameter), so the field write finds its own child written back and leaves it
/// (`Stores::set_child_rec`); an absent child reads null and `g` mints, and the write takes
/// that store as it took `W`'s.  Elsewhere `B`'s child is `B`'s own, written by nobody
/// else; at a rebind of this frame it is the parameter's, which `object_ok` judges.  `L` is
/// named only by that write, never freed (it may name `B`'s child), and `W` only by the call
/// and by frees; no other
/// argument of `g` reads `B`.  Every doubt keeps `W`.
fn hand_children(data: &mut Data, database: &Stores, d_nr: u32) {
    let Some(buf) = buffer_var(data, d_nr) else {
        return;
    };
    let from_child = data.def_nr("OpRefFromChildRec");
    let mut sites: Vec<(u16, u16, Value)> = Vec::new();
    data.body(d_nr).code().walk(&mut |n| {
        let Value::Block(bl) = n else {
            return;
        };
        if bl.name != "Object" {
            return;
        }
        for pair in bl.operators.windows(2) {
            match hand_at(data, database, d_nr, buf, &pair[0], &pair[1]) {
                Ok(Some(site)) => sites.push(site),
                Ok(None) => {}
                Err((g, reason)) => {
                    if crate::keys::trace_rebind() {
                        eprintln!(
                            "[rebind] fn={} child hand-off to {} DECLINED: {reason}",
                            data.def(d_nr).name(),
                            data.def(g).name()
                        );
                    }
                }
            }
        }
    });
    if sites.is_empty() {
        return;
    }
    crate::rewrite_census::fired("R-Rebind", sites.len());
    if crate::keys::trace_rebind() {
        eprintln!(
            "[rebind] fn={} HANDED {} child field(s) to their calls",
            data.def(d_nr).name(),
            sites.len()
        );
    }
    fn hand(n: &mut Value, sites: &[(u16, u16, Value)], from_child: u32) {
        if let Value::Set(lift, lv) = n
            && let Some((_, work, field)) = sites.iter().find(|(l, _, _)| *l == *lift)
            && let Value::Call(_, gargs) = lv.unspan_mut()
            && let Some(slot) = gargs
                .iter_mut()
                .find(|a| matches!(a.unspan(), Value::Var(x) if *x == *work))
        {
            *slot = Value::Call(from_child, vec![field.clone()]);
            return;
        }
        n.for_each_child_mut(&mut |c| hand(c, sites, from_child));
    }
    hand(
        &mut data.bodies[d_nr as usize].code,
        &sites,
        from_child,
    );
}

/// [`hand_children`]'s judgement of the statements `call`, `write`: `Ok(Some((L, W,
/// field)))` where they are the hand-off and admitted, `Ok(None)` where they are not the
/// pattern, `Err` with the callee and the reason where they are and decline.
fn hand_at(
    data: &Data,
    database: &Stores,
    d_nr: u32,
    buf: u16,
    call: &Value,
    write: &Value,
) -> Result<Option<(u16, u16, Value)>, (u32, &'static str)> {
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    let vars = def_body.variables();
    let (Value::Set(lift, lv), Value::Call(sc, sargs)) = (call.unspan(), write.unspan()) else {
        return Ok(None);
    };
    let Value::Call(g, gargs) = lv.unspan() else {
        return Ok(None);
    };
    if *sc != data.def_nr("OpSetChildRec")
        || sargs.len() != 3
        || !matches!(sargs[1].unspan(), Value::Var(x) if *x == *lift)
        || !matches!(sargs[2].unspan(), Value::Int(raw)
            if *raw as u16 & crate::keys::COPY_FREE_SOURCE != 0)
        || !matches!(sargs[0].unspan(), Value::Call(d, fa) if *d == data.def_nr("OpGetField")
            && fa.len() == 3
            && matches!(fa[0].unspan(), Value::Var(x) if *x == buf))
        || !vars.is_compiler_generated(*lift)
        || !is_loft_fn(data, *g)
    {
        return Ok(None);
    }
    let Some(gb) = buffer_index(data, *g, gargs) else {
        return Ok(None);
    };
    let Value::Var(work) = gargs[gb].unspan() else {
        return Ok(None);
    };
    let work = *work;
    let fail = |reason| Err((*g, reason));
    if !vars.is_compiler_generated(work)
        || vars.is_argument(work)
        || !vars.label(work).starts_with("__ref_")
        || vars.label(work).starts_with("__ref_p2_")
    {
        return fail("the call's buffer is not a work-ref");
    }
    if gargs
        .iter()
        .enumerate()
        .any(|(j, a)| j != gb && a.reads_var(buf))
    {
        return fail("an argument reads the buffer");
    }
    // `W` may be named besides its call only as what a free releases (never handed in, it
    // stays null); `L` not even there: a free of it would release the host's store once it
    // names the child, so the field write must be the one place it is given up.
    let (mut work_named, mut work_freed, mut lift_named) = (0usize, 0usize, 0usize);
    def_body.code().walk(&mut |n| match n {
        Value::Call(d, a)
            if data.def(*d).name().starts_with("OpFreeRef")
                && matches!(a.first().map(Value::unspan), Some(Value::Var(x)) if *x == work)
                && !a[1..].iter().any(|x| x.reads_var(work)) =>
        {
            work_freed += 1;
        }
        Value::Var(x) if *x == work => work_named += 1,
        Value::Var(x) if *x == *lift => lift_named += 1,
        _ => {}
    });
    if work_named.saturating_sub(work_freed) != 1 || lift_named != 1 {
        return fail("the work-ref or the result is named elsewhere");
    }
    let Some(child_td) = buffer_td(data, *g) else {
        return fail("the callee's buffer is not its `__retbuf` argument");
    };
    if let Err(reason) = callee_safe(data, database, *g, None, child_td, 1) {
        return fail(reason);
    }
    Ok(Some((*lift, work, sargs[0].clone())))
}

/// Does `v` leave through a `return` on every path: a `return`, a branch both of whose arms
/// leave, or a block one of whose statements does (what follows never runs)?
fn leaves(v: &Value) -> bool {
    match v.unspan() {
        Value::Return(_) => true,
        Value::If(_, t, f) => leaves(t) && leaves(f),
        Value::Block(bl) if bl.name != "Object" => bl.operators.iter().any(leaves),
        _ => false,
    }
}

struct Cx<'a> {
    data: &'a Data,
    database: &'a Stores,
    f: u32,
    td: u32,
    depth: u8,
    vars: &'a Function,
    body: &'a Block,
    buf_var: u16,
    p_var: u16,
    /// The parameter slot `p_var` is, for the recursion `handed_ok` assumes safe.
    slot: Option<usize>,
    viewers: HashSet<u16>,
    vec_offs: HashSet<i32>,
    get_field: u32,
}

impl Cx<'_> {
    fn reads_viewer(&self, v: &Value) -> bool {
        self.viewers.iter().any(|&w| v.reads_var(w))
    }

    /// `Var(v)` or `OpGetField(Var(v), …)`.
    fn targets(&self, a: &Value, v: u16) -> bool {
        match a.unspan() {
            Value::Var(x) => *x == v,
            Value::Call(d, args) if *d == self.get_field => {
                matches!(args.first().map(Value::unspan), Some(Value::Var(x)) if *x == v)
            }
            _ => false,
        }
    }

    /// The field offset of `OpGetField(Var(v), Int(off), _)`.
    fn field_off(&self, a: &Value, v: u16) -> Option<i32> {
        match a.unspan() {
            Value::Call(d, args)
                if *d == self.get_field
                    && args.len() == 3
                    && matches!(args[0].unspan(), Value::Var(x) if *x == v) =>
            {
                match args[1].unspan() {
                    Value::Int(off) => Some(*off),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// `OpRefFromChildRec(OpGetField(Var(v), off, …))`: the field offset of `v`'s child.
    fn child_of(&self, a: &Value, v: u16) -> Option<i32> {
        match a.unspan() {
            Value::Call(d, args)
                if args.len() == 1 && self.data.def(*d).name() == "OpRefFromChildRec" =>
            {
                self.field_off(&args[0], v)
            }
            _ => None,
        }
    }

    /// A call `hand_children` handed this buffer's child at `off` as its buffer.  At a rebind
    /// the buffer is the parameter's record, so that child is the parameter's own: a call
    /// handed the parameter's child at the same field is the child's rebind, safe where `g`
    /// is for the slot receiving it, and a call that reads the parameter otherwise would see
    /// its child rewritten under it.  Direct recursion on this frame's own slot is the
    /// question being answered, assumed: every call that runs ends, so its own exits are
    /// judged at the depth where it does.  With no parameter the child is this frame's own.
    fn handed_ok(
        &self,
        g: u32,
        gargs: &[Value],
        gb: usize,
        off: i32,
        seen_write: bool,
    ) -> Result<(), &'static str> {
        if self.p_var == u16::MAX {
            return Ok(());
        }
        if seen_write {
            return Err("a child hand-off after a write to the buffer");
        }
        let mut slot: Option<usize> = None;
        for (j, a) in gargs.iter().enumerate() {
            if j == gb {
                continue;
            }
            if self.child_of(a, self.p_var) == Some(off) && slot.is_none() {
                slot = Some(j);
            } else if self.reads_viewer(a) || a.reads_var(self.buf_var) {
                return Err("a child hand-off's argument reads the parameter's record");
            }
        }
        let Some(j) = slot else {
            return Ok(());
        };
        if g == self.f && Some(j) == self.slot {
            return Ok(());
        }
        let child_td =
            buffer_td(self.data, g).ok_or("the callee's buffer is not its `__retbuf` argument")?;
        callee_safe(
            self.data,
            self.database,
            g,
            Some(j),
            child_td,
            self.depth + 1,
        )
    }

    /// Handed its parameter's record as its buffer, the callee may write that record whole only
    /// inside a literal `object_ok` judged, or through the guarded mint, which does nothing
    /// there.  Any other mint, clear or whole copy — a view materialised into the buffer behind
    /// a bare `OpDatabase(buf)`, then `OpCopyRecord(<a read of the parameter>, buf)` — empties the
    /// record before the value that reads it is computed.  (A copy of the parameter itself onto
    /// the buffer is no write: `whole_write`.)
    fn whole_writes_ok(&self, code: &Value) -> Result<(), &'static str> {
        let (mut all, mut judged) = (0usize, 0usize);
        code.walk(&mut |n| {
            if self.whole_write(n) {
                all += 1;
            }
            if self.guarded_mint(n) {
                judged += 1;
            }
            if let Value::Block(bl) = n
                && bl.name == "Object"
                && self.yields_buffer(bl)
            {
                // (Its guarded mint, a statement of its own, is counted where the walk meets it.)
                for op in bl.operators.iter().filter(|op| !self.guarded_mint(op)) {
                    op.walk(&mut |m| {
                        if self.whole_write(m) {
                            judged += 1;
                        }
                    });
                }
            }
        });
        if all > judged {
            return Err("the buffer is written whole outside a literal that yields it");
        }
        Ok(())
    }

    /// The buffer's guarded mint, `if <present> { null } else { OpDatabase(buf, …) }` (either
    /// arm order): it mints only where no record was handed in, so at a rebind site, where the
    /// buffer IS the parameter's record, it does nothing.
    fn guarded_mint(&self, v: &Value) -> bool {
        is_guarded_mint(self.data, v, self.buf_var)
    }

    /// A write that replaces the buffer's whole record where the buffer may be the parameter's:
    /// a mint (`OpDatabase(buf, …)`), a clear, or a whole copy into it from anything but the
    /// parameter itself — a copy of the record onto itself is `@FR-H-CopySelf`'s no-op.
    fn whole_write(&self, n: &Value) -> bool {
        let Value::Call(d, args) = n else {
            return false;
        };
        let is_var = |i: usize, x: u16| matches!(args.get(i).map(Value::unspan), Some(Value::Var(v)) if *v == x);
        match self.data.def(*d).name() {
            "OpDatabase" | "OpClear" => is_var(0, self.buf_var),
            "OpCopyRecord" => is_var(1, self.buf_var) && !is_var(0, self.p_var),
            _ => false,
        }
    }

    fn yields_buffer(&self, bl: &Block) -> bool {
        match bl.operators.last().map(Value::unspan) {
            Some(Value::Var(v)) => *v == self.buf_var,
            Some(Value::Return(r)) => matches!(r.unspan(), Value::Var(v) if *v == self.buf_var),
            _ => false,
        }
    }

    /// An exit answers the parameter, the buffer, or a literal that yields the buffer — or it
    /// is a branch each arm of which does (`if c { s } else { S { …, ..s } }`, the parser's
    /// `literal_exits_into_buffer` builds such an arm's literal into the buffer).  An arm
    /// that leaves through a `return` of its own is judged at that `return`, which
    /// `callee_safe` visits apart.
    fn exit_ok(&self, e: &Value) -> Result<(), &'static str> {
        match e.unspan() {
            Value::Var(v) if *v == self.p_var || *v == self.buf_var => Ok(()),
            Value::Return(inner) => self.exit_ok(inner),
            Value::Block(bl) if bl.name == "Object" && self.yields_buffer(bl) => Ok(()),
            Value::Var(r) => match top_level_call(self.body, *r) {
                Some((g, gargs)) => self.chain_ok(g, gargs),
                None => Err("an exit answers neither the parameter nor the buffer"),
            },
            Value::Call(g, gargs) if is_loft_fn(self.data, *g) => self.chain_ok(*g, gargs),
            Value::If(_, t, f) => {
                self.exit_ok(t)?;
                self.exit_ok(f)
            }
            Value::Block(bl) if bl.name != "Object" => {
                if bl.operators.iter().any(leaves) {
                    return Ok(());
                }
                match bl.operators.last() {
                    Some(last) => self.exit_ok(last),
                    None => Err("an exit answers neither the parameter nor the buffer"),
                }
            }
            _ => Err("an exit answers neither the parameter nor the buffer"),
        }
    }

    /// A chain exit, `g(…, a, …, buffer)`, answers what `g` writes into this frame's buffer.
    /// At a rebind site the buffer is the parameter's record, so `g` must be safe with its
    /// parameter as its buffer where it receives `a`, and `a` is that record: the parameter
    /// itself, or the result of an inner call `f(…, p, …, buffer)` that `compose` handed the
    /// same buffer, which answers it (`f` safe for the parameter where it receives `p`).  No
    /// other argument of either call may read the parameter's record.
    fn chain_ok(&self, outer_fn: u32, gargs: &[Value]) -> Result<(), &'static str> {
        const NOT_A_CHAIN: &str = "an exit answers neither the parameter nor the buffer";
        let gb = buffer_index(self.data, outer_fn, gargs).ok_or(NOT_A_CHAIN)?;
        if !matches!(gargs[gb].unspan(), Value::Var(arg) if *arg == self.buf_var)
            || outer_fn == self.f
        {
            return Err(NOT_A_CHAIN);
        }
        let mut slot: Option<(usize, u16)> = None;
        for (j, handed) in gargs.iter().enumerate() {
            if j == gb {
                continue;
            }
            if let Value::Var(v) = handed.unspan()
                && (*v == self.p_var || self.composed_inner(*v).is_some())
            {
                if slot.is_some() {
                    return Err("a chain exit hands the record in twice");
                }
                slot = Some((j, *v));
            } else if self.reads_viewer(handed) || handed.reads_var(self.buf_var) {
                return Err("a chain exit's argument reads the parameter's record");
            }
        }
        let (slot, handed) = slot.ok_or(NOT_A_CHAIN)?;
        callee_safe(
            self.data,
            self.database,
            outer_fn,
            Some(slot),
            self.td,
            self.depth + 1,
        )?;
        if handed == self.p_var {
            return Ok(());
        }
        let (inner_fn, fargs) = self.composed_inner(handed).ok_or(NOT_A_CHAIN)?;
        let fb = buffer_index(self.data, inner_fn, fargs).ok_or(NOT_A_CHAIN)?;
        let mut pk: Option<usize> = None;
        for (j, arg) in fargs.iter().enumerate() {
            if j == fb {
                continue;
            }
            if matches!(arg.unspan(), Value::Var(v) if *v == self.p_var) && pk.is_none() {
                pk = Some(j);
            } else if self.reads_viewer(arg) || arg.reads_var(self.buf_var) {
                return Err("a chain exit's argument reads the parameter's record");
            }
        }
        match pk {
            Some(j) => callee_safe(
                self.data,
                self.database,
                inner_fn,
                Some(j),
                self.td,
                self.depth + 1,
            ),
            // Not handed the parameter: it must answer the buffer on every exit.
            None => callee_safe(
                self.data,
                self.database,
                inner_fn,
                None,
                self.td,
                self.depth + 1,
            ),
        }
    }

    /// `a` is bound once, at the top of the body, to `f(…, buffer)` — an inner call `compose`
    /// handed this frame's buffer.
    fn composed_inner(&self, a: u16) -> Option<(u32, &[Value])> {
        if !self.vars.is_compiler_generated(a) {
            return None;
        }
        let (f, fargs) = top_level_call(self.body, a)?;
        let fb = buffer_index(self.data, f, fargs)?;
        (matches!(fargs[fb].unspan(), Value::Var(x) if *x == self.buf_var) && f != self.f)
            .then_some((f, fargs))
    }

    /// The literal's writes are safe when the buffer IS the parameter's record.
    fn object_ok(&self, bl: &Block) -> Result<(), &'static str> {
        let Some((_, ops)) = bl.operators.split_last() else {
            return Err("an empty literal");
        };
        let mut seen_write = false;
        for op in ops {
            match op.unspan() {
                Value::If(..) => {
                    if !self.guarded_mint(op) {
                        return Err("a branch in the literal that is not the guarded mint");
                    }
                }
                Value::Set(target, expr) => {
                    if self.vars.is_argument(*target) {
                        return Err("the literal writes an argument");
                    }
                    if let Value::Call(g, gargs) = expr.unspan()
                        && let Some(gb) = buffer_index(self.data, *g, gargs)
                        && let Some(off) = self.child_of(&gargs[gb], self.buf_var)
                    {
                        self.handed_ok(*g, gargs, gb, off, seen_write)?;
                        seen_write = true;
                        continue;
                    }
                    if seen_write && self.reads_viewer(expr) {
                        return Err("a read of the parameter after a write to the buffer");
                    }
                }
                Value::Call(def_nr, args) => {
                    let name = self.data.def(*def_nr).name();
                    // An update of the parameter, `S { f: e, ..p }` (@PLN236 C17 U4): its base
                    // copy into the buffer, ahead of every write.  At a rebind site the buffer
                    // IS p's record, and a record copied onto itself is left as it is
                    // (`State::do_copy_record`'s alias gate, `loft_copy_record`'s), so the
                    // named fields are written into x's record; elsewhere it is the copy it
                    // always was.  After a write it would undo that write at one site and not
                    // the other, so there it falls to the arms below.
                    if name == "OpCopyRecord"
                        && !seen_write
                        && args.len() == 3
                        && matches!(args[0].unspan(), Value::Var(x) if *x == self.p_var)
                        && matches!(args[1].unspan(), Value::Var(x) if *x == self.buf_var)
                    {
                        continue;
                    }
                    if name == "OpDatabase" {
                        return Err("the literal mints unguarded");
                    }
                    if name.starts_with("OpFree") {
                        continue;
                    }
                    let Some(first) = args.first() else {
                        continue;
                    };
                    if self.targets(first, self.buf_var) {
                        if name == "OpSetInt4"
                            && matches!(args.get(1).map(Value::unspan), Some(Value::Int(off)) if self.vec_offs.contains(off))
                        {
                            return Err("a vector field keeps its zeroing default");
                        }
                        if name == "OpReplaceVector"
                            && args.len() == 3
                            && let Some(off) = self.field_off(first, self.buf_var)
                            && self.field_off(&args[1], self.p_var) == Some(off)
                        {
                            seen_write = true;
                            continue;
                        }
                        if args[1..].iter().any(|a| self.reads_viewer(a)) {
                            return Err("a write to the buffer consults the parameter");
                        }
                        seen_write = true;
                    } else {
                        if self.targets(first, self.p_var)
                            && !name.starts_with("OpGet")
                            && !name.starts_with("OpConv")
                        {
                            return Err("the literal writes through the parameter");
                        }
                        if seen_write && args.iter().any(|a| self.reads_viewer(a)) {
                            return Err("a read of the parameter after a write to the buffer");
                        }
                    }
                }
                _ => return Err("a statement in the literal this pass does not read"),
            }
        }
        Ok(())
    }
}
