// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! `@FR-E-Place`, `@FR-I-Index` — a written place follows its element, as a walk follows its own
//! (`walk_follow`).
//!
//! `e.ds[i]!.n = f(e)` names its element before `f` runs.  Where `f` inserts, removes or
//! reverses, the element stands at another index afterwards.  The write puts the index in a
//! variable of its own, the compiler writes the fix-up of that variable beside each move, and the
//! place is found with it when the operands are done.  A function that makes the move gets a
//! second form that takes the variable by `&` (`<name>@pf…`).
//!
//! The removal of the element itself, or of what it lies in, leaves no element: the variable is
//! then [`GONE`], and the write lands nowhere (C14).  `x!` in such a place is asked where the
//! place is written, in front of the operands.
//!
//! What moves nothing a place lies in is left as it was written.  A move that is not one of
//! these ([`Event::Unknown`]) leaves the whole write as it was.
//!
//! `LOFT_NO_PLACE_FOLLOW=1` leaves every place as it was; `LOFT_PLACE_FOLLOW=report` names, on
//! stderr, each write that a move reached and what stopped the follow.

mod list_forms;
mod tuple_writes;
pub(crate) use list_forms::Forms;

use super::walk_replace::collect_fnref_targets;
use super::{Data, DefType, Parser, Type, Value, v_block, v_if, v_set};
use crate::data::I32;
use crate::fxhash::FxHashMap;
use crate::variables::Function;
use crate::variables::walk_replace::{PlaceStep, ReplacePlace};
use std::collections::{BTreeMap, HashSet};

/// The index of an element that is gone: below every position from either end.
const GONE: i32 = i32::MIN;

/// The index of an element that was never there, counted from the end past the first.
const ABSENT: i32 = i32::MIN + 1;

/// The callee's body is in a file built apart: such a program is built whole
/// ([`crate::data::Data::whole_only`]).
pub(super) const OTHER_FILE: Stopped = "a function of another file";

/// The function's own file answers that no form of it follows the place ([`list_forms`]).
const FOLLOWED_ELSEWHERE: Stopped = "a function of another file that is not followed";

/// The function's own file has not answered yet: this file is built again when it has.
const NOT_ANSWERED: Stopped = "a function of another file that is still to answer";

const WHY: &str = "a place-followed form (@FR-E-Place)";

/// The name of an index a place is followed by; the scope pass reads such a variable where the
/// place is found, never before the operands (`scopes::args::lift_indices`).
pub(crate) const FOLLOWED: &str = "_follow_at_";

/// How an element read of a place finds its element.
#[derive(Clone, Debug, PartialEq)]
enum At {
    /// By position, in the list this expression names.
    Index(Value, Value),
    /// By key, in the collection this expression names: the same element wherever that stands.
    Keys(Value, Vec<Value>),
}

/// A place with what each of its element reads is found by, the one nearest the root first.
#[derive(Clone, Debug)]
struct Place {
    place: ReplacePlace,
    at: Vec<At>,
}

/// An element read of a followed place: its position in the steps, and the variable that holds
/// its index, or its keys.
#[derive(Clone, Debug)]
pub(crate) struct Level {
    pos: usize,
    index: Option<u16>,
    keys: Vec<Value>,
    /// The position the program wrote, where it is a number.
    written: Option<i32>,
}

/// The written place, as far as its last element read by position.
#[derive(Clone, Debug)]
pub(crate) struct Follow {
    root: u16,
    steps: Vec<PlaceStep>,
    levels: Vec<Level>,
}

impl Follow {
    pub(super) fn root(&self) -> u16 {
        self.root
    }

    /// The same element, the last index of it in `at`.
    pub(super) fn with_index(mut self, at: u16) -> Self {
        if let Some(l) = self.levels.last_mut() {
            l.index = Some(at);
        }
        self
    }
}

/// What a local names.
#[derive(Clone, Debug)]
enum Alias {
    /// A record or list of its own, or one the body just made.
    Own,
    Place(ReplacePlace),
    Unknown,
}

/// The body a followed place or a move of its lists stands in.
#[derive(Default)]
pub(super) struct Body {
    aliases: FxHashMap<u16, Alias>,
    targets: FxHashMap<u16, Vec<(u32, u16)>>,
    /// The closure records the body builds: the places each captures, by slot.
    captures: FxHashMap<u16, BTreeMap<u16, ReplacePlace>>,
    /// The name the followed place is held in, whose own writes are no moves.
    held: Option<u16>,
    /// The parameters a call gave a number.
    numbers: FxHashMap<u16, i32>,
}

/// Where a list or a record lies against a followed place.
enum Meet {
    Apart,
    Unknown,
    /// It holds the place, or is the list one of its elements stands in, when each condition
    /// holds: an element read on the way to it names the followed one.
    Holds {
        steps: usize,
        conds: Vec<Cond>,
    },
}

/// `at` (counted from the end of `list` where negative) names the element `index` follows.
#[derive(Clone, Debug)]
struct Cond {
    list: Value,
    at: Value,
    index: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Move {
    Insert,
    Remove,
    Reverse,
}

/// A parameter of a callee through which it reaches the followed place.
struct Handed {
    param: u16,
    /// The place below that parameter; its levels are the caller's from `from` on.
    below: Follow,
    from: usize,
    conds: Vec<Cond>,
}

enum Event {
    None,
    /// It may move the place's lists in a way nothing here follows; the reason.
    Unknown(&'static str),
    /// The list of level `level` moves.
    Move(Move, usize, Vec<Cond>),
    /// The place lay in a record that is replaced.
    Renew(Vec<Cond>),
    Call(u32, Vec<Handed>),
}

/// What the operands of a write do to its place.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct Effect {
    moves: bool,
    /// The element, or what it lies in, may be gone.
    ends: bool,
    /// A move that takes away the very element the program named, with none beside it
    /// (`shifts`) that puts another in its position first.
    takes: bool,
    shifts: u8,
    kinds: Kinds,
}

impl Effect {
    fn join(&mut self, o: Effect) {
        self.kinds.join(o.kinds);
        self.moves |= o.moves;
        self.ends |= o.ends;
        self.takes |= o.takes;
        self.shifts = self.shifts.saturating_add(o.shifts);
    }

    fn write_is_lost(self) -> bool {
        self.takes && self.shifts == 1
    }
}

pub(super) type Stopped = &'static str;

/// The kinds of move that reach a place.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one flag for each kind, any of which may be there"
)]
pub(super) struct Kinds {
    pub(super) insert: bool,
    pub(super) remove: bool,
    pub(super) reverse: bool,
    pub(super) renew: bool,
    /// More than one of them, or one that may be made more than once.
    pub(super) again: bool,
}

impl Kinds {
    pub(super) fn is_none(self) -> bool {
        !(self.insert || self.remove || self.reverse || self.renew)
    }

    fn join(&mut self, o: Kinds) {
        self.again |= o.again || !(self.is_none() || o.is_none());
        self.insert |= o.insert;
        self.remove |= o.remove;
        self.reverse |= o.reverse;
        self.renew |= o.renew;
    }
}

fn enabled() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_PLACE_FOLLOW").is_some())
}

fn def_file(p: &Parser, d: u32) -> crate::lexer::FileName {
    p.data.def(d).position.file
}

/// A move that was to be followed and got no fix-up: a fault of these rules, told under the
/// report.
fn note_unwritten(vars: &Function, why: Stopped) {
    if report() {
        eprintln!(
            "[place follow] {}: a move without its fix-up: {why}",
            vars.name
        );
    }
}

fn report() -> bool {
    crate::env_once!(std::env::var("LOFT_PLACE_FOLLOW").is_ok_and(|v| v == "report"))
}

/// The operators the follow writes and reads.
#[derive(Clone, Copy)]
pub(super) struct Ops {
    insert: u32,
    remove: u32,
    reverse: u32,
    clear: u32,
    copy: u32,
    len: u32,
    lt: u32,
    le: u32,
    eq: u32,
    add: u32,
    min: u32,
    not: u32,
    is_null: u32,
    pub(super) create_stack: u32,
}

impl Ops {
    fn of(data: &Data) -> Option<Self> {
        let ops = Ops {
            insert: data.def_nr("OpInsertVector"),
            remove: data.def_nr("OpRemoveVector"),
            reverse: data.def_nr("OpReverseVector"),
            clear: data.def_nr("OpClearVector"),
            copy: data.def_nr("OpCopyRecord"),
            len: data.def_nr("OpLengthVector"),
            lt: data.def_nr("OpLtInt"),
            le: data.def_nr("OpLeInt"),
            eq: data.def_nr("OpEqInt"),
            add: data.def_nr("OpAddInt"),
            min: data.def_nr("OpMinInt"),
            not: data.def_nr("OpNot"),
            is_null: data.def_nr("OpRefIsNull"),
            create_stack: data.def_nr("OpCreateStack"),
        };
        [
            ops.insert,
            ops.remove,
            ops.reverse,
            ops.clear,
            ops.copy,
            ops.len,
            ops.lt,
            ops.le,
            ops.eq,
            ops.add,
            ops.min,
            ops.not,
            ops.is_null,
            ops.create_stack,
        ]
        .iter()
        .all(|&d| d != u32::MAX)
        .then_some(ops)
    }

    fn sum(&self, a: Value, b: Value) -> Value {
        Value::Call(self.add, vec![a, b])
    }

    /// The position `at` names in `list`, whose length was `more` greater when it was said.
    fn position(&self, at: &Value, list: &Value, more: i32) -> Value {
        if matches!(at, Value::Int(k) if *k >= 0) {
            return at.clone();
        }
        let len = Value::Call(self.len, vec![list.clone()]);
        let len = if more == 0 {
            len
        } else {
            self.sum(len, Value::Int(more))
        };
        v_if(
            Value::Call(self.lt, vec![at.clone(), Value::Int(0)]),
            self.sum(at.clone(), len),
            at.clone(),
        )
    }

    fn cond(&self, c: &Cond) -> Value {
        Value::Call(
            self.eq,
            vec![self.position(&c.at, &c.list, 0), Value::Var(c.index)],
        )
    }

    /// `then`, where every condition holds.
    fn when(&self, conds: &[Cond], then: Vec<Value>) -> Value {
        let mut out = v_block(then, Type::Void, "place follow");
        for c in conds.iter().rev() {
            out = v_block(
                vec![v_if(self.cond(c), out, Value::Null)],
                Type::Void,
                "place follow",
            );
        }
        out
    }
}

