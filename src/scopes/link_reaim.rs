// Copyright (c) 2022-2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! @C191 (`@FR-B-Ref-Reshape`, `@FR-B-Disturb`) — a `&` link to an element follows its element
//! across a GROWTH in its own frame (@PLN236 C13 step 1).
//!
//! A growth copies its container's elements to a new allocation and changes no position: the
//! element a link named at position `i` is at position `i` after it.  So a link bound by a pure
//! projection — `e = &v[i]`, `e = &c.teams[1].parts[k]`, over locals not written since — is
//! bound again by the same projection right after the growth statement, and names its element
//! there.  The compiler writes that bind; nothing is kept or tested at run time.
//!
//! Which statements qualify is the view walk's answer, read in its re-aim mode
//! ([`super::view_walk::ViewWalk::link_reaims`]): a growth made inline, in source order (not a
//! loop's edge), by a statement that does not itself name the link, under a link no other
//! event has ended.
//!
//! A removal by position follows too (C13 step 5), where it is a statement of its own in the
//! bind's block, or in an arm of an `if` or a block of its own under it, from the vector the
//! link names an element of, a record field of one, or a vector or text field of the element
//! itself ([`link_place`], [`follows_move`])
//! ([`super::view_walk::ViewWalk::followable_removal_links`]): the link's position becomes a
//! local written beside the bind, moved one down where the removal lay before it, and where the
//! removal takes the link's own element the link names a kept copy the frame owns (C14, G2) —
//! see [`removal_fixups`].  An insert by position follows the same way (C13 step 1): the
//! position moves one up where the insert lay at or before it ([`insert_fixup`]).  The bind
//! ends at the move; where the move sits in one arm, it ends after the `if` too, since the
//! arms' binds are joined (`Reaim::merge_arms`).  A move in a loop under the bind is not
//! followed: the loop can run it again after the bind has ended.
//!
//! Any other event — a reorder, a new value, a callee's disturbance a by-index form cannot
//! follow — still ends the link, and the refusal reads the rewritten body as it read the old
//! one.

use crate::data::{Data, Type, Value, v_block, v_if, v_set};
use crate::variables::Function;
use std::collections::{HashMap, HashSet};

/// A link's bind: the projection, the statement that binds it, and the integer locals the
/// projection reads that were written after the bind — a re-bind reads each from a copy taken
/// at the bind (`k = 1; e = &v[k]; k = 2; v += [x]` names `v[1]` again).
#[derive(Clone, PartialEq)]
pub(super) struct Bind {
    pub rhs: Value,
    pub at: *const Value,
    pub saved: Vec<u16>,
}

/// A re-bind to write: after `after`, `link = rhs`, reading each of `saved` from its copy taken
/// before `at`.
pub(super) struct Rebind {
    pub after: *const Value,
    pub link: u16,
    pub bind: Bind,
}

/// A removal or an insert a link follows (@PLN236 C13 steps 1 and 5): beside a removal
/// `stmt`, the link's position goes one down where the removal lay before it, and the link
/// names a kept copy of its element where the removal took that element (C14); beside an
/// insert, the position goes one up where the insert lay at or before it.  The bind ends at
/// the move.
pub(super) struct RemovalFollow {
    pub stmt: *const Value,
    pub link: u16,
    pub bind: Bind,
    /// The move is an insert (`v.insert(j, x)`), not a removal.
    pub insert: bool,
    /// What the link keeps where a removal takes its element.
    pub keep: Keep,
}

/// The re-aim mode's state inside one walk.
#[derive(Default)]
pub(super) struct Reaim {
    /// A link → its bind, while it still names its element by that projection.
    pub binds: HashMap<u16, Bind>,
    /// A link → the growth statements since its bind that a use has not yet confirmed.
    pub pending: HashMap<u16, Vec<*const Value>>,
    /// A link whose bind a later event ended → the growths it was followed across before
    /// that event, with the bind: at each of them the projection still named the element, so
    /// a later use writes their re-binds, and the refusal then meets the event that ended it.
    pub ended: HashMap<u16, Vec<(*const Value, Bind)>>,
    /// The re-binds to write.
    pub confirmed: Vec<Rebind>,
    /// The removals followed, with their links.
    pub removals: Vec<RemovalFollow>,
    /// Each placeable statement → the block that holds it.
    pub block_of: HashMap<*const Value, *const Value>,
    /// Each statement a block holds, by its own address and its unspanned one, so a re-bind
    /// can be written after it.
    pub placeable: HashSet<*const Value>,
    /// @PLN236 C13 steps 1 and 5 — a block → the block that holds it, where it runs at most once
    /// each time that block runs: it is an arm of an `if` or a block of its own in a
    /// statement.  A block in a loop, or in any other expression, has no entry.
    pub parent: HashMap<*const Value, *const Value>,
    /// Each claim of a keyed add, `_elm = OpNewRecord(c, …)` → the add it begins
    /// ([`KeyedAdd`]).
    pub keyed_adds: HashMap<*const Value, KeyedAdd>,
    /// @PLN236 C13 step 1 — each claim of an insert, `_ins = OpInsertVector(…)` → the
    /// `#insert` block it opens ([`InsertAt`]).  The walk meets the claim as a statement of
    /// that block, one below the bind's.
    pub inserts: HashMap<*const Value, InsertAt>,
}

/// An insert by position: the `#insert` block (the claim, then the element's writes) and the
/// locals any of it reads.
#[derive(Clone)]
pub(super) struct InsertAt {
    pub block: *const Value,
    pub reads: HashSet<u16>,
}

/// `@FR-B-Ref-Reshape`, @C191 — an add to a keyed collection spelled as its claim, the field
/// writes of its literal and its filing, each a statement of one block:
/// `_elm = OpNewRecord(c, …); OpSet…(_elm, pos, value); …; OpFinishRecord(c, _elm, …)`.  A
/// hash keeps its entries in its table, so both the claim and the filing can move them
/// (@C105); a link by key names its element again by its key once the add is filed, unless
/// the add filed under that same key, which replaces the element (C14: the link keeps the
/// replaced one).
#[derive(Clone)]
pub(super) struct KeyedAdd {
    /// The filing statement, after which the key names its element again.
    pub finish: *const Value,
    /// The literal each written field of the entry was given, by its position.
    pub literals: HashMap<u16, Value>,
    /// The locals the statements between the claim and the filing read.
    pub reads: HashSet<u16>,
}

