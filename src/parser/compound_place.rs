// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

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
//! `LOFT_NO_VP_COMPOUND_PLACE=1` rebinds the name again (the first bisect step).

use crate::data::{Type, Value};
use crate::database::Parts;
use crate::parser::Parser;

impl Parser {
    /// Is `p ⊕= …` on variable `nr`, whose composed answer has type `composed`, a write into
    /// the place `nr` stands for?  A record answer, through a shared binder.
    ///
    /// Not an enum PARAMETER: its argument may be a local typed as one variant (`s = Box { … }`),
    /// and an answer of another variant written into it left the caller's `s` a `Dot` its type
    /// calls a `Box` (`&Shape` refuses that argument).  Until that crossing is ruled (VP-Q1 in
    /// value-or-place.md), such a parameter is rebound as before.  A loop variable or capture of
    /// an enum is typed as the enum, and takes the write.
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
            Type::Enum(_, true, _) => matches!(binder, Some("linkparam" | "loopvar" | "capture")),
            _ => false,
        };
        shared && !crate::env_once!(std::env::var_os("LOFT_NO_VP_COMPOUND_PLACE").is_some())
    }

    /// The write of `answer`, the operator's composed record, into the place `nr` names:
    /// key fields kept, and no step when `nr` is absent.
    pub(crate) fn compound_into_place(&mut self, nr: u16, answer: Value) -> Value {
        let place_tp = self.vars.tp(nr).clone();
        let rec_tp = place_tp.peel_link().clone();
        let write = self.copy_keeping_keys(&Value::Var(nr), answer, &rec_tp);
        if matches!(place_tp, Type::Optional(_)) {
            let mut present = Value::Var(nr);
            self.convert(&mut present, &place_tp, &Type::Boolean);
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
}