/// An operand that answers the same wherever it is read: a literal or a variable.
pub(super) fn simple(v: &Value) -> bool {
    matches!(v.unspan(), Value::Var(_)) || literal(v)
}

/// A key known here that a form's name can spell ([`spelled_key`]).
fn known_key(v: &Value) -> bool {
    literal(v) && !matches!(v.unspan(), Value::Float(_) | Value::Single(_))
}

fn literal(v: &Value) -> bool {
    matches!(
        v.unspan(),
        Value::Int(_)
            | Value::Long(_)
            | Value::Float(_)
            | Value::Single(_)
            | Value::Boolean(_)
            | Value::Enum(..)
            | Value::Text(_)
    )
}

/// The read inside `x!` as a place spells it, `{ t = read; if !t panic; t }`, with the test.
pub(super) fn unwrapped(v: &Value) -> Option<(u16, &Value, &Value)> {
    let Value::Block(bl) = v.unspan() else {
        return None;
    };
    let [Value::Set(tmp, read), test, tail] = bl.operators.as_slice() else {
        return None;
    };
    (bl.name == "ncr" && matches!(tail.unspan(), Value::Var(t) if t == tmp))
        .then_some((*tmp, &**read, test))
}

impl Parser {
    fn op_name(&self, d: u32) -> &str {
        self.data.def(d).name()
    }

    /// The place `v` names, with what its element reads are found by.
    fn place_with_indices(&self, vars: &Function, v: &Value) -> Option<Place> {
        let place = self.replace_place_in(vars, v)?;
        let mut at = Vec::new();
        self.element_reads(v, &mut at);
        let reads = place
            .steps
            .iter()
            .filter(|s| matches!(s, PlaceStep::Element))
            .count();
        (reads == at.len()).then_some(Place { place, at })
    }

