// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! `@FR-E-Asgn-Compound` — `place op= e` whose right side changes that same place is refused,
//! and so is the written-out `place = place op e` (@C215).
//!
//! Both read as "take the value, then change the place by it", and neither says which value
//! counts when `e` changes the place itself.  What a body shows is refused: an assignment
//! inside `e`, and a call that changes the place through a parameter.  A call through a
//! function value, or two parameters that name one record, shows nothing here; the rule states
//! what those answer.
//! Part of assignment (`@F15`).

use super::left_values::Exits;
use super::{Level, Parser, Value, diagnostic_format};
use crate::data::{Data, Type, v_set};
use crate::database::Stores;
use crate::use_analysis::params_written_through;

/// A place as its root variable and its steps: a field's offset, or [`ELEMENT`].
type Path = (u16, Vec<i32>);

/// A step into a collection: which element is no fact of the code.
const ELEMENT: i32 = -1;

/// The operators `op=` spells: only these make `place = place op e` the same statement.
const COMPOUND: [&str; 5] = ["+", "-", "*", "/", "%"];

/// Where the right side being parsed stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    /// The right side of a plain `=`, its first operand not yet read.
    First,
    /// The right side of a plain `=` that does not open with the place itself.
    Plain,
    /// The right side of `op=`, or of a plain `=` that opens with `place op`.
    Compound,
}

/// An assignment whose right side is being parsed.
pub(crate) struct OpenAssign {
    context: u32,
    /// The place written and what it names, on pass 2.
    to: Option<(Value, Path)>,
    /// The member of a tuple written instead, which is no step of a [`Path`].
    member: Option<Value>,
    side: Side,
    written: bool,
    /// The loop the assignment stands in, and where its right side can leave it
    /// (`left_values`).
    in_loop: u16,
    pub(super) exits: Exits,
}

impl OpenAssign {
    /// `@FR-E-Asgn` — does an exit in the right side leave this assignment?  It ends the `ended`
    /// loops, or the whole function (`None`).
    pub(super) fn is_left(&self, context: u32, ended: Option<&[u16]>) -> bool {
        self.context == context && ended.is_none_or(|l| l.contains(&self.in_loop))
    }
}

/// The arguments of a compound assignment's right side that name its place or what holds it,
/// recorded on pass 2 and judged once every body is final.
pub(crate) struct CompoundCheck {
    def_nr: u32,
    root: u16,
    op: String,
    at: crate::lexer::Position,
    /// The callee, the parameter, and the steps from that parameter to the place.
    handed: Vec<(u32, u16, Vec<i32>)>,
}

/// The place `v` names, or `None` for a computed value.
fn path_of(v: &Value, data: &Data) -> Option<Path> {
    match v.unspan() {
        Value::Var(x) => Some((*x, Vec::new())),
        Value::Insert(ops) if ops.len() == 1 => path_of(&ops[0], data),
        Value::Block(b) if b.operators.len() == 1 => path_of(&b.operators[0], data),
        Value::Call(d, args) => {
            let name = data.def(*d).name();
            if !name.starts_with("Op") {
                return None;
            }
            let (root, mut steps) = path_of(args.first()?, data)?;
            match name {
                "OpCreateStack" | "OpVarRef" | "OpRefAlias" => return Some((root, steps)),
                "OpGetVector" | "OpVectorRef" | "OpGetRecord" => steps.push(ELEMENT),
                _ if name.starts_with("OpGet") => {
                    steps.push(match args.get(1).map(Value::unspan) {
                        Some(Value::Int(offset)) => *offset,
                        _ => ELEMENT,
                    })
                }
                _ => return None,
            }
            Some((root, steps))
        }
        _ => None,
    }
}

/// Can the two be one place, or one hold the other?
fn meet(a: &[i32], b: &[i32]) -> bool {
    a.iter()
        .zip(b)
        .all(|(x, y)| x == y || *x == ELEMENT || *y == ELEMENT)
}

/// Does `callee` change anything of what its parameter `param` is handed?  A `&` parameter is
/// declared to: one that is not is `const`, or reported as a `&` without a use.
fn changes_any(data: &Data, callee: u32, param: u16) -> bool {
    data.def(callee)
        .attributes()
        .get(param as usize)
        .is_some_and(|a| matches!(a.typedef.base(), Type::RefVar(_)) && !a.constant)
        || params_written_through(data, callee).contains(&param)
}

