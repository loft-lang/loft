// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! `@C183`, C18 step 3 (@PLN236, `@FR-B-OutOfLine`, `@FR-B-Ref-Uniform`) — a LINKED local of a type on a
//! size cycle lives in a head node.
//!
//! A link to a list or tree node names a FIELD everywhere but at a local: a child field and a
//! holder's `τ?` field are child slots (`Data::field_is_out_of_line`), a local is a frame slot.
//! A link that started at a local and then stepped (`cur = &head; cur = &cur.next`) would have
//! to change its kind along the way, which no compile-time kind can do.  So the local takes the
//! field's shape instead: the compiler stores it as field `f` of a record of its own, the head
//! node a programmer writes by hand, and every use of the name is that field's use.  Every place
//! a link can name is then a field, decided per local at compile time, with nothing told apart
//! at run time.
//!
//! Which locals: one whose link is taken (`cur = &head`) or that is handed to a `&` parameter,
//! seen on pass 1 (`head_marks`), whose type is `τ?` or `τ` for a struct `τ` on a size cycle, or
//! for a struct-enum `τ` on one whose link is also re-pointed into a field (`c = &x; while c is
//! Neg { c = &c.e }`; a link that never steps names one kind of place where it is).  A
//! local keeps its frame slot where the head node would show: a parameter (its caller decides
//! its place), a local that is itself a link, one a link ALSO binds to something other than a
//! field, one copied whole (`x = head` copies, `x = h.f` views) and one a closure captures.

use crate::data::{Data, DefType, Deps, Type, Value, v_set};
use crate::diagnostics::{Level, diagnostic_format};
use crate::parser::Parser;

/// `LOFT_NO_HEAD_CELL=1` leaves every linked local in its frame slot.
pub(crate) fn head_cells_enabled() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_HEAD_CELL").is_some())
}

/// The type a linked local of type `tp` lives in a head node of, when it needs one: `τ?` or
/// `τ` for a struct or a struct-enum `τ` the program declares that lies on a size cycle — the
/// types whose fields of their own type are held out of line (`(B-OutOfLine)`).  A struct-enum
/// local needs one only where its link also steps into a field (`Parser::mint_head_cells`).
fn head_target(data: &Data, tp: &Type) -> Option<u32> {
    let (inner, _) = tp.peel_optional();
    let t = match inner.base() {
        Type::Reference(t, _) if data.def_type(*t) == DefType::Struct => *t,
        Type::Enum(t, true, _) if data.def_type(*t) == DefType::Enum => *t,
        // A stub its declaration below has adopted since pass 1 typed the local (`(F-Order)`).
        Type::Unknown(t)
            if *t != 0 && matches!(data.def_type(*t), DefType::Struct | DefType::Enum) =>
        {
            *t
        }
        _ => return None,
    };
    (!data.def(t).name().starts_with("__") && data.on_size_cycle(t)).then_some(t)
}

/// The type of a head node's field for `τ`: the record, or the struct-enum whose variants a
/// child slot holds, as a declared `τ?` field of a holder is typed.
fn head_field_type(data: &Data, t: u32) -> Type {
    if data.def_type(t) == DefType::Enum {
        Type::Enum(t, true, Deps::none())
    } else {
        Type::Reference(t, Deps::none())
    }
}

impl Parser {
    /// Will local `v`, once linked, live in a head node — a local (not a parameter) of a type
    /// on a size cycle?  Asked on pass 1 where the link is seen, and by the slot-link facts, so
    /// the two agree on every local.
    pub(crate) fn head_candidate(&self, v: u16) -> bool {
        head_cells_enabled()
            && self.context != u32::MAX
            && self.vars.exists(v)
            && !self.vars.is_argument(v)
            && (self.vars.head_cell(v) != u32::MAX
                || head_target(&self.data, self.vars.tp(v)).is_some()
                // `(F-Order)` — a type declared below is judged by `mint_head_cells`.
                || (self.first_pass
                    && (self.names_undeclared_type(self.vars.tp(v))
                        || matches!(self.vars.tp(v).base(), Type::Unknown(0)))))
    }

    /// Is `tp` a head node's struct-enum slot, `E?` held as a child — whose read already names
    /// the variant record, as a holder's `E?` field read does?
    pub(crate) fn struct_enum_child_slot(&self, tp: &Type) -> bool {
        tp.is_optional()
            && matches!(tp.base(), Type::Enum(e, true, _)
                if self.data.def_type(*e) == DefType::Enum
                    && self.nullable_payload_struct(*e).is_none())
    }

    /// Pass 1 — record that `v` is linked: a `&` bind or a `&` argument names it.
    pub(crate) fn note_linked_local(&mut self, v: u16) {
        if self.first_pass && self.head_candidate(v) {
            self.head_marks.push((self.context, v));
        }
    }

