// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! loft#2961, `@FR-L-CapOwn` — a store belongs to the closure a pass gave it to, not to the frame.
//!
//! A closure built in a fn field of a struct owns what it captured, and the struct's release
//! frees it.  The frame's own name for that store lives across the passes of a loop: the next pass
//! would fill it again under the closure, or release it a second time.  So the store has one owning
//! name at every point.  Made, it is the frame's (`__pass_own_N`); the build moves it to the record,
//! which leaves that name null; and every release the frame makes frees what the name holds.  The
//! next pass begins with the store only where no build took it.
//!
//! Where the record only borrows what it captured (`capture_builds::exit_handover`), the build
//! moves the store to `__pass_kept_N`, which goes to the record the field holds at the end of the
//! pass or of the frame.
//!
//! The record local starts each pass empty: the closure an assignment displaces is an earlier
//! pass's, whose captures are its own to release.
//!
//! Where several builds of a pass replace one struct (`h = H { f: … }; if c { h = H { f: … } }`),
//! the struct a build displaces is of the same pass, and a store its closure owned would end ahead
//! of the build that reads it.  There every closure borrows, and the frame keeps the store under
//! `__pass_kept_N` for as long as the struct may read it: the first build of a pass to take the
//! store releases the one an earlier pass kept, and the struct's own release frees the last.
//!
//! Left alone: a closure field written once per pass in place (`h.f = fn() {…}`), whose one
//! backing every pass fills again while the field's record is rebuilt around it.

use super::backings::{call_buffer_of, literal_backing_of};
use super::capture_adoption::handed_host_records;
use super::capture_builds::capture_slot;
use super::closure_keep::pass_confined_records;
use crate::data::{Data, DefType, Type, Value, v_if, v_set};
use crate::database::Stores;
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::variables::Function;

/// One capture a closure record's build writes.
struct Capture {
    record: u16,
    local: u16,
    /// The innermost loop around the build (0: none).
    in_loop: u32,
}

/// Where a closure record is built.
struct Hosted {
    /// The field, as the build reads it.
    field: Value,
    /// Does every build replace the closure the field held, the struct staying as it is?
    replaces: bool,
}

#[derive(Default)]
struct Found {
    loops: u32,
    /// Each record built in a struct's field.
    hosted: HashMap<u16, Hosted>,
    captures: Vec<Capture>,
    /// The loop around each loop.
    around: HashMap<u32, u32>,
    /// The hand-over the frame makes at its end for a backing: its store goes to the record the
    /// field holds then (`capture_builds::exit_handover`).
    at_exit: HashMap<u16, Value>,
    /// The loops each backing is filled in.
    fills: HashMap<u16, Vec<u32>>,
    /// The backings of each vector local in the order they are filled, a struct built in place
    /// being its own; `None` for one that is bound any other way as well.
    backings: HashMap<u16, Option<Vec<u16>>>,
    /// The locals bound after a closure captured them.
    late: HashSet<u16>,
    /// The structs of this frame it releases and never hands on whole.
    stays: HashSet<u16>,
}

/// The local under which the store of `v = rhs` is made: a vector's literal or call buffer, or
/// `v` itself for a struct a call answers, borrowing nothing.
pub(super) fn backing_of(v: u16, rhs: &Value, vars: &Function, data: &Data) -> Option<u16> {
    let answered = || {
        let fresh = matches!(vars.tp(v).base(), Type::Reference(_, deps) if deps.is_empty());
        let call = matches!(rhs.unspan(), Value::Call(f, _) if !data.def(*f).is_operator());
        (fresh && call).then_some(v)
    };
    literal_backing_of(rhs, vars, data)
        .or_else(|| call_buffer_of(rhs, vars))
        .or_else(answered)
}