    fn element_reads(&self, v: &Value, out: &mut Vec<At>) {
        let v = crate::use_analysis::through_null_arm(&self.data, v).unspan();
        if let Some((_, read, _)) = unwrapped(v) {
            return self.element_reads(read, out);
        }
        match v {
            Value::Insert(ops) => {
                if let Some(Value::Set(_, place)) = ops.first() {
                    self.element_reads(place, out);
                }
            }
            Value::Call(d, args) if !args.is_empty() => {
                self.element_reads(&args[0], out);
                match self.op_name(*d) {
                    "OpGetVector" | "OpGetVectorNullable" if args.len() == 3 => {
                        out.push(At::Index(args[0].clone(), args[2].unspan().clone()));
                    }
                    "OpVectorRef" | "OpVectorRefNullable" if args.len() == 2 => {
                        out.push(At::Index(args[0].clone(), args[1].unspan().clone()));
                    }
                    "OpGetRecord" => out.push(At::Keys(
                        args[0].clone(),
                        args[3.min(args.len())..]
                            .iter()
                            .map(|k| k.unspan().clone())
                            .collect(),
                    )),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn body_facts(&self, vars: &Function, code: &Value) -> Body {
        let mut aliases: FxHashMap<u16, Alias> = FxHashMap::default();
        code.walk(&mut |n| {
            let Value::Set(v, rhs) = n else { return };
            if vars.is_argument(*v) || matches!(rhs.unspan(), Value::Null) {
                return;
            }
            let named = match rhs.unspan() {
                Value::Call(d, _)
                    if matches!(self.op_name(*d), "OpNewRecord" | "OpInsertVector") =>
                {
                    Alias::Own
                }
                _ => match self.replace_place_in(vars, rhs) {
                    Some(p) if p.root != *v => Alias::Place(p),
                    // @FR-O-Proxy asks copy: a list that names nothing else is the name's own.
                    _ if vars.tp(*v).depend().is_empty()
                        && !matches!(vars.tp(*v).base(), Type::RefVar(_)) =>
                    {
                        Alias::Own
                    }
                    _ => Alias::Unknown,
                },
            };
            aliases
                .entry(*v)
                .and_modify(|old| {
                    let same = match (&*old, &named) {
                        (Alias::Own, Alias::Own) => true,
                        (Alias::Place(a), Alias::Place(b)) => a == b,
                        _ => false,
                    };
                    if !same {
                        *old = Alias::Unknown;
                    }
                })
                .or_insert(named);
        });
        Body {
            aliases,
            targets: collect_fnref_targets(code).into_iter().collect(),
            captures: super::walk_replace::collect_closure_builds(code, vars, &self.data, self)
                .into_iter()
                .map(|(k, v)| (k, v.into_iter().collect()))
                .collect(),
            held: None,
            numbers: FxHashMap::default(),
        }
    }

    /// `place` from the variable that holds it, past the names the body gives a list on the way;
    /// `None` where one of them is not known.  The flag: such a name lies past an element read,
    /// so which element it names is not known here.
    fn past_names(place: &ReplacePlace, body: &Body) -> Option<(ReplacePlace, bool)> {
        let (mut cur, mut past) = (place.clone(), false);
        for _ in 0..8 {
            match body.aliases.get(&cur.root) {
                Some(Alias::Place(base)) => {
                    past |= base.steps.iter().any(|s| matches!(s, PlaceStep::Element));
                    cur = base.with_suffix(&cur.steps);
                }
                Some(Alias::Unknown) => return None,
                Some(Alias::Own) | None => return Some((cur, past)),
            }
        }
        None
    }

    fn meet(&self, p: &Place, follow: &Follow, body: &Body) -> Meet {
        let Some((place, past)) = Self::past_names(&p.place, body) else {
            return Meet::Unknown;
        };
        // What lies at the followed element or below it holds none of the lists it stands in.
        if place.root != follow.root || place.steps.len() >= follow.steps.len() {
            return Meet::Apart;
        }
        let own = p.at.len();
        let reads = place
            .steps
            .iter()
            .filter(|s| matches!(s, PlaceStep::Element))
            .count();
        let (mut conds, mut unsure) = (Vec::new(), past);
        let mut nth = 0;
        for (k, (s, f)) in place.steps.iter().zip(&follow.steps).enumerate() {
            match (s, f) {
                (PlaceStep::Element, PlaceStep::Element) => {
                    // The reads a name hides stand in front of the ones written here.
                    let at = (nth + own).checked_sub(reads).and_then(|i| p.at.get(i));
                    nth += 1;
                    let Some(level) = follow.levels.iter().find(|l| l.pos == k) else {
                        return Meet::Apart;
                    };
                    match (at, level.index) {
                        (Some(At::Index(list, at)), Some(index)) if simple(at) => {
                            if !matches!(at, Value::Var(v) if *v == index) {
                                conds.push(Cond {
                                    list: list.clone(),
                                    at: at.clone(),
                                    index,
                                });
                            }
                        }
                        (Some(At::Keys(_, keys)), None) => {
                            let known = keys.iter().chain(&level.keys).all(known_key);
                            if keys != &level.keys {
                                if known {
                                    return Meet::Apart;
                                }
                                unsure = true;
                            } else if !known {
                                unsure = true;
                            }
                        }
                        _ => unsure = true,
                    }
                }
                _ if s == f => {}
                (PlaceStep::Field { offset: a, .. }, PlaceStep::Field { offset: b, .. })
                    if a == b => {}
                // Two members of a linked group hold the same records.
                _ => {
                    let one = |s: &PlaceStep| ReplacePlace {
                        root: 0,
                        steps: vec![s.clone()],
                        binds_link: false,
                    };
                    if one(s).replaces(&one(f), &self.database) {
                        unsure = true;
                    } else {
                        return Meet::Apart;
                    }
                }
            }
        }
        if unsure {
            Meet::Unknown
        } else {
            Meet::Holds {
                steps: place.steps.len(),
                conds,
            }
        }
    }

    /// Where the list or record `v` names lies against `follow`.
    fn meets(&self, vars: &Function, v: &Value, follow: &Follow, body: &Body) -> Meet {
        if let Some(p) = self.place_with_indices(vars, v) {
            return self.meet(&p, follow, body);
        }
        // A value made here holds no part of a place, nor does a place taken out of its write.
        if let Value::Call(d, args) = v.unspan()
            && self.op_name(*d) == "OpGetField"
            && matches!(args[0], Value::Null)
        {
            return Meet::Apart;
        }
        match v.unspan() {
            Value::Call(d, _) if self.data.def(*d).returned.depend().is_empty() => Meet::Apart,
            Value::Block(b) if b.result.depend().is_empty() => Meet::Apart,
            // A record made in a buffer: the block answers what its last statement names.
            Value::Block(b) if !b.operators.is_empty() => {
                self.meets(vars, &b.operators[b.operators.len() - 1], follow, body)
            }
            v if literal(v) || matches!(v, Value::Null | Value::Tuple(_)) => Meet::Apart,
            _ => Meet::Unknown,
        }
    }

    fn list_event(
        &self,
        vars: &Function,
        list: Option<&Value>,
        follow: &Follow,
        body: &Body,
        then: impl FnOnce(usize, Vec<Cond>) -> Event,
    ) -> Event {
        let Some(list) = list else {
            return Event::Unknown("no list");
        };
        if let (Some(held), Some(p)) = (body.held, self.replace_place_in(vars, list))
            && p.root == held
        {
            return Event::None;
        }
        match self.meets(vars, list, follow, body) {
            Meet::Apart => Event::None,
            Meet::Unknown => Event::Unknown("a list by an unknown name"),
            Meet::Holds { steps, conds } => then(steps, conds),
        }
    }

    /// What `n` itself does to `follow`, its operands left out.
    fn event(&self, vars: &Function, n: &Value, follow: &Follow, body: &Body) -> Event {
        let level_at = |steps: usize| follow.levels.iter().position(|l| l.pos == steps);
        let moved = |how: Move| {
            move |steps: usize, conds: Vec<Cond>| match level_at(steps) {
                Some(l) if follow.levels[l].index.is_some() => Event::Move(how, l, conds),
                Some(_) => Event::Unknown("a keyed collection"),
                None => Event::None,
            }
        };
        let renewed = |steps: usize, conds: Vec<Cond>| {
            if !follow.levels.iter().any(|l| l.pos > steps) {
                Event::None
            } else if follow.levels.iter().any(|l| l.index.is_some()) {
                Event::Renew(conds)
            } else {
                Event::Unknown("a new record under a key")
            }
        };
        match n {
            Value::Set(v, rhs) => match rhs.unspan() {
                Value::Call(d, args) if self.op_name(*d) == "OpInsertVector" => {
                    self.list_event(vars, args.first(), follow, body, moved(Move::Insert))
                }
                // A plain parameter keeps its record; one by link can be given another.
                _ if *v == follow.root && matches!(vars.tp(*v).base(), Type::RefVar(_)) => {
                    Event::Unknown("another record behind a link")
                }
                _ => Event::None,
            },
            Value::Yield(_) | Value::Parallel(_) => Event::Unknown("a yield or parallel block"),
            Value::CallRef(f, args) => {
                let Some([(d, record)]) = body.targets.get(f).map(Vec::as_slice) else {
                    return Event::Unknown("a function value that is not known");
                };
                self.call_event(vars, *d, args, *record, follow, body)
            }
            Value::Call(d, args) => match self.op_name(*d) {
                "OpRemoveVector" => {
                    self.list_event(vars, args.first(), follow, body, moved(Move::Remove))
                }
                "OpReverseVector" => {
                    self.list_event(vars, args.first(), follow, body, moved(Move::Reverse))
                }
                "OpCopyRecord" => self.list_event(vars, args.get(1), follow, body, renewed),
                "OpSortVector" => self.list_event(vars, args.first(), follow, body, |_, _| {
                    Event::Unknown("a sort")
                }),
                "OpRemove" => self.list_event(vars, args.get(1), follow, body, |_, _| {
                    Event::Unknown("a walk's own removal")
                }),
                "OpClear" | "OpKeepRange" | "OpKeepVectorRange" | "OpPrependVector"
                | "OpHashRemove" | "OpClearKeyed" | "OpSetKeyed" => {
                    self.list_event(vars, args.first(), follow, body, |steps, _| {
                        if (follow.levels.iter()).any(|l| l.pos >= steps && l.index.is_some()) {
                            Event::Unknown("another change of a list")
                        } else {
                            Event::None
                        }
                    })
                }
                name if name.starts_with("Op") => Event::None,
                _ => self.call_event(vars, *d, args, u16::MAX, follow, body),
            },
            _ => Event::None,
        }
    }

    /// A call of `d`: the parameters by which it reaches a list of `follow` and may change it.
    fn call_event(
        &self,
        vars: &Function,
        d: u32,
        args: &[Value],
        record: u16,
        follow: &Follow,
        body: &Body,
    ) -> Event {
        let data = &self.data;
        let def = data.def(d);
        let def_body = data.body(d);
        if !matches!(def.def_type, DefType::Function) {
            return Event::None;
        }
        let native = data.is_native_callee(d);
        if native && crate::shared_call::pure_native(data, d) {
            return Event::None;
        }
        let params = def_body.variables.arguments();
        let mut handed: Vec<Handed> = Vec::new();
        for (i, a) in args.iter().enumerate() {
            let heap = def.attributes().get(i).is_none_or(|p| {
                let holds = match p.typedef.base() {
                    // A link to a plain value leads to no list.
                    Type::RefVar(t) => !crate::data::is_scalar(t),
                    _ => crate::data::holds_dbref(&p.typedef),
                };
                holds && !(p.hidden || p.constant || p.value_const)
            });
            if !heap {
                continue;
            }
            let param = params
                .get(i)
                .copied()
                .unwrap_or_else(|| u16::try_from(i).unwrap_or(u16::MAX));
            // A link to a variable leads where the variable does.
            let a = match a.unspan() {
                Value::Call(c, of) if self.op_name(*c) == "OpCreateStack" && of.len() == 1 => {
                    &of[0]
                }
                _ => a,
            };
            match self.list_event(vars, Some(a), follow, body, |steps, conds| {
                Event::Move(Move::Insert, steps, conds)
            }) {
                Event::None => {}
                Event::Move(_, steps, conds) => {
                    handed.extend(below(follow, param, steps, &[], conds));
                }
                _ => return Event::Unknown("an argument by an unknown name"),
            }
        }
        if record != u16::MAX {
            let Some(slots) = body.captures.get(&record) else {
                return Event::Unknown("a closure made elsewhere");
            };
            let Some(param) = def_body
                .variables
                .arguments()
                .into_iter()
                .find(|&a| def_body.variables.label(a) == "__closure")
            else {
                return Event::Unknown("a closure without its record");
            };
            for (slot, place) in slots {
                let p = Place {
                    place: place.clone(),
                    at: Vec::new(),
                };
                match self.meet(&p, follow, body) {
                    Meet::Apart => {}
                    Meet::Unknown => return Event::Unknown("a capture by an unknown name"),
                    Meet::Holds { steps, conds } => {
                        let slot = PlaceStep::Field {
                            struct_tp: u16::MAX,
                            offset: *slot,
                        };
                        handed.extend(below(follow, param, steps, &[slot], conds));
                    }
                }
            }
        }
        if handed.is_empty() {
            return Event::None;
        }
        let no_body = matches!(def_body.code.unspan(), Value::Null);
        if no_body && native {
            return Event::Unknown("a native function");
        }
        // Which calls a file asks after is read off the headers, the same where the body is here.
        let shared = self.form_is_shared(d);
        if no_body || shared {
            handed.retain(|h| self.placed_moves(d, h));
        }
        if handed.is_empty() {
            Event::None
        } else if no_body && !shared {
            Event::Unknown(OTHER_FILE)
        } else {
            Event::Call(d, handed)
        }
    }

    /// Does `d` reorder a list of `handed` or put another record in the place of one, as its
    /// header says?
    fn placed_moves(&self, d: u32, handed: &Handed) -> bool {
        let Some(fact) = self.moves_fact(d) else {
            return true;
        };
        fact.split(' ')
            .any(|token| self.effect_meets(token, handed))
    }

    /// Is `token` of the fact [`crate::scopes::FACT_WALK_EFFECTS`] a move of a list `handed` lies in?
    fn effect_meets(&self, token: &str, handed: &Handed) -> bool {
        let same = |a: &PlaceStep, b: &PlaceStep| match (a, b) {
            (PlaceStep::Field { offset: a, .. }, PlaceStep::Field { offset: b, .. }) => a == b,
            (PlaceStep::Deeper, _) => true,
            _ => a == b,
        };
        let (head, steps) = token.split_once('=').unwrap_or((token, ""));
        matches!(head.as_bytes().first(), Some(b'r' | b'm'))
            && head[1..].parse() == Ok(handed.param)
            && {
                let steps = self.steps_of(steps);
                steps.len() <= handed.below.steps.len()
                    && steps
                        .iter()
                        .zip(&handed.below.steps)
                        .all(|(a, b)| same(a, b))
            }
    }

    /// What running `code` does to `follow`; the reason where that is not followed.
    fn effect(
        &self,
        vars: &Function,
        code: &Value,
        follow: &Follow,
        body: &Body,
        seen: &mut HashSet<String>,
    ) -> Result<Effect, Stopped> {
        let mut out = Effect::default();
        let mut stopped = None;
        // Under a condition it may not run at all.
        let runs = !code.any_node(&mut |n| matches!(n, Value::If(..) | Value::Loop(_)));
        let number = |v: &Value| match v.unspan() {
            Value::Int(k) => Some(*k),
            Value::Var(v) => body.numbers.get(v).copied(),
            _ => None,
        };
        // The conditions under which a move meets the place hold for the numbers written.
        let same = |conds: &[Cond]| {
            conds.iter().all(|c| {
                let level = follow.levels.iter().find(|l| l.index == Some(c.index));
                number(&c.at).is_some_and(|at| level.is_some_and(|l| l.written == Some(at)))
            })
        };
        code.walk(&mut |n| {
            if stopped.is_some() || matches!(n, Value::Span(_)) {
                return;
            }
            match self.event(vars, n, follow, body) {
                Event::None => {}
                Event::Unknown(why) => stopped = Some(why),
                Event::Move(how, level, conds) => {
                    let at = match n {
                        Value::Call(_, args) if how == Move::Remove => args.get(2).and_then(number),
                        _ => None,
                    };
                    out.join(Effect {
                        moves: true,
                        ends: how == Move::Remove,
                        takes: runs
                            && at.is_some()
                            && at == follow.levels[level].written
                            && same(&conds),
                        shifts: 1,
                        kinds: Kinds {
                            insert: how == Move::Insert,
                            remove: how == Move::Remove,
                            reverse: how == Move::Reverse,
                            ..Kinds::default()
                        },
                    });
                }
                Event::Renew(conds) => out.join(Effect {
                    moves: true,
                    ends: true,
                    takes: runs && same(&conds),
                    shifts: 1,
                    kinds: Kinds {
                        renew: true,
                        ..Kinds::default()
                    },
                }),
                Event::Call(d, handed) => {
                    let args: &[Value] = match n {
                        Value::Call(_, a) | Value::CallRef(_, a) => a,
                        _ => &[],
                    };
                    let numbers: Vec<_> = args.iter().map(number).collect();
                    match self.callee_effect(d, &numbers, &handed, seen) {
                        Ok(mut e) => {
                            e.takes &= runs && handed.iter().all(|h| same(&h.conds));
                            out.join(e);
                        }
                        Err(why) => stopped = Some(why),
                    }
                }
            }
        });
        out.kinds.again |=
            !out.kinds.is_none() && code.any_node(&mut |n| matches!(n, Value::Loop(_)));
        stopped.map_or(Ok(out), Err)
    }

    fn callee_effect(
        &self,
        d: u32,
        numbers: &[Option<i32>],
        handed: &[Handed],
        seen: &mut HashSet<String>,
    ) -> Result<Effect, Stopped> {
        if self.form_is_shared(d) {
            self.shared_effect(d, numbers, handed)
        } else {
            self.body_effect(d, numbers, handed, seen)
        }
    }

    /// [`Self::callee_effect`], read off the body of `d`.
    fn body_effect(
        &self,
        d: u32,
        numbers: &[Option<i32>],
        handed: &[Handed],
        seen: &mut HashSet<String>,
    ) -> Result<Effect, Stopped> {
        let def = self.data.def(d);
        let def_body = self.data.body(d);
        if matches!(def_body.code.unspan(), Value::Null) {
            return Err(OTHER_FILE);
        }
        let mut out = Effect::default();
        let mut facts = None;
        for h in handed {
            let mut below = h.below.clone();
            for (k, l) in below.levels.iter_mut().enumerate() {
                if l.index.is_some() {
                    l.index = Some(u16::MAX - 1 - u16::try_from(k).unwrap_or(0));
                }
            }
            if !seen.insert(format!(
                "{d} {} {:?} {:?}",
                h.param, below.steps, below.levels
            )) {
                // Reached before: what it moves counts, and may be made once more.
                out.kinds.again = true;
                continue;
            }
            let facts = facts.get_or_insert_with(|| {
                let mut facts = self.body_facts(&def_body.variables, &def_body.code);
                let params = def_body.variables.arguments();
                facts.numbers = (params.into_iter().zip(numbers))
                    .filter_map(|(p, n)| n.map(|n| (p, n)))
                    .collect();
                facts
            });
            out.join(self.effect(&def_body.variables, &def_body.code, &below, facts, seen)?);
        }
        if !out.moves {
            return Ok(out);
        }
        if def_body.variables.done {
            return Err("a function of a finished file");
        }
        if def.returned_ref || matches!(def.returned.base(), Type::Iterator(..)) {
            return Err("a function that answers a place");
        }
        // The indices arrive behind the parameters the program wrote, each of which is the
        // variable of its own number.
        let params = def_body.variables.arguments();
        let closure = params
            .iter()
            .any(|&a| def_body.variables.label(a) == "__closure");
        if numbers.len() + usize::from(closure) != def.attributes().len()
            || params.len() != def.attributes().len()
            || (0..written_params(def)).any(|i| usize::from(params[i]) != i)
        {
            return Err("a function called with other parameters than it has");
        }
        if handed.len() > 1 && handed.iter().any(|h| !h.conds.is_empty()) {
            return Err("two ways to the list");
        }
        Self::answer_beside_a_move(def, handed).map(|()| out)
    }

    /// What a call that moves the followed element only under a condition may answer.
    fn answer_beside_a_move(
        def: &crate::data::Definition,
        handed: &[Handed],
    ) -> Result<(), Stopped> {
        if handed.iter().any(|h| !h.conds.is_empty())
            && !(matches!(def.returned.base(), Type::Void) || crate::data::is_scalar(&def.returned))
        {
            return Err("a list or record answered beside a move in an element");
        }
        Ok(())
    }

    // ── The fix-ups beside the moves ──

    /// Writes beside each move `code` makes the fix-up of the indices of `follow`, and names the
    /// followed form of each function that makes one.  [`Self::effect`] has answered that every
    /// move in it can be followed.
    fn fix_up(
        &mut self,
        vars: &mut Function,
        code: &mut Value,
        follow: &Follow,
        body: &Body,
        ops: Ops,
    ) {
        code.for_each_child_mut(&mut |c| self.fix_up(vars, c, follow, body, ops));
        if matches!(code, Value::Span(_)) {
            return;
        }
        match self.event(vars, code, follow, body) {
            Event::None => {}
            Event::Unknown(why) => note_unwritten(vars, why),
            Event::Move(how, level, conds) => {
                let Some(index) = follow.levels[level].index else {
                    return;
                };
                let gone = below_level(follow, level);
                *code = move_with_fix_up(
                    std::mem::replace(code, Value::Null),
                    how,
                    index,
                    &gone,
                    &conds,
                    vars,
                    ops,
                );
            }
            Event::Renew(conds) => {
                let last = follow.levels.iter().rev().find_map(|l| l.index);
                let gone = last
                    .map(|i| v_set(i, Value::Int(GONE)))
                    .into_iter()
                    .collect();
                let write = std::mem::replace(code, Value::Null);
                *code = Value::Insert(vec![write, ops.when(&conds, gone)]);
            }
            Event::Call(d, handed) => {
                let given = match &*code {
                    Value::Call(_, args) | Value::CallRef(_, args) => args.len(),
                    _ => 0,
                };
                // A callee that leaves the lists as they are stays as it is.
                match self.callee_effect(d, &vec![None; given], &handed, &mut HashSet::new()) {
                    Ok(e) if e.moves => {}
                    Ok(_) => return,
                    Err(why) => return note_unwritten(vars, why),
                }
                let from = handed.iter().map(|h| h.from).min().unwrap_or(0);
                let form = if self.form_is_shared(d) {
                    self.shared_form(d, &handed)
                } else {
                    Some(self.followed_form(d, &handed, follow, from, ops))
                };
                let Some(form) = form else {
                    return note_unwritten(vars, NOT_ANSWERED);
                };
                let (mut args, record) = match std::mem::replace(code, Value::Null) {
                    Value::Call(_, args) => (args, u16::MAX),
                    Value::CallRef(f, args) => (args, body.targets[&f][0].1),
                    _ => return,
                };
                if record != u16::MAX {
                    args.push(Value::Var(record));
                }
                let conds = handed[0].conds.clone();
                let given: Vec<u16> = follow.levels[from..]
                    .iter()
                    .filter_map(|l| l.index)
                    .collect();
                let behind = written_params(self.data.def(d));
                let hidden = args.split_off(behind);
                if report() {
                    let of = self.data.def(form);
                    eprintln!("[place follow] {} of {}", of.name(), of.position.file);
                }
                *code = self.call_form(vars, form, (args, hidden), &given, &conds, ops);
            }
        }
    }

    /// `form(args, &index…)`.  Where the callee has the element only under a condition, it gets a
    /// copy of each index, handed back when the condition held.
    fn call_form(
        &self,
        vars: &mut Function,
        form: u32,
        (mut args, hidden): (Vec<Value>, Vec<Value>),
        given: &[u16],
        conds: &[Cond],
        ops: Ops,
    ) -> Value {
        let by_ref = |vars: &Function, v: u16| {
            if matches!(vars.tp(v).base(), Type::RefVar(_)) {
                Value::Var(v)
            } else {
                Value::Call(ops.create_stack, vec![Value::Var(v)])
            }
        };
        if conds.is_empty() {
            args.extend(given.iter().map(|&v| by_ref(vars, v)));
            args.extend(hidden);
            return Value::Call(form, args);
        }
        let mut local = |tp: &Type| {
            let v = vars.add_unique("follow", tp, u16::MAX);
            vars.defined(v);
            v
        };
        let same = local(&Type::Boolean);
        let mut out = vec![v_set(same, Value::Boolean(true))];
        for c in conds {
            out.push(v_set(
                same,
                v_if(Value::Var(same), ops.cond(c), Value::Boolean(false)),
            ));
        }
        let mut back = Vec::new();
        for &v in given {
            let copy = local(&I32);
            out.push(v_set(
                copy,
                v_if(Value::Var(same), Value::Var(v), Value::Int(GONE)),
            ));
            args.push(Value::Call(ops.create_stack, vec![Value::Var(copy)]));
            back.push(v_set(v, Value::Var(copy)));
        }
        args.extend(hidden);
        let result = self.data.def(form).returned.clone();
        let answer = (!matches!(result.base(), Type::Void)).then(|| local(&result));
        let call = Value::Call(form, args);
        out.push(answer.map_or(call.clone(), |a| v_set(a, call)));
        out.push(v_if(
            Value::Var(same),
            v_block(back, Type::Void, "place follow"),
            Value::Null,
        ));
        if let Some(a) = answer {
            out.push(Value::Var(a));
        }
        v_block(out, result, "place follow")
    }

    /// The form of `d` that keeps the indices of the place it reaches through `handed`: they
    /// arrive by `&` behind the parameters the program wrote, one for each level from `from` on.
    fn followed_form(
        &mut self,
        d: u32,
        handed: &[Handed],
        follow: &Follow,
        from: usize,
        ops: Ops,
    ) -> u32 {
        let mut name = format!("{}@pf", self.data.def(d).name());
        for h in handed {
            name.push_str(&spelled(h));
        }
        self.form_named(d, &name, handed, follow, from, ops)
    }

    /// The form of `d` called `name`, made where it is not there yet.
    fn form_named(
        &mut self,
        d: u32,
        name: &str,
        handed: &[Handed],
        follow: &Follow,
        from: usize,
        ops: Ops,
    ) -> u32 {
        let of = self.data.def(d);
        let key = crate::data::made_key(name, of.made);
        let known = self.data.source_nr(of.source, &key);
        if known != u32::MAX {
            return known;
        }
        let form = self.data.add_ir_twin(
            d,
            crate::twins::Assumption::PlaceFollowed(handed[0].param),
            name,
            WHY,
        );
        self.fill_form(form, handed, follow, from, ops);
        form
    }

    /// Gives `form` a parameter for the index of each level of `levels`; which one each got.
    fn index_params(&mut self, form: u32, levels: &[Level]) -> Vec<Option<u16>> {
        let by_ref = Type::RefVar(Box::new(I32.clone()));
        let mut at = written_params(self.data.def(form));
        levels
            .iter()
            .map(|l| {
                l.index.map(|_| {
                    at += 1;
                    crate::shared_call::insert_param(&mut self.data, form, at - 1, &by_ref)
                })
            })
            .collect()
    }

    /// Writes the indices of `follow` into `form`, a copy of the function that is `handed` them.
    fn fill_form(&mut self, form: u32, handed: &[Handed], follow: &Follow, from: usize, ops: Ops) {
        let outer = self.follow_for(form);
        let first = written_params(self.data.def(form));
        let given = self.index_params(form, &follow.levels[from..]);
        let at = first + given.iter().flatten().count();
        let mut vars = self.data.body(form).variables.clone();
        let mut code = self.data.body(form).code.clone();
        let body = self.body_facts(&vars, &code);
        for h in handed {
            let mut below = h.below.clone();
            if usize::from(below.root) >= first {
                below.root += u16::try_from(at - first).unwrap_or(0);
            }
            for (k, l) in below.levels.iter_mut().enumerate() {
                l.index = given[h.from - from + k];
            }
            self.fix_up(&mut vars, &mut code, &below, &body, ops);
        }
        let def_body = &mut self.data.bodies[form as usize];
        def_body.variables = vars;
        def_body.code = code;
        self.follow_for(outer);
    }

    // ── The written place ──

    /// Every write of the program whose operands move its element.
    pub(crate) fn follow_written_places(&mut self) {
        if !enabled() {
            return;
        }
        let Some(ops) = Ops::of(&self.data) else {
            return;
        };
        self.declare_asked_forms();
        let mut d = 0;
        // A form made on the way is a function like the others.
        while d < self.data.definitions() {
            self.follow_for(d);
            let def = self.data.def(d);
            let def_body = self.data.body(d);
            if matches!(def.def_type, DefType::Function)
                && !def_body.variables.done
                && !matches!(def_body.code.unspan(), Value::Null)
                && self.may_write_a_moved_place(&def_body.code)
            {
                let mut code = def_body.code.clone();
                let mut vars = def_body.variables.clone();
                let body = self.body_facts(&vars, &code);
                let mut writes = Writes {
                    function: d,
                    line: def.position.line,
                    at: None,
                    body,
                    ops,
                    changed: false,
                };
                let mut before = Vec::new();
                self.follow_writes_in(&mut vars, &mut code, &mut before, true, &mut writes);
                if writes.changed {
                    if report() {
                        eprintln!(
                            "[place follow] {} of {} follows",
                            vars.name,
                            def_file(self, d)
                        );
                    }
                    let def_body = &mut self.data.bodies[d as usize];
                    def_body.code = code;
                    def_body.variables = vars;
                }
            }
            d += 1;
        }
        self.finish_forms(ops);
    }

    /// Does `code` read an element by position, and hold a move or a call that may make one?
    fn may_write_a_moved_place(&self, code: &Value) -> bool {
        let (mut reads, mut moves) = (false, false);
        code.any_node(&mut |n| {
            match n {
                Value::Call(d, _) => {
                    let name = self.op_name(*d);
                    reads |= name.starts_with("OpGetVector") || name.starts_with("OpVectorRef");
                    reads |= self.data.def(*d).returned_ref;
                    moves |= !name.starts_with("Op")
                        || matches!(
                            name,
                            "OpInsertVector"
                                | "OpRemoveVector"
                                | "OpReverseVector"
                                | "OpClearVector"
                                | "OpCopyRecord"
                        );
                }
                Value::CallRef(..) => moves = true,
                _ => {}
            }
            reads && moves
        })
    }

    /// The writes in `v`, the inner ones first.  What a write needs in front of it goes to
    /// `before`, which stands in front of the statement `v` lies in; `whole`: `v` is all of it.
    fn follow_writes_in(
        &mut self,
        vars: &mut Function,
        v: &mut Value,
        before: &mut Vec<Value>,
        whole: bool,
        w: &mut Writes,
    ) {
        match v {
            Value::Span(b) => {
                let outer = w.at;
                w.at = outer.or(Some(b.0));
                self.follow_writes_in(vars, &mut b.1, before, whole, w);
                w.at = outer;
            }
            Value::Block(b) if crate::scopes::tuple_slots::is_tuple_write(b) => {
                self.follow_in_members(vars, &mut b.operators, w);
                self.follow_tuple(vars, &mut b.operators, w);
            }
            Value::Block(_) | Value::Loop(_) | Value::Insert(_) => {
                let list = match v {
                    Value::Block(b) | Value::Loop(b) => &mut b.operators,
                    Value::Insert(ops) => ops,
                    _ => return,
                };
                let mut out = Vec::with_capacity(list.len());
                let outer = w.at;
                for mut op in std::mem::take(list) {
                    if let Value::Line(n) = op {
                        (w.line, w.at) = (n, None);
                    }
                    let mut front = Vec::new();
                    self.follow_writes_in(vars, &mut op, &mut front, true, w);
                    out.append(&mut front);
                    out.push(op);
                }
                w.at = outer;
                self.follow_held_places(vars, &mut out, w);
                *list = out;
                let grouped = match v {
                    Value::Block(b) => {
                        matches!(b.name, "insert" | "group_elem_remove")
                            && self.follow_group(vars, &mut b.operators, w)
                    }
                    Value::Insert(ops) => self.follow_group(vars, ops, w),
                    _ => false,
                };
                if !grouped && matches!(v, Value::Block(b) if b.name == "insert") {
                    self.follow_write(vars, v, before, whole, w);
                }
            }
            Value::If(test, then, other) => {
                self.follow_writes_in(vars, test, before, false, w);
                for arm in [then, other] {
                    let mut front = Vec::new();
                    self.follow_writes_in(vars, arm, &mut front, true, w);
                    if !front.is_empty() {
                        front.push(std::mem::replace(&mut **arm, Value::Null));
                        **arm = Value::Insert(front);
                    }
                }
            }
            Value::Set(x, value) => {
                let link = matches!(vars.tp(*x).base(), Type::RefVar(_)) || vars.is_amp_link(*x);
                self.follow_writes_in(vars, value, before, whole, w);
                if link && whole {
                    self.follow_place_alone(vars, value, before, w);
                }
            }
            Value::Drop(value) | Value::Return(value) => {
                self.follow_writes_in(vars, value, before, whole, w);
            }
            _ => {
                v.for_each_child_mut(&mut |c| self.follow_writes_in(vars, c, before, false, w));
                if matches!(v, Value::Call(..)) {
                    self.follow_write(vars, v, before, whole, w);
                }
            }
        }
    }

    /// The followed place `place` names, its indices not yet in variables; `None` where no
    /// element of it is read by position, or a name on the way is not known.
    fn follow_of(&self, vars: &Function, place: &Value, body: &Body) -> Option<Follow> {
        let p = self.place_with_indices(vars, place)?;
        let (named, _) = Self::past_names(&p.place, body)?;
        let hidden = named.steps.len() - p.place.steps.len();
        let mut at = p.at.iter();
        let mut levels = Vec::new();
        for (k, s) in named.steps.iter().enumerate() {
            if !matches!(s, PlaceStep::Element) {
                continue;
            }
            if k < hidden {
                // An element a name was bound to: the name keeps it.
                return None;
            }
            levels.push(match at.next()? {
                At::Index(_, x) => Level {
                    written: match x.unspan() {
                        Value::Int(k) => Some(*k),
                        _ => None,
                    },
                    pos: k,
                    index: Some(u16::MAX - 1 - u16::try_from(levels.len()).ok()?),
                    keys: Vec::new(),
                },
                At::Keys(_, keys) => Level {
                    written: None,
                    pos: k,
                    index: None,
                    keys: keys.clone(),
                },
            });
        }
        levels.iter().find(|l| l.index.is_some())?;
        let mut steps = named.steps;
        steps.truncate(levels.last()?.pos + 1);
        Some(Follow {
            root: named.root,
            steps,
            levels,
        })
    }

    /// What finding `place` does to the elements it has already read: a later index or key of it
    /// may move an earlier one's.
    fn effect_of_indices(
        &self,
        vars: &Function,
        place: &Value,
        body: &Body,
        seen: &mut HashSet<String>,
    ) -> Result<Effect, Stopped> {
        let mut out = Effect::default();
        let Some(p) = self.place_with_indices(vars, place) else {
            return Ok(out);
        };
        for at in p.at.iter().skip(1) {
            let (list, operands) = match at {
                At::Index(list, x) => (list, std::slice::from_ref(x)),
                At::Keys(list, keys) => (list, keys.as_slice()),
            };
            if operands.iter().all(simple) {
                continue;
            }
            if let Some(follow) = self.follow_of(vars, list, body) {
                for x in operands {
                    seen.clear();
                    out.join(self.effect(vars, x, &follow, body, seen)?);
                }
            }
        }
        Ok(out)
    }

    /// Puts each index of `place` in a variable on `front`, in the order they are written, each
    /// later one followed over the earlier.  With `ends`, `x!` is asked there as well, and the
    /// place itself then answers an absent element.
    #[expect(
        clippy::too_many_arguments,
        reason = "the place, and what stands around it"
    )]
    pub(super) fn settle(
        &mut self,
        vars: &mut Function,
        place: &mut Value,
        ends: bool,
        front: &mut Vec<Value>,
        given: &mut Vec<Option<u16>>,
        body: &Body,
        ops: Ops,
    ) -> Result<(), Stopped> {
        if let Value::Span(b) = place {
            return self.settle(vars, &mut b.1, ends, front, given, body, ops);
        }
        if unwrapped(place).is_some() {
            let Value::Block(b) = place else {
                return Err("a place of another shape");
            };
            let Value::Set(tmp, read) = &mut b.operators[0] else {
                return Err("a place of another shape");
            };
            let tmp = *tmp;
            self.settle(vars, read, ends, front, given, body, ops)?;
            if ends {
                let read = (**read).clone();
                let mut test = b.operators[1].clone();
                test.map_nodes(&mut |n| {
                    if matches!(n, Value::Var(v) if *v == tmp) {
                        *n = read.clone();
                    }
                });
                // Where a later index took away what an earlier one named, nothing is absent
                // that the program named: the write goes nowhere.
                for i in given[..given.len().saturating_sub(1)].iter().flatten() {
                    let gone = Value::Call(ops.eq, vec![Value::Var(*i), Value::Int(GONE)]);
                    test = v_if(gone, Value::Null, test);
                }
                front.push(test);
                *place = self.plain_read(read);
            }
            return Ok(());
        }
        match place {
            Value::Var(_) => Ok(()),
            Value::Insert(steps) => match steps.first_mut() {
                Some(Value::Set(_, place)) => {
                    self.settle(vars, place, ends, front, given, body, ops)
                }
                _ => Err("a place of another shape"),
            },
            Value::Call(d, args) if !args.is_empty() => {
                let name = self.data.def(*d).name().to_string();
                self.settle(vars, &mut args[0], ends, front, given, body, ops)?;
                let index = match name.as_str() {
                    "OpGetVector" | "OpGetVectorNullable" => Some(2),
                    "OpVectorRef" | "OpVectorRefNullable" => Some(1),
                    "OpGetRecord" => None,
                    "OpGetField" | "OpGetDbRef" | "OpVarRef" | "OpCreateStack" => return Ok(()),
                    _ => return Err("a place of another shape"),
                };
                let follow = self.follow_of(vars, &args[0], body).map(|mut f| {
                    for (l, v) in f.levels.iter_mut().zip(given.iter()) {
                        l.index = *v;
                    }
                    f
                });
                if let Some(at) = index {
                    let list = args[0].clone();
                    let mut x = std::mem::replace(&mut args[at], Value::Null);
                    if let Some(f) = &follow {
                        self.fix_up(vars, &mut x, f, body, ops);
                    }
                    let i = vars.add_unique(&FOLLOWED[1..FOLLOWED.len() - 1], &I32, u16::MAX);
                    vars.defined(i);
                    let counted = matches!(x.unspan(), Value::Int(k) if *k >= 0);
                    front.push(v_set(i, x));
                    if !counted {
                        let len = Value::Call(ops.len, vec![list]);
                        let below = |then: Vec<Value>| {
                            v_if(
                                Value::Call(ops.lt, vec![Value::Var(i), Value::Int(0)]),
                                v_block(then, Type::Void, "place follow"),
                                Value::Null,
                            )
                        };
                        front.push(below(vec![
                            v_set(i, ops.sum(Value::Var(i), len)),
                            below(vec![v_set(i, Value::Int(ABSENT))]),
                        ]));
                    }
                    args[at] = Value::Var(i);
                    given.push(Some(i));
                    return Ok(());
                }
                for key in args.iter_mut().skip(3) {
                    self.settle_key(vars, key, follow.as_ref(), front, body, ops)?;
                }
                given.push(None);
                Ok(())
            }
            _ => Err("a place of another shape"),
        }
    }

    /// Puts `key` in a variable on `front`, the moves in it followed.
    fn settle_key(
        &mut self,
        vars: &mut Function,
        key: &mut Value,
        follow: Option<&Follow>,
        front: &mut Vec<Value>,
        body: &Body,
        ops: Ops,
    ) -> Result<(), Stopped> {
        if simple(key) {
            return Ok(());
        }
        let tp = match key.unspan() {
            Value::Call(d, _) => self.data.def(*d).returned.clone(),
            Value::Block(b) => b.result.clone(),
            _ => return Err("a key of another shape"),
        };
        if !crate::data::is_scalar(&tp) {
            return Err("a key that is no number");
        }
        let mut made = std::mem::replace(key, Value::Null);
        if let Some(f) = follow {
            self.fix_up(vars, &mut made, f, body, ops);
        }
        let k = vars.add_unique("follow_key", &tp, u16::MAX);
        vars.defined(k);
        front.push(v_set(k, made));
        *key = Value::Var(k);
        Ok(())
    }

    /// `read`, an element read under `x!`, as the read an absent element may answer.
    fn plain_read(&self, mut read: Value) -> Value {
        if let Value::Call(d, _) = read.unspan_mut()
            && let Some(plain) = self.op_name(*d).strip_suffix("Nullable")
        {
            *d = self.data.def_nr(plain);
        }
        read
    }

    /// `follow_of` of a settled place, its levels at the variables `given`.
    fn followed_by(
        &self,
        vars: &Function,
        place: &Value,
        given: &[Option<u16>],
        body: &Body,
    ) -> Option<Follow> {
        let mut f = self.follow_of(vars, place, body)?;
        for (l, v) in f.levels.iter_mut().zip(given) {
            l.index = *v;
        }
        Some(f)
    }

    /// `__place = <the place>; …`, a place its write names more than once: found again at each
    /// use where what runs between moves its element.
    fn follow_held_places(&mut self, vars: &mut Function, list: &mut Vec<Value>, w: &mut Writes) {
        let mut at = 0;
        while at < list.len() {
            let Value::Set(held, place) = list[at].unspan() else {
                at += 1;
                continue;
            };
            let held = *held;
            if !vars.is_place_temp(held) {
                at += 1;
                continue;
            }
            let uses = |op: &Value| op.any_node(&mut |n| matches!(n, Value::Var(v) if *v == held));
            let Some(mut end) = list.iter().rposition(uses) else {
                at += 1;
                continue;
            };
            let mut place = (**place).clone();
            if self.starts_at_a_link(&place) {
                let beside = list[at + 1..=end].to_vec();
                let mut front = Vec::new();
                if let Some(named) = self.linked_place(vars, place.clone(), &beside, &mut front, w)
                {
                    list[at] = v_set(held, named.clone());
                    let new = front.len();
                    list.splice(at..at, front);
                    (at, end, place) = (at + new, end + new, named);
                }
            }
            let Some(follow) = self.follow_of(vars, &place, &w.body) else {
                at += 1;
                continue;
            };
            w.body.held = Some(held);
            let mut seen = HashSet::new();
            let found = self
                .effect_of_indices(vars, &place, &w.body, &mut seen)
                .and_then(|mut e| {
                    for op in &list[at + 1..=end] {
                        seen.clear();
                        e.join(self.effect(vars, op, &follow, &w.body, &mut seen)?);
                    }
                    Ok(e)
                });
            let mut taken = 1;
            match found {
                Ok(e) if e.moves => {
                    if e.write_is_lost() {
                        self.tell_lost(w);
                    }
                    let (mut path, mut front, mut given) = (place, Vec::new(), Vec::new());
                    let settled = self.settle(
                        vars, &mut path, e.ends, &mut front, &mut given, &w.body, w.ops,
                    );
                    match settled {
                        Ok(()) => {
                            if let Some(f) = self.followed_by(vars, &path, &given, &w.body) {
                                for op in &mut list[at + 1..=end] {
                                    self.fix_up(vars, op, &f, &w.body, w.ops);
                                    op.map_nodes(&mut |n| {
                                        if matches!(n, Value::Var(v) if *v == held) {
                                            *n = path.clone();
                                        }
                                    });
                                }
                                taken = front.len();
                                list.splice(at..=at, front);
                                w.changed = true;
                            }
                        }
                        Err(why) => self.note(vars, why),
                    }
                }
                Ok(_) => {}
                Err(why) => self.note(vars, why),
            }
            w.body.held = None;
            at += taken;
        }
    }

    /// `@FR-E-Place` — tells the author of a write whose own operand takes its element away.
    fn tell_lost(&mut self, w: &Writes) {
        let def = self.data.def(w.function);
        // A form the compiler made tells nothing its original does not.
        if self.data.twins.origin_of(w.function) != w.function {
            return;
        }
        let file = def.position.file;
        let (file, line, pos) =
            w.at.map_or((file, w.line, 1), |at| (at.file, at.line, at.pos));
        self.diagnostics.add_at_coded(
            crate::diagnostics::Level::Warning,
            Some("lost-write"),
            &format!(
                "in `{}`, what stands beside this write removes or replaces the element it goes \
                 to — the write is LOST",
                def.original_name()
            ),
            file.as_str(),
            line,
            pos,
        );
        self.diagnostics.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: "take the value into a variable first, then write it".to_string(),
            condition: Some(
                "the write is meant for the element that stands there afterwards".to_string(),
            ),
            edit: None,
            concept: "vector",
            concept_ref: "@F6",
        });
    }