    /// Pass 1 — record that `v` is handed to a `&` parameter (`@C183`): marked as linked, and
    /// kept apart, since the callee may re-point and write the place it is handed.
    pub(crate) fn note_handed_local(&mut self, v: u16) {
        if self.first_pass && self.head_candidate(v) {
            self.head_marks.push((self.context, v));
            self.head_handed.push((self.context, v));
        }
    }

    /// Pass 1 — a call through a function value converts its arguments on pass 2 only, so a
    /// local it hands to a `&` parameter is marked here, as `convert` marks one handed by name.
    pub(crate) fn note_fn_value_hand_ons(&mut self, params: &[Type], args: &[Value]) {
        for (expected, arg) in params.iter().zip(args) {
            if matches!(expected.base(), Type::RefVar(_))
                && let Value::Var(v) = arg.unspan()
            {
                self.note_handed_local(*v);
                // `@FR-N-Guard` — pass 1's record of what a loop body writes.
                self.end_proofs_of(*v);
            }
        }
    }

    /// Pass 1 — a closure built here captures the locals its record names: a capture reads
    /// the record the local held at capture time, which a head node would change, so such a
    /// local keeps its frame slot (`head_copied`).
    pub(crate) fn note_captured_head_candidates(&mut self, closure_rec: u32) {
        for a in 0..self.data.attributes(closure_rec) {
            let v = self.vars.var(crate::variables::VarName::written(
                &self.data.attr_name(closure_rec, a),
            ));
            if v != u16::MAX && self.head_candidate(v) {
                self.head_copied.push((self.context, v));
            }
        }
    }

    /// Pass 2 — `link = &src` where `src` is a local of a type on a size cycle that keeps its
    /// frame slot (copied, captured, itself a link) while `link` also names a field: one link
    /// would name two kinds of place, and a re-point from the local to the field would have to
    /// change kind at run time (`@FR-B-Ref-Repoint`, as for a text link's kind).  Refused.
    pub(crate) fn refuse_mixed_head_link(&mut self, link: u16, src: u16) {
        if self.context == u32::MAX
            || self.vars.is_argument(src)
            || self.vars.head_cell(src) != u32::MAX
            || head_target(&self.data, self.vars.tp(src)).is_none()
            || self.head_link_refused(link)
        {
            return;
        }
        let facts = self
            .slot_links
            .get(self.context, self.vars.name(link))
            .unwrap_or_default();
        if !(facts.field && facts.other) {
            return;
        }
        self.head_refused.push((self.context, link));
        let (l, s) = (
            self.vars.name(link).to_string(),
            self.vars.name(src).to_string(),
        );
        diagnostic!(
            self.lexer,
            Level::Error,
            "'{l}' links the variable '{s}' here and a field at another `&` bind, and '{s}' \
             cannot be held as a field because it is copied whole or captured — keep the list \
             in a record's field (`h = Head {{ first: {s} }}; {l} = &h.first`), or link only fields"
        );
    }

    /// Whether `link` was refused by [`Self::refuse_mixed_head_link`].
    pub(crate) fn head_link_refused(&self, link: u16) -> bool {
        self.head_refused.contains(&(self.context, link))
    }

