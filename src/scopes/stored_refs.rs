// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-H-RefHome` — a record a stored `reference<T>` names lives as long as the store of its
//! holder.  The record's home is the variable that holds it: a local, or the compiler's
//! temporary for a literal or a call result.  A home lasts for the block that assigned it, so
//! a temporary assigned in a loop body lasts one pass.  Three routes reach a holder that lives
//! longer:
//!
//! - the WRITE itself, into a parameter, a variable of an enclosing block, or a record that
//!   lives in one (`h.r = items[1]` with `h` a parameter);
//! - a COPY of a holder into such a place (`out.hs += [h]`): the copy carries the reference;
//! - a CALL whose callee stores a reference to one argument's record into another argument
//!   (`fn set(h: H, p: Bag) { h.r = p.items[0] }`), checked at the call site, where the two
//!   arguments' lifetimes are known.  The callee's half is a summary per function, closed over
//!   the functions it calls.
//!
//! [`Walk::resolve`] keeps such a home where it can: a named local held from an enclosing block
//! has its store moved out to that block ([`Hoist`]; a refill of it in a loop removes the
//! records it held, so a reference still naming one reads null); a literal, a call result or a
//! refilled local's own record is built in the holder's store ([`Place`]); a record a
//! parameter's fixed place names is copied into the parameter's store before its home is freed
//! ([`Evacuation`]).  Every other case is refused where it is written.
//!
//! A record reached through another stored reference (`h.r = g.r`) has a home this frame
//! cannot see, and is not judged.

mod answer;
mod ended_reads;
mod kept_answers;

pub use kept_answers::keep_answers;

use super::reshape_refusals::ReshapeRefusal;
use crate::data::{Data, DefType, Deps, Type, Value};
use crate::database::{Parts, Stores};
use crate::fxhash::FxHashMap as HashMap;
use crate::fxhash::FxHashSet as HashSet;
use crate::variables::Function;

/// A callee stores a reference to a record of argument `home` into argument `holder` — each
/// the argument's position at a call site, not the parameter's variable number; `root` when
/// it names the argument's own record rather than one inside it.
/// `carried` when the callee copies the references argument `home` CARRIES into `holder`
/// (`fn put(o: Bag, v: vector<H>) { o.items = v }`): the call site judges the holds its own
/// argument carries, not the argument's record.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ParamPair {
    holder: u16,
    home: u16,
    field: String,
    root: bool,
    carried: bool,
}

/// A store that moves out to the block of a holder that outlives it: `owner` (the variable
/// owning the store) of function `d_nr` lives in block `block`, the walk's block numbering.
/// `insert` when it is assigned deeper: a null-init goes in front of statement `stmt` of that
/// block, so the scope pass scopes the store there.
pub struct Hoist {
    pub d_nr: u32,
    pub owner: u16,
    pub block: u32,
    pub stmt: usize,
    pub insert: bool,
}

/// A record built where its holder lives: the value of reference write number `site` of
/// function `d_nr` (the walk's order of `OpSetDbRef`s) fills `home`, the compiler's
/// temporary for a literal or the buffer a call result is delivered in.  The record is
/// claimed in the store of `host`, the holder's root, so it lasts as long as that store.
pub struct Place {
    pub d_nr: u32,
    pub site: usize,
    pub home: u16,
    pub host: u16,
    /// For a call result: the callee's buffer argument and the record type it builds.
    pub call: Option<(usize, u16)>,
    /// A named local's own record (`p = P {…}; h.r = p`): every mint of `home` in the
    /// function is claimed in `host`'s store, and `home` borrows it.
    pub own: bool,
    /// The holder's block path: holders of one own record must share it.
    lasts: Vec<u32>,
    /// The refusal this placement replaces, kept for a conflict between two of them.
    refusal: Option<ReshapeRefusal>,
}

/// A record copied out of its home before the home's store is freed: the reference at byte
/// `fld` of parameter `holder` of function `d_nr` may name a record of the store `owner`
/// owns, so every free of `owner` is preceded by `OpEvacuate(holder, fld, owner, tp)`.
pub struct Evacuation {
    pub d_nr: u32,
    pub holder: u16,
    pub fld: u16,
    pub home: u16,
    pub owners: Vec<u16>,
    pub tp: u16,
    /// The holder is an answer of the function: of those, one leaves and the others end.
    answer: bool,
    /// The refusal this copy-out replaces, kept for a conflict between two of them.
    refusal: Option<ReshapeRefusal>,
}

/// `@FR-H-RefHome`, `@FR-H-Removed` — a null written into a named local whose record the
/// reference at byte `fld` of `holder` may name (`Parser::referenced_record_write`): the local's
/// store goes with the null, so before it a reference that still names the record is set to
/// null, which is what it reads after a removal.  `ordinal` numbers the null's
/// `home_remove` block among those of function `d_nr`, in walk order.
pub struct HomeRemoval {
    pub d_nr: u32,
    pub ordinal: usize,
    pub holder: u16,
    pub fld: u16,
    pub home: u16,
}

/// What the analysis finds: the writes it refuses, and the stores it moves out, the records
/// it places and the records it copies out instead.
#[derive(Default)]
pub struct StoredRefs {
    pub refusals: Vec<ReshapeRefusal>,
    pub hoists: Vec<Hoist>,
    pub places: Vec<Place>,
    pub evacuations: Vec<Evacuation>,
    pub removals: Vec<HomeRemoval>,
    /// Every local whose store holds a record some stored reference names, however long
    /// the holder lasts: the hold's home and every variable its deps reach, per function.
    /// A rewrite that moves such a store's records elsewhere moves them out from under the
    /// reference (`@FR-H-RefHome`, loft#2118).
    pub named: Vec<(u32, u16)>,
    /// Those of `named` that hold a copy of a place (`Walk::holds_a_copy`).
    pub copies: Vec<(u32, u16)>,
}

/// How a hold whose home ends before its holder is kept: the home's store moved out to the
/// holder's block, the record built in the holder's store, or not at all.
enum Resolution {
    Hoist,
    Place(Place),
    Evacuate(Evacuation),
    Refuse,
}

/// The reference write a hold reaches its holder by: its number in walk order and the value
/// written.  A copy or a callee's link has none, and only a write can be lowered in place.
#[derive(Clone, Copy)]
struct Site<'v> {
    ordinal: usize,
    value: &'v Value,
}

/// Does the program declare a `reference<T>` field?  The standard library's record of one link
/// (`LentPart`) is not asked: no source writes one, and the lists of them are made after the
/// homes are judged (`lent_parts`), so a program with no other field has nothing to judge.
fn stores_references(data: &Data, database: &Stores) -> bool {
    let link = data.source_nr(crate::data::STD_SOURCE, "LentPart");
    database.has_reference_fields(if link == u32::MAX {
        u16::MAX
    } else {
        data.def(link).known_type()
    })
}

/// Every stored-reference write, copy or call in the program whose holder outlives the
/// record's home: the home moved out to the holder's block, or the write refused.
#[must_use]
pub fn stored_reference_homes(data: &Data, database: &Stores) -> StoredRefs {
    if crate::keys::ref_home_disabled() || !stores_references(data, database) {
        return StoredRefs::default();
    }
    crate::timeout::checkpoint_phase("parse/stored-reference-homes");
    // Summarise callee write-through parameters once over the whole call graph (loft#2620),
    // as `scopes::check` does: `Walk::call_writes` asks `params_written_through` at every
    // call site passing a local record, which otherwise re-walks the transitive call graph
    // from an empty memo per call.
    let _written_params = crate::use_analysis::written_params_summary_lazy(data);
    let (functions, pairs) = param_pairs(data, database);
    let mut out = StoredRefs::default();
    for &d in &functions {
        crate::data::checkpoint_def("parse/stored-reference-homes", data, d);
        run(data, database, d, &pairs, &mut out);
    }
    one_host_per_own_record(&mut out);
    one_holder_per_copied_home(&mut out);
    out
}

