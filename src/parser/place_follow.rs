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

mod captures;
mod list_forms;
mod sorts;
mod tuple_writes;
pub(crate) use list_forms::Forms;

use super::{Data, DefType, Parser, Type, Value, v_block, v_if, v_set};
use crate::data::I32;
use crate::database::Parts;
use crate::fxhash::FxHashMap;
use crate::variables::Function;
use crate::variables::walk_replace::{PlaceStep, ReplacePlace};
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;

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
    /// By key, in the collection this expression names, of that row: the same element wherever
    /// that stands.
    Keys(Value, u16, Vec<Value>),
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
    /// The row of the keyed collection, which has the types of `keys`.
    row: u16,
    /// Those types, where the place was read off an ask, which names no row.
    types: Vec<Type>,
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
    /// A record or list of its own.
    Own,
    /// A record the body just made, which no name leads to yet.
    Made,
    Place(ReplacePlace),
    Unknown,
}

/// The body a followed place or a move of its lists stands in.
#[derive(Default)]
pub(super) struct Body {
    aliases: FxHashMap<u16, Alias>,
    /// The locals that hold a function: each it may hold, with the record of what that captured.
    targets: FxHashMap<u16, Vec<(u32, u16)>>,
    /// The closure records the body builds: the places each captures, by slot.
    captures: FxHashMap<u16, BTreeMap<u16, ReplacePlace>>,
    /// The name the followed place is held in, whose own writes are no moves.
    held: Option<u16>,
    /// The parameters a call gave a number.
    numbers: FxHashMap<u16, i32>,
    /// The parameters a call gave a function whose captures leave the followed place alone.
    functions: FxHashMap<u16, u32>,
}

/// The parameters a form got for the place: the index of each level, and each open key with its
/// level and its number there.
type PlaceParams = (Vec<Option<u16>>, Vec<(usize, usize, u16)>);

/// In the place of a function's number: one of several, none of which can reach the followed
/// place, as they take plain values alone.
const REACHES_NOTHING: u32 = u32::MAX;

/// `v` is the room a call answers in or a literal is built in, which no name of the program reaches
/// by itself.
fn is_room(vars: &Function, v: u16) -> bool {
    let label = vars.label(v);
    !vars.is_argument(v)
        && ["__ref_", "__rref_", "__vdb_"]
            .iter()
            .any(|room| label.starts_with(room))
}

