// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! The place a FUNCTION VALUE returns (`@FR-B-RefType-Return`, `@FR-L-OutOfLine`): one form
//! for every function of one type, chosen at compile time when the value is taken.

use super::{Parser, Type, Value, v_block};
use crate::data::{DefType, Deps};

impl Parser {
    /// The definition a function VALUE of `d_nr` calls (`g = rkid`, a function passed by name).
    ///
    /// A call by name of a place return that names an OUT-OF-LINE child (`fn rkid(t: Tree) ->
    /// &Tree? { t.right }`) hands back the child's SLOT, and the caller takes the step to the
    /// record (`OpRefFromChildRec`, `calls.rs`) because it reads the callee's definition
    /// (`returned_ref_ool`).  A call through a function value has no definition to read, and
    /// another function of the same type hands back the record itself, so it read the slot as
    /// the record: `12884901901` for `6`, writes outside the child (@PLN236 P2-D6).  The kind
    /// may not enter the type (`(L-OutOfLine)`: only the bytes differ), and is not carried at
    /// run time (C18), so the value is given a TWIN that takes the step itself — `__pv_rkid(t)
    /// = OpRefFromChildRec(rkid(t))` — and every function value of the type returns the record.
    ///
    /// A function that borrows a parameter for its answer is given its VALUE BODY instead
    /// ([`Self::value_body`]).  Answers `d_nr` itself for every other function and in the first
    /// pass.  A place return with a `&` parameter gets no twin: its call would hand the link on
    /// unlowered.
    pub(crate) fn fn_value_def(&mut self, d_nr: u32) -> u32 {
        self.note_function_value(d_nr);
        let place = self.place_value_twin(d_nr);
        if place != d_nr {
            return place;
        }
        self.value_body(d_nr)
    }

    /// The place-return twin of [`Self::fn_value_def`]; `d_nr` itself where none is wanted,
    /// and under `LOFT_NO_PLACE_VALUE_TWIN=1`.
    fn place_value_twin(&mut self, d_nr: u32) -> u32 {
        let def = self.data.def(d_nr);
        if self.first_pass
            || !def.returned_ref
            || !def.returned_ref_ool
            || def
                .attributes
                .iter()
                .any(|a| matches!(a.typedef.base(), Type::RefVar(_)))
            || crate::env_once!(std::env::var_os("LOFT_NO_PLACE_VALUE_TWIN").is_some())
            || self
                .link_slot_kt(def.returned(), def.returned_ref, def.returned_const)
                .is_some()
        {
            return d_nr;
        }
        let name = format!("__pv_{}", def.name);
        let param = def.returned_ref_param;
        let t_nr = self.forwarding_twin(d_nr, &name, "place_value_twin", |p, call| {
            p.cl("OpRefFromChildRec", &[call])
        });
        let twin = &mut self.data.definitions[t_nr as usize];
        twin.returned_ref = true;
        twin.returned_ref_param = param;
        t_nr
    }