    // ── The walks (`walk_call_follow`) ──

    /// The element at `index` of the list `vec_expr` that a walk in `code` reads; `None` where a
    /// name on the way is not known, or the list lies in an element of another.
    pub(super) fn walked_place(
        &self,
        code: &Value,
        vec_expr: &Value,
        index: u16,
    ) -> Option<(Follow, Body)> {
        let body = self.body_facts(&self.vars, code);
        let read = self.op_call(
            "OpGetVectorNullable",
            &[vec_expr.unspan().clone(), Value::Int(0), Value::Var(index)],
        );
        let follow = self.follow_of(&self.vars, &read, &body)?;
        (follow.levels.len() == 1).then_some((follow, body))
    }

    /// What the call `n` in `code` does to the walked element `follow`; the reason where that is
    /// not followed.
    pub(super) fn moves_made(
        &mut self,
        n: &Value,
        (follow, body): (&Follow, &Body),
        code: &Value,
    ) -> Result<Kinds, Stopped> {
        let made = |p: &Self| {
            p.effect(&p.vars, n, follow, body, &mut HashSet::new())
                .map(|e| e.kinds)
        };
        let first = made(self);
        if !matches!(first, Err(OTHER_FILE)) {
            return first;
        }
        // The function whose walk is decided is taken out while that is done, and a function it
        // calls may call it again.
        let d = self.context as usize;
        let vars = std::mem::replace(&mut self.data.bodies[d].variables, self.vars.clone());
        self.data.bodies[d].code = code.clone();
        let again = made(self);
        self.data.bodies[d].code = Value::Null;
        self.data.bodies[d].variables = vars;
        again
    }