/// The keyed adds of one block's statements ([`KeyedAdd`]), by the address of the claim.
fn keyed_adds_of(ops: &[Value], data: &Data, out: &mut HashMap<*const Value, KeyedAdd>) {
    for (k, claim) in ops.iter().enumerate() {
        let Value::Set(elm, rhs) = claim.unspan() else {
            continue;
        };
        let Value::Call(d, args) = rhs.unspan() else {
            continue;
        };
        if data.def(*d).name() != "OpNewRecord" {
            continue;
        }
        let Some(c) = args.first() else {
            continue;
        };
        let mut literals = HashMap::new();
        let mut reads = HashSet::new();
        for o in &ops[k + 1..] {
            let Value::Call(d, a) = o.unspan() else {
                break;
            };
            let name = data.def(*d).name();
            if name == "OpFinishRecord" {
                if a.first() == Some(c)
                    && matches!(a.get(1).map(Value::unspan), Some(Value::Var(x)) if x == elm)
                {
                    let add = KeyedAdd {
                        finish: std::ptr::from_ref(o),
                        literals,
                        reads,
                    };
                    out.insert(std::ptr::from_ref(claim), add.clone());
                    out.insert(std::ptr::from_ref(claim.unspan()), add);
                }
                break;
            }
            // A field write of the entry: `OpSet…(_elm, pos, value)`.
            if !name.starts_with("OpSet")
                || !matches!(a.first().map(Value::unspan), Some(Value::Var(x)) if x == elm)
            {
                break;
            }
            if let (Some(Value::Int(pos)), Some(v)) = (a.get(1).map(Value::unspan), a.get(2))
                && matches!(v.unspan(), Value::Text(_) | Value::Int(_) | Value::Long(_))
                && let Ok(pos) = u16::try_from(*pos)
            {
                literals.insert(pos, v.unspan().clone());
            }
            for x in locals_of(o) {
                if x != *elm {
                    reads.insert(x);
                }
            }
        }
    }
}

/// The key read a link's bind ends in: `OpGetRecord(place, tp, n, k1 … kn)` with every key a
/// literal — the hash's type and the literals.
pub(super) fn literal_key_read(rhs: &Value, data: &Data) -> Option<(u16, Vec<Value>)> {
    let Value::Call(d, args) = rhs.unspan() else {
        return None;
    };
    if data.def(*d).name() != "OpGetRecord" || args.len() < 4 {
        return None;
    }
    let Value::Int(tp) = args[1].unspan() else {
        return None;
    };
    let keys: Vec<Value> = args[3..].iter().map(|k| k.unspan().clone()).collect();
    keys.iter()
        .all(|k| matches!(k, Value::Text(_) | Value::Int(_) | Value::Long(_)))
        .then_some((u16::try_from(*tp).ok()?, keys))
}

/// Where a link bound by key follows the add `stmt` begins: its filing, when the add writes
/// a key field with a literal that differs from the link's own key, and reads nothing of the
/// link between the claim and the filing.
pub(super) fn keyed_follow(
    reaim: &Reaim,
    stmt: &Value,
    link: u16,
    bind: &Bind,
    data: &Data,
    database: &crate::database::Stores,
) -> Option<*const Value> {
    let add = reaim.keyed_adds.get(&std::ptr::from_ref(stmt))?;
    let (tp, keys) = literal_key_read(&bind.rhs, data)?;
    if add.reads.contains(&link) {
        return None;
    }
    let spec = database.keys(tp);
    let differs = spec
        .iter()
        .zip(&keys)
        .any(|(key, k)| add.literals.get(&key.position).is_some_and(|lit| lit != k));
    differs.then_some(add.finish)
}

impl Reaim {
    pub fn of(code: &Value, data: &Data) -> Self {
        let mut placeable = HashSet::new();
        let mut block_of = HashMap::new();
        let mut keyed_adds = HashMap::new();
        let mut inserts = HashMap::new();
        let mut parent = HashMap::new();
        block_parents(code, None, &mut parent);
        code.walk(&mut |n| {
            if let Value::Block(b) = n
                && insert_call(n, data).is_some()
                && let Some(claim) = b.operators.first()
            {
                let at = InsertAt {
                    block: std::ptr::from_ref(n),
                    reads: locals_of(n).into_iter().collect(),
                };
                inserts.insert(std::ptr::from_ref(claim), at.clone());
                inserts.insert(std::ptr::from_ref(claim.unspan()), at);
            }
            let ops = match n {
                Value::Block(b) | Value::Loop(b) => &b.operators,
                _ => return,
            };
            keyed_adds_of(ops, data, &mut keyed_adds);
            for o in ops {
                placeable.insert(std::ptr::from_ref(o));
                placeable.insert(std::ptr::from_ref(o.unspan()));
                block_of.insert(std::ptr::from_ref(o), std::ptr::from_ref(n));
                block_of.insert(std::ptr::from_ref(o.unspan()), std::ptr::from_ref(n));
            }
        });
        Reaim {
            block_of,
            placeable,
            parent,
            keyed_adds,
            inserts,
            ..Reaim::default()
        }
    }

    /// Does the statement at `stmt` sit in the bind's block, or in a block under it through
    /// arms of an `if` and blocks of their own only (C13 steps 1 and 5), so the move runs at most
    /// once each time the bind runs, after it?  A loop on the way can run it again after the
    /// bind has ended at its first run, so it answers no.
    pub fn same_block_at(&self, bind: &Bind, stmt: *const Value) -> bool {
        let Some(&home) = self.block_of.get(&bind.at) else {
            return false;
        };
        let mut at = self.block_of.get(&stmt).copied();
        while let Some(b) = at {
            if b == home {
                return true;
            }
            at = self.parent.get(&b).copied();
        }
        false
    }

    /// @PLN236 C13 steps 1 and 5 — `link` follows the removal or the insert `stmt`: its bind
    /// ends here.
    pub fn follow_removal(&mut self, stmt: *const Value, link: u16, insert: bool, keep: Keep) {
        if let Some(bind) = self.binds.remove(&link) {
            self.pending.remove(&link);
            self.removals.push(RemovalFollow {
                stmt,
                link,
                bind,
                insert,
                keep,
            });
        }
    }