impl Found {
    fn walk(&mut self, n: &Value, vars: &Function, data: &Data, in_loop: u32, replaces: bool) {
        let n = n.unspan();
        let mut inside = in_loop;
        let mut replaces = replaces;
        match n {
            Value::Loop(_) => {
                self.loops += 1;
                inside = self.loops;
                self.around.insert(inside, in_loop);
            }
            Value::Insert(_) => {
                if let Some(b) = handed_at_exit(n, data) {
                    self.at_exit.insert(b, n.clone());
                }
            }
            Value::Block(bl) => replaces = bl.name == "fn_ref_field_replace",
            Value::Set(v, rhs) => {
                if let Value::Call(op, args) = rhs.unspan()
                    && data.def(*op).name() == "OpChildRec"
                {
                    let host = self.hosted.entry(*v).or_insert_with(|| Hosted {
                        field: args[0].clone(),
                        replaces: true,
                    });
                    host.replaces &= replaces;
                } else if !matches!(rhs.unspan(), Value::Null) {
                    let b = backing_of(*v, rhs, vars, data);
                    if let Some(b) = b {
                        self.fills.entry(b).or_default().push(in_loop);
                    }
                    if self.captures.iter().any(|c| c.local == *v) {
                        self.late.insert(*v);
                    }
                    let all = self.backings.entry(*v).or_insert_with(|| Some(Vec::new()));
                    match (b, all.as_mut()) {
                        (Some(b), Some(all)) if !all.contains(&b) => all.push(b),
                        (None, _) => *all = None,
                        _ => {}
                    }
                }
            }
            Value::Call(op, args) if data.def(*op).name() == "OpSetDbRef" => {
                if let [record, _, held] = args.as_slice()
                    && let (Value::Var(record), Value::Var(local)) =
                        (record.unspan(), held.unspan())
                {
                    self.captures.push(Capture {
                        record: *record,
                        local: *local,
                        in_loop,
                    });
                }
            }
            Value::Call(op, args) if data.def(*op).name() == "OpDatabase" => {
                if let Some(Value::Var(p)) = args.first().map(Value::unspan)
                    && matches!(vars.tp(*p).base(), Type::Reference(..))
                    && !vars.is_argument(*p)
                {
                    self.fills.entry(*p).or_default().push(in_loop);
                    self.backings.entry(*p).or_insert(Some(vec![*p]));
                }
            }
            _ => {}
        }
        n.for_each_child(&mut |c| self.walk(c, vars, data, inside, replaces));
    }
}

impl Found {
    /// Is loop `inner` loop `outer`, or in it?
    fn within(&self, inner: u32, outer: u32) -> bool {
        let mut at = inner;
        while at > outer {
            at = self.around[&at];
        }
        at == outer
    }
}

/// The struct locals the frame releases and never hands on whole.  A move (`g = h`, `return h`)
/// lets another name read what the struct's closures captured; a field's read, a call that is lent
/// the struct and the copy set aside for a displaced one (`__disp_N`) do not.
/// `LOFT_NO_PASS_KEEPS_FOR_HOST=1` answers none.
fn staying_structs(code: &Value, vars: &Function, data: &Data) -> HashSet<u16> {
    if crate::env_once!(std::env::var_os("LOFT_NO_PASS_KEEPS_FOR_HOST").is_some()) {
        return HashSet::default();
    }
    let mut released = HashSet::default();
    let mut moved = HashSet::default();
    note_struct_uses(code, vars, data, &mut released, &mut moved);
    released.retain(|h| !moved.contains(h) && !vars.is_argument(*h));
    released
}

