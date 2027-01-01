// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! Field sub-patterns and multi-pattern bindings, a match pattern for one arm, scalar and cursor
//! matches, and sub-rule (grammar) patterns with their well-formedness checks.
//! A part of the match subject split out of `control.rs`; the others are listed there (`@F29`).

use super::match_arms::{SepSpec, SliceSubject, SubruleGroup, match_arm_types_unify};
use super::match_cover::Cover;
use super::{
    DefType, Level, LexItem, Parser, Type, Value, diagnostic_format, v_block, v_if, v_loop, v_set,
};
use crate::data::Deps;
use crate::data::IntegerSpec;
use std::collections::HashSet;

/// How a sub-pattern over a plain struct is written.
enum StructPattern {
    /// `( … )`
    Group,
    /// `S { … } | S { … }`, or `x: S`
    Alternation,
    /// `S`, `S { … }` — or the name of something else
    Named(String),
}

impl Parser {
    /// One field capture of a struct-enum pattern: a fresh `mv_<field>` slot bound to the
    /// field's value, named `field_name` for the arm body (the old binding goes to
    /// `name_aliases` for the arm's end to restore), with the free and borrow marks a
    /// field view needs.  Returns the slot, `u16::MAX` when none could be made.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn bind_match_field_capture(
        &mut self,
        variant_def_nr: u32,
        attr_idx: usize,
        field_name: &str,
        field_type: &Type,
        subject_val: &Value,
        arm_stmts: &mut Vec<Value>,
        name_aliases: &mut Vec<(String, Option<u16>)>,
    ) -> u16 {
        let field_read = self.get_field(variant_def_nr, attr_idx, subject_val.clone());
        self.note_pattern_name(field_name);
        let v_nr = self.create_unique(&format!("mv_{field_name}"), field_type);
        // The binding's VALUE reads through a nullable slot's tag; the
        // ORIGIN recorded below stays the slot's own read, since a write
        // resolved back to the field (`resolved_group_write`) is spelled
        // against the field.
        let bound = self.pattern_field_value(variant_def_nr, attr_idx, subject_val.clone());
        if v_nr != u16::MAX {
            self.vars.defined(v_nr);
            self.vars.pattern_captures.insert(v_nr);
            // loft#1160 — remember which field this binding projects, so a
            // write spelled through it can take the field path and reach the
            // linked group the field belongs to.
            self.vars.mv_field_origin.insert(
                v_nr,
                (
                    field_read.clone(),
                    Type::Reference(variant_def_nr, Deps::none()),
                ),
            );
            arm_stmts.push(v_set(v_nr, bound));
            let old = self.name_capture(field_name, v_nr);
            name_aliases.push((field_name.to_string(), old));
            // A heap match-arm binding is a borrowed DbRef view into the subject's store,
            // not an owned allocation: freeing it at function exit would drop a store the
            // binding does not own, or read uninitialised slot bytes when the arm was not
            // taken. Mark heap bindings `skip_free` so scope cleanup leaves them alone.
            //
            // A `text` payload binding (`_mv_<f> = OpGetText(subj, off)`) is an owned copy
            // default-initialised to `""` at block entry, so normal scope cleanup frees the
            // copy when taken and no-ops (`OpFreeText("")`) when not taken.
            if matches!(field_type.base(), Type::Text(_)) {
                self.record_text_payload_view(v_nr, &field_read);
            } else {
                self.vars.set_skip_free(v_nr);
            }
            // #429: the binding is a BORROWED VIEW of the
            // subject, so its TYPE must record that borrow —
            // otherwise a value derived from it and returned
            // (`CMap { entries } => { r = entries[..]; return r }`)
            // breaks the borrow chain at the binding: `ref_return`
            // walks `r` → `entries` → <this binding> and stops (the
            // binding has empty deps), never reaching the subject
            // parameter, so the fn is mis-classified OWNED and the
            // caller whole-store-frees the subject's record (#429
            // interp-vs-native divergence).  Give a HEAP
            // (DbRef-carrying) binding a frame dep on the subject's
            // source var so the chain reaches the parameter — exactly
            // the `["src"]` dep a `b = subj.field` bind already
            // carries.  Scalars hold no DbRef, so they need no borrow
            // dep (the `_mv_value` integer binding stays dep-free).
            // A nullable payload (`S?`, `vector<T>?`) borrows the same store
            // as its dense twin (`@FR-N-Shape`), so the shape is asked of the
            // base type, as `mark_slice_element_view` asks it.
            if matches!(
                field_type.base(),
                Type::Reference(_, _) | Type::Vector(_, _) | Type::Enum(_, true, _)
            ) && let Some(src) = self.match_borrow_source(subject_val)
            {
                if crate::env_once!(std::env::var_os("LOFT_MV_DEP_TRACE").is_some()) {
                    eprintln!(
                        "[mv-dep] fn={} pass{} binding={}({}) src={}({})",
                        self.data.def(self.context).name(),
                        u8::from(!self.first_pass) + 1,
                        self.vars.name(v_nr),
                        v_nr,
                        self.vars.name(src),
                        src,
                    );
                }
                let bound_tp = Self::element_view_of(&self.vars.tp(v_nr).clone(), src);
                self.vars.set_type(v_nr, bound_tp);
            }
        }
        v_nr
    }

    /// Does a listed pattern's field of type `field_type` fit the shared slot `shared_ty`
    /// another pattern made for `field_name`?  Reports the mismatch when not (`@FR-P-Alt-Same`).
    pub(super) fn shared_slot_accepts(
        &mut self,
        field_name: &str,
        field_type: &Type,
        shared_ty: &Type,
    ) -> bool {
        // `@FR-L-Null-Which` — a local holds a `S?` field as the pointer, so
        // compare the bound spellings: a declared `S?` can reach here as
        // its tagged slot type (`__nullable<S>`) and was refused against
        // the first pattern's `S?`, naming the synthetic.
        let bound_ty = |tp: &Type| {
            self.tagged_pointer_type(tp)
                .map_or_else(|| tp.clone(), |(_, p)| p)
        };
        // A slot a partial name made `τ?` (`@FR-P-Alt-Diff`, the caller) is
        // still `τ` to the patterns that bind it — pass 2 sees pass 1's
        // widening — so either spelling of the slot may match the field.
        let widened_from = match shared_ty {
            Type::Optional(inner) => Some(inner.as_ref()),
            _ => None,
        };
        let fits = |slot: &Type| match_arm_types_unify(&bound_ty(slot), &bound_ty(field_type));
        let slot_ty = widened_from
            .filter(|inner| !fits(shared_ty) && fits(inner))
            .unwrap_or(shared_ty);
        let ok = fits(slot_ty);
        if !ok && !self.first_pass {
            diagnostic!(
                self.lexer,
                Level::Error,
                "multi-pattern arm: capture '{}' is {} in this pattern but {} in the first — every listed pattern must bind the same captures at the same type",
                field_name,
                field_type.source_name(&self.data),
                slot_ty.source_name(&self.data)
            );
        }
        ok
    }

    /// A later listed pattern's field sub-pattern captures join the arm's names like a field
    /// capture: a name no earlier pattern bound is a new shared slot (`τ?` by the caller); a
    /// name one did is copied into that slot, which keeps the name.
    fn join_later_sub_pattern_captures(
        &mut self,
        aliases: &mut Vec<(String, Option<u16>)>,
        sub_binds: &mut Vec<Value>,
        shared: &mut std::collections::HashMap<String, (u16, Type)>,
        stmts: &mut Vec<Value>,
        bound: &mut HashSet<String>,
    ) {
        stmts.append(sub_binds);
        let mut copied: HashSet<String> = HashSet::new();
        for (name, _) in aliases.iter() {
            let v_nr = self.vars.var(crate::variables::VarName::written(name));
            if v_nr == u16::MAX {
                continue;
            }
            let tp = self.vars.tp(v_nr).clone();
            if let Some((slot, slot_ty)) = shared.get(name).cloned() {
                self.shared_slot_accepts(name, &tp, &slot_ty);
                stmts.push(v_set(slot, Value::Var(v_nr)));
                self.name_capture(name, slot);
                copied.insert(name.clone());
            } else {
                shared.insert(name.clone(), (v_nr, tp));
            }
            bound.insert(name.clone());
        }
        // A copied name names its slot again, so its re-point needs no undoing.
        aliases.retain(|(name, _)| !copied.contains(name));
    }

    /// @PLN35 Phase 3 (`@FR-P-Multi`) — parse the `{ field, … }` bindings of a NON-FIRST
    /// pattern in a comma-separated multi-pattern arm, REUSING the first pattern's
    /// capture slots (`shared`: name → (var, type)).  Whichever listed pattern
    /// matches assigns those shared slots from ITS OWN variant offsets, then the
    /// single arm body reads them — so a heap capture inherits the first pattern's
    /// `skip_free` + borrow-dep markings on the shared var for free.
    ///
    /// `@FR-P-Alt-Same` — a name several patterns bind must bind at a compatible type.  A
    /// name no earlier pattern bound gets a slot of its own here, added to `shared` (its old
    /// binding to `name_aliases`); the caller makes every name some pattern lacks `τ?`
    /// (`@FR-P-Alt-Diff`).  Returns the names this pattern bound.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn parse_multi_pattern_extra_bindings(
        &mut self,
        variant_def_nr: u32,
        pattern_name: &str,
        subject_val: &Value,
        shared: &mut std::collections::HashMap<String, (u16, Type)>,
        stmts: &mut Vec<Value>,
        conds: &mut Vec<Value>,
        name_aliases: &mut Vec<(String, Option<u16>)>,
    ) -> HashSet<String> {
        let mut bound: HashSet<String> = HashSet::new();
        self.lexer.token("{");
        while let Some(field_name) = self.lexer.has_identifier() {
            let attr_idx_and_type = {
                let variant_def = self.data.def(variant_def_nr);
                variant_def.attributes[1..]
                    .iter()
                    .enumerate()
                    .find(|(_, a)| a.name == field_name)
                    .map(|(i, a)| (i + 1, a.typedef.clone()))
            };
            match attr_idx_and_type {
                Some((attr_idx, field_type)) => {
                    self.check_visibility("pattern-field", variant_def_nr, attr_idx);
                    // `@FR-P-Point` — a field may itself be a pattern.  In a listed pattern
                    // it TESTS the field and captures nothing, so it becomes this branch's
                    // condition (the caller ANDs it into the branch's own guard).  A
                    // sub-pattern that BINDS a name binds a fresh variable the shared arm body
                    // never reads, so that one is refused by name rather than read wrongly.
                    // A plain lowercase NAME as the sub-pattern is a RENAME (`w: v`): it binds
                    // the capture under that name, and the shared arm body reads it like a
                    // shorthand capture of the first pattern's name.
                    let mut capture = field_name.clone();
                    let (mut binds, mut tests) = (true, false);
                    if self.lexer.has_token(":") {
                        let (renamed, whole) = self.field_pattern_name(&field_type);
                        binds = renamed.is_some();
                        tests = !whole;
                        if let Some(name) = renamed {
                            capture = name;
                        }
                    }
                    if !binds {
                        // The sub-pattern alone reads the field.
                    } else if let Some((var_nr, shared_ty)) = shared.get(&capture).cloned() {
                        self.note_pattern_name(&capture);
                        let ok = self.shared_slot_accepts(&capture, &field_type, &shared_ty);
                        // Skip the assignment into the shared slot on a confirmed
                        // type mismatch — a `text`→`integer` store is incoherent and
                        // the arm never runs (compile fails).  First pass still binds
                        // so the two-pass shapes agree.
                        if ok || self.first_pass {
                            let field_read = self.pattern_field_value(
                                variant_def_nr,
                                attr_idx,
                                subject_val.clone(),
                            );
                            stmts.push(v_set(var_nr, field_read));
                        }
                        bound.insert(capture.clone());
                    } else {
                        let v_nr = self.bind_match_field_capture(
                            variant_def_nr,
                            attr_idx,
                            &capture,
                            &field_type,
                            subject_val,
                            stmts,
                            name_aliases,
                        );
                        if v_nr != u16::MAX {
                            let tp = self.vars.tp(v_nr).clone();
                            shared.insert(capture.clone(), (v_nr, tp));
                            bound.insert(capture.clone());
                        }
                    }
                    if tests {
                        let field_read =
                            self.get_field(variant_def_nr, attr_idx, subject_val.clone());
                        let mut sub_binds: Vec<Value> = Vec::new();
                        let mut aliases: Vec<(String, Option<u16>)> = Vec::new();
                        if let Some(c) = self.parse_field_sub_pattern(
                            field_read,
                            &field_type,
                            &mut sub_binds,
                            conds,
                            &mut aliases,
                        ) {
                            conds.push(c);
                        }
                        self.join_later_sub_pattern_captures(
                            &mut aliases,
                            &mut sub_binds,
                            shared,
                            stmts,
                            &mut bound,
                        );
                        self.pattern_binds_pending.append(&mut aliases);
                    }
                }
                None => {
                    if !self.first_pass {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "variant {} has no field '{}'",
                            pattern_name,
                            field_name
                        );
                    }
                }
            }
            if !self.lexer.has_token(",") {
                break;
            }
        }
        self.lexer.token("}");
        bound
    }

    /// `@FR-P-Guard` — read an arm's guard, which stands between the pattern and the `=>` that
    /// seals the pattern's names.  A `match` inside the guard seals arms of its own, so the outer
    /// arm's names are kept out of its reach.  What the guard binds is no part of the pattern.
    /// The fields an `is V { f }` in it takes (`@FR-E-Is`) are bound where the guard holds, and
    /// their names end with the arm, as the pattern's do.
    pub(super) fn in_guard(
        &mut self,
        guard: &mut Value,
        read: impl FnOnce(&mut Self, &mut Value) -> Type,
    ) -> Type {
        self.pattern_names.clear();
        let held = std::mem::take(&mut self.pattern_binds_pending);
        self.names_for_body = true;
        let tp = read(self, guard);
        self.pattern_binds_pending = held;
        self.refuse_negated_captures();
        let names = self.take_is_captures();
        self.pattern_binds_pending.extend(names.aliases);
        if !names.bindings.is_empty() {
            let mut bound = names.bindings;
            bound.push(Value::Boolean(true));
            let test = std::mem::replace(guard, Value::Null);
            *guard = v_if(test, Value::Insert(bound), Value::Boolean(false));
        }
        tp
    }

    /// Parse an optional `if <expr>` guard clause.
    pub(super) fn parse_optional_guard(&mut self) -> Option<Value> {
        if self.lexer.has_token("if") {
            let at = *self.lexer.pos();
            let mut guard_code = Value::Null;
            let guard_type = self.in_guard(&mut guard_code, |p, g| p.expression(g));
            self.record_guard(&guard_code, at);
            if !self.first_pass && guard_type != Type::Boolean {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "guard must be boolean, got {}",
                    guard_type.source_name(&self.data)
                );
            }
            Some(guard_code)
        } else {
            None
        }
    }

    /// Parse a sub-pattern in a match field position (L2).
    /// Given a field value expression and its type, returns a boolean condition; a nested
    /// struct-enum sub-pattern also pushes its payload bindings through the passed-in
    /// `arm_stmts` / `field_conditions` / `name_aliases` (the recursive pattern path).
    /// Handles: enum variant names (plain AND struct-enum, nested), scalar literals, ranges,
    /// `_` (wildcard).
    #[expect(
        clippy::too_many_lines,
        reason = "one recursive sub-pattern grammar: each kind (variant, struct-enum, literal, range, wildcard) pushes into the same arm_stmts, field_conditions and name_aliases"
    )]
    pub(super) fn parse_field_sub_pattern(
        &mut self,
        field_val: Value,
        field_type: &Type,
        arm_stmts: &mut Vec<Value>,
        field_conditions: &mut Vec<Value>,
        name_aliases: &mut Vec<(String, Option<u16>)>,
    ) -> Option<Value> {
        // `@FR-P-Point` — a field typed by a struct or enum declared BELOW its holder is the
        // forward stub `Unknown(T)` until the passes resolve it, while `T` itself is already
        // declared when the pattern is read.  Read as `T` here, so pass 1 takes the path
        // pass 2 takes: else pass 1 parsed the sub-pattern as a scalar test (a struct
        // construction, which refused `Pt { x: 0, y }`) and left a pattern temp of the
        // record's type that pass 2 then reused for a scalar (loft#2463).
        let forward = self.forward_field_type(field_type);
        let field_type = forward.as_ref().unwrap_or(field_type);
        // A struct not declared yet when pass 1 reads the pattern has no fields to ask: pass 1
        // steps over `S { … }` and pass 2, where `S` is declared, parses it.
        if self.undeclared_struct_pattern(field_type) {
            self.lexer.has_identifier();
            self.skip_braced_block();
            return None;
        }
        // Nor can a group over it, or another struct's name.
        if self.undeclared_struct(field_type)
            && (self.lexer.peek_token("(") || self.peek_capital_name().is_some())
        {
            self.lexer.recover_to(&[",", ")", "}", "=>", "]"]);
            return None;
        }
        // `@FR-M-Absent` at this position — `null` takes an absent value and nothing else, of any
        // type; a number, a text, a boolean and a plain enum list it beside other alternatives
        // below, on their one read.
        if self.lexer.peek_token("null") && !self.sub_pattern_lists_alternatives() {
            self.lexer.has_token("null");
            return Some(self.null_pattern_test(field_val, field_type));
        }
        // `@FR-P-Position` — a sequence pattern below the arm: `items: [first, ..]` in a field,
        // `([a, b], _)` in a tuple, `[(x, y), ..]` and `[[1, ..], _]` in a slice.
        if self.lexer.peek_token("[")
            || (self.lexer.peek_token("(") && matches!(field_type.base(), Type::Tuple(_)))
            || ((self.lexer.peek_token("(") || self.lexer.peek_token("null"))
                && matches!(field_type.peel_link().base(), Type::Vector(..)))
        {
            return self.parse_nested_sequences(&field_val, field_type, arm_stmts);
        }
        // `@FR-G-Pat-Group` — `(A | B)` over an enum is the alternation inside it.  (A scalar's
        // group is read with the value tests below, where more alternatives may follow it.)
        if self.pattern_variant_enum(field_type).is_some()
            && self.lexer.peek_token("(")
            && !self.sub_pattern_lists_alternatives()
        {
            self.lexer.token("(");
            let test = self.parse_field_sub_pattern(
                field_val,
                field_type,
                arm_stmts,
                field_conditions,
                name_aliases,
            );
            self.lexer.token(")");
            return test;
        }
        // `@FR-P-Alt` at a field or tuple-element position — `Box { s: Circle { r } | Square
        // { r }, n }`, `(Circle { r } | Square { r }, k)`: the value matches when any
        // alternative's tag does, each name is read from whichever variant matched, `τ?` where
        // only some bind it (the slice element's alternation, without its parentheses).  The
        // names borrow what the value borrows (`match_borrow_source`, a tuple member's own
        // source included).  A PLAIN enum's `Red | Green` is the value-test loop below.  The
        // alternation commits to its first match: an arm guard that rejects it rejects the arm,
        // with no retry of the next alternative here (@C162).
        if let Some((e_nr, true)) = self.pattern_variant_enum(field_type)
            && (self.sub_pattern_lists_alternatives() || self.lexer.peek_named_arg().is_some())
        {
            let src = self.match_borrow_source(&field_val);
            self.parse_slice_alternation_element(
                e_nr,
                &field_val,
                src,
                arm_stmts,
                field_conditions,
                false,
            );
            return None;
        }
        // @PLN35 L2 — Struct-enum field: the sub-pattern is `Variant { subfields }` (or a bare
        // `Variant`).  Tag-test the field's discriminant and recurse into the variant's payload
        // bindings — the same tag-test + payload-bind a top-level struct-enum arm emits, applied to
        // the field-read value (`OpEqInt(OpConvIntFromEnum(OpGetEnum(field_val, 0)), disc)`).
        if let Some((e_nr, true)) = self.pattern_variant_enum(field_type)
            && let Some(name) = self.has_pattern_name()
        {
            if name == "_" {
                return None;
            }
            let disc = if let Some(a_nr) = self.data.def(e_nr).attr_names.get(&name) {
                if let Value::Enum(nr, _) = self.data.def(e_nr).attributes()[*a_nr].value {
                    i32::from(nr)
                } else {
                    0
                }
            } else {
                if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "'{}' is not a variant of {}",
                        name,
                        self.data.def(e_nr).name()
                    );
                }
                return None;
            };
            let get_enum = self.cl("OpGetEnum", &[field_val.clone(), Value::Int(0)]);
            let disc_expr = self.cl("OpConvIntFromEnum", &[get_enum]);
            let tag_test = self.cl("OpEqInt", &[disc_expr, Value::Int(disc)]);
            // Nested payload: `Variant { subfields }` binds the variant's fields from field_val.
            if self.lexer.peek_token("{") {
                let variant_def_nr = self.data.variant_of(e_nr, &name);
                self.parse_match_enum_field_bindings(
                    variant_def_nr,
                    &name,
                    &field_val,
                    arm_stmts,
                    field_conditions,
                    name_aliases,
                );
            }
            return Some(tag_test);
        }
        // Enum field: the sub-pattern is a variant name (or `_`).
        if let Some((e_nr, false)) = self.pattern_variant_enum(field_type)
            && let Some(name) = self.has_pattern_name()
        {
            // Wildcard — no condition.
            if name == "_" {
                return None;
            }
            // Look up variant discriminant.
            let disc = if let Some(a_nr) = self.data.def(e_nr).attr_names.get(&name) {
                if let Value::Enum(nr, _) = self.data.def(e_nr).attributes()[*a_nr].value {
                    i32::from(nr)
                } else {
                    0
                }
            } else {
                if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "'{}' is not a variant of {}",
                        name,
                        self.data.def(e_nr).name()
                    );
                }
                return None;
            };
            // The comparison is asked of the enum ITSELF, never of a `τ?` wrapper around it:
            // `@FR-L-Null` gives the nullable spelling the same byte, and absence — 0 or the
            // 255 sentinel — is no variant, so a nullable field simply fails every arm it is
            // not.  Asking the wrapper looked for an operator on `Color?` and `Color?` and
            // refused the program; a dense field's `base()` is itself, so the
            // emission there is unchanged.
            let cmp_tp = field_type.base().clone();
            // Build equality: field_val == Enum(disc)
            let variant_val = Value::Enum(disc as u8, e_nr as u16);
            let mut cond = Value::Null;
            self.call_op(
                &mut cond,
                "==",
                &[field_val.clone(), variant_val],
                &[cmp_tp.clone(), cmp_tp.clone()],
            );
            // or-pattern: Paid | Refunded
            while self.lexer.has_token("|") {
                if self.lexer.has_token("null") {
                    let absent = self.null_pattern_test(field_val.clone(), field_type);
                    cond = v_if(cond, Value::Boolean(true), absent);
                } else if let Some(next_name) = self.has_pattern_name() {
                    let next_disc = if let Some(a_nr) =
                        self.data.def(e_nr).attr_names.get(&next_name)
                    {
                        if let Value::Enum(nr, _) = self.data.def(e_nr).attributes()[*a_nr].value {
                            i32::from(nr)
                        } else {
                            0
                        }
                    } else {
                        if !self.first_pass {
                            diagnostic!(
                                self.lexer,
                                Level::Error,
                                "'{}' is not a variant of {}",
                                next_name,
                                self.data.def(e_nr).name()
                            );
                        }
                        0
                    };
                    let next_variant = Value::Enum(next_disc as u8, e_nr as u16);
                    let mut next_cond = Value::Null;
                    self.call_op(
                        &mut next_cond,
                        "==",
                        &[field_val.clone(), next_variant],
                        &[cmp_tp.clone(), cmp_tp.clone()],
                    );
                    // OR: if first matches → true, else check next.
                    cond = v_if(cond, Value::Boolean(true), next_cond);
                }
            }
            return Some(cond);
        }
        // A plain STRUCT field — inline or through `reference<S>` — matched by the struct's own
        // pattern `S { f: p, g }`, the spelling a top-level arm over `S` takes
        // ([`Self::parse_match_struct_arm`]).  It has no tag, so it adds only its fields'
        // conditions and bindings.  Unrecognised, the pattern fell to the scalar path below,
        // which BUILT an `S` and tested that record: the arm never matched and `--native`
        // refused its own output.
        // A `S?` field holds no record when it is null, so its struct pattern FAILS there:
        // the pattern then also asks for presence — read through the tag of an inline
        // `__nullable<S>` slot, or of the pointer.  Unasked, a null field matched as a record
        // of nulls, and the arm counted as irrefutable.
        let (rec_val, rec_type) = match self.tagged_pointer_type(field_type) {
            Some((syn, pointer)) => (
                self.emit_nullable_slot_read(syn, field_val.clone(), field_type),
                pointer,
            ),
            None => (field_val.clone(), field_type.clone()),
        };
        if let Type::Reference(s_nr, _) = rec_type.peel_link()
            && self.data.def_type(*s_nr) == DefType::Struct
            && let Some(form) = self.struct_pattern_form()
        {
            let s_nr = *s_nr;
            match form {
                // `@FR-G-Pat-Group` — the pattern inside it.
                StructPattern::Group => {
                    self.lexer.token("(");
                    let test = self.parse_field_sub_pattern(
                        field_val,
                        field_type,
                        arm_stmts,
                        field_conditions,
                        name_aliases,
                    );
                    self.lexer.token(")");
                    return test;
                }
                // `@FR-P-Alt`, `@FR-P-Cap` — `S { a: 1 } | S { a: 2 }`, `(x: S)`: a variant's
                // alternation, without a tag to ask.
                StructPattern::Alternation => {
                    let src = self.match_borrow_source(&field_val);
                    if self.parse_slice_alternation_element(
                        s_nr,
                        &rec_val,
                        src,
                        arm_stmts,
                        field_conditions,
                        false,
                    ) {
                        return None; // `null` is among them: each of the others asks for a record
                    }
                }
                StructPattern::Named(name) if name == self.data.def(s_nr).name() => {
                    self.has_pattern_name();
                    self.parse_struct_sub_pattern(
                        s_nr,
                        &rec_val,
                        arm_stmts,
                        field_conditions,
                        name_aliases,
                    );
                }
                // `@FR-P-Point` — a name that is not this struct's: read as a value, it built a
                // record of the other struct, which no value equals (loft#3156).
                StructPattern::Named(name) => {
                    self.refuse_struct_pattern(&name, s_nr);
                    self.lexer.recover_to(&[",", ")", "}", "=>", "]"]);
                    return Some(Value::Boolean(false));
                }
            }
            if !rec_type.peel_optional().1 {
                return None;
            }
            let absent = self.cl("OpRefIsNull", &[rec_val]);
            return Some(self.cl("OpNot", &[absent]));
        }
        // Wildcard for non-enum fields.
        if self.lexer.has_wildcard() {
            return None;
        }
        // Scalar field: store in a temp and test it against each alternative in turn
        // (`@FR-P-Alt` — `S { n: 1 | 2 }`: the first that matches wins, on the one read).
        let tmp = self.create_unique("fp_subj", field_type);
        self.vars.defined(tmp);
        let mut cond = self.scalar_field_test(field_type, tmp);
        while self.lexer.has_token("|") {
            let next = self.scalar_field_test(field_type, tmp);
            cond = v_if(cond, Value::Boolean(true), next);
        }
        Some(v_block(
            vec![v_set(tmp, field_val), cond],
            Type::Boolean,
            "field_sub",
        ))
    }

    /// How the sub-pattern at the cursor is written, over a value of a plain struct type; `None`
    /// for one that names no struct (`_`, a literal).
    fn struct_pattern_form(&mut self) -> Option<StructPattern> {
        if self.sub_pattern_lists_alternatives() || self.lexer.peek_named_arg().is_some() {
            return Some(StructPattern::Alternation);
        }
        if self.lexer.peek_token("(") {
            return Some(StructPattern::Group);
        }
        let (name, path) = self.peek_pattern_name()?;
        (path || name.starts_with(char::is_uppercase)).then_some(StructPattern::Named(name))
    }

    /// A struct pattern that does not name the struct `s_nr` of the value it is asked of.
    pub(super) fn refuse_struct_pattern(&mut self, written: &str, s_nr: u32) {
        if self.first_pass {
            return;
        }
        // `@FR-F-Surface` — a name that only a bare `use lib;` provides gets that cure.
        let cure = if self.data.def_nr(written) == u32::MAX {
            self.data
                .import_cure("Undefined type", written, self.data.source)
        } else {
            None
        };
        if let Some(msg) = cure {
            diagnostic!(self.lexer, Level::Error, "{msg}");
        } else {
            diagnostic!(
                self.lexer,
                Level::Error,
                "'{}' does not match struct type {}",
                written,
                self.data.def(s_nr).name()
            );
        }
    }

    /// On pass 1, is the parser at `S {` for a type `S` that is still a forward stub — named
    /// above its declaration, so its fields are not known yet?
    pub(super) fn undeclared_struct_pattern(&self, tp: &Type) -> bool {
        self.undeclared_struct(tp)
            && self.peek_capital_name().is_some_and(|id| {
                let pointer = self.tagged_pointer_type(tp).map(|(_, pointer)| pointer);
                matches!(pointer.as_ref().unwrap_or(tp).base(),
                    Type::Unknown(nr) | Type::Reference(nr, _) if id == self.data.def(*nr).name())
            })
    }

    /// On pass 1, is `tp` a type that is named above its declaration?
    fn undeclared_struct(&self, tp: &Type) -> bool {
        // A `S?` element or field is the tagged `__nullable<S>` from pass 1 on, its payload a
        // reference to the stub.
        let pointer = self.tagged_pointer_type(tp).map(|(_, pointer)| pointer);
        let (Type::Unknown(nr) | Type::Reference(nr, _)) = pointer.as_ref().unwrap_or(tp).base()
        else {
            return false;
        };
        self.first_pass && *nr != 0 && self.data.def_type(*nr) == DefType::Unknown
    }

    /// The declared type a forward stub field type `Unknown(T)` (or `Unknown(T)?`) names, once
    /// `T` is a declared struct or enum; `None` for every other type.
    pub(super) fn forward_field_type(&self, tp: &Type) -> Option<Type> {
        let optional = matches!(tp, Type::Optional(_));
        let Type::Unknown(nr) = tp.base() else {
            return None;
        };
        if *nr == 0 || !matches!(self.data.def_type(*nr), DefType::Struct | DefType::Enum) {
            return None;
        }
        let resolved = self.data.def(*nr).returned.clone();
        if matches!(resolved.base(), Type::Unknown(_)) {
            return None;
        }
        Some(if optional {
            Type::Optional(Box::new(resolved))
        } else {
            resolved
        })
    }

    /// `@FR-M-Absent` — is the value a `null` pattern stands for absent?  `x == null`'s own
    /// answer for a value of type `tp`, so the two cannot disagree.
    pub(super) fn null_pattern_test(&mut self, value: Value, tp: &Type) -> Value {
        // An element of a template's `vector<T?>` was read as the `T?` it holds.
        let tp = &self.element_type(tp.clone());
        if tp.base().is_unknown() {
            return Value::Boolean(false); // the first pass has not read the declaration yet
        }
        if let Some(test) = self.null_test(value.clone(), tp, false) {
            return test;
        }
        let base = tp.base().clone();
        let null = self.null_value(&base);
        let mut test = Value::Null;
        self.call_op(&mut test, "==", &[value, null], &[base.clone(), base]);
        test
    }

    /// A `null` pattern over the scalar in `v`, as a block the chain builder takes for a test.  `!`
    /// is the null test of every scalar but one: on a boolean it is the negation, so a `null`
    /// pattern took `false` too.  A boolean's absence is its own value, asked for by `==`
    /// (`@FR-M-Absent`, @C210, P7-D1).
    fn null_scalar_test(&mut self, tp: &Type, v: u16) -> Value {
        let mut test = Value::Null;
        if *tp.base() == Type::Boolean {
            let null = self.null_value(&Type::Boolean);
            self.call_op(
                &mut test,
                "==",
                &[Value::Var(v), null],
                &[Type::Boolean, Type::Boolean],
            );
        } else {
            self.call_op(&mut test, "!", &[Value::Var(v)], std::slice::from_ref(tp));
        }
        v_block(vec![test], Type::Boolean, "null_pattern")
    }

    /// One alternative of a scalar field pattern, tested against the field's value in `tmp`: a
    /// range or a `null` pattern is its own test, a literal is compared with `==`.
    fn scalar_field_test(&mut self, field_type: &Type, tmp: u16) -> Value {
        if self.lexer.has_token("null") {
            return self.null_pattern_test(Value::Var(tmp), field_type);
        }
        let (pat, pat_type) = self.parse_match_pattern(field_type, tmp);
        // A pattern that is already a test answers a boolean, nullable or not — a range over a
        // number is one.  Over a BOOLEAN subject a boolean pattern is a VALUE to compare: taken
        // as the test, the literal `true` matched every value and `false` none.
        let subject_is_boolean = matches!(field_type.base(), Type::Boolean);
        if (!subject_is_boolean && matches!(pat_type.base(), Type::Boolean))
            || matches!(pat, Value::Block(_))
        {
            return pat;
        }
        let mut eq = Value::Null;
        self.call_op(
            &mut eq,
            "==",
            &[Value::Var(tmp), pat],
            &[field_type.clone(), field_type.clone()],
        );
        eq
    }

    /// The plain struct `name` names, or `u32::MAX`.
    fn pattern_struct(&self, name: &str) -> u32 {
        let nr = self.data.def_nr(name);
        if nr != u32::MAX && self.data.def_type(nr) == DefType::Struct {
            nr
        } else {
            u32::MAX
        }
    }

    /// One operand of a scalar pattern — a literal, a constant, a range bound — parsed above the
    /// `|` level: in a pattern `|` separates alternatives (`@FR-P-Alt`), so `1..3 | 7` is a range
    /// and a second alternative, never `1..(3 | 7)`.
    fn pattern_operand(&mut self, val: &mut Value) -> Type {
        let mut parent_tp = Type::Null;
        let pos = *self.lexer.pos();
        let tp = self.parse_operators(
            &Type::Unknown(0),
            val,
            &mut parent_tp,
            super::PATTERN_OPERAND_LEVEL,
        );
        // A name that names nothing is reported here, as an expression reports it: a pattern
        // has no later reader that would, and the unwritten local reached the generator.
        // (`Null` is the type that is compared with nothing: the report is the one error.)
        if self.known_var_or_type(val, &pos) {
            return Type::Null;
        }
        tp
    }

    /// Parse a match pattern literal (integer, float, text, boolean) and optionally
    /// a range suffix `..` or `..=`. Returns the pattern Value and its type.
    fn parse_match_pattern(&mut self, subject_type: &Type, subject_var: u16) -> (Value, Type) {
        // `@FR-M-Absent` among alternatives, in a group and after a name.
        if self.lexer.has_token("null") {
            return (
                self.null_scalar_test(subject_type, subject_var),
                Type::Boolean,
            );
        }
        // `@FR-P-Range` — `..hi` and `..=hi`: every value up to the end, an absent one not among
        // them (a null orders below every value).
        let at = self.lexer.peek().clone();
        if self.lexer.has_token("..") {
            let inclusive = self.lexer.has_token("=");
            if self.at_range_end() {
                self.refuse_range_without_end(&at, inclusive);
                return (Value::Boolean(false), Type::Boolean);
            }
            let (hi, _, incompatible) = self.pattern_value(subject_type);
            let bound = Some((hi, inclusive));
            return self.range_pattern(None, bound, subject_type, subject_var, incompatible);
        }
        // @FR-G-Pat-Group — a `( … )` in a pattern is a GROUP: `(2 | 3)` is the alternation and
        // `(2..=5)` the range, one condition either way.  Handed to `expression` it was a value:
        // `2 | 3` the bitwise or (3), and a parenthesised range never finished parsing.
        if self.lexer.has_token("(") {
            let mut cond = Value::Null;
            loop {
                let (pat, _) = self.parse_match_pattern(subject_type, subject_var);
                let mut one = Value::Null;
                self.build_scalar_cond(&mut one, subject_var, subject_type, pat);
                cond = if matches!(cond, Value::Null) {
                    one
                } else {
                    v_if(cond, Value::Boolean(true), one)
                };
                if !self.lexer.has_token("|") {
                    break;
                }
            }
            self.lexer.token(")");
            return (
                v_block(vec![cond], Type::Boolean, "or_pattern"),
                Type::Boolean,
            );
        }
        // A struct's own name over a value that is no struct: read as an expression it named a
        // type, and the comparison was left with one operand (loft#3156).
        if let Some((name, _)) = self.peek_pattern_name()
            && self.pattern_struct(&name) != u32::MAX
        {
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "cannot match {} against pattern of type {}",
                    subject_type.source_name(&self.data),
                    name
                );
            }
            self.has_pattern_name();
            self.skip_braced_block();
            return (Value::Boolean(false), Type::Boolean);
        }
        let (lit, lit_type, incompatible) = self.pattern_value(subject_type);
        // `@FR-P-Range` — `lo..hi`, `lo..=hi`, and `lo..`, which takes the largest value too.
        let at = self.lexer.peek().clone();
        if self.lexer.has_token("..") {
            let inclusive = self.lexer.has_token("=");
            if self.at_range_end() {
                if inclusive {
                    self.refuse_range_without_end(&at, true);
                }
                return self.range_pattern(
                    Some(lit),
                    None,
                    subject_type,
                    subject_var,
                    incompatible,
                );
            }
            let mut hi = Value::Null;
            let hi_neg = self.lexer.has_token("-");
            let hi_tp = self.pattern_operand(&mut hi);
            if hi_neg && !self.first_pass {
                hi = self.single_op("-", hi, hi_tp);
            }
            let bound = Some((hi, inclusive));
            self.range_pattern(Some(lit), bound, subject_type, subject_var, incompatible)
        } else if incompatible {
            (
                v_block(vec![Value::Boolean(false)], Type::Boolean, "range_pattern"),
                Type::Boolean,
            )
        } else {
            (lit, lit_type)
        }
    }

    /// A range pattern that opens `at` and lacks the value it needs: a `..=` its end, and a `..`
    /// with no start an end.
    fn refuse_range_without_end(&mut self, at: &crate::lexer::LexResult, inclusive: bool) {
        self.lexer.specific(
            at,
            Level::Error,
            if inclusive {
                "`..=` needs the value the range ends with — write `lo..` for a range without an end"
            } else {
                "`..` alone is no range — write `_` for any value, or give the range a start or an end"
            },
        );
    }

    /// Does a range pattern end at the cursor, so that the side it stands at is open?
    pub(super) fn at_range_end(&self) -> bool {
        ["=>", "|", "if", ",", ")", "]", "}"]
            .iter()
            .any(|t| self.lexer.peek_token(t))
    }

    /// `@FR-P-Range` — does a range without a start (`..0`, `..=LOW`) open at the cursor?  In a list
    /// or a tuple, a `..` with a value behind it is a range, and one with a name or nothing behind it
    /// is the rest.
    pub(super) fn peek_open_start(&mut self) -> bool {
        if !self.lexer.peek_token("..") {
            return false;
        }
        let link = self.lexer.link();
        self.lexer.cont();
        let open = self.lexer.peek_token("=")
            || self.peek_is_slice_literal()
            || self
                .peek_capital_name()
                .is_some_and(|name| super::is_upper(&name));
        self.lexer.revert(link);
        open
    }

    /// The test of a range pattern over `subject_var`, either side left out where it is open.
    /// A dead `false` where a bound has a type the subject never holds: that is reported already.
    fn range_pattern(
        &mut self,
        lo: Option<Value>,
        hi: Option<(Value, bool)>,
        subject_type: &Type,
        subject_var: u16,
        incompatible: bool,
    ) -> (Value, Type) {
        let types = [subject_type.clone(), subject_type.clone()];
        let hi_cond = hi.map(|(hi, inclusive)| {
            let mut cond = Value::Null;
            let op = if inclusive { "<=" } else { "<" };
            self.call_op(&mut cond, op, &[Value::Var(subject_var), hi], &types);
            cond
        });
        let lo_cond = if let Some(lo) = lo {
            let mut cond = Value::Null;
            self.call_op(&mut cond, "<=", &[lo, Value::Var(subject_var)], &types);
            cond
        } else {
            let absent = self.null_pattern_test(Value::Var(subject_var), subject_type);
            v_if(absent, Value::Boolean(false), Value::Boolean(true))
        };
        let cond = match hi_cond {
            _ if incompatible => Value::Boolean(false),
            Some(hi_cond) => v_if(lo_cond, hi_cond, Value::Boolean(false)),
            None => lo_cond,
        };
        (
            v_block(vec![cond], Type::Boolean, "range_pattern"),
            Type::Boolean,
        )
    }

    /// One value a pattern names — a literal, a constant, a range's bound — with its type, and
    /// whether that type can never be the subject's, which is reported here.
    fn pattern_value(&mut self, subject_type: &Type) -> (Value, Type, bool) {
        let pat_pos = *self.lexer.pos();
        let mut lit = Value::Null;
        let negate = self.lexer.has_token("-");
        let lit_type = if let Some(n) = self.lexer.has_integer() {
            let v = n as i32;
            lit = Value::Int(if negate { -v } else { v });
            Type::Integer(IntegerSpec::signed32())
        } else if let Some(n) = self.lexer.has_long() {
            let v = n as i64;
            lit = Value::Long(if negate { -v } else { v });
            crate::data::I64.clone()
        } else if let Some((v, tp)) = self.pattern_decimal(negate) {
            lit = v;
            tp
        } else if let Some(s) = self.lexer.has_cstring() {
            lit = Value::Text(s);
            Type::Text(Deps::none())
        } else if let Some(c) = self.lexer.has_char() {
            lit = self.cl("OpConvCharacterFromInt", &[Value::Int(c as i32)]);
            Type::Character
        } else if self.lexer.has_token("true") {
            lit = Value::Boolean(true);
            Type::Boolean
        } else if self.lexer.has_token("false") {
            lit = Value::Boolean(false);
            Type::Boolean
        } else {
            // A constant or another operand (`@FR-P-Point`): read above the `|` level, which
            // separates this pattern from the next alternative, and negated when a
            // `-` was written before it (loft#2323).
            let tp = self.pattern_operand(&mut lit);
            if negate && !self.first_pass {
                lit = self.single_op("-", lit, tp.clone());
            }
            tp
        };
        // #493 — a pattern whose type cannot convert to the subject type (a text
        // literal against an integer subject, say) can never match.  Track it and
        // emit a dead `false` condition below so control falls through to the
        // wildcard, instead of a type-mismatched comparison (`OpEqInt(int,
        // "text")`) that pushes a 16 B Str into an 8 B slot — stack corruption
        // that trips the generate_call width assert under debug-assertions.
        // Preserves the existing lenient "silently doesn't match" behaviour.
        let incompatible = !self.first_pass
            && lit_type != Type::Null
            && !lit_type.is_same(subject_type)
            && !self.can_convert(&lit_type, subject_type);
        // A pattern whose type can never match the subject is a static type error rather
        // than a silently dead arm; report it and fall through to dead-`false` recovery so
        // codegen stays width-safe (#493).
        if incompatible {
            diagnostic_at!(
                self.lexer,
                &pat_pos,
                Level::Error,
                "cannot match {} against pattern of type {}",
                subject_type.source_name(&self.data),
                lit_type.source_name(&self.data)
            );
        }
        (lit, lit_type, incompatible)
    }

    /// `@FR-W-Lit` — a decimal literal in a PATTERN is typed as the same literal in an
    /// expression: a plain one is a `single` under the 32-bit regime and a `float` otherwise,
    /// and a suffixed one says its own type.  Typed `float` whatever the width, a match of a
    /// plain `float` subject against `0.0` compiled at one width and was refused at the other
    /// (P7-D7).  `None` when the next token is no decimal literal.
    pub(super) fn pattern_decimal(&mut self, negate: bool) -> Option<(Value, Type)> {
        let sign = if negate { -1.0 } else { 1.0 };
        if let Some(n) = self.lexer.has_float() {
            return Some(if self.data.width32() {
                (Value::Single((sign * n) as f32), Type::Single)
            } else {
                (Value::Float(sign * n), Type::Float)
            });
        }
        if let Some(n) = self.lexer.has_double() {
            return Some((Value::Float(sign * n), Type::Float));
        }
        if let Some(n) = self.lexer.has_single() {
            return Some((Value::Single(sign as f32 * n), Type::Single));
        }
        None
    }

    /// Parse a match expression over a scalar (integer, text, boolean, etc.).
    /// Builds an if/else chain: `if subject == lit1 { arm1 } else if subject == lit2 { arm2 } else { wildcard }`
    #[expect(
        clippy::too_many_lines,
        reason = "one if/else chain over the arms: each arm's literal, guard and body extend the chain the next arm continues"
    )]
    pub(super) fn parse_scalar_match(
        &mut self,
        subject: Value,
        subject_type: &Type,
        subject_nullable: bool,
        code: &mut Value,
        match_pos: &crate::lexer::Position,
    ) -> Type {
        self.state_route("parse_scalar_match");
        // Store subject in a temp var to avoid re-evaluation.
        let v = self.create_match_subject(subject_type);
        self.vars.defined(v);

        self.lexer.token("{");

        // Collect arms: (literal_value, arm_code, arm_type, optional guard)
        let mut arms: Vec<(Option<Value>, Value, Type, Option<Value>)> = Vec::new();
        let mut has_wildcard = false;
        let mut result_type = Type::Void;
        // `@FR-M-Total`: what each unguarded arm takes.
        let mut covers: Vec<Cover> = Vec::new();
        let saved_null_arms = std::mem::replace(&mut self.null_literal_arms, 0);

        let mut absent_left = subject_nullable;

        let mut arm_at = None;
        while self.arm_follows(&mut arm_at) {
            let arm_pos = *self.lexer.peek_pos();
            let cover = self.peek_scalar_cover(subject_type);
            let takes_null = cover.takes_null();
            self.match_takes_null |= takes_null;

            // Parse pattern: literal, `true`, `false`, `_`, `name @ pattern`, or string.
            let mut pattern_val: Option<Value> = None;
            let mut is_wildcard = false;
            let mut arm_bindings: Vec<Value> = Vec::new();
            let mut whole = None;

            if let Some(id) = self.peek_capital_name() {
                // `@FR-P-Position` — a capitalised name never binds: a constant is a value the
                // subject is compared with, and any other name is refused.
                pattern_val = Some(if self.peek_constant_pattern(subject_type) {
                    self.parse_match_pattern(subject_type, v).0
                } else {
                    self.lexer.has_identifier();
                    self.refuse_capital_name(&id, subject_type, "value");
                    v_block(vec![Value::Boolean(false)], Type::Boolean, "no_pattern")
                });
            // Check for wildcard `_` or binding `name @ pattern`.
            } else if let Some(id) = self.lexer.has_identifier() {
                if id == "_" {
                    is_wildcard = true;
                } else if self.lexer.has_token("@") || self.lexer.has_token(":") {
                    // @FR-P-Cap at the arm root — `name: pattern` (and the older `name @ pattern`)
                    // binds the subject and the sub-pattern still tests it; `name: _` is the
                    // catch-all that binds it.
                    let absent = absent_left && (self.at_wildcard() || takes_null);
                    let bind_nr = self.subject_binding(&id, subject_type, absent);
                    whole = absent.then_some(bind_nr);
                    self.vars.defined(bind_nr);
                    arm_bindings.push(v_set(bind_nr, Value::Var(v)));
                    if self.at_wildcard() {
                        self.lexer.has_identifier();
                        is_wildcard = true;
                    } else {
                        let (pat, _) = self.parse_match_pattern(subject_type, v);
                        pattern_val = Some(pat);
                    }
                } else {
                    // Bare identifier without `@` — wildcard binding (binds subject to name).
                    let bind_nr = self.subject_binding(&id, subject_type, absent_left);
                    whole = Some(bind_nr);
                    self.vars.defined(bind_nr);
                    arm_bindings.push(v_set(bind_nr, Value::Var(v)));
                    is_wildcard = true;
                }
            } else {
                let (pat, _) = self.parse_match_pattern(subject_type, v);
                pattern_val = Some(pat);
            }

            // or-patterns in scalar match — `1 | 2 | 3 => ...`
            while self.lexer.has_token("|") && !is_wildcard {
                let (next_pat, _) = self.parse_match_pattern(subject_type, v);
                if let Some(prev) = pattern_val.take() {
                    // Combine: build equality condition for prev, equality for next,
                    // then OR them: If(prev_eq, true, next_eq).
                    let mut prev_cond = Value::Null;
                    self.build_scalar_cond(&mut prev_cond, v, subject_type, prev);
                    let mut next_cond = Value::Null;
                    self.build_scalar_cond(&mut next_cond, v, subject_type, next_pat);
                    let or_cond = v_if(prev_cond, Value::Boolean(true), next_cond);
                    pattern_val = Some(v_block(vec![or_cond], Type::Boolean, "or_pattern"));
                }
            }

            let mut guard_opt = self.parse_optional_guard();

            // Only mark exhaustive if wildcard has no guard.
            if is_wildcard && guard_opt.is_none() {
                has_wildcard = true;
            }
            self.warn_unreachable(&covers, std::slice::from_ref(&cover), &arm_pos);
            if guard_opt.is_none() {
                covers.push(cover);
            }
            absent_left &= !self.takes_absent(takes_null, whole, guard_opt.as_ref());

            self.expect_match_arm_arrow();
            let mut arm_code = Value::Null;
            let arm_expected = self.match_arm_expected(&result_type);
            let facts = self.assume_guard(guard_opt.as_ref());
            let mut arm_type = self.parse_match_arm_body(&arm_expected, &mut arm_code);
            self.forget_facts(facts);
            // A `null`-first arm must NOT pin the result to `Null` — promote to
            // the first CONCRETE arm's type (else `match c { false => null, true
            // => S{…} }` resolves to `Null`, `build_scalar_chain` can't type the
            // null sentinel, and the value arm returns null — silently wrong).
            // loft#978 — every arm can deliver this match's value, so the result carries
            // what ANY of them borrows.  A no-op on the first arm (nothing to join with);
            // on the later ones it stops an owned arm from erasing a borrowed sibling's dep.
            result_type = self.join_arm_into(&result_type, &arm_code, &arm_type);
            self.match_void_arm |= matches!(arm_type.base(), Type::Void);
            if Self::arm_settles_match(&result_type, &arm_type) {
                result_type = arm_type.clone();
            } else if let Some(joined) =
                self.join_null_tuple_arm(&result_type, &mut arm_code, &mut arm_type)
            {
                // loft#1682 — the scalar arms hold `(pattern, code, type, guard)`.
                result_type = joined;
                for prev in &mut arms {
                    result_type = self.reconvert_arm(&mut prev.1, &mut prev.2, &result_type);
                }
            }
            // P209 — when the arm has both a guard and pattern bindings
            // (e.g. `x if x < 0 => …`), the guard must see the bound
            // variable.  Prepend the binding assignments to the guard
            // expression so the bound name is initialised before the
            // guard reads it.  Without this the guard saw the
            // uninitialised slot (typically 0), causing `x if x < 0`
            // to mis-fire and either skip the arm (interp) or fall
            // through to a sibling guard (`x == 0`) silently.  The
            // enum-variant struct-field path at the call site of
            // `build_scalar_chain` already wraps guards this way.
            if !arm_bindings.is_empty()
                && let Some(guard) = guard_opt.take()
            {
                let mut stmts = arm_bindings.clone();
                stmts.push(guard);
                guard_opt = Some(v_block(stmts, Type::Boolean, "binding_guard"));
            }
            // prepend any binding assignments (from `name @ pattern` or bare `name`)
            // to the arm body so the variable is assigned before the body executes.
            if !arm_bindings.is_empty() {
                arm_bindings.push(arm_code);
                arm_code = v_block(arm_bindings, arm_type.clone(), "binding_arm");
            }
            arms.push((pattern_val, arm_code, arm_type, guard_opt));
            if has_wildcard {
                self.match_arm_separator();
                // The enum path's twin — a total `_` matches everything, so an arm after it can
                // never be selected.  Breaking straight to the closing-brace expectation
                // reported "Expect token }" and then cascaded into four more errors about the
                // rest of the line, none of which named the wildcard.
                if !self.lexer.peek_token("}") {
                    if !self.first_pass {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "a `_` arm matches everything, so this arm can never be selected \
                             — move `_` to the end"
                        );
                    }
                    continue;
                }
                break;
            }
            self.match_arm_separator();
        }
        self.lexer.token("}");

        // (What the covers hold is what the unguarded arms take.)
        let null_arm = covers.iter().any(Cover::takes_null);
        // `@FR-M-Total`: every value has an arm or there is a catch-all.  A boolean is the one
        // scalar whose values the arms can name in full; any other constant takes only itself.
        if !has_wildcard && let Some(value) = self.subject_hole(covers, subject_type) {
            self.refuse_hole(match_pos, subject_type, &value, &result_type);
        }
        // `@FR-M-Bool` is stated for a `boolean`: a `boolean?` has a third value, which no `true`
        // or `false` arm takes, so its absent subject reaches the last arm only where a `null` arm
        // with no guard has taken it (P7-D1).  The null arm tests `== null` wherever it stands
        // (`@FR-M-Absent`).
        // The last arm of a boolean's is what is left once the others have failed: it becomes the
        // fallback, as a trailing `_` would, and the chain has no null of its own (loft#1343).
        let bool_exhaustive = *subject_type == Type::Boolean
            && (!subject_nullable || null_arm)
            && !has_wildcard
            && arms.last().is_some_and(|(_, _, _, guard)| guard.is_none());
        let has_null_arm = std::mem::replace(&mut self.null_literal_arms, saved_null_arms) > 0;
        let chain = self.build_scalar_chain(
            v,
            subject_type,
            has_wildcard || bool_exhaustive,
            &mut result_type,
            arms,
        );
        // A struct, collection or enum result with a literal `null` arm, or with a value no arm
        // takes (`@FR-M-Total`); the scalar result is widened by the caller
        // (`dn1_widen_branch_null`).
        let hole = !has_wildcard && !bool_exhaustive;
        let mut result_type = if (has_null_arm || hole)
            && crate::keys::pln25_dn1_enabled()
            && !Self::is_non_null_scalar(&result_type)
            && Self::null_arm_widens(&result_type)
        {
            Type::optional(result_type)
        } else {
            result_type
        };
        *code = v_block(
            vec![v_set(v, subject), chain],
            result_type.clone(),
            "scalar_match",
        );
        // loft#1019 — an arm that OWNS what it yields needs a home in this frame when
        // the merged type is a view (`Parser::own_joined_call_arms`).
        self.own_joined_call_arms(code, &mut result_type);
        result_type
    }

    /// Parse a match expression over a vector subject.
    /// Slice patterns: `[a, b] =>`, `[first, ..] =>`, `[.., last] =>`, `_ =>`.
    /// Each arm generates a length check and element bindings.
    /// @PLN35 PC1 — is `subject_type` a CURSOR-shaped struct: a `vector<T>` source field + an
    /// integer field named `pos`?  Returns `(struct_def, source_field_idx, pos_field_idx, T)`.
    /// Matching such a subject prefix-consumes; any other struct falls through to the struct handler.
    pub(super) fn cursor_shape(&self, subject_type: &Type) -> Option<(u32, usize, usize, Type)> {
        let d_nr = match subject_type {
            Type::Reference(d, _) if self.data.def_type(*d) == DefType::Struct => *d,
            _ => return None,
        };
        let attrs = self.data.def(d_nr).attributes();
        let mut source: Option<(usize, Type)> = None;
        let mut pos: Option<usize> = None;
        for (i, a) in attrs.iter().enumerate() {
            if a.constant {
                continue;
            }
            if let Type::Vector(elem, _) = &a.typedef {
                if source.is_none() {
                    source = Some((i, (**elem).clone()));
                }
            } else if matches!(a.typedef, Type::Integer(_)) && a.name == "pos" {
                pos = Some(i);
            }
        }
        match (source, pos) {
            (Some((si, elm)), Some(pi)) => Some((d_nr, si, pi, elm)),
            _ => None,
        }
    }

    /// Why the struct `d_nr` is NOT a cursor, spelled for the author — the diagnostic half of
    /// [`Self::cursor_shape`], asked when a `match` arm over a plain struct opens with a slice
    /// pattern, which only a vector or a cursor can wear.
    ///
    /// `cursor_shape` answers `None` for every struct that is not one, and the arm was then
    /// parsed as a STRUCT pattern: the `[` was "expect variant name", the first pass broke out
    /// silently and the run died on a brace it had never reached, so the author was told about
    /// a `}` and never about the field that disqualified the struct (loft#1410).  A `?` on the
    /// source or the position field is the case worth naming, because those two fields still
    /// read like a cursor's.
    pub(super) fn cursor_defect(&self, d_nr: u32) -> String {
        let attrs = self.data.def(d_nr).attributes();
        let field_of = |pick: &dyn Fn(&crate::data::Attribute) -> bool| {
            attrs
                .iter()
                .find(|a| !a.constant && pick(a))
                .map(|a| (a.name.clone(), a.typedef.source_name(&self.data)))
        };
        if field_of(&|a| matches!(a.typedef, Type::Vector(_, _))).is_none() {
            return match field_of(&|a| matches!(a.typedef.base(), Type::Vector(_, _))) {
                Some((name, tp)) => format!(
                    "its `{name}` field is `{tp}`, and a cursor reads from a plain `vector<…>`"
                ),
                None => "it has no `vector<…>` field for the pattern to read".to_string(),
            };
        }
        match field_of(&|a| a.name == "pos") {
            Some((_, tp)) => {
                format!("its `pos` field is `{tp}`, and a cursor's position must be an integer")
            }
            None => "it has no integer `pos` field, so nothing says where the pattern starts"
                .to_string(),
        }
    }

    /// @PLN35 PC1 — match over a CURSOR: prefix-consume its source from `pos`, advancing `cursor.pos`
    /// by the consumed count on a match.  Reads source + pos into temps, sets `match_cursor` so the
    /// slice machinery goes prefix-relative (`read_slice_elem` offsets by `pos`, the length gate is
    /// `pos + fixed <= len`), runs the normal vector-match over the source, then clears the mode.
    pub(super) fn parse_cursor_match(
        &mut self,
        subject: Value,
        cursor_def: u32,
        source_field: usize,
        pos_field: usize,
        elm_tp: &Type,
        code: &mut Value,
    ) -> Type {
        self.state_route("parse_cursor_match");
        // Use the subject's OWN var as the cursor — a struct is a DbRef, so advancing its `pos`
        // must reach the caller's cursor (same rule the struct-match path follows).  Copy only a
        // non-var subject (a temporary cursor's advance is then moot, which is fine).
        let (cursor_var, copy) = if let Value::Var(cv) = &subject {
            (*cv, false)
        } else {
            let t = self.create_unique("cursor", &Type::Reference(cursor_def, Deps::none()));
            self.vars.defined(t);
            (t, true)
        };
        // `cursor.src` is a vector living INSIDE the caller-owned cursor record, so the read
        // is a BORROWED view (Deps::frame1(cursor_var)), not an owned temporary. It must NOT
        // be freed: freeing it frees the cursor's whole record — a use-after-free that lets a
        // later allocation reuse the slot and silently corrupt the caller's cursor (surfaced
        // by an arm that returns a freshly-built struct then rebinds it). Mirrors the heap-
        // capture borrowed-VIEW path (skip_free + a borrow dep on the subject source).
        let borrowed_vec_tp = Type::Vector(Box::new(elm_tp.clone()), Deps::frame1(cursor_var));
        let source_var = self.create_unique("cursor_src", &borrowed_vec_tp);
        self.vars.defined(source_var);
        self.vars.set_skip_free(source_var);
        let pos_var = self.create_unique("cursor_pos", &self.count_type());
        self.vars.defined(pos_var);
        let read_source = self.get_field(cursor_def, source_field, Value::Var(cursor_var));
        let read_pos = self.get_field(cursor_def, pos_field, Value::Var(cursor_var));
        let mut setup = Vec::new();
        if copy {
            setup.push(v_set(cursor_var, subject));
        }
        setup.push(v_set(source_var, read_source));
        setup.push(v_set(pos_var, read_pos));
        self.match_cursor = Some((cursor_var, cursor_def, pos_field, pos_var));
        // @PLN35 PC5 — an OPTIONAL `farthest: integer` field is a monotonic high-water mark the
        // match maintains at every advance (opt-in; a plain `{ src, pos }` cursor has none).
        self.match_cursor_farthest = self.data.def(cursor_def).attributes().iter().position(|a| {
            !a.constant && matches!(a.typedef, Type::Integer(_)) && a.name == "farthest"
        });
        let mut match_code = Value::Null;
        let result_tp = self.parse_vector_match(
            Value::Var(source_var),
            &borrowed_vec_tp,
            false,
            &mut match_code,
        );
        self.match_cursor = None;
        self.match_cursor_farthest = None;
        setup.push(match_code);
        *code = v_block(setup, result_tp.clone(), "cursor match");
        result_tp
    }

    /// `f` parsed with no cursor mode (`@FR-P-Cursor`): a cursor match's mode belongs to its
    /// PATTERNS, so a guard or an arm body — where a `match` of its own may be written — is
    /// parsed outside it, and a nested cursor match sets and clears only its own (loft#2322).
    pub(super) fn outside_cursor_mode<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        let cursor = self.match_cursor.take();
        let farthest = self.match_cursor_farthest.take();
        let r = f(self);
        self.match_cursor = cursor;
        self.match_cursor_farthest = farthest;
        r
    }

    /// @PLN35 PC2 — is the upcoming slice element `name : rule`, where `rule` names a sub-rule
    /// FUNCTION (`n_<rule>` returning a struct)?  ONE save/revert look-ahead, mirroring
    /// `peek_scalar_type_capture`.  A variant name (`name : Variant`) has no `n_<...>` fn, so this
    /// stays disjoint from the sub-pattern path.  Returns `(name, fn_def_nr, return_type)`.
    pub(super) fn peek_subrule_capture(&mut self) -> Option<(String, u32, Type)> {
        let name = match &self.lexer.peek().has.clone() {
            LexItem::Identifier(id) if id != "_" => id.clone(),
            _ => return None,
        };
        let save = self.lexer.link();
        let mut result = None;
        self.lexer.cont(); // name
        if self.lexer.peek_token(":") {
            self.lexer.cont(); // `:`
            if let LexItem::Identifier(rule) = self.lexer.peek().has.clone() {
                let fn_nr = self.called_def(u16::MAX, &rule);
                // On the first pass a rule written further down the file is not defined yet.
                // A lower-case name that names nothing else cannot be a variant or a type here,
                // so it is read as that rule: the binding it makes must be the same variable
                // on both passes.
                if fn_nr == u32::MAX
                    && self.first_pass
                    && rule.starts_with(|c: char| c.is_ascii_lowercase())
                    && self.data.def_nr(&rule) == u32::MAX
                {
                    result = Some((name.clone(), u32::MAX, Type::Unknown(0)));
                }
                if fn_nr != u32::MAX {
                    // `@FR-N-Shape` — through the `?`: a sub-rule answers null for "no match",
                    // so `-> N?` is its honest declaration, and `@FR-N-Join` warns a `-> N` whose
                    // `_ => null` arm says otherwise.  The capture is bound only on
                    // the arm where the rule matched, so it is the non-null `N`.
                    // `@FR-P-Rule` — the rule answers its node, of whatever type: a record, or
                    // an index into an arena the cursor carries.
                    let ret = self.data.def(fn_nr).returned().base().clone();
                    if !matches!(ret, Type::Void | Type::Unknown(_) | Type::Never) {
                        result = Some((name, fn_nr, ret));
                    }
                }
            }
        }
        self.lexer.revert(save);
        result
    }

    /// `@FR-P-Rule` — is the upcoming slice element a sub-rule GROUP `( name : rule )` followed by
    /// `*`, `+` or `?`?  One look-ahead, put back.  `rule` is recognised as
    /// [`Self::peek_subrule_capture`] recognises it.  Returns the capture name, the rule, its
    /// answer type and the quantifier.
    pub(super) fn peek_subrule_group(&mut self) -> Option<(String, u32, Type, char)> {
        if !self.lexer.peek_token("(") {
            return None;
        }
        let save = self.lexer.link();
        self.lexer.cont(); // `(`
        let mut result = None;
        if let Some((name, fn_nr, ret_tp)) = self.peek_subrule_capture() {
            self.lexer.cont(); // name
            self.lexer.cont(); // `:`
            self.lexer.cont(); // rule
            if self.lexer.has_token(")") {
                let quant = ['*', '+', '?']
                    .into_iter()
                    .find(|q| self.lexer.peek_token(&q.to_string()));
                if let Some(q) = quant {
                    result = Some((name, fn_nr, ret_tp, q));
                }
            }
        }
        self.lexer.revert(save);
        result
    }

    /// `@FR-P-Rule` × `@FR-P-Rep` / `@FR-P-Opt` — a sub-rule group of a cursor pattern, `k`
    /// fixed elements after the current segment's base.  ANDed onto the arm's `cond`:
    ///
    /// - `(x: rule)?` binds `x: τ?` — the rule's answer, or null with the cursor unmoved;
    /// - `(xs: rule)*` / `+` binds `xs: vector<τ>` — the rule run while it answers, each answer
    ///   MOVED into `xs`, with an optional separator `*(Sep)` consumed between two answers and
    ///   given back when no answer follows it.  An answer that consumed nothing ends the run
    ///   without being taken, so a rule that can match empty cannot loop.  `+` asks for one.
    ///
    /// The next segment is read from where the group stopped (`seg`).  The capture and the
    /// temps are declared at the match's level (`prechain`), as a single sub-rule's are.
    pub(super) fn parse_subrule_group(
        &mut self,
        subject: &SliceSubject,
        group: &SubruleGroup,
        k: usize,
        consumed: bool,
        cond: &mut Option<Value>,
        prechain: &mut Vec<Value>,
    ) {
        let Some((cursor_var, cursor_def, pos_field, base)) = self.match_cursor else {
            return;
        };
        let SubruleGroup {
            name,
            fn_nr,
            ret_tp,
            quant,
        } = group;
        let (fn_nr, quant) = (*fn_nr, *quant);
        let elm_tp = subject.elm_tp;
        self.lexer.token("(");
        self.lexer.has_identifier(); // name
        self.lexer.token(":");
        let site = self.lexer.peek().position;
        self.lexer.has_identifier(); // rule
        self.lexer.token(")");
        self.lexer.cont(); // the quantifier
        let sep = if quant == '?' {
            None
        } else if let Some((e_nr, _)) = self.pattern_variant_enum(elm_tp) {
            self.parse_repetition_separator(e_nr)
        } else {
            None
        };
        if !self.first_pass && self.context != u32::MAX {
            let consuming = consumed || self.cursor_consumed.contains(&cursor_var);
            self.subrule_edges
                .push((self.context, fn_nr, site, consuming));
        }
        self.slice_subrule = true;
        let seg = self.create_unique("cursor_seg", &self.count_type());
        self.vars.defined(seg);
        prechain.push(v_set(seg, Value::Int(0)));
        let start = self.conv_op(
            "+",
            Value::Var(base),
            Value::Int(k as i32),
            self.count_type(),
            self.count_type(),
        );
        let cursor_tp = self.vars.tp(cursor_var).clone();
        let mut call = Value::Null;
        if fn_nr != u32::MAX {
            self.call_nr(
                &mut call,
                fn_nr,
                &[Value::Var(cursor_var)],
                &[cursor_tp],
                false,
                &[],
                None,
            );
        }
        let mut ops = vec![v_set(seg, start)];
        if quant == '?' {
            // A rule not defined yet (the first pass) has no type to wrap: the binding stays
            // unknown, as a single sub-rule's does, so the second pass can settle it.
            let opt_tp = if fn_nr == u32::MAX {
                Type::Unknown(0)
            } else {
                Type::optional(ret_tp.clone())
            };
            let x = self.pattern_binding(name, &opt_tp);
            self.vars.defined(x);
            let none = self.null_value(ret_tp);
            prechain.push(v_set(x, none));
            let set_pos = self.set_field(
                cursor_def,
                pos_field,
                0,
                Value::Var(cursor_var),
                Value::Var(seg),
            );
            ops.push(set_pos);
            ops.push(v_set(x, call));
            let present = self.subrule_present(fn_nr, x, ret_tp);
            let now = self.get_field(cursor_def, pos_field, Value::Var(cursor_var));
            ops.push(v_if(present, v_set(seg, now), Value::Null));
            ops.push(Value::Boolean(true));
        } else {
            let run = self.subrule_run(subject, group, call, sep.as_ref(), seg, prechain);
            ops.extend(run);
        }
        let test = v_block(ops, Type::Boolean, "sub-rule group");
        *cond = Some(match cond.take() {
            Some(c) => v_if(c, test, Value::Boolean(false)),
            None => test,
        });
        self.match_cursor = Some((cursor_var, cursor_def, pos_field, seg));
    }

    /// `OpFreeRefIfDistinct(r, null)`: the free of a never-free local the code generator keeps
    /// (a plain `OpFreeRef` of one is dropped), a no-op where `r` is null.
    fn free_unless_null(&mut self, r: u16) -> Value {
        let null = self.cl("OpNullRefSentinel", &[]);
        self.cl("OpFreeRefIfDistinct", &[Value::Var(r), null])
    }

    /// The run of `(xs: rule)*` / `+` ([`Self::parse_subrule_group`]): `xs` declared and
    /// minted at the match's level, then the loop that calls the rule from `seg`, takes the
    /// separator between two answers, moves each answer that consumed something into `xs` and
    /// moves `seg` past it.  The ops end with the group's test: true, or `len(xs) > 0` for `+`.
    fn subrule_run(
        &mut self,
        subject: &SliceSubject,
        group: &SubruleGroup,
        call: Value,
        sep: Option<&SepSpec>,
        seg: u16,
        prechain: &mut Vec<Value>,
    ) -> Vec<Value> {
        let Some((cursor_var, cursor_def, pos_field, _)) = self.match_cursor else {
            return Vec::new();
        };
        let (name, fn_nr, ret_tp, quant) = (&group.name, group.fn_nr, &group.ret_tp, group.quant);
        let mut ops = Vec::new();
        let vec_tp = if fn_nr == u32::MAX {
            Type::Unknown(0)
        } else {
            Type::Vector(Box::new(ret_tp.clone()), Deps::none())
        };
        let xs = self.pattern_binding(name, &vec_tp);
        self.vars.defined(xs);
        if fn_nr == u32::MAX {
            // The first pass, before the rule is defined: the binding exists, the run does not.
            ops.push(Value::Boolean(true));
            return ops;
        }
        prechain.extend(self.vector_db(ret_tp, xs));
        let r = self.create_unique("rule_x", ret_tp);
        self.vars.defined(r);
        let held = matches!(
            ret_tp.base(),
            Type::Reference(_, _) | Type::Enum(_, true, _) | Type::Vector(_, _)
        );
        if held {
            // `r` hands its record over to `xs` (the copy below frees r's store), so its
            // own scope end releases nothing.
            self.vars.set_skip_free(r);
        }
        prechain.push(v_set(r, self.null_value(ret_tp)));
        let ed_nr = self.data.type_def_nr(ret_tp);
        let elm = self.create_unique("rule_elm", &Type::Reference(ed_nr, Deps::none()));
        self.vars.defined(elm);
        self.vars.set_skip_free(elm);
        let mut append = self.append_element_ops(xs, ret_tp, elm, Value::Var(r));
        // `@FR-O-Move` — the copy into `xs` frees the rule's answer only where it is the rule's
        // own.  A rule whose answer is always a store it made (no borrowed return) has the copy
        // free it; one that may answer a record of an argument (`p.nodes[0]`) has its answer
        // released after the copy only where it names none of the arguments' stores — the
        // witnesses the copy compares the answer's store against (`protectable_ref_args`) — since
        // the backends differ on whether a borrowed answer bound to `r` is that record or a copy
        // of it.  Freeing a borrowed answer released the caller's whole store.
        // `LOFT_NO_SUBRULE_OWNED_ANSWER=1` frees every answer through the copy, as before.
        let old_way = crate::env_once!(std::env::var_os("LOFT_NO_SUBRULE_OWNED_ANSWER").is_some());
        let owned = held && (!self.data.def(fn_nr).returns_borrowed_view() || old_way);
        if owned {
            let copy_d = self.data.def_nr("OpCopyRecord");
            for op in &mut append {
                if let Value::Call(d, args) = op.unspan_mut()
                    && *d == copy_d
                    && let Some(Value::Int(tp)) = args.get_mut(2).map(Value::unspan_mut)
                {
                    *tp |= i32::from(crate::keys::COPY_FREE_SOURCE);
                }
            }
        }
        // The release of an answer the copy did not free: unguarded for an owned answer, and
        // guarded by each witness for a borrowing rule whose arguments the bracket can name.
        let release = if owned {
            Some(self.free_unless_null(r))
        } else if held {
            let (witnesses, covers_all) =
                crate::use_analysis::protectable_ref_args(&self.data, self.context, &call);
            covers_all.then(|| {
                let mut free = self.free_unless_null(r);
                for w in witnesses.iter().rev() {
                    let distinct = self.cl("OpDistinctStore", &[Value::Var(r), Value::Var(*w)]);
                    free = v_if(distinct, free, Value::Null);
                }
                free
            })
        } else {
            None
        };
        let mut body = Vec::new();
        body.push(self.subrule_separator_step(subject, sep, xs, seg));
        body.push(v_set(r, call));
        let present = self.subrule_present(fn_nr, r, ret_tp);
        let now = self.get_field(cursor_def, pos_field, Value::Var(cursor_var));
        let moved = self.conv_op(
            "<",
            Value::Var(seg),
            now,
            self.count_type(),
            self.count_type(),
        );
        let taken = v_if(present, moved, Value::Boolean(false));
        // An answer that consumed nothing stops the run without reaching the copy: released
        // here as after the copy (a no-op on the null answer).  `LOFT_NO_SUBRULE_STOP_FREE=1`
        // leaves it, as before.
        let stop_free = !crate::env_once!(std::env::var_os("LOFT_NO_SUBRULE_STOP_FREE").is_some());
        let stop = match &release {
            Some(free) if stop_free => Value::Insert(vec![free.clone(), Value::Break(0)]),
            _ => Value::Break(0),
        };
        body.push(v_if(taken, Value::Null, stop));
        body.extend(append);
        if !owned && let Some(free) = release {
            body.push(free);
        }
        let now = self.get_field(cursor_def, pos_field, Value::Var(cursor_var));
        body.push(v_set(seg, now));
        ops.push(v_loop(body, "sub-rule run"));
        if quant == '+' {
            let taken = self.cl("OpLengthVector", &[Value::Var(xs)]);
            ops.push(self.conv_op(
                "<",
                Value::Int(0),
                taken,
                self.count_type(),
                self.count_type(),
            ));
        } else {
            ops.push(Value::Boolean(true));
        }
        ops
    }

    /// The step before each call of a run ([`Self::subrule_run`]): with a separator `*(Sep)`,
    /// the separator between two answers is consumed when present and the run ends when it is
    /// not; before the first answer, and with no separator, the cursor is set to `seg`.
    fn subrule_separator_step(
        &mut self,
        subject: &SliceSubject,
        sep: Option<&SepSpec>,
        xs: u16,
        seg: u16,
    ) -> Value {
        let Some((cursor_var, cursor_def, pos_field, _)) = self.match_cursor else {
            return Value::Null;
        };
        let set_here = self.set_field(
            cursor_def,
            pos_field,
            0,
            Value::Var(cursor_var),
            Value::Var(seg),
        );
        let Some(sep) = sep else {
            return set_here;
        };
        let SliceSubject {
            v,
            elm_tp,
            elm_size,
            ..
        } = *subject;
        let taken = self.cl("OpLengthVector", &[Value::Var(xs)]);
        let some = self.conv_op(
            "<",
            Value::Int(0),
            taken,
            self.count_type(),
            self.count_type(),
        );
        let len_c = self.cursor_len(v);
        let room = self.conv_op(
            "<",
            Value::Var(seg),
            len_c,
            self.count_type(),
            self.count_type(),
        );
        let at_sep = self.sep_match_cond(sep, v, elm_size, elm_tp, Value::Var(seg));
        let is_sep = v_if(room, at_sep, Value::Boolean(false));
        let past = self.conv_op(
            "+",
            Value::Var(seg),
            Value::Int(1),
            self.count_type(),
            self.count_type(),
        );
        let set_past = self.set_field(cursor_def, pos_field, 0, Value::Var(cursor_var), past);
        v_if(some, v_if(is_sep, set_past, Value::Break(0)), set_here)
    }

    /// `@FR-P-Rule` — "the rule answered": a record's `!= null` against the null-ref sentinel
    /// (`OpRefIsNull` tests the store_nr sentinel and misreads a fn-returned null struct on the
    /// interpreter), any other node type's `!= null`.  A rule not defined yet (the first
    /// pass) has no type to test.
    fn subrule_present(&mut self, fn_nr: u32, var: u16, ret_tp: &Type) -> Value {
        if fn_nr == u32::MAX {
            Value::Boolean(true)
        } else if matches!(ret_tp.base(), Type::Reference(..)) {
            // A rule answering `S?` stores its record as `S` does (`@FR-N-Shape`).
            let sentinel = self.cl("OpNullRefSentinel", &[]);
            self.cl("OpNeRef", &[Value::Var(var), sentinel])
        } else if let Some(test) = self.null_test(Value::Var(var), ret_tp, true) {
            // `!= null`, never the value's truth: a rule answering 0 (an arena index, a
            // position) answered (`@FR-P-Rule`).
            test
        } else {
            self.coalesce_not_null(&Value::Var(var), ret_tp)
        }
    }

    /// `@FR-P-Rule` — the fixed elements of the current cursor segment, tested and bound before
    /// a sub-rule ends it: the length gate `base + k <= len`, then each element's condition in
    /// order, ANDed onto `cond`; the bare names bind from `base + i`.  Their reads use the
    /// segment's base, which the next segment replaces, so they are emitted now.
    #[expect(
        clippy::too_many_arguments,
        reason = "the slice pattern's own state, threaded"
    )]
    pub(super) fn flush_cursor_segment(
        &mut self,
        subject: &SliceSubject,
        head: &mut [String],
        seg_start: usize,
        cond: &mut Option<Value>,
        elem_conds: &mut Vec<Value>,
        conds_at_entry: usize,
        bindings: &mut Vec<Value>,
    ) {
        let Some((_, _, _, base)) = self.match_cursor else {
            return;
        };
        let k = (head.len() - seg_start) as i32;
        let SliceSubject {
            v,
            elm_tp,
            elm_size,
            borrow_src,
        } = *subject;
        if k > 0 {
            let need = self.conv_op(
                "+",
                Value::Var(base),
                Value::Int(k),
                self.count_type(),
                self.count_type(),
            );
            let len_call = self.cursor_len(v);
            let ispec = Type::Integer(IntegerSpec {
                min: 0,
                max: 0,
                not_null: false,
                forced_size: None,
            });
            let mut gate = Value::Null;
            self.call_op(&mut gate, "<=", &[need, len_call], &[ispec.clone(), ispec]);
            *cond = Some(match cond.take() {
                Some(c) => v_if(c, gate, Value::Boolean(false)),
                None => gate,
            });
        }
        for ec in elem_conds.drain(conds_at_entry..) {
            *cond = Some(match cond.take() {
                Some(c) => v_if(c, ec, Value::Boolean(false)),
                None => ec,
            });
        }
        for (i, name) in head.iter_mut().enumerate().skip(seg_start) {
            if name == "_" {
                continue;
            }
            let bind_nr = self.pattern_binding(name, elm_tp);
            self.vars.defined(bind_nr);
            let at = Value::Int((i - seg_start) as i32);
            let val = self.read_slice_elem(v, elm_size, elm_tp, at);
            bindings.push(v_set(bind_nr, val));
            self.mark_slice_element_view(bind_nr, elm_tp, borrow_src);
            *name = "_".to_string();
        }
    }

    /// `@FR-P-Rule` — a sub-rule element `name: rule` of a cursor pattern, `k` fixed elements
    /// after the current segment's base.  ANDed onto the arm's `cond` it is
    /// `{ cursor.pos = base + k; name = rule(cursor); if name != null { seg = cursor.pos; true }
    /// else { false } }`: the rule runs only when everything before it matched, in arm order
    /// (`(P-Alt)`), and the next segment is read from `seg`.  `name` and `seg` are declared at
    /// the match's level (`prechain`), because the arm body reads them and a binding first made
    /// inside a condition is scoped to it on native.  The arm restores the cursor when it fails
    /// (`parse_slice_pattern`).  `consumed` says a fixed element of this pattern precedes the
    /// call, which makes its edge a consuming one for the termination check.
    #[expect(
        clippy::too_many_arguments,
        reason = "the slice pattern's own state, threaded"
    )]
    pub(super) fn parse_subrule_slice_element(
        &mut self,
        name: &str,
        fn_nr: u32,
        ret_tp: &Type,
        k: usize,
        consumed: bool,
        cond: &mut Option<Value>,
        prechain: &mut Vec<Value>,
    ) {
        let Some((cursor_var, cursor_def, pos_field, base)) = self.match_cursor else {
            return;
        };
        // Re-read `name : rule` (the peek reverted).
        self.lexer.has_identifier(); // name
        self.lexer.token(":");
        // @PLN35 PC3 — record the edge (enclosing rule -> invoked rule) at the invocation site for
        // the post-parse termination pass; it is a consuming edge when a token is taken before
        // the call, in this pattern or by the arm whose body holds this match.
        let site = self.lexer.peek().position;
        self.lexer.has_identifier(); // rule
        if !self.first_pass && self.context != u32::MAX {
            let consuming = consumed || self.cursor_consumed.contains(&cursor_var);
            self.subrule_edges
                .push((self.context, fn_nr, site, consuming));
        }
        self.slice_subrule = true;
        let name_var = self.pattern_binding(name, ret_tp);
        self.vars.defined(name_var);
        let seg = self.create_unique("cursor_seg", &self.count_type());
        self.vars.defined(seg);
        let none = self.null_value(ret_tp);
        prechain.push(v_set(name_var, none));
        prechain.push(v_set(seg, Value::Int(0)));
        let at = self.conv_op(
            "+",
            Value::Var(base),
            Value::Int(k as i32),
            self.count_type(),
            self.count_type(),
        );
        let set_pos = self.set_field(cursor_def, pos_field, 0, Value::Var(cursor_var), at);
        let cursor_tp = self.vars.tp(cursor_var).clone();
        let mut call = Value::Null;
        if fn_nr != u32::MAX {
            self.call_nr(
                &mut call,
                fn_nr,
                &[Value::Var(cursor_var)],
                &[cursor_tp],
                false,
                &[],
                None,
            );
        }
        let present = self.subrule_present(fn_nr, name_var, ret_tp);
        let now = self.get_field(cursor_def, pos_field, Value::Var(cursor_var));
        let matched = v_block(
            vec![v_set(seg, now), Value::Boolean(true)],
            Type::Boolean,
            "sub-rule matched",
        );
        let step = v_block(
            vec![
                set_pos,
                v_set(name_var, call),
                v_if(present, matched, Value::Boolean(false)),
            ],
            Type::Boolean,
            "sub-rule",
        );
        *cond = Some(match cond.take() {
            Some(c) => v_if(c, step, Value::Boolean(false)),
            None => step,
        });
        self.match_cursor = Some((cursor_var, cursor_def, pos_field, seg));
    }

    /// @PLN35 PC3+PC4 — well-formedness pass over the sub-rule invocation graph, run post-parse over
    /// the edges recorded on pass 2.  **PC3 (termination):** every PC2 invocation `[ name: rule ]` is
    /// a WHOLE pattern, so the sub-rule runs at cursor position 0 (nothing consumed) and its call is
    /// hoisted unconditionally — a CYCLE therefore recurses forever (no base-case arm can intervene),
    /// so reject any cycle as left recursion.  **PC4 (purity):** an invoked sub-rule must be pure —
    /// the hoisted, possibly-backtracked call makes any observable side effect leak.
    pub(crate) fn check_subrule_wellformedness(&mut self) {
        // Drain the edges so a re-parse (REPL / multiple files) starts fresh.
        let edges = std::mem::take(&mut self.subrule_edges);
        if edges.is_empty() {
            return;
        }
        let mut adj: std::collections::HashMap<u32, Vec<(u32, crate::lexer::Position)>> =
            std::collections::HashMap::new();
        // `@FR-P-Rule` — only an edge that can run before any token is consumed can recurse
        // without progress; a consuming edge ends a cycle's danger.
        for (from, to, pos, consuming) in &edges {
            if !consuming {
                adj.entry(*from).or_default().push((*to, *pos));
            }
        }
        let cycles = Self::find_subrule_cycles(&adj);
        for (site, cycle) in &cycles {
            let path = cycle
                .iter()
                .map(|nr| Self::rule_display_name(&self.data, *nr))
                .collect::<Vec<_>>()
                .join(" -> ");
            let head = Self::rule_display_name(&self.data, cycle[0]);
            diagnostic_at!(
                self.lexer,
                site,
                Level::Error,
                "sub-rule `{head}` is left-recursive ({path}): a cursor `match` invokes a sub-rule \
                 before consuming any input, so this cycle would recurse forever"
            );
        }
        // @PLN35 PC4, `@FR-WF-Pure` — an invoked sub-rule must be PURE: a cursor `match` hoists its call
        // unconditionally (so it runs even when the arm is not taken) and may backtrack over it, so
        // an observable side effect (I/O, host mutation, prng) would leak.  Skip callees already in
        // a rejected cycle (that error stands).  One report per impure callee.
        let in_cycle: HashSet<u32> = cycles.iter().flat_map(|(_, c)| c.iter().copied()).collect();
        let mut checked: HashSet<u32> = HashSet::new();
        for (_from, callee, site, _) in &edges {
            if in_cycle.contains(callee) || !checked.insert(*callee) {
                continue;
            }
            if !crate::scopes::sub_rule_is_pure(&self.data, *callee) {
                let name = Self::rule_display_name(&self.data, *callee);
                diagnostic_at!(
                    self.lexer,
                    site,
                    Level::Error,
                    "sub-rule `{name}` is not pure — a cursor `match` may invoke it speculatively \
                     (even when its arm is not taken) and backtrack over it, so its side effects \
                     would be observable; a sub-rule must only advance the cursor and return (no \
                     I/O, host mutation, or randomness)"
                );
            }
        }
    }
    /// `@FR-H-RefHome`, `@FR-H-Removed` — a null written into a referenced home local: each
    /// reference that still names its record is set to null before the null frees its store.
    fn insert_home_removals(&mut self, removals: &[crate::scopes::HomeRemoval]) {
        let mut removing: Vec<u32> = removals
            .iter()
            .map(|r| r.d_nr)
            .filter(|&d| !self.data.body(d).variables.done)
            .collect();
        removing.sort_unstable();
        removing.dedup();
        for d in removing {
            let here: Vec<&crate::scopes::HomeRemoval> =
                removals.iter().filter(|r| r.d_nr == d).collect();
            let mut code = std::mem::replace(&mut self.data.bodies[d as usize].code, Value::Null);
            crate::scopes::insert_home_removals(&self.data, &mut code, &here);
            self.data.bodies[d as usize].code = code;
        }
    }

    /// Refuse container reshapes while a `&` reference into the container is still live
    /// (`@FR-B-Ref-Reshape`).
    ///
    /// Runs post-parse after pass 2, like [`Self::check_subrule_wellformedness`], because
    /// inspecting a callee's body (*"does it remove from `&` parameter k?"*) requires all
    /// definitions in the file to be parsed. Runs once on the program parse so stdlib
    /// definitions are not checked twice.
    ///
    /// Delegates the analysis to [`crate::scopes::reshape_refusals`] and emits its findings
    /// on `self.lexer`. Passes `self.database` alongside `self.data` so `Stores::field_position`
    /// can match field-number growths against byte-offset views using the struct layouts
    /// registered during declaration (`u16::MAX` when unknown).
    ///
    /// @C191 — first a `&` element link is bound again after each append it follows
    /// (`scopes::link_reaim`), so the refusal reads the re-bound body.
    pub(crate) fn check_reshape_under_reference(&mut self) {
        // `@FR-E-Place` — the form of each write to a linked group, now that what moves a list is known.
        crate::scopes::choose_group_writes(&mut self.data, &self.database);
        // And what a written place names after such a move.
        self.place_captured_writes();
        self.follow_written_places();
        // `@FR-L-CapOwn` — a closure a call writes to its `&` parameter is a bind here: what is
        // refused below, and the scope pass, read whose closure each name holds.
        crate::scopes::bind_written(&mut self.data);
        // One a call may replace is released where the callee writes.
        crate::scopes::release_written(&mut self.data);
        // `@FR-E-Place-Held` — an element of a called link's list, handed to a function that moves the
        // list, is a copy (`scopes::link_keep`).
        crate::timeout::checkpoint_phase("parse/reshape-refusals/called-links");
        crate::scopes::keep_called_links(&mut self.data, &self.database);
        let forms = crate::scopes::by_index_forms(&mut self.data, &self.database);
        crate::timeout::checkpoint_phase("parse/reshape-refusals/element-links");
        crate::scopes::reaim_element_links(&mut self.data, &self.database);
        // `@FR-P-Cap-View` — a capture read after its place got a new value moves to a copy in
        // front of that value (`scopes::capture_keep`).
        crate::timeout::checkpoint_phase("parse/reshape-refusals/capture-keeps");
        crate::scopes::keep_captures(&mut self.data, &mut self.database);
        crate::timeout::checkpoint_phase("parse/reshape-refusals/withdraw-by-index");
        crate::scopes::withdraw_by_index(&mut self.data, &self.database, &forms);
        // `@FR-H-View-Drop` — the parse unit is finished, so what every fn field's closure
        // record holds is known: a struct whose closure adopted a store owns a droppable
        // (`Data::owns_droppable`), and a copy of one this walk sees is refused.  Asked before
        // `synth_drop_cascades` settled the fields, such a struct read as owning nothing and
        // its copy shared the closure's store, freed by both (loft#2879).
        // `LOFT_NO_SETTLED_REFUSAL=1` asks the unsettled answer again.
        if !crate::env_once!(std::env::var_os("LOFT_NO_SETTLED_REFUSAL").is_some()) {
            self.data.fn_fields_settled = self.data.definitions();
        }
        self.refuse_reshape_under_reference();
    }

    fn refuse_reshape_under_reference(&mut self) {
        crate::timeout::checkpoint_phase("parse/reshape-refusals/growth");
        // The parser's own refusal names the local the arm assigns; this one the ways round it.
        let mut refused = if self.lexer.diagnostics().level() < Level::Error {
            crate::scopes::arm_write_refusals(&mut self.data)
        } else {
            Vec::new()
        };
        refused.extend(crate::scopes::reshape_refusals(&self.data, &self.database));
        for r in refused {
            let pos = crate::lexer::Position {
                file: crate::lexer::intern_file(&r.file),
                line: r.line,
                pos: 1,
            };
            diagnostic_at!(self.lexer, &pos, Level::Error, "{}", r.message);
        }
        self.refuse_stored_reference_homes();
    }

    /// Marks the locals a stored reference names, and among them the homes: those that hold a copy of
    /// a place (`@FR-H-RefSet`).  A body the scope pass has done is left alone.
    fn mark_named(&mut self, named: &[(u32, u16)], copies: &[(u32, u16)]) {
        for &(d, v) in named {
            if !self.data.body(d).variables.done {
                self.data.bodies[d as usize].variables.mark_ref_named(v);
            }
        }
        for &(d, v) in copies {
            if !self.data.body(d).variables.done {
                self.data.bodies[d as usize].variables.mark_ref_home(v);
            }
        }
    }

    /// `@FR-H-RefHome` — a stored reference whose holder outlives the record it names.  Asked
    /// once every body is parsed, for the same reason as the reshape refusals: a callee's half
    /// (which arguments it links) is only complete then.  A home that can move out to the
    /// holder's block does, before the scope pass scopes it; a body that pass already scoped
    /// was judged when it was fresh.
    fn refuse_stored_reference_homes(&mut self) {
        crate::timeout::checkpoint_phase("parse/reshape-refusals/reference-homes");
        let found = crate::scopes::stored_reference_homes(&self.data, &self.database);
        for r in found.refusals {
            let pos = crate::lexer::Position {
                file: crate::lexer::intern_file(&r.file),
                line: r.line,
                pos: 1,
            };
            diagnostic_at!(self.lexer, &pos, Level::Error, "{}", r.message);
        }
        let mut placing: Vec<u32> = found
            .places
            .iter()
            .map(|p| p.d_nr)
            .filter(|&d| !self.data.body(d).variables.done)
            .collect();
        placing.sort_unstable();
        placing.dedup();
        // Looked up only when something is placed: a program without stored references
        // pays nothing here.
        let ops = (!placing.is_empty()).then(|| crate::scopes::PlaceOps {
            set_db_ref: self.data.def_nr("OpSetDbRef"),
            database: self.data.def_nr("OpDatabase"),
            place_record: self.data.def_nr("OpPlaceRecord"),
        });
        for d in placing {
            // `@FR-H-RefHome` — a literal or call result written into a holder that outlives
            // it is built in the holder's store, by a fresh variable that borrows the holder.
            let def_body = &mut self.data.bodies[d as usize];
            let mut here = Vec::new();
            for p in found.places.iter().filter(|p| p.d_nr == d) {
                if here
                    .iter()
                    .any(|(o, _, _): &(&crate::scopes::Place, u16, Type)| {
                        o.site == p.site || (p.own && o.own && o.home == p.home)
                    })
                {
                    continue;
                }
                let tp = crate::scopes::borrowing(def_body.variables.tp(p.home), p.host);
                if p.own {
                    // The local itself borrows the holder's store: no free is emitted for it.
                    def_body.variables.set_type(p.home, tp.clone());
                    here.push((p, p.home, tp));
                    continue;
                }
                let fresh = def_body.variables.copy_variable(p.home);
                // Its own name: the native backend names a local by it, and a second
                // `__ref_p2_1` would shadow the temporary the exit frees.
                def_body
                    .variables
                    .rename(fresh, &format!("__place_{fresh}"));
                def_body.variables.set_type(fresh, tp.clone());
                here.push((p, fresh, tp));
            }
            if let Some(ops) = &ops {
                crate::scopes::apply_places(
                    &mut def_body.variables,
                    &mut def_body.code,
                    &here,
                    ops,
                );
            }
        }
        self.mark_named(&found.named, &found.copies);
        for e in &found.evacuations {
            if self.data.body(e.d_nr).variables.done {
                continue;
            }
            // `@FR-H-RefHome` — a record a parameter's reference names is copied out of its
            // home before the home's store is freed; the store stays the home's own.
            let def_body = &mut self.data.bodies[e.d_nr as usize];
            for &owner in &e.owners {
                def_body.variables.mark_ref_home(owner);
                def_body
                    .variables
                    .add_ref_evacuation(e.holder, e.fld, owner, e.tp);
            }
        }
        self.insert_home_removals(&found.removals);
        let mut fresh: Vec<u32> = found
            .hoists
            .iter()
            .map(|h| h.d_nr)
            .filter(|&d| !self.data.body(d).variables.done)
            .collect();
        fresh.sort_unstable();
        fresh.dedup();
        for d in fresh {
            // Outermost holder first: an enclosing block's number is below its inner blocks'.
            let mut here: Vec<&crate::scopes::Hoist> =
                found.hoists.iter().filter(|h| h.d_nr == d).collect();
            here.sort_by_key(|h| h.block);
            let def_body = &mut self.data.bodies[d as usize];
            for h in &here {
                def_body.variables.mark_ref_home(h.owner);
            }
            let mut inserts: Vec<&crate::scopes::Hoist> = Vec::new();
            for h in here.into_iter().filter(|h| h.insert) {
                if !inserts.iter().any(|o| o.owner == h.owner) {
                    inserts.push(h);
                }
            }
            crate::scopes::insert_hoists(&mut def_body.code, &inserts);
        }
        // Last: what comes before counts the blocks and the statements the walk saw.
        self.keep_named_answers(&found.named);
    }

    /// `@FR-H-RefHome` — see [`crate::scopes::keep_answers`].
    fn keep_named_answers(&mut self, named: &[(u32, u16)]) {
        if !crate::keys::kept_answer() {
            return;
        }
        let mut bodies: Vec<u32> = named.iter().map(|&(d, _)| d).collect();
        bodies.sort_unstable();
        bodies.dedup();
        for d in bodies {
            if self.data.body(d).variables.done {
                continue;
            }
            let here: Vec<u16> = named
                .iter()
                .filter_map(|&(of, v)| (of == d).then_some(v))
                .collect();
            let def_body = self.data.body(d);
            let first = def_body.variables.count();
            let mut code = def_body.code.clone();
            let kept = crate::scopes::keep_answers(
                &self.data,
                &def_body.variables,
                &mut code,
                &here,
                first,
            );
            let def_body = &mut self.data.bodies[d as usize];
            for (answer, tp) in (first..).zip(&kept.answers) {
                let vars = &mut def_body.variables;
                let made = vars.add_temp_var(&format!("__answer_{answer}"), tp);
                debug_assert_eq!(made, answer);
                vars.mark_ref_home(made);
            }
            for v in kept.lasting {
                def_body.variables.mark_ref_home(v);
            }
            def_body.code = code;
        }
    }

    /// The user-facing name of a rule fn (`n_expr` -> `expr`).
    fn rule_display_name(data: &crate::data::Data, nr: u32) -> String {
        let n = data.def(nr).name();
        n.strip_prefix("n_").unwrap_or(n).to_string()
    }

    /// DFS the sub-rule graph; return one `(site, cycle-path)` per distinct back-edge.  `cycle` is
    /// the closed node sequence `callee … node callee`; `site` the invocation position closing it.
    /// Nodes visited in sorted order for a deterministic report.
    fn find_subrule_cycles(
        adj: &std::collections::HashMap<u32, Vec<(u32, crate::lexer::Position)>>,
    ) -> Vec<(crate::lexer::Position, Vec<u32>)> {
        let mut color: std::collections::HashMap<u32, u8> = std::collections::HashMap::new();
        let mut reported: HashSet<(u32, u32)> = HashSet::new();
        let mut out: Vec<(crate::lexer::Position, Vec<u32>)> = Vec::new();
        let mut nodes: Vec<u32> = adj.keys().copied().collect();
        nodes.sort_unstable();
        for start in nodes {
            if color.get(&start).copied().unwrap_or(0) == 0 {
                Self::dfs_subrule(
                    start,
                    adj,
                    &mut color,
                    &mut Vec::new(),
                    &mut reported,
                    &mut out,
                );
            }
        }
        out
    }

    fn dfs_subrule(
        node: u32,
        adj: &std::collections::HashMap<u32, Vec<(u32, crate::lexer::Position)>>,
        color: &mut std::collections::HashMap<u32, u8>,
        path: &mut Vec<u32>,
        reported: &mut HashSet<(u32, u32)>,
        out: &mut Vec<(crate::lexer::Position, Vec<u32>)>,
    ) {
        color.insert(node, 1); // gray = on the current DFS path
        path.push(node);
        if let Some(edges) = adj.get(&node) {
            for (callee, pos) in edges {
                match color.get(callee).copied().unwrap_or(0) {
                    1 => {
                        // back-edge into a node on the path — a cycle
                        if reported.insert((node, *callee)) {
                            let idx = path.iter().position(|x| x == callee).unwrap_or(0);
                            let mut cycle = path[idx..].to_vec();
                            cycle.push(*callee);
                            out.push((*pos, cycle));
                        }
                    }
                    0 => Self::dfs_subrule(*callee, adj, color, path, reported, out),
                    _ => {}
                }
            }
        }
        path.pop();
        color.insert(node, 2); // black = fully explored
    }
}