    /// Before `stmt`'s own effects: a link it names that a growth left pending is used here
    /// (confirmed), or bound again (dropped: the new bind names its own place).
    pub fn at_statement(&mut self, stmt: &Value) {
        if self.pending.is_empty() && self.ended.is_empty() {
            return;
        }
        let rebound = match stmt.unspan() {
            Value::Set(v, rhs) if !mentions(rhs, *v) => Some(*v),
            _ => None,
        };
        if let Some(e) = rebound {
            self.ended.remove(&e);
        }
        let ended: Vec<u16> = self.ended.keys().copied().collect();
        for e in ended {
            if Some(e) != rebound
                && mentions(stmt, e)
                && let Some(at) = self.ended.remove(&e)
            {
                for (s, bind) in at {
                    self.confirm(s, e, bind);
                }
            }
        }
        let links: Vec<u16> = self.pending.keys().copied().collect();
        for e in links {
            if Some(e) == rebound {
                self.pending.remove(&e);
            } else if mentions(stmt, e)
                && let Some(at) = self.pending.remove(&e)
                && let Some(bind) = self.binds.get(&e)
            {
                let bind = bind.clone();
                for s in at {
                    self.confirm(s, e, bind.clone());
                }
            }
        }
    }

    fn confirm(&mut self, after: *const Value, link: u16, bind: Bind) {
        if !self
            .confirmed
            .iter()
            .any(|r| r.after == after && r.link == link)
        {
            self.confirmed.push(Rebind { after, link, bind });
        }
    }

    /// After `stmt`: a local it writes ends every bind that reads it; a `&` element link it
    /// binds by a pure projection is recorded.  `is_view` answers whether a local is itself an
    /// open view, whose place a re-bind could not read again.
    pub fn after_statement(
        &mut self,
        stmt: &Value,
        function: &Function,
        data: &Data,
        is_view: &dyn Fn(u16) -> bool,
    ) {
        let written = super::index_proof::written_vars(stmt, data);
        self.end_written(&written, function);
        if let Value::Set(e, rhs) = stmt.unspan()
            && followable_link(function, *e)
            && pure_element_projection(rhs, data)
            && !mentions(rhs, *e)
            && !locals_of(rhs).iter().any(|v| is_view(*v))
        {
            let bind = Bind {
                rhs: (**rhs).clone(),
                at: std::ptr::from_ref(stmt),
                saved: Vec::new(),
            };
            self.binds.insert(*e, bind);
            self.pending.remove(e);
        }
    }

    /// The locals in `written` were written: a bind of one of them ends, and a bind whose
    /// projection reads one keeps it from a copy taken at the bind where the local is an
    /// integer and the bind's statement can be preceded by the copy; otherwise it ends.
    fn end_written(&mut self, written: &HashSet<u16>, function: &Function) {
        if written.is_empty() {
            return;
        }
        let placeable = &self.placeable;
        let mut dropped = Vec::new();
        self.binds.retain(|e, bind| {
            if written.contains(e) {
                return false;
            }
            for x in locals_of(&bind.rhs) {
                if !written.contains(&x) || bind.saved.contains(&x) {
                    continue;
                }
                if !placeable.contains(&bind.at)
                    || !matches!(function.tp(x).base(), crate::data::Type::Integer(_))
                    || function.is_amp_link(x)
                {
                    dropped.push((*e, bind.clone()));
                    return false;
                }
                bind.saved.push(x);
            }
            true
        });
        for (e, bind) in dropped {
            if let Some(at) = self.pending.remove(&e) {
                self.ended
                    .entry(e)
                    .or_default()
                    .extend(at.into_iter().map(|s| (s, bind.clone())));
            }
        }
        self.pending.retain(|e, _| self.binds.contains_key(e));
    }

    /// A loop: the binds its body may re-bind, or whose locals it writes, end at its entry,
    /// since the body runs again after them.  The binds left are the state each walk of the
    /// body starts from (`start_pass`) and the state after the loop (`leave_loop`): a bind
    /// made inside the body does not cross the back edge or the exit.
    pub fn enter_loop(
        &mut self,
        stmt: &Value,
        data: &Data,
        function: &Function,
    ) -> HashMap<u16, Bind> {
        let written = super::index_proof::written_vars(stmt, data);
        self.end_written(&written, function);
        self.binds.clone()
    }

    pub fn start_pass(&mut self, entry: &HashMap<u16, Bind>) {
        self.binds.clone_from(entry);
    }

    pub fn leave_loop(&mut self, entry: HashMap<u16, Bind>) {
        self.binds = entry;
        self.pending.retain(|e, _| self.binds.contains_key(e));
    }

    /// The two arms of an `if` walked from `entry`: each ended with its own binds, and after
    /// the `if` a bind holds where both arms agree on it — or the one arm's, where the other
    /// returns.
    pub fn merge_arms(&mut self, ends: [HashMap<u16, Bind>; 2], kept: Option<usize>) {
        let [t, e] = ends;
        self.binds = match kept {
            Some(0) => t,
            Some(_) => e,
            // Where the arms agree on the projection and its statement, a copy one arm needs
            // is taken at the bind for both.
            None => t
                .into_iter()
                .filter_map(|(v, mut bind)| {
                    let other = e.get(&v)?;
                    if other.rhs != bind.rhs || other.at != bind.at {
                        return None;
                    }
                    for x in &other.saved {
                        if !bind.saved.contains(x) {
                            bind.saved.push(*x);
                        }
                    }
                    Some((v, bind))
                })
                .collect(),
        };
        self.pending.retain(|e, _| self.binds.contains_key(e));
    }
}

/// Does every growth in `stmt` keep its container's positions — an append, never an insert
/// (`OpInsertVector` shifts the elements after it) or a keyed fill (a `sorted` or `index`
/// places by key)?  The growths are `disturbance::grown_containers`'s.
pub(super) fn appends_only(stmt: &Value, data: &Data) -> bool {
    let mut ok = true;
    stmt.walk(&mut |n| {
        if let Value::Call(d, _) = n
            && matches!(
                data.def(*d).name(),
                "OpInsertVector" | "OpFillKeyed" | "OpHashAdd" | "OpSetKeyed"
            )
        {
            ok = false;
        }
    });
    ok
}