    /// `@PLN239` P4 S7 — the body a function VALUE of `d_nr` calls when `d_nr` answers a
    /// record that borrows one of its parameters (`fn proj(h: H) -> In { h.inner }`).  A call
    /// through a value cannot read the definition to learn that the answer is borrowed, so the
    /// value's body answers a store the caller owns, in its return buffer: the copy a direct
    /// caller would make is made inside.  A returned value never aliases its source
    /// (`@FR-F-Return`), so the copy changes no answer.
    ///
    /// The parser names it as a body that calls `d_nr`, whose final body may not be parsed
    /// yet; [`crate::variants::fill_value_bodies`] gives it `d_nr`'s body, its borrowing exits
    /// copying, before the scope pass.  Answers `d_nr` itself for a lambda (its body is only
    /// ever called through a value), for a function another load already compiled, and under
    /// `LOFT_NO_VALUE_BODY=1`; `LOFT_NO_LINK_VALUE_BODY=1` leaves out one with a `&` parameter.
    fn value_body(&mut self, d_nr: u32) -> u32 {
        let def = self.data.def(d_nr);
        let def_body = self.data.body(d_nr);
        // A vector answer's value body forwards (`variants::vector_forwarder`): it calls `d_nr`
        // and copies the answer, so it needs no body of `d_nr`'s own.
        let vector = matches!(def.returned().base(), Type::Vector(..));
        if vector && crate::parser::vector_value_body_off() {
            return d_nr;
        }
        let borrows = def.hidden_return_buffer_attr().is_some()
            && crate::variants::answers_a_store(def.returned().base())
            && def.returned().depend().into_iter().any(|d| {
                d != u16::MAX
                    && def
                        .attributes
                        .get(usize::from(d))
                        .is_some_and(|a| !a.hidden)
            });
        let links = def
            .attributes
            .iter()
            .any(|a| !a.hidden && matches!(a.typedef.base(), Type::RefVar(_)));
        let links_off = crate::env_once!(std::env::var_os("LOFT_NO_LINK_VALUE_BODY").is_some());
        if self.first_pass
            || !borrows
            || def_body.variables.done && !vector
            || def.name.starts_with("n___lambda")
            || def.closure_record() != u32::MAX
            || def.returned_ref
            || links && links_off
            || crate::env_once!(std::env::var_os("LOFT_NO_VALUE_BODY").is_some())
        {
            return d_nr;
        }
        let name = format!("__vb_{}", def.name);
        let known = self.data.def_nr(&name);
        if known != u32::MAX {
            return known;
        }
        let t_nr = self.forwarding_twin(d_nr, &name, "value_body", |_, call| call);
        self.data.value_bodies.push((t_nr, d_nr));
        t_nr
    }

    /// A definition `name` with `d_nr`'s parameters and return whose body answers
    /// `wrap(d_nr(params…))`, or the one already made under that name.
    fn forwarding_twin(
        &mut self,
        d_nr: u32,
        name: &str,
        why: &'static str,
        wrap: impl FnOnce(&mut Self, Value) -> Value,
    ) -> u32 {
        let known = self.data.def_nr(name);
        if known != u32::MAX {
            return known;
        }
        let def = self.data.def(d_nr);
        let pos = *self.lexer.pos();
        let returned = def.returned().clone();
        let params: Vec<(String, Type, bool, crate::variables::NameKind)> = def
            .attributes
            .iter()
            .map(|a| (a.name.clone(), a.typedef.clone(), a.hidden, a.name_kind()))
            .collect();
        // A variable that holds the twin knows the function's defaults (`@FR-F-Default-Held`).
        let defaults: Vec<Value> = def.attributes.iter().map(|a| a.value.clone()).collect();
        let t_nr = self
            .data
            .add_def(name, &pos, crate::data::DefType::Function);
        let mut tvars = crate::variables::Function::new(name, pos.file.as_str());
        let mut args = Vec::with_capacity(params.len());
        for (pname, ptype, hidden, kind) in &params {
            let a = self
                .data
                .add_attribute(&mut self.lexer, t_nr, pname, ptype.clone());
            if *hidden {
                self.data.definitions[t_nr as usize].attributes[a].hidden = true;
            }
            self.data.definitions[t_nr as usize].attributes[a].value = defaults[a].clone();
            self.data.definitions[t_nr as usize].attributes[a].name_made =
                crate::variables::VarName::new(pname, *kind).is_made();
            let kind = *kind;
            let v = tvars.add_variable(
                crate::variables::VarName::new(pname, kind),
                ptype,
                &mut self.lexer,
            );
            tvars.become_argument(v);
            tvars.defined(v);
            args.push(Value::Var(v));
        }
        self.data.set_returned(t_nr, returned.clone());
        self.data.definitions[t_nr as usize].synthetic = Some(why);
        let step = wrap(self, Value::Call(d_nr, args));
        let body = v_block(vec![Value::Return(Box::new(step))], returned, why);
        self.data.bodies[t_nr as usize].code = body;
        self.data.set_body(t_nr, tvars);
        self.data.def_used(t_nr);
        self.data.def_used(d_nr);
        t_nr
    }