fn note_struct_uses(
    n: &Value,
    vars: &Function,
    data: &Data,
    released: &mut HashSet<u16>,
    moved: &mut HashSet<u16>,
) {
    if let Value::Call(d, args) = n.unspan() {
        let name = data.def(*d).name();
        let aside = || {
            args.get(1).is_some_and(
                |to| matches!(to.unspan(), Value::Var(t) if vars.label(*t).starts_with("__disp_")),
            )
        };
        for (i, a) in args.iter().enumerate() {
            let Value::Var(h) = a.unspan() else {
                note_struct_uses(a, vars, data, released, moved);
                continue;
            };
            if name == "OpFreeRef" {
                released.insert(*h);
            }
            // An operator reads its first operand in place; a copy hands it on.
            let read = match name {
                "OpCopyRecord" => i > 0 || aside(),
                "OpRefAlias" => false,
                _ => i == 0 || !data.def(*d).is_operator(),
            };
            if !read {
                moved.insert(*h);
            }
        }
        return;
    }
    // Any other place a whole local stands in is the value of something.
    if let Value::Var(h) = n.unspan() {
        moved.insert(*h);
        return;
    }
    n.for_each_child(&mut |c| note_struct_uses(c, vars, data, released, moved));
}

/// The local whose store `n` hands to the record a field holds, where `n` is the hand-over
/// `capture_builds::exit_handover` writes.
fn handed_at_exit(n: &Value, data: &Data) -> Option<u16> {
    let Value::Insert(ops) = n.unspan() else {
        return None;
    };
    let Some(Value::Call(d, args)) = ops.last().map(Value::unspan) else {
        return None;
    };
    let [place, _, held] = args.as_slice() else {
        return None;
    };
    match held.unspan() {
        Value::Var(b)
            if data.def(*d).name() == "OpSetDbRef" && matches!(place.unspan(), Value::Call(..)) =>
        {
            Some(*b)
        }
        _ => None,
    }
}

/// The slot by which record local `r` owns the vector captured as `x` where the slot the closure
/// reads only borrows it (`<x>__exit`).
fn owner_slot(data: &Data, stores: &Stores, vars: &Function, r: u16, x: u16) -> Option<u16> {
    let Type::Reference(record, _) = vars.tp(r).base() else {
        return None;
    };
    let a = capture_slot(data, vars, *record, &format!("{}__exit", vars.name(x)));
    (a != usize::MAX)
        .then(|| stores.position(data.def(*record).known_type(), &data.attr_name(*record, a)))
}

/// The frame's name for a store a closure may take.  A move writes null to the name it leaves, so
/// one name at most owns the store, and a release of the frame's names frees what no closure took.
pub(super) struct Owner {
    /// The locals the store is made under: a vector's backing, or the struct itself; several for a
    /// vector a pass binds to one literal and then to another.
    pub made: Vec<u16>,
    /// The owning name; null once a build took the store.
    pub own: u16,
    /// The local that names the store while the pass runs: the one it is made under, or a name of
    /// its own where there are several.
    pub store: u16,
    /// What the frame owned before the second and each later one of `made` was bound.
    before: Vec<u16>,
}

impl Owner {
    pub fn new(made: &[u16]) -> Owner {
        Owner {
            made: made.to_vec(),
            own: u16::MAX,
            store: made[0],
            before: Vec::new(),
        }
    }

    /// Make the names, `__<label>_own_<nr>` and what goes with it, with the statements that start
    /// them at null.
    pub fn declare(&mut self, names: &mut Names, vars: &mut Function, label: &str, nr: usize) {
        self.own = names.declare(vars, &format!("__{label}_own_{nr}"));
        if self.made.len() > 1 {
            self.store = names.declare(vars, &format!("__{label}_now_{nr}"));
            self.before = (1..self.made.len())
                .map(|k| names.declare(vars, &format!("__{label}_before{k}_{nr}")))
                .collect();
        }
    }

    /// The name that owns what the frame's release of `made[k]` is for.
    pub fn owns(&self, k: usize) -> u16 {
        if k == 0 { self.own } else { self.before[k - 1] }
    }

    /// The moves that follow the store just made under `b`; `at_start` for the one it starts with.
    pub fn follow(&self, b: u16, at_start: bool, names: &Names) -> Vec<Value> {
        let Some(k) = self.made.iter().position(|m| *m == b) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if k > 0 {
            let from = if at_start { b } else { self.own };
            out.extend(names.name(self.before[k - 1], from));
            if at_start {
                return out;
            }
        }
        out.extend(names.name(self.own, b));
        if self.store != b {
            out.extend(names.name(self.store, b));
        }
        out
    }