    /// The walk of the function being read that is not followed.
    pub(super) fn note_walk(&mut self, why: Stopped) {
        self.needs_whole(&self.vars.name.clone(), why);
        if report() {
            eprintln!(
                "[place follow] {}: a walk not followed: {why}",
                self.vars.name
            );
        }
    }

    /// Notes that `function` is followed only where the file of the function it calls is read
    /// with it.
    fn needs_whole(&mut self, function: &str, why: Stopped) {
        if why == OTHER_FILE && self.data.whole_only.is_none() {
            self.data.whole_only = Some(function.to_string());
        }
    }

    /// Writes the fix-ups of `at` into the followed call it stands beside, wherever that is in
    /// `code`.
    pub(super) fn follow_marked(
        &mut self,
        vars: &mut Function,
        code: &mut Value,
        at: u16,
        follow: &Follow,
    ) {
        let Some(ops) = Ops::of(&self.data) else {
            return;
        };
        let body = self.body_facts(vars, code);
        self.follow_marked_in(vars, code, at, (follow, &body, ops));
    }

    fn follow_marked_in(
        &mut self,
        vars: &mut Function,
        v: &mut Value,
        at: u16,
        by: (&Follow, &Body, Ops),
    ) {
        v.for_each_child_mut(&mut |c| self.follow_marked_in(vars, c, at, by));
        if Self::is_marked(v, at)
            && let Value::Block(b) = v
        {
            for op in &mut b.operators[1..] {
                self.fix_up(vars, op, by.0, by.1, by.2);
            }
        }
    }

