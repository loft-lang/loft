// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @F21 — References `&T`: a compound write through a name that stands for a place

//! The compound write into a shared place (`@FR-Op-Compound`, @PLN236 VP-R2/VP-R3).
//!
//! `p ⊕= q` with the program's `operator` on a name bound SHARED — a record parameter that
//! is not a `&` link, a loop variable, a pattern capture — writes the operator's answer into
//! the place the name stands for, as an append writes a vector parameter's elements.  The
//! name is never rebound: rebinding cut it from the caller's record, so the write was lost
//! (`e05`, `b11`), and the record the rebind displaced or minted was freed twice or never.
//! Two clauses come with it:
//!
//! - the place keeps its key fields (`(Col-Assign)`, ruling KK): the answer is a whole record
//!   and the place may be an element of a keyed collection the callee cannot see, so its key
//!   fields are written into the answer before the copy;
//! - through an absent name it is no step (`(H-WriteNull)`): the operator is not called and
//!   the name stays absent.
//!
//! A struct-enum parameter written so takes no place typed as one of its variants: the answer
//! may be another variant (ruling QR on VP-Q1, as `&Shape` refuses that argument).
//!
//! `LOFT_NO_VP_COMPOUND_PLACE=1` rebinds the name again (the first bisect step).

use crate::data::{Type, Value};
use crate::database::Parts;
use crate::diagnostics::diagnostic_format;
use crate::parser::Parser;

impl Parser {
    /// Is `p ⊕= …` on variable `nr`, whose composed answer has type `composed`, a write into
    /// the place `nr` stands for?  A record answer, through a shared binder.
    ///
    /// A struct-enum parameter takes the write too: a place typed as one variant is not handed
    /// to it (`refuse_variant_for_compound_param`), so the answer's variant always fits.
    pub(crate) fn compound_writes_place(&self, nr: u16, composed: &Type) -> bool {
        if !matches!(
            composed.base(),
            Type::Reference(..) | Type::Enum(_, true, _)
        ) {
            return false;
        }
        let binder = self.vp_binder(nr);
        // (A `&` parameter writes its place already; it comes here for the key fields, since
        // its link may name a keyed element as well.)
        let shared = match composed.base() {
            Type::Reference(..) => {
                matches!(binder, Some("param" | "linkparam" | "loopvar" | "capture"))
            }
            Type::Enum(_, true, _) => {
                matches!(binder, Some("param" | "linkparam" | "loopvar" | "capture"))
            }
            _ => false,
        };
        shared && !crate::env_once!(std::env::var_os("LOFT_NO_VP_COMPOUND_PLACE").is_some())
    }

    /// The write of `answer`, the operator's composed record, into the place `nr` names:
    /// key fields kept, and no step when `nr` is absent.
    pub(crate) fn compound_into_place(&mut self, nr: u16, answer: Value) -> Value {
        // The write reaches the caller's record: a use of the name, not a dead store
        // (`never-read` read it as the target only).
        self.var_usages(nr, true);
        let place_tp = self.vars.tp(nr).clone();
        let rec_tp = place_tp.peel_link().clone();
        let write = self.copy_keeping_keys(&Value::Var(nr), answer, &rec_tp);
        if matches!(place_tp, Type::Optional(_)) {
            let mut present = Value::Var(nr);
            self.convert_admitting(&mut present, &place_tp, &Type::Boolean);
            return crate::data::v_if(present, write, Value::Null);
        }
        write
    }