/// The place an operator changes, where `name` is one that does.
fn changed_by<'a>(name: &str, args: &'a [Value]) -> Option<&'a Value> {
    // (A record's end closes the append its begin opened: the begin says which list it is.)
    if name == "OpFinishRecord" {
        None
    } else if super::op_writes_first_arg(name) {
        args.first()
    } else if super::op_writes_second_arg(name) {
        args.get(1)
    } else {
        None
    }
}

/// The field an append through its OWNER names, by its number in the owner's type
/// (`OpNewRecord(o, type, field)`); `None` for one that names the list itself.
fn owned_field(stores: &Stores, name: &str, args: &[Value]) -> Option<i32> {
    let at = match name {
        "OpNewRecord" => 1,
        "OpFillKeyed" => 3,
        _ => return None,
    };
    match (args.get(at)?.unspan(), args.get(at + 1)?.unspan()) {
        (Value::Int(tp), Value::Int(field)) if *field != i32::from(u16::MAX) => {
            let at = stores.field_position(u16::try_from(*tp).ok()?, u16::try_from(*field).ok()?);
            Some(if at == u16::MAX {
                ELEMENT
            } else {
                i32::from(at)
            })
        }
        _ => None,
    }
}

/// Does `callee`, called from function `from`, change the place `rest` below its parameter
/// `param`?  Its own body is read, field by field; what it hands to a further call counts when
/// that call changes anything of it.  Of a function in another file only its header is known
/// wherever a file is built alone, so there any change of the parameter counts: the answer may
/// not depend on how the program is built.
fn changes(data: &Data, stores: &Stores, from: u32, callee: u32, param: u16, rest: &[i32]) -> bool {
    if !changes_any(data, callee, param) {
        return false;
    }
    let def = data.def(callee);
    let def_body = data.body(callee);
    if data.bodied_elsewhere.contains(&callee)
        || def.position().file != data.def(from).position().file
    {
        return true;
    }
    let link = def
        .attributes()
        .get(param as usize)
        .is_some_and(|a| matches!(a.typedef.base(), Type::RefVar(_)));
    // The places the body writes of the parameter, or hands to a call that changes them.
    let mut written: Vec<Vec<i32>> = Vec::new();
    def_body.code().any_node(&mut |n| {
        match n.unspan() {
            Value::Set(x, _) if *x == param && link => written.push(Vec::new()),
            Value::Call(op, args) => {
                let name = data.def(*op).name();
                if !name.starts_with("Op") {
                    for (i, a) in args.iter().enumerate() {
                        if let Some((root, steps)) = path_of(a, data)
                            && root == param
                            && changes_any(data, *op, i as u16)
                        {
                            written.push(steps);
                        }
                    }
                    return false;
                }
                if let Some((root, mut steps)) =
                    changed_by(name, args).and_then(|t| path_of(t, data))
                    && root == param
                {
                    if name.starts_with("OpSet")
                        && name != "OpSetKeyed"
                        && let Some(Value::Int(offset)) = args.get(1).map(Value::unspan)
                    {
                        steps.push(*offset);
                    }
                    steps.extend(owned_field(stores, name, args));
                    written.push(steps);
                }
            }
            _ => {}
        }
        false
    });
    // Written, but by a name the body gave a part of it: which part is not read.
    written.is_empty() || written.iter().any(|w| meet(w, rest))
}

impl Parser {
    /// The right side of `to op …` is parsed next.
    pub(super) fn open_assign(&mut self, place: &Value, op: &str) {
        let to = if self.first_pass {
            None
        } else {
            path_of(place, &self.data).map(|p| (place.clone(), p))
        };
        let member = (!self.first_pass && matches!(place.unspan(), Value::TupleGet(..)))
            .then(|| place.clone());
        if let Some((_, (root, steps))) = &to {
            let here = self.context;
            for o in &mut self.open_assigns {
                if o.side == Side::Compound
                    && o.context == here
                    && let Some((_, (r, s))) = &o.to
                    && r == root
                    && meet(s, steps)
                {
                    o.written = true;
                }
            }
        }
        self.open_assigns.push(OpenAssign {
            context: self.context,
            to,
            member,
            side: if op == "=" {
                Side::First
            } else {
                Side::Compound
            },
            written: false,
            in_loop: self.vars.current_loop,
            exits: Exits::default(),
        });
    }

    /// An expression begins: is it the right side of a plain `=`?
    pub(super) fn first_operand(&mut self) -> bool {
        match self.open_assigns.last_mut() {
            Some(o) if o.side == Side::First => {
                o.side = Side::Plain;
                o.to.is_some() || o.member.is_some()
            }
            _ => false,
        }
    }