    /// A pass begins: with several locals to make it under, each is made afresh.
    pub fn begin_afresh(&self, names: &Names) -> Vec<Value> {
        let mut out = Vec::new();
        for v in self.before.iter().chain([&self.own]) {
            out.push(Value::Call(names.free, vec![Value::Var(*v)]));
            out.push(names.null(*v));
        }
        out.extend(self.made.iter().map(|b| names.null(*b)));
        out
    }
}

/// The operators that move a store from one name to another, and the names made so far.
pub(super) struct Names {
    pub free: u32,
    alias: u32,
    nothing: Value,
    /// A plain reference: a rebind of a vector local would release what it named.
    tp: Type,
    pub first: Vec<Value>,
}

impl Names {
    pub fn new(data: &Data) -> Names {
        let alias = data.def_nr("OpRefAlias");
        Names {
            free: data.def_nr("OpFreeRef"),
            alias,
            nothing: Value::Call(data.def_nr("OpNullRefSentinel"), vec![]),
            tp: data.def(alias).returned().clone(),
            first: Vec::new(),
        }
    }

    pub fn declare(&mut self, vars: &mut Function, label: &str) -> u16 {
        let v = vars.add_temp_var(label, &self.tp);
        vars.set_scope(v, 1);
        // The sentinel: `= null` would make a store.
        self.first.push(self.null(v));
        v
    }

    pub fn null(&self, v: u16) -> Value {
        v_set(v, self.nothing.clone())
    }

    /// `to` names the store `from` names.  It lets go of its own first: a rebind would release it.
    pub fn name(&self, to: u16, from: u16) -> [Value; 2] {
        let named = Value::Call(self.alias, vec![Value::Var(from)]);
        [self.null(to), v_set(to, named)]
    }
}

/// A store the passes of one loop give to the closures that capture it.
struct Given {
    /// The loop whose passes make it.
    at: u32,
    owner: Owner,
    is_struct: bool,
    /// Each build that takes it: its record, the captured local, and the slot that owns the store
    /// where the slot the closure reads only borrows it.
    takers: Vec<(u16, u16, Option<u16>)>,
    /// The hand-over the frame makes at its end, where the records borrow, with the local it reads.
    hand: Option<(u16, Value)>,
    /// The owning name between the build and the hand-over, or while `host` may read the store.
    kept: Option<u16>,
    /// The struct whose closures borrow the store the frame keeps for it.
    host: Option<u16>,
}

/// What the passes of one function's loops give away, and the operators that say so.
struct Moves {
    given: Vec<Given>,
    names: Names,
    set_ref: u32,
    database: u32,
    is_null: u32,
    free_if: u32,
}