/// @C193, @PLN236 C13 step 2 — does callee `d`, and everything it calls, change its collections only
/// by appending: no insert, keyed fill, removal, clear or reorder, and no call through a
/// function value it cannot see into?  A growth such a callee makes keeps every position, so a
/// link to an element names it again by its projection after the call, as after an append
/// written in the frame.
pub(super) fn callee_appends_only(data: &Data, d: u32, seen: &mut HashMap<u32, bool>) -> bool {
    const RESHAPES: [&str; 15] = [
        "OpInsertVector",
        "OpFillKeyed",
        "OpHashAdd",
        "OpSetKeyed",
        "OpReplaceKeyed",
        "OpRemove",
        "OpRemoveVector",
        "OpHashRemove",
        "OpClear",
        "OpClearVector",
        "OpClearKeyed",
        "OpCursorRemove",
        "OpCursorStageKeyedRemove",
        "OpCursorStageVecRemove",
        "OpSortVector",
    ];
    if let Some(&known) = seen.get(&d) {
        return known;
    }
    let name = data.def(d).name();
    if RESHAPES.contains(&name) || name == "OpReverseVector" {
        return false;
    }
    // @PLN249 B10 — a callee placed from its header answers as its body did.
    if let Some(fact) = super::placed_fact(data, d, super::FACT_APPENDS_ONLY) {
        return fact.is_some();
    }
    let code = &data.def(d).code;
    if matches!(code, Value::Null) {
        // An operator or a native with no body: only the ones named above reshape.
        return true;
    }
    // A cycle answers true while it is open: the bodies around it decide.
    seen.insert(d, true);
    let mut calls: Vec<u32> = Vec::new();
    let mut unseen = false;
    code.walk(&mut |n| match n {
        Value::Call(c, _) => calls.push(*c),
        Value::CallRef(..) => unseen = true,
        _ => {}
    });
    let ok = !unseen
        && calls
            .into_iter()
            .all(|c| callee_appends_only(data, c, seen));
    seen.insert(d, ok);
    ok
}

/// The vector a statement that is one removal by position removes from, and the position:
/// `drop OpRemoveVector(c, tp, j)` gives `(c, j)`.
pub(super) fn removal_container<'a>(
    stmt: &'a Value,
    data: &Data,
) -> Option<(&'a Value, &'a Value)> {
    let Value::Drop(inner) = stmt.unspan() else {
        return None;
    };
    let Value::Call(d, args) = inner.unspan() else {
        return None;
    };
    match args.as_slice() {
        [c, _, j] if data.def(*d).name() == "OpRemoveVector" => Some((c, j)),
        _ => None,
    }
}

/// @PLN236 C13 step 1 — the vector the claim of an insert, `_ins = OpInsertVector(c, size, j,
/// tp)`, inserts into.
pub(super) fn insert_claim_container<'a>(stmt: &'a Value, data: &Data) -> Option<&'a Value> {
    let Value::Set(_, claim) = stmt.unspan() else {
        return None;
    };
    let Value::Call(d, args) = claim.unspan() else {
        return None;
    };
    (data.def(*d).name() == "OpInsertVector" && args.len() == 4).then(|| &args[0])
}

/// The arguments of the claim that opens the `#insert` block `stmt`.
fn insert_call<'a>(stmt: &'a Value, data: &Data) -> Option<&'a [Value]> {
    let Value::Block(b) = stmt.unspan() else {
        return None;
    };
    if b.name != "insert" {
        return None;
    }
    let Value::Set(_, claim) = b.operators.first()?.unspan() else {
        return None;
    };
    let Value::Call(d, args) = claim.unspan() else {
        return None;
    };
    (data.def(*d).name() == "OpInsertVector" && args.len() == 4).then_some(args.as_slice())
}

/// A whole-element read, in either spelling: `OpGetVector(c, size, k)` for a record stored in
/// line, `OpVectorRef(c, k)` for a LINKED one (a type a keyed collection holds, stored in a
/// vector by pointer).  Which one a type takes depends on declarations far from the line, so
/// every reader here takes both, and a link follows the same events either way.
struct ElementRead<'a> {
    container: &'a Value,
    size: Option<&'a Value>,
    index: &'a Value,
}

fn element_read<'a>(rhs: &'a Value, data: &Data) -> Option<ElementRead<'a>> {
    let Value::Call(d, args) = rhs.unspan() else {
        return None;
    };
    match (data.def(*d).name(), args.as_slice()) {
        ("OpGetVector", [c, size, k]) => Some(ElementRead {
            container: c,
            size: Some(size),
            index: k,
        }),
        ("OpVectorRef", [c, k]) => Some(ElementRead {
            container: c,
            size: None,
            index: k,
        }),
        _ => None,
    }
}

/// @PLN236 C13 step 5 — a link's place inside its element: the element read, then the
/// field reads above it, innermost first (`&v[1].sub` is `OpGetField(OpGetVector(v, size, 1),
/// pos, tp)`), each at a constant position.  A whole-element link has no field reads.  The
/// outermost read of a link to a text field carries no type (`OpGetField(element, pos)`).
struct LinkPlace<'a> {
    read: ElementRead<'a>,
    fields: Vec<(&'a Value, Option<&'a Value>)>,
}

fn link_place<'a>(rhs: &'a Value, data: &Data) -> Option<LinkPlace<'a>> {
    let mut v = rhs.unspan();
    let mut fields = Vec::new();
    loop {
        if let Some(read) = element_read(v, data) {
            fields.reverse();
            return Some(LinkPlace { read, fields });
        }
        let Value::Call(d, args) = v else {
            return None;
        };
        match (data.def(*d).name(), args.as_slice()) {
            ("OpGetField", [base, pos @ Value::Int(_), tp @ Value::Int(_)]) => {
                fields.push((pos, Some(tp)));
                v = base.unspan();
            }
            // A text field's read, the link's own place: only as the outermost step.
            ("OpGetField", [base, pos @ Value::Int(_)]) if fields.is_empty() => {
                fields.push((pos, None));
                v = base.unspan();
            }
            _ => return None,
        }
    }
}

/// `base` read through `fields`, innermost first: the link's place in the element `base` is.
fn through_fields(data: &Data, base: Value, fields: &[(&Value, Option<&Value>)]) -> Value {
    fields.iter().fold(base, |at, (pos, tp)| {
        let mut args = vec![at, (*pos).clone()];
        args.extend(tp.map(Clone::clone));
        call(data, "OpGetField", args)
    })
}

/// @PLN236 C13 steps 1 and 5 — a `&` link the re-aim mode follows: to an element or a record
/// field of one (`is_amp_link`), or to a vector field (`is_amp_container_link`) or a text
/// field (`is_store_text_link`) of one.  Only a bind [`pure_element_projection`] accepts is
/// recorded, so a link to a whole container is never followed.
pub(super) fn followable_link(function: &Function, v: u16) -> bool {
    function.is_amp_link(v) || function.is_amp_container_link(v) || function.is_store_text_link(v)
}

/// A `&` link to a vector field: the container link flag on a local typed as a vector.
fn followable_vector_field(function: &Function, e: u16) -> bool {
    function.is_amp_container_link(e) && matches!(function.tp(e).base(), Type::Vector(..))
}