    /// End of pass 1, before its layout — give every linked local that needs one a head node:
    /// the struct `__head<τ> { f: τ? }`, one per `τ`, which the layout then treats as any
    /// struct the program declares (its `f` is a child slot, `Data::field_is_out_of_line`).
    pub(crate) fn mint_head_cells(&mut self) {
        // A link that also names something other than a field (a variable, a place return of a
        // `&` parameter) keeps every local it names in its frame slot: one link, one shape.
        self.settle_unresolved_binds();
        let links = std::mem::take(&mut self.head_links);
        let vetoed: Vec<(u32, u16)> = links
            .iter()
            .filter(|(f, link, _)| self.slot_links.get(*f, link).is_some_and(|x| x.other))
            .map(|(f, _, v)| (*f, *v))
            .collect();
        // A local that is itself a `&` link names another place: it never gets a head node.
        let is_link = |p: &Self, f: u32, v: u16| {
            let name = p.data.definitions[f as usize].variables.name(v);
            p.slot_links
                .get(f, name)
                .is_some_and(|x| x.field || x.other)
                || links.iter().any(|(lf, link, _)| *lf == f && link == name)
        };
        for (f, v) in std::mem::take(&mut self.head_marks) {
            // Copied whole or captured, a local shows its shape (a field bind views where a
            // variable bind copies; a capture reads the capture-time record): it keeps its slot.
            if vetoed.contains(&(f, v)) || is_link(self, f, v) || self.head_copied.contains(&(f, v))
            {
                continue;
            }
            let vars = &self.data.definitions[f as usize].variables;
            if !vars.exists(v) || vars.is_argument(v) || vars.head_cell(v) != u32::MAX {
                continue;
            }
            // `(F-Order)` — a local pass 1 could not type takes the type of the item below.
            let tp = self.late_local_type(f, v);
            let Some(t) = head_target(&self.data, &tp) else {
                continue;
            };
            // A local moves only where its place must be a field: a link that names it is
            // re-pointed into a field too, or (a struct) it is handed to a `&` parameter, whose
            // callee may re-point and write it.  The link then reads `τ?`, where a frame-slot
            // link reads `τ`, so a link that never steps keeps the frame slot and the type of
            // the local it names (`@FR-B-Ref-Intro`): the head node is not seen in a type.
            let stepped = links.iter().any(|(lf, link, lv)| {
                *lf == f && *lv == v && self.slot_links.get(f, link).is_some_and(|x| x.field)
            });
            let handed =
                self.data.def_type(t) != DefType::Enum && self.head_handed.contains(&(f, v));
            if !stepped && !handed {
                continue;
            }
            let dense = !matches!(tp, Type::Optional(_));
            let name = format!("__head<{}>", self.data.def(t).name());
            let mut cell = self.data.def_nr(&name);
            if cell == u32::MAX {
                let pos = *self.data.def(t).position();
                cell = self.data.add_def(&name, &pos, DefType::Struct);
                let field = Type::Optional(Box::new(head_field_type(&self.data, t)));
                let a = self.data.add_attribute(&mut self.lexer, cell, "f", field);
                self.data.set_attr_nullable(cell, a, true);
            }
            self.data.definitions[f as usize]
                .variables
                .set_head_cell(v, cell, dense);
        }
        self.head_copied.clear();
        self.head_handed.clear();
        self.late_local_sources.clear();
        for (f, link, v) in links {
            let field = self.data.definitions[f as usize].variables.head_cell(v) != u32::MAX;
            if let Some(facts) = self.slot_links.get_mut(f, &link) {
                if field {
                    facts.field = true;
                } else {
                    facts.other = true;
                }
            }
        }
    }

    /// Pass 2 — a use of head-node local `v` is the use of its field `f`, typed as the local
    /// was; the field read is what every later step (a write, a `&`, an argument) converts.
    pub(crate) fn head_cell_read(&mut self, code: &mut Value, v: u16) -> Type {
        let cell = self.vars.head_cell(v);
        let cell_tp = Type::Reference(cell, Deps::none());
        if !self.vars.tp(v).is_equal(&cell_tp) {
            self.vars.set_type(v, cell_tp);
        }
        self.vars.defined(v);
        let mut t = self
            .data
            .stored_ref_read(self.data.attr_type(cell, 0))
            .depending(v);
        *code = self.get_field(cell, 0, Value::Var(v));
        // A local that is PRESENT here — declared dense, or a `τ?` a guard proved non-null
        // (`@FR-N-Guard`) — reads as the record its field holds, typed `τ`, as a local in its
        // frame slot reads: the field is `τ?` only so one head-node struct serves every
        // spelling.  Read as the slot, a dense or narrowed local picked the `&τ?` overload of a
        // method (`@FR-F-Recv`) and its fields read `τ?`.  A whole write and a `&τ?` hand-on
        // name the slot again (`Self::head_cell_unnarrow`).
        // `LOFT_HEAD_CELL_READS_SLOT=1` reads the slot everywhere.
        if !self.first_pass
            && (self.vars.head_dense(v) || self.narrowed_non_null.contains(&v))
            && !crate::env_once!(std::env::var_os("LOFT_HEAD_CELL_READS_SLOT").is_some())
            && let Type::Enum(syn, true, _) = t.base()
            && let Some(struct_d) = self.nullable_payload_struct(*syn)
        {
            let some_d = self.data.variant_of(*syn, "Some");
            if some_d != u32::MAX {
                let payload_pos = u32::from(
                    self.database
                        .position(self.data.def(some_d).known_type(), "payload"),
                );
                let dense = Type::Reference(struct_d, Deps::none()).depending(v);
                let slot = code.clone();
                // The present arm of the slot's pick (`Parser::nullable_pick`): the inline
                // payload, or the child record it names where it has a home of its own.
                let kt = i32::from(self.data.def(struct_d).known_type());
                let mut payload = self.cl(
                    "OpGetField",
                    &[slot.clone(), Value::Int(payload_pos as i32), Value::Int(kt)],
                );
                if self.data.payload_has_home(struct_d) {
                    payload = self.cl("OpRefFromChildRec", &[payload]);
                }
                self.head_cell_narrowed.retain(|(n, ..)| *n != v);
                self.head_cell_narrowed.push((v, payload.clone(), slot, t));
                *code = payload;
                t = dense;
            }
        }
        // A struct-enum's slot is a child slot: its read already names the variant record, as
        // a `τ?` field read of a holder does, so a present local is that read, typed `τ`.
        if !self.first_pass
            && (self.vars.head_dense(v) || self.narrowed_non_null.contains(&v))
            && !crate::env_once!(std::env::var_os("LOFT_HEAD_CELL_READS_SLOT").is_some())
            && self.struct_enum_child_slot(&t)
            && let Type::Enum(e, true, _) = t.base()
        {
            let dense = Type::Enum(*e, true, Deps::none()).depending(v);
            let slot = code.clone();
            self.head_cell_narrowed.retain(|(n, ..)| *n != v);
            self.head_cell_narrowed.push((v, slot.clone(), slot, t));
            t = dense;
        }
        // The same for a slot that is a LINK WORD (`@C182`, `Data::element_is_link_word`): its
        // read already names the record (`OpRefFromChildRec`, as a `τ?` field read does), so a
        // present local is that read, typed `τ`.
        if !self.first_pass
            && (self.vars.head_dense(v) || self.narrowed_non_null.contains(&v))
            && !crate::env_once!(std::env::var_os("LOFT_HEAD_CELL_READS_SLOT").is_some())
            && t.is_optional()
            && let Type::Reference(struct_d, deps) = t.base()
            && !deps.is_pointer_marker()
            && self.data.element_is_link_word(*struct_d)
        {
            let dense = Type::Reference(*struct_d, Deps::none()).depending(v);
            let slot = code.clone();
            let payload = slot.clone();
            self.head_cell_narrowed.retain(|(n, ..)| *n != v);
            self.head_cell_narrowed.push((v, payload.clone(), slot, t));
            *code = payload;
            t = dense;
        }
        self.head_cell_last = Some((v, code.clone()));
        t
    }