/// Give what each pass captured to the closure that captured it.
pub(super) fn hand_over_each_pass(data: &mut Data, stores: &Stores, d_nr: u32) {
    if crate::keys::pass_handover_off() {
        return;
    }
    let def = data.def(d_nr);
    if !matches!(def.def_type, DefType::Function) {
        return;
    }
    let vars = def.variables();
    let mut found = Found::default();
    found.walk(def.code(), vars, data, 0, false);
    if found.hosted.is_empty() || found.loops == 0 {
        return;
    }
    // A closure that ends with its pass, or in a struct that stays in this frame, borrows: it is
    // no holder here.
    let mut borrowing = handed_host_records(data, vars, def.code());
    borrowing.extend(pass_confined_records(data, vars, def.code()));
    found.stays = staying_structs(def.code(), vars, data);
    let borrows = |r: u16| match vars.tp(r).base() {
        Type::Reference(t, _) => borrowing.contains(t),
        _ => true,
    };
    let mut taken: HashMap<&[u16], Vec<&Capture>> = HashMap::default();
    for c in &found.captures {
        if let Some(Some(b)) = found.backings.get(&c.local)
            && !borrows(c.record)
        {
            taken.entry(b).or_default().push(c);
        }
    }
    let mut made: Vec<&[u16]> = taken.keys().copied().collect();
    made.sort_unstable();
    let given: Vec<Given> = made
        .into_iter()
        .filter_map(|b| found.given(b, &taken[&b], data, stores, vars))
        .collect();
    if given.is_empty() {
        return;
    }
    let mut moves = Moves {
        given,
        names: Names::new(data),
        set_ref: data.def_nr("OpSetDbRef"),
        database: data.def_nr("OpDatabase"),
        is_null: data.def_nr("OpRefIsNull"),
        free_if: data.def_nr("OpFreeRefIfDistinct"),
    };
    let vars = &mut data.definitions[d_nr as usize].variables;
    for (i, g) in moves.given.iter_mut().enumerate() {
        g.owner.declare(&mut moves.names, vars, "pass", i + 1);
        if g.hand.is_some() || g.host.is_some() {
            g.kept = Some(moves.names.declare(vars, &format!("__pass_kept_{}", i + 1)));
        }
    }
    let first = std::mem::take(&mut moves.names.first);
    let mut code = std::mem::replace(&mut data.definitions[d_nr as usize].code, Value::Null);
    moves.place(&mut code, &mut 0, data, data.def(d_nr).variables());
    if let Value::Block(bl) = code.unspan_mut() {
        bl.operators.splice(0..0, first);
    }
    data.definitions[d_nr as usize].code = code;
}

impl Found {
    /// The passes that make `b` and give it to `takers`, or `None` where the frame keeps it.
    fn given(
        &self,
        made: &[u16],
        takers: &[&Capture],
        data: &Data,
        stores: &Stores,
        vars: &Function,
    ) -> Option<Given> {
        let mut hands = made
            .iter()
            .filter_map(|b| Some((*b, self.at_exit.get(b)?.clone())));
        let hand = hands.next();
        let one_hand = hands.next().is_none();
        // The loop whose passes fill the backing; a build may be in a loop inside it.
        let at = *self.fills.get(&made[0])?.first()?;
        let several = made.len() > 1;
        if at == 0
            || made.iter().any(|b| self.fills[b].iter().any(|l| *l != at))
            // One name per store: each literal is this local's, and none is bound after the build.
            || several
                && (!one_hand
                    || takers.iter().any(|c| {
                        c.local != takers[0].local || self.late.contains(&c.local)
                    })
                    || self.backings.iter().any(|(x, of)| {
                        *x != takers[0].local
                            && of.as_ref().is_some_and(|of| {
                                of.iter().any(|b| made.contains(b) && b != x)
                            })
                    }))
            || takers.iter().any(|c| {
                !self.hosted.contains_key(&c.record)
                    || !self.within(c.in_loop, at)
            })
        {
            return None;
        }
        let is_struct = takers[0].local == made[0];
        let mut host = None;
        let first = &self.hosted[&takers[0].record];
        let one = takers.iter().all(|c| c.record == takers[0].record);
        let slots: Vec<Option<u16>> = if hand.is_some() || one {
            // One closure written in place each pass keeps its one backing, and a struct the
            // closure's own slot adopts has no release in the frame.
            if is_struct || (hand.is_none() && first.replaces && self.hosted.len() == 1 && !several)
            {
                return None;
            }
            vec![None; takers.len()]
        } else {
            // Two closures of one field are records of one type, whose read slot borrows
            // (`capture_adoption::mark_borrowed_captures`): each owns by a slot of its own.  One
            // that is displaced with its struct would release the store ahead of the next build.
            // There the frame keeps the store for the struct.
            if takers
                .iter()
                .any(|c| self.hosted[&c.record].field != first.field)
            {
                return None;
            }
            let slots = takers
                .iter()
                .map(|c| owner_slot(data, stores, vars, c.record, c.local).map(Some))
                .collect::<Option<_>>()?;
            if takers.iter().any(|c| !self.hosted[&c.record].replaces) {
                host = first.field.base_var().filter(|h| {
                    self.stays.contains(h)
                        && !data.type_owns_droppable_anywhere(vars.tp(takers[0].local))
                });
                host?;
                vec![None; takers.len()]
            } else {
                slots
            }
        };
        // A build in a loop of its own inside the pass runs again: only a store the frame keeps, or
        // hands over at its end, is given once.
        if hand.is_none() && host.is_none() && takers.iter().any(|c| c.in_loop != at) {
            return None;
        }
        Some(Given {
            at,
            owner: Owner::new(made),
            is_struct,
            takers: takers
                .iter()
                .zip(slots)
                .map(|(c, slot)| (c.record, c.local, slot))
                .collect(),
            hand,
            kept: None,
            host,
        })
    }
}