/// What a followed link names a kept copy of where a removal takes its element (C14).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Keep {
    /// The removal cannot take the link's element: no copy is written.
    None,
    /// The record the link names: the element, or a record field of one.
    Named,
    /// The element holding the vector or text field the link names; the link then names
    /// that field of the copy.
    Holder,
}

/// @PLN236 C13 steps 1 and 5 (`@FR-B-Disturb`) — may the link `e`, bound by `rhs`, follow a
/// move of `container`'s elements, and what does it keep?  `None`: it is not followed.  A
/// link to a record follows any move; a link to a vector or text field follows one where it
/// is the element's own field, so the element is the record a removal copies, and a link to
/// a text or vector element follows one that keeps no copy.  `takes`: the position a removal
/// takes, `None` for an insert.  Where no copy can be made (a text or vector element), or
/// the copy would own a droppable — which adds a release the author never wrote, a removed
/// element being the author's to release (`@FR-H-Drop-Not`) — the link follows a removal
/// only where the compiler sees it lies elsewhere: both positions constants that differ.
pub(super) fn follows_move(
    function: &Function,
    e: u16,
    rhs: &Value,
    container_tp: Option<&Type>,
    data: &Data,
    takes: Option<&Value>,
) -> Option<Keep> {
    let place = link_place(rhs, data)?;
    let field_link = followable_vector_field(function, e) || function.is_store_text_link(e);
    // The record a kept copy is of, and the keep; `None`: no copy can be made.
    let kept = match function.tp(e).base() {
        Type::Reference(d, _) => Some((*d, Keep::Named)),
        Type::Vector(..) | Type::RefVar(_) if field_link && place.fields.len() == 1 => {
            let Some(Type::Vector(el, _)) = container_tp.map(Type::base) else {
                return None;
            };
            let Type::Reference(d, _) = el.base() else {
                return None;
            };
            Some((*d, Keep::Holder))
        }
        Type::Vector(..) | Type::RefVar(_) if field_link && place.fields.is_empty() => None,
        _ => return None,
    };
    let Some(j) = takes else {
        return Some(Keep::None);
    };
    if let Some((d, keep)) = kept
        && !data.owns_droppable(d)
    {
        return Some(keep);
    }
    match (j.unspan(), place.read.index.unspan()) {
        (Value::Int(j), Value::Int(k)) if *j >= 0 && j != k => Some(Keep::None),
        _ => None,
    }
}

/// The element read `at` made again at index `ix`, in the spelling it came in.
fn element_read_at(data: &Data, at: &ElementRead, ix: Value) -> Value {
    match at.size {
        Some(size) => call(
            data,
            "OpGetVector",
            vec![at.container.clone(), size.clone(), ix],
        ),
        None => call(data, "OpVectorRef", vec![at.container.clone(), ix]),
    }
}

/// The vector a bind names an element of, or a field of one at a constant position:
/// `OpGetVector(c, size, k)` and `OpVectorRef(c, k)` give `c`, and so does a field read above
/// either.
pub(super) fn element_container<'a>(rhs: &'a Value, data: &Data) -> Option<&'a Value> {
    link_place(rhs, data).map(|p| p.read.container)
}

/// Is `rhs` a place reached by field reads and at least one element read, from locals and
/// constants — an element or an in-line field of one, by a projection that reads its place
/// again when it is evaluated again?
fn pure_element_projection(rhs: &Value, data: &Data) -> bool {
    fn pure(v: &Value, data: &Data, elements: &mut u8) -> bool {
        match v.unspan() {
            Value::Var(_) | Value::Int(_) | Value::Long(_) => true,
            Value::Call(d, args) => {
                let name = data.def(*d).name();
                match name {
                    "OpGetVector" | "OpVectorRef" => *elements = elements.saturating_add(1),
                    "OpGetField" => {}
                    _ => return false,
                }
                args.iter().all(|a| pure(a, data, elements))
            }
            _ => false,
        }
    }
    // A read by literal key, as the projection's last step, names its element again by the
    // key after an add that files under another one ([`keyed_follow`]).
    if let Value::Call(_, args) = rhs.unspan()
        && literal_key_read(rhs, data).is_some()
    {
        let mut elements = 0;
        return pure(&args[0], data, &mut elements);
    }
    let mut elements = 0;
    pure(rhs, data, &mut elements) && elements > 0
}

/// @PLN236 C13 steps 1 and 5 — record, for each block under `enclosing`, the block it runs in at
/// most once per run of that one: a block reached through `if` nodes (an arm, or a block in
/// a condition) and spans only.  Anything else on the way — a loop, a call, a set — starts
/// afresh with no enclosing block, so a block it holds has no entry and a move there is never
/// taken for one in the bind's block.
fn block_parents(
    v: &Value,
    enclosing: Option<*const Value>,
    parent: &mut HashMap<*const Value, *const Value>,
) {
    match v {
        Value::Block(b) => {
            let me = std::ptr::from_ref(v);
            if let Some(e) = enclosing {
                parent.insert(me, e);
            }
            for o in &b.operators {
                block_parents(o, Some(me), parent);
            }
        }
        Value::Loop(b) => {
            let me = std::ptr::from_ref(v);
            for o in &b.operators {
                block_parents(o, Some(me), parent);
            }
        }
        Value::If(..) | Value::Span(_) => {
            v.for_each_child(&mut |c| block_parents(c, enclosing, parent))
        }
        _ => v.for_each_child(&mut |c| block_parents(c, None, parent)),
    }
}

fn locals_of(v: &Value) -> Vec<u16> {
    let mut out = Vec::new();
    v.walk(&mut |n| {
        if let Value::Var(x) = n {
            out.push(*x);
        }
    });
    out
}

fn mentions(v: &Value, var: u16) -> bool {
    let mut found = false;
    v.walk(&mut |n| {
        if matches!(n, Value::Var(x) if *x == var) {
            found = true;
        }
    });
    found
}

/// The statements to write into one body, by the address of the statement they go next to.
#[derive(Default)]
struct Plan {
    /// After the statement: `link = projection`.
    after: HashMap<*const Value, Vec<(u16, Value)>>,
    /// Before the statement (a bind): `copy = local`.
    before: HashMap<*const Value, Vec<(u16, u16)>>,
    /// In place of the statement (a followed removal): the fix-up block.
    replace: HashMap<*const Value, Value>,
}