    /// The head-node local whose field `f` the slot read `slot` is (`OpGetField(v, 0, _)`,
    /// read as a child record or not) — what a null test of the local tests.
    pub(crate) fn head_cell_slot_var(&self, slot: &Value) -> Option<u16> {
        let mut s = slot.unspan();
        if let Value::Call(d, a) = s
            && self.data.def(*d).name() == "OpRefFromChildRec"
        {
            s = a.first()?.unspan();
        }
        let Value::Call(d, a) = s else {
            return None;
        };
        if self.data.def(*d).name() != "OpGetField"
            || !matches!(a.get(1).map(Value::unspan), Some(Value::Int(0)))
            || crate::env_once!(std::env::var_os("LOFT_HEAD_CELL_READS_SLOT").is_some())
        {
            return None;
        }
        let Some(Value::Var(v)) = a.first().map(Value::unspan) else {
            return None;
        };
        (self.vars.exists(*v) && self.vars.head_cell(*v) != u32::MAX).then_some(*v)
    }

    /// A present head-node local's read (`Self::head_cell_read`) as the SLOT it reads from:
    /// a whole write and a `&τ?` hand-on name the field, which can hold absence, not the
    /// record in it.  Answers the local when `code` was that read.
    pub(crate) fn head_cell_unnarrow(&mut self, code: &mut Value, tp: &mut Type) -> Option<u16> {
        let (v, _, slot, slot_tp) = self
            .head_cell_narrowed
            .iter()
            .find(|(_, payload, ..)| payload == code.unspan())?
            .clone();
        *code = slot;
        *tp = slot_tp;
        self.head_cell_last = Some((v, code.clone()));
        Some(v)
    }

    /// The head-node local whose field read `code` is, as `parse_var` gave it.
    pub(crate) fn head_cell_of(&self, code: &Value) -> Option<u16> {
        self.head_cell_last
            .as_ref()
            .filter(|(_, read)| read == code)
            .map(|(v, _)| *v)
    }

    /// The entry preamble's part — every head-node local of the body gets its record at entry,
    /// its field absent, so a bind anywhere in the body is a write of that field.
    pub(crate) fn head_cell_preamble(&mut self, ls: &mut Vec<Value>) {
        self.head_cell_narrowed.clear();
        for v in 0..self.vars.count() {
            let cell = self.vars.head_cell(v);
            if cell == u32::MAX {
                continue;
            }
            let kt = i32::from(self.data.def(cell).known_type());
            ls.insert(0, self.cl("OpDatabase", &[Value::Var(v), Value::Int(kt)]));
            ls.insert(0, v_set(v, Value::Null));
        }
    }
}