impl Moves {
    /// What `g` keeps goes to the record the field holds now.
    fn hand_over(&self, g: &Given) -> Option<Value> {
        let kept = g.kept?;
        let (made, mut hand) = g.hand.clone()?;
        crate::parser::collections::rename_var(&mut hand, made, kept);
        Some(v_if(
            Value::Call(self.is_null, vec![Value::Var(kept)]),
            Value::Null,
            Value::Insert(vec![hand, self.names.null(kept)]),
        ))
    }

    /// The statements a pass of loop `at` begins with.
    fn begin(&self, at: u32) -> Vec<Value> {
        let mut out = Vec::new();
        let mut records: Vec<u16> = Vec::new();
        for g in self.given.iter().filter(|g| g.at == at) {
            out.extend(self.hand_over(g));
            if g.is_struct {
                // The pass that made it has released it.
                out.push(self.names.null(g.owner.own));
            } else if g.owner.made.len() > 1 {
                out.extend(g.owner.begin_afresh(&self.names));
            } else {
                out.extend(self.names.name(g.owner.made[0], g.owner.own));
            }
            records.extend(g.takers.iter().map(|t| t.0));
        }
        records.sort_unstable();
        records.dedup();
        out.extend(records.into_iter().map(|r| self.names.null(r)));
        out
    }

    fn made(&self, b: u16, at_start: bool) -> Vec<Value> {
        self.given
            .iter()
            .flat_map(|g| g.owner.follow(b, at_start, &self.names))
            .collect()
    }

    /// The moves that follow statement `op`: a store made is the frame's, and one captured goes to
    /// the closure.
    fn after(&self, op: &Value, vars: &Function, data: &Data) -> Vec<Value> {
        match op.unspan() {
            Value::Set(x, rhs) if matches!(rhs.unspan(), Value::Null) => self.made(*x, true),
            Value::Set(x, rhs) => {
                backing_of(*x, rhs, vars, data).map_or_else(Vec::new, |b| self.made(b, false))
            }
            Value::Call(d, args) if *d == self.database => match args.first().map(Value::unspan) {
                Some(Value::Var(p))
                    if self
                        .given
                        .iter()
                        .any(|g| g.is_struct && g.owner.made[0] == *p) =>
                {
                    self.made(*p, false)
                }
                _ => Vec::new(),
            },
            Value::Call(d, args) if *d == self.set_ref => {
                let [record, _, held] = args.as_slice() else {
                    return Vec::new();
                };
                let (Value::Var(r), Value::Var(x)) = (record.unspan(), held.unspan()) else {
                    return Vec::new();
                };
                let mut out = Vec::new();
                for g in &self.given {
                    let Some((_, _, slot)) = g.takers.iter().find(|t| t.0 == *r && t.1 == *x)
                    else {
                        continue;
                    };
                    if let Some(slot) = slot {
                        let slot = Value::Int(i32::from(*slot));
                        let owns = vec![Value::Var(*r), slot, Value::Var(g.owner.store)];
                        out.push(Value::Call(self.set_ref, owns));
                    }
                    if let (Some(_), Some(kept)) = (g.host, g.kept) {
                        let mut take = vec![Value::Call(self.names.free, vec![Value::Var(kept)])];
                        take.extend(self.names.name(kept, g.owner.store));
                        take.push(self.names.null(g.owner.own));
                        out.push(v_if(
                            Value::Call(self.is_null, vec![Value::Var(g.owner.own)]),
                            Value::Null,
                            Value::Insert(take),
                        ));
                        continue;
                    }
                    out.extend(
                        g.kept
                            .into_iter()
                            .flat_map(|k| self.names.name(k, g.owner.store)),
                    );
                    out.push(self.names.null(g.owner.own));
                }
                out
            }
            _ => Vec::new(),
        }
    }

