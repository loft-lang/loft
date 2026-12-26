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
//! A part of the assignments to a place (`@F21`).

use super::{Level, Parser, Value, diagnostic_format};
use crate::data::{Data, Type};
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
    side: Side,
    written: bool,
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
    def.code().any_node(&mut |n| {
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
    pub(super) fn open_assign(&mut self, to: &Value, op: &str) {
        let to = if self.first_pass {
            None
        } else {
            path_of(to, &self.data).map(|p| (to.clone(), p))
        };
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
            side: if op == "=" {
                Side::First
            } else {
                Side::Compound
            },
            written: false,
        });
    }

    /// An expression begins: is it the right side of a plain `=`?
    pub(super) fn first_operand(&mut self) -> bool {
        match self.open_assigns.last_mut() {
            Some(o) if o.side == Side::First => {
                o.side = Side::Plain;
                o.to.is_some()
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

    /// The assignment opened last is parsed: refuse a write its right side spells out, and
    /// record the calls that are handed its place.
    pub(super) fn close_assign(&mut self, code: &Value, op: &str, at: &crate::lexer::Position) {
        let Some(open) = self.open_assigns.pop() else {
            return;
        };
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
                .def(c.def_nr)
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
