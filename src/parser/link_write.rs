// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! A whole record written into the place a `&` variable names (`@FR-B-Ref-Write`, @C185): the
//! copy, and a choice (`if`, `match`, `??`) taken apart into the values it ends in.

use super::{Parser, Type, Value};
use crate::data::{Deps, v_block, v_if, v_set};

impl Parser {
    /// Is `code` a choice or a block, whose value is the one it ends in?  A record's literal is a
    /// value itself, and so is the copy a write through a link made of a view.
    pub(crate) fn ends_in_value(code: &Value) -> bool {
        match code.unspan() {
            Value::If(..) => true,
            Value::Block(b) => {
                !b.operators.is_empty()
                    && !matches!(b.name, "Object" | "EnumUnitLit" | "materialized_amp_field")
            }
            Value::Insert(ops) => !ops.is_empty(),
            _ => false,
        }
    }

    /// Each value `code` ends in, handed to `each`.
    pub(crate) fn each_end(code: &mut Value, each: &mut dyn FnMut(&mut Value)) {
        if !Self::ends_in_value(code) {
            return each(code);
        }
        match code.unspan_mut() {
            Value::If(_, then, other) => {
                Self::each_end(then, each);
                Self::each_end(other, each);
            }
            Value::Block(b) => {
                if let Some(last) = b.operators.last_mut() {
                    Self::each_end(last, each);
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last_mut() {
                    Self::each_end(last, each);
                }
            }
            _ => {}
        }
    }

    /// Do two expressions name one place?  Read through their source positions, each of which
    /// goes down to an index literal, and through the two spellings of an element read: the target
    /// of a write is dense, and `a[0]!` reads the same element through the one that may miss.
    fn names_same_place(&self, a: &Value, b: &Value) -> bool {
        let dense = |d: u32| match self.data.def(d).name() {
            "OpGetVectorNullable" => "OpGetVector",
            "OpVectorRefNullable" => "OpVectorRef",
            name => name,
        };
        match (a.unspan(), b.unspan()) {
            (Value::Call(dx, ax), Value::Call(dy, ay)) => {
                (dx == dy || dense(*dx) == dense(*dy))
                    && ax.len() == ay.len()
                    && ax.iter().zip(ay).all(|(p, q)| self.names_same_place(p, q))
            }
            (x, y) => x == y,
        }
    }

    /// Does `n` read through `place`: a projection whose base is the place itself?
    pub(crate) fn reads_through(&self, n: &Value, place: &Value) -> bool {
        n.any_node(&mut |n| {
            matches!(n.unspan(), Value::Call(_, args)
                if args.first().is_some_and(|a| self.names_same_place(a, place)))
        })
    }

    /// Does `n` bind a heap local to `place`, or to a value read through it?  An arm that ends in
    /// such a local, or calls with one, may answer a value inside the place.
    pub(crate) fn binds_inside(&self, n: &Value, place: &Value) -> bool {
        n.any_node(&mut |n| {
            matches!(n, Value::Set(x, rhs)
                if crate::data::is_dbref(self.vars.tp(*x).base())
                    && (self.names_same_place(rhs, place) || self.reads_through(rhs, place)))
        })
    }

    /// Is `v = val` through the `&` variable `v` written INTO the place it names, though `v` is no
    /// parameter, or the place may be empty (loft#3013)?  A value that is no fresh record — a
    /// choice or a block, whose store another name of this frame may hold and release, or a call
    /// that may answer its argument — cannot become the place's record as it is.
    /// `LOFT_NO_LINK_CHOICE_INTO=1` answers no.
    pub(crate) fn link_writes_into(&self, v: u16, val: &Value, src: &Type) -> bool {
        if self.first_pass
            || matches!(src.base(), Type::Null)
            || !crate::keys::link_choice_into()
            || !self.names_record_place(v)
        {
            return false;
        }
        if Self::ends_in_value(val) && self.link_may_be_empty(v) {
            return true;
        }
        !self.vars.is_argument(v)
            && !matches!(src, Type::Optional(_))
            && (Self::ends_in_value(val)
                || matches!(val.unspan(), Value::Call(d, _)
                    if !self.data.def(*d).name().starts_with("Op")
                        && self.data.def(*d).returns_borrowed_view()))
    }

    /// `@FR-N-Store`, @C163 — is a whole write to the variable `v` a write into a DENSE place,
    /// which has no null to hold: a record or struct-enum field or element a local links, or the
    /// place of a `&R` parameter or of a link to one?  A link to a local's own variable is none:
    /// a local holds the null.
    pub(crate) fn writes_a_dense_place(&self, v: u16) -> bool {
        if v >= self.vars.count() {
            return false;
        }
        match self.vars.tp(v).base() {
            Type::RefVar(inner) => {
                !matches!(**inner, Type::Optional(_))
                    && !self.data.is_nullable_wrapper(inner)
                    && self.written_into(v)
            }
            // (An `E?` place holds the null in its tag; a link by an index that may be past the
            // end is typed `E?` whatever the place is declared.)
            place @ (Type::Reference(..) | Type::Enum(_, true, _)) => {
                self.vars.is_amp_link(v)
                    && !self.data.is_nullable_wrapper(place)
                    && (!self.vars.tp(v).is_optional()
                        || self.vars.is_dense_link(v)
                        || matches!(place, Type::Reference(..)))
            }
            _ => false,
        }
    }

    fn link_may_be_empty(&self, v: u16) -> bool {
        matches!(self.vars.tp(v).base(), Type::RefVar(inner) if matches!(**inner, Type::Optional(_)))
    }

    /// The whole write `v = val` through a `&R` / `&R?` variable `v` whose place holds a record of
    /// type `inner` (@C185): a copy INTO that record, after a fresh one is installed where a
    /// nullable place is empty.  A choice written to such a place is written arm by arm.
    pub(crate) fn write_into_link(
        &mut self,
        to: &Value,
        v: u16,
        val: &Value,
        inner: &Type,
        src: &Type,
    ) -> Value {
        if !self.link_writes_into(v, val, src) || !self.link_may_be_empty(v) {
            return self.write_value_into(to, v, val, inner);
        }
        let around = self.choice_binds_inside;
        self.choice_binds_inside = self.binds_inside(val, to);
        let absent = matches!(src, Type::Optional(_));
        let mut write = val.clone();
        Self::each_end(&mut write, &mut |end| {
            *end = self.write_arm(to, v, end, inner, absent);
        });
        self.choice_binds_inside = around;
        Self::answers_nothing(&mut write);
        write
    }

    /// The blocks of a choice whose ends are now statements have no value, and an arm is a
    /// statement list of its own.
    fn answers_nothing(code: &mut Value) {
        if !Self::ends_in_value(code) {
            return;
        }
        match code.unspan_mut() {
            Value::If(_, then, other) => {
                for arm in [then, other] {
                    Self::answers_nothing(arm);
                    // A `??`'s arm is a bare value: the write is a statement, with its own release.
                    if !matches!(arm.unspan(), Value::Block(_)) {
                        let write = std::mem::replace(&mut **arm, Value::Null);
                        **arm = v_block(vec![write], Type::Void, "choice_arm");
                    }
                }
            }
            Value::Block(b) if b.name != Self::PARAM_INSTALL => {
                b.result = Type::Void;
                if let Some(last) = b.operators.last_mut() {
                    Self::answers_nothing(last);
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last_mut() {
                    Self::answers_nothing(last);
                }
            }
            _ => {}
        }
    }

    fn write_value_into(&mut self, to: &Value, v: u16, val: &Value, inner: &Type) -> Value {
        let Type::Optional(rec) = inner else {
            return self.copy_ref(to, val, inner);
        };
        let rec = (**rec).clone();
        let copy = self.copy_ref(to, val, &rec);
        if self.first_pass {
            return copy;
        }
        let install = self.install_into_empty_param(v, &rec);
        Value::Insert(vec![install, copy])
    }

    /// One arm's value written to a place that may be empty: `null` empties it, and every other
    /// value installs and copies.  `absent`: the choice may answer no record.
    fn write_arm(&mut self, to: &Value, v: u16, end: &Value, inner: &Type, absent: bool) -> Value {
        let empties = v_set(v, self.cl("OpNullRefSentinel", &[]));
        match end.unspan() {
            // The arm leaves: it writes nothing.
            Value::Return(_) | Value::Break(_) | Value::Continue(_) => return end.clone(),
            Value::Null => return empties,
            Value::Call(d, _) if self.data.def(*d).name() == "OpNullRefSentinel" => return empties,
            Value::Call(d, _) if absent && !self.data.def(*d).name().starts_with("Op") => {
                let def = self.data.def(*d);
                if !matches!(def.returned(), Type::Optional(_)) {
                    return if crate::data::is_dbref(def.returned().base()) {
                        self.write_value_into(to, v, end, inner)
                    } else {
                        end.clone()
                    };
                }
                if !def.returns_borrowed_view() {
                    return v_set(v, end.clone());
                }
            }
            // The answer of a call through a function value is this frame's own.
            Value::CallRef(..) if absent => return v_set(v, end.clone()),
            Value::Var(x) if matches!(self.vars.tp(*x), Type::Optional(_)) => {}
            Value::Call(..) => {}
            _ => return self.write_value_into(to, v, end, inner),
        }
        if !absent {
            return self.write_value_into(to, v, end, inner);
        }
        // A value that may be absent is read once, into a view.
        let rec = inner.base().without_deps();
        let (td, kt) = rec
            .heap_def_nr()
            .map_or((u32::MAX, u16::MAX), |d| (d, self.data.def(d).known_type()));
        let source = self
            .stage_source_inside_place(to, end, td, kt, i32::from(kt))
            .0;
        let view = self
            .vars
            .work_refs_p2(&rec.with_deps(&Deps::frame1(v)), &mut self.lexer);
        self.vars.set_skip_free(view);
        self.vars.mark_inline_ref(view);
        let held = self.cl("OpRefIsNull", &[Value::Var(view)]);
        let bound = std::mem::take(&mut self.choice_binds_inside);
        let write = self.write_value_into(to, v, &Value::Var(view), inner);
        self.choice_binds_inside = bound;
        Value::Insert(vec![v_set(view, source), v_if(held, empties, write)])
    }
}