/// Write the plan into `code`.
fn insert_rebinds(code: &mut Value, plan: &Plan) {
    code.for_each_child_mut(&mut |c| insert_rebinds(c, plan));
    let ops = match code {
        Value::Block(b) | Value::Loop(b) => &mut b.operators,
        // A span's statement is its child, which the recursion above has written into.
        Value::Span(_) => return,
        _ => return,
    };
    for o in ops.iter_mut() {
        if let Some(block) = plan
            .replace
            .get(&std::ptr::from_ref(o))
            .or_else(|| plan.replace.get(&std::ptr::from_ref(o.unspan())))
        {
            *o.unspan_mut() = block.clone();
        }
    }
    let mut edits: Vec<(usize, Vec<Value>)> = Vec::new();
    for (k, o) in ops.iter().enumerate() {
        if let Some(binds) = find(&plan.after, o) {
            let sets = binds
                .into_iter()
                .map(|(e, rhs)| Value::Set(e, Box::new(rhs)))
                .collect();
            edits.push((k + 1, sets));
        }
        if let Some(copies) = find(&plan.before, o) {
            let sets = copies
                .into_iter()
                .map(|(c, x)| Value::Set(c, Box::new(Value::Var(x))))
                .collect();
            edits.push((k, sets));
        }
    }
    edits.sort_by_key(|(k, _)| *k);
    for (k, sets) in edits.into_iter().rev() {
        for s in sets.into_iter().rev() {
            ops.insert(k, s);
        }
    }
}

/// The entry of `m` for statement `o`, by its address or its unspanned one.
fn find<T: Clone>(m: &HashMap<*const Value, Vec<T>>, o: &Value) -> Option<Vec<T>> {
    m.get(&std::ptr::from_ref(o))
        .or_else(|| m.get(&std::ptr::from_ref(o.unspan())))
        .cloned()
}

/// `v` with each local `from` read as `to`.
fn renamed(v: &Value, map: &HashMap<u16, u16>) -> Value {
    let mut out = v.clone();
    fn go(n: &mut Value, map: &HashMap<u16, u16>) {
        if let Value::Var(x) = n
            && let Some(to) = map.get(x)
        {
            *x = *to;
        }
        n.for_each_child_mut(&mut |c| go(c, map));
    }
    go(&mut out, map);
    out
}

/// @PLN236 C13 step 5, C14 — the fix-up beside each followed removal, in its place:
///
/// ```text
/// rm = j;  if rm < 0 { rm = rm + len(c) }
/// own_e = rm == ix_e;  if own_e { free keep_e; keep_e = a copy of c[ix_e] }
/// removed = remove(c, rm)
/// if removed && !own_e && rm < ix_e { ix_e = ix_e - 1 }
/// e = if own_e { keep_e } else { c[ix_e] }
/// ```
///
/// with `ix_e = k` written after the link's bind `e = c[k]`.  The keeps are returned: the
/// caller nulls each at the function's entry.
fn removal_fixups(
    data: &mut Data,
    d: u32,
    removals: Vec<RemovalFollow>,
    plan: &mut Plan,
) -> Vec<u16> {
    let mut by_stmt: Vec<(*const Value, Vec<RemovalFollow>)> = Vec::new();
    for r in removals {
        match by_stmt.iter_mut().find(|(s, _)| *s == r.stmt) {
            Some((_, rs)) => rs.push(r),
            None => by_stmt.push((r.stmt, vec![r])),
        }
    }
    let mut keeps = Vec::new();
    for (stmt, links) in by_stmt {
        if links.iter().any(|r| r.insert) {
            insert_fixup(data, d, stmt, &links, plan);
            continue;
        }
        let Some((container, tp, j)) = removal_args(data, d, stmt) else {
            continue;
        };
        let Value::Int(kt) = tp.unspan() else {
            continue;
        };
        let vars = &mut data.definitions[d as usize].variables;
        let n = vars.count();
        let at = Removal {
            container,
            kt: *kt,
            rm: vars.add_temp_var(&format!("__link_rm_{n}"), &crate::data::I32),
            removed: vars.add_temp_var(&format!("__link_removed_{n}"), &Type::Boolean),
        };
        let len = call(data, "OpLengthVector", vec![at.container.clone()]);
        let mut ops = vec![
            v_set(at.rm, j),
            v_if(
                call(data, "OpLtInt", vec![Value::Var(at.rm), Value::Int(0)]),
                v_set(at.rm, call(data, "OpAddInt", vec![Value::Var(at.rm), len])),
                Value::Null,
            ),
        ];
        let mut after = Vec::new();
        for r in links {
            if let Some((before, rebind, keep)) = link_fixup(data, d, &r, &at, plan) {
                ops.extend(before);
                after.extend(rebind);
                keeps.extend(keep);
            }
        }
        let remove = call(
            data,
            "OpRemoveVector",
            vec![at.container.clone(), tp, Value::Var(at.rm)],
        );
        ops.push(v_set(at.removed, remove));
        ops.extend(after);
        plan.replace
            .insert(stmt, v_block(ops, Type::Void, "link follow remove"));
    }
    keeps
}