    /// The first operand of a plain `=` is `code`, and `next` is the operator after it: when it
    /// is the place itself the statement is a compound assignment written out.
    pub(super) fn opens_with_place(&mut self, code: &Value, next: &str) {
        if !COMPOUND.contains(&next) {
            return;
        }
        let data = &self.data;
        if let Some(o) = self.open_assigns.last_mut()
            && let Some((to, _)) = &o.to
            && super::fit::same_place(data, to, code)
        {
            o.side = Side::Compound;
        }
    }

    /// Does the text from `at` name the variable `code` starts at?  A value that was refused
    /// (`x = nope(y)`, an overload without a type to choose it) leaves the place it was to fill
    /// in `code`, and its text names something else.
    fn names_root_of(&self, code: &Value, at: &crate::lexer::Position) -> bool {
        let mut root = code.unspan();
        while let Value::Call(_, args) = root
            && let Some(first) = args.first()
        {
            root = first.unspan();
        }
        let (Value::Var(v) | Value::TupleGet(v, _)) = root else {
            return true;
        };
        let name = self.vars.name(*v).split('#').next().unwrap_or_default();
        // (A captured name is a field of the closure's own record.)
        name.starts_with("__")
            || self
                .lexer
                .text_between(at, self.lexer.peek_pos())
                .is_some_and(|text| {
                    let text = text.trim_start_matches(['(', ' ']);
                    text.strip_prefix(name).is_some_and(|rest| {
                        !rest.starts_with(|c: char| c == '(' || c == '_' || c.is_alphanumeric())
                    })
                })
    }

    /// `@FR-E-Asgn` — the right side of a plain `=` is `code` and nothing more: when it is the
    /// place itself the statement changes nothing.  A link (`x = &x`) and a value whose copy
    /// takes a lease are given more than the value they had.
    pub(super) fn warn_given_itself(
        &mut self,
        code: &Value,
        tp: &Type,
        at: &crate::lexer::Position,
    ) {
        let leases = || {
            tp.base()
                .heap_def_nr()
                .is_some_and(|d| crate::lease::leases_whole(&self.data, d))
        };
        let same = self
            .open_assigns
            .last()
            .and_then(|o| o.member.as_ref().or(o.to.as_ref().map(|(to, _)| to)))
            .is_some_and(|to| super::advice::same_named(&self.data, to, code));
        if same && !self.amp_pending && !leases() && self.names_root_of(code, at) {
            self.warn_self_assign(at);
        }
    }

    /// The assignment opened last is parsed: refuse a write its right side spells out, and
    /// record the calls that are handed its place.
    pub(super) fn close_assign(&mut self, code: &Value, op: &str, at: &crate::lexer::Position) {
        let Some(open) = self.open_assigns.pop() else {
            return;
        };
        if self.first_pass {
            self.keep_exits((open.context, at.line, at.pos), open.exits);
        }
        let Some((_, (root, steps))) = open.to else {
            return;
        };
        if open.side != Side::Compound {
            return;
        }
        let mut written = open.written;
        let mut handed = Vec::new();
        code.walk(&mut |n| {
            let Value::Call(callee, args) = n else {
                return;
            };
            let name = self.data.def(*callee).name();
            // The list operations a method of the right side spells; the append and the clear
            // are also what this statement itself becomes.
            if matches!(
                name,
                "OpInsertVector" | "OpRemoveVector" | "OpSortVector" | "OpReverseVector"
            ) {
                written |= path_of(&args[0], &self.data)
                    .is_some_and(|(r, held)| r == root && meet(&held, &steps));
            }
            if name.starts_with("Op") {
                return;
            }
            for (i, a) in args.iter().enumerate() {
                if let Some((r, held)) = path_of(a, &self.data)
                    && r == root
                    && meet(&held, &steps)
                {
                    let rest = steps.get(held.len()..).unwrap_or_default().to_vec();
                    handed.push((*callee, i as u16, rest));
                }
            }
        });
        if written {
            let name = self.vars.written_name(root).to_string();
            diagnostic_at!(
                self.lexer,
                at,
                Level::Error,
                "the right side changes '{name}' where this `{op}` writes it, so the line does \
                 not say which value counts: make that change first, in a statement of its own"
            );
            return;
        }
        if !handed.is_empty() {
            self.compound_checks.push(CompoundCheck {
                def_nr: self.context,
                root,
                op: op.to_string(),
                at: *at,
                handed,
            });
        }
    }