    /// A write that keeps naming its element by the position it had.
    fn note(&mut self, vars: &Function, why: Stopped) {
        self.needs_whole(&vars.name, why);
        if report() {
            eprintln!("[place follow] {}: not followed: {why}", vars.name);
        }
    }

    /// `list` as one write to a member of a linked group (`@FR-Col-Group`), which names the
    /// record the group lies in once for each member.  The path to that record is found once, in
    /// front, and a value that moves it is made before the element it goes to is looked for.
    fn follow_group(&mut self, vars: &mut Function, list: &mut Vec<Value>, w: &mut Writes) -> bool {
        match self.group_followed(vars, list, w) {
            Ok(Some(new)) => {
                *list = new;
                w.changed = true;
                true
            }
            Ok(None) => false,
            Err(why) => {
                self.note(vars, why);
                false
            }
        }
    }

    fn group_followed(
        &mut self,
        vars: &mut Function,
        list: &[Value],
        w: &mut Writes,
    ) -> Result<Option<Vec<Value>>, Stopped> {
        const SHAPE: Stopped = "a group write of another shape";
        let files = |op: &Value| {
            matches!(op.unspan(), Value::Call(d, args)
                if matches!(self.op_name(*d), "OpLinkRecord" | "OpFillKeyed" | "OpClearKeyed")
                    || self.op_name(*d) == "OpHashRemove"
                        && matches!(args.get(1).map(Value::unspan), Some(Value::Var(_))))
        };
        if !list.iter().any(files) {
            return Ok(None);
        }
        let mut new = list.to_vec();
        let mut record = None;
        for op in &mut new {
            let Some(at) = self.group_slot(op) else {
                continue;
            };
            match &record {
                None => record = Some(at.clone()),
                Some(r) if r == at => {}
                Some(_) => return Err(SHAPE),
            }
        }
        let Some(mut record) = record else {
            return Ok(None);
        };
        let Some(over) = self.follow_of(vars, &record, &w.body) else {
            return Ok(None);
        };
        let mut seen = HashSet::new();
        let mut e = self.effect_of_indices(vars, &record, &w.body, &mut seen)?;
        for op in &mut new {
            if let Some(at) = self.group_slot(op) {
                *at = Value::Null;
            }
            seen.clear();
            e.join(self.effect(vars, op, &over, &w.body, &mut seen)?);
        }
        if !e.moves {
            return Ok(None);
        }
        if e.write_is_lost() {
            self.tell_lost(w);
        }
        // The element, where the write names one by position: `el = list[own]`.
        let element = list.iter().find_map(|op| match op.unspan() {
            Value::Set(el, read) => match read.unspan() {
                Value::Call(d, args) if self.op_name(*d).starts_with("OpVectorRef") => {
                    Some((*el, args[1].clone()))
                }
                Value::Call(d, args) if self.op_name(*d).starts_with("OpGetVector") => {
                    Some((*el, args[2].clone()))
                }
                _ => None,
            },
            _ => None,
        });
        let (mut out, mut given) = (Vec::new(), Vec::new());
        self.settle(
            vars,
            &mut record,
            e.ends,
            &mut out,
            &mut given,
            &w.body,
            w.ops,
        )?;
        let settled = self
            .followed_by(vars, &record, &given, &w.body)
            .ok_or(SHAPE)?;
        for op in &mut new {
            self.fix_up(vars, op, &settled, &w.body, w.ops);
            if let Some(at) = self.group_slot(op) {
                *at = record.clone();
            }
        }
        // The value of the element, made in front of the search for it.
        if let Some((el, own)) = element {
            let found = new_position(list, el).ok_or(SHAPE)?;
            if let Some(made) = self.value_first(vars, &mut new, el, simple(&own))? {
                new.insert(found, made);
            }
        }
        out.append(&mut new);
        Ok(Some(out))
    }