/// @PLN236 C13 step 1 — the fix-up beside a followed insert, in its place:
///
/// ```text
/// at = j;  if at < 0 { at = at + len(c) }
/// n0 = len(c)
/// { _ins = OpInsertVector(c, size, at, tp); the element's writes }
/// if n0 < len(c) { if at <= ix_e { ix_e = ix_e + 1 } }
/// e = c[ix_e]
/// ```
///
/// with `ix_e = k` written after the link's bind `e = c[k]`.  An index outside `0..=len`
/// inserts nothing (`n0 == len(c)`), and the link keeps its position.  An insert removes no
/// element, so nothing is kept.
fn insert_fixup(
    data: &mut Data,
    d: u32,
    stmt: *const Value,
    links: &[RemovalFollow],
    plan: &mut Plan,
) {
    let Some(mut block) = find_stmt(data, d, stmt) else {
        return;
    };
    let Some(args) = insert_call(&block, data) else {
        return;
    };
    let (container, j) = (args[0].clone(), args[2].clone());
    let vars = &mut data.definitions[d as usize].variables;
    let n = vars.count();
    let at = vars.add_temp_var(&format!("__link_ins_{n}"), &crate::data::I32);
    let n0 = vars.add_temp_var(&format!("__link_len_{n}"), &crate::data::I32);
    if let Value::Block(b) = block.unspan_mut()
        && let Some(Value::Set(_, claim)) = b.operators.first_mut().map(Value::unspan_mut)
        && let Value::Call(_, args) = claim.unspan_mut()
    {
        args[2] = Value::Var(at);
    }
    let len = call(data, "OpLengthVector", vec![container.clone()]);
    let mut ops = vec![
        v_set(at, j),
        v_if(
            call(data, "OpLtInt", vec![Value::Var(at), Value::Int(0)]),
            v_set(
                at,
                call(data, "OpAddInt", vec![Value::Var(at), len.clone()]),
            ),
            Value::Null,
        ),
        v_set(n0, len.clone()),
        block,
    ];
    for r in links {
        let Some(place) = link_place(&r.bind.rhs, data) else {
            continue;
        };
        let (size, k) = (place.read.size.cloned(), place.read.index.clone());
        let link_tp = data.definitions[d as usize].variables.tp(r.link).clone();
        let vars = &mut data.definitions[d as usize].variables;
        let n = vars.count();
        let ix = vars.add_temp_var(&format!("__link_ix_{n}"), &crate::data::I32);
        plan.after.entry(r.bind.at).or_default().push((ix, k));
        let element = element_read_at(
            data,
            &ElementRead {
                container: &container,
                size: size.as_ref(),
                index: &Value::Null,
            },
            Value::Var(ix),
        );
        let element = through_fields(data, element, &place.fields);
        let grown = call(data, "OpLtInt", vec![Value::Var(n0), len.clone()]);
        let at_or_before = call(data, "OpLeInt", vec![Value::Var(at), Value::Var(ix)]);
        let up = v_set(
            ix,
            call(data, "OpAddInt", vec![Value::Var(ix), Value::Int(1)]),
        );
        ops.push(v_if(
            grown,
            v_if(at_or_before, up, Value::Null),
            Value::Null,
        ));
        // A text link is bound again by the bare place call (see `link_fixup`).
        ops.push(if matches!(link_tp.base(), Type::RefVar(_)) {
            v_set(r.link, element)
        } else {
            v_set(
                r.link,
                v_block(vec![element], link_tp, "link follow element"),
            )
        });
    }
    plan.replace
        .insert(stmt, v_block(ops, Type::Void, "link follow insert"));
}

/// The statement `stmt` points at in `d`'s body, cloned: `stmt` points into the body
/// `link_reaims` walked, which is unchanged until `insert_rebinds` writes the plan.
fn find_stmt(data: &Data, d: u32, stmt: *const Value) -> Option<Value> {
    let mut found = None;
    data.definitions[d as usize].code.walk(&mut |n| {
        if found.is_none() && (std::ptr::eq(n, stmt) || std::ptr::eq(n.unspan(), stmt)) {
            found = Some(n.unspan().clone());
        }
    });
    found
}

/// One followed removal: the vector, the element's known type, and the locals holding the
/// position it removes and whether it removed.
struct Removal {
    container: Value,
    kt: i32,
    rm: u16,
    removed: u16,
}

fn call(data: &Data, op: &str, args: Vec<Value>) -> Value {
    Value::Call(data.def_nr(op), args)
}

/// The vector, element type and index of the removal `stmt` (`drop OpRemoveVector(c, tp, j)`):
/// `stmt` points into the body `link_reaims` walked, which is unchanged until
/// `insert_rebinds` writes the plan.
fn removal_args(data: &Data, d: u32, stmt: *const Value) -> Option<(Value, Value, Value)> {
    let mut found = None;
    data.definitions[d as usize].code.walk(&mut |n| {
        if found.is_none()
            && (std::ptr::eq(n, stmt) || std::ptr::eq(n.unspan(), stmt))
            && let Value::Drop(inner) = n.unspan()
            && let Value::Call(_, args) = inner.unspan()
        {
            found = Some((args[0].clone(), args[1].clone(), args[2].clone()));
        }
    });
    found
}

/// A keep's record type, its known type, and the field reads from it to the link's place.
type KeptShape<'p> = (u32, i32, &'p [(&'p Value, Option<&'p Value>)]);

/// What the keep of a followed link holds: `None` for none (`Keep::None`), else its record
/// type, its known type, and the field reads that lead from it to the link's place.  The record
/// the link names (the element, or a record field of one, of the type the last field read
/// gives), or the element holding the vector or text field it names.  `Err`: a shape no keep
/// is written for, so the link is not followed.
fn kept_shape<'p>(
    data: &Data,
    d: u32,
    keep: Keep,
    place: &'p LinkPlace<'p>,
    link_tp: &Type,
    at: &Removal,
) -> Result<Option<KeptShape<'p>>, ()> {
    match keep {
        Keep::None => Ok(None),
        Keep::Named => {
            let Type::Reference(elem, _) = link_tp.base() else {
                return Err(());
            };
            let kt = match place.fields.last() {
                Some((_, Some(Value::Int(t)))) => *t,
                Some(_) => return Err(()),
                None => at.kt,
            };
            Ok(Some((*elem, kt, &[][..])))
        }
        Keep::Holder => {
            let Value::Var(c) = at.container.unspan() else {
                return Err(());
            };
            let Type::Vector(el, _) = data.definitions[d as usize].variables.tp(*c).base() else {
                return Err(());
            };
            let Type::Reference(elem, _) = el.base() else {
                return Err(());
            };
            Ok(Some((*elem, at.kt, place.fields.as_slice())))
        }
    }
}

/// Before a followed removal: `own = rm == ix`, and where it holds, the keep freed and filled
/// with a copy of `source`, a record of known type `kt` (C14).
fn keep_fill(
    data: &Data,
    (keep, own): (u16, u16),
    (rm, ix): (u16, u16),
    source: Value,
    kt: &Value,
) -> Vec<Value> {
    let copy = vec![
        call(data, "OpFreeRef", vec![Value::Var(keep)]),
        call(data, "OpDatabase", vec![Value::Var(keep), kt.clone()]),
        call(
            data,
            "OpCopyRecord",
            vec![source, Value::Var(keep), kt.clone()],
        ),
    ];
    vec![
        v_set(
            own,
            call(data, "OpEqInt", vec![Value::Var(rm), Value::Var(ix)]),
        ),
        v_if(
            Value::Var(own),
            v_block(copy, Type::Void, "link follow keep"),
            Value::Null,
        ),
    ]
}