    fn place(&self, n: &mut Value, loops: &mut u32, data: &Data, vars: &Function) {
        let n = n.unspan_mut();
        let named = |b: u16| {
            self.given
                .iter()
                .find_map(|g| Some((g, g.owner.made.iter().position(|m| *m == b)?)))
        };
        // The frame's hand-over at its end is of what a build took; it releases the rest.
        if let Some((g, k)) = handed_at_exit(n, data).and_then(named)
            && let Some(hand) = self.hand_over(g)
        {
            let rest = Value::Call(self.names.free, vec![Value::Var(g.owner.owns(k))]);
            *n = Value::Insert(vec![hand, rest]);
            return;
        }
        // A release of the store frees what the frame still owns.
        if let Value::Call(d, args) = n
            && (*d == self.names.free || *d == self.free_if)
            && let Some(Value::Var(b)) = args.first().map(Value::unspan)
            && let Some((g, k)) = named(*b)
        {
            args[0] = Value::Var(g.owner.owns(k));
            return;
        }
        // The struct ends, and with it what the frame keeps for its closures.
        if let Value::Call(d, args) = n
            && *d == self.names.free
            && let Some(Value::Var(h)) = args.first().map(Value::unspan)
        {
            let kept: Vec<Value> = self
                .given
                .iter()
                .filter(|g| g.host == Some(*h))
                .filter_map(|g| Some(Value::Call(self.names.free, vec![Value::Var(g.kept?)])))
                .collect();
            if !kept.is_empty() {
                let mut ops = vec![n.clone()];
                ops.extend(kept);
                *n = Value::Insert(ops);
            }
            return;
        }
        let mut out = Vec::new();
        if let Value::Loop(_) = n {
            *loops += 1;
            out = self.begin(*loops);
        }
        n.for_each_child_mut(&mut |c| self.place(c, loops, data, vars));
        let operators = match n {
            Value::Block(b) | Value::Loop(b) => &mut b.operators,
            Value::Insert(ops) => ops,
            _ => return,
        };
        for op in std::mem::take(operators) {
            let after = self.after(&op, vars, data);
            out.push(op);
            out.extend(after);
        }
        *operators = out;
    }
}

/// The stores a record local took from the frame, each as the frame's owning name and the local
/// that still names it: a closure displaced in the pass that built it leaves its captures alone,
/// and they are the frame's again ([`give_back`]).  A store the frame hands over at its end
/// (`__pass_kept_N`) goes to whatever record the field holds then, and is not given back.
pub(super) fn taken_by(
    code: &Value,
    vars: &Function,
    data: &Data,
) -> HashMap<u16, Vec<(u16, u16)>> {
    let mut taken = HashMap::default();
    if (0..vars.count()).any(|v| vars.label(v).starts_with("__pass_own_")) {
        let mut stores = HashMap::default();
        note_taken(code, vars, data, &mut taken, &mut stores);
        for (own, store) in taken.values_mut().flatten() {
            *store = stores.get(own).copied().unwrap_or(*store);
        }
    }
    taken
}