/// The functions with a body here, and every function's callee summary, closed over calls: a
/// function that hands its own parameters to a callee which links them links them too.  A
/// function placed from its header (@PLN249) starts from what its header says.
fn param_pairs(data: &Data, database: &Stores) -> (Vec<u32>, HashMap<u32, Vec<ParamPair>>) {
    let functions: Vec<u32> = (0..data.definitions())
        .filter(|&d| {
            let def = data.def(d);
            let def_body = data.body(d);
            matches!(def.def_type, DefType::Function) && !matches!(def_body.code, Value::Null)
        })
        .collect();
    let mut pairs: HashMap<u32, Vec<ParamPair>> = HashMap::default();
    for &d in &data.bodied_elsewhere {
        if let Some(Some(text)) = super::placed_fact(data, d, super::FACT_STORED_PAIRS) {
            pairs.insert(d, decode_pairs(text));
        }
    }
    loop {
        let mut changed = false;
        for &d in &functions {
            crate::data::checkpoint_def("parse/stored-reference-homes", data, d);
            let mut scratch = StoredRefs::default();
            let found = run(data, database, d, &pairs, &mut scratch);
            let entry = pairs.entry(d).or_default();
            for p in found {
                if !entry.contains(&p) {
                    entry.push(p);
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    // A function's pairs are a set: held sorted, every build reads them in one order, the
    // order the fixpoint found them in being the walk's and not the program's.  A header
    // carries them in that order too, so the edit of another body never moves its `@api`.
    for ps in pairs.values_mut() {
        ps.sort();
    }
    (functions, pairs)
}

/// The callee summaries as a header carries them, per function with a body: one pair per
/// entry, `holder,home,root,carried,field`, entries apart by a space.
pub(super) fn pair_facts(data: &Data, database: &Stores) -> std::collections::HashMap<u32, String> {
    if crate::keys::ref_home_disabled() || !stores_references(data, database) {
        return std::collections::HashMap::new();
    }
    let (functions, pairs) = param_pairs(data, database);
    functions
        .into_iter()
        .filter_map(|d| {
            let ps = pairs.get(&d).filter(|ps| !ps.is_empty())?;
            let text: Vec<String> = ps
                .iter()
                .map(|p| {
                    format!(
                        "{},{},{},{},{}",
                        p.holder,
                        p.home,
                        u8::from(p.root),
                        u8::from(p.carried),
                        p.field
                    )
                })
                .collect();
            Some((d, text.join(" ")))
        })
        .collect()
}

fn decode_pairs(text: &str) -> Vec<ParamPair> {
    text.split(' ')
        .filter_map(|e| {
            let mut f = e.splitn(5, ',');
            Some(ParamPair {
                holder: f.next()?.parse().ok()?,
                home: f.next()?.parse().ok()?,
                root: f.next()? == "1",
                carried: f.next()? == "1",
                field: f.next()?.to_string(),
            })
        })
        .collect()
}

/// A home copied out to two different holders is refused: the two may live in different
/// stores of the caller, and then each would name a copy of its own, where before the copy
/// a write through one showed through the other.  Two answers of the function are no conflict:
/// an exit hands up one of them.
fn one_holder_per_copied_home(out: &mut StoredRefs) {
    let mut holder_of: HashMap<(u32, u16), (u16, bool)> = HashMap::default();
    let mut conflicted: Vec<(u32, u16)> = Vec::new();
    for e in &out.evacuations {
        let key = (e.d_nr, e.home);
        match holder_of.get(&key) {
            None => {
                holder_of.insert(key, (e.holder, e.answer));
            }
            Some((h, answer)) if *h != e.holder && !(*answer && e.answer) => conflicted.push(key),
            Some(_) => {}
        }
    }
    let mut kept = Vec::new();
    let mut reported: Vec<(u32, u16)> = Vec::new();
    for mut e in std::mem::take(&mut out.evacuations) {
        let key = (e.d_nr, e.home);
        if conflicted.contains(&key) {
            // One refusal per home: the holder that differs from the first.
            if holder_of[&key].0 != e.holder && !reported.contains(&key) {
                reported.push(key);
                out.refusals.extend(e.refusal.take());
            }
        } else {
            kept.push(e);
        }
    }
    out.evacuations = kept;
}

/// `@FR-H-RefHome`, after the scope pass: every free of a copied-out home's owner
/// (`OpFreeRef(owner)`, `OpFreeRefIfDistinct(owner, _)`) is preceded by the copy-out of each
/// reference that may name one of its records, `OpEvacuate(holder, fld, owner, tp)`.  At
/// run time the copy is made only when the reference still names a record of that store.
///
/// The scope pass may have put the copy an owner holds (`@FR-B-Copy`) in a store of another name:
/// an arm's temporary (`q = h.l[0]!`), a list's backing, the value a choice made in one arm.  The
/// free of each store the owner's values may lie in is one to stand before.
pub fn insert_evacuations(data: &mut Data, d_nr: u32) {
    let vars = &data.body(d_nr).variables;
    let mut evacuations = vars.ref_evacuations().to_vec();
    if evacuations.is_empty() {
        return;
    }
    let mut lies_in: HashMap<u16, Vec<u16>> = HashMap::default();
    data.body(d_nr).code().walk(&mut |n| {
        if let Value::Set(v, rhs) = n {
            let mut tails = Vec::new();
            super::witness::value_tails(rhs, &mut tails);
            for tail in tails {
                tail.walk(&mut |x| {
                    if let Value::Var(x) = x {
                        lies_in.entry(*v).or_default().push(*x);
                    }
                });
            }
        }
    });
    let mut next = 0;
    while let Some(&[holder, fld, owner, tp]) = evacuations.get(next) {
        next += 1;
        let values = lies_in.get(&owner).into_iter().flatten().copied();
        for d in vars.tp(owner).depend().into_iter().chain(values) {
            let behind = [holder, fld, d, tp];
            if d < vars.count() && !vars.is_argument(d) && !evacuations.contains(&behind) {
                evacuations.push(behind);
            }
        }
    }
    let ops = EvacOps {
        free_ref: data.def_nr("OpFreeRef"),
        free_distinct: data.def_nr("OpFreeRefIfDistinct"),
        evacuate: data.def_nr("OpEvacuate"),
        get_db_ref: data.def_nr("OpGetDbRef"),
        distinct: data.def_nr("OpDistinctStore"),
        drops: (0..data.definitions())
            .filter(|&d| data.is_drop_function(d))
            .collect(),
        hooked: evacuations
            .iter()
            .map(|e| e[2])
            .filter(|&o| {
                vars.tp(o)
                    .base()
                    .heap_def_nr()
                    .is_some_and(|td| data.drop_cascade_nr(td) != u32::MAX)
            })
            .collect(),
    };
    visit_evacuations(&mut data.bodies[d_nr as usize].code, &evacuations, &ops);
}

/// The operations [`insert_evacuations`] writes and reads.
struct EvacOps {
    free_ref: u32,
    free_distinct: u32,
    evacuate: u32,
    get_db_ref: u32,
    distinct: u32,
    /// Every `OpDrop` / `OpDropAll` / `OpDropAllExcept` of the program.
    drops: Vec<u32>,
    /// The owners whose record has a hook to run.
    hooked: Vec<u16>,
}

fn visit_evacuations(node: &mut Value, evs: &[[u16; 4]], ops: &EvacOps) {
    if let Some(operators) = statements(node) {
        let mut i = 0;
        while i < operators.len() {
            let owner = freed_owner(&operators[i], ops);
            if i > 0
                && let Some(o) = owner
            {
                keep_moved_undropped(&mut operators[i - 1], o, evs, ops);
            }
            visit_evacuations(&mut operators[i], evs, ops);
            let mut before = Vec::new();
            if let Some(owner) = owner {
                let mine: Vec<[u16; 4]> = evs.iter().copied().filter(|e| e[2] == owner).collect();
                for [holder, fld, o, tp] in &mine {
                    before.push(Value::Call(
                        ops.evacuate,
                        vec![
                            Value::Var(*holder),
                            Value::Int(i32::from(*fld)),
                            Value::Var(*o),
                            Value::Int(i32::from(*tp)),
                        ],
                    ));
                }
            }
            let n = before.len();
            operators.splice(i..i, before);
            i += n + 1;
        }
        return;
    }
    // A release under a test (`if OpDistinctStore(p, buf) OpFreeRef(p)`) stands in no list: it
    // gets one, so the copy-out runs where the release does.
    // `@FR-H-Drop` — not for a record with a hook: the next pass of a loop may displace the copy
    // from its holder, which then has nothing that leads to it and runs no hook.
    if let Value::If(_, then, other) = node {
        for arm in [then, other] {
            if freed_owner(arm, ops)
                .is_some_and(|o| !ops.hooked.contains(&o) && evs.iter().any(|e| e[2] == o))
            {
                let free = std::mem::replace(&mut **arm, Value::Null);
                **arm = Value::Insert(vec![free]);
            }
        }
    }
    node.for_each_child_mut(&mut |c| visit_evacuations(c, evs, ops));
}

/// loft#2597 — an evacuated record moves to the holder, whose scope-exit cascade runs its hooks
/// and releases it: where `stmt` is `owner`'s `OpDrop` before its release, it is guarded with
/// [`not_evacuated`] so the drop runs only when no holder took the record.
fn keep_moved_undropped(stmt: &mut Value, owner: u16, evs: &[[u16; 4]], ops: &EvacOps) {
    if evs.iter().any(|e| e[2] == owner) && drops_var(stmt, owner, &ops.drops) {
        let drop = std::mem::replace(stmt, Value::Null);
        *stmt = evs
            .iter()
            .filter(|e| e[2] == owner)
            .fold(drop, |stmt, [holder, fld, o, _]| {
                not_evacuated(stmt, *holder, *fld, *o, ops)
            });
    }
}

/// The variable whose store `stmt` releases, where `stmt` is such a release.
fn freed_owner(stmt: &Value, ops: &EvacOps) -> Option<u16> {
    match stmt.unspan() {
        Value::Call(d, args) if *d == ops.free_ref || *d == ops.free_distinct => {
            match args.first().map(Value::unspan) {
                Some(Value::Var(o)) => Some(*o),
                _ => None,
            }
        }
        _ => None,
    }
}

/// `@FR-H-RefHome`, `@FR-H-Removed` — put each [`HomeRemoval`] of a function in front of the
/// null in its `home_remove` block: the holder's reference is set to null, which is what it
/// reads after a removal, before the null frees the home's store.  The walk proved the field
/// names the home's record or null there (`Walk::resolve_nulls`), so no test runs.
pub fn insert_home_removals(data: &Data, code: &mut Value, removals: &[&HomeRemoval]) {
    struct Ops {
        set_db_ref: u32,
        null_ref: u32,
    }
    fn visit(node: &mut Value, seen: &mut usize, removals: &[&HomeRemoval], ops: &Ops) {
        if let Value::Block(b) = node
            && b.name == crate::parser::Parser::HOME_REMOVE
        {
            let clears: Vec<Value> = removals
                .iter()
                .filter(|r| r.ordinal == *seen)
                .map(|r| {
                    Value::Call(
                        ops.set_db_ref,
                        vec![
                            Value::Var(r.holder),
                            Value::Int(i32::from(r.fld)),
                            Value::Call(ops.null_ref, vec![]),
                        ],
                    )
                })
                .collect();
            *seen += 1;
            b.operators.splice(0..0, clears);
            return;
        }
        node.for_each_child_mut(&mut |c| visit(c, seen, removals, ops));
    }
    let ops = Ops {
        set_db_ref: data.def_nr("OpSetDbRef"),
        null_ref: data.def_nr("OpNullRefSentinel"),
    };
    let mut seen = 0;
    visit(code, &mut seen, removals, &ops);
}

/// Does `stmt` call a drop hook on `owner` itself (`t_3Tex_OpDrop(owner)`, within the guards a
/// scope exit wraps it in)?  Any other statement answers no, which keeps the drop as it was.
fn drops_var(stmt: &Value, owner: u16, drops: &[u32]) -> bool {
    stmt.any_node(&mut |n| {
        matches!(n, Value::Call(d, args) if drops.contains(d)
            && matches!(args.first().map(Value::unspan), Some(Value::Var(v)) if *v == owner))
    })
}

/// `stmt`, run only where `OpEvacuate(holder, fld, owner, _)` copies nothing: the holder's
/// field names a record of another store, or the holder lies in the owner's own store (the
/// two conditions `Stores::evacuate` copies under, negated).
fn not_evacuated(stmt: Value, holder: u16, fld: u16, owner: u16, ops: &EvacOps) -> Value {
    let target = Value::Call(
        ops.get_db_ref,
        vec![Value::Var(holder), Value::Int(i32::from(fld))],
    );
    let elsewhere = Value::Call(ops.distinct, vec![target, Value::Var(owner)]);
    let holder_apart = Value::Call(ops.distinct, vec![Value::Var(holder), Value::Var(owner)]);
    Value::If(
        Box::new(elsewhere),
        Box::new(stmt.clone()),
        Box::new(Value::If(
            Box::new(holder_apart),
            Box::new(Value::Null),
            Box::new(stmt),
        )),
    )
}

/// A named local's own record is claimed in ONE holder's store, whichever holders name it:
/// the first one's, when every holder lives in the same block, so none outlives the store
/// the record lives in.  Holders of different blocks keep their refusals.
fn one_host_per_own_record(out: &mut StoredRefs) {
    let mut first: HashMap<(u32, u16), (u16, Vec<u32>)> = HashMap::default();
    let mut conflicted: Vec<(u32, u16)> = Vec::new();
    let mut reported: Vec<(u32, u16)> = Vec::new();
    for p in out.places.iter().filter(|p| p.own) {
        let key = (p.d_nr, p.home);
        match first.get(&key) {
            None => {
                first.insert(key, (p.host, p.lasts.clone()));
            }
            Some((_, lasts)) if *lasts != p.lasts => conflicted.push(key),
            Some(_) => {}
        }
    }
    let mut kept = Vec::new();
    for mut p in std::mem::take(&mut out.places) {
        if p.own {
            let key = (p.d_nr, p.home);
            if conflicted.contains(&key) {
                // One refusal per record: the holder whose block differs from the first's.
                if p.lasts != first[&key].1 && !reported.contains(&key) {
                    reported.push(key);
                    out.refusals.extend(p.refusal.take());
                }
                continue;
            }
            p.host = first[&key].0;
        }
        kept.push(p);
    }
    out.places = kept;
}

/// Put each hoist's null-init in front of its statement, numbering blocks as [`Walk`] does.
pub fn insert_hoists(code: &mut Value, hoists: &[&Hoist]) {
    fn visit(node: &mut Value, next: &mut u32, hoists: &[&Hoist]) {
        match node.unspan_mut() {
            Value::Block(b) | Value::Loop(b) => {
                let id = *next;
                *next += 1;
                for op in &mut b.operators {
                    visit(op, next, hoists);
                }
                let mut here: Vec<&&Hoist> = hoists.iter().filter(|h| h.block == id).collect();
                here.sort_by_key(|h| std::cmp::Reverse(h.stmt));
                for h in here {
                    b.operators
                        .insert(h.stmt, Value::Set(h.owner, Box::new(Value::Null)));
                }
            }
            other => other.for_each_child_mut(&mut |c| visit(c, next, hoists)),
        }
    }
    visit(code, &mut 0, hoists);
}

/// The operators [`apply_places`] reads and writes, by definition number.
pub struct PlaceOps {
    pub set_db_ref: u32,
    pub database: u32,
    pub place_record: u32,
}

/// Build each placed record in its holder's store.  `places` pairs a [`Place`] with the fresh
/// variable that takes its record: in the value of reference write `site` (numbered as
/// [`Walk`] numbers them, in post-order), the mint `OpDatabase(home, tp)` becomes
/// `fresh = OpPlaceRecord(host, tp)`, and every read of `home` there reads `fresh`.  A fresh
/// variable, because the temporary may serve another literal of the function that is not
/// placed; it is typed as a borrow of the host, so no free is ever emitted for it — a free
/// releases a whole store, and this record lives in the holder's.
pub fn apply_places(
    function: &mut Function,
    code: &mut Value,
    places: &[(&Place, u16, Type)],
    ops: &PlaceOps,
) {
    fn visit(
        node: &mut Value,
        next: &mut usize,
        places: &[(&Place, u16, Type)],
        ops: &PlaceOps,
        before: &mut Vec<Value>,
    ) {
        // A call's buffer is claimed by a statement of its own, in front of the statement
        // holding the write: every statement list takes the claims its statements raise.
        if let Some(operators) = statements(node) {
            let mut i = 0;
            while i < operators.len() {
                let mut here = Vec::new();
                visit(&mut operators[i], next, places, ops, &mut here);
                let n = here.len();
                operators.splice(i..i, here);
                i += n + 1;
            }
            return;
        }
        node.for_each_child_mut(&mut |c| visit(c, next, places, ops, before));
        let Value::Call(d, args) = node else {
            return;
        };
        if *d != ops.set_db_ref || args.len() != 3 {
            return;
        }
        let site = *next;
        *next += 1;
        let Some((place, fresh, _)) = places.iter().find(|(p, _, _)| p.site == site) else {
            return;
        };
        if place.own {
            return;
        }
        match place.call {
            None => place_in(&mut args[2], place, *fresh, ops),
            Some((idx, record)) => {
                if let Value::Call(_, cargs) = args[2].unspan_mut() {
                    cargs[idx] = Value::Var(*fresh);
                    let claim = Value::Call(
                        ops.place_record,
                        vec![Value::Var(place.host), Value::Int(i32::from(record))],
                    );
                    before.push(Value::Set(*fresh, Box::new(claim)));
                }
            }
        }
    }
    for (place, fresh, _) in places {
        if place.call.is_some() {
            function.mark_place_buffer(*fresh);
        }
    }
    visit(code, &mut 0, places, ops, &mut Vec::new());
    for (place, _, _) in places.iter().filter(|(p, _, _)| p.own) {
        claim_every_mint(code, place, ops);
    }
}

/// A named local's own record: every `OpDatabase(home, tp)` of the function becomes
/// `home = OpPlaceRecord(host, tp)`.
fn claim_every_mint(node: &mut Value, place: &Place, ops: &PlaceOps) {
    if let Value::Call(d, args) = node
        && *d == ops.database
        && args.len() == 2
        && matches!(args[0].unspan(), Value::Var(w) if *w == place.home)
    {
        let claim = Value::Call(
            ops.place_record,
            vec![Value::Var(place.host), args[1].clone()],
        );
        *node = Value::Set(place.home, Box::new(claim));
        return;
    }
    node.for_each_child_mut(&mut |c| claim_every_mint(c, place, ops));
}

/// `@FR-H-RefHome`, after the scope pass: a variable bound to a call that was handed a place
/// buffer (`x = mk(…, __place_N)`, the scope pass's lift of the call) holds the record claimed
/// in the holder's store, and the frees the pass emitted for it — `OpFreeRef(x)`,
/// `OpFreeRefIfDistinct(x, _)` — would release that whole store.  They go.  Nothing else
/// names such a variable: the write the call feeds is its one use.
pub fn keep_placed_results(data: &mut Data, d_nr: u32) {
    let def_body = data.body(d_nr);
    let function = &def_body.variables;
    if !(0..function.count()).any(|v| function.is_place_buffer(v)) {
        return;
    }
    let mut bound: Vec<u16> = Vec::new();
    def_body.code.walk(&mut |n| {
        if let Value::Set(x, rhs) = n
            && let Value::Call(_, args) = rhs.unspan()
            && args
                .iter()
                .any(|a| matches!(a.unspan(), Value::Var(p) if function.is_place_buffer(*p)))
        {
            bound.push(*x);
        }
    });
    if bound.is_empty() {
        return;
    }
    let free_ref = data.def_nr("OpFreeRef");
    let free_distinct = data.def_nr("OpFreeRefIfDistinct");
    let is_free = |op: &Value| {
        matches!(op.unspan(), Value::Call(d, args)
            if (*d == free_ref || *d == free_distinct)
                && matches!(args.first().map(Value::unspan), Some(Value::Var(x)) if bound.contains(x)))
    };
    fn strip(node: &mut Value, is_free: &dyn Fn(&Value) -> bool) {
        if let Some(operators) = statements(node) {
            operators.retain(|op| !is_free(op));
        }
        node.for_each_child_mut(&mut |c| strip(c, is_free));
    }
    strip(&mut data.bodies[d_nr as usize].code, &is_free);
}

/// The statement list of a block, a loop body or a spliced list.
fn statements(node: &mut Value) -> Option<&mut Vec<Value>> {
    match node.unspan_mut() {
        Value::Block(b) | Value::Loop(b) => Some(&mut b.operators),
        Value::Insert(ops) => Some(ops),
        _ => None,
    }
}

/// `tp` as a borrow of `host`'s store: a record type's deps name the host, its nullability
/// kept.  Anything else is no record a placement claims, and stays as it is.
#[must_use]
pub fn borrowing(tp: &Type, host: u16) -> Type {
    match tp {
        Type::Optional(inner) => Type::Optional(Box::new(borrowing(inner, host))),
        Type::Reference(k, _) => Type::Reference(*k, Deps::frame1(host)),
        other => other.clone(),
    }
}

fn place_in(value: &mut Value, place: &Place, fresh: u16, ops: &PlaceOps) {
    let Value::Block(b) = value.unspan_mut() else {
        return;
    };
    b.result = borrowing(&b.result, place.host);
    let Some(at) = mint_at(b, place.home, |d| d == ops.database) else {
        return;
    };
    for op in &mut b.operators {
        rename(op, place.home, fresh);
    }
    if let Value::Call(_, args) = b.operators[at].unspan() {
        let mint = Value::Call(
            ops.place_record,
            vec![Value::Var(place.host), args[1].clone()],
        );
        b.operators[at] = Value::Set(fresh, Box::new(mint));
    }
}

/// The statement of a literal's block that mints `home` (`OpDatabase(home, tp)`), when only
/// line marks and `home`'s own null-init come before it.
fn mint_at(b: &crate::data::Block, home: u16, is_database: impl Fn(u32) -> bool) -> Option<usize> {
    for (i, op) in b.operators.iter().enumerate() {
        match op.unspan() {
            Value::Line(_) => {}
            Value::Set(v, n) if *v == home && matches!(n.unspan(), Value::Null) => {}
            Value::Call(d, args)
                if is_database(*d)
                    && args.len() == 2
                    && matches!(args[0].unspan(), Value::Var(w) if *w == home) =>
            {
                return Some(i);
            }
            _ => return None,
        }
    }
    None
}

/// Every mention of variable `from` in `node` becomes `to`.  A literal's block names its
/// temporary only as a value or an assignment target.
fn rename(node: &mut Value, from: u16, to: u16) {
    match node.unspan_mut() {
        Value::Var(v) | Value::Set(v, _) if *v == from => *v = to,
        _ => {}
    }
    node.for_each_child_mut(&mut |c| rename(c, from, to));
}

/// Does the write at `w` run whenever the node at `n` runs, before it: it sits in an earlier
/// statement of a block `n` is in, and only in blocks that always run (no `if` arm, no loop).
fn dominates(w: &Pos, n: &Pos, loops: &[u32]) -> bool {
    let Some(j) = w.iter().zip(n.iter()).position(|(a, b)| a != b) else {
        return false;
    };
    w[j].0 == n[j].0
        && w[j].1 < n[j].1
        && w[j + 1..]
            .iter()
            .all(|(b, _)| *b < ARM_IDS && !loops.contains(b))
}

/// `if` arms count down from `u32::MAX`; a block's id is far below.
const ARM_IDS: u32 = u32::MAX / 2;

/// An operation that only reads its record argument `i`, or writes through it where the walk
/// logs the write: every other one may keep a second name for it.
fn known_op(name: &str, i: usize) -> bool {
    if name == "OpSetDbRef" {
        return i < 2;
    }
    name.starts_with("OpGet")
        || name.starts_with("OpSet")
        || name.starts_with("OpConvBool")
        || name.starts_with("OpFormat")
        || matches!(
            name,
            "OpEqRef"
                | "OpNeRef"
                | "OpFreeRef"
                | "OpDatabase"
                | "OpCopyRecord"
                | "OpRefIsNull"
                | "OpNot"
        )
}

fn run(
    data: &Data,
    database: &Stores,
    d_nr: u32,
    pairs: &HashMap<u32, Vec<ParamPair>>,
    out: &mut StoredRefs,
) -> Vec<ParamPair> {
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    let mut walk = Walk {
        data,
        database,
        d_nr,
        function: &def_body.variables,
        file: def.position.file.to_string(),
        pairs,
        path: Vec::new(),
        stmt_at: Vec::new(),
        next_block: 0,
        loops: Vec::new(),
        first_set: HashMap::default(),
        last_set: HashMap::default(),
        last_order: HashMap::default(),
        staged: HashMap::default(),
        replaced: None,
        copying: None,
        made_in: HashMap::default(),
        binds: std::cell::OnceCell::new(),
        plain: std::cell::OnceCell::new(),
        fn_values: std::cell::OnceCell::new(),
        assignments: 0,
        assigned_at: HashMap::default(),
        holds: HashMap::default(),
        work_buffers: answer::work_buffers(def, def_body),
        own_buffers: answer::own_buffers(data, def_body),
        found: Vec::new(),
        writes: 0,
        home_removes: 0,
        pos: Vec::new(),
        next_arm: u32::MAX,
        events: 0,
        place_writes: Vec::new(),
        strays: Vec::new(),
        beside: HashMap::default(),
        placed: HashSet::default(),
        home_nulls: Vec::new(),
        aliased: HashSet::default(),
        out,
    };
    walk.node(&def_body.code, def.position.line);
    walk.answer(&def_body.code, def.position.line);
    walk.resolve_nulls(&def_body.code);
    walk.found
}

/// A record a holder's reference names: its home's variable and how long that lasts, or the
/// parameter whose record it is (`param`), whose home is the caller's.  `root` when the
/// record is the home's own (`h.r = p`) rather than one inside it (`h.r = items[0]`).
#[derive(Clone, PartialEq)]
struct Hold {
    home: u16,
    home_path: Vec<u32>,
    param: Option<u16>,
    field: String,
    root: bool,
    /// Where the reference sits when that is a fixed place: a variable and the byte offset in
    /// its record.  Kept through a copy of the whole variable into another fixed place.
    at: Option<(u16, u16)>,
    /// The record type the reference names, `u16::MAX` when not known.
    target: u16,
    /// For a hold kept by an evacuation: the home's own block path.  Until the walk leaves
    /// that block the holder still names the home's record — the copy-out runs at the home's
    /// free — so a copy of the holder taken there carries a reference with the home's life.
    evacuated_from: Option<Vec<u32>>,
    /// For a parameter's hold: the references parameter `param` carries were copied, not a
    /// reference to its record made ([`ParamPair::carried`]).
    carried: bool,
    /// The variable whose store the record was built in or copied into: it lasts as long as that.
    kept_in: Option<u16>,
    /// `home` took over an answer that holds this reference to a record of its own.
    own: bool,
    /// The function parameter that answered it, where only the caller knows whether the answer holds
    /// one ([`Walk::asked_of_caller`]).
    answered_by: Option<u16>,
}

/// How long a place lasts: past this frame (a parameter's), or for a block path.
enum Life {
    Caller(u16),
    Block(Vec<u32>),
}

/// Where a node runs: per enclosing block or `if` arm, its id and the statement index in it.
type Pos = Vec<(u32, usize)>;

/// A value a write leaves in a reference field: a record of a local, null, or anything else.
#[derive(Clone, Copy, PartialEq)]
enum Wrote {
    Home(u16),
    Null,
    Other,
}

/// A write that may change a reference field of a variable's record (`@FR-H-Removed`): a field
/// write, a whole assignment, a record copied in, or a call that may write through it.
struct PlaceWrite {
    holder: u16,
    /// The bytes of the holder's record it writes: `from..to`.
    from: u16,
    to: u16,
    values: Vec<Wrote>,
    /// It writes whenever its statement runs (a callee's write may not happen).
    sure: bool,
    at: Pos,
    order: usize,
}

/// A local's record written into a place that is no variable's field.
struct StrayWrite {
    homes: Vec<u16>,
    at: Pos,
    order: usize,
}

/// A null written into a referenced home local.
struct HomeNull {
    ordinal: usize,
    home: u16,
    at: Pos,
    path: Vec<u32>,
    order: usize,
    line: u32,
}

struct Walk<'a> {
    data: &'a Data,
    database: &'a Stores,
    d_nr: u32,
    function: &'a Function,
    file: String,
    pairs: &'a HashMap<u32, Vec<ParamPair>>,
    /// The blocks enclosing the current node, outermost first.
    path: Vec<u32>,
    /// Per block of `path`, the statement of it the current node is in.
    stmt_at: Vec<usize>,
    next_block: u32,
    /// The blocks that are loop bodies: a value assigned in one lasts a pass.
    loops: Vec<u32>,
    /// The block path of each variable's first assignment: where it is declared.
    first_set: HashMap<u16, Vec<u32>>,
    /// The block path of each variable's latest assignment: where its current value began.
    last_set: HashMap<u16, Vec<u32>>,
    /// The order of each variable's latest assignment among all assignments walked so far:
    /// which of two variables took its current value last.
    last_order: HashMap<u16, usize>,
    /// A temp a stored reference was staged in, with the value it was bound to
    /// (`Parser::stage_reference`): the reference written from it is any that value answers.
    staged: HashMap<u16, Value>,
    /// The local whose reference the statement being walked writes anew, with the temporaries
    /// that are refilled nowhere but in that statement ([`Self::refilled_with`]).
    replaced: Option<(u16, Vec<u16>)>,
    /// The value being copied over a whole variable or a fixed place of one, for
    /// [`Walk::read_once_ended`].
    copying: Option<ended_reads::Copied>,
    /// The variable a list literal's element was made in (`_elm_1 = OpNewRecord(k, …)`).  A
    /// literal a function answers is built in its return buffer, while the element's type still
    /// names the temporary the literal was written for.
    made_in: HashMap<u16, u16>,
    /// Per variable, the variables its values are places of ([`Self::viewed`]), read once.
    binds: std::cell::OnceCell<HashMap<u16, Option<Vec<u16>>>>,
    /// [`Self::plain_binds`], worked out at the first question.
    plain: std::cell::OnceCell<HashMap<u16, bool>>,
    /// What the function values of this body can hold ([`answer`]), read once.
    fn_values: std::cell::OnceCell<answer::FnValues>,
    /// The assignments walked so far.
    assignments: usize,
    /// The block of each of them, per variable.
    assigned_at: HashMap<u16, Vec<Vec<u32>>>,
    /// The references each local holder carries, for the copies made of it.
    holds: HashMap<u16, Vec<Hold>>,
    /// The parameters that are WORK buffers, handed down through a recursive group: no part of
    /// the answer, so what is written into one is a local's.
    work_buffers: HashSet<u16>,
    /// The locals a call builds its answer in: each has a store of its own, also where joining
    /// the arms of a choice gave it the dependencies of the other arm.
    own_buffers: HashSet<u16>,
    /// This function's own summary: references it stores between its parameters.
    found: Vec<ParamPair>,
    /// The reference writes (`OpSetDbRef`) met so far: a [`Place`] names its write by this.
    writes: usize,
    /// The `home_remove` blocks met so far: a [`HomeRemoval`] names its block by this.
    home_removes: usize,
    /// Where the current node runs: per enclosing block or `if` arm, its id and the statement.
    pos: Pos,
    /// The id the next `if` arm takes, counted down so it never meets a block's.
    next_arm: u32,
    /// The writes and nulls met so far, in walk order.
    events: usize,
    /// Every write that may change a reference field of a variable's record.
    place_writes: Vec<PlaceWrite>,
    /// The writes of a local's record into a place that is not a variable's field.
    strays: Vec<StrayWrite>,
    /// Per holder, the records that end together with it and can be built in its store, with the
    /// field that names each: used when the holder leaves the function (`leaving_with`).
    beside: HashMap<u16, Vec<(String, Place)>>,
    /// The records of `beside` that were placed, for another exit that answers the same holder.
    placed: HashSet<(u16, u16)>,
    /// The nulls written into referenced home locals (the parser's `home_remove` blocks).
    home_nulls: Vec<HomeNull>,
    /// The locals whose record a reference names: as a holder, another name reaches it.
    aliased: HashSet<u16>,
    out: &'a mut StoredRefs,
}

impl Walk<'_> {
    /// `v = rhs`: the value of `v` begins here, and a record copied in brings its references.
    fn set(&mut self, v: u16, rhs: &Value, line: u32) {
        let around = self.replaced.take();
        let homes = self.refilled_with(v, rhs);
        self.node(rhs, line);
        self.replaced = (!homes.is_empty()).then_some((v, homes));
        let around_copy = self.copying.replace(ended_reads::Copied::whole(rhs));
        self.bring(v, rhs, line);
        self.copying = around_copy;
        self.replaced = around;
    }

    /// The references `v = rhs` brings into `v`, once `rhs` is walked.
    fn bring(&mut self, v: u16, rhs: &Value, line: u32) {
        // `v = f(…, v)`, `v` the buffer `f` delivers in: its value began at the call, which
        // has written into it by now.
        if self.delivered_in(rhs) != Some(v) {
            self.assigned(v);
        }
        if matches!(self.function.tp(v).base(), Type::Reference(_, _)) {
            let wrote = if self.is_null(rhs) {
                Wrote::Null
            } else {
                Wrote::Other
            };
            self.log_write(v, 0, u16::MAX, vec![wrote], true);
        }
        for arm in answer::arms(rhs) {
            self.bring_arm(v, arm, line);
        }
    }

    /// [`Self::bring`] for one value `rhs` may be.
    fn bring_arm(&mut self, v: u16, rhs: &Value, line: u32) {
        if self.copies_whole(v, rhs) {
            self.copy(rhs, &Value::Var(v), line);
        }
        // `k = id(h)` with a callee answering its argument: `k` carries what `h` does.
        // A callee that answers its argument on one path only (`if c { h } else { H { … } }`)
        // brings what its fresh result holds as well.
        let refused = self.out.refusals.len();
        // One that answers in its own buffer (`fn relay(i) -> Bag { lit(i) }`) copies nothing:
        // the bind takes the buffer over.
        let buffer = self.delivered_in(rhs);
        for a in self.answered_args(rhs) {
            if buffer.is_none_or(|b| *a.unspan() != Value::Var(b)) {
                self.copy(a, &Value::Var(v), line);
            }
        }
        if self.out.refusals.len() == refused {
            self.view_bind(v, rhs, line);
        }
    }

    /// `h = t` between two records, or two enum values, copies `t` into `h`, references and all.
    fn copies_whole(&self, v: u16, rhs: &Value) -> bool {
        let record = |v: u16| {
            matches!(
                self.function.tp(v).base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            )
        };
        // @FR-O-Proxy asks copy — whether `h` is a copy of its own: one with deps views its source.
        matches!(rhs.unspan(), Value::Var(w) if record(v) && record(*w))
            && self.function.tp(v).depend().is_empty()
            && self.delivers(rhs, 0).is_none()
    }

    /// `@FR-H-RefHome` — `k = xs[0]!` views a holder and `k = cp(h)` takes the record a call
    /// built in its return buffer: `k` carries what that holder does, for as long as `k` lasts.
    /// A buffer's value ends with the loop pass, while a `k` declared outside the loop is read
    /// after it.
    fn view_bind(&mut self, v: u16, rhs: &Value, line: u32) {
        let fresh = matches!(rhs.unspan(), Value::Call(d, _)
            if !self.data.def(*d).name().starts_with("Op"));
        // A value with no reference in it (`q = b.point`) carries none.
        if !crate::data::type_holds_stored_ref(self.data, self.function.tp(v)) {
            return;
        }
        let own = self.function_value_own(rhs);
        let through = self.function_value_holds(rhs);
        if !(own.is_empty() && through.is_empty())
            && let Some(lasts) = self.holder_life(v)
        {
            if self.keep_own(v, &lasts, rhs, true, own, line) && !through.is_empty() {
                self.carry(v, &lasts, through, "", false, None, line);
            }
            return;
        }
        // A field read out of a record that ends here is copied: `k` has no deps to say where
        // its references came from.  The copy stands in the value (`k = f(h).h`), or in a
        // temporary that is the tail of a block (`k = Bag { h: h }.h`).
        let copied = matches!(
            rhs.unspan(),
            Value::Block(_) | Value::Insert(_) | Value::Call(..)
        );
        // @FR-O-Proxy asks oracle — whether `k` views anything: with an empty list a plain bind
        // names no holder to carry over.  Nothing is freed here.
        let taken = self.delivers(rhs, 0);
        if !fresh && !copied && taken.is_none() && self.function.tp(v).depend().is_empty() {
            return;
        }
        let mut views: Vec<u16> = Vec::new();
        for viewed in self.sources(rhs) {
            if viewed != v
                && let Ok(vars) = self.chain(viewed)
            {
                views.extend(vars);
            }
        }
        // A field at a fixed place (`k = b.h`) brings the references of that field alone, each at
        // its own offset, so a later `k.doc = o` replaces the one it brought.
        let field = self.fixed_place(rhs).zip(
            self.record_type(rhs)
                .map(|t| self.database.size(t))
                .filter(|&size| size > 0),
        );
        let mut holds: Vec<Hold> = Vec::new();
        for w in views.into_iter().filter(|&w| w != v) {
            for hold in self.holds.get(&w).into_iter().flatten() {
                let at = match (field, hold.at) {
                    (Some(((r, off), size)), Some((hv, a))) if hv == r => {
                        if a < off || a >= off.saturating_add(size) {
                            continue;
                        }
                        Some((v, a - off))
                    }
                    _ => None,
                };
                let mut hold = Hold { at, ..hold.clone() };
                // `b = made()` takes the whole answer over, and with it the records in it.
                if taken == Some(hold.home)
                    && let Some(own) = self.taken_over(v, &hold)
                {
                    hold = own;
                }
                if !holds.contains(&hold) {
                    holds.push(hold);
                }
            }
        }
        if let Some(lasts) = self.holder_life(v)
            && !holds.is_empty()
        {
            // A callee that answers in its buffer under its own name hands `v` the record itself.
            let buffer = self.delivered_in(rhs).map(Value::Var);
            let direct = buffer.is_some_and(|b| self.answered_args(rhs).contains(&&b));
            self.carry(v, &lasts, holds, "", direct, None, line);
        }
    }

    /// The callee fills the return buffer it is handed: the buffer's value begins at the call,
    /// once per pass in a loop — before what the call writes into it, which a later assignment
    /// would otherwise forget.
    fn buffers_begin(&mut self, args: &[Value]) {
        for a in args {
            if let Value::Var(w) = a.unspan()
                && self.function.label(*w).starts_with("__ref")
            {
                self.assigned(*w);
            }
        }
    }

    fn node(&mut self, code: &Value, line: u32) {
        if let Some(v) = self.assigns(code.unspan()) {
            self.assigned_at
                .entry(v)
                .or_default()
                .push(self.path.clone());
        }
        match code.unspan() {
            Value::Block(b) | Value::Loop(b) => {
                if matches!(code.unspan(), Value::Block(_))
                    && b.name == crate::parser::Parser::HOME_REMOVE
                {
                    self.home_removal(b, line);
                }
                if matches!(code.unspan(), Value::Loop(_)) {
                    self.loops.push(self.next_block);
                }
                self.path.push(self.next_block);
                self.stmt_at.push(0);
                self.pos.push((self.next_block, 0));
                self.next_block += 1;
                let mut cur = line;
                for (i, s) in b.operators.iter().enumerate() {
                    if let Some(at) = self.stmt_at.last_mut() {
                        *at = i;
                    }
                    if let Some(at) = self.pos.last_mut() {
                        at.1 = i;
                    }
                    if let Value::Line(n) = s.unspan() {
                        cur = *n;
                    }
                    self.node(s, cur);
                }
                self.stmt_at.pop();
                self.path.pop();
                self.pos.pop();
            }
            Value::Insert(ops) => self.stmts(ops, line),
            Value::If(test, yes, no) => {
                self.node(test, line);
                self.arms(yes, no, line);
            }
            Value::Set(v, rhs) => {
                self.note_origin(*v, rhs);
                self.set(*v, rhs, line);
            }
            Value::Return(value) => {
                self.node(value, line);
                self.answer(value, line);
            }
            Value::CallRef(f, args) => {
                for a in args {
                    self.node(a, line);
                }
                self.function_value_stores(*f, args, line);
            }
            Value::Call(d, args) => {
                for a in args {
                    self.node(a, line);
                }
                let name = self.data.def(*d).name();
                match name {
                    // A record minted into a temporary: the temporary's value begins here.
                    "OpDatabase" => {
                        if let Some(Value::Var(w)) = args.first().map(Value::unspan) {
                            self.assigned(*w);
                            self.log_write(*w, 0, u16::MAX, vec![Wrote::Null], true);
                        }
                    }
                    "OpSetDbRef" if args.len() == 3 => {
                        self.reference_write(args, line);
                    }
                    "OpCopyRecord" if args.len() == 3 => {
                        self.copy_over(&args[0], &args[1], line);
                    }
                    // A whole collection copied into another — `out.items = v`, `out.items +=
                    // v`, a keyed `out.m = m` — carries the references its elements hold, as a
                    // record copy does: the elements are copied, the records they name are not.
                    "OpAppendVector" if args.len() == 3 => self.copy(&args[1], &args[0], line),
                    "OpReplaceVector" if args.len() == 3 => {
                        self.copy_over(&args[1], &args[0], line);
                    }
                    "OpReplaceKeyed" if args.len() == 3 => {
                        self.copy_over(&args[0], &args[1], line);
                    }
                    _ if !name.starts_with("Op") => {
                        self.buffers_begin(args);
                        self.call_writes(*d, args);
                        self.call(*d, args, line);
                    }
                    _ => {}
                }
            }
            other => other.for_each_child(&mut |c| self.node(c, line)),
        }
    }

    /// Each arm runs on some paths only: it gets a place of its own in `pos`.  After them a holder
    /// may hold what either arm left it: a value given anew in the second arm (a choice of literals
    /// fills one temporary) drops only its own.
    fn arms(&mut self, yes: &Value, no: &Value, line: u32) {
        let mut left: Vec<(u16, Hold)> = Vec::new();
        for (arm, first) in [(yes, true), (no, false)] {
            self.pos.push((self.next_arm, 0));
            self.next_arm -= 1;
            self.node(arm, line);
            self.pos.pop();
            if first && !super::insert_free::expr_ends_in_return(arm) {
                for (&v, holds) in &self.holds {
                    left.extend(holds.iter().map(|h| (v, h.clone())));
                }
            }
        }
        for (v, hold) in left {
            let known = self.holds.entry(v).or_default();
            if !known.contains(&hold) {
                known.push(hold);
            }
        }
    }

    /// Where `v`'s value comes from: the place a hidden alias stands for, or the holder a new
    /// element is made in.
    fn note_origin(&mut self, v: u16, rhs: &Value) {
        if let Value::Call(d, args) = rhs.unspan()
            && self.data.def(*d).name() == "OpRefAlias"
            && self.hidden(v)
            && let [source] = args.as_slice()
        {
            self.staged.insert(v, source.clone());
        }
        if let Value::Call(d, args) = rhs.unspan()
            && self.data.def(*d).name() == "OpNewRecord"
            && let Some(within) = args.first().and_then(|a| self.root(a))
        {
            self.made_in.insert(v, within);
        }
    }

    /// A stored reference written into a field: `OpSetDbRef(holder, byte, value)`.
    fn reference_write(&mut self, args: &[Value], line: u32) {
        self.writes += 1;
        let site = Site {
            ordinal: self.writes - 1,
            value: &args[2],
        };
        let around = self.replaced.take();
        if let Value::Var(v) = args[0].unspan() {
            let homes = self.refilled_with(*v, &args[2]);
            self.replaced = (!homes.is_empty()).then_some((*v, homes));
        }
        let around_copy = self.copying.take();
        self.copying = self
            .root(&args[0])
            .and_then(|h| self.written_ref(&args[0], &args[1], h, &args[2]));
        self.write(&args[0], &args[1], site, line);
        self.copying = around_copy;
        self.replaced = around;
    }

    fn stmts(&mut self, stmts: &[Value], line: u32) {
        let mut cur = line;
        for s in stmts {
            if let Value::Line(n) = s.unspan() {
                cur = *n;
            }
            self.node(s, cur);
        }
    }

    /// `@FR-H-RefHome` — the temporaries whose record `v = value`, or `v.r = value`, in a loop
    /// may leave in `v` although the next pass refills them: that pass runs the same
    /// statement, which writes the reference anew.  So it holds for a temporary filled nowhere
    /// else, for a record built in it (`xs[i]?`, `xs[i] ?? P { … }`: what a call answered is
    /// released at the end of the pass), and only while nothing reads the old reference after the refill: neither the
    /// value itself nor another name.
    fn refilled_with(&self, v: u16, value: &Value) -> Vec<u16> {
        if self.hidden(v)
            || self.function.is_argument(v)
            || !self.owned_record(v)
            || !self.path.iter().any(|b| self.loops.contains(b))
            || !crate::data::type_holds_stored_ref(self.data, self.function.tp(v))
        {
            return Vec::new();
        }
        let mut leaves = false;
        value.walk(&mut |n| {
            leaves |= matches!(n, Value::Return(_) | Value::Break(_) | Value::Continue(_));
        });
        // `v = f(v, …)`: the callee is handed the old value, so its body is asked.
        let kept = match value.unspan() {
            Value::Call(d, args) if !self.data.def(*d).name().starts_with("Op") => {
                let callee_body = self.data.body(*d);
                let params = callee_body.variables.arguments();
                args.iter().enumerate().any(|(i, a)| match a.unspan() {
                    Value::Var(w) if *w == v => !params
                        .get(i)
                        .is_some_and(|&p| self.reads_values(callee_body.code(), p, false, None)),
                    _ => !self.reads_values(a, v, false, None),
                })
            }
            other => !self.reads_values(other, v, false, None),
        };
        let code = self.data.body(self.d_nr).code();
        if leaves || kept || !self.reads_values(code, v, true, Some(value)) {
            return Vec::new();
        }
        let fills = |code: &Value, home: u16| {
            let mut n = 0usize;
            code.walk(&mut |x| match x {
                Value::Var(w) if *w == home => n += 1,
                Value::Set(w, r) if *w == home && !matches!(r.unspan(), Value::Null) => n += 1,
                _ => {}
            });
            n
        };
        let mut homes: Vec<u16> = Vec::new();
        value.walk(&mut |n| {
            if let Value::Var(w) = n
                && self.hidden(*w)
                && !homes.contains(w)
            {
                homes.push(*w);
            }
        });
        homes.retain(|&w| self.only_literal_mints(w) && fills(code, w) == fills(value, w));
        homes
    }

    /// [`Self::copy`] of `src` over the whole of `dst`: where `dst` is a fixed place, the
    /// references it held are gone.
    fn copy_over(&mut self, src: &Value, dst: &Value, line: u32) {
        let around = self.copying.take();
        self.copying = self
            .fixed_place(dst)
            .map(|_| ended_reads::Copied::whole(src));
        self.copy(src, dst, line);
        self.copying = around;
    }

    /// Is `place` a record reached from `v` through its fields and references (`v.h.doc`)?
    fn reached_from(&self, place: &Value, v: u16) -> bool {
        match place.unspan() {
            Value::Call(g, from) if !from.is_empty() => {
                matches!(self.data.def(*g).name(), "OpGetDbRef" | "OpGetField")
                    && (matches!(from[0].unspan(), Value::Var(w) if *w == v)
                        || self.reached_from(&from[0], v))
            }
            _ => false,
        }
    }

    /// Does `node` read `v` for plain values only, so that no other name gets a reference of
    /// it?  With `through`, a value may be read through such a reference (`v.r.n`).  `skip` is
    /// the assignment being judged.  A call reads values when it answers no record and no other
    /// argument can hold a reference.  A use this does not know answers no, which can only refuse.
    fn reads_values(&self, node: &Value, v: u16, through: bool, skip: Option<&Value>) -> bool {
        let is_v = |n: &Value| matches!(n.unspan(), Value::Var(w) if *w == v);
        match node.unspan() {
            Value::Var(w) => *w != v,
            Value::Set(w, rhs)
                if *w == v && skip.is_some_and(|s| std::ptr::eq(s, rhs.as_ref())) =>
            {
                true
            }
            Value::Call(d, args) => {
                let def = self.data.def(*d);
                let plain = !matches!(
                    def.returned().base(),
                    Type::Reference(..) | Type::Vector(..) | Type::Enum(_, true, _)
                ) && !crate::data::type_holds_stored_ref(self.data, def.returned());
                args.iter().enumerate().all(|(i, a)| {
                    let read = if is_v(a) {
                        true
                    } else if through && self.reached_from(a, v) {
                        plain
                    } else {
                        return self.reads_values(a, v, through, skip);
                    };
                    read && if def.name().starts_with("Op") {
                        i == 0 && plain && def.name() != "OpCopyRecord" && known_op(def.name(), i)
                    } else {
                        through
                            && plain
                            && def.attributes().iter().enumerate().all(|(o, other)| {
                                o == i
                                    || !crate::data::type_holds_stored_ref(
                                        self.data,
                                        &other.typedef,
                                    )
                            })
                    }
                })
            }
            other => {
                let mut ok = true;
                other.for_each_child(&mut |c| ok &= self.reads_values(c, v, through, skip));
                ok
            }
        }
    }

    /// A null written into a referenced home local (the parser's `home_remove` block): kept
    /// until the walk has seen every write, for [`Self::resolve_nulls`].
    fn home_removal(&mut self, b: &crate::data::Block, line: u32) {
        let ordinal = self.home_removes;
        self.home_removes += 1;
        let Some(home) = b.operators.iter().find_map(|o| match o.unspan() {
            Value::Set(v, _) => Some(*v),
            _ => None,
        }) else {
            return;
        };
        let order = self.event();
        self.home_nulls.push(HomeNull {
            ordinal,
            home,
            at: self.pos.clone(),
            path: self.path.clone(),
            order,
            line,
        });
    }

    fn event(&mut self) -> usize {
        self.events += 1;
        self.events
    }

    fn log_write(&mut self, holder: u16, from: u16, to: u16, values: Vec<Wrote>, sure: bool) {
        for v in &values {
            if let Wrote::Home(h) = v {
                self.aliased.insert(*h);
            }
        }
        let order = self.event();
        self.place_writes.push(PlaceWrite {
            holder,
            from,
            to,
            values,
            sure,
            at: self.pos.clone(),
            order,
        });
    }

    fn log_stray(&mut self, values: &[Wrote]) {
        let homes: Vec<u16> = values
            .iter()
            .filter_map(|v| match v {
                Wrote::Home(h) => Some(*h),
                _ => None,
            })
            .collect();
        if homes.is_empty() {
            return;
        }
        for h in &homes {
            self.aliased.insert(*h);
        }
        let order = self.event();
        self.strays.push(StrayWrite {
            homes,
            at: self.pos.clone(),
            order,
        });
    }

    fn is_null(&self, value: &Value) -> bool {
        match value.unspan() {
            Value::Null => true,
            Value::Call(d, _) => self.data.def(*d).name() == "OpNullRefSentinel",
            _ => false,
        }
    }

    /// What a reference write leaves in its field: the local whose record it names, null,
    /// or a record of anything else.  `h.r = g.r` may name any record `g` holds.
    fn wrote(&self, value: &Value) -> Vec<Wrote> {
        let mut all: Vec<Wrote> = Vec::new();
        for v in self.answers(value) {
            all.extend(self.wrote_by(&v));
        }
        all
    }

    fn wrote_by(&self, value: &Value) -> Vec<Wrote> {
        if self.is_null(value) {
            return vec![Wrote::Null];
        }
        if let Some(src) = self.reference_read(value) {
            let mut v: Vec<Wrote> = self
                .holds_of(src)
                .iter()
                .map(|h| Wrote::Home(h.home))
                .collect();
            v.push(Wrote::Other);
            return v;
        }
        match self.home(value) {
            Some(h) if !self.function.is_argument(h) => vec![Wrote::Home(h)],
            _ => vec![Wrote::Other],
        }
    }

    /// A call that may write through an argument rooted at a local record: any reference field
    /// of it may change, to a record the callee links there (its [`ParamPair`]s) or another.
    fn call_writes(&mut self, callee: u32, args: &[Value]) {
        let def_body = self.data.body(callee);
        let params = def_body.variables.arguments();
        let mut written: Option<std::collections::HashSet<u16>> = None;
        for (i, a) in args.iter().enumerate() {
            let Some(h) = self.root(a) else { continue };
            if !matches!(self.function.tp(h).base(), Type::Reference(_, _)) {
                continue;
            }
            let Some(&param) = params.get(i) else {
                continue;
            };
            let by_ref = matches!(def_body.variables.tp(param).base(), Type::RefVar(_));
            let written = written.get_or_insert_with(|| {
                crate::use_analysis::params_written_through(self.data, callee)
                    .into_iter()
                    .collect()
            });
            if !by_ref && !written.contains(&param) {
                continue;
            }
            let mut values = vec![Wrote::Other];
            if let Some(links) = self.pairs.get(&callee) {
                for link in links.iter().filter(|l| l.holder as usize == i) {
                    let Some(home) = args.get(link.home as usize).and_then(|m| self.home(m)) else {
                        continue;
                    };
                    if link.carried {
                        // The references the argument carries, copied in.
                        for hold in self.holds_of(home) {
                            if hold.param.is_none() {
                                values.push(Wrote::Home(hold.home));
                            }
                        }
                    } else {
                        values.push(Wrote::Home(home));
                    }
                }
            }
            self.log_write(h, 0, u16::MAX, values, false);
        }
    }

    /// `@FR-H-RefHome`, `@FR-H-Removed` — decide, for each null written into a referenced home
    /// local, which reference fields it clears, with no test at run time.  A field is cleared
    /// where every value it can hold at the null is the home's record or null; it is left where
    /// none is the home's record; a field that may hold either, or a reference at no fixed
    /// place, refuses the null.  The values are [`Self::values_at`]'s.
    fn resolve_nulls(&mut self, code: &Value) {
        let nulls = std::mem::take(&mut self.home_nulls);
        let mut opaque: HashMap<u16, bool> = HashMap::default();
        for n in &nulls {
            let p = n.home;
            let reaches = |at: &Pos, order: usize, from: Option<&Pos>| {
                order < n.order || self.in_loop_around(at, &n.at, from)
            };
            let name = self.function.name(p).to_string();
            let stray = self
                .strays
                .iter()
                .any(|s| s.homes.contains(&p) && reaches(&s.at, s.order, None))
                || self.place_writes.iter().any(|w| {
                    w.to != w.from + 1
                        && w.values.contains(&Wrote::Home(p))
                        && reaches(&w.at, w.order, None)
                });
            if stray {
                self.refuse(
                    n.line,
                    format!(
                        "`{name} = null` frees the record a stored reference names, and that \
                         reference is not a field of a variable here, so it cannot be told: set \
                         the reference to another record first, or write a new value into \
                         `{name}` instead of null"
                    ),
                );
                continue;
            }
            let mut places: Vec<(u16, u16)> = self
                .place_writes
                .iter()
                .filter(|w| w.to == w.from + 1 && w.values.contains(&Wrote::Home(p)))
                .map(|w| (w.holder, w.from))
                .collect();
            places.sort_unstable();
            places.dedup();
            let mut found = Vec::new();
            let mut mixed = None;
            for (h, f) in places {
                if h == p || !self.live_at(h, &n.path) {
                    continue;
                }
                let mut values = self.values_at(h, f, n);
                if *opaque
                    .entry(h)
                    .or_insert_with(|| self.opaque_holder(h, code))
                {
                    values.push(Wrote::Other);
                }
                if !values.contains(&Wrote::Home(p)) {
                    continue;
                }
                if values
                    .iter()
                    .all(|v| *v == Wrote::Home(p) || *v == Wrote::Null)
                {
                    found.push(HomeRemoval {
                        d_nr: self.d_nr,
                        ordinal: n.ordinal,
                        holder: h,
                        fld: f,
                        home: p,
                    });
                } else {
                    mixed = Some(h);
                }
            }
            if let Some(h) = mixed {
                let holder = self.function.name(h).to_string();
                self.refuse(
                    n.line,
                    format!(
                        "`{name} = null` ends the record `{holder}` may name, but by then \
                         `{holder}` may name another record (set on another path, or through \
                         another name), so the null cannot tell whether to clear it: set the \
                         reference in `{holder}` on every path before the null, or write a new \
                         value into `{name}` instead of null"
                    ),
                );
                continue;
            }
            self.out.removals.extend(found);
        }
    }

    /// The values field `f` of `h` can hold where null `n` runs: the latest write that always
    /// runs before it (or anything, without one), every write after that, and every write in
    /// a loop around the null that write is not in.
    fn values_at(&self, h: u16, f: u16, n: &HomeNull) -> Vec<Wrote> {
        let writes: Vec<&PlaceWrite> = self
            .place_writes
            .iter()
            .filter(|w| w.holder == h && w.from <= f && f < w.to)
            .collect();
        let last = writes
            .iter()
            .filter(|w| w.sure && w.order < n.order && dominates(&w.at, &n.at, &self.loops))
            .max_by_key(|w| w.order);
        let mut values = last.map_or(vec![Wrote::Other], |w| w.values.clone());
        for w in &writes {
            if last.is_some_and(|l| l.order == w.order) {
                continue;
            }
            let after = last.is_none_or(|l| w.order > l.order);
            if (after && w.order < n.order)
                || self.in_loop_around(&w.at, &n.at, last.map(|l| &l.at))
            {
                values.extend(w.values.iter().copied());
            }
        }
        values
    }

    /// Is the write at `at` inside a loop around the null at `null` that the null's deciding
    /// write (`from`) is not in: a later pass runs it before the null.
    fn in_loop_around(&self, at: &Pos, null: &Pos, from: Option<&Pos>) -> bool {
        null.iter().any(|(l, _)| {
            self.loops.contains(l)
                && from.is_none_or(|f| !f.iter().any(|(b, _)| b == l))
                && at.iter().any(|(b, _)| b == l)
        })
    }

    /// Is `h` still a variable where the null runs: a parameter, or declared in a block the
    /// null is in.
    fn live_at(&self, h: u16, path: &[u32]) -> bool {
        self.function.is_argument(h) || self.first_set.get(&h).is_some_and(|p| path.starts_with(p))
    }

    /// Can a holder's record change where the walk does not see it: another name reaches it
    /// (a link, a stored reference, a capture), it may be null, or an operation the walk does
    /// not read takes it.
    fn opaque_holder(&self, h: u16, code: &Value) -> bool {
        self.aliased.contains(&h)
            || matches!(self.function.tp(h), Type::Optional(_))
            || !self.uses_known(code, h, true)
    }

    /// Is every use of `h` in `node` one the walk accounts for?  `plain` is whether the place
    /// `node` sits in only reads `h` or writes through it where the walk sees.
    fn uses_known(&self, node: &Value, h: u16, plain: bool) -> bool {
        match node.unspan() {
            Value::Var(v) => *v != h || plain,
            Value::Call(d, args) => {
                let name = self.data.def(*d).name();
                args.iter().enumerate().all(|(i, a)| {
                    let ok = if name.starts_with("Op") {
                        known_op(name, i)
                    } else {
                        true
                    };
                    self.uses_known(a, h, ok)
                })
            }
            Value::Set(w, rhs) => {
                // A copy of the record, never a second name for it.
                let copy =
                    matches!(self.function.tp(*w).base(), Type::Reference(_, d) if d.is_empty());
                self.uses_known(rhs, h, copy || *w == h)
            }
            Value::Block(b) | Value::Loop(b) => {
                let n = b.operators.len();
                b.operators
                    .iter()
                    .enumerate()
                    .all(|(i, o)| self.uses_known(o, h, i + 1 < n || plain))
            }
            Value::Insert(ops) => {
                let n = ops.len();
                ops.iter()
                    .enumerate()
                    .all(|(i, o)| self.uses_known(o, h, i + 1 < n || plain))
            }
            Value::If(t, a, b) => {
                self.uses_known(t, h, true)
                    && self.uses_known(a, h, plain)
                    && self.uses_known(b, h, plain)
            }
            Value::Return(v) => self.uses_known(v, h, true),
            other => {
                let mut ok = true;
                other.for_each_child(&mut |c| ok &= self.uses_known(c, h, false));
                ok
            }
        }
    }

    fn assigned(&mut self, v: u16) {
        self.first_set.entry(v).or_insert_with(|| self.path.clone());
        self.last_set.insert(v, self.path.clone());
        self.assignments += 1;
        self.last_order.insert(v, self.assignments);
        // A new value: the references the old one carried are gone with it.
        self.holds.remove(&v);
    }

    /// The variable a place is rooted at: `h`, `h.f`, `v[i]`, `v[i].f`.
    fn root(&self, place: &Value) -> Option<u16> {
        match place.unspan() {
            Value::Var(v) => Some(*v),
            Value::Call(d, args) => match self.data.def(*d).name() {
                "OpGetField"
                | "OpVectorRef"
                | "OpGetVector"
                | "OpGetVectorNullable"
                | "OpNewRecord"
                | "OpGetRecord" => args.first().and_then(|a| self.root(a)),
                // A `&` argument is spelled as a link to its place: its root is the place's
                // (`LOFT_NO_HELPER_LINKS` leaves it unseen, as before loft#2859).
                "OpCreateStack" if crate::keys::helper_links() => {
                    args.first().and_then(|a| self.root(a))
                }
                _ => None,
            },
            Value::Block(b) => b.operators.last().and_then(|t| self.root(t)),
            Value::Insert(ops) => ops.last().and_then(|t| self.root(t)),
            _ => None,
        }
    }

    /// A place that names the same bytes wherever it is evaluated: a variable, or a constant
    /// field of one (`h`, `o.h`).  Answers the variable and the byte offset.  An element is
    /// no fixed place: its index, or the collection, may change before the place is read.
    fn fixed_place(&self, place: &Value) -> Option<(u16, u16)> {
        match place.unspan() {
            Value::Var(v) => Some((*v, 0)),
            Value::Call(d, args) if self.data.def(*d).name() == "OpGetField" => {
                let (v, off) = self.fixed_place(args.first()?)?;
                // A field holding a collection names the collection, not bytes of the record.
                // A struct enum's field holds one of its variants inline (loft#2612).
                let inline = self.record_type(place).is_some_and(|t| {
                    matches!(
                        self.database.types.get(t as usize).map(|t| &t.parts),
                        Some(Parts::Struct(_) | Parts::EnumValue(..))
                    ) || self.database.is_struct_enum(t)
                });
                if !inline {
                    return None;
                }
                let Value::Int(pos) = args.get(1)?.unspan() else {
                    return None;
                };
                Some((
                    v,
                    u16::try_from(u32::from(off) + u32::try_from(*pos).ok()?).ok()?,
                ))
            }
            _ => None,
        }
    }

    /// The variable that holds the record a stored reference is set to: the place's root, a
    /// literal's temporary, or the buffer a call result is delivered in.
    fn home(&self, value: &Value) -> Option<u16> {
        match value.unspan() {
            Value::Call(d, args) if !self.data.def(*d).name().starts_with("Op") => {
                let buffer = |a: &Value| match a.unspan() {
                    Value::Var(w) if self.function.label(*w).starts_with("__ref") => Some(*w),
                    // `id(made(i))`: what the inner call answers.
                    Value::Call(..) => self.home(a),
                    _ => None,
                };
                self.delivered_in(value)
                    .or_else(|| args.iter().rev().find_map(buffer))
            }
            // An arm with statements of its own (`xs[i] ?? { …; mk(i) }`) answers its tail.
            Value::Block(b) => b.operators.last().and_then(|t| self.home(t)),
            Value::Insert(ops) => ops.last().and_then(|t| self.home(t)),
            other => self.root(other),
        }
    }

    /// `hold`, a reference inside a call's answer to a record of that answer, once `v` has
    /// taken the answer over.  The record stays while each assignment of `v` refills it in
    /// place; any other one ends it, and then no second name may take the reference.
    /// A temporary of the compiler takes nothing over: the reference stays at the buffer.
    fn taken_over(&self, v: u16, hold: &Hold) -> Option<Hold> {
        if self.hidden(v) || self.is_unwrap(v) {
            return None;
        }
        let mut own = self.hold_for(v, hold.field.clone())?;
        own.root = hold.root;
        own.own = true;
        let (refills, others) = self.assignments(v);
        if others > 0 {
            // Kept where it is: moved out of a loop, the next pass would end it.
            own.root = true;
            if refills + others > 1 {
                own.home_path.push(u32::MAX);
            }
        }
        Some(own)
    }

    /// May `v` get another value after this point, while a holder that lasts `lasts` is still
    /// read: by an assignment not walked yet, or by the next pass of a loop inside `lasts`?
    fn assigned_later(&self, v: u16, lasts: &Life) -> bool {
        if self.hidden(v) {
            return true;
        }
        let at = self.assigned_at.get(&v).map_or(&[][..], Vec::as_slice);
        let mut all = 0usize;
        self.data.body(self.d_nr).code.walk(&mut |n| {
            all += usize::from(self.assigns(n) == Some(v));
        });
        let outer: &[u32] = match lasts {
            Life::Block(p) => p,
            Life::Caller(_) => &[],
        };
        at.len() != all
            || self
                .path
                .iter()
                .filter(|b| self.loops.contains(b) && !outer.contains(b))
                .any(|b| at.iter().any(|p| p.contains(b)))
    }

    /// The variable the node `n` gives a new value: `v = …`, or a record minted into it.
    fn assigns(&self, n: &Value) -> Option<u16> {
        match n {
            Value::Set(w, _) => Some(*w),
            Value::Call(d, args) if self.data.def(*d).name() == "OpDatabase" => {
                match args.first()?.unspan() {
                    Value::Var(w) => Some(*w),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The buffer whose whole answer `value` hands on: a call's own, or that of the call a
    /// temporary of the compiler took it from (`made(i)!`, `made(i) ?? other`).
    fn delivers(&self, value: &Value, depth: usize) -> Option<u16> {
        let named = match value.unspan() {
            Value::Call(..) => return self.delivered_in(value),
            Value::Block(b) => return self.delivers(b.operators.last()?, depth),
            Value::Insert(ops) => return self.delivers(ops.last()?, depth),
            Value::Var(w) => *w,
            _ => return None,
        };
        if depth > 4 || !(self.hidden(named) || self.is_unwrap(named)) {
            return None;
        }
        let mut from: Vec<Option<u16>> = Vec::new();
        self.data.body(self.d_nr).code.walk(&mut |n| match n {
            Value::Set(w, rhs) if *w == named && !self.is_null(rhs) => {
                from.push(self.delivers(rhs, depth + 1));
            }
            other if self.assigns(other) == Some(named) && !matches!(other, Value::Set(..)) => {
                from.push(None);
            }
            _ => {}
        });
        match from.as_slice() {
            [one] => *one,
            _ => None,
        }
    }

    /// How many assignments of `v` refill it in place — a call that builds its answer in the
    /// buffer it is offered, and does not read `v` — and how many do anything else.
    fn assignments(&self, v: u16) -> (usize, usize) {
        let (mut refills, mut others) = (0, 0);
        self.data.body(self.d_nr).code.walk(&mut |n| match n {
            Value::Set(w, rhs) if *w == v => {
                for arm in answer::arms(rhs) {
                    if self.refills(v, arm) {
                        refills += 1;
                    } else {
                        others += 1;
                    }
                }
            }
            other => others += usize::from(self.assigns(other) == Some(v)),
        });
        (refills, others)
    }

    fn refills(&self, v: u16, value: &Value) -> bool {
        let Some(buffer) = self.delivered_in(value) else {
            return false;
        };
        let Value::Call(callee, _) = value.unspan() else {
            return false;
        };
        let mut reads = false;
        value.walk(&mut |n| reads |= matches!(n, Value::Var(w) if *w == v));
        !reads
            && (crate::live_buffer::live_buffer_reason(self.data, *callee).is_ok()
                || !crate::keys::answer_home())
            && self
                .answered_args(value)
                .iter()
                .all(|a| *a.unspan() == Value::Var(buffer))
    }

    /// The buffer the call `value` delivers its own answer in.
    fn delivered_in(&self, value: &Value) -> Option<u16> {
        answer::delivered_in(self.data, self.function, value)
    }

    /// The variable whose references a copy of `value` brings: its [`Self::home`], and for a
    /// field or an element read out of a call's answer (`f(h).h`, `f(h).hs[0]!`) the buffer that
    /// answer is delivered in.
    fn source(&self, value: &Value) -> Option<u16> {
        let mut at = value.unspan();
        while let Value::Call(d, args) = at
            && matches!(
                self.data.def(*d).name(),
                "OpGetField"
                    | "OpVectorRef"
                    | "OpGetVector"
                    | "OpGetVectorNullable"
                    | "OpGetRecord"
            )
            && let Some(base) = args.first()
        {
            at = base.unspan();
        }
        self.home(at)
    }

    /// Every variable `value` may bring references from: its [`Self::source`], and what each
    /// argument brings that a call in it may answer (`id(made(i)).h`).
    fn sources(&self, value: &Value) -> Vec<u16> {
        let mut out: Vec<u16> = self.source(value).into_iter().collect();
        let mut at = value.unspan();
        while let Value::Call(d, args) = at
            && self.data.def(*d).name().starts_with("OpGet")
            && let Some(base) = args.first()
        {
            at = base.unspan();
        }
        for a in self.answered_args(at) {
            for s in self.sources(a) {
                if !out.contains(&s) {
                    out.push(s);
                }
            }
        }
        out
    }

    /// `v` and every variable its deps reach, or the parameter among them: then the place
    /// belongs to the caller.
    fn chain(&self, v: u16) -> Result<Vec<u16>, u16> {
        self.chain_through(v, false)
    }

    /// [`Self::chain`], with `copies` on through a name that holds a copy, to what it was copied
    /// from.
    fn chain_through(&self, v: u16, copies: bool) -> Result<Vec<u16>, u16> {
        let mut seen = vec![v];
        let mut i = 0;
        while i < seen.len() {
            let cur = seen[i];
            if self.function.is_argument(cur) && !self.work_buffers.contains(&cur) {
                return Err(cur);
            }
            let lies_in = match self.made_in.get(&cur) {
                Some(&within) => vec![within],
                None if self.own_buffers.contains(&cur) => Vec::new(),
                None => {
                    let copy = !copies && self.holds_a_copy(cur);
                    let mut of = self.function.tp(cur).depend();
                    of.retain(|d| !copy || self.hidden(*d));
                    of
                }
            };
            for d in lies_in {
                if d < self.function.count() && !seen.contains(&d) {
                    seen.push(d);
                }
            }
            i += 1;
        }
        Ok(seen)
    }

    /// `@FR-B-Copy`, `@FR-H-RefSet` — is every bind of `v` a plain one, and one of them of a place in
    /// a variable of the program?  Then the record a reference to `v` names is `v`'s own: the scope
    /// pass gives a local that a stored reference names its copy
    /// (`scopes::view_walk::copy_rule_locals`), and its store ends with `v`.  A value the function
    /// makes lies in a store of the compiler's (`xs = [..]`) and is no copy.  One that owns a
    /// droppable cannot be copied, and stays a name of its place.
    fn holds_a_copy(&self, v: u16) -> bool {
        let f = self.function;
        // @FR-O-Proxy asks copy — whether `v` is bound to another variable's place at all.
        !f.is_argument(v)
            && f.tp(v).depend().iter().any(|d| !self.hidden(*d))
            && self.plain_binds().get(&v) == Some(&true)
            && !self.data.type_owns_droppable_anywhere(f.tp(v))
    }

    /// Per variable that is bound to a value, whether each of its binds is a plain one.
    fn plain_binds(&self) -> &HashMap<u16, bool> {
        self.plain.get_or_init(|| {
            let mut all: HashMap<u16, bool> = HashMap::default();
            self.data.body(self.d_nr).code().walk(&mut |n| {
                if let Value::Set(v, rhs) = n
                    && !matches!(rhs.unspan(), Value::Null)
                {
                    let plain = super::view_walk::plain_bind(self.function, *v, rhs);
                    *all.entry(*v).or_insert(true) &= plain;
                }
            });
            all
        })
    }

    /// How long the holder rooted at `h` lasts: as long as the outermost variable it is part
    /// of, or past this frame when that is a parameter.  A return buffer is the exception: it
    /// holds what the call that fills it wrote until the next call refills it — one pass of the
    /// innermost loop around that call, as [`Self::home_life`] answers for a temporary — and a
    /// copy of it into a longer-lived place is judged where it is copied.  So is the store a
    /// local collection is built in (`__vdb_N`): it is made anew where the collection is; and
    /// the temporary of a `??`, given its value anew wherever the choice is made.
    fn holder_life(&self, h: u16) -> Option<Life> {
        match self.chain(h) {
            Err(p) => Some(Life::Caller(p)),
            Ok(vars) => vars
                .iter()
                .filter_map(|&v| {
                    let label = self.function.label(v);
                    if ["__ref", "__vdb", "__ncc"]
                        .iter()
                        .any(|t| label.starts_with(t))
                    {
                        self.home_life(v)
                    } else {
                        self.first_set.get(&v).cloned()
                    }
                })
                .min_by_key(Vec::len)
                .map(Life::Block),
        }
    }

    /// How long the value now in `home` lasts.  A named local's records last as long as the
    /// local: a reassignment of one a reference names into empties it in place (`@FR-H-Removed`,
    /// `Parser::referenced_locals`), so the reference reads null rather than a freed store.  A
    /// compiler temporary — a literal's, a call's return buffer — is refilled by its next
    /// assignment with nothing emptied, so its value lasts one pass of the innermost loop
    /// between its declaring block and the assignment.  An expression's own block (a
    /// literal's) ends nothing: the temporary it fills is declared outside it.
    ///
    /// A place's own name (`for s in xs`, `s = &xs[i]`, the temporary of `xs[i]!`) holds no
    /// record: what it names lasts as long as the variable that owns it ([`Self::viewed`]).
    fn home_life(&self, home: u16) -> Option<Vec<u32>> {
        let mut owners = Vec::new();
        self.owners_of(home, &mut vec![], &mut owners);
        owners
            .into_iter()
            .map(|o| self.own_life(o))
            .collect::<Option<Vec<_>>>()?
            .into_iter()
            .max_by_key(Vec::len)
    }

    /// The variables that own what `v` names: `v` itself, or those its places are read from.
    fn owners_of(&self, v: u16, seen: &mut Vec<u16>, out: &mut Vec<u16>) {
        if seen.contains(&v) {
            return;
        }
        seen.push(v);
        match self.viewed(v) {
            Some(roots) => {
                for r in roots {
                    self.owners_of(r, seen, out);
                }
            }
            None => out.push(v),
        }
    }

    /// The variables `v` views, when it names places and every value it is given is one of
    /// another variable; `None` when one may be a record of its own (a call's answer, a
    /// literal).  A plain `s = xs[i]!` is a copy (`@FR-B-Copy`): the scope pass reads the place
    /// through it only where nothing writes either, so its record ends with `s`.  A shape this
    /// does not know is `None` too, which can only refuse.
    fn viewed(&self, v: u16) -> Option<Vec<u16>> {
        let names_places = self.is_unwrap(v)
            || self.function.is_amp_link(v)
            || (self.function.was_loop_var(v) && !self.function.copy_bound(v));
        // @FR-O-Proxy asks oracle — whether `v` views another variable's record: with an empty
        // list it counts as its own, which can only refuse.
        if !names_places || self.function.is_argument(v) || self.function.tp(v).depend().is_empty()
        {
            return None;
        }
        let binds = self.binds.get_or_init(|| {
            let mut all: HashMap<u16, Option<Vec<u16>>> = HashMap::default();
            self.data.body(self.d_nr).code().walk(&mut |n| {
                if let Value::Set(w, rhs) = n
                    && !matches!(rhs.unspan(), Value::Null)
                {
                    let mut roots = Vec::new();
                    let known = self.place_roots(rhs, &mut roots) && !roots.contains(w);
                    let entry = all.entry(*w).or_insert_with(|| Some(Vec::new()));
                    match entry {
                        Some(list) if known => list.extend(roots),
                        _ => *entry = None,
                    }
                }
            });
            all
        });
        binds.get(&v)?.clone().filter(|roots| !roots.is_empty())
    }

    /// The temporary an `xs[i]!` or `xs[i] ?? d` tests for null.
    fn is_unwrap(&self, v: u16) -> bool {
        self.function.label(v).starts_with("_ncr_")
    }

    /// Adds the variables the place `value` lies in; `false` when it may be no place.
    fn place_roots(&self, value: &Value, out: &mut Vec<u16>) -> bool {
        match value.unspan() {
            Value::Var(v) | Value::TupleGet(v, _) => {
                out.push(*v);
                true
            }
            Value::Call(d, args) => {
                let name = self.data.def(*d).name();
                // An iteration step answers the element of the collection it walks.
                let at = usize::from(matches!(name, "OpStep" | "OpStepKey"));
                (at == 1 || crate::use_analysis::names_a_place(self.data, *d))
                    && args.get(at).is_some_and(|a| self.place_roots(a, out))
            }
            // A nullable field reads as its payload or the null reference, which names nothing.
            Value::If(_, t, f) => [t, f]
                .into_iter()
                .all(|arm| self.is_null(arm) || self.place_roots(arm, out)),
            Value::Block(b) => b.operators.last().is_some_and(|t| self.place_roots(t, out)),
            Value::Insert(ops) => ops.last().is_some_and(|t| self.place_roots(t, out)),
            _ => false,
        }
    }

    /// How long the value now in `home`, which owns it, lasts.
    fn own_life(&self, home: u16) -> Option<Vec<u32>> {
        let declared = self.first_set.get(&home)?;
        if !self.hidden(home) && !self.is_unwrap(home) {
            return Some(declared.clone());
        }
        let assigned = self.last_set.get(&home)?;
        let inner_loop = (declared.len()..assigned.len())
            .rev()
            .find(|&i| self.loops.contains(&assigned[i]));
        Some(match inner_loop {
            Some(i) => assigned[..=i].to_vec(),
            None => declared.clone(),
        })
    }

    fn outlives(lasts: &Life, home_path: &[u32]) -> bool {
        match lasts {
            Life::Caller(_) => true,
            Life::Block(p) => p.len() < home_path.len() && home_path.starts_with(p),
        }
    }

    /// Is the field at byte `pos` of the record `holder` names a user's `reference<T>`?
    /// A closure's captures are stored the same way but name no target type.
    fn reference_field(&self, holder: &Value, pos: &Value) -> Option<String> {
        let Value::Int(pos) = pos.unspan() else {
            return None;
        };
        let kt = self.record_type(holder)?;
        // A record the compiler builds — a closure's (`__closure_…`), a generator's frame —
        // stores its captures the same way; those are not the author's references.
        if self.database.types.get(kt as usize)?.name.starts_with("__") {
            return None;
        }
        self.database
            .reference_field_name(kt, u16::try_from(*pos).ok()?)
    }

    /// The known record type of the record a place names: a field read carries its type, an
    /// element is its collection's content, and a variable has its declared type.
    fn record_type(&self, place: &Value) -> Option<u16> {
        match place.unspan() {
            Value::Call(d, args) => match self.data.def(*d).name() {
                "OpGetField" => match args.get(2)?.unspan() {
                    Value::Int(kt) => u16::try_from(*kt).ok(),
                    _ => None,
                },
                "OpGetVector" | "OpVectorRef" | "OpGetVectorNullable" => {
                    match args.first()?.unspan() {
                        // A vector local: its element type is declared on it.
                        Value::Var(v) => match self.function.tp(*v).base() {
                            Type::Vector(elm, _) => self.record_def(elm),
                            _ => None,
                        },
                        vector => self.database.collection_content(self.record_type(vector)?),
                    }
                }
                // A keyed lookup (`m[k]`) names its collection's type.
                "OpGetRecord" => match args.get(1)?.unspan() {
                    Value::Int(kt) => self.database.collection_content(u16::try_from(*kt).ok()?),
                    _ => None,
                },
                _ => None,
            },
            Value::Var(v) => self.record_def(self.function.tp(*v)),
            Value::Block(b) => b.operators.last().and_then(|t| self.record_type(t)),
            _ => None,
        }
    }

    /// The known record type a value of type `tp` is: a struct's, or a struct enum's, whose
    /// record is one of its variants (loft#2612).  A `&` link is the record it reaches
    /// (`@FR-B-Ref-Uniform`): `m.r = w` through a `&` parameter links as through a plain one.
    fn record_def(&self, tp: &Type) -> Option<u16> {
        let tp = if crate::keys::helper_links() {
            tp.peel_link()
        } else {
            tp.base()
        };
        match tp {
            Type::Reference(d, _) | Type::Enum(d, true, _) => Some(self.data.def(*d).known_type()),
            _ => None,
        }
    }

    fn write(&mut self, holder: &Value, pos: &Value, site: Site, line: u32) {
        let value = site.value;
        let wrote = self.wrote(value);
        match (self.fixed_place(holder), pos.unspan()) {
            (Some((v, off)), Value::Int(p)) if !self.hidden(v) => {
                match u16::try_from(i64::from(off) + i64::from(*p)) {
                    Ok(o) => self.log_write(v, o, o + 1, wrote, true),
                    Err(_) => self.log_write(v, 0, u16::MAX, wrote, false),
                }
            }
            _ => self.log_stray(&wrote),
        }
        let Some(field) = self.reference_field(holder, pos) else {
            return;
        };
        let Some(h) = self.root(holder) else {
            return;
        };
        let Some(lasts) = self.holder_life(h) else {
            return;
        };
        let answers = self.answers(value);
        // Only the written value itself can be built where the holder lies; an arm of a choice
        // cannot, so it is kept another way or refused.
        if answers.len() != 1 || &answers[0] != value.unspan() {
            for a in &answers {
                self.write_answer((holder, pos), h, &lasts, a, field.clone(), None, line);
            }
            return;
        }
        self.write_answer((holder, pos), h, &lasts, value, field, Some(site), line);
    }

    /// One value a stored reference may take, with the holder `(place, byte)` it is written to.
    #[expect(
        clippy::too_many_arguments,
        reason = "the write's own facts, read once by its caller"
    )]
    fn write_answer(
        &mut self,
        (holder, pos): (&Value, &Value),
        h: u16,
        lasts: &Life,
        value: &Value,
        field: String,
        site: Option<Site>,
        line: u32,
    ) {
        let direct = matches!(holder.unspan(), Value::Var(_));
        let at = match (self.fixed_place(holder), pos.unspan()) {
            (Some((v, off)), Value::Int(pos)) => u16::try_from(i64::from(off) + i64::from(*pos))
                .ok()
                .map(|o| (v, o)),
            _ => None,
        };
        // `h.r = g.r` — the record is the one `g`'s reference names, so `h` takes `g`'s holds.
        if let Some(src) = self.reference_read(value) {
            let mut holds = self.holds_of(src);
            for hold in &mut holds {
                if hold.field.is_empty() {
                    hold.field.clone_from(&field);
                }
                // The place a copy-out re-points is the one written here, not `g`'s.
                hold.at = at;
            }
            self.carry(h, lasts, holds, "", direct, None, line);
            return;
        }
        let Some(home) = self.home(value) else {
            return;
        };
        let Some(mut hold) = self.hold_for(home, field) else {
            return;
        };
        // A field at a fixed place of the home's record is refilled with it, as the record is.
        hold.root = self.fixed_place(value).is_some();
        hold.at = at;
        if let (Some(kt), Value::Int(pos)) = (self.record_type(holder), pos.unspan()) {
            let written = self.record_type(value);
            hold.target = u16::try_from(*pos)
                .ok()
                .and_then(|p| self.database.reference_field_target(kt, p, written))
                .unwrap_or(u16::MAX);
        }
        self.carry(h, lasts, vec![hold], "", direct, site, line);
    }

    /// The values `value` may answer: itself, or what each arm of a choice answers, or what the
    /// temp it was staged in was bound to (`Parser::stage_reference`), or what a hidden view names.
    fn answers(&self, value: &Value) -> Vec<Value> {
        match value.unspan() {
            Value::If(_, t, f) => {
                let mut out = self.answers(t);
                out.extend(self.answers(f));
                out
            }
            Value::Block(b)
                if matches!(b.operators.last().map(Value::unspan), Some(Value::If(..))) =>
            {
                self.answers(&b.operators[b.operators.len() - 1])
            }
            Value::Var(v) if self.staged.contains_key(v) => self.answers(&self.staged[v]),
            Value::Var(v) if self.hidden(*v) && !self.function.label(*v).starts_with("__ref") => {
                let deps: Vec<u16> = self
                    .function
                    .tp(*v)
                    .depend()
                    .into_iter()
                    .filter(|d| d != v && *d < self.function.count())
                    .collect();
                if deps.is_empty() {
                    vec![Value::Var(*v)]
                } else {
                    deps.into_iter().map(Value::Var).collect()
                }
            }
            other => vec![other.clone()],
        }
    }

    /// What a holder holds when its reference names a record of `home`: the parameter whose
    /// record it is, or the local and how long its value lasts.
    fn hold_for(&self, home: u16, field: String) -> Option<Hold> {
        if let Err(p) = self.chain(home) {
            return Some(Hold {
                home,
                home_path: Vec::new(),
                param: Some(p),
                field,
                root: false,
                at: None,
                target: u16::MAX,
                evacuated_from: None,
                kept_in: None,
                own: false,
                answered_by: None,
                carried: false,
            });
        }
        Some(Hold {
            home,
            home_path: self.home_life(home)?,
            param: None,
            field,
            root: false,
            at: None,
            target: u16::MAX,
            evacuated_from: None,
            kept_in: None,
            own: false,
            answered_by: None,
            carried: false,
        })
    }

    /// The holder a value reads a stored reference out of (`g.r`), when it is one.
    fn reference_read(&self, value: &Value) -> Option<u16> {
        match value.unspan() {
            Value::Call(d, args) if self.data.def(*d).name() == "OpGetDbRef" => {
                self.root(args.first()?)
            }
            _ => None,
        }
    }

    /// The references `v` carries: a parameter's are its caller's, every other the walk has
    /// recorded.  Only here does a hold become one a parameter [carries](ParamPair::carried):
    /// a reference made to a parameter's OWN record stays that through every copy of its holder
    /// (`Bag { h: held(d) }`), and the call site judges the argument's record for it.
    ///
    /// A copy (`k = b.h`) lies in no store of the parameter's, and still names what its source names:
    /// it carries the parameter's references beside those given to the copy itself.
    fn holds_of(&self, v: u16) -> Vec<Hold> {
        let (of, parameter) = match self.chain(v) {
            Ok(_) => (v, false),
            Err(p) => (p, true),
        };
        let given = self
            .holds
            .get(&of)
            .into_iter()
            .flatten()
            .filter_map(|known| {
                let mut hold = known.clone();
                match hold.evacuated_from.take() {
                    // Inside the home's block the evacuation has not run: the reference names the
                    // home's record, and lasts only as long as it unless a keep of its own applies.
                    Some(from) if self.path.starts_with(&from) => hold.home_path = from,
                    // From there on the record lies in the parameter, which the caller judges.
                    _ if parameter => return None,
                    _ => {}
                }
                Some(hold)
            });
        match self.chain_through(v, true) {
            Err(p) => std::iter::once(Hold {
                home: p,
                home_path: Vec::new(),
                param: Some(p),
                field: String::new(),
                root: false,
                at: None,
                target: u16::MAX,
                evacuated_from: None,
                kept_in: None,
                own: false,
                answered_by: None,
                carried: true,
            })
            .chain(given)
            .collect(),
            Ok(_) => given.collect(),
        }
    }

    /// The holds of a holder are a set: a copy whose source is the holder itself
    /// (`s.vars = put(s.vars, …)`, a call answering its argument) carries back what is already
    /// there, and appending it doubled the list on every such copy.
    ///
    /// Of a parameter only what is copied out into it later is kept: the rest is the caller's.
    fn remember(&mut self, h: u16, holds: &[Hold]) {
        let (vars, parameter) = match self.chain(h) {
            Ok(vars) => (vars, false),
            Err(p) => (vec![p], true),
        };
        for v in vars {
            let known = self.holds.entry(v).or_default();
            for hold in holds {
                // What `h` holds of itself is no other variable's.
                if (v == h || hold.home != h)
                    && (!parameter || hold.evacuated_from.is_some())
                    && !known.contains(hold)
                {
                    known.push(hold.clone());
                }
            }
        }
    }

    /// Records every local the homes of `holds` go back to as one a stored reference names.
    fn name_homes(&mut self, holds: &[Hold]) {
        for hold in holds.iter().filter(|h| h.param.is_none()) {
            let Ok(vars) = self.chain(hold.home) else {
                continue;
            };
            for v in vars {
                if !self.out.named.contains(&(self.d_nr, v)) {
                    self.out.named.push((self.d_nr, v));
                    if self.holds_a_copy(v) {
                        self.out.copies.push((self.d_nr, v));
                    }
                }
            }
        }
    }

    /// The caller's half of a hold between two parameters.
    fn pair_found(&mut self, holder: u16, home: u16, hold: &Hold) {
        if let (Some(holder), Some(home)) = (self.arg_at(holder), self.arg_at(home)) {
            self.found.push(ParamPair {
                holder,
                home,
                field: hold.field.clone(),
                root: hold.root,
                carried: hold.carried,
            });
        }
    }

    /// Does everything that reads through `h` do so before the block of the answer `hold` reaches
    /// into ends, or after `h` was copied anew?
    fn read_in_time(&self, h: u16, hold: &Hold, lasts: &Life) -> bool {
        // A temporary takes one answer in each pass, and its copy follows at once.
        let named = (!self.hidden(hold.home)).then_some(hold.home);
        (hold.own || named.is_none())
            && matches!(lasts, Life::Block(_))
            && !self.read_once_ended(h, named, Some(&hold.home_path))
    }

    /// The refusal a placement or a copy-out replaces, kept for a conflict between two of them.
    fn refusal_at(&self, line: u32, message: String) -> ReshapeRefusal {
        ReshapeRefusal {
            file: self.file.clone(),
            line,
            message,
        }
    }

    /// `holds` reach the holder rooted at `h`: keep one whose home ends first where
    /// [`Self::resolve`] can, refuse it otherwise, hand a link between two parameters to the
    /// caller, and remember the rest for the copies made of it.
    #[expect(
        clippy::too_many_arguments,
        reason = "one judgement over one hold's context"
    )]
    fn carry(
        &mut self,
        h: u16,
        lasts: &Life,
        holds: Vec<Hold>,
        via: &str,
        direct: bool,
        site: Option<Site>,
        line: u32,
    ) {
        self.name_homes(&holds);
        let mut kept = Vec::new();
        for hold in holds {
            match (hold.param, lasts) {
                (Some(home_param), Life::Caller(holder_param)) => {
                    self.pair_found(*holder_param, home_param, &hold);
                }
                (Some(_), Life::Block(_)) => kept.push(hold),
                // What a holder keeps of itself ends with it.
                (None, Life::Block(_)) if hold.home == h => kept.push(hold),
                (None, _) => {
                    let ends = hold.home_path.last() == Some(&u32::MAX);
                    let later =
                        (ends || (hold.own && hold.root)) && self.assigned_later(hold.home, lasts);
                    let renewed =
                        later && hold.own && !self.read_once_ended(h, Some(hold.home), None);
                    if ends && (renewed || !later) {
                        // Judged as what it is now; the mark stays for a copy made elsewhere.
                        let now = &hold.home_path[..hold.home_path.len() - 1];
                        if !Self::outlives(lasts, now) {
                            kept.push(hold);
                            continue;
                        }
                    }
                    // A copy made anew each pass: the pass that ends the record renews `h` too.
                    let mut hold = hold;
                    let root = hold.root;
                    if ends && (renewed || !later) {
                        // No assignment is left that ends the record: it lasts as long as its home.
                        hold.home_path.pop();
                    }
                    if renewed {
                        hold.root = false;
                    }
                    if Self::outlives(lasts, &hold.home_path) {
                        if let Some((v, homes)) = &self.replaced
                            && *v == h
                            && homes.contains(&hold.home)
                        {
                            // Only `v` itself may name the record: the path of no block refuses
                            // every other name it is copied to.
                            hold.home_path.push(u32::MAX);
                            kept.push(hold);
                            continue;
                        }
                        if self.read_in_time(h, &hold, lasts) {
                            kept.push(hold);
                            continue;
                        }
                        let mut evacuated = false;
                        let mut kept_in = hold.kept_in;
                        match self.resolve(h, lasts, &hold, site) {
                            Resolution::Refuse => {
                                if let Some(f) = hold.answered_by {
                                    self.asked_of_caller(f, &hold.field);
                                    continue;
                                }
                                let msg = self.message(h, &hold, lasts, via, direct);
                                self.refuse(line, msg);
                                return;
                            }
                            Resolution::Hoist => {}
                            Resolution::Place(mut place) => {
                                let message = self.message(h, &hold, lasts, via, direct);
                                place.refusal = Some(self.refusal_at(line, message));
                                self.out.places.push(place);
                                kept_in = Some(h);
                            }
                            Resolution::Evacuate(mut ev) => {
                                let message = self.message(h, &hold, lasts, via, direct);
                                ev.refusal = Some(self.refusal_at(line, message));
                                self.out.evacuations.push(ev);
                                evacuated = true;
                                kept_in = Some(h);
                            }
                        }
                        if kept_in == Some(h)
                            && let Life::Caller(p) = lasts
                        {
                            self.holds_itself(*p, &hold.field, false);
                        }
                        // The record now lasts as long as the holder.
                        let mut home_path = match lasts {
                            Life::Block(p) => p.clone(),
                            Life::Caller(_) => Vec::new(),
                        };
                        if renewed {
                            home_path.push(u32::MAX);
                        }
                        let evacuated_from = evacuated.then(|| hold.home_path.clone());
                        kept.push(Hold {
                            home_path,
                            root,
                            evacuated_from,
                            kept_in,
                            ..hold
                        });
                        continue;
                    }
                    if let Some(site) = site {
                        self.note_beside(h, &hold, site);
                    }
                    kept.push(hold);
                }
            }
        }
        self.remember(h, &kept);
    }

    /// `hold`'s record ends with its holder `h`, so nothing moves it here.  Where `h` owns a
    /// record it was given once, note how the record is built in that store instead.
    fn note_beside(&mut self, h: u16, hold: &Hold, site: Site) {
        if self.function.is_argument(h) || !self.owned_record(h) || !self.given_once(h) {
            return;
        }
        if let Some(place) = self.place(h, hold, site) {
            let noted = self.beside.entry(h).or_default();
            if !noted.iter().any(|(_, p)| p.site == place.site) {
                noted.push((hold.field.clone(), place));
            }
        }
    }

    /// The record parameter `p` holds a reference to a record that lies in `p` itself, or, with
    /// `root`, to `p` as a whole.
    fn holds_itself(&mut self, p: u16, field: &str, root: bool) {
        if let Some(at) = self.arg_at(p) {
            self.found.push(ParamPair {
                holder: at,
                home: at,
                field: field.to_string(),
                root,
                carried: false,
            });
        }
    }

    /// Logs what a copy into `dst` writes: the bytes of the record it replaces, or an unknown
    /// part of its variable.
    fn log_copy(&mut self, dst: &Value, dst_at: Option<(u16, u16)>) {
        if let Some((dv, doff)) = dst_at
            && !self.hidden(dv)
        {
            let size = self.record_type(dst).map_or(0, |t| self.database.size(t));
            if matches!(dst.unspan(), Value::Var(_)) {
                self.log_write(dv, 0, u16::MAX, vec![Wrote::Other], true);
            } else if size > 0 {
                self.log_write(
                    dv,
                    doff,
                    doff.saturating_add(size),
                    vec![Wrote::Other],
                    true,
                );
            } else {
                self.log_write(dv, 0, u16::MAX, vec![Wrote::Other], false);
            }
        }
    }

    /// A copy of a holder carries its references to wherever the copy lands.
    fn copy(&mut self, src: &Value, dst: &Value, line: u32) {
        // Each arm of a choice may be what is copied.
        let arms = answer::arms(src);
        if arms.len() > 1 {
            for arm in arms {
                self.copy(arm, dst, line);
            }
            return;
        }
        let own = self.function_value_own(src);
        let through = self.function_value_holds(src);
        if !(own.is_empty() && through.is_empty()) {
            if let Some(d) = self.root(dst)
                && let Some(lasts) = self.holder_life(d)
                && self.keep_own(d, &lasts, src, false, own, line)
                && !through.is_empty()
            {
                self.carry(d, &lasts, through, "", false, None, line);
            }
            return;
        }
        // A call answering its argument (`id(h)`) copies what that argument carries.
        let answered = self.answered_args(src);
        if !answered.is_empty() {
            for a in answered {
                self.copy(a, dst, line);
            }
            // On another path it answers what it built, in the buffer of the call.
            if let Some(buffer) = self.delivered_in(src)
                && let Some(d) = self.root(dst)
                && self.holds_of(buffer).iter().any(|h| h.home == buffer)
            {
                self.copy_from(buffer, d, src, dst, line);
            }
            return;
        }
        // A call's fresh result carries what the callee put into its return buffer.
        let Some(d) = self.root(dst) else {
            return;
        };
        for s in self.sources(src) {
            self.copy_from(s, d, src, dst, line);
        }
    }

    /// [`Self::copy`] of what `s`, a source of `src`, holds into the holder `d` of `dst`.
    fn copy_from(&mut self, s: u16, d: u16, src: &Value, dst: &Value, line: u32) {
        let mut holds = self.holds_of(s);
        // A record with no reference in it brings none, whatever else its source holds.
        if self
            .record_type(dst)
            .is_some_and(|t| !crate::schema_sidecar::holds_stored_refs_in(self.database, t))
        {
            holds.clear();
        }
        // A copy of the whole variable keeps each reference at the same offset of the copy.
        // A collection's elements land at no fixed place of the copy.
        // A literal's temporary is the tail of the block that builds it.
        let mut tail = src.unspan();
        while let Value::Block(b) = tail
            && let Some(last) = b.operators.last()
        {
            tail = last.unspan();
        }
        let whole = matches!(tail, Value::Var(_)) && self.record_type(tail).is_some();
        let dst_at = self.fixed_place(dst);
        self.log_copy(dst, dst_at);
        for hold in &mut holds {
            hold.at = match (whole, hold.at, dst_at) {
                (true, Some((v, a)), Some((dv, doff))) if v == s => {
                    u16::try_from(u32::from(a) + u32::from(doff))
                        .ok()
                        .map(|o| (dv, o))
                }
                _ => None,
            };
        }
        for hold in &holds {
            match hold.at {
                Some((v, o)) if !self.hidden(v) => {
                    self.log_write(v, o, o + 1, vec![Wrote::Home(hold.home)], true);
                }
                _ => self.log_stray(&[Wrote::Home(hold.home)]),
            }
        }
        if holds.is_empty() {
            return;
        }
        let Some(lasts) = self.holder_life(d) else {
            return;
        };
        // The compiler's temporary for a copied collection is no name the author wrote.
        let via = if self.hidden(s) {
            String::new()
        } else {
            format!(" (copied from `{}`)", self.function.name(s))
        };
        self.carry(
            d,
            &lasts,
            holds,
            &via,
            matches!(dst.unspan(), Value::Var(_)),
            None,
            line,
        );
    }

    /// The arguments a user call answers: those its callee's result borrows
    /// (`fn id(h: H) -> H { h }`).  Any other value answers none: a fresh result carries what
    /// its callee's return buffer took, which [`Self::call`] judges.
    fn answered_args<'v>(&self, value: &'v Value) -> Vec<&'v Value> {
        let Value::Call(c, args) = value.unspan() else {
            return Vec::new();
        };
        let def = self.data.def(*c);
        if def.name().starts_with("Op") {
            return Vec::new();
        }
        // A return dep is the callee's ARGUMENT position, as every reader of `returned` takes
        // it, and the call lists its arguments in that order.  It is not a variable number: a
        // local the parser numbered before a hidden parameter (a return buffer renamed onto a
        // local leaves one) sets the two apart, as [`Self::arg_at`] says for the walk's own.
        let count = def.attributes().len();
        def.returned
            .depend()
            .into_iter()
            .map(usize::from)
            .filter(|&i| i < count)
            .filter_map(|i| args.get(i))
            .collect()
    }

    /// A callee that stores a reference between two of its arguments.
    fn call(&mut self, callee: u32, args: &[Value], line: u32) {
        let Some(links) = self.pairs.get(&callee).cloned() else {
            return;
        };
        for link in links {
            let (Some(ha), Some(ma)) =
                (args.get(link.holder as usize), args.get(link.home as usize))
            else {
                continue;
            };
            let of_function = self
                .param_type(callee, link.home)
                .is_some_and(|t| matches!(t.base(), Type::Function(..)));
            if of_function && link.holder == link.home {
                if !self.answer_fits(callee, ma, line) {
                    return;
                }
                continue;
            }
            let Some(h) = self.root(ha) else {
                continue;
            };
            let Some(lasts) = self.holder_life(h) else {
                continue;
            };
            // An argument that is a choice (`(a ?? b).f()`) hands on any record it may answer.
            let homes: Vec<u16> = self
                .answers(ma)
                .iter()
                .filter_map(|m| self.home(m))
                .collect();
            let mut holds: Vec<Hold> = Vec::new();
            if of_function {
                if !self.handed_own(h, &lasts, ma, line) {
                    return;
                }
                holds = self.closure_holds(ma, &link.field);
            }
            for home in homes {
                if link.carried {
                    // The callee copies what the argument carries: its holds, as a copy here would.
                    for mut hold in self.holds_of(home) {
                        hold.at = None;
                        holds.push(hold);
                    }
                } else if let Some(mut hold) = self.hold_for(home, link.field.clone()) {
                    hold.root = link.root;
                    holds.push(hold);
                }
            }
            if holds.is_empty() {
                continue;
            }
            let via = format!(" (`{}` stores it there)", self.callee_name(callee));
            let before = self.out.refusals.len();
            self.carry(
                h,
                &lasts,
                holds,
                &via,
                // A copy lands the references at no field of the holder itself.
                !link.carried && matches!(ha.unspan(), Value::Var(_)),
                None,
                line,
            );
            if self.out.refusals.len() > before {
                return;
            }
        }
    }

    /// The position among the call's arguments of parameter variable `v`: a call site
    /// lists the arguments in order, and a local the parser added before a hidden parameter
    /// (a return buffer renamed onto it leaves one) numbers the variables apart from them.
    fn arg_at(&self, v: u16) -> Option<u16> {
        // `LOFT_NO_HELPER_LINKS`: the variable number, as before loft#2859.
        if !crate::keys::helper_links() {
            return Some(v);
        }
        let at = self.function.arguments().iter().position(|&a| a == v)?;
        u16::try_from(at).ok()
    }

    /// The declared type of parameter `at` of `callee`.
    fn param_type(&self, callee: u32, at: u16) -> Option<&Type> {
        let attributes = self.data.def(callee).attributes();
        attributes.get(usize::from(at)).map(|a| a.typedef.base())
    }

    fn callee_name(&self, d: u32) -> String {
        self.data.def(d).display_name().to_string()
    }

    /// How a hold that outlives its home is kept, if it can be: a named local's store moves
    /// out to an enclosing holder's block ([`Self::hoist`]); a literal written straight into
    /// the holder is built in the holder's store ([`Self::place`]).  Every other case is
    /// refused — a refusal is never a wrong answer.
    fn resolve(&mut self, h: u16, lasts: &Life, hold: &Hold, site: Option<Site>) -> Resolution {
        if hold.home_path.last() == Some(&u32::MAX) {
            return Resolution::Refuse;
        }
        if let Life::Block(p) = lasts
            && self.hoist(p, hold)
        {
            return Resolution::Hoist;
        }
        if let Some(site) = site
            && let Some(mut place) = self
                .place(h, hold, site)
                .or_else(|| self.place_own(h, lasts, hold, site))
        {
            if let Life::Block(p) = lasts {
                place.lasts.clone_from(p);
            }
            return Resolution::Place(place);
        }
        if let Some(ev) = self.evacuate(h, hold, false) {
            return Resolution::Evacuate(ev);
        }
        Resolution::Refuse
    }

    /// Did holder `h` take a new value after `home` took its current one?  A record placed in
    /// the holder's store when the home was minted (`place_own`) is then gone: the holder's
    /// mint cleared that store, or its rebind left it (`@FR-H-RefHome`, `for … { p = P {…};
    /// h = H { r: p } }`).  Answers no when either has no assignment walked yet.
    fn reassigned_after(&self, h: u16, home: u16) -> bool {
        match (self.last_order.get(&h), self.last_order.get(&home)) {
            (Some(holder), Some(home)) => holder > home,
            _ => false,
        }
    }

    /// A named local's record held by a parameter's fixed place (`h.r = items[1]`, `fn
    /// f(h: H)`; the return buffer is one) is copied into the parameter's store before the
    /// local's store is freed, and the reference re-pointed at the copy.  Until then the
    /// holder names the local's record itself, so every write through either shows through the
    /// other.  Refused when the record holds a stored reference (it could name the same
    /// store) or anything the copy cannot follow.  A named LOCAL holder that owns its record
    /// is evacuated into the same way where it took a new value after the home was minted
    /// (`reassigned_after`): no store of the holder's could have held the record from its mint,
    /// and the copy is taken at the home's free, after the holder's last mint of the pass.  A home
    /// that holds a copy (`holds_a_copy`) is refilled by each pass of a loop and is no literal
    /// `place_own` could build in the holder: it is copied out at its free too.  A
    /// view (an element's temporary) is no fixed place: its vector may move it.
    /// A local that `leaves` the function with its store takes the record along the same way.
    fn evacuate(&self, h: u16, hold: &Hold, leaves: bool) -> Option<Evacuation> {
        let (holder, fld) = hold.at?;
        if self.hidden(hold.home)
            || !(self.function.is_argument(holder)
                || (leaves && holder == h && self.owned_record(holder) && self.given_once(holder))
                || (holder == h
                    && !self.hidden(holder)
                    && self.owned_record(holder)
                    && (self.reassigned_after(h, hold.home) || self.holds_a_copy(hold.home))))
            || hold.target == u16::MAX
            || !self
                .database
                .tree_holds_no_stored_refs(hold.target, &mut Vec::new())
        {
            return None;
        }
        // @FR-O-Proxy asks copy — the stores whose existing frees a copy-out goes in front of;
        // it authorises no free, and a borrow read as an owner has no free to stand before.
        let owners: Vec<u16> = self
            .chain(hold.home)
            .ok()?
            .into_iter()
            .filter(|&v| {
                // An answer taken over is the home's own, also where the callee may answer an
                // argument instead.
                (hold.own && v == hold.home)
                    || self.function.tp(v).depend().is_empty()
                    || self.holds_a_copy(v)
            })
            .collect();
        if owners.is_empty() {
            return None;
        }
        Some(Evacuation {
            d_nr: self.d_nr,
            holder,
            fld,
            home: hold.home,
            owners,
            tp: hold.target,
            answer: leaves || self.answer_buffer() == Some(holder),
            refusal: None,
        })
    }

    /// A named local's own record, refilled by a loop between it and its holder
    /// (`for … { p = P {…}; h.r = p }`), is built in the holder's store: each pass's record
    /// stays there for the holder to name, where a hoisted store would claim the same
    /// position again.  Only when every assignment of the local mints a literal: then `p`
    /// can borrow the holder's store without anything else writing through it.
    fn place_own(&self, h: u16, lasts: &Life, hold: &Hold, site: Site) -> Option<Place> {
        let Life::Block(p) = lasts else {
            return None;
        };
        let refilled = hold
            .home_path
            .iter()
            .any(|b| self.loops.contains(b) && !p.contains(b));
        if !hold.root
            || !refilled
            || self.reassigned_after(h, hold.home)
            || self.hidden(hold.home)
            || self.function.is_argument(hold.home)
            || !self.owned_record(hold.home)
            || !self.only_literal_mints(hold.home)
        {
            return None;
        }
        Some(Place {
            d_nr: self.d_nr,
            site: site.ordinal,
            home: hold.home,
            host: h,
            call: None,
            own: true,
            lasts: Vec::new(),
            refusal: None,
        })
    }

    /// Does `v` own a record of its own?  A nullable local is no candidate: `v = null` between
    /// two mints would leave the holder's store a record nothing names, and is not followed.
    fn owned_record(&self, v: u16) -> bool {
        match self.function.tp(v) {
            Type::Optional(_) => false,
            Type::Reference(_, d) => d.is_empty(),
            _ => false,
        }
    }

    /// Is every assignment of `v` in this function a literal's mint (`OpDatabase(v, tp)`),
    /// with nothing else written into it as a whole?  A rebind or a record copied into it
    /// would write through the holder's store once `v` borrows it, so either answers no.
    fn only_literal_mints(&self, v: u16) -> bool {
        let (mints, others) = self.whole_writes(v);
        mints > 0 && others == 0
    }

    /// Does `v` keep the store of its first value: one write of it as a whole, or, for a temporary
    /// of the compiler, which each use fills anew, mints only?
    fn given_once(&self, v: u16) -> bool {
        let (mints, others) = self.whole_writes(v);
        mints + others == 1 || (self.hidden(v) && others == 0)
    }

    /// How often a literal mints `v`, and how often anything else writes it as a whole.
    fn whole_writes(&self, v: u16) -> (usize, usize) {
        let code = &self.data.body(self.d_nr).code;
        let on_v = |args: &[Value], i: usize| matches!(args.get(i).map(Value::unspan), Some(Value::Var(w)) if *w == v);
        let mut mints = 0usize;
        let mut others = 0usize;
        code.walk(&mut |n| match n {
            Value::Call(d, args) => match self.data.def(*d).name() {
                "OpDatabase" if on_v(args, 0) => mints += 1,
                "OpCopyRecord" | "OpMoveRecord" if on_v(args, 1) => others += 1,
                _ => {}
            },
            Value::Set(w, rhs) if *w == v && !matches!(rhs.unspan(), Value::Null) => others += 1,
            _ => {}
        });
        (mints, others)
    }

    /// A literal written straight into a holder (`h.r = P {…}`, `H { r: P {…} }`) is built in
    /// the holder's store: its value is the literal's own block, minting the compiler's
    /// temporary `hold.home` first.  The holder's root names that store; it is assigned by
    /// the time the write's value runs, since the write is into it.
    fn place(&self, h: u16, hold: &Hold, site: Site) -> Option<Place> {
        if !self.hidden(hold.home) {
            return None;
        }
        let call = if self.literal_mint(site.value, hold.home) {
            None
        } else {
            Some(self.offered_buffer(site.value, hold.home)?)
        };
        Some(Place {
            d_nr: self.d_nr,
            site: site.ordinal,
            home: hold.home,
            host: h,
            call,
            own: false,
            lasts: Vec::new(),
            refusal: None,
        })
    }

    /// A call result written straight into a holder (`h.r = mk(…)`) is built in the holder's
    /// store when its callee writes a record handed to it in place (`@FR-R-Place`'s callee
    /// clause with the offered-record test, `place_result::callee_keeps_an_offered_record`):
    /// the caller then hands it a record claimed there.  Answers the buffer argument and the
    /// record type.
    fn offered_buffer(&self, value: &Value, home: u16) -> Option<(usize, u16)> {
        let Value::Call(d, args) = value.unspan() else {
            return None;
        };
        let callee = self.data.def(*d);
        let idx = args
            .iter()
            .position(|a| matches!(a.unspan(), Value::Var(w) if *w == home))?;
        if callee.hidden_return_buffer_attr() != Some(idx)
            || !crate::place_result::callee_keeps_an_offered_record(self.data, *d, idx)
        {
            return None;
        }
        match &callee.returned {
            Type::Reference(td, _) => Some((idx, self.data.def(*td).known_type())),
            // A nullable result may answer null without writing the buffer it was offered.
            Type::Optional(_) => None,
            _ => None,
        }
    }

    /// Is `value` a literal's block that mints `home` before anything else reads it?
    fn literal_mint(&self, value: &Value, home: u16) -> bool {
        let Value::Block(b) = value.unspan() else {
            return false;
        };
        mint_at(b, home, |d| self.data.def(d).name() == "OpDatabase").is_some()
    }

    /// Move the store of `hold`'s home out to the holder's block `p`, when that keeps every
    /// record a reference may name: the home is a named local inside `p`, and a refill of it
    /// in a loop between the two removes records the reference may still name, which reads
    /// null — except the home's own record, whose position the refill claims again.
    fn hoist(&mut self, p: &[u32], hold: &Hold) -> bool {
        if self.hidden(hold.home) || p.is_empty() || !self.path.starts_with(p) {
            return false;
        }
        let refilled = hold
            .home_path
            .iter()
            .any(|b| self.loops.contains(b) && !p.contains(b));
        if refilled && hold.root {
            return false;
        }
        let Ok(chain) = self.chain(hold.home) else {
            return false;
        };
        // @FR-O-Proxy asks alloc — the stores whose null-init moves out to the holder's block;
        // where a store is allocated, not whether it is released.
        let owners: Vec<u16> = chain
            .into_iter()
            .filter(|&v| {
                // An answer taken over is the home's own, also where the callee may answer an
                // argument instead.
                (hold.own && v == hold.home)
                    || self.function.tp(v).depend().is_empty()
                    || self.holds_a_copy(v)
            })
            .collect();
        if owners.is_empty() {
            return false;
        }
        let stmt = self.stmt_at[p.len() - 1];
        for owner in owners {
            let insert = self
                .first_set
                .get(&owner)
                .is_some_and(|f| f.len() > p.len());
            self.out.hoists.push(Hoist {
                d_nr: self.d_nr,
                owner,
                block: p[p.len() - 1],
                stmt,
                insert,
            });
        }
        true
    }

    fn refuse(&mut self, line: u32, message: String) {
        self.out.refusals.push(ReshapeRefusal {
            file: self.file.clone(),
            line,
            message,
        });
    }

    fn message(&self, h: u16, hold: &Hold, lasts: &Life, via: &str, direct: bool) -> String {
        let (field, home, home_path) = (&hold.field, hold.home, &hold.home_path);
        // Name the holder by the outermost variable it lives in: `b` for an element built
        // into `b.hs`, rather than the compiler's temporary for the element.
        let named = match self.chain(h) {
            Err(p) => p,
            Ok(vars) => vars
                .into_iter()
                .filter(|v| !self.hidden(*v))
                .min_by_key(|v| self.first_set.get(v).map_or(usize::MAX, Vec::len))
                .unwrap_or(h),
        };
        let holder = if self.hidden(named) {
            format!("the `{field}` field")
        } else if named == h && direct {
            format!("`{}.{field}`", self.function.name(h))
        } else {
            format!("the `{field}` field inside `{}`", self.function.name(named))
        };
        let home_name = if home == h || self.hidden(home) || self.is_unwrap(home) {
            "a temporary".to_string()
        } else {
            format!("`{}`", self.function.name(home))
        };
        let ends = match lasts {
            Life::Caller(_) => "when this function returns",
            Life::Block(p)
                if home_path
                    .iter()
                    .any(|b| self.loops.contains(b) && !p.contains(b)) =>
            {
                "with this loop pass"
            }
            Life::Block(_) if home_path.last() == Some(&u32::MAX) => {
                "when it is given another value"
            }
            Life::Block(_) => "with its block",
        };
        // In a loop the next pass gives the value, and a name of its own ends with the pass.
        let replaced = home_path.last() == Some(&u32::MAX)
            && matches!(lasts, Life::Block(_))
            && !self.path.iter().any(|b| self.loops.contains(b));
        let keep = if replaced {
            "give that value a name of its own".to_string()
        } else if !self.is_unwrap(home) && self.holds_a_copy(home) {
            format!(
                "{home_name} holds a copy of the place it was read from: name the place itself \
                 (`{} = &…`)",
                self.function.name(home)
            )
        } else {
            "keep the record where it lasts as long as the holder (declare its collection beside \
             the holder)"
                .to_string()
        };
        format!(
            "{holder}{via} would outlive the record it names: that record lives in {home_name}, \
             which ends {ends}; {keep}, or give the field the record type itself so it holds its \
             own copy"
        )
    }

    fn hidden(&self, v: u16) -> bool {
        let name = self.function.label(v);
        name.starts_with("__") || name.starts_with("_elm")
    }
}