    /// `@FR-E-Asgn-Compound` — refuse every recorded assignment one of whose calls changes the
    /// place it writes.
    pub(crate) fn check_compound_writes(&mut self) {
        let checks = std::mem::take(&mut self.compound_checks);
        if checks.is_empty() {
            return;
        }
        let _written_params = crate::use_analysis::written_params_summary_lazy(&self.data);
        for c in checks {
            if (c.def_nr as usize) >= self.data.definitions.len() {
                continue;
            }
            let Some((callee, ..)) = c.handed.iter().find(|(d, param, rest)| {
                changes(&self.data, &self.database, c.def_nr, *d, *param, rest)
            }) else {
                continue;
            };
            let by = self.data.def(*callee).original_name();
            let name = self
                .data
                .body(c.def_nr)
                .variables()
                .written_name(c.root)
                .to_string();
            let op = &c.op;
            let way_out = if matches!(self.data.def(*callee).returned().base(), Type::Void) {
                "make that change first, in a statement of its own".to_string()
            } else {
                format!("take the value first (`x = {by}(…);`), then use `x` here")
            };
            diagnostic_at!(
                self.lexer,
                &c.at,
                Level::Error,
                "`{by}` changes '{name}' where this `{op}` writes it, so the line does not say \
                 which value counts: {way_out}"
            );
        }
    }
}

/// One step of a place that picks by a value: the element or the record it answers, the value,
/// and its type.
struct Picked {
    step: Value,
    by: Value,
    tp: Type,
}

/// Can a value of type `t` be held in a name of its own by reading it: a scalar or a text?
fn holds_apart(t: &Type) -> bool {
    matches!(
        t.base(),
        Type::Integer(_)
            | Type::Character
            | Type::Boolean
            | Type::Float
            | Type::Single
            | Type::Text(_)
            | Type::Enum(_, false, _)
    )
}

/// `code` with every step of the place picking by `by` where it picked by `old`, and `picked`
/// following: the steps are told from the value's own reads by where they stand in the source.
fn pick_by(code: &mut Value, picked: &mut [Picked], old: &Value, by: &Value) {
    for p in picked.iter_mut().rev() {
        let mut step = p.step.clone();
        replace_subtree(&mut step, old, by);
        if step != p.step {
            replace_subtree(code, &p.step, &step);
            p.step = step;
        }
        replace_subtree(&mut p.by, old, by);
    }
}

/// Every occurrence of the subtree `from` in `code` becomes `with`.
fn replace_subtree(code: &mut Value, from: &Value, with: &Value) {
    if code.unspan() == from.unspan() {
        *code = with.clone();
        return;
    }
    code.for_each_child_mut(&mut |c| replace_subtree(c, from, with));
}

impl Parser {
    /// The indexes and keys the place `to` picks by, the innermost first.
    fn picked_by(&self, to: &Value, out: &mut Vec<Picked>) {
        let Value::Call(d, args) = to.unspan() else {
            return;
        };
        let name = self.data.def(*d).name();
        if !name.starts_with("OpGet") || args.is_empty() {
            return;
        }
        self.picked_by(&args[0], out);
        // (`OpGetVector(list, size, index)`, `OpGetRecord(collection, type, count, key…)`.)
        let first = match name {
            "OpGetVector" => 2,
            "OpGetRecord" => 3,
            _ => return,
        };
        for by in args.iter().skip(first) {
            out.push(Picked {
                step: to.unspan().clone(),
                by: by.unspan().clone(),
                tp: self.value_type(by),
            });
        }
    }

    /// The type of an index or a key: a variable's, or what the operator answers; nothing for
    /// any other shape.
    pub(super) fn value_type(&self, by: &Value) -> Type {
        match by.unspan() {
            Value::Var(x) => self.vars.tp(*x).peel_link().base().without_deps(),
            Value::Call(d, _) => self.data.def(*d).returned().base().without_deps(),
            _ => Type::Void,
        }
    }

    /// Is `by` read from where a call or a write can change it: a record's field, or what a `&`
    /// parameter names?
    fn reads_a_place(&self, by: &Value) -> bool {
        by.any_node(&mut |n| match n {
            Value::Var(x) => matches!(self.vars.tp(*x).base(), Type::RefVar(_)),
            Value::Call(d, _) => self.data.def(*d).name().starts_with("OpGet"),
            _ => false,
        })
    }

    /// Does running `n` itself — not its operands — change a place of the program: a call, or a
    /// write that is not into something this statement builds?
    fn changes_a_place(&self, n: &Value) -> bool {
        match n.unspan() {
            Value::CallRef(..) => true,
            Value::Set(x, _) => matches!(self.vars.tp(*x).base(), Type::RefVar(_)),
            Value::Call(d, args) => {
                let name = self.data.def(*d).name();
                if !name.starts_with("Op") {
                    return true;
                }
                if name == "OpFinishRecord" || !super::op_writes_first_arg(name) || args.is_empty()
                {
                    return false;
                }
                path_of(&args[0], &self.data).is_none_or(|(root, _)| !self.vars.made(root))
            }
            _ => false,
        }
    }