    /// The statement that makes the value copied into the element `el`, which `ops` then read
    /// from a name; `None` where there is nothing to make.
    fn value_first(
        &self,
        vars: &mut Function,
        ops: &mut [Value],
        el: u16,
        fixed: bool,
    ) -> Result<Option<Value>, Stopped> {
        let made = ops.iter_mut().find_map(|op| match op.unspan_mut() {
            Value::Call(d, args)
                if self.op_name(*d) == "OpCopyRecord"
                    && matches!(args[1].unspan(), Value::Var(x) if *x == el) =>
            {
                Some(&mut args[0])
            }
            _ => None,
        });
        let Some(value) = made.filter(|v| !simple(v)) else {
            return Ok(None);
        };
        if !fixed {
            return Err("a group write of another shape");
        }
        if let Value::Block(b) = value.unspan_mut()
            && matches!(b.operators.last().map(Value::unspan), Some(Value::Var(_)))
        {
            let answer = b.operators.pop().unwrap_or(Value::Null);
            let steps = std::mem::take(&mut b.operators);
            *value = answer;
            return Ok(Some(Value::Insert(steps)));
        }
        let tp = vars.tp(el).without_deps();
        let v = vars.add_unique("follow_value", &tp, u16::MAX);
        vars.defined(v);
        Ok(Some(v_set(v, std::mem::replace(value, Value::Var(v)))))
    }

    /// The record a statement of a group write names its member in.
    fn group_slot<'a>(&self, op: &'a mut Value) -> Option<&'a mut Value> {
        let call = match op.unspan_mut() {
            Value::Set(_, value) | Value::Drop(value) => value.unspan_mut(),
            call => call,
        };
        let Value::Call(d, args) = call else {
            return None;
        };
        let name = self.op_name(*d);
        let parent = matches!(name, "OpLinkRecord" | "OpFillKeyed");
        if !parent
            && !matches!(
                name,
                "OpHashRemove"
                    | "OpClearKeyed"
                    | "OpKeepVectorRange"
                    | "OpClearVector"
                    | "OpRemoveVector"
                    | "OpInsertVector"
                    | "OpGetRecord"
            )
            && !name.starts_with("OpVectorRef")
            && !name.starts_with("OpGetVector")
        {
            return None;
        }
        let place = args.first_mut()?;
        if parent {
            return Some(place);
        }
        match place.unspan_mut() {
            Value::Call(d, args) if self.op_name(*d) == "OpGetField" => args.first_mut(),
            _ => None,
        }
    }

    /// A place bound to a link: only its own indices run beside it.
    fn follow_place_alone(
        &mut self,
        vars: &mut Function,
        place: &mut Value,
        before: &mut Vec<Value>,
        w: &mut Writes,
    ) {
        let mut seen = HashSet::new();
        match self.effect_of_indices(vars, place, &w.body, &mut seen) {
            Ok(e) if e.moves => {
                let (mut path, mut front) = (place.clone(), Vec::new());
                let mut given = Vec::new();
                match self.settle(
                    vars, &mut path, e.ends, &mut front, &mut given, &w.body, w.ops,
                ) {
                    Ok(()) => {
                        before.append(&mut front);
                        *place = path;
                        w.changed = true;
                    }
                    Err(why) => self.note(vars, why),
                }
            }
            Ok(_) => {}
            Err(why) => self.note(vars, why),
        }
    }

    /// `v`, where it is a write or a call that is handed a place.
    fn follow_write(
        &mut self,
        vars: &mut Function,
        v: &mut Value,
        before: &mut Vec<Value>,
        whole: bool,
        w: &mut Writes,
    ) {
        let places = self.written_places(v);
        if places.is_empty() {
            return;
        }
        for at in places {
            if whole {
                self.name_linked_place(vars, v, at, before, w);
            }
            match self.follow_one(vars, v, at, whole, w) {
                Ok(Some((new, mut front))) => {
                    before.append(&mut front);
                    *v = new;
                    w.changed = true;
                }
                Ok(None) => {}
                Err(why) => self.note(vars, why),
            }
        }
    }

    /// A place that starts at a call answering a link, in the write `v` at `nth`: written as its
    /// path, the call's form in front, where the call is owed its turn or the place moves.
    fn name_linked_place(
        &mut self,
        vars: &mut Function,
        v: &mut Value,
        nth: usize,
        before: &mut Vec<Value>,
        w: &mut Writes,
    ) {
        let mut rest = v.clone();
        let Some(path) = place_of(&mut rest, nth).map(|p| std::mem::replace(p, Value::Null)) else {
            return;
        };
        let calls = matches!(v, Value::Call(d, _) if !self.op_name(*d).starts_with("Op"));
        if !self.starts_at_a_link(&path) || calls && nth > 0 {
            return;
        }
        let beside: Vec<Value> = operands_mut(&mut rest)
            .into_iter()
            .map(|x| x.clone())
            .collect();
        if let Some(named) = self.linked_place(vars, path, &beside, before, w)
            && let Some(p) = place_of(v, nth)
        {
            *p = named;
        }
    }

    /// `path`, which starts at a link call, as a path from a name; `None` where the call may stay
    /// or its place has no one path.
    fn linked_place(
        &mut self,
        vars: &mut Function,
        path: Value,
        beside: &[Value],
        before: &mut Vec<Value>,
        w: &mut Writes,
    ) -> Option<Value> {
        let acts = self.link_acts_beside(&path, beside);
        let mut tried = path.clone();
        let mut trial = vars.clone();
        let known = self.past_link_call(&mut trial, &mut tried, None, w.ops, 0);
        let moves = known.is_ok() && !acts && self.place_moves(&trial, &tried, beside, w);
        if !acts && !moves {
            return None;
        }
        let mut named = path;
        let mut front = Vec::new();
        match known.and_then(|()| self.past_link_call(vars, &mut named, Some(&mut front), w.ops, 0))
        {
            Ok(()) => {
                // Nothing follows this place, so what is left of its indices has its turn here.
                if !moves
                    && self.runs_a_function(&named)
                    && !self.place_moves(vars, &named, beside, w)
                {
                    let (mut turned, mut turn) = (named.clone(), Vec::new());
                    let given = &mut Vec::new();
                    let done =
                        self.settle(vars, &mut turned, false, &mut turn, given, &w.body, w.ops);
                    if done.is_ok() {
                        front.append(&mut turn);
                        named = turned;
                    }
                }
                before.append(&mut front);
                w.changed = true;
                Some(named)
            }
            Err(why) => {
                self.note(vars, why);
                None
            }
        }
    }

    /// Does what stands `beside` the place `path`, or its own indices, move its element?
    fn place_moves(&self, vars: &Function, path: &Value, beside: &[Value], w: &Writes) -> bool {
        let Some(follow) = self.follow_of(vars, path, &w.body) else {
            return false;
        };
        let mut seen = HashSet::new();
        let own = self.effect_of_indices(vars, path, &w.body, &mut seen);
        own.is_ok_and(|e| e.moves)
            || beside.iter().any(|x| {
                seen.clear();
                self.effect(vars, x, &follow, &w.body, &mut seen)
                    .is_ok_and(|e| e.moves)
            })
    }

    /// Where `v` holds the places it writes, in the order they are written.
    fn written_places(&self, v: &Value) -> Vec<usize> {
        match v {
            Value::Block(b) => (b.operators.iter())
                .position(|op| {
                    matches!(op.unspan(), Value::Set(_, x)
                        if matches!(x.unspan(), Value::Call(d, _) if self.op_name(*d) == "OpInsertVector"))
                })
                .into_iter()
                .collect(),
            Value::Call(d, args) => {
                let name = self.op_name(*d);
                if name == "OpCopyRecord" {
                    vec![1]
                } else if name.starts_with("Op") {
                    let writes = name.starts_with("OpSet")
                        || name.starts_with("OpAppend")
                        || name.starts_with("OpPush")
                        || name.starts_with("OpClear")
                        || name.starts_with("OpFill")
                        || matches!(name, "OpRemoveVector" | "OpHashRemove" | "OpReverseVector");
                    if writes { vec![0] } else { Vec::new() }
                } else {
                    let def = self.data.def(*d);
                    (0..args.len())
                        .filter(|&i| {
                            def.attributes().get(i).is_some_and(|a| {
                                !a.hidden
                                    && !a.constant
                                    && !a.value_const
                                    && (crate::data::holds_dbref(&a.typedef)
                                        || matches!(a.typedef.base(), Type::RefVar(_)))
                            })
                        })
                        .collect()
                }
            }
            _ => Vec::new(),
        }
    }

    /// `v` with the place at `nth` following its element, and what stands in front of it;
    /// `None` where nothing beside that place moves it.
    fn follow_one(
        &mut self,
        vars: &mut Function,
        write: &Value,
        nth: usize,
        whole: bool,
        w: &mut Writes,
    ) -> Result<Option<(Value, Vec<Value>)>, Stopped> {
        let mut new = write.clone();
        let mut path = match place_of(&mut new, nth) {
            Some(p) => std::mem::replace(p, Value::Null),
            None => return Ok(None),
        };
        let Some(follow) = self.follow_of(vars, &path, &w.body) else {
            return Ok(None);
        };
        let calls = matches!(&new, Value::Call(d, _) if !self.op_name(*d).starts_with("Op"));
        let unlinks = matches!(&new, Value::Call(d, _) if self.op_name(*d) == "OpHashRemove");
        let mut seen = HashSet::new();
        let mut e = self.effect_of_indices(vars, &path, &w.body, &mut seen)?;
        for (k, x) in operands_mut(&mut new).into_iter().enumerate() {
            seen.clear();
            let does = self.effect(vars, x, &follow, &w.body, &mut seen)?;
            if calls && k < nth {
                if does.moves {
                    return Err("an operand in front of the place");
                }
            } else {
                e.join(does);
            }
        }
        if !e.moves {
            return Ok(None);
        }
        if e.write_is_lost() {
            self.tell_lost(w);
        }
        if !whole
            && !self.place_with_indices(vars, &path).is_some_and(|p| {
                p.at.iter().all(|a| match a {
                    At::Index(_, x) => simple(x),
                    At::Keys(_, k) => k.iter().all(simple),
                })
            })
        {
            return Err("a place inside an expression");
        }
        let (mut front, mut given) = (Vec::new(), Vec::new());
        self.settle(
            vars, &mut path, e.ends, &mut front, &mut given, &w.body, w.ops,
        )?;
        let Some(f) = self.followed_by(vars, &path, &given, &w.body) else {
            return Err("a place of another shape");
        };
        if unlinks {
            // `c[k] = null` names the list twice: in the second it looks the record up.
            let Value::Call(_, args) = &mut new else {
                return Err("a place of another shape");
            };
            let Some(Value::Call(_, look)) = args.get_mut(1).map(Value::unspan_mut) else {
                return Err("a place of another shape");
            };
            for key in look.iter_mut().skip(3) {
                self.settle_key(vars, key, Some(&f), &mut front, &w.body, w.ops)?;
            }
            look[0] = path.clone();
        } else {
            for (k, x) in operands_mut(&mut new).into_iter().enumerate() {
                if !calls || k > nth {
                    self.fix_up(vars, x, &f, &w.body, w.ops);
                }
            }
        }
        if let Some(p) = place_of(&mut new, nth) {
            *p = path;
        }
        Ok(Some((new, front)))
    }
}