    /// `@C182`, `@FR-B-RefType-Return` — what an exit of a writable `-> &τ?` names when it is
    /// a place of a `τ` that may be MISSING rather than a place that holds a `τ?`: an element
    /// by index, a lookup by key, a field holding a record that is never null.  `None` for a
    /// slot — the payload read of a tagged `__nullable<τ>` (a field or a `vector<τ?>`
    /// element, named or not), an out-of-line child, a `&τ?` parameter or link, another
    /// place return, `null`.  Through a writable `&τ?` a whole write fills the slot and `=
    /// null` empties it, which a missing place cannot take, and a function value of the type
    /// may hold either — so the type carries the difference and no call carries a kind.
    /// Only a record `τ` is asked: a scalar place is one shape whether it may be missing or
    /// holds a `τ?`.  `LOFT_NO_SLOT_EXIT_CHECK=1` admits every exit, as before @C182.
    pub(crate) fn missing_place_exit(
        &self,
        leaf: &Value,
        env: &[(u16, Value)],
    ) -> Option<(&'static str, &'static str)> {
        let def = self.data.def(self.context);
        let slot = self.data.is_nullable_wrapper(def.returned());
        if self.first_pass
            || !def.returned_ref
            || def.returned_const
            || !slot && !matches!(def.returned(), Type::Optional(_))
            || !slot
                && !matches!(
                    def.returned().base(),
                    Type::Reference(..) | Type::Enum(_, true, _)
                )
            || crate::env_once!(std::env::var_os("LOFT_NO_SLOT_EXIT_CHECK").is_some())
        {
            return None;
        }
        if slot
            && let Value::Var(v) = leaf.unspan()
            && self.vars.is_argument(*v)
            && matches!(self.vars.tp(*v).base(), Type::RefVar(_))
        {
            // A `&S?` parameter holds the caller's VALUE in a cell of the call, stored back
            // into a field when the call ends, so a write through the place handed back —
            // which comes after that — reaches neither the cell nor the field.  Refused
            // until such a parameter holds the slot itself (C18 step 6).
            return Some((
                "its `&` parameter",
                ", but a `&` parameter holds the caller's value rather than its slot, so a \
                 write through the place returned could not reach it; return the field or \
                 element itself (`h.inner`), with its holder as the parameter",
            ));
        }
        let Value::Call(d, args) = leaf.unspan() else {
            return None;
        };
        match self.data.def(*d).name.as_str() {
            "OpGetVector" | "OpVectorRef" => Some((
                "an element by index",
                ", and this place holds a value that may be missing: declare `-> &τ` to write \
                 it (a miss reads null and a write to it is lost), or `-> const &τ?` to read it",
            )),
            "OpGetRecord" | "OpGetHash" | "OpGetSorted" | "OpGetIndex" | "OpGetRadix" => Some((
                "a lookup by key",
                ", and this place holds a value that may be missing: declare `-> &τ` to \
                     write it (a miss reads null and a write to it is lost), or `-> const &τ?` \
                     to read it",
            )),
            // A struct-enum slot is a field read too; the return's conversion tells it from a
            // dense field, which it refuses (`Parser::returning_enum_slot`).
            "OpGetField" if self.enum_slot_form(def.returned(), true, false) => None,
            "OpGetField" => match args.as_slice() {
                [inner, _, Value::Int(_)]
                    if !self.is_tagged_slot(leaf, env, 0)
                        && !self.is_tagged_slot(inner, env, 0) =>
                {
                    Some((
                        "a field",
                        ", and this field holds a value that is never null: declare `-> &τ` to \
                         write it, or `-> const &τ?` to read it",
                    ))
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// Is `v` a tagged `__nullable<τ>` slot — its projection (`OpGetField(_, _, kt)` at the
    /// slot's row), or a variable that names one (the work reference a read through the tag
    /// binds, a link to a slot)?
    fn is_tagged_slot(&self, v: &Value, env: &[(u16, Value)], depth: u8) -> bool {
        let tagged =
            |kt: u16| kt != u16::MAX && self.database.type_name(kt).starts_with("__nullable<");
        match v.unspan() {
            Value::Call(d, a) if self.data.def(*d).name == "OpGetField" => {
                matches!(a.as_slice(), [_, _, Value::Int(kt)]
                    if *kt >= 0 && *kt < i32::from(u16::MAX) && tagged(*kt as u16))
            }
            Value::Var(var) => {
                let by_type = match self.vars.tp(*var).base() {
                    Type::Enum(e, true, _) | Type::Reference(e, _) => {
                        self.data.def(*e).name.starts_with("__nullable<")
                    }
                    _ => false,
                };
                by_type
                    || depth < 8
                        && env
                            .iter()
                            .rev()
                            .find(|(n, _)| n == var)
                            .is_some_and(|(_, rhs)| self.is_tagged_slot(rhs, env, depth + 1))
            }
            Value::If(_, t, e) => {
                self.is_tagged_slot(t, env, depth + 1) && self.is_tagged_slot(e, env, depth + 1)
            }
            _ => false,
        }
    }

    /// `@C182`, `@FR-B-RefType-Return` — the tagged slot a writable `-> &S?` hands back, for a
    /// struct `S` off every size cycle: its `__nullable<S>`, or `None` for any other return.
    /// Such a function names places that hold an `S?` (its exits are refused otherwise,
    /// [`Self::missing_place_exit`]), and for `S` every such place is one tagged slot — a
    /// field and a `vector<S?>` element alike — so the call hands back the slot and its caller
    /// reads it through the tag and writes it as `p.inner` is written: `pin(p) = S { … }`
    /// fills an absent slot and `pin(p) = null` empties it.  Read through the tag in the
    /// callee instead, an absent slot answered no place and both writes were lost (@PLN236
    /// P2-D7).  Decided from the signature alone, so a caller in any order and a function
    /// value of the type see one form, and nothing is carried at run time.  A recursive `S`
    /// is out of line instead (`returned_ref_ool`).  `LOFT_NO_SLOT_PLACE_RETURN=1` reads
    /// through the tag in the callee, as before.
    pub(crate) fn tagged_slot_form(
        &self,
        returned: &Type,
        returned_ref: bool,
        returned_const: bool,
    ) -> Option<u32> {
        if !returned_ref
            || returned_const
            || crate::env_once!(std::env::var_os("LOFT_NO_SLOT_PLACE_RETURN").is_some())
        {
            return None;
        }
        let Type::Optional(inner) = returned else {
            return None;
        };
        let Type::Reference(s, _) = inner.base() else {
            return None;
        };
        // A recursive `S`'s `S?` slot is a link word (`Self::link_slot_kt`), not a tagged record.
        if !matches!(self.data.def_type(*s), DefType::Struct)
            || self.data.def(*s).synthetic.is_some()
            || self.data.held_out_of_line(*s)
        {
            return None;
        }
        self.data.existing_nullable_enum(*s)
    }

    /// `@C182`, `@FR-L-OutOfLine` — the content row of the link word a writable `-> &S?` of a
    /// recursive struct `S` hands back, when the slot of `S?` is that link word (the field's own
    /// four bytes, with no tagged record between it and `S`): every such function hands back
    /// the slot, by name and as a function value alike, and the caller takes the step to the
    /// record (`OpRefFromChildRec`) or fills and empties the slot through it.  Decided from the
    /// signature, so a call through a function value of the type reads the same form a call by
    /// name does and nothing is carried at run time.  `None` for every other return and in the
    /// first pass (before the layout exists).
    pub(crate) fn link_slot_kt(
        &self,
        returned: &Type,
        ret_ref: bool,
        ret_const: bool,
    ) -> Option<i32> {
        if self.first_pass || !ret_ref || ret_const {
            return None;
        }
        if !returned.is_optional() {
            return None;
        }
        let Type::Reference(s, deps) = returned.base() else {
            return None;
        };
        if deps.is_pointer_marker()
            || !matches!(self.data.def_type(*s), DefType::Struct)
            || !self.data.held_out_of_line(*s)
        {
            return None;
        }
        let kt = self.out_of_line_kt(returned.base());
        (kt > 0 && kt != i32::from(u16::MAX)).then_some(kt)
    }

    /// `@C182`, `@FR-L-OutOfLine` — the content row of a vector element of type `etp` when the
    /// element is a link word ([`crate::data::Data::element_is_link_word`]): `τ?` of a struct
    /// `τ` on a size cycle.  `u16::MAX` in the first pass, as an out-of-line field's is.
    pub(crate) fn link_word_elem_kt(&self, etp: &Type) -> Option<i32> {
        if !etp.is_optional() {
            return None;
        }
        let Type::Reference(d, deps) = etp.base() else {
            return None;
        };
        (!deps.is_pointer_marker() && self.data.element_is_link_word(*d))
            .then(|| self.out_of_line_kt(etp.base()))
    }

    /// `@C182` — element `index` of a vector of link words, read as an out-of-line field is:
    /// `OpRefFromChildRec(OpGetField(slot, 0, kt))`, the slot the element's four bytes.  So a
    /// fill, a `null` and a whole write reach the element through the same place
    /// ([`Self::out_of_line_place`]) a `τ?` field takes.
    pub(crate) fn link_word_elem_read(&mut self, vector: Value, index: Value, kt: i32) -> Value {
        let slot = self.cl("OpGetVector", &[vector, Value::Int(4), index]);
        let field = self.cl("OpGetField", &[slot, Value::Int(0), Value::Int(kt)]);
        self.cl("OpRefFromChildRec", &[field])
    }

    /// `@C182` — append an absent slot to a vector of link words and name it: the push, then
    /// the field place of the new last element, which a value is written into as into a `τ?`
    /// field (`out_of_line_set`).  A `null` needs nothing past the push.
    pub(crate) fn link_word_push(&mut self, container: &Value, kt: i32) -> (Value, Value) {
        let push = self.cl("OpPushInt4", &[container.clone(), Value::Int(0)]);
        let len = self.cl("OpLengthVector", std::slice::from_ref(container));
        let last = self.cl("OpMinInt", &[len, Value::Int(1)]);
        let slot = self.cl("OpGetVector", &[container.clone(), Value::Int(4), last]);
        let field = self.cl("OpGetField", &[slot, Value::Int(0), Value::Int(kt)]);
        (push, field)
    }

    /// The link word a call hands back, with its content row: a call by name of a function
    /// whose exits are out-of-line fields (`returned_ref_ool`), or a call through a function
    /// value of a type [`Self::link_slot_kt`] answers.  `None` for any other call.
    pub(crate) fn link_slot_call(&self, call: &Value) -> Option<i32> {
        match call.unspan() {
            Value::Call(g, _) => {
                let gdef = self.data.def(*g);
                if gdef.returned_ref && gdef.returned_ref_ool {
                    return Some(self.out_of_line_kt(gdef.returned()));
                }
                None
            }
            Value::CallRef(fv, _) => {
                let Type::Function(_, ret, _, consts) = Self::fn_slot_type(self.vars.tp(*fv))
                else {
                    return None;
                };
                self.link_slot_kt(ret, consts.ret_ref(), consts.ret_const())
            }
            Value::Block(bl) if bl.name == "fnlink" => {
                bl.operators.last().and_then(|op| self.link_slot_call(op))
            }
            _ => None,
        }
    }

    /// A call through a function value: the record, read through the link word its function
    /// hands back when [`Self::link_slot_kt`] gives the type that form.
    pub(crate) fn step_from_link_slot(
        &mut self,
        call: Value,
        ret: &Type,
        consts: crate::data::ConstParams,
    ) -> Value {
        if self
            .link_slot_kt(ret, consts.ret_ref(), consts.ret_const())
            .is_some()
        {
            self.cl("OpRefFromChildRec", &[call])
        } else {
            call
        }
    }

    /// `@C182`, `@FR-B-RefType-Return`, `(L-Null)` — a writable `-> &E?` of a struct-enum `E`
    /// names an `E?` SLOT, whose absence is the tag word in its own bytes, so the call hands
    /// back the slot's record — never `nullref` — and its caller reads it through that word
    /// and writes it as `h.e` is written: `pl(h) = E { … }` fills an absent slot and `pl(h) =
    /// null` clears it.  Read through the tag in the callee instead, an absent slot answered no
    /// place and both writes were lost.  Decided from the signature alone, as
    /// [`Self::tagged_slot_form`] is, so a function value of the type sees the same form.
    /// `LOFT_NO_ENUM_SLOT_RETURN=1` reads through the tag in the callee, as before.
    pub(crate) fn enum_slot_form(
        &self,
        returned: &Type,
        returned_ref: bool,
        returned_const: bool,
    ) -> bool {
        returned_ref
            && !returned_const
            && matches!(returned, Type::Optional(_))
            && matches!(returned.base(), Type::Enum(e, true, _)
                if !self.data.def(*e).name.starts_with("__nullable<")
                    && self.data.def(*e).name != "JsonValue")
            && !crate::env_once!(std::env::var_os("LOFT_NO_ENUM_SLOT_RETURN").is_some())
    }

    /// An exit of a function of [`Self::enum_slot_form`]: a slot — an `E?` field or element,
    /// a link or `&E?` parameter holding one, another such call — is handed back as it is.
    /// Any other exit names no slot a `null` could clear: a dense `E` (its tag is never 0,
    /// and `= null` would write 0 into it) or a value that is not a place.  Refused.
    pub(crate) fn enum_slot_exit(&mut self, code: &Value, is_type: &Type) {
        if *is_type == Type::Null || self.is_enum_slot_exit(code, is_type) {
            return;
        }
        let at = self.store_ctx.last().and_then(|c| c.at);
        let at = at.unwrap_or_else(|| *self.lexer.pos());
        let fn_name = self.data.def(self.context).original_name();
        let tau = self.data.display_type_name(is_type.base());
        self.lexer.pos_diagnostic(
            crate::diagnostics::Level::Error,
            &at,
            &format!(
                "'{fn_name}' returns a value that is never null as a writable `&{tau}?` — the \
                 `?` of a writable place return is what the place holds: declare `-> &{tau}` \
                 to write it, or `-> const &{tau}?` to read it"
            ),
        );
    }

    /// Is `code` an `E?` slot, or a branch whose every arm is one or `null`?
    fn is_enum_slot_exit(&self, code: &Value, tp: &Type) -> bool {
        match code.unspan() {
            Value::Null => true,
            // A typed `null` arm names no place; the caller's test asks for it first.
            Value::Call(d, a) if a.is_empty() && self.data.def(*d).name == "OpNullRefSentinel" => {
                true
            }
            Value::If(_, t, e) => self.is_enum_slot_exit(t, tp) && self.is_enum_slot_exit(e, tp),
            Value::Block(b) => b
                .operators
                .last()
                .is_some_and(|l| self.is_enum_slot_exit(l, tp)),
            _ => {
                let opt = Type::Optional(Box::new(tp.base().clone()));
                self.enum_slot_view(code, &opt)
            }
        }
    }

    /// Is `code` a call — by name or through a function value — that hands back an `E?` slot
    /// ([`Self::enum_slot_form`])?
    pub(crate) fn call_returns_enum_slot(&self, code: &Value) -> bool {
        match code.unspan() {
            Value::Call(d, _) => {
                (*d as usize) < self.data.definitions.len()
                    && matches!(self.data.def_type(*d), DefType::Function)
                    && {
                        let def = self.data.def(*d);
                        self.enum_slot_form(def.returned(), def.returned_ref, def.returned_const)
                    }
            }
            Value::CallRef(v, _) => match self.vars.tp(*v).base() {
                Type::Function(_, ret, _, consts) => {
                    self.enum_slot_form(ret, consts.ret_ref(), consts.ret_const())
                }
                _ => false,
            },
            _ => false,
        }
    }

    /// Does the return being converted leave a function of [`Self::enum_slot_form`]?  Its
    /// value is then the slot itself, not read through the tag.
    pub(crate) fn returning_enum_slot(&self) -> bool {
        !self.first_pass
            && self
                .store_ctx
                .last()
                .is_some_and(|c| c.what == "the return value")
            && {
                let def = self.data.def(self.context);
                self.enum_slot_form(def.returned(), def.returned_ref, def.returned_const)
            }
    }

    /// `@C182`, C18 step 5b — a `-> &S?` of a recursive `S` with a `&S` / `&S?` parameter hands
    /// back the parameter's slot cell (`Data::slot_place_return_param`), which names a variable
    /// or a field at run time until C18 step 3 gives a linked variable the field's shape: that
    /// form keeps the cell, and the tagged slot form is for every other `-> &S?`.
    fn hands_back_slot_cell(&self, d_nr: u32, returned: &Type) -> bool {
        if d_nr as usize >= self.data.definitions.len() {
            return false;
        }
        let Some(s) = self.data.out_of_line_def(returned) else {
            return false;
        };
        self.data
            .def(d_nr)
            .attributes
            .iter()
            .any(|a| !a.hidden && self.data.slot_link_def(&a.typedef) == Some(s))
    }

    /// The declared spelling of a tagged slot return: the slot's own type, carrying the
    /// borrow list of the `S?` it replaces.
    pub(crate) fn tagged_slot_spelling(syn: u32, returned: &Type) -> Type {
        Type::Enum(syn, true, Deps::none()).with_deps_of(returned)
    }

    /// Between the passes, every declaration has been seen: give each writable `-> &S?` of
    /// [`Self::tagged_slot_form`] its slot spelling, so a caller pass 2 lowers before the
    /// function itself already reads the form its signature decides.
    pub(crate) fn declare_tagged_place_returns(&mut self) {
        for d in 0..self.data.definitions.len() {
            let def = &self.data.definitions[d];
            if !matches!(def.def_type, DefType::Function) {
                continue;
            }
            if let Some(syn) =
                self.tagged_slot_form(&def.returned, def.returned_ref, def.returned_const)
                && !self.hands_back_slot_cell(d as u32, &def.returned)
            {
                let tp = Self::tagged_slot_spelling(syn, &def.returned);
                self.data.definitions[d].returned = tp;
                // The first pass, before the slot form, saw an out-of-line exit and took the
                // step to the child; the slot form hands back the place itself (C18 step 5b).
                self.data.definitions[d].returned_ref_ool = false;
            }
        }
    }

    /// A function's return as a function VALUE's type spells it: a tagged slot return
    /// ([`Self::tagged_slot_form`]) is `S?` again.  The slot spelling is decided between the
    /// passes, so a variable typed in the first pass (`g = pin`) holds `fn(P) -> &S?` — and
    /// so does every type a program writes; the call through it decides the form from that
    /// type ([`Self::fnref_slot_return`]), as a call by name does from its signature.
    pub(crate) fn fn_value_return(&self, d_nr: u32) -> Type {
        let ret = self.user_spelling(d_nr, self.data.def(d_nr).returned().clone());
        // A value body answers a copy, so the value's type names no parameter it borrows.
        if self.answers_its_buffer(d_nr) {
            return self.published_ret_type(d_nr, ret);
        }
        ret
    }

    /// `ret`, `d_nr`'s return, with a tagged slot spelling read back as the `S?` it stands for.
    pub(crate) fn user_spelling(&self, d_nr: u32, ret: Type) -> Type {
        if !self.data.def(d_nr).returned_ref {
            return ret;
        }
        let Type::Enum(syn, true, _) = ret.base() else {
            return ret;
        };
        if !self.data.def(*syn).name.starts_with("__nullable<") {
            return ret;
        }
        match self.nullable_payload_struct(*syn) {
            Some(s) => {
                Type::Optional(Box::new(Type::Reference(s, Deps::none()))).with_deps_of(&ret)
            }
            None => ret,
        }
    }

    /// `@C182` — the result of a call through a function VALUE of a `-> &S?` type: the slot,
    /// when [`Self::tagged_slot_form`] gives every function of that type its slot form.
    ///
    /// A type whose parameters include a `&S` / `&S?` of the returned recursive `S` hands back
    /// that parameter's slot cell, as [`Self::hands_back_slot_cell`] decides for a definition.
    pub(crate) fn fnref_slot_return(
        &self,
        ret: Type,
        consts: crate::data::ConstParams,
        params: &[Type],
    ) -> Type {
        if self.first_pass {
            return ret;
        }
        let cell = self
            .data
            .out_of_line_def(&ret)
            .is_some_and(|s| params.iter().any(|p| self.data.slot_link_def(p) == Some(s)));
        match self.tagged_slot_form(&ret, consts.ret_ref(), consts.ret_const()) {
            Some(syn) if !cell => Self::tagged_slot_spelling(syn, &ret),
            _ => ret,
        }
    }

    /// A definition's own `-> …`: [`Self::parse_return_type`], with a tagged slot return
    /// given its slot spelling in the second pass.  A function TYPE (`fn(H) -> &I?`) keeps
    /// the spelling it is written with ([`Self::fnref_slot_return`]).
    pub(crate) fn parse_def_return_type(&mut self, on_d: u32) -> (Type, bool, bool, bool) {
        let (tp, returned_ref, returned_const, not_null) = self.parse_return_type(on_d);
        let tp = match self.tagged_slot_form(&tp, returned_ref, returned_const) {
            Some(syn) if !self.first_pass && !self.hands_back_slot_cell(on_d, &tp) => {
                Self::tagged_slot_spelling(syn, &tp)
            }
            _ => tp,
        };
        (tp, returned_ref, returned_const, not_null)
    }
}