/// What `v` holds stands in room made for it.  `a ?? b` keeps its left side in a name of the
/// compiler, which says the same of that side.
fn names_nothing_else(vars: &Function, v: u16) -> bool {
    vars.tp(v).depend().iter().all(|&d| {
        d == v
            || is_room(vars, d)
            || vars.label(d).starts_with("__ncc_") && names_nothing_else(vars, d)
    })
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

/// What must hold at run time for a move to meet the followed place.
#[derive(Clone, Debug)]
enum Cond {
    /// `at` (counted from the end of `list` where negative) names the element `index` follows.
    At { list: Value, at: Value, index: u16 },
    /// The key of the moved list's collection is the one the place was found by.
    Key { here: Value, named: Value, tp: Type },
}

impl Cond {
    /// Is it a key that has to be worked out first ([`Parser::hoist_keys`])?
    fn is_open(&self) -> bool {
        matches!(self, Cond::Key { here, .. } if !simple(here))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Move {
    Insert,
    Remove,
    Reverse,
    Sort,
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

/// What a call gives the parameters of its function, as far as the program says it, by argument.
#[derive(Clone, Default)]
struct Given {
    numbers: Vec<Option<i32>>,
    functions: Vec<Option<u32>>,
}

impl Given {
    fn nothing(args: usize) -> Self {
        Given {
            numbers: vec![None; args],
            functions: vec![None; args],
        }
    }
}

/// What the operands of a write do to its place.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a fact of its own about the moves"
)]
struct Effect {
    moves: bool,
    /// The element, or what it lies in, may be gone.
    ends: bool,
    /// A move that takes away the very element the program named, with none beside it
    /// (`shifts`) that puts another in its position first.
    takes: bool,
    /// A function the call was handed makes one of the moves.
    by_handed: bool,
    shifts: u8,
    kinds: Kinds,
}

impl Effect {
    fn join(&mut self, o: Effect) {
        self.kinds.join(o.kinds);
        self.moves |= o.moves;
        self.ends |= o.ends;
        self.takes |= o.takes;
        self.by_handed |= o.by_handed;
        self.shifts = self.shifts.saturating_add(o.shifts);
    }

    fn write_is_lost(self) -> bool {
        self.takes && self.shifts == 1
    }
}

pub(super) type Stopped = &'static str;

/// Has `code` a part that runs under a condition or more than once?  (A function value's record is
/// made under a test of the compiler's own.)
fn may_not_run(code: &Value) -> bool {
    match code.unspan() {
        Value::If(..) | Value::Loop(_) => true,
        Value::Block(b) if b.name == "fn_ref_with_closure" => false,
        code => {
            let mut found = false;
            code.for_each_child(&mut |c| found = found || may_not_run(c));
            found
        }
    }
}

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
    pub(super) sort: bool,
    pub(super) renew: bool,
    /// More than one of them, or one that may be made more than once.
    pub(super) again: bool,
}

impl Kinds {
    pub(super) fn is_none(self) -> bool {
        !(self.insert || self.remove || self.reverse || self.sort || self.renew)
    }

    fn join(&mut self, o: Kinds) {
        self.again |= o.again || !(self.is_none() || o.is_none());
        self.insert |= o.insert;
        self.remove |= o.remove;
        self.reverse |= o.reverse;
        self.sort |= o.sort;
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
    eq_text: u32,
    eq_float: u32,
    eq_single: u32,
    eq_bool: u32,
    of_character: u32,
    of_enum: u32,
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
            eq_text: data.def_nr("OpEqText"),
            eq_float: data.def_nr("OpEqFloat"),
            eq_single: data.def_nr("OpEqSingle"),
            eq_bool: data.def_nr("OpEqBool"),
            of_character: data.def_nr("OpConvIntFromCharacter"),
            of_enum: data.def_nr("OpConvIntFromEnum"),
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
            ops.eq_text,
            ops.eq_float,
            ops.eq_single,
            ops.eq_bool,
            ops.of_character,
            ops.of_enum,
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
        let (here, named, tp) = match c {
            Cond::At { list, at, index } => {
                return Value::Call(
                    self.eq,
                    vec![self.position(at, list, 0), Value::Var(*index)],
                );
            }
            Cond::Key { here, named, tp } => (here.clone(), named.clone(), tp),
        };
        let number = |of: u32| {
            let number = |v: Value| Value::Call(of, vec![v]);
            Value::Call(self.eq, vec![number(here.clone()), number(named.clone())])
        };
        let eq = match tp.base() {
            Type::Text(_) => self.eq_text,
            Type::Float => self.eq_float,
            Type::Single => self.eq_single,
            Type::Boolean => self.eq_bool,
            Type::Character => return number(self.of_character),
            Type::Enum(..) => return number(self.of_enum),
            _ => self.eq,
        };
        Value::Call(eq, vec![here, named])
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

/// The row of the collection a keyed read `args` looks in.
fn row_of(args: &[Value]) -> u16 {
    match args.get(1).map(Value::unspan) {
        Some(Value::Int(row)) => u16::try_from(*row).unwrap_or(u16::MAX),
        _ => u16::MAX,
    }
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

/// The functions an effect was read in, each with the place it was read for.
type Seen = HashSet<(u32, String)>;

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
                        row_of(args),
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
                    Alias::Made
                }
                _ => match self.replace_place_in(vars, rhs) {
                    Some(p) if p.root != *v && !is_room(vars, p.root) => Alias::Place(p),
                    // @FR-O-Proxy asks copy: a list that names nothing else is the name's own.
                    _ if names_nothing_else(vars, *v)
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
                        (Alias::Own, Alias::Own) | (Alias::Made, Alias::Made) => true,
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
            targets: self.known_functions(vars, code),
            captures: super::walk_replace::collect_closure_builds(code, vars, &self.data, self)
                .into_iter()
                .map(|(k, v)| (k, v.into_iter().collect()))
                .collect(),
            held: None,
            numbers: FxHashMap::default(),
            functions: FxHashMap::default(),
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
                Some(Alias::Own | Alias::Made) | None => return Some((cur, past)),
            }
        }
        None
    }

    /// Is the list `v` leads to not known: one of several, or one in an element a name keeps?
    fn hides_a_list(v: u16, body: &Body) -> bool {
        let alone = ReplacePlace {
            root: v,
            steps: Vec::new(),
            binds_link: false,
        };
        !matches!(Self::past_names(&alone, body), Some((_, false)))
    }

    fn meet(&self, p: &Place, follow: &Follow, body: &Body) -> Meet {
        let (place, past) = if Self::hides_a_list(follow.root, body) {
            // Only the name itself is sure to lead to the list it stands for.
            if p.place.root != follow.root {
                return match body.aliases.get(&p.place.root) {
                    Some(Alias::Made) => Meet::Apart,
                    _ => Meet::Unknown,
                };
            }
            (p.place.clone(), false)
        } else if let Some(named) = Self::past_names(&p.place, body) {
            named
        } else {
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
                                conds.push(Cond::At {
                                    list: list.clone(),
                                    at: at.clone(),
                                    index,
                                });
                            }
                        }
                        (Some(At::Keys(_, row, keys)), None) if keys.len() == level.keys.len() => {
                            let mut types = None;
                            for (n, (here, named)) in keys.iter().zip(&level.keys).enumerate() {
                                if known_key(here) && known_key(named) {
                                    if here != named {
                                        return Meet::Apart;
                                    }
                                    continue;
                                }
                                // Which of them is the same is asked beside the move.
                                match types.get_or_insert_with(|| self.key_types(*row)).get(n) {
                                    Some(tp) => conds.push(Cond::Key {
                                        here: here.clone(),
                                        named: named.clone(),
                                        tp: tp.clone(),
                                    }),
                                    None => unsure = true,
                                }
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
                _ if *v == follow.root && Self::hides_a_list(*v, body) => {
                    Event::Unknown("another list under the same name")
                }
                _ => Event::None,
            },
            Value::Yield(_) | Value::Parallel(_) => Event::Unknown("a yield or parallel block"),
            Value::CallRef(f, args) => {
                if body.functions.get(f) == Some(&REACHES_NOTHING) {
                    return Event::None;
                }
                if let Some(d) = body.functions.get(f) {
                    return self.call_event(vars, *d, args, u16::MAX, follow, body);
                }
                let Some(targets) = body.targets.get(f) else {
                    return Event::Unknown("a function value that is not known");
                };
                let mut made = targets
                    .iter()
                    .map(|(d, record)| self.call_event(vars, *d, args, *record, follow, body))
                    .filter(|e| !matches!(e, Event::None));
                match (made.next(), targets.len()) {
                    (None, _) => Event::None,
                    (Some(event), 1) => event,
                    _ => Event::Unknown("one of several functions"),
                }
            }
            Value::Call(d, args) => match self.op_name(*d) {
                "OpRemoveVector" => {
                    self.list_event(vars, args.first(), follow, body, moved(Move::Remove))
                }
                "OpReverseVector" => {
                    self.list_event(vars, args.first(), follow, body, moved(Move::Reverse))
                }
                "OpCopyRecord" => self.list_event(vars, args.get(1), follow, body, renewed),
                "OpSortVector" if self.sorted_type(row_of(args)).is_none() => {
                    self.list_event(vars, args.first(), follow, body, |_, _| {
                        Event::Unknown("a sort of elements of another type")
                    })
                }
                "OpSortVector" => {
                    self.list_event(vars, args.first(), follow, body, moved(Move::Sort))
                }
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
        if sorts::is_sort(data, d) {
            return self.sort_event(vars, d, args, follow, body);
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
            // What a function value reaches is what it captured; what it is given is asked where it
            // is called.
            if self.takes_function(d, i) && self.handed_function(a, follow, body).is_some() {
                continue;
            }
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
                    if conds.iter().any(Cond::is_open) && !args[..i].iter().all(simple) {
                        return Event::Unknown("a key behind another argument");
                    }
                    handed.extend(below(follow, param, steps, &[], conds));
                }
                _ => return Event::Unknown("an argument by an unknown name"),
            }
        }
        if record != u16::MAX {
            let Some(slots) = self.captured_places(d, record, body) else {
                return Event::Unknown("a closure made elsewhere");
            };
            let Some(param) = self.closure_param(d) else {
                return Event::Unknown("a closure without its record");
            };
            for (slot, place) in &slots {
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
            let functions = self.handed_functions(d, args, follow, body);
            handed.retain(|h| self.placed_moves(d, &functions, h));
        }
        if handed.is_empty() {
            Event::None
        } else if no_body && !shared {
            Event::Unknown(OTHER_FILE)
        } else {
            Event::Call(d, handed)
        }
    }

    /// The parameter by which `d` gets the record of what it captured.
    fn closure_param(&self, d: u32) -> Option<u16> {
        let vars = &self.data.body(d).variables;
        (vars.arguments().into_iter()).find(|&a| vars.label(a) == "__closure")
    }

    /// The places `d` captured in `record`, by slot; `None` where one of them is not known.  A
    /// number or a text is captured by its value; a function may have captured links of its own.
    fn captured_places(
        &self,
        d: u32,
        record: u16,
        body: &Body,
    ) -> Option<BTreeMap<u16, ReplacePlace>> {
        let vars = &self.data.body(d).variables;
        let Type::Reference(made, _) = vars.tp(self.closure_param(d)?).base() else {
            return None;
        };
        let known = body.captures.get(&record).cloned().unwrap_or_default();
        let kt = self.data.def(*made).known_type();
        // What stands beside a capture to release it holds the captured record itself.
        let beside = |name: &str| {
            ["__own", crate::data::EXIT_SLOT]
                .iter()
                .any(|e| name.ends_with(e))
        };
        let links = (self.data.def(*made).attributes().iter()).filter(|a| {
            !beside(&a.name)
                && (crate::data::holds_dbref(&a.typedef)
                    || matches!(a.typedef.base(), Type::Function(..)))
        });
        let all = links
            .map(|a| self.database.position(kt, &a.name))
            .all(|at| known.contains_key(&at));
        all.then_some(known)
    }

    /// The function `a` is, where the body says it and nothing it captured holds `follow` or a list
    /// on the way to it.
    fn handed_function(&self, a: &Value, follow: &Follow, body: &Body) -> Option<u32> {
        let several;
        let may_be = if let Value::Var(v) = a.unspan() {
            if let Some(d) = body.functions.get(v) {
                return Some(*d);
            }
            body.targets.get(v)?
        } else {
            several = Self::functions_of(a, &mut |v| body.targets.get(&v).cloned())?;
            &several
        };
        let apart = |place: &ReplacePlace| {
            let p = Place {
                place: place.clone(),
                at: Vec::new(),
            };
            matches!(self.meet(&p, follow, body), Meet::Apart)
        };
        for (d, record) in may_be {
            if *record != u16::MAX && !self.captured_places(*d, *record, body)?.values().all(apart)
            {
                return None;
            }
        }
        let (first, _) = may_be.first()?;
        let plain = |d: u32| {
            let def = self.data.def(d);
            (def.attributes()[..written_params(def)].iter())
                .all(|p| !crate::data::holds_dbref(&p.typedef))
        };
        if may_be.iter().all(|(d, _)| d == first) {
            Some(*first)
        } else {
            (may_be.iter().all(|(d, _)| plain(*d))).then_some(REACHES_NOTHING)
        }
    }

    /// The functions `value` may answer, with the record of what each captured; `None` where one
    /// of them is not written there.  `held`: what a local may hold.
    fn functions_of(
        value: &Value,
        held: &mut dyn FnMut(u16) -> Option<Vec<(u32, u16)>>,
    ) -> Option<Vec<(u32, u16)>> {
        let mut yielded = Vec::new();
        crate::use_analysis::collect_yielded(value, &mut yielded);
        let mut out = Vec::new();
        for y in yielded {
            match y.unspan() {
                Value::FnRef(d, record, _) => out.push((u32::try_from(*d).ok()?, *record)),
                Value::FnRefDnr(d) => out.push((u32::from(*d), u16::MAX)),
                // A plain function is handed by its number.
                Value::Int(d) => out.push((u32::try_from(*d).ok()?, u16::MAX)),
                Value::Var(v) => out.append(&mut held(*v)?),
                Value::Null => {}
                _ => return None,
            }
        }
        Some(out)
    }

    /// The locals of `code` that hold a function, each with all it may hold.  One that is also
    /// given something the body does not write out is left out.
    fn known_functions(&self, vars: &Function, code: &Value) -> FxHashMap<u16, Vec<(u32, u16)>> {
        let mut sets: FxHashMap<u16, Vec<&Value>> = FxHashMap::default();
        let mut linked = HashSet::new();
        code.walk(&mut |n| match n {
            Value::Set(v, rhs)
                if matches!(vars.tp(*v).base(), Type::Function(..)) && !vars.is_argument(*v) =>
            {
                sets.entry(*v).or_default().push(rhs);
            }
            Value::Call(d, args) if self.op_name(*d) == "OpCreateStack" => {
                if let Some(Value::Var(v)) = args.first().map(Value::unspan) {
                    linked.insert(*v);
                }
            }
            _ => {}
        });
        sets.retain(|v, _| !linked.contains(v));
        let mut out = FxHashMap::default();
        for &v in sets.keys() {
            if let Some(found) = Self::functions_of_local(v, &sets, &mut HashSet::new()) {
                out.insert(v, found);
            }
        }
        out
    }

    fn functions_of_local(
        v: u16,
        sets: &FxHashMap<u16, Vec<&Value>>,
        seen: &mut HashSet<u16>,
    ) -> Option<Vec<(u32, u16)>> {
        if !seen.insert(v) {
            return Some(Vec::new());
        }
        let mut out = Vec::new();
        for value in sets.get(&v)? {
            for f in Self::functions_of(value, &mut |x| Self::functions_of_local(x, sets, seen))? {
                if !out.contains(&f) {
                    out.push(f);
                }
            }
        }
        Some(out)
    }

    fn takes_function(&self, d: u32, nth: usize) -> bool {
        (self.data.def(d).attributes().get(nth))
            .is_some_and(|p| matches!(p.typedef.base(), Type::Function(..)))
    }

    /// [`Self::handed_function`] of each of `args`, handed to `d`; `None` where it takes no function.
    fn handed_functions(
        &self,
        d: u32,
        args: &[Value],
        follow: &Follow,
        body: &Body,
    ) -> Vec<Option<u32>> {
        args.iter()
            .enumerate()
            .map(|(i, a)| {
                self.takes_function(d, i)
                    .then(|| self.handed_function(a, follow, body))
                    .flatten()
            })
            .collect()
    }

    /// Does `d` reorder a list of `handed` or put another record in the place of one, as its
    /// header says?
    /// A function it calls by a value counts where that one may move a list.
    fn placed_moves(&self, d: u32, functions: &[Option<u32>], handed: &Handed) -> bool {
        let Some(fact) = self.moves_fact(d) else {
            return true;
        };
        fact.split(' ').any(|token| match called_slot(token) {
            Some(k) => !(functions.get(k).copied().flatten()).is_some_and(|f| self.is_quiet(f)),
            None => token == "o" || self.effect_meets(token, handed),
        })
    }

    /// Does the function `f`, handed to another, move no list whatever it is given?
    fn is_quiet(&self, f: u32) -> bool {
        f == REACHES_NOTHING
            || self
                .moves_fact(f)
                .is_some_and(|fact| fact.split(' ').all(|t| t.is_empty() || t.starts_with('g')))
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
        seen: &mut Seen,
    ) -> Result<Effect, Stopped> {
        let mut out = Effect::default();
        let mut stopped = None;
        // Under a condition it may not run at all.
        let runs = !may_not_run(code);
        let number = |v: &Value| match v.unspan() {
            Value::Int(k) => Some(*k),
            Value::Var(v) => body.numbers.get(v).copied(),
            _ => None,
        };
        // The conditions under which a move meets the place hold for the numbers written.
        let same = |conds: &[Cond]| {
            conds.iter().all(|c| match c {
                Cond::At { at, index, .. } => {
                    let level = follow.levels.iter().find(|l| l.index == Some(*index));
                    number(at).is_some_and(|at| level.is_some_and(|l| l.written == Some(at)))
                }
                Cond::Key { here, named, .. } => {
                    number(here).is_some_and(|k| number(named) == Some(k))
                }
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
                        by_handed: false,
                        shifts: 1,
                        kinds: Kinds {
                            insert: how == Move::Insert,
                            remove: how == Move::Remove,
                            reverse: how == Move::Reverse,
                            sort: how == Move::Sort,
                            ..Kinds::default()
                        },
                    });
                }
                Event::Renew(conds) => out.join(Effect {
                    moves: true,
                    ends: true,
                    takes: runs && same(&conds),
                    by_handed: false,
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
                    let given = Given {
                        numbers: args.iter().map(number).collect(),
                        functions: self.handed_functions(d, args, follow, body),
                    };
                    match self.callee_effect(d, &given, &handed, seen) {
                        Ok(mut e) => {
                            if e.moves
                                && matches!(n, Value::CallRef(f, _) if body.functions.contains_key(f))
                            {
                                e.by_handed = true;
                                if self.closure_param(d).is_some() {
                                    stopped = Some("a handed closure that moves what it is given");
                                }
                            }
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
        given: &Given,
        handed: &[Handed],
        seen: &mut Seen,
    ) -> Result<Effect, Stopped> {
        if self.form_is_shared(d) && !self.read_through(d) {
            self.shared_effect(d, given, handed)
        } else {
            self.body_effect(d, given, handed, seen)
        }
    }

    /// [`Self::callee_effect`], read off the body of `d`.
    fn body_effect(
        &self,
        d: u32,
        given: &Given,
        handed: &[Handed],
        seen: &mut Seen,
    ) -> Result<Effect, Stopped> {
        let def = self.data.def(d);
        let def_body = self.data.body(d);
        if matches!(def_body.code.unspan(), Value::Null) {
            return Err(OTHER_FILE);
        }
        if sorts::is_sort(&self.data, d) && !def_body.variables.done {
            return Ok(Effect {
                moves: true,
                shifts: 1,
                kinds: Kinds {
                    sort: true,
                    ..Kinds::default()
                },
                ..Effect::default()
            });
        }
        let mut out = Effect::default();
        let mut facts = None;
        for h in handed {
            let mut below = h.below.clone();
            for (k, l) in below.levels.iter_mut().enumerate() {
                let level = u16::try_from(k).unwrap_or(0);
                if l.index.is_some() {
                    l.index = Some(u16::MAX - 1 - level);
                }
                // A key its name does not spell arrives in a parameter too.
                for (n, key) in l.keys.iter_mut().enumerate() {
                    if !known_key(key) {
                        let key_nr = u16::try_from(n).unwrap_or(0);
                        *key = Value::Var(list_forms::OPEN_KEY - 50 * level - key_nr);
                    }
                }
            }
            let place = format!(
                "{} {:?} {:?} {:?}",
                h.param, below.steps, below.levels, given.functions
            );
            if !seen.insert((d, place)) {
                // Reached before: what it moves counts, and may be made once more.
                out.kinds.again = true;
                continue;
            }
            let facts = facts.get_or_insert_with(|| {
                let mut facts = self.body_facts(&def_body.variables, &def_body.code);
                let params = def_body.variables.arguments();
                facts.numbers = (params.iter().copied().zip(&given.numbers))
                    .filter_map(|(p, n)| n.map(|n| (p, n)))
                    .collect();
                facts.functions = given_functions(&params, &given.functions);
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
        let closure = self.closure_param(d).is_some();
        if given.numbers.len() + usize::from(closure) != def.attributes().len()
            || params.len() != def.attributes().len()
            || (0..written_params(def)).any(|i| usize::from(params[i]) != i)
        {
            return Err("a function called with other parameters than it has");
        }
        if handed.len() > 1 && handed.iter().any(|h| !h.conds.is_empty()) {
            return Err("two ways to the list");
        }
        if out.by_handed
            && (given.functions.iter().flatten())
                .any(|f| *f != REACHES_NOTHING && self.data.def(*f).source != def.source)
        {
            return Err("a handed function of another file that moves the list");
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
        let event = self.event(vars, code, follow, body);
        let open = |conds: &[Cond]| conds.iter().any(Cond::is_open);
        let answer = match &event {
            Event::Move(how, _, conds) if open(conds) => match how {
                Move::Remove => Type::Boolean,
                Move::Insert | Move::Reverse | Move::Sort => Type::Void,
            },
            Event::Renew(conds) if open(conds) => Type::Void,
            Event::Call(d, handed) if handed.iter().any(|h| open(&h.conds)) => {
                self.data.def(*d).returned.clone()
            }
            _ => return self.fix_up_event(vars, code, event, follow, body, ops),
        };
        // Each key of the moved list's place is worked out once, where it stands.
        let mut front = Vec::new();
        self.hoist_keys(vars, code, &mut front);
        let event = self.event(vars, code, follow, body);
        self.fix_up_event(vars, code, event, follow, body, ops);
        front.push(std::mem::replace(code, Value::Null));
        *code = if matches!(answer.base(), Type::Void) {
            Value::Insert(front)
        } else {
            v_block(front, answer, "place follow")
        };
    }

    /// Puts each key that is no literal and no variable in a variable on `front`, in every place
    /// `node` is handed.
    fn hoist_keys(&self, vars: &mut Function, node: &mut Value, front: &mut Vec<Value>) {
        match node {
            Value::Set(_, call) => self.hoist_keys(vars, call, front),
            Value::Span(b) => self.hoist_keys(vars, &mut b.1, front),
            Value::Call(_, args) | Value::CallRef(_, args) => {
                for a in args {
                    self.hoist_place_keys(vars, a, front);
                }
            }
            _ => {}
        }
    }

    /// [`Self::hoist_keys`] of one place, the element reads nearest its root first.
    fn hoist_place_keys(&self, vars: &mut Function, place: &mut Value, front: &mut Vec<Value>) {
        if let Value::Span(b) = place {
            return self.hoist_place_keys(vars, &mut b.1, front);
        }
        let wrapped = unwrapped(place).is_some();
        match place {
            Value::Block(b) if wrapped => {
                if let Value::Set(_, read) = &mut b.operators[0] {
                    self.hoist_place_keys(vars, read, front);
                }
            }
            Value::Insert(ops) => {
                if let Some(Value::Set(_, read)) = ops.first_mut() {
                    self.hoist_place_keys(vars, read, front);
                }
            }
            Value::Call(d, args) if !args.is_empty() => {
                let keyed = self.op_name(*d) == "OpGetRecord";
                if !keyed && !self.op_name(*d).starts_with("Op") {
                    return;
                }
                self.hoist_place_keys(vars, &mut args[0], front);
                if !keyed {
                    return;
                }
                let types = self.key_types(row_of(args));
                for (key, tp) in args.iter_mut().skip(3).zip(&types) {
                    if !simple(key) {
                        let k = vars.add_unique("follow_key", tp, u16::MAX);
                        vars.defined(k);
                        front.push(v_set(k, std::mem::replace(key, Value::Var(k))));
                    }
                }
            }
            _ => {}
        }
    }

    /// The types of the keys of the collection of row `row`, as a variable holds them; empty
    /// where its records are not a struct's.
    fn key_types(&self, row: u16) -> Vec<Type> {
        let Some(of) = self.database.types.get(usize::from(row)) else {
            return Vec::new();
        };
        let (content, fields): (u16, Vec<u16>) = match &of.parts {
            Parts::Sorted(c, k) | Parts::Ordered(c, k) | Parts::Index(c, k) => {
                (*c, k.iter().map(|(f, _)| *f).collect())
            }
            Parts::Hash(c, k) | Parts::Radix(c, k) => (*c, k.clone()),
            Parts::Trie(c, f) => (*c, vec![*f]),
            _ => return Vec::new(),
        };
        // The record a `T?` element holds.
        let content = self.database.key_owner(content);
        let Parts::Struct(members) = &self.database.types[usize::from(content)].parts else {
            return Vec::new();
        };
        let Some(d) = (0..self.data.definitions()).find(|&d| {
            let def = self.data.def(d);
            matches!(def.def_type, DefType::Struct) && def.known_type() == content
        }) else {
            return Vec::new();
        };
        let found: Option<Vec<Type>> = fields
            .iter()
            .map(|&f| {
                let name = &members.get(usize::from(f))?.name;
                let def = self.data.def(d);
                let field = def.attributes().iter().find(|a| *a.name == **name)?;
                Some(match field.typedef.base() {
                    Type::Integer(_) => Type::Integer(crate::data::IntegerSpec::wide()),
                    Type::Text(_) => Type::Text(crate::data::Deps::none()),
                    tp @ (Type::Float
                    | Type::Single
                    | Type::Boolean
                    | Type::Character
                    | Type::Enum(_, false, _)) => tp.clone(),
                    _ => return None,
                })
            })
            .collect();
        found.unwrap_or_default()
    }

    /// The keys of `levels` that a form's name does not spell, each with its level, its number
    /// there and its type: they arrive behind the indices.
    fn open_keys(&self, levels: &[Level]) -> Vec<(usize, usize, Value, Type)> {
        let mut out = Vec::new();
        for (k, l) in levels.iter().enumerate() {
            if l.keys.iter().all(known_key) {
                continue;
            }
            let types = if l.types.is_empty() {
                self.key_types(l.row)
            } else {
                l.types.clone()
            };
            for (n, (key, tp)) in l.keys.iter().zip(types).enumerate() {
                if !known_key(key) {
                    out.push((k, n, key.clone(), tp));
                }
            }
        }
        out
    }

    /// Writes the fix-up of `event`, which is what `code` does ([`Self::fix_up`]).
    fn fix_up_event(
        &mut self,
        vars: &mut Function,
        code: &mut Value,
        event: Event,
        follow: &Follow,
        body: &Body,
        ops: Ops,
    ) {
        match event {
            Event::None => {}
            Event::Unknown(why) => note_unwritten(vars, why),
            Event::Move(how, level, conds) => {
                let Some(index) = follow.levels[level].index else {
                    return;
                };
                if how == Move::Sort {
                    let sort = std::mem::replace(code, Value::Null);
                    *code = self.count_before_sort(sort, index, &conds, ops);
                    return;
                }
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
                let given = match code.unspan() {
                    Value::Call(_, args) | Value::CallRef(_, args) => args.len(),
                    _ => 0,
                };
                // A callee that leaves the lists as they are stays as it is.
                let mut of = Given::nothing(given);
                if let Value::Call(_, args) | Value::CallRef(_, args) = code.unspan() {
                    of.functions = self.handed_functions(d, args, follow, body);
                }
                let mut seen = Seen::new();
                let by_handed = match self.callee_effect(d, &of, &handed, &mut seen) {
                    Ok(e) if e.moves => e.by_handed,
                    Ok(_) => return,
                    Err(why) => return note_unwritten(vars, why),
                };
                if self.goes_round(d, &of, &handed, seen) {
                    return note_unwritten(
                        vars,
                        "a write in a function that calls itself, below another such write",
                    );
                }
                if self.nests_without_end(d, vars, code) {
                    return note_unwritten(vars, "a walk in a function that calls itself");
                }
                let from = handed.iter().map(|h| h.from).min().unwrap_or(0);
                let form = if self.form_is_shared(d) {
                    self.shared_form(d, &handed, &of.functions)
                } else {
                    let of = &of.functions;
                    Some(self.followed_form(d, &handed, follow, (from, by_handed), of, ops))
                };
                let Some(form) = form else {
                    return note_unwritten(vars, NOT_ANSWERED);
                };
                let (mut args, record) = match std::mem::replace(code, Value::Null) {
                    Value::Call(_, args) => (args, u16::MAX),
                    Value::CallRef(f, args) => {
                        let known = body.targets.get(&f).and_then(|t| t.first());
                        (args, known.map_or(u16::MAX, |t| t.1))
                    }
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
                let keys: Vec<Value> = (self.open_keys(&follow.levels[from..]).into_iter())
                    .map(|(_, _, key, _)| key)
                    .collect();
                let behind = written_params(self.data.def(d));
                let hidden = args.split_off(behind);
                if report() {
                    let of = self.data.def(form);
                    eprintln!("[place follow] {} of {}", of.name(), of.position.file);
                }
                *code = self.call_form(vars, form, (args, hidden), (&given, keys), &conds, ops);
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
        (given, keys): (&[u16], Vec<Value>),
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
            args.extend(keys);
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
        args.extend(keys);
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
        (from, by_handed): (usize, bool),
        functions: &[Option<u32>],
        ops: Ops,
    ) -> u32 {
        let mut name = format!("{}@pf", self.data.def(d).name());
        for h in handed {
            name.push_str(&spelled(h));
        }
        // A function handed to `d` that makes a move is called by its own followed form, so the
        // form of `d` is one for that function.
        if by_handed {
            for (i, f) in functions.iter().enumerate() {
                if let Some(f) = f {
                    let of = if *f == REACHES_NOTHING {
                        "any"
                    } else {
                        self.data.def(*f).name()
                    };
                    let _ = write!(name, "_g{i}_{of}");
                }
            }
        }
        self.form_named(d, &name, handed, follow, (from, functions), ops)
    }

    /// The form of `d` called `name`, made where it is not there yet.
    fn form_named(
        &mut self,
        d: u32,
        name: &str,
        handed: &[Handed],
        follow: &Follow,
        (from, functions): (usize, &[Option<u32>]),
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
        self.fill_form(form, handed, follow, (from, functions), ops);
        form
    }

    /// Gives `form` a parameter for the index of each level of `levels`, and behind those one for
    /// each open key: which one each level got, and the level and number of each key with its own.
    fn place_params(&mut self, form: u32, levels: &[Level]) -> PlaceParams {
        let by_ref = Type::RefVar(Box::new(I32.clone()));
        let mut at = written_params(self.data.def(form));
        let given = levels
            .iter()
            .map(|l| {
                l.index.map(|_| {
                    at += 1;
                    crate::shared_call::insert_param(&mut self.data, form, at - 1, &by_ref)
                })
            })
            .collect();
        let keys = (self.open_keys(levels).into_iter())
            .map(|(k, n, _, tp)| {
                at += 1;
                let param = crate::shared_call::insert_param(&mut self.data, form, at - 1, &tp);
                (k, n, param)
            })
            .collect();
        (given, keys)
    }

    /// Writes the indices of `follow` into `form`, a copy of the function that is `handed` them.
    fn fill_form(
        &mut self,
        form: u32,
        handed: &[Handed],
        follow: &Follow,
        (from, functions): (usize, &[Option<u32>]),
        ops: Ops,
    ) {
        let outer = self.follow_for(form);
        let first = written_params(self.data.def(form));
        let (given, keys) = self.place_params(form, &follow.levels[from..]);
        let at = first + given.iter().flatten().count() + keys.len();
        let mut vars = self.data.body(form).variables.clone();
        let mut code = self.data.body(form).code.clone();
        let of = self.data.twins.origin_of(form);
        if sorts::is_sort(&self.data, of)
            && let Some(Some(index)) = given.first()
        {
            if !self.count_in_sort(of, &vars, &mut code, *index) {
                note_unwritten(&vars, "a sort of another shape");
            }
            self.data.bodies[form as usize].code = code;
            self.follow_for(outer);
            return;
        }
        let writer = self.forms.get_mut().writer.take();
        let mut body = self.body_facts(&vars, &code);
        body.functions =
            given_functions(&vars.arguments(), &functions[..functions.len().min(first)]);
        for h in handed {
            let mut below = h.below.clone();
            if usize::from(below.root) >= first {
                below.root += u16::try_from(at - first).unwrap_or(0);
            }
            for (k, l) in below.levels.iter_mut().enumerate() {
                l.index = given[h.from - from + k];
                for &(_, n, param) in keys.iter().filter(|(of, ..)| *of == h.from - from + k) {
                    l.keys[n] = Value::Var(param);
                }
            }
            self.fix_up(&mut vars, &mut code, &below, &body, ops);
        }
        let def_body = &mut self.data.bodies[form as usize];
        def_body.variables = vars;
        def_body.code = code;
        self.forms.get_mut().writer = writer;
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
        // A form is made of its function as it was before its writes were followed, whichever of
        // the two comes first.
        let mut followed = Vec::new();
        let mut d = 0;
        // A form made on the way is a function like the others.
        while d < self.data.definitions() {
            self.fill_forms(ops);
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
                self.forms.get_mut().writer = Some(d);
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
                    followed.push((d, vars, code));
                }
            }
            d += 1;
        }
        self.forms.get_mut().writer = None;
        self.finish_forms(followed);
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
                                | "OpSortVector"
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
                let named = self.name_called_records(vars, &mut out, w);
                self.follow_held_places(vars, &mut out, w);
                *list = out;
                let grouped = match v {
                    _ if named => true,
                    Value::Block(b) => {
                        matches!(b.name, "insert" | "group_elem_remove")
                            && self.follow_group(vars, &mut b.operators, false, w)
                    }
                    Value::Insert(ops) => self.follow_group(vars, ops, false, w),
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
                let link = vars.is_written_link(*x);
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
    /// element of it is read by position.  A name whose list is not known stands for itself.
    fn follow_of(&self, vars: &Function, place: &Value, body: &Body) -> Option<Follow> {
        let p = self.place_with_indices(vars, place)?;
        let named = match Self::past_names(&p.place, body) {
            Some((named, false)) => named,
            _ => p.place.clone(),
        };
        let mut at = p.at.iter();
        let mut levels = Vec::new();
        for (k, s) in named.steps.iter().enumerate() {
            if !matches!(s, PlaceStep::Element) {
                continue;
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
                    row: u16::MAX,
                    types: Vec::new(),
                },
                At::Keys(_, row, keys) => Level {
                    written: None,
                    pos: k,
                    index: None,
                    keys: keys.clone(),
                    row: *row,
                    types: Vec::new(),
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
        seen: &mut Seen,
    ) -> Result<Effect, Stopped> {
        let mut out = Effect::default();
        let Some(p) = self.place_with_indices(vars, place) else {
            return Ok(out);
        };
        for at in p.at.iter().skip(1) {
            let (list, operands) = match at {
                At::Index(list, x) => (list, std::slice::from_ref(x)),
                At::Keys(list, _, keys) => (list, keys.as_slice()),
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
                    // The index a capture was found by keeps its name: a later write through the
                    // capture reads it too.
                    if let Value::Var(held) = x.unspan()
                        && vars.is_compiler_generated(*held)
                        && vars.label(*held).starts_with(captures::HELD_INDEX)
                    {
                        given.push(Some(*held));
                        args[at] = x;
                        return Ok(());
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
                self.settle_keys(vars, args, follow.as_ref(), front, body, ops)?;
                given.push(None);
                Ok(())
            }
            _ => Err("a place of another shape"),
        }
    }

    /// Puts each key of the keyed read `args` in a variable on `front`, the moves in it followed:
    /// one the value changes, or works out anew, is the key the place was found by.
    fn settle_keys(
        &mut self,
        vars: &mut Function,
        args: &mut [Value],
        follow: Option<&Follow>,
        front: &mut Vec<Value>,
        body: &Body,
        ops: Ops,
    ) -> Result<(), Stopped> {
        let mut types = None;
        let row = row_of(args);
        for (n, key) in args.iter_mut().skip(3).enumerate() {
            if literal(key) {
                continue;
            }
            let known = types
                .get_or_insert_with(|| self.key_types(row))
                .get(n)
                .cloned();
            let Some(tp) = known else {
                if simple(key) {
                    continue;
                }
                return Err("a key of another shape");
            };
            let mut made = std::mem::replace(key, Value::Null);
            if let Some(f) = follow {
                self.fix_up(vars, &mut made, f, body, ops);
            }
            let k = vars.add_unique("follow_key", &tp, u16::MAX);
            vars.defined(k);
            front.push(v_set(k, made));
            *key = Value::Var(k);
        }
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

    /// The record a group write behind a call that answers a link holds
    /// (`Parser::hold_calling_place`): written as its path where the call is owed its turn or the
    /// record moves, so every member finds it where it is then.  Whether a group write standing in
    /// `list` itself is followed with that: it begins behind what finds the record.
    fn name_called_records(
        &mut self,
        vars: &mut Function,
        list: &mut Vec<Value>,
        w: &mut Writes,
    ) -> bool {
        let mut at = 0;
        let mut followed = false;
        while at < list.len() {
            let Value::Set(held, path) = list[at].unspan() else {
                at += 1;
                continue;
            };
            let (held, mut path) = (*held, (**path).clone());
            at += 1;
            if !vars.label(held).starts_with(crate::scopes::CALLED_RECORD) {
                continue;
            }
            // The record itself, not a first field of it.
            if let Value::Call(d, args) = path.unspan()
                && self.op_name(*d) == "OpGetField"
                && args.get(1) == Some(&Value::Int(0))
            {
                path = args[0].clone();
            }
            let mut front = Vec::new();
            let beside = list[at..].to_vec();
            let Some(named) = self.linked_place(vars, path, &beside, &mut front, w) else {
                continue;
            };
            // What the write binds by that record names its place from here on.
            if let Some(place) = self.replace_place_in(vars, &named) {
                w.body.aliases.insert(held, Alias::Place(place));
            }
            let mut end = at;
            for (k, op) in list.iter_mut().enumerate().skip(at) {
                let mut named_here = false;
                op.map_nodes(&mut |n| {
                    if matches!(n, Value::Var(v) if *v == held) {
                        *n = named.clone();
                        named_here = true;
                    }
                });
                // The write itself was walked before its record had a path.
                if named_here {
                    end = k;
                    match op.unspan_mut() {
                        Value::Insert(ops) => {
                            self.follow_group(vars, ops, true, w);
                        }
                        Value::Block(b) if matches!(b.name, "insert" | "group_elem_remove") => {
                            self.follow_group(vars, &mut b.operators, true, w);
                        }
                        _ => {}
                    }
                }
            }
            let mut write = list[at..].iter().take(end + 1 - at).cloned().collect();
            if self.follow_group(vars, &mut write, true, w) {
                list.splice(at..=end, write);
                followed = true;
            }
            let made = front.len();
            list.splice(at - 1..at, front);
            at = at - 1 + made;
        }
        followed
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
    /// `named`: the path was what a call answered.
    fn follow_group(
        &mut self,
        vars: &mut Function,
        list: &mut Vec<Value>,
        named: bool,
        w: &mut Writes,
    ) -> bool {
        match self.group_followed(vars, list, w) {
            Ok(Some(new)) => {
                *list = new;
                w.changed = true;
                true
            }
            kept => {
                if let Err(why) = kept {
                    self.note(vars, why);
                }
                named && self.value_before_element(vars, list)
            }
        }
    }

    /// The value of an element of a linked group may give its list, or what that lies in, new
    /// contents: it is made in front of the search for the element.
    fn value_before_element(&self, vars: &mut Function, list: &mut Vec<Value>) -> bool {
        let Some((el, own)) = self.element_of(list).filter(|_| self.files_a_group(list)) else {
            return false;
        };
        let Some(found) = new_position(list, el) else {
            return false;
        };
        let mut calls = |n: &Value| match n {
            Value::Call(d, _) => !self.op_name(*d).starts_with("Op"),
            n => matches!(n, Value::CallRef(..)),
        };
        if !list[found + 1..].iter().any(|op| op.any_node(&mut calls)) {
            return false;
        }
        let Ok(Some(made)) = self.value_first(vars, list, el, simple(&own)) else {
            return false;
        };
        list.insert(found, made);
        true
    }

    /// Does a statement of `list` file a record in a keyed member of a linked group?
    fn files_a_group(&self, list: &[Value]) -> bool {
        list.iter().any(|op| {
            matches!(op.unspan(), Value::Call(d, args)
                if matches!(self.op_name(*d), "OpLinkRecord" | "OpFillKeyed" | "OpClearKeyed")
                    || self.op_name(*d) == "OpHashRemove"
                        && matches!(args.get(1).map(Value::unspan), Some(Value::Var(_))))
        })
    }

    /// The element, where the write names one by position: `el = list[own]`.
    fn element_of(&self, list: &[Value]) -> Option<(u16, Value)> {
        list.iter().find_map(|op| match op.unspan() {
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
        })
    }

    fn group_followed(
        &mut self,
        vars: &mut Function,
        list: &[Value],
        w: &mut Writes,
    ) -> Result<Option<Vec<Value>>, Stopped> {
        const SHAPE: Stopped = "a group write of another shape";
        if !self.files_a_group(list) {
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
        if let Some((el, own)) = self.element_of(list) {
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
                Some(args)
            }
            _ => None,
        });
        let Some(args) = made.filter(|args| !simple(&args[0])) else {
            return Ok(None);
        };
        if !fixed {
            return Err("a group write of another shape");
        }
        if let Value::Block(b) = args[0].unspan_mut()
            && matches!(b.operators.last().map(Value::unspan), Some(Value::Var(_)))
        {
            let answer = b.operators.pop().unwrap_or(Value::Null);
            let steps = std::mem::take(&mut b.operators);
            args[0] = answer;
            return Ok(Some(Value::Insert(steps)));
        }
        let tp = vars.tp(el).without_deps();
        let v = vars.add_unique("follow_value", &tp, u16::MAX);
        vars.defined(v);
        // `@FR-H-FreeTwice`: the name releases the value at its own end, so the copy does not.
        if let Some(Value::Int(tp)) = args.get_mut(2) {
            *tp &= !i32::from(crate::keys::COPY_FREE_SOURCE);
        }
        Ok(Some(v_set(
            v,
            std::mem::replace(&mut args[0], Value::Var(v)),
        )))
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
        if self.starts_at_a_link(place)
            && let Some(named) = self.linked_place(vars, place.clone(), &[], before, w)
        {
            *place = named;
        }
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
            p.clone_from(&named);
            if let Some(look) = self.unlinked_record(v) {
                look[0] = named;
            }
        }
    }

    /// `c[k] = null` names its list twice: the operands of the second, which looks the record up.
    fn unlinked_record<'a>(&self, v: &'a mut Value) -> Option<&'a mut Vec<Value>> {
        let Value::Call(d, args) = v else {
            return None;
        };
        if self.op_name(*d) != "OpHashRemove" {
            return None;
        }
        match args.get_mut(1).map(Value::unspan_mut) {
            Some(Value::Call(_, look)) if !look.is_empty() => Some(look),
            _ => None,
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
                    At::Keys(_, _, k) => k.iter().all(simple),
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
            let Some(look) = self.unlinked_record(&mut new) else {
                return Err("a place of another shape");
            };
            self.settle_keys(vars, look, Some(&f), &mut front, &w.body, w.ops)?;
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

/// The parameter whose function a function calls, as a token `c<slot>` of its header says it.
fn called_slot(token: &str) -> Option<usize> {
    token.strip_prefix('c')?.parse().ok()
}

/// The parameters `params` that were given a function the program names.
fn given_functions(params: &[u16], functions: &[Option<u32>]) -> FxHashMap<u16, u32> {
    (params.iter().zip(functions))
        .filter_map(|(p, f)| f.map(|f| (*p, f)))
        .collect()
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

/// A key in a form's name; one whose value is not known here is `x`, and arrives in a parameter.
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