fn note_taken(
    n: &Value,
    vars: &Function,
    data: &Data,
    taken: &mut HashMap<u16, Vec<(u16, u16)>>,
    stores: &mut HashMap<u16, u16>,
) {
    let mut record = None;
    n.unspan().for_each_child(&mut |c| {
        match c.unspan() {
            Value::Call(d, args) if data.def(*d).name() == "OpSetDbRef" => {
                record = match args.first().map(Value::unspan) {
                    Some(Value::Var(r)) => Some(*r),
                    _ => None,
                };
            }
            Value::Set(own, rhs) if vars.label(*own).starts_with("__pass_own_") => {
                let Value::Call(d, args) = rhs.unspan() else {
                    return;
                };
                let number = &vars.label(*own)["__pass_own_".len()..];
                let named = |label: &str| {
                    let label = format!("__pass_{label}_{number}");
                    (0..vars.count()).find(|v| vars.label(*v) == label)
                };
                if let [Value::Var(store)] = args.as_slice() {
                    stores.insert(*own, named("now").unwrap_or(*store));
                } else if data.def(*d).name() == "OpNullRefSentinel"
                    && let Some(r) = record
                    && named("kept").is_none()
                {
                    let of = taken.entry(r).or_default();
                    if of.iter().all(|t| t.0 != *own) {
                        of.push((*own, *own));
                    }
                }
            }
            _ => {}
        }
        note_taken(c, vars, data, taken, stores);
    });
}

/// `emptied`, which clears the local of a displaced closure, with what the closure took given back
/// to the frame.
pub(super) fn give_back(emptied: Value, took: Option<&Vec<(u16, u16)>>, data: &Data) -> Value {
    let Some(took) = took else {
        return emptied;
    };
    let nothing = || Value::Call(data.def_nr("OpNullRefSentinel"), vec![]);
    let mut out = vec![emptied];
    for (own, store) in took {
        let named = Value::Call(data.def_nr("OpRefAlias"), vec![Value::Var(*store)]);
        out.extend([v_set(*own, nothing()), v_set(*own, named)]);
    }
    Value::Insert(out)
}

/// A struct rebuilt in place (`o = H { f: fn() {…} }`) whose old value was copied aside and
/// released whole (`__disp_N`) has released what its closures owned: the write of the new
/// closure, which reads the old record still in the field, releases nothing more.
pub(super) fn release_rebuilt_once(data: &mut Data, d_nr: u32) {
    if crate::keys::pass_handover_off() {
        return;
    }
    let def = data.def(d_nr);
    if !matches!(def.def_type, DefType::Function)
        || !(0..def.variables().count()).any(|v| def.variables().label(v).starts_with("__disp_"))
    {
        return;
    }
    let (copy, free_if) = (
        data.def_nr("OpCopyRecord"),
        data.def_nr("OpFreeRefIfDistinct"),
    );
    let mut code = std::mem::replace(&mut data.definitions[d_nr as usize].code, Value::Null);
    settle(&mut code, data.def(d_nr).variables(), copy, free_if);
    data.definitions[d_nr as usize].code = code;
}

/// [`release_rebuilt_once`] over one node.
fn settle(n: &mut Value, vars: &Function, copy: u32, free_if: u32) {
    let n = n.unspan_mut();
    if let Value::Block(bl) | Value::Loop(bl) = n {
        let mut released: HashSet<u16> = HashSet::default();
        for op in &mut bl.operators {
            op.walk(&mut |m| {
                if let Value::Call(d, args) = m.unspan()
                    && *d == copy
                    && let [from, to, ..] = args.as_slice()
                    && let (Value::Var(o), Value::Var(aside)) = (from.unspan(), to.unspan())
                    && vars.label(*aside).starts_with("__disp_")
                {
                    released.insert(*o);
                }
            });
            if let Value::Block(write) = op.unspan_mut()
                && write.name == "fn_ref_field_set"
            {
                write.operators.retain(|w| {
                    let Value::If(_, then, _) = w.unspan() else {
                        return true;
                    };
                    !matches!(then.unspan(), Value::Call(d, args) if *d == free_if
                        && args.first().and_then(Value::base_var).is_some_and(|o| released.contains(&o)))
                });
            }
        }
    }
    n.for_each_child_mut(&mut |c| settle(c, vars, copy, free_if));
}