    /// A compound write's copy of `answer` into the record `place` of type `rec_tp`, the
    /// place's key fields kept (`(Col-Assign)`, ruling KK): a record whose type a collection
    /// keys on may be an element of one, under the key it holds, so its key fields are written
    /// into the answer before the copy.  A type with no key fields is copied whole.
    pub(crate) fn copy_keeping_keys(
        &mut self,
        place: &Value,
        answer: Value,
        rec_tp: &Type,
    ) -> Value {
        let d_nr = self.data.type_def_nr(rec_tp);
        // The key fields: stored fields of the record's layout the type marks read only.  A
        // type's attributes also hold its `operator` members, which are no fields.
        let known = self.data.def(d_nr).known_type();
        let stored: Vec<String> = match self.database.types.get(known as usize).map(|t| &t.parts) {
            Some(Parts::Struct(fields) | Parts::EnumValue(_, fields)) => {
                fields.iter().map(|f| f.name.clone()).collect()
            }
            _ => Vec::new(),
        };
        let keys: Vec<usize> = (0..self.data.def(d_nr).attributes().len())
            .filter(|f| {
                let a = &self.data.def(d_nr).attributes()[*f];
                !a.mutable && stored.contains(&a.name)
            })
            .collect();
        if keys.is_empty() || self.first_pass {
            return self.copy_ref(place, &answer, rec_tp);
        }
        let tmp = self.create_unique("__vp_ans", &rec_tp.without_deps());
        self.vars.defined(tmp);
        let mut ls = vec![crate::data::v_set(tmp, answer)];
        for f in keys {
            let kept = self.get_field(d_nr, f, place.clone());
            if let Value::Call(g, args) = self.get_field(d_nr, f, Value::Var(tmp)) {
                let name = self.data.def(g).name().to_string();
                ls.push(self.call_to_set_op(&name, &args, kept, "="));
            }
        }
        ls.push(self.copy_ref(place, &Value::Var(tmp), rec_tp));
        Value::Insert(ls)
    }

    /// First pass: `v ⊕= …` on a declared parameter `v` of the function being parsed is noted,
    /// for the calls `refuse_variant_for_compound_param` checks.
    pub(crate) fn note_compound_param(&mut self, v: u16, op: &str) {
        if self.vp_binder(v) != Some("param") {
            return;
        }
        let at = self
            .data
            .def(self.context)
            .attributes()
            .iter()
            .position(|a| !a.hidden && self.vars.var(a.var_name()) == v);
        if let Some(at) = at {
            self.data
                .compound_place_params
                .entry((self.context, at))
                .or_insert_with(|| op.to_string());
        }
    }

    /// `@FR-Op-Compound` (ruling QR on VP-Q1): a place typed as one variant (`s = Box { … }`)
    /// handed to a struct-enum parameter the callee writes with `⊕=` is refused — the answer
    /// may be another variant, which the place's type does not allow; `&Shape` refuses the same
    /// argument.  A fresh value (a literal, a call's answer) is no place and is handed on.
    pub(crate) fn refuse_variant_for_compound_param(
        &mut self,
        callee: u32,
        param: usize,
        arg: &Value,
        arg_tp: &Type,
        param_tp: &Type,
        pos: &crate::lexer::Position,
    ) {
        if self.first_pass
            || crate::env_once!(std::env::var_os("LOFT_NO_VP_COMPOUND_PLACE").is_some())
        {
            return;
        }
        let Type::Enum(e_nr, true, _) = param_tp.base() else {
            return;
        };
        let Type::Reference(v_nr, _) = arg_tp.base() else {
            return;
        };
        if self.data.def_type(*v_nr) != crate::data::DefType::EnumValue
            || self.data.def(*v_nr).parent != *e_nr
        {
            return;
        }
        let op = match crate::scopes::placed_fact(&self.data, callee, crate::scopes::FACT_COMPOUND)
        {
            // @PLN249 B10 — a callee placed from its header: `<attribute>:<operator>` entries.
            Some(fact) => fact.and_then(|f| {
                f.split(' ').find_map(|e| {
                    let (at, op) = e.split_once(':')?;
                    (at.parse::<usize>().ok()? == param).then(|| op.to_string())
                })
            }),
            None => self
                .data
                .compound_place_params
                .get(&(callee, param))
                .cloned(),
        };
        let Some(op) = op else {
            return;
        };
        let place = match arg.unspan() {
            Value::Var(_) => true,
            Value::Call(d, _) => self.data.def(*d).name.starts_with("Op"),
            _ => false,
        };
        if !place {
            return;
        }
        let want = param_tp.base().source_name(&self.data);
        let have = arg_tp.base().source_name(&self.data);
        let original = self.data.def(callee).original_name();
        let fname = crate::data::Data::form_of_key(&original).to_string();
        let pname = self.data.def(callee).attributes()[param].name.clone();
        crate::diagnostic_at!(
            self.lexer,
            pos,
            crate::diagnostics::Level::Error,
            "expected {want}, got {have} on argument {} of call to {fname}: `{fname}` writes \
             `{pname}` with `{op}`, whose answer may be another {want}; declare the place as \
             the enum (`x: {want} = …`)",
            param + 1
        );
    }
}