    /// Walked in the order it runs: is the step `step` of a place reached in `n` after something
    /// changed a place of the program?  `changed` carries what ran before.
    fn reached_changed(&self, n: &Value, step: &Value, changed: &mut bool) -> bool {
        let u = n.unspan();
        if u == step {
            return *changed;
        }
        match u {
            Value::If(cond, t, f) => {
                if self.reached_changed(cond, step, changed) {
                    return true;
                }
                let mut other = *changed;
                if self.reached_changed(t, step, changed)
                    || self.reached_changed(f, step, &mut other)
                {
                    return true;
                }
                *changed |= other;
                return false;
            }
            // (A later round comes after the change an earlier one made.)
            Value::Loop(_) => *changed |= u.any_node(&mut |c| self.changes_a_place(c)),
            _ => {}
        }
        let mut reached = false;
        u.for_each_child(&mut |c| reached = reached || self.reached_changed(c, step, changed));
        *changed |= self.changes_a_place(u);
        reached
    }

    /// `@FR-E-Left`, `@FR-E-Asgn-Compound` — an assignment reduces its place first, and once.
    /// What the place picks by — an index, a key — is read into a `___place_ix_N` before the
    /// statement where the value can change it, and every step that names the place again picks
    /// by that.  Without it the read and the write land in two elements: `v[i].out += bump(i)`
    /// reads one text and writes another, and a list append opens its record in one list and
    /// closes it in another, which loses it.
    ///
    /// A variable is held where the value writes it (`v[j] = It { n: bump(j) }`,
    /// `bump(i: &integer)`).  One read from a record, a closure's variable or a `&` parameter is
    /// held where a later step finds the place again after a call or a write.  Any other
    /// assignment is untouched.
    pub(super) fn fix_place_before_value(&mut self, code: &mut Value, to: &Value) {
        if self.first_pass || !matches!(to.unspan(), Value::Call(..)) {
            return;
        }
        let mut picked = Vec::new();
        self.picked_by(to, &mut picked);
        // (The whole place too: a `!` in it holds its element in a block of its own.)
        picked.push(Picked {
            step: to.unspan().clone(),
            by: Value::Null,
            tp: Type::Void,
        });
        // (A write that took its place's indices ahead, [`Self::record_place_turn`], names no
        // step of the place as it was written.)
        if !code.any_node(&mut |n| picked.iter().any(|p| p.step == *n)) {
            return;
        }
        let mut read: Vec<u16> = Vec::new();
        to.any_node(&mut |n| {
            if let Value::Var(x) = n
                && !read.contains(x)
            {
                read.push(*x);
            }
            false
        });
        let create_stack = self.data.def_nr("OpCreateStack");
        let written = |x: u16, code: &Value| {
            code.any_node(&mut |n| match n {
                Value::Set(y, _) => *y == x,
                Value::Call(d, a) => {
                    *d == create_stack
                        && matches!(a.first().map(Value::unspan), Some(Value::Var(y)) if *y == x)
                }
                _ => false,
            })
        };
        let root = path_of(to, &self.data).map(|(root, _)| root);
        let mut prefix = Vec::new();
        for x in read {
            // A variable the PLACE writes itself — a `??` temp inside an index — is the
            // place's own work, defined there, not a value moving the place.
            if Some(x) == root
                || !holds_apart(self.vars.tp(x))
                || !written(x, code)
                || written(x, to)
            {
                continue;
            }
            let tp = self.vars.tp(x).without_deps();
            let t = self.create_unique("__place_ix", &tp);
            prefix.push(v_set(t, Value::Var(x)));
            pick_by(code, &mut picked, &Value::Var(x), &Value::Var(t));
        }
        for at in 0..picked.len() {
            if !holds_apart(&picked[at].tp) || !self.reads_a_place(&picked[at].by) {
                continue;
            }
            if self.reached_changed(code, &picked[at].step, &mut false) {
                let (by, tp) = (picked[at].by.clone(), picked[at].tp.clone());
                let t = self.create_unique("__place_ix", &tp);
                prefix.push(v_set(t, by.clone()));
                pick_by(code, &mut picked, &by, &Value::Var(t));
            }
        }
        if prefix.is_empty() {
            return;
        }
        prefix.push(std::mem::replace(code, Value::Null));
        *code = Value::Insert(prefix);
    }
}