/// One link's part of the fix-up: what runs before the removal (the keep's copy where the
/// removal takes the link's element), what runs after it (the position one down, the link
/// bound again), and the keep.  `ix = k` goes after the link's bind.
fn link_fixup(
    data: &mut Data,
    d: u32,
    r: &RemovalFollow,
    at: &Removal,
    plan: &mut Plan,
) -> Option<(Vec<Value>, Vec<Value>, Option<u16>)> {
    let place = link_place(&r.bind.rhs, data)?;
    let (size, k) = (place.read.size.cloned(), place.read.index.clone());
    let link_tp = data.definitions[d as usize].variables.tp(r.link).clone();
    let kept = kept_shape(data, d, r.keep, &place, &link_tp, at).ok()?;
    let vars = &mut data.definitions[d as usize].variables;
    let n = vars.count();
    let ix = vars.add_temp_var(&format!("__link_ix_{n}"), &crate::data::I32);
    plan.after.entry(r.bind.at).or_default().push((ix, k));
    let element = element_read_at(
        data,
        &ElementRead {
            container: &at.container,
            size: size.as_ref(),
            index: &Value::Null,
        },
        Value::Var(ix),
    );
    let element = through_fields(data, element, &place.fields);
    let shift = v_set(
        ix,
        call(data, "OpMinInt", vec![Value::Var(ix), Value::Int(1)]),
    );
    let lies_before = call(data, "OpLtInt", vec![Value::Var(at.rm), Value::Var(ix)]);
    // A `Set` of a text link re-points it only where its value is the place call itself
    // (`view_walk::link_set_repoints`, which the interpreter asks too); any other value is a
    // write through it.  So a text link is bound again by the bare call, in each arm.
    let text = matches!(link_tp.base(), Type::RefVar(_));
    let bind = |to: Value, name: &'static str| {
        if text {
            v_set(r.link, to)
        } else {
            v_set(r.link, v_block(vec![to], link_tp.clone(), name))
        }
    };
    let Some((elem, kept_kt, outer)) = kept else {
        let after = vec![
            v_if(
                Value::Var(at.removed),
                v_if(lies_before, shift, Value::Null),
                Value::Null,
            ),
            bind(element, "link follow element"),
        ];
        return Some((Vec::new(), after, None));
    };
    let vars = &mut data.definitions[d as usize].variables;
    let own = vars.add_temp_var(&format!("__link_own_{n}"), &Type::Boolean);
    let keep = vars.add_temp_var(
        &format!("__link_keep_{n}"),
        &Type::Reference(elem, crate::data::Deps::none()),
    );
    let kt = Value::Int(kept_kt);
    // The record copied: the one the link names, or the element holding its field.
    let source = if outer.is_empty() {
        element.clone()
    } else {
        element_read_at(
            data,
            &ElementRead {
                container: &at.container,
                size: size.as_ref(),
                index: &Value::Null,
            },
            Value::Var(ix),
        )
    };
    let before = keep_fill(data, (keep, own), (at.rm, ix), source, &kt);
    let kept_record = call(
        data,
        "OpGetField",
        vec![Value::Var(keep), Value::Int(0), kt],
    );
    let kept = through_fields(data, kept_record, outer);
    let after = vec![
        v_if(
            Value::Var(at.removed),
            v_if(
                Value::Var(own),
                Value::Null,
                v_if(lies_before, shift, Value::Null),
            ),
            Value::Null,
        ),
        if text {
            v_if(
                Value::Var(own),
                bind(kept, "link follow kept"),
                bind(element, "link follow element"),
            )
        } else {
            let to = v_if(
                Value::Var(own),
                v_block(vec![kept], link_tp.clone(), "link follow kept"),
                v_block(vec![element], link_tp.clone(), "link follow element"),
            );
            v_set(r.link, to)
        },
    ];
    Some((before, after, Some(keep)))
}

/// `LOFT_NO_LINK_REAIM=1` leaves every link a growth ends refused, as before @C191.
pub(crate) fn enabled() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_LINK_REAIM").is_some())
}

/// @C191 — re-bind each `&` element link after the growths in its own frame that leave it
/// naming its element, on the parser's bodies before the refusal reads them.
pub(crate) fn rewrite_program(data: &mut Data, database: &crate::database::Stores) {
    if !enabled() {
        return;
    }
    let candidates: Vec<u32> = (0..data.definitions())
        .filter(|&d| {
            let def = data.def(d);
            matches!(def.def_type, crate::data::DefType::Function)
                && !def.variables.done
                && !matches!(def.code, Value::Null)
                && (0..def.variables.count()).any(|v| followable_link(&def.variables, v))
        })
        .collect();
    if candidates.is_empty() {
        return;
    }
    let _param_writes = crate::parser::param_writes_summary(data);
    let _written_params = crate::use_analysis::written_params_summary(data);
    let removed = super::disturbance::removed_params_map(data);
    let disturbed = crate::keys::callee_disturb_enabled()
        .then(|| super::disturbance::disturbed_params_map(data, Some(database)));
    type Found = (Vec<Rebind>, Vec<RemovalFollow>);
    let mut plans: Vec<(u32, Found)> = Vec::new();
    for d in candidates {
        crate::data::checkpoint_def("parse/reshape-refusals/element-links", data, d);
        let def = data.def(d);
        let found = super::view_walk::ViewWalk::link_reaims(
            &def.code,
            &def.variables,
            data,
            &removed,
            disturbed.as_ref(),
            database,
            def.position.line,
        );
        if !found.0.is_empty() || !found.1.is_empty() {
            plans.push((d, found));
        }
    }
    for (d, (found, removals)) in plans {
        let mut plan = Plan::default();
        let keeps = removal_fixups(data, d, removals, &mut plan);
        // One copy per bind and local, shared by every re-bind of that bind.
        let mut copies: HashMap<(*const Value, u16), u16> = HashMap::new();
        for r in found {
            let mut map = HashMap::new();
            for &x in &r.bind.saved {
                let c = *copies.entry((r.bind.at, x)).or_insert_with(|| {
                    let vars = &mut data.definitions[d as usize].variables;
                    let tp = vars.tp(x).clone();
                    let c = vars.add_temp_var(&format!("__link_at_{x}_{}", vars.count()), &tp);
                    plan.before.entry(r.bind.at).or_default().push((c, x));
                    c
                });
                map.insert(x, c);
            }
            let rhs = renamed(&r.bind.rhs, &map);
            plan.after.entry(r.after).or_default().push((r.link, rhs));
        }
        let mut code = std::mem::replace(&mut data.definitions[d as usize].code, Value::Null);
        insert_rebinds(&mut code, &plan);
        // Each keep is null from the function's entry, so its release at the end is
        // unconditional whether a removal filled it or not.
        if let Value::Block(b) = code.unspan_mut() {
            for k in keeps.into_iter().rev() {
                b.operators.insert(0, v_set(k, Value::Null));
            }
        }
        data.definitions[d as usize].code = code;
    }
}