/// How many parameters of `def` the program wrote: the ones in front of a closure's record and
/// the buffers its answer needs.
fn written_params(def: &crate::data::Definition) -> usize {
    def.attributes()
        .iter()
        .position(|a| a.hidden || a.name == "__closure")
        .unwrap_or(def.attributes().len())
}

struct Writes {
    function: u32,
    /// Where the write stands: its statement's line, and the outermost position in it.
    line: u32,
    at: Option<crate::lexer::Position>,
    body: Body,
    ops: Ops,
    changed: bool,
}

/// Where in `list` the element `el` is found.
fn new_position(list: &[Value], el: u16) -> Option<usize> {
    list.iter()
        .position(|op| matches!(op.unspan(), Value::Set(x, _) if *x == el))
}

/// The written place in `v` at `nth` ([`Parser::written_places`]).
fn place_of(v: &mut Value, nth: usize) -> Option<&mut Value> {
    match v {
        Value::Block(b) => match b.operators.get_mut(nth)?.unspan_mut() {
            Value::Set(_, x) => match x.unspan_mut() {
                Value::Call(_, args) => args.first_mut(),
                _ => None,
            },
            _ => None,
        },
        Value::Call(_, args) => args.get_mut(nth),
        _ => None,
    }
}

/// What `v` evaluates, a place taken out of it standing as null.
fn operands_mut(v: &mut Value) -> Vec<&mut Value> {
    match v.unspan_mut() {
        Value::Block(b) => b.operators.iter_mut().collect(),
        Value::Call(_, args) => args.iter_mut().collect(),
        _ => Vec::new(),
    }
}

/// The indices of the levels behind `level`, set to [`GONE`].
fn below_level(follow: &Follow, level: usize) -> Vec<Value> {
    follow.levels[level + 1..]
        .iter()
        .filter_map(|l| l.index)
        .map(|i| v_set(i, Value::Int(GONE)))
        .collect()
}

/// `node`, a move `how` of the list the element at `index` stands in, with the fix-up of
/// `index` behind it; `gone` ends what lay in that element where it is the one removed.
fn move_with_fix_up(
    node: Value,
    how: Move,
    index: u16,
    gone: &[Value],
    conds: &[Cond],
    vars: &mut Function,
    ops: Ops,
) -> Value {
    let i = || Value::Var(index);
    let step = |op: u32| v_set(index, Value::Call(op, vec![i(), Value::Int(1)]));
    let block = |ops: Vec<Value>| v_block(ops, Type::Void, "place follow");
    // The position of the move is read once.
    let mut out = Vec::new();
    let mut once = |at: &mut Value, vars: &mut Function| {
        if !simple(at) {
            let v = vars.add_unique("follow_move", &I32, u16::MAX);
            vars.defined(v);
            out.push(v_set(v, std::mem::replace(at, Value::Var(v))));
        }
        at.clone()
    };
    match (how, node) {
        (Move::Insert, Value::Set(x, call)) => {
            let Value::Call(d, mut args) = call.unspan().clone() else {
                return Value::Set(x, call);
            };
            let at = once(&mut args[2], vars);
            let place = ops.position(&at, &args[0], -1);
            out.push(v_set(x, Value::Call(d, args)));
            let fix = v_if(
                Value::Call(ops.le, vec![place, i()]),
                block(vec![step(ops.add)]),
                Value::Null,
            );
            let made = Value::Call(ops.not, vec![Value::Call(ops.is_null, vec![Value::Var(x)])]);
            out.push(v_if(made, ops.when(conds, vec![fix]), Value::Null));
            Value::Insert(out)
        }
        (Move::Remove, Value::Call(d, mut args)) => {
            let at = once(&mut args[2], vars);
            let place = ops.position(&at, &args[0], 1);
            let removed = vars.add_unique("follow_removed", &Type::Boolean, u16::MAX);
            vars.defined(removed);
            out.push(v_set(removed, Value::Call(d, args)));
            let mut ends = vec![v_set(index, Value::Int(GONE))];
            ends.extend_from_slice(gone);
            let fix = v_if(
                Value::Call(ops.eq, vec![place.clone(), i()]),
                block(ends),
                block(vec![v_if(
                    Value::Call(ops.lt, vec![place, i()]),
                    block(vec![step(ops.min)]),
                    Value::Null,
                )]),
            );
            out.push(v_if(
                Value::Var(removed),
                ops.when(conds, vec![fix]),
                Value::Null,
            ));
            out.push(Value::Var(removed));
            v_block(out, Type::Boolean, "place follow")
        }
        (Move::Reverse, Value::Call(d, args)) => {
            let len = Value::Call(ops.len, vec![args[0].clone()]);
            let turned = Value::Call(ops.min, vec![len.clone(), ops.sum(i(), Value::Int(1))]);
            let fix = v_if(
                Value::Call(ops.le, vec![Value::Int(0), i()]),
                block(vec![v_if(
                    Value::Call(ops.lt, vec![i(), len]),
                    block(vec![v_set(index, turned)]),
                    Value::Null,
                )]),
                Value::Null,
            );
            Value::Insert(vec![Value::Call(d, args), ops.when(conds, vec![fix])])
        }
        (_, node) => node,
    }
}

/// How a form's name says what it follows: the parameter, and each step to the element.
fn spelled(h: &Handed) -> String {
    use std::fmt::Write as _;
    let mut out = format!("_{}", h.param);
    let mut levels = h.below.levels.iter();
    for s in &h.below.steps {
        let _ = match s {
            PlaceStep::Field { offset, .. } => write!(out, "f{offset}"),
            PlaceStep::TupleMember(m) => write!(out, "t{m}"),
            PlaceStep::OpenField { f_nr, .. } => write!(out, "o{f_nr}"),
            PlaceStep::Deeper => write!(out, "d"),
            PlaceStep::Element => match levels.next() {
                Some(l) if l.index.is_none() => {
                    out.push('k');
                    l.keys.iter().try_for_each(|k| spelled_key(k, &mut out))
                }
                _ => write!(out, "i"),
            },
        };
    }
    out
}

/// A key in a form's name; one whose value is not known here is `x`, as no move is judged by it.
fn spelled_key(key: &Value, out: &mut String) -> std::fmt::Result {
    use std::fmt::Write as _;
    match key.unspan() {
        Value::Int(k) => write!(out, "_{}", i64::from(*k)),
        Value::Long(k) => write!(out, "_{k}"),
        Value::Enum(k, _) => write!(out, "_{k}"),
        Value::Boolean(b) => write!(out, "_{}", u8::from(*b)),
        Value::Text(t) => {
            out.push_str("_t");
            t.bytes().try_for_each(|b| write!(out, "{b:02x}"))
        }
        _ => write!(out, "_x"),
    }
}

/// The part of `follow` below a parameter handed its first `steps` steps.
fn below(
    follow: &Follow,
    param: u16,
    steps: usize,
    front: &[PlaceStep],
    conds: Vec<Cond>,
) -> Option<Handed> {
    let from = follow.levels.iter().position(|l| l.pos >= steps)?;
    let mut rest = front.to_vec();
    rest.extend_from_slice(&follow.steps[steps..]);
    Some(Handed {
        param,
        below: Follow {
            root: param,
            steps: rest,
            levels: follow.levels[from..]
                .iter()
                .map(|l| Level {
                    pos: l.pos - steps + front.len(),
                    ..l.clone()
                })
                .collect(),
        },
        from,
        conds,
    })
}
