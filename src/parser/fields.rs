// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent)

use super::{
    DefType, Level, Parser, Parts, Position, Type, Value, diagnostic_format, v_block, v_if, v_set,
};

// Field access, indexing, and iterator operations.

/// The member lists of the tuple literals `code` ends in, one per arm of a branch.
fn literal_tails<'a>(code: &'a Value, out: &mut Vec<&'a [Value]>) {
    match code.unspan() {
        Value::Tuple(items) => out.push(items),
        Value::Block(b) if b.name != "tuple_unbox" => {
            if let Some(last) = b.operators.last() {
                literal_tails(last, out);
            }
        }
        Value::Insert(ops) => {
            if let Some(last) = ops.last() {
                literal_tails(last, out);
            }
        }
        Value::If(_, then, other) => {
            literal_tails(then, out);
            literal_tails(other, out);
        }
        _ => {}
    }
}

/// The stores the member copy `item` was made in, read off the copy itself: an instance of a generic
/// carries the copies of its template, with types that name no owner (loft#3130).
fn copy_backing(item: &Value, out: &mut Vec<u16>) {
    let Value::Block(b) = item.unspan() else {
        return;
    };
    if b.name != "tuple_member_copy" {
        return;
    }
    match b.operators.last().map(Value::unspan) {
        Some(Value::Var(o)) => out.push(*o),
        Some(Value::Tuple(items)) => items.iter().for_each(|i| copy_backing(i, out)),
        _ => {}
    }
}

/// What the copy a block hands on for its own local (`{ w = (L { … }, 5); w }`,
/// `Parser::block_result`) was made in, for member `i` of the tuple `code` answers.
fn copied_member_owners(code: &Value, i: usize, out: &mut Vec<u16>) {
    match code.unspan() {
        Value::Block(b) if b.name == "tuple_member_copy" => {
            if let Type::Tuple(elems) = b.result.base()
                && let Some(e) = elems.get(i)
            {
                let named = e.depend();
                if named.is_empty()
                    && !crate::env_once!(crate::keys::env_set("LOFT_NO_NESTED_MEMBER_OWNER"))
                    && let Some(Value::Tuple(items)) = b.operators.last().map(Value::unspan)
                    && let Some(item) = items.get(i)
                {
                    copy_backing(item, out);
                }
                out.extend(named);
            }
        }
        Value::Block(b) if b.name != "tuple_unbox" => {
            if let Some(last) = b.operators.last() {
                copied_member_owners(last, i, out);
            }
        }
        Value::If(_, then, other) => {
            copied_member_owners(then, i, out);
            copied_member_owners(other, i, out);
        }
        _ => {}
    }
}

/// `@FR-H-FreeTwice` — what a LIST member `i` (`tp`) of the tuple `code` answers from behind a
/// block or a branch was built in: its buffer releases it, so a holder of the tuple borrows
/// (`v = [if c { ([4], 5) } else { … }]`).  A record's work-ref hands its record over instead
/// (`scopes::tuple_call_mints`).
fn built_member_owners(code: &Value, i: usize, tp: &Type, out: &mut Vec<u16>) {
    if !matches!(tp.base(), Type::Vector(_, _)) {
        return;
    }
    let mut ends = Vec::new();
    literal_tails(code, &mut ends);
    for items in ends {
        if let Some(Value::Block(b)) = items.get(i).map(Value::unspan) {
            out.extend(b.result.depend());
        }
    }
}

impl Parser {
    /// The frame variables a field read through `receiver` borrows from: the receiver's own
    /// deps, less the `u16::MAX` pointer/share markers.  A `reference<T>` field's declared
    /// type carries the pointer marker, and a reference read off a TEMPORARY (`mk().to`,
    /// `T.parse(s).to`) keeps it, having no frame variable to be rebased on as `p.to` is on
    /// `p`.  A read through it (`.name`) then borrows from no frame variable, exactly as a
    /// read through a temporary's embedded field (`mk().a.name`) does — asked of the marker,
    /// `Type::depending` stopped the compile (loft#2369).
    fn receiver_frame_deps(receiver: &Type) -> Vec<u16> {
        receiver
            .depend()
            .into_iter()
            .filter(|&on| on != u16::MAX)
            .collect()
    }

    /// loft#1733 — `Sh.Dot { r: 1 }`, a struct variant named through its enum and then given
    /// fields.  `Sh.Dot` alone is the variant with every field at its default, so the braces
    /// are what a reader reaches for next, and the parser met them as the end of a statement:
    /// *"Expect token ;"*, which names nothing about variants.  The constructor is `Sh::Dot {…}`
    /// or `Dot {…}`; this reports that and parses the literal as the constructor, so nothing
    /// cascades from it.
    ///
    /// `{` after a qualified variant is not always a literal — an `if e == Sh.Dot { … }` body
    /// follows it too — so it is taken as one only when a FIELD of the variant and a `:` come
    /// next, and not a typed local declaration (`{ r: integer = 5; … }`): a type name followed
    /// by `=`, `;`, `<` or `?`.  Both passes parse it alike; only pass 2 reports.
    fn qualified_variant_literal(
        &mut self,
        dnr: u32,
        fnr: usize,
        code: &mut Value,
    ) -> Option<Type> {
        if !self.lexer.peek_token("{")
            || !matches!(self.data.def(dnr).returned().base(), Type::Enum(_, true, _))
        {
            return None;
        }
        let name = self.data.attr_name(dnr, fnr);
        // The variant of THIS enum: two enums may share a variant name, and a bare
        // `def_nr` answers the first one declared (@PLN22 Phase 1).
        let variant = self.data.variant_of(dnr, &name);
        if variant == u32::MAX
            || self.data.def_type(variant) != DefType::EnumValue
            || self.data.def(variant).attributes().is_empty()
        {
            return None;
        }
        let link = self.lexer.link();
        self.lexer.cont();
        let literal = match self.lexer.has_identifier() {
            Some(f) if self.data.attr(variant, &f) != usize::MAX => {
                if self.lexer.has_token(":") {
                    match self.lexer.has_identifier() {
                        Some(t) if self.names_a_type(&t) => !["=", ";", "<", "?"]
                            .iter()
                            .any(|tok| self.lexer.peek_token(tok)),
                        _ => true,
                    }
                } else {
                    self.lexer.has_token(",")
                }
            }
            _ => false,
        };
        self.lexer.revert(link);
        if !literal {
            return None;
        }
        if !self.first_pass {
            let parent = self.data.def(dnr).name().to_string();
            // A library's enum: the qualified spellings, which parse with or without a
            // `use lib::*` (loft#2863).
            let src = self.data.def(dnr).source;
            let lib = if src == self.data.source {
                String::new()
            } else {
                self.data
                    .qualifier_of(src)
                    .filter(|q| !q.contains("::"))
                    .map(|q| format!("{q}::"))
                    .unwrap_or_default()
            };
            diagnostic!(
                self.lexer,
                Level::Error,
                "`{parent}.{name}` is the variant with every field at its default, and does not \
                 take fields — build it with `{lib}{parent}::{name} {{ … }}` or \
                 `{lib}{name} {{ … }}`"
            );
        }
        Some(self.parse_object(variant, code))
    }

    /// Is the member about to be read off a slice receiver a METHOD call that a vector
    /// declares (`@FR-Slice-Value`)?  Looked at, not consumed.  A method an iterator declares
    /// too (`map`, `filter`: @C212) is the vector's here, because a slice is a vector.
    fn slice_receiver_method(&mut self) -> bool {
        let link = self.lexer.link();
        let name = self.lexer.has_identifier();
        let is_call = self.lexer.peek_token("(");
        self.lexer.revert(link);
        let Some(name) = name else {
            return false;
        };
        if !is_call {
            return false;
        }
        let (receivers, _) = self.find_method_receivers(&name);
        receivers.iter().any(|r| r == "vector")
    }

    /// The loft spelling of a member another language gives a vector or a text, for a name that
    /// resolved to nothing: `v.push(x)` is `v += [x]`, `s.length` is `len(s)`.
    fn foreign_member_cure(t: &Type, field: &str) -> Option<&'static str> {
        let vector = matches!(t.peel_link(), Type::Vector(..));
        let text = matches!(t.peel_link(), Type::Text(_));
        match field {
            "push" | "append" | "add" | "push_back" if vector => {
                Some("an element is added with `v += [x]`")
            }
            "length" | "size" | "count" if vector => Some("the length is `len(v)`"),
            "length" | "size" | "count" if text => Some("the length is `len(s)`"),
            _ => None,
        }
    }

    /// `@FR-L-FieldCall` — a closure read out of a struct field that can hold one is CALLED
    /// where it is read, and nothing else: kept in a local, returned, yielded, passed on or
    /// stored, it names the struct's record, which a rebind or an overwrite of the field
    /// releases under it.  A field that only ever holds plain fns has no record and is free
    /// to read; the field as an assignment target, and a test against `null`, keep nothing,
    /// and `(h.f)(…)` is a call.
    fn refuse_kept_field_closure(&mut self, d_nr: u32, f_nr: usize, tp: &Type) {
        if self.first_pass
            || f_nr == usize::MAX
            || !matches!(tp.base(), Type::Function(..))
            || !self.fn_ref_field_is_split(d_nr, f_nr)
            || ["(", "=", "==", "!="]
                .iter()
                .any(|t| self.lexer.peek_token(t))
            || self.lexer.peek_call_after_close()
        {
            return;
        }
        let field = self.data.attr_name(d_nr, f_nr).clone();
        diagnostic!(
            self.lexer,
            Level::Error,
            "the closure in field `{field}` can only be called where it is read (`.{field}(…)`): \
             kept, returned, yielded or passed on, it would outlive the record the struct holds \
             it in — call it here, or pass the struct itself"
        );
    }

    /// `@FR-E-Field`: `code` is the receiver, already parsed, and stays ONE node of the
    /// result — the field read wraps it and never copies it, so the receiver is reduced once.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn field(&mut self, code: &mut Value, tp: Type) -> Type {
        // A field access can't be MORE non-null than its receiver: if the
        // receiver is nullable (`s: S? = null`, `w.inner` where `inner: Inner?`),
        // reading `s.field` yields the field type's null when the receiver is absent
        // (@C80), so `s.field == null` is NOT "always false" and `s.field ?? d` is NOT
        // redundant.  `get_field` sets `expr_not_null` from the FIELD's own nullness;
        // clear it below when the receiver's TYPE is `Optional`.  (The receiver TYPE is
        // the right signal — `expr_not_null` alone is false even for a non-null
        // constructed struct, which would wrongly suppress genuine warnings, e.g.
        // p285.)
        // `τ?` reaches here under BOTH of its spellings: the `Type::Optional` marker, and the
        // synthetic `__nullable<S>` enum an INLINE slot holds an absent `S` in
        // (`@FR-L-Null-Tag`).  A method call dispatches on the receiver's nullability
        // (`@FR-F-Recv`, below), so reading only the marker would send the tagged spelling to
        // the dense overload — the disagreement between two spellings of one notion that
        // `@FR-F-Recv` rules out between two spellings of one call.
        // …and a flow proof over the RECEIVER EXPRESSION clears it, the way a proof over a
        // NAME does one door over.  `if !db.map[k] { … } else { db.map[k].val }` proves the
        // lookup non-null in the else arm and there is no variable to record it against; the
        // proof is compared by IR shape, which is what makes the two spellings of the same
        // lookup one fact.
        let receiver_optional = (tp.link_nullable()
            || self.data.is_nullable_wrapper(tp.peel_link()))
            && !self
                .narrowed_non_null_exprs
                .iter()
                .any(|e| crate::data::same_read_place(&self.data, e, code))
            // …and the VAR list, which is the same proof about a NAME.  A guard records a
            // proven variable in `narrowed_non_null` and a proven projection in
            // `narrowed_non_null_exprs`; reading only the second was survivable while this
            // was a LINT (a missed narrowing costs a redundant-coalesce note), and is not
            // once it decides a TYPE — `if hit { hit.val }` then typed `integer?` inside its
            // own guard.  Two lists for one question, and the answer needs both.
            && !matches!(code, Value::Var(v) if self.narrowed_non_null.contains(v));
        let receiver_nullable = receiver_optional || self.reads_a_collection_element(code);
        // @FR-Slice-Value — `v[a..b].len()`: a METHOD's receiver is a vector-typed
        // position like any other, so a vector slice there is materialised as one
        // (`iterator_as_vector`, the one home) when the method is a vector's and no iterator
        // declares it.  Both passes take this branch alike: pass 1 answers the vector type,
        // pass 2 the rewrite too.
        if let Type::Iterator(elm, ..) = tp.base()
            && Self::slice_shaped(code)
            && self.slice_receiver_method()
        {
            let want = Type::Vector(elm.clone(), crate::data::Deps::none());
            if let Some(vec_tp) = self.iterator_as_vector(code, &tp, &want) {
                return self.field(code, vec_tp);
            }
        }
        // `(F-Order)` — on pass 1 a `τ?` or `&τ` of a `τ` not declared yet is as unknown as a
        // bare one: read as `l` itself, `cur = &l.next` linked the whole local.
        let pending =
            self.first_pass && matches!(tp.peel_link().peel_optional().0, Type::Unknown(_));
        if pending || matches!(tp, Type::Unknown(_) | Type::Never) {
            // `Type::Never` is the poison an errored struct construction
            // (`p = Plyer { … }` with an unknown `Plyer`) assigns to its
            // variable.  Recover exactly like an unknown field access but
            // WITHOUT a diagnostic: the real `unknown type '…'` was already
            // reported at the construction, and re-reporting here would
            // cascade.  Returning `tp` (Never) keeps the poison
            // flowing so the enclosing format string / sweep stays silent too.
            if !self.first_pass && matches!(tp, Type::Unknown(_)) {
                diagnostic!(self.lexer, Level::Error, "Field of unknown variable");
            }
            // Skip the member token so parsing continues past an access whose
            // receiver has no type yet.  A member is spelled EITHER way — an
            // identifier for a named field, an integer for a tuple index — and
            // consuming only the identifier left `.0` in the stream, where the
            // statement parser tripped on it as "Expect token ;" (loft#868).
            // That error fires on pass 1, which aborts the run before pass 2 —
            // so the receiver's real problem was never reported, and a forward
            // reference to a tuple-returning function (legal, and Unknown on
            // pass 1 by design) could not be tuple-accessed at all.
            let member = self.lexer.has_identifier();
            if member.is_none() {
                self.lexer.has_integer();
            }
            if self.first_pass {
                let member = member.filter(|_| !self.lexer.peek_token("("));
                self.note_unresolved_read(code, member);
            }
            // When the dot-access is followed by `(args)`
            // (i.e., `s.method(arg1, arg2)`), the parser must
            // consume the ENTIRE call expression so the surrounding
            // statement parser doesn't trip on the unconsumed `(`
            // and fire a spurious "Expect token ;".  Runs in BOTH
            // passes: pass-1 needs it so the body parses cleanly
            // and pass-2 can re-resolve; pass-2 needs it so the
            // already-emitted "Field of unknown variable" doesn't
            // cascade into "Expect token ;".  Each arg routes
            // through `expression` so nested calls / format strings
            // tokenise correctly.  It goes through the SHARED skipper rather than
            // a copy of its loop: an argument spelling this one had not been
            // taught about is invisible here (the receiver is already unknown, so
            // there is nothing to compare against), and a named argument was
            // exactly that — `r.render(dry: true)` reached this path whenever
            // `render` was declared BELOW its caller, and only then.
            if self.lexer.has_token("(") {
                self.skip_remaining_args();
            }
            // wrap `code` in Value::Drop so an unresolved field access
            // (e.g. `x.v` where x's type is not yet known on pass 1) is no
            // longer treated as a plain `Value::Var(x)` by downstream
            // assignment processing.  Without this wrapping, `x.v = 99` in
            // a function whose `x = callee()` references a struct-returning
            // fn defined LATER in the file collapses to `x = 99` on pass 1
            // (because `.v` is silently dropped) — which sets x's inferred
            // type to integer.  Pass 2 then sees x = integer and rejects
            // the now-resolved `x = callee()` returning the struct.
            // Wrapping in Drop keeps `code != Value::Var(x)` so
            // `assign_var_nr` returns u16::MAX and `change_var` skips the
            // type update.
            *code = Value::Drop(Box::new(code.clone()));
            return if pending { Type::Unknown(0) } else { tp };
        }
        let mut t = tp;
        // @PLN115 S6 — capture the member name's position for the resolution index,
        // but only when recording: `Position` holds a `String`, so an unconditional
        // clone would tax every field access on a normal compile.
        let field_pos = self.record_resolutions.then(|| *self.lexer.peek_pos());
        // Where the member name stands: a step written `c.next()` is refused there (C23-R9).
        let name_at = *self.lexer.peek_pos();
        let Some(field) = self.lexer.has_identifier() else {
            // `.<digits>` is the TUPLE spelling and nothing else (`@FR-T-Proj`), so reaching
            // here with one means the receiver is not a tuple — a fact only this site knows,
            // and *"Expect a field name"* reports the token instead of it.  loft#1461 already
            // replaced that wording where the receiver WAS a tuple; this is the other half.
            //
            // The likely causes are two, and the type tells them apart.  On a collection the
            // author wants `v[0]`.  Otherwise it is `@FR-T-Paren`: `(e)` is grouping, not a
            // 1-tuple, so `x = (5); x.0` reads a tuple element off an `integer` — the trap
            // the rule exists to warn about, met with no help at all until now.
            //
            // The index is CONSUMED before reporting, for the reason `@FR-T-Proj`'s own
            // refusal consumes it: a member left in the stream reaches the statement parser
            // and earns a second `Expect token ;` behind the error that is true.
            if let Some(idx) = self.lexer.has_long() {
                let ty = t.source_name(&self.data);
                // The cure is per receiver KIND, because the three ways an author gets here
                // want three different edits and a single generic line helps only one of them.
                let cure = match t.peel_link() {
                    Type::Vector(_, _) => format!("index it instead: `[{idx}]`"),
                    Type::Reference(_, _) => "name the field instead".to_string(),
                    _ => "`(e)` is grouping, not a 1-tuple — a tuple needs 2 or more elements"
                        .to_string(),
                };
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`.{idx}` reads a TUPLE element, and `{ty}` is not a tuple — {cure}"
                );
                // Consuming the index leaves `s.0 = 9` reading as `s = 9`, which earns a
                // second error — *"cannot change type from `text` to integer"* — about an
                // assignment the author did not write.  `Value::Drop` is what the unknown-
                // receiver path above marks such a place with, and the assignment path
                // reads it.
                *code = Value::Drop(Box::new(code.clone()));
            } else {
                diagnostic!(self.lexer, Level::Error, "Expect a field name");
            }
            return t;
        };
        // A method on a `vector<Handle>` may be a special form that records no
        // definition; its name lets `check_postfix` find the declaration.
        if self.abstract_on() {
            self.postfix_member.clone_from(&field);
        }
        // `@FR-N-Chain-Place` — the receiver of a MUTATING method is a PLACE, so it reads as
        // its DENSE type: the mutation is admissible whatever the chain's nullability, and it
        // does nothing when a link is absent (the runtime already skips it — verified on every
        // mutation kind, both backends).  Peeled HERE, before `type_elm`, so the whole dispatch
        // below sees one receiver type and the refusal a READ earns cannot fire on a write.
        //
        // `remove` and `clear` are the collection surface's only mutating METHODS: insertion is
        // `+=` (`(Col-Insert)`, whose absent destination is `(Col-Insert-Absent)`), and the
        // keyed kinds spell a removal as a statement rather than a method.  The set is a LIST
        // and not a derivation because a `both:` receiver carries no mutability marker — the
        // same gap `is_mutating_op` carries for the `parallel` capture check, and both want one
        // derived home.
        if matches!(field.as_str(), "remove" | "clear")
            && let Type::Optional(inner) = &t
            && crate::parser::vectors::is_collection(inner.base())
            && self.lexer.peek_token("(")
        {
            t = inner.as_ref().clone();
        }
        let enr = self.data.type_elm(&t);
        // Pass 1 may hold a receiver typed by a forward reference it cannot resolve yet — a
        // generic struct declared below reads `Unknown` until pass 2 names its instance
        // (@PLN165 D7) — which is the unknown receiver the early return above stays quiet on,
        // behind a `?`.
        if enr == u32::MAX && self.first_pass && self.data.names_unresolved(&t) {
            return Type::Unknown(0);
        }
        if enr == u32::MAX {
            let shown = t.show(&self.data, &self.vars);
            if let Some(s) = self.suggest_type_name(&shown) {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Unknown type {shown} — did you mean '{s}'?"
                );
            } else {
                diagnostic!(self.lexer, Level::Error, "Unknown type {shown}");
            }
            return Type::Unknown(0);
        }
        let e_tp = i32::from(self.data.def(enr).known_type());
        if let Type::RefVar(tp) = t {
            t = *tp;
        }
        // @PLN25 E2 — a METHOD CALL or an S-level field access on a `__nullable<S>`
        // receiver (`v[i].method()` / `v[i].struct_method`).  Two cases reach here:
        //  - a trailing `(` is a method call — `find_poly_enum_field` matches the
        //    method's fn-ref entry copied into `Some` and would read it as a FIELD
        //    (→ "Field access not supported on type fn …");
        //  - no `Some`-variant field of that name — an S-level access.
        // A plain DATA field of `Some` (no `(`) resolves via `find_poly_enum_field`
        // below and is left untouched here.
        //
        // `@FR-L-Null-Which` — the receiver is read THROUGH ITS TAG (`read_through_tag`):
        // the base of a field read or a method call is not a slot, so the tagged value
        // becomes the pointer `S?` here — the payload's address when the discriminant says
        // present, `nullref` when it says absent — and the field/method dispatch below
        // proceeds on that pointer exactly as it does for a `S?` local.  Projecting the
        // payload's sub-ref without consulting the discriminant read an ABSENT element as
        // a record of zeroes: `v[i].n ?? -1` answered `0` where `x = v[i]; x.n ?? -1`
        // beside it answered `-1`, on both backends.
        if let Type::Enum(enum_d, true, _) = &t
            && self.data.def(*enum_d).name.starts_with("__nullable<")
            && (self.lexer.peek_token("(") || self.find_poly_enum_field(*enum_d, &field).is_none())
        {
            self.read_through_tag(code, &mut t);
        } else if !matches!(code.unspan(), Value::Var(v) if self.narrowed_non_null.contains(v)) {
            // The base of a field read is not a slot either, for a struct-enum slot as for the
            // tagged one: an absent `h.e` answers the typed null for `h.e.n` (loft#1529).  A
            // name a guard proved present (`@FR-N-Guard`, `s is Neg`) is that read's present
            // arm, and stays the place the guard's variant proof names.
            self.read_through_enum_slot(code, &t);
        }
        // ⚠ `dnr` is the receiver's DEF, and the two are not the same thing to a reader:
        // `type_def_nr` answers the def a type is REPRESENTED by, so a fn-ref's is `i32` and a
        // record-backed tuple's is `__tuple<…>`.  Naming it in a diagnostic reports a type the
        // author cannot write — *"Unknown field `i32`.nope"* about a
        // `fn(integer, integer) -> integer` whose type-change diagnostic three lines away
        // spells it in full (loft#1500, loft#1498's class).  Use it to LOOK THINGS UP; render
        // `t` for anything a person reads.
        // `@FR-Slice-Value`, `@FR-I-Map`, `@FR-I-Filter` (@C212) — a vector slice is a vector
        // here: `v[1..3].map(f)` answers the vector the free spelling `map(v[1..3], f)` answers
        // (`dispatch_call`), not the generator a cursor's own `map` makes.
        if matches!(field.as_str(), "map" | "filter")
            && self.lexer.peek_token("(")
            && let Type::Iterator(elm, ..) = t.base()
        {
            let want = Type::Vector(elm.clone(), crate::data::Deps::none());
            let is = t.clone();
            if let Some(vec_tp) = self.iterator_as_vector(code, &is, &want) {
                t = vec_tp;
            }
        }
        let mut dnr = self.data.type_def_nr(&t);
        if matches!(t, Type::Vector(_, _))
            && field == "clear"
            && self.lexer.peek_token("(")
            && let Some(ops) = self.vector_clear_lowering(code, &t)
        {
            self.note_list_write(
                "clear",
                std::slice::from_ref(code),
                std::slice::from_ref(&t),
            );
            self.lexer.token("(");
            self.lexer.token(")");
            *code = Value::Insert(ops);
            return Type::Void;
        }
        if matches!(t, Type::Vector(_, _)) && self.vector_operations(code, &field, e_tp, &t) {
            return Type::Boolean;
        }
        let mut fnr = self.data.attr(dnr, &field);
        // A method of a generic struct is a member of its TEMPLATE (@PLN165 D6); an instance
        // minted before the method was declared has no copy of the member.
        if fnr == usize::MAX && dnr != u32::MAX {
            let family = self.data.method_family(dnr);
            let member = self.data.attr(family, &field);
            if family != dnr
                && member != usize::MAX
                && matches!(self.data.attr_type(family, member).base(), Type::Routine(_))
            {
                (dnr, fnr) = (family, member);
            }
        }
        // @PLN86 P6.4 (F4) — record a sandboxed READ of a host field that carries a
        // `#read` capability link, so admission can gate it.  Reads are default-allow,
        // so only a `#read`-linked field is ever recorded.  Second pass only (the base
        // type + attribute have resolved).  (A write LHS also reaches field(); a write
        // to a host field is independently rejected by 2.4, and a field is rarely both
        // read-linked and written — F5 reworks the write path.)
        if fnr != usize::MAX && self.in_sandbox && !self.first_pass {
            let built = self.sandbox_built_local(code);
            let reads = self.rights_to_read(dnr, &field);
            if !built {
                self.note_open_field(dnr, &field);
            }
            let read_count = if built { 0 } else { reads.len() };
            // `@FR-Cap-Own` — a field of a value this function built reveals nothing of the
            // host's.
            if !reads.is_empty() && !built {
                let pos = *self.lexer.peek_pos();
                let entry = self.sandbox_field_reads.entry(self.context).or_default();
                for t in reads {
                    entry.push((t, pos));
                }
            }
            // @PLN86 F5 — remember this field access so a raw write at the assignment
            // site can resolve which field it targets (and un-record the read just
            // logged above, since a write LHS is not a read).
            self.last_field_target = Some((dnr, field.clone(), read_count));
        }
        // Trace point: field/method dispatch entry state.  Captures
        // what type and field name reached `field()`, whether the
        // attribute was found, and which pass we're on.  Recurring
        // vantage during method-dispatch debugging (plan-17 B).
        // Enable with `LOFT_TRACE=field`.
        crate::loft_trace!(
            field,
            "field={} dnr={} fnr={} t={:?} first_pass={}",
            field,
            dnr,
            if fnr == usize::MAX {
                "MAX".to_string()
            } else {
                fnr.to_string()
            },
            t,
            self.first_pass,
        );
        if fnr == usize::MAX {
            if self.first_pass && self.init_field_tracking && self.is_dollar(code) {
                self.default_reads_later = true;
            }
            // `ix.len()` — the method spelling of `len(ix)`, which no stdlib definition can
            // carry (see `index_len`).  Both passes, so first-pass inference sees `integer`.
            if field == "len"
                && matches!(t.peel_optional().0, Type::Index(_, _, _))
                && self.lexer.peek_token("(")
            {
                self.lexer.token("(");
                self.lexer.token(")");
                let recv = t.clone();
                if let Some(tp) = self.index_len(code, &recv, vec![code.clone()], None) {
                    return tp;
                }
                return crate::data::I64.clone();
            }
            // `@FR-I-Map` / `@FR-I-Filter` / `@FR-I-Reduce` — `h.map(f)` on a keyed
            // collection or a generator, which the stdlib's declarations (over `vector<T>`)
            // cannot carry.  The vector's `#builtin` stub takes the call: it hints the callback
            // and lowers through the special form, which reads the receiver's own type
            // (`combinator_source_elem`), as the free spelling `map(h, f)` does.
            if matches!(field.as_str(), "map" | "filter" | "reduce")
                && !matches!(t, Type::Vector(_, _))
                && let Some(elm) = self.combinator_source_elem(&t)
                && self.lexer.peek_token("(")
            {
                let stored = self.nullable_record_element(&elm).unwrap_or(elm);
                let as_vector = Type::Vector(Box::new(stored), crate::data::Deps::none());
                let stub = self.data.find_fn(u16::MAX, &field, &as_vector);
                if stub != u32::MAX && self.data.def(stub).builtin() {
                    self.lexer.token("(");
                    return self.parse_method(code, stub, t.clone());
                }
            }
            // Plan-17 phase 01 (B) — bounded-T method dispatch must run
            // on BOTH passes so the call's return type propagates into
            // first-pass type inference of the enclosing variable.
            //
            // ⚠ A first-pass branch that consumes the `(...)` args and returns
            // `Type::Unknown(0)` without dispatching to the t-stub does not
            // merely defer the answer — it fixes it.  `change_var_type` is a
            // no-op when assigning Unknown, so the variable's Unknown type
            // SURVIVES second pass: `s = x.to_text()` (`x: T`, `T: Printable`)
            // stays Unknown for good, and every downstream operator on `s` is
            // then rejected — `s + "!"` with "No matching operator '+' on
            // 'unknown(0)' and 'text'".
            //
            // The t-stub `t_<n>T_<method>` is registered when the
            // function's bounds are declared (definitions.rs:670+).  By
            // the time the body parser reaches `x.to_text()` on first
            // pass, `find_fn(u16::MAX, "to_text", Reference(tv_nr, []))`
            // finds the stub.  Dispatching to it on first pass returns
            // the bound's declared return type (`Type::Text(_)` for
            // Printable's `to_text`), so the surrounding assignment
            // types `s` correctly.
            //
            // Likely also closes plan-17 (A) caveat (implicit
            // generic-tuple type inference) — same root cause.
            // Plan-17 phase 01 (B) — bounded-T method dispatch must run
            // on BOTH passes so the call's return type propagates into
            // first-pass type inference of the enclosing variable.  On
            // second pass the t-stub `t_<n>T_<method>` exists (created
            // in `definitions.rs:670+`); on first pass it doesn't.
            // Both branches end up at `parse_method(stub_nr, t)`; the
            // first-pass branch creates the stub on demand if missing.
            //
            // @PLN125 A2c — the receiver may equally be an interface's ASSOCIATED type
            // (`r = s.open(); r.width()`, where `open` is declared `-> Self.Rows`). It is
            // the same shape: a name with declared bounds and no definition yet, so the
            // bounds are what authorise the call — the HOLDER's bounds, which for an
            // associated type are its own `type Rows: Cursor` and not the generic's.
            if self.generic_type_name(&t).is_some() {
                // `generic_type_name` answers `Some` only for a `Reference`, so this is
                // the same definition it just named.
                let holder_nr = match &t {
                    Type::Reference(d, _) => *d,
                    _ => u32::MAX,
                };
                let stub_nr = self.data.find_fn(u16::MAX, &field, &t);
                if stub_nr != u32::MAX
                    && self.has_bound_for_method(&field, holder_nr, None)
                    && self.lexer.has_token("(")
                {
                    return self.parse_method(code, stub_nr, t.clone());
                }
            }
            // P54 Q3 second half — `instance.to_json()` /
            // `instance.to_json_pretty()` on any user struct (or
            // struct-enum variant) lowers to a single call to
            // `n_struct_to_json(self, struct_kt)` via the schema
            // walker in `Stores::show_json` (`src/database/format.rs`).
            // No per-type stub registration needed; the parser
            // synthesises the call when the receiver is a
            // `Type::Reference(struct_d, _)` and the method name
            // matches.  Mirror of `parse_type_parse` (P54 step 5)
            // for the static `T.parse(JsonValue)` form.
            //
            // Runs on BOTH passes so first-pass type inference of the
            // enclosing variable sees the `Type::Text` return type
            // (same reason the bounded-T fallback above does the
            // same).  On first pass we consume the `()` to make
            // parser progress; the Call population only happens on
            // second pass when known_type / def_nr are stable.
            if (field == "to_json" || field == "to_json_pretty")
                && matches!(t, Type::Reference(_, _))
                && self.lexer.peek_token("(")
            {
                self.lexer.token("(");
                self.lexer.token(")");
                if !self.first_pass {
                    let Type::Reference(struct_d, _) = &t else {
                        unreachable!("matches! above guards Reference shape");
                    };
                    let known_tp = self.data.def(*struct_d).known_type();
                    let n_walker = if field == "to_json" {
                        self.data.def_nr("n_struct_to_json")
                    } else {
                        self.data.def_nr("n_struct_to_json_pretty")
                    };
                    if known_tp != u16::MAX && n_walker != u32::MAX {
                        *code = Value::Call(
                            n_walker,
                            vec![code.clone(), Value::Int(i32::from(known_tp))],
                        );
                    }
                }
                return Type::Text(crate::data::Deps::none());
            }
            // Plan-19 phase 03 — method-on-parent-enum dispatch.  When
            // the receiver is a variant value (`Type::Reference(child_d, …)`
            // for a struct enum variant) and the method is declared on
            // the parent enum (e.g. `fn classify(self: Shape)`), look
            // up `t_<n>Shape_classify` on the parent and dispatch
            // there.  Without this fallback, `s.classify()` where
            // `s = Circle { … }` (inferred type `Reference(Circle)`)
            // rejected with "Unknown field Circle.classify" — even
            // though `s: Shape = Circle { … }` followed by
            // `s.classify()` worked.
            //
            // Runs on both passes so the call's return type propagates
            // into first-pass inference of the enclosing variable
            // (same reason plan-17 (B) bounded-T dispatch runs on both
            // passes).
            if let Type::Reference(child_d, _) = &t {
                let parent_d = self.data.def(*child_d).parent();
                if parent_d != u32::MAX && matches!(self.data.def_type(parent_d), DefType::Enum) {
                    // Keyed as every method is (`method_key`): a generic enum's instance keys
                    // on its template (@PLN165 D6/D8).
                    let stub_name = self.data.method_key(parent_d, &field, 0);
                    let md_nr = self.data.def_nr(&stub_name);
                    // Only fire when `t_<Parent>_<field>` is the
                    // user's direct declaration on the enum, NOT the
                    // auto-generated polymorphic dispatcher built
                    // from per-variant impls (which carries
                    // `synthetic = Some("enum_dispatcher")` —
                    // see `Definition.synthetic` doc).  Without
                    // this guard, `r.area()` on a variant lacking
                    // its own impl would bypass the long-standing
                    // "Unknown field Rect.area" error and silently
                    // dispatch through the warning-only stub.
                    if md_nr != u32::MAX
                        && self.data.def(md_nr).synthetic().is_none()
                        && matches!(
                            self.data.def_type(md_nr),
                            DefType::Function | DefType::Generic
                        )
                        && self.lexer.has_token("(")
                    {
                        return self.parse_method(code, md_nr, t.clone());
                    }
                }
            }
            // `@FR-G-Default` — concrete dot-call `x.m(…)` reaching a visible interface's
            // default method body when the receiver declares no `m` of its own.
            if self.lexer.peek_token("(") {
                let defaults = self.data.visible_iface_defaults(u16::MAX, false, &field);
                if !defaults.is_empty() {
                    let dispatch = if receiver_optional {
                        Type::optional(t.clone())
                    } else {
                        t.clone()
                    };
                    if self.first_pass {
                        self.lexer.token("(");
                        let hint = match defaults.as_slice() {
                            [only] => *only,
                            _ => u32::MAX,
                        };
                        return self.parse_method_selecting(
                            code,
                            hint,
                            t.clone(),
                            &super::control::MethodSelect::ByName {
                                name: field.clone(),
                                dispatch: dispatch.clone(),
                                fallback: hint,
                            },
                        );
                    }
                    let applicable: Vec<u32> = defaults
                        .iter()
                        .copied()
                        .filter(|&d| {
                            Self::bind_template(&self.data, d, std::slice::from_ref(&dispatch))
                                .is_some_and(|b| self.satisfies(d, &b))
                        })
                        .collect();
                    if !applicable.is_empty() {
                        self.lexer.token("(");
                        let hint = match applicable.as_slice() {
                            [only] => *only,
                            _ => u32::MAX,
                        };
                        return self.parse_method_selecting(
                            code,
                            hint,
                            t.clone(),
                            &super::control::MethodSelect::ByName {
                                name: field.clone(),
                                dispatch,
                                fallback: u32::MAX,
                            },
                        );
                    }
                    // If a candidate failed `satisfies` solely because of a mutual-default cycle
                    // (`@C80`), report that cycle here rather than falling through to `Unknown field`.
                    for &d in &defaults {
                        if let Some(var_bindings) =
                            Self::bind_template(&self.data, d, std::slice::from_ref(&dispatch))
                        {
                            let (assoc, clashes) = self.infer_associated(d, &var_bindings);
                            if clashes.is_empty() {
                                let msgs = self.satisfaction_messages(d, &var_bindings, &assoc);
                                if !msgs.is_empty()
                                    && msgs
                                        .iter()
                                        .all(|m| m.contains("mutually recursive defaults"))
                                {
                                    self.lexer.token("(");
                                    let _ = self.parse_parameters();
                                    for m in msgs {
                                        diagnostic!(self.lexer, Level::Error, "{m}");
                                    }
                                    return Type::Never;
                                }
                            }
                        }
                    }
                }
            }
            if self.first_pass && self.lexer.has_token("(") {
                self.skip_remaining_args();
            } else if let Type::Enum(enum_d_nr, true, _) = t.base()
                && let Some((found_d_nr, found_fnr)) = self.find_poly_enum_field(*enum_d_nr, &field)
            {
                // Through `base()`: `Sh?` is `Optional(Enum(Sh, true))`, the same record behind
                // a nullability marker (`@FR-L-Null`), and `type_elm` above already peels it
                // for the struct path.  Asked bare, `e.n` on an `e: Sh?` fell through — pass 1
                // returned the receiver's own type, so a WRITE re-typed `e` ("cannot change
                // type from Sh? to integer") and a READ reported "Unknown field Sh.n" — while
                // `s.v` on an `s: S?` resolved.  The receiver's nullability reaches the read
                // the way it does for a struct: `receiver_nullable` clears `expr_not_null`.
                // For polymorphic enums (incl. @PLN25 `__nullable<S>`), this field
                // lives in a VARIANT struct, not the enum itself.  Resolve in BOTH
                // passes: the first pass needs the field TYPE so the receiver var
                // is not left as `Var(receiver)` and then re-typed to the field
                // type by `change_var` (the bug behind `for o in v { f(o.items) }`
                // → "o cannot change type to vector<…>").  `get_field` (which needs
                // the layout's `known_type`, assigned in `fill_all`) emits only in
                // the second pass.
                let enum_d = *enum_d_nr;
                let dep = Self::receiver_frame_deps(&t);
                t = self.data.attr_type(found_d_nr, found_fnr);
                for on in dep {
                    t = t.depending(on);
                }
                if let Value::Var(nr) = code {
                    t = t.depending(*nr);
                }
                if self.first_pass && (self.amp_pending || matches!(t.base(), Type::Function(..))) {
                    // `@FR-L-Escape` — a closure assigned to a function field is recorded on the
                    // field in this pass, which finds it by the read on the left.
                    // `@FR-B-Ref-Lvalue` — under a `&` bind the first pass needs the field as
                    // the PLACE it is, because a scalar or text link is typed from the read's
                    // shape (`scalar_place_ref`, `is_text_place`): a placeholder there typed
                    // `x = &sh.n` as `integer` on this pass and `&integer` on the next.  The
                    // read's offset is the struct path's first-pass one; only its shape is used.
                    *code = self.get_field(found_d_nr, found_fnr, code.clone());
                } else if self.first_pass {
                    // Type-only: leave a non-Var placeholder so the caller's
                    // `change_var` does not re-type the receiver.
                    *code = Value::Null;
                } else {
                    let place = code.clone();
                    let recv = self.guard_variant_receiver(enum_d, &field, &t, code.clone());
                    *code = match self.variant_field_getter(enum_d, &field, &t, &place) {
                        Some(getter) => getter,
                        None => self.get_field(found_d_nr, found_fnr, recv),
                    };
                    self.refuse_kept_field_closure(found_d_nr, found_fnr, &t);
                    self.data.attr_used(found_d_nr, found_fnr);
                    self.check_visibility("field", found_d_nr, found_fnr);
                    self.produced = Some(self.attr_fact_of(found_d_nr, found_fnr));
                }
                return t;
            } else if !self.first_pass {
                // generic-specific error for field access on T.
                if let Some(tv_name) = self.generic_type_name(&t).map(str::to_string) {
                    let tv_name = crate::data::Data::type_var_spelling(&tv_name);
                    let holder_nr = match &t {
                        Type::Reference(d, _) => *d,
                        _ => u32::MAX,
                    };
                    if field == "next"
                        && let Some(step) = self.cursor_step(&t)
                        && self.lexer.has_token("(")
                    {
                        // `@FR-I-Cursor` (C23-R9) — the step is `it#next`: `it.next()` is
                        // refused, typed as the bound's step.
                        let receiver = code.clone();
                        self.refuse_step_by_name(&receiver, &name_at, true);
                        return self.parse_method(code, step, t.clone());
                    } else if crate::data::Data::is_operator_form_name(&field)
                        && self.has_bound_for_method(
                            &crate::data::Data::op_key(&field),
                            holder_nr,
                            None,
                        )
                    {
                        // `@FR-Op-Name` — the bound's member is an operator, reached by its form.
                        let msg = self.operator_by_name_message(&field, None);
                        diagnostic!(self.lexer, Level::Error, "{msg}");
                    } else {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "generic type {tv_name}: field access requires a concrete type",
                        );
                    }
                } else {
                    // If a free function `n_<field>` exists
                    // whose first parameter is compatible with the receiver
                    // type, tell the user to call it as a free function
                    // instead of as a method.  The stdlib chooses per
                    // function whether it's `self:` / `both:` / free-only;
                    // readers who don't know that land on "Unknown field
                    // vector.sum_of" without a hint.
                    let free_nr = self.called_def(u16::MAX, &field);
                    let has_free_hint = free_nr != u32::MAX
                        && !self.data.def(free_nr).attributes().is_empty()
                        && self.data.attr_type(free_nr, 0).is_equal(&t);
                    // A NULLABLE COLLECTION receiver reaches here because the method
                    // dispatch matched no `τ?` arm, and the struct-field fallback then names
                    // the CONTENT def — *"Unknown field vector.remove"*, about a method that
                    // plainly exists, on a receiver whose real problem is the `?`.  The
                    // refusal itself is right (`@FR-N-Coal`: no implicit unwrap), so this is
                    // the wording, the one `for` / `map` / `filter` give one spelling further
                    // in.  One home answers all of them.
                    let recv = t.clone();
                    if field == "next"
                        && let Some(step) = self.cursor_step(&recv)
                        && self.lexer.has_token("(")
                    {
                        // `@FR-I-Cursor` (C23-R9) — the step is `c#next`: `c.next()` is
                        // refused, typed as the step.
                        let receiver = code.clone();
                        self.refuse_step_by_name(&receiver, &name_at, true);
                        return self.parse_method(code, step, t.clone());
                    }
                    if (field == "next" || field == "peek")
                        && matches!(recv.base(), Type::Iterator(..))
                        && self.lexer.has_token("(")
                    {
                        // A coroutine's `g.next()` is the built-in `next(g)` (`(F-Recv)`: a
                        // call has two spellings), which answered "Unknown field" here; `g.peek()`
                        // the same of `peek(g)` (`@FR-I-Peek`).
                        self.lexer.token(")");
                        let at = *self.lexer.pos();
                        let receiver = code.clone();
                        if field == "next" {
                            // `@FR-I-Cursor` (C23-R9) — the step is `g#next`: refused, and
                            // still lowered as the step.
                            self.refuse_step_by_name(&receiver, &name_at, true);
                            let list = [receiver];
                            return self
                                .generator_step(code, &list, std::slice::from_ref(&recv))
                                .unwrap_or(Type::Unknown(0));
                        }
                        return self.dispatch_call(
                            code,
                            u16::MAX,
                            "peek",
                            &[receiver],
                            std::slice::from_ref(&recv),
                            &[],
                            &at,
                            &[],
                            &at,
                        );
                    }
                    if let Some((msg, op)) = self.operator_called_by_name(&field, &recv) {
                        diagnostic!(self.lexer, Level::Error, "{msg}");
                        // Typed as the form would type it — the overload its arguments select —
                        // so the refusal is the one thing said about the call.
                        if self.lexer.has_token("(") {
                            return self.parse_method_selecting(
                                code,
                                op,
                                t.clone(),
                                &super::control::MethodSelect::ByName {
                                    name: crate::data::Data::op_key(&field),
                                    dispatch: t.clone(),
                                    fallback: op,
                                },
                            );
                        }
                    } else if self.nullable_collection_refusal(
                        &recv,
                        &format!("call `.{field}` on"),
                        "has that method",
                        "the method's own answer for an empty one",
                    ) {
                        // reported; fall through to the recovery below
                    } else if let Some(pkgs) = self.ambiguous_providers(&field) {
                        // `@FR-Disp-Trigger`: two packages of one search step (or
                        // of the catalogue) both provide the method, and nothing chooses.
                        let uses: Vec<String> =
                            pkgs.iter().map(|p| format!("`use {p}::*;`")).collect();
                        let named: Vec<String> = pkgs.iter().map(|p| format!("`{p}`")).collect();
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "`{field}` is provided by both {} — write {} to say which",
                            named.join(" and "),
                            uses.join(" or ")
                        );
                    } else if let Some(pkg) = self.method_provider(&field) {
                        // loft#2393 — a library provides the method, and nothing loaded it:
                        // the file declares a method of that name itself (which keeps the
                        // trigger from firing), it manages its libraries by hand, or its
                        // package does not declare that one.
                        let file = self.lexer.pos().file;
                        let declare = self.declare_too(file.as_str(), &pkg);
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "{} has no method `{field}` — the library `{pkg}` provides a \
                             `{field}` method: write `use {pkg}::*;` to use it{declare}",
                            t.source_name(&self.data)
                        );
                    } else if has_free_hint {
                        // loft#850 — only the stdlib can be blamed for the stdlib's
                        // choices; a `use`d package that declares `{field}` free-only
                        // is a different file to go and read.
                        let declared_by =
                            if self.data.def(free_nr).source == crate::data::STD_SOURCE {
                                format!("stdlib declared `{field}` as free-only")
                            } else {
                                format!("`{field}` is declared as a free function, not as a method")
                            };
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "Unknown field {}.{field} — did you mean the free function `{field}(…)` ? ({declared_by}; see LOFT_DATA.md § Methods and function calls)",
                            t.source_name(&self.data)
                        );
                    } else if let Some(s) = self.suggest_field_name(dnr, &field) {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            code = "unknown-field",
                            "Unknown field {}.{field} — did you mean '{s}'?",
                            t.source_name(&self.data)
                        );
                        self.lexer.suggest_last(&s);
                        // This site reports at the lexer CURSOR, which sits one past the
                        // consumed name — so the name starts `len + 1` back. Measured on
                        // two shapes rather than reasoned: `p.nme}` and `s.starts_wit(`
                        // both land on the same offset, and verification would refuse the
                        // rewrite outright if it did not.
                        let (line, col) = self.lexer.at();
                        let width = u32::try_from(field.len()).unwrap_or(0);
                        self.lexer.fix_last(crate::diagnostics::Fix {
                            kind: crate::diagnostics::FixKind::Mechanical,
                            title: format!("rename to `{s}`"),
                            condition: None,
                            edit: Some(crate::diagnostics::Edit {
                                line,
                                col: col.saturating_sub(width + 1).max(1),
                                len: width,
                                text: s.clone(),
                            }),
                            concept: "struct fields",
                            concept_ref: "@F12",
                        });
                    } else if let Some(declared) = self.sibling_variants_with_method(&t, &field) {
                        // A variant value whose method is declared for its SIBLINGS: the
                        // author called a method, so "Unknown field" names the wrong thing,
                        // and the two cures are a method of its own or a fallback on the enum.
                        let variant = t.source_name(&self.data);
                        let parent = self.data.def(self.data.type_def_nr(&t)).parent();
                        let enum_name = self.data.def(parent).name().to_string();
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "`{variant}` has no method `{field}` — it is declared for {declared} \
                             only.  Give `{variant}` its own `fn {field}(self: {variant})`, or \
                             declare a fallback `fn {field}(self: {enum_name})` for the variants \
                             without one"
                        );
                    } else if let Some(cure) = Self::foreign_member_cure(&t, &field) {
                        // A member spelled as another language spells it (`v.push(x)`,
                        // `s.length`): say what loft writes instead.
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "Unknown field {}.{field} — {cure}",
                            t.source_name(&self.data)
                        );
                    } else {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "Unknown field {}.{field}",
                            t.source_name(&self.data)
                        );
                    }
                }
                // Consume a trailing `(…)` to avoid cascading parse errors.
                if self.lexer.has_token("(") {
                    self.skip_remaining_args();
                }
            }
            // A field the receiver does not declare is no place to store into.  Left as the
            // receiver `Var`, a WRITE (`p.z = 3`) re-typed the receiver on the first pass and
            // reported "Variable 'p' cannot change type from P to integer" instead of the
            // unknown field — the placeholder the variant-field branch above leaves, for the
            // same reason.
            if self.first_pass && matches!(code, Value::Var(_)) {
                *code = Value::Null;
            }
            return Type::Unknown(0);
        }
        // @PLN115 S6 — record the resolved member reference at the member name: a
        // Routine attribute is a METHOD, any other attribute a FIELD.  So `text.len`
        // records Method{text, len} and `p.x` records Field{P, x} — a same-spelled
        // member of another type, or a local of the same name, is thereby excluded.
        if !self.first_pass
            && let Some(fp) = &field_pos
        {
            let len = field.chars().count() as u16;
            match self.data.attr_type(dnr, fnr) {
                Type::Routine(r_nr) => self.record(
                    fp,
                    len,
                    crate::resolution::Resolution::Method {
                        recv_type: dnr,
                        method_def: r_nr,
                    },
                ),
                _ => self.record(
                    fp,
                    len,
                    crate::resolution::Resolution::Field {
                        type_def: dnr,
                        attr: fnr as u16,
                    },
                ),
            }
        }
        if let Type::Routine(r_nr) = self.data.attr_type(dnr, fnr) {
            // @FR-F-Recv — the attribute slot holds the method's NAME (membership, and what
            // every enumeration site reads); WHICH of `m(τ)` / `m(τ?)` a call reaches is
            // `find_fn`'s answer.  Asking it here is what gives `x.m()` and `m(x)` one
            // resolution: taking the slot's routine sent an absent receiver to the dense
            // overload written for a present one, and told the author their receiver was
            // undischarged in a program declaring the overload for exactly that.
            //
            // `find_fn` falls through to a free `n_<name>` and to the built-in operator map
            // when no method matches; those are not candidates here, because reaching this
            // line means the receiver type DOES carry a method of this name.  So the answer
            // is taken only when it is one (`t_` keys the method spellings), and the slot's
            // routine stands otherwise.
            let dispatch = if receiver_optional {
                Type::optional(t.clone())
            } else {
                t.clone()
            };
            // `@FR-Disp-Hint` (@PLN162): the arguments parse under the ONE `t_` candidate the name
            // has at this receiver, else under the slot's routine; the definition the call
            // reaches is selected once the argument types exist (`parse_method_selecting`).
            // A set in which several members take this receiver offers no hint at all: the
            // slot's routine is its FIRST member, and hinting with it typed an untyped `|x|`
            // by declaration order.
            let hint_nr = match self.data.candidates(u16::MAX, &field, &dispatch).as_slice() {
                _ if self.data.receiver_shared_in_set(&field, &dispatch) => u32::MAX,
                [one] if self.data.def(*one).name.starts_with("t_") => *one,
                _ => r_nr,
            };
            if self.lexer.has_token("(") {
                t = self.parse_method_selecting(
                    code,
                    hint_nr,
                    t.clone(),
                    &super::control::MethodSelect::ByName {
                        name: field.clone(),
                        dispatch,
                        fallback: r_nr,
                    },
                );
            } else {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Expect call of method {}.{}",
                    self.data.def(dnr).name(),
                    self.data.attr_name(dnr, fnr)
                );
            }
        } else if self.data.def(dnr).attributes()[fnr].constant {
            if let Some(tp) = self.qualified_variant_literal(dnr, fnr, code) {
                return tp;
            }
            let expr = self.data.attr_value(dnr, fnr);
            // B2-runtime (2026-04-13): `Sig.Idle` on a mixed struct-enum
            // parent resolves `expr` to a bare `Value::Enum(disc, _)` —
            // same type mismatch as the unqualified `Idle` form.  Wrap in
            // the `OpDatabase` + `object_init` record-allocation sequence
            // used by `parse_constant_value` so `var_s: DbRef = …` gets a
            // proper DbRef, not a u8 byte.
            let parent_is_mixed = matches!(self.data.def(dnr).returned(), Type::Enum(_, true, _));
            if parent_is_mixed && !self.first_pass && matches!(expr, Value::Enum(_, _)) {
                let variant_name = self.data.attr_name(dnr, fnr);
                let variant_d_nr = self.data.variant_of(dnr, &variant_name);
                if variant_d_nr != u32::MAX && self.data.def(variant_d_nr).known_type() != u16::MAX
                {
                    let ret = self.data.def(dnr).returned().clone();
                    let w = self.vars.work_refs(&ret, &mut self.lexer);
                    let known_type = i32::from(self.data.def(variant_d_nr).known_type());
                    let mut list = Vec::new();
                    list.push(crate::data::v_set(w, Value::Null));
                    list.push(self.cl("OpDatabase", &[Value::Var(w), Value::Int(known_type)]));
                    self.object_init(
                        &mut list,
                        variant_d_nr,
                        0,
                        &Value::Var(w),
                        &std::collections::HashSet::new(),
                        &std::collections::HashSet::new(),
                    );
                    list.push(Value::Var(w));
                    // `w` is a NORMAL work-ref, freed at scope end — the same discipline
                    // the unqualified form settled in #394, and the reason this path may
                    // not mark it `skip_free`.  Only the ALIAS consumers (assignment,
                    // return) take `w`'s store over, and the ownership-transfer logic
                    // already claims it for them.  Every DEEP-COPY consumer — a vector
                    // element, a struct field, a call argument, a nested vector — copies
                    // the record and orphans `w`, so a `skip_free` here left nothing to
                    // free it (loft#1344: `xs += [V.Null]` leaked while `xs += [Null]`,
                    // the very same value spelled without its enum, did not).
                    // Named by the work-ref it fills, as the unqualified form's block is.
                    *code = crate::data::v_block(
                        list,
                        Type::Enum(dnr, true, crate::data::Deps::frame1(w)),
                        "EnumUnitLit",
                    );
                    self.data.attr_used(dnr, fnr);
                    self.check_visibility("variant", dnr, fnr);
                    return Type::Enum(dnr, true, crate::data::Deps::none());
                }
            }
            self.note_dollar_field(dnr, fnr, code);
            *code = Self::replace_record_ref(expr, &code.clone());
            let dep = Self::receiver_frame_deps(&t);
            t = self.data.attr_type(dnr, fnr);
            for on in dep {
                t = t.depending(on);
            }
        } else {
            let dep = Self::receiver_frame_deps(&t);
            t = self.data.stored_ref_read(self.data.attr_type(dnr, fnr));
            for on in dep {
                t = t.depending(on);
            }
            if let Value::Var(nr) = code {
                t = t.depending(*nr);
            }
            *code = self.get_field(dnr, fnr, code.clone());
            self.member_read = Some((dnr, fnr));
            self.refuse_kept_field_closure(dnr, fnr, &t);
            // Plan-07 phase 4h — count this read for the
            // `not null` field-reminder hint.  Skip stdlib (the
            // suggestion target is user code), skip first pass
            // (counts must be stable; first pass isn't), skip
            // already-`not null` fields (no recommendation
            // possible), skip method-routine reads (constant
            // branch above handled those), and skip when fnr is
            // out of range (defensive — shouldn't happen here).
            if !self.first_pass
                && !self.default
                && fnr != usize::MAX
                && fnr < self.data.def(dnr).attributes().len()
                && self.data.def(dnr).attributes()[fnr].nullable
            {
                let key = (dnr, fnr as u32);
                *self.field_read_counts.entry(key).or_insert(0) += 1;
                // Record this site so `handle_null_coalesce` can
                // mark it defended when `??` follows immediately
                // (`p.field ?? default`).
                self.last_field_read_site = Some(key);
            }
        }
        // A field of a NULLABLE receiver can itself be null (@C80), regardless of the
        // field's declared non-nullness — so it is not "not null" for the redundant-
        // check / redundant-coalesce lints.
        if receiver_nullable && self.expr_not_null {
            self.expr_not_null = false;
            self.expr_not_null_name.clear();
        }
        self.data.attr_used(dnr, fnr);
        self.check_visibility("field", dnr, fnr);
        // a field read produces the field's fact; a METHOD's slot is a routine, and its call
        // already left the call's answer (`parse_method_selecting`)
        if !matches!(self.data.attr_type(dnr, fnr).base(), Type::Routine(_)) {
            self.produced = Some(self.attr_fact_of(dnr, fnr));
        }
        // `@FR-N-Chain` — the receiver's `?` reaches the RESULT TYPE, not just the lints above.
        self.wrap_projection_nullable(&mut t, receiver_optional);
        t
    }

    /// `@FR-N-Chain` — a projection carries its receiver's absence into its own TYPE, so a
    /// chain discharges ONCE at its tail instead of per link.
    ///
    /// `get_field` types the read from the FIELD's declared nullness, which is the field's own
    /// promise and says nothing about whether the receiver is there to hold it: reading `s.f`
    /// on an absent `s: S?` yields the @C80 null whatever `f` declares.  The lint clear beside
    /// this call already knew that — it is why `s.f ?? d` is not reported redundant — but a
    /// lint switch is not a type, and `(N-Store)` reads the type.
    ///
    /// The guards are `wrap_keyed_lookup_nullable`'s, for the same reasons: an UNRESOLVED type
    /// takes no marker (a first-pass `Optional(Unknown)` has no name the rest of the compiler
    /// can print), the null model's switch gates it, and a `__nullable<S>` receiver is already
    /// `S?` in the slot's own spelling (`@FR-L-Null-Tag`), so wrapping it again would mint the
    /// `τ??` that `@FR-N-Idem` forbids and which `Type::optional` cannot see through an `Enum`.
    ///
    /// PLACE position is peeled BEFORE this runs (`@FR-N-Chain-Place`, at the top of `field`),
    /// so a widened chain never reaches a mutating method's dispatch.  Assignment targets are
    /// already covered one door over: the chokepoint peels a discharge off a target instead of
    /// reading one, and `??` on a place is refused outright.
    fn wrap_projection_nullable(&mut self, t: &mut Type, receiver_optional: bool) {
        if receiver_optional
            && !t.is_unknown()
            && !matches!(t, Type::Optional(_))
            // `@FR-N-Opt`'s side condition, from its ONE home.  This list used to be spelled
            // out here and was the only construction site that asked at all; the comment beside
            // it said so and named what that costs — *"every bare `Type::Function` match
            // downstream then misses it"*.  Both other constructors have it now, and the
            // predicate is `crate::data::has_null`.
            && crate::data::has_null(t)
            && crate::keys::pln25_dn1_enabled()
            && self.tagged_pointer_type(t).is_none()
        {
            *t = Type::optional(t.clone());
        }
    }

    /// Consume remaining function call arguments after `(` has already been consumed.
    /// Handle `v.map(fn)` / `v.filter(fn)` / `v.reduce(fn)` method syntax.
    /// `@FR-Col-Lookup` — a keyed POINT lookup answers `τ?`, because an absent key yields the
    /// null record.  ONE home for the two arms that perform one (`hash`/`spatial`/`trie`, and
    /// `sorted`/`index`), so a kind added to either cannot end up with the other's answer.
    ///
    /// The rule has said this since it was written; what it lacked was a TYPE.  Its own cited
    /// anchor is the `expr_not_null` LINT clear beside each call site — a citation that
    /// RESOLVES and does not ENFORCE, which is how `collections.md` could read `OPEN: 0` over a
    /// live gap.  A lookup that missed in a PRESENT collection bound into a non-null slot in
    /// silence, on all four keyed kinds, so the receiver's `?` was never the axis
    /// (`D-col-lookup`; the receiver-absent half is `D-Null-Recv`, closed separately).
    ///
    /// `point_lookup` is false for a spatial or trie RANGE slice, which answers the COLLECTION
    /// for an enclosing `for` to iterate — iterating one is total, and there is no absence
    /// there to discharge.
    ///
    /// Both guards are the vector arm's and both are load-bearing: `pln25_dn1_enabled` is the
    /// null model's switch, and `tagged_pointer_type` keeps a `__nullable<S>` element — already
    /// the slot's own spelling of `S?` (`@FR-L-Null-Tag`) — from becoming the `τ??` that
    /// `@FR-N-Idem` forbids, which `Type::optional` cannot see because the synthetic is an
    /// `Enum` to it.
    fn wrap_keyed_lookup_nullable(&mut self, elm_type: &mut Type, point_lookup: bool) {
        // An UNRESOLVED element type takes no marker.  `Optional(Unknown)` is not a type the
        // rest of the compiler can name — it surfaces as *"Unknown type unknown(730)?"* — and a
        // first-pass lookup whose element has not been resolved yet is exactly that.  The
        // nullability is a property of the LOOKUP and survives to the second pass, where the
        // element type is known and this wraps it then.
        if point_lookup
            && !elm_type.is_unknown()
            // `@FR-N-Opt`'s side condition — a keyed miss answers `τ?`, so `(Col-Lookup)` owes
            // it exactly as `(N-Domain)` and `(N-Chain)` do.  It asked nothing until now, which
            // is latent rather than harmless: it needs only a keyed collection whose ELEMENT is
            // a fn-ref to mint a type nothing downstream expects.  `constructs_optional` and not
            // `has_null`, because the TUPLE's cure is to build `(T-Absent)`'s member-nullable
            // form and not to stop marking absence — `D-tup-10`, and its doc has the reading.
            && crate::data::constructs_optional(elm_type)
            && crate::keys::pln25_dn1_enabled()
            && self.tagged_pointer_type(elm_type).is_none()
        {
            *elm_type = Type::optional(elm_type.clone());
        }
    }

    /// Consume the argument list of a call this pass cannot resolve, leaving the
    /// cursor after the `)`.
    ///
    /// Both callers reach it with the callee unknown — the first pass, before the
    /// method it names has been read, and the error path for a member that does not
    /// exist — so nothing here can look a parameter up. It still has to accept every
    /// argument spelling the language has, and a NAMED argument (`name: value`) is
    /// one of them: `name` is not an expression, so parsing it as one stopped at the
    /// `:` and reported `Expect token )`.
    ///
    /// That made a legal call depend on where its method was DECLARED — `r.render(dry:
    /// true)` compiled with `render` above the caller and failed with it below —
    /// and it swallowed the one message worth reading, turning `s.nosuch(width: 3)`
    /// into five cascading errors with no `Unknown field` among them.
    pub(crate) fn skip_remaining_args(&mut self) {
        loop {
            if self.lexer.peek_token(")") {
                break;
            }
            if self.lexer.peek_named_arg().is_some() {
                self.lexer.has_identifier();
                self.lexer.has_token(":");
            }
            let mut p = Value::Null;
            self.expression(&mut p);
            if !self.lexer.has_token(",") {
                break;
            }
        }
        self.lexer.token(")");
    }

    /// May the variant tag of the value `recv` be asked beside its field — is it read twice without
    /// an effect?  A place is, and so is a tuple member at any depth.
    fn tag_may_be_asked(&self, recv: &Value) -> bool {
        recv.is_place_read(&self.data)
            || crate::parser::expressions::extract_nested_tuple_lhs(recv).is_some()
    }

    /// loft#980 — a struct-enum field access that only SOME variants answer.
    ///
    /// `c.field` resolves at COMPILE time to the first variant declaring the name, and
    /// the layout gives a shared name+type one slot — so the read is right for the
    /// variants that declare it and reads another variant's bytes for the rest. The tag
    /// is never consulted, on either backend, and nothing said so: `a.n` on an `Anon`
    /// answered `Anon.k`'s value as if it were `Named.n`, and `a.label = "x"` wrote into
    /// a record whose tag still says `Anon` — after which `match` still reports `Anon`.
    ///
    /// Direct access STAYS. It is what `@C89`
    /// permanently decided enum payloads are for — named fields you read straight,
    /// with matching for *dispatch*, never for *extraction* — and the common-prefix case
    /// (every variant declares it) is correct today and stays silent here. The silence
    /// on the PARTIAL case was the defect.
    ///
    /// `warning`, not advice, by the tier rule: ignoring it can produce a wrong result,
    /// and it already has — the value read is another variant's, typed as this one's.
    /// Quiet for a synthetic `__nullable<S>`, whose payload access is @PLN25's null
    /// model rather than a user-visible variant question.
    fn warn_unchecked_variant_field(
        &mut self,
        enum_d: u32,
        field: &str,
        owning: &[u32],
        total: usize,
        recv: &Value,
        guarded: bool,
    ) {
        if self.first_pass || crate::keys::no_variant_field_warning() {
            return;
        }
        let mut names: Vec<String> = owning
            .iter()
            .map(|&v| self.data.def(v).original_name().clone())
            .collect();
        names.sort();
        let have = names.join("`, `");
        let display = self.data.def(enum_d).original_name().clone();
        // The SPELLED name: an arm's capture is the variable `w#1`, which no program wrote.
        let subject = match recv.unspan() {
            Value::Var(v) if *v < self.vars.count() => self
                .vars
                .name(*v)
                .split('#')
                .next()
                .unwrap_or("")
                .to_string(),
            _ => "the value".to_string(),
        };
        let first = names[0].clone();
        // Two different facts, and the message must not claim the other one's. A PLACE
        // receiver is tag-guarded, so the miss is answerable — null, and the write ignored.
        // A receiver that is a call is NOT guarded (the guard reads it twice), so it keeps
        // the unchecked access, and the cure it needs is to bind it first.
        let effect = if guarded {
            "on any other one the read answers null and a write to it is IGNORED".to_string()
        } else {
            format!(
                "and it is not a place, so the tag cannot be read without evaluating it \
                 twice — on any other variant this reads THAT variant's bytes at \
                 `{field}`'s offset, and a write lands there leaving the tag alone. Bind \
                 it to a local first"
            )
        };
        diagnostic!(
            self.lexer,
            Level::Warning,
            code = "variant-field-unchecked",
            "only `{have}` of `{display}`'s {total} variants declare `{field}`, and this \
access does not check which variant `{subject}` holds — {effect}. \
Reach it per-variant: `if {subject} is {first} {{ {field} }} {{ … }}`, or `match`"
        );
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: format!("bind `{field}` inside `if {subject} is {first} {{ {field} }}`"),
            condition: Some(format!(
                "if `{subject}` can only ever be `{first}` here, the read is already right \
                 — say so with the pattern and the compiler checks it for you"
            )),
            edit: None,
            concept: "pattern matching",
            concept_ref: "@F29",
        });
    }

    /// loft#980 — make a PARTIAL struct-enum field access answer for the variant the
    /// value actually holds.
    ///
    /// `c.field` resolves at COMPILE time to the first variant declaring the name and then
    /// reads that offset whatever the tag says, so `a.n` on an `Anon` answered `Anon.k`'s
    /// bytes as `Named.n`, and `a.label = "x"` wrote into a record whose tag still said
    /// `Anon`. The tag was never consulted.
    ///
    /// The guard goes on the RECEIVER, not the access:
    /// `if tag(c) ∈ declaring { c } else { null }`. A null receiver ALREADY reads as null
    /// and ALREADY swallows a write, on both backends — so the read answers the type's
    /// sentinel (the same answer @C80 gives a hash miss or an out-of-range index) and the
    /// write is suppressed, with no new opcode. And because only the receiver changed, the
    /// access is still a PLACE: the assignment path needs no lvalue notion for a guarded
    /// read, which is what made the write half unbuildable when the guard wrapped the
    /// access instead.
    ///
    /// Returns the receiver UNCHANGED — no tag read, no cost — when the question does not
    /// arise:
    /// * every variant declares the field — read at one offset when the variants agree on it,
    ///   else through the tag-switching getter (`variant_field_getter`, loft#2441);
    /// * the enum is a synthetic `__nullable<S>`, whose payload access is @PLN25's null
    ///   model rather than a user-visible variant question (guarding it would make
    ///   `v[i].field` answer null);
    /// * the receiver is not a PLACE READ. The guard reads it twice — once for the tag,
    ///   once as the value — which is what a struct-enum `match` does with its subject and
    ///   is safe only for an expression that allocates nothing and calls nothing. A
    ///   receiver that is a CALL keeps today's unchecked access, and the warning that names
    ///   it, rather than being evaluated twice.
    fn guard_variant_receiver(
        &mut self,
        enum_d: u32,
        field: &str,
        tp: &Type,
        recv: Value,
    ) -> Value {
        if self.data.def(enum_d).name.starts_with("__nullable<") {
            return recv;
        }
        let (owning, total) = self.variants_declaring_field(enum_d, field, tp);
        if owning.is_empty() || owning.len() >= total {
            return recv;
        }
        // ONE derivation decides both the guard and what the diagnostic says: a message
        // describing behaviour the compiler no longer has is worse than none.
        // loft#2025 — a match arm's root capture (`w: Circle { r } => …`) holds the variant its
        // pattern fixed: the arm is the check, so the access is settled and needs no guard.
        if let Value::Var(v) = recv.unspan()
            && self
                .capture_variant
                .get(v)
                .is_some_and(|d| owning.contains(d))
        {
            return recv;
        }
        let mut discs: Vec<i32> = owning
            .iter()
            .map(|&v| self.variant_disc(enum_d, true, v, ""))
            .collect();
        discs.sort_unstable();
        discs.dedup();
        if !discs.contains(&0)
            && self
                .variant_proven
                .iter()
                .rev()
                .find(|(p, _)| crate::data::same_read_place(&self.data, p, &recv))
                .is_some_and(|(_, proven)| {
                    !proven.is_empty() && proven.iter().all(|d| discs.contains(d))
                })
        {
            return recv;
        }
        let guarded = self.tag_may_be_asked(&recv);
        self.warn_unchecked_variant_field(enum_d, field, &owning, total, &recv, guarded);
        if !guarded {
            return recv;
        }
        // A disc of 0 is `variant_disc`'s "could not resolve" answer, not a real struct-enum
        // tag (they are +1-biased). Guarding on it would test against a tag no value carries
        // and turn every access into null, so leave the access unchecked instead.
        if discs.contains(&0) {
            return recv;
        }
        let tag = self.elem_tag_int(recv.clone());
        let mut cond = self.cl("OpEqInt", &[tag.clone(), Value::Int(discs[0])]);
        for &d in &discs[1..] {
            let next = self.cl("OpEqInt", &[tag.clone(), Value::Int(d)]);
            cond = v_if(cond, Value::Boolean(true), next);
        }
        let absent = self.cl("OpNullRefSentinel", &[]);
        v_if(cond, recv, absent)
    }

    /// The name of the block [`Self::variant_field_getter`] builds; an assignment recognises
    /// its target by it.
    pub(crate) const VARIANT_FIELD: &'static str = "variant field";

    /// loft#2441, `@FR-C-Var` — `e.n` answers the `n` of the variant `e` HOLDS.
    ///
    /// Each variant is laid out on its own (`calc::calculate_positions` packs by size), so a
    /// field every variant declares at one type can still sit at a different offset in each:
    /// `KFire { n, s: text }` puts `n` at 8 and `KIce { m, n }` at 16.  One read at the first
    /// declaring variant's offset answered `KIce.m` for a `KIce`, silently, on both backends.
    /// Where the declaring variants disagree on the offset, the read is a getter that switches
    /// on the tag — one read per offset, each at the offset of the variants that have it; a
    /// variant declaring no such field reads the type's null, as the partial guard (loft#980)
    /// answers.  `None` when every declaring variant agrees: the one read is right.
    ///
    /// The tag and the field are read from the same receiver, so it must be a place a second
    /// read finds unchanged; any other receiver is refused, naming the cure (bind it first).
    fn variant_field_getter(
        &mut self,
        enum_d: u32,
        field: &str,
        tp: &Type,
        place: &Value,
    ) -> Option<Value> {
        if self.data.def(enum_d).name.starts_with("__nullable<") {
            return None;
        }
        let (owning, total) = self.variants_declaring_field(enum_d, field, tp);
        // (offset, the variants holding the field there, one of them to read through)
        let mut groups: Vec<(u16, Vec<u32>)> = Vec::new();
        for v in &owning {
            let pos = self.field_position(*v, field);
            match groups.iter_mut().find(|(p, _)| *p == pos) {
                Some((_, vs)) => vs.push(*v),
                None => groups.push((pos, vec![*v])),
            }
        }
        if groups.len() < 2 {
            return None;
        }
        // Code that already knows the variant — a match arm's root capture, or a place an `is`
        // test proved — reads that variant's field directly, at its own offset.
        let known = match place.unspan() {
            Value::Var(v) => self.capture_variant.get(v).copied(),
            _ => None,
        }
        .or_else(|| {
            let proven = self
                .variant_proven
                .iter()
                .rev()
                .find(|(p, _)| crate::data::same_read_place(&self.data, p, place))
                .map(|(_, proven)| proven.clone())?;
            let matched: Vec<u32> = owning
                .iter()
                .copied()
                .filter(|v| proven.contains(&self.variant_disc(enum_d, true, *v, "")))
                .collect();
            let first = *matched.first()?;
            let pos0 = self.field_position(first, field);
            matched
                .iter()
                .all(|v| self.field_position(*v, field) == pos0)
                .then_some(first)
        });
        if let Some(v) = known.filter(|v| owning.contains(v)) {
            let a = self.data.attr(v, field);
            return Some(self.get_field(v, a, place.clone()));
        }
        if !self.tag_may_be_asked(place) {
            let display = self.data.def(enum_d).original_name().clone();
            diagnostic!(
                self.lexer,
                Level::Error,
                "`{field}` sits at a different offset in each variant of `{display}` that declares \
                 it, so reading it needs the value's tag, and this value is not a place the tag can \
                 be read from without evaluating it twice — bind it to a local first"
            );
            return Some(Value::Null);
        }
        let read = |this: &mut Self, v: u32| {
            let a = this.data.attr(v, field);
            this.get_field(v, a, place.clone())
        };
        let mut chain = if owning.len() < total {
            let absent = self.cl("OpNullRefSentinel", &[]);
            let a = self.data.attr(owning[0], field);
            self.get_field(owning[0], a, absent)
        } else {
            let (_, vs) = groups.pop().expect("two groups");
            read(self, vs[0])
        };
        while let Some((_, vs)) = groups.pop() {
            let tag = self.elem_tag_int(place.clone());
            let mut cond = Value::Null;
            for v in &vs {
                let disc = self.variant_disc(enum_d, true, *v, "");
                let test = self.cl("OpEqInt", &[tag.clone(), Value::Int(disc)]);
                cond = if cond == Value::Null {
                    test
                } else {
                    v_if(cond, Value::Boolean(true), test)
                };
            }
            let arm = read(self, vs[0]);
            chain = v_if(cond, arm, chain);
        }
        Some(v_block(vec![chain], tp.clone(), Self::VARIANT_FIELD))
    }

    /// The variants of `enum_d_nr` that declare `field` at the same TYPE as
    /// `(found_d_nr, found_fnr)`, and how many variants the enum has in total.
    ///
    /// A struct-enum field access resolves at compile time to the first variant
    /// declaring the name, and the layout puts a shared name+type at a shared offset —
    /// so the read is right for exactly these variants and reads another variant's
    /// bytes for the rest (loft#980).  Equal counts mean every variant has it, which is
    /// the common-prefix case C89 promises works and needs no tag check at all.
    pub(crate) fn variants_declaring_field(
        &self,
        enum_d_nr: u32,
        field: &str,
        tp: &Type,
    ) -> (Vec<u32>, usize) {
        let mut owning = Vec::new();
        let mut total = 0usize;
        for a_nr in 0..self.data.attributes(enum_d_nr) {
            let a_name = self.data.attr_name(enum_d_nr, a_nr);
            let variant_d_nr = self.data.variant_of(enum_d_nr, &a_name);
            if variant_d_nr == u32::MAX {
                continue;
            }
            total += 1;
            let f = self.data.attr(variant_d_nr, field);
            // Compared WITHOUT deps: two variants declaring the same field differ in the
            // borrow their access records, which says nothing about whether the layout
            // gave them one slot — the question here.
            if f != usize::MAX
                && self
                    .data
                    .attr_type(variant_d_nr, f)
                    .unrewritten()
                    .without_deps()
                    == tp.unrewritten().without_deps()
            {
                owning.push(variant_d_nr);
            }
        }
        (owning, total)
    }

    /// Search for `field` in the variant structs of a polymorphic enum.
    /// Returns `(variant_d_nr, attr_nr)` if found.
    pub(crate) fn find_poly_enum_field(&self, enum_d_nr: u32, field: &str) -> Option<(u32, usize)> {
        for a_nr in 0..self.data.attributes(enum_d_nr) {
            let a_name = self.data.attr_name(enum_d_nr, a_nr);
            // @PLN22 Phase 1 — resolve the variant within its enum via the
            // variant_of chokepoint, not the bare global def_nr.
            let variant_d_nr = self.data.variant_of(enum_d_nr, &a_name);
            if variant_d_nr == u32::MAX {
                continue;
            }
            let f = self.data.attr(variant_d_nr, field);
            if f != usize::MAX {
                return Some((variant_d_nr, f));
            }
        }
        None
    }

    /// `v.clear()` and `clear(v)` where the clear owes more than a length reset: the vector
    /// holds a linked group's records, so the sibling views empty with it (`@FR-Col-Group`),
    /// or its element type is linked, so each record is released and a stored reference to
    /// one reads null (`@FR-H-Removed`).  The ops are `v = []`'s (`Parser::clear_vector_at`),
    /// so every spelling of a clear answers alike.  `None` keeps the plain `clear` call.
    pub(crate) fn vector_clear_lowering(
        &mut self,
        place: &Value,
        vec_tp: &Type,
    ) -> Option<Vec<Value>> {
        if self.first_pass {
            return None;
        }
        let mut place = place.clone();
        let mut ops = self.open_checked(&mut place, vec_tp, &[]);
        let holders = self.group_holders(&place, None);
        if !self.in_group(&holders) && self.linked_clear_release(&place, Some(vec_tp)).is_none() {
            return None;
        }
        ops.extend(self.clear_vector_at(&place, &holders, Some(vec_tp)));
        Some(ops)
    }

    /// `v.remove(i)` — answers whether `i` named an element.  On the vector member of a
    /// linked group the element leaves every keyed sibling first (`group_elem_write`), so the
    /// removal means the same thing whichever member it is spelled through.
    pub(crate) fn vector_operations(
        &mut self,
        code: &mut Value,
        field: &str,
        e_tp: i32,
        vec_tp: &Type,
    ) -> bool {
        if field == "remove" {
            // @FR-Col-RemoveDense — the successors slide down by ONE element, and the slide
            // is measured in the ELEMENT's width (@FR-H-Stride).  This is where that width is decided: the
            // element db type the vector's STORAGE was built with, not the one the DEF names.  Six integer widths share the one `integer` def, so a
            // def carries no width: `remove_vector_at` took the element's stride from it
            // and slid the tail eight bytes per element whatever the declaration said, so
            // a `vector<u8>` read past its live data while `len` stayed right.
            // `vector_element_type` is the one home the storage is registered through
            // (`narrow_vector_content`), so the removal and the layout cannot disagree.
            let e_tp = match vec_tp {
                Type::Vector(content, _) => self
                    .data
                    .vector_element_type(content, &mut self.database)
                    .map_or(e_tp, i32::from),
                _ => e_tp,
            };
            self.lexer.token("(");
            let (tps, ls) = self.parse_parameters();
            self.note_list_write(
                "remove",
                std::slice::from_ref(code),
                std::slice::from_ref(vec_tp),
            );
            let mut cd = ls[0].clone();
            // validate types
            if tps.len() != 1 || !self.convert(&mut cd, &tps[0], &crate::data::I32) {
                diagnostic!(self.lexer, Level::Error, "Invalid index in remove");
            }
            let place = code.clone();
            let opened = self.open_checked(code, vec_tp, std::slice::from_ref(&cd));
            let elem = self.cl("OpVectorRef", &[code.clone(), cd.clone()]);
            // Typed as the element PLACE resolves — deps included — so the temporary that
            // binds it is a borrow of the vector on both backends; without the deps the
            // native emitter reads the bind as owning and deep-copies the record, and the
            // unlinks then run on the copy (@FR-B-Copy, @FR-O-NoDiverge).
            let mut elem_tp = self.index_type(vec_tp);
            for on in vec_tp.depend() {
                elem_tp = elem_tp.depending(on);
            }
            let coll = code.clone();
            if let Some(ops) =
                self.group_elem_write(&elem, &elem_tp, &Value::Null, false, |p, _, place| {
                    let idx = match place.unspan() {
                        Value::Call(_, a) => a.last().cloned().unwrap_or(Value::Null),
                        _ => Value::Null,
                    };
                    p.cl("OpRemoveVector", &[coll.clone(), Value::Int(e_tp), idx])
                })
            {
                let ops = [opened, ops].concat();
                let grouped = v_block(ops, Type::Boolean, "group_elem_remove");
                let index = cd.clone();
                *code = self.grouped_or_alone(
                    &place,
                    &[index],
                    grouped,
                    |p| p.remove_at(&place, cd, e_tp, &elem_tp),
                    &Type::Boolean,
                );
            } else {
                *code = self.remove_at(code, cd, e_tp, &elem_tp);
            }
            true
        } else {
            false
        }
    }

    /// The removal of element `index` from `list`, whose storage holds elements of type `e_tp`.
    fn remove_at(&mut self, list: &Value, cd: Value, e_tp: i32, elem_tp: &Type) -> Value {
        if !self.first_pass
                && self.data.type_holds_generator(elem_tp)
                && let at = self.create_unique("rm_at", &self.count_type())
                // The element read `v[i]` makes: a linked record through its pointer, an
                // inline one — a handle included — at its stride.  The index is bound once:
                // the element's release and its removal both read it.
                && let elem = if self.database.is_linked(e_tp as u16) {
                    self.cl("OpVectorRef", &[list.clone(), Value::Var(at)])
                } else {
                    let size = i32::from(self.database.size(e_tp as u16));
                    self.cl("OpGetVector", &[list.clone(), Value::Int(size), Value::Var(at)])
                }
                && let Some(release) = self.element_frame_release(elem_tp, &elem)
        {
            let remove = self.cl(
                "OpRemoveVector",
                &[list.clone(), Value::Int(e_tp), Value::Var(at)],
            );
            v_block(
                vec![v_set(at, cd), release, remove],
                Type::Boolean,
                "frame_remove",
            )
        } else {
            self.cl("OpRemoveVector", &[list.clone(), Value::Int(e_tp), cd])
        }
    }

    /// @FR-G-Hold — the release of the generator frames the element `elem` holds, run before it is removed —
    /// or `None` where it holds none this can reach.  Removing an element releases
    /// what it owned (`@FR-Col-RemoveDense`, `Stores::remove_vector_at`), and a generator's
    /// frame is owned data, but the store walk cannot reach one — a frame lives in the
    /// coroutine table, not in a store.  So the handles are read out here: the element's own
    /// (`elem` is its SLOT), a record's handle fields, and those of its inline records, its
    /// vectors' elements and its keyed collections' records (`Self::keyed_frame_release`).
    /// Only the handles: an `OpDrop` hook beside them stays the author's (`(H-Drop-Not)`).
    /// Everything runs under a presence test of the element, so an index past the end
    /// releases nothing.
    pub(crate) fn element_frame_release(&mut self, elem_tp: &Type, elem: &Value) -> Option<Value> {
        if !self.data.type_holds_generator(elem_tp) {
            return None;
        }
        let mut ops = Vec::new();
        match elem_tp.base() {
            Type::Iterator(..) => {
                let handle = self.cl("OpGetDbRef", &[elem.clone(), Value::Int(0)]);
                ops.push(self.cl("OpFreeRef", &[handle]));
            }
            Type::Reference(d, _) => {
                if !self.record_frame_release(*d, elem, 0, &mut ops) {
                    return None;
                }
            }
            // A vector element: the slot holds the vector, read as `v[i]` reads it.
            Type::Vector(content, _) => {
                let content = (**content).clone();
                let db_vec = self
                    .data
                    .vector_element_type(elem_tp.base(), &mut self.database)?;
                if !self.vector_frame_release(elem, &content, db_vec, &mut ops) {
                    return None;
                }
            }
            _ => return None,
        }
        let present = self.cl("OpConvBoolFromRef", std::slice::from_ref(elem));
        Some(v_if(present, Value::Insert(ops), Value::Null))
    }

    /// The walk of the vector `vec` (of database type `db_vec`, elements `elm`) that releases
    /// every generator frame its elements hold — `false` where an element cannot be walked.
    fn vector_frame_release(
        &mut self,
        vec: &Value,
        elm: &Type,
        db_vec: u16,
        ops: &mut Vec<Value>,
    ) -> bool {
        let db_elm = self.database.content(db_vec);
        if db_elm == u16::MAX || self.database.is_linked(db_elm) {
            return false;
        }
        let size = i32::from(self.database.size(db_elm));
        let i = self.create_unique("rel_i", &self.count_type());
        let item = self.cl(
            "OpGetVector",
            &[vec.clone(), Value::Int(size), Value::Var(i)],
        );
        let Some(release) = self.element_frame_release(elm, &item) else {
            return false;
        };
        let len = self.cl("OpLengthVector", std::slice::from_ref(vec));
        let done = self.cl("OpLeInt", &[len, Value::Var(i)]);
        let step = self.cl("OpAddInt", &[Value::Var(i), Value::Int(1)]);
        ops.push(v_set(i, Value::Int(0)));
        ops.push(crate::data::v_loop(
            vec![
                v_if(done, Value::Break(0), Value::Null),
                release,
                v_set(i, step),
            ],
            "release frames",
        ));
        true
    }

    /// @FR-G-Hold — the walk of every record of the KEYED collection `coll` (of type
    /// `coll_tp`) that releases the generator frames the records hold, and nothing else: a
    /// keyed collection's records run no hook (`(H-Drop-Not)`).  A `hash`, `spatial` or
    /// `trie` is walked through the unsorted snapshot of its record numbers a `for` over one
    /// takes (`n_hash_unsorted`, `n_radix_sorted`), freed after the walk; a `sorted` and an
    /// `index` through their own cursor.  `false` where a record cannot be walked.
    pub(crate) fn keyed_frame_release(
        &mut self,
        coll: &Value,
        coll_tp: &Type,
        ops: &mut Vec<Value>,
    ) -> bool {
        let (content, snapshot) = match coll_tp.base() {
            Type::Sorted(c, _, _) | Type::Index(c, _, _) => (*c, None),
            Type::Hash(c, _, _) => (*c, Some("n_hash_unsorted")),
            Type::Radix(c, _, _) | Type::Trie(c, _, _) => (*c, Some("n_radix_sorted")),
            _ => return false,
        };
        let elem_tp = Type::Reference(content, crate::data::Deps::none());
        let tp_id = self.get_type(coll_tp.base());
        if tp_id == u16::MAX {
            return false;
        }
        let mut walked = coll.clone();
        let mut scratch = None;
        if let Some(name) = snapshot {
            let build = self.data.def_nr(name);
            if build == u32::MAX {
                return false;
            }
            // Named as a `for`'s snapshot is, and released by this walk itself —
            // `OpFreeScratch` after the loop, which nothing leaves early — so no scope-exit
            // free is owed: `skip_free`, where a `for`'s snapshot is a VIEW typed with its
            // collection's deps.  Owned and unmarked, it read as a leaked reference to the
            // debug build's `check_ref_leaks`.
            let s = self.create_unique("hash_scratch", &elem_tp);
            self.vars.set_skip_free(s);
            ops.push(v_set(
                s,
                Value::Call(build, vec![coll.clone(), Value::Int(i32::from(tp_id))]),
            ));
            walked = Value::Var(s);
            scratch = Some(s);
        }
        let e = self.create_unique("rel_rec", &elem_tp);
        self.vars.set_skip_free(e);
        let Some(release) = self.element_frame_release(&elem_tp, &Value::Var(e)) else {
            return false;
        };
        let state = self.create_unique("rel_state", &crate::data::I64);
        let mut start = Vec::new();
        self.fill_iter(&mut start, &mut walked.clone(), coll_tp.base(), true, true);
        start.push(Value::Int(0));
        start.push(Value::Int(0));
        let mut step = vec![Value::Var(state)];
        self.fill_iter(&mut step, &mut walked.clone(), coll_tp.base(), false, true);
        let live = self.cl("OpConvBoolFromRef", &[Value::Var(e)]);
        ops.push(v_set(state, self.cl("OpIterate", &start)));
        ops.push(crate::data::v_loop(
            vec![
                v_set(e, self.cl("OpStep", &step)),
                v_if(
                    live,
                    release,
                    v_block(vec![Value::Break(0)], Type::Void, "break"),
                ),
            ],
            "release frames",
        ));
        if let Some(s) = scratch {
            ops.extend(self.release_scratch(s));
        }
        true
    }

    /// The releases of the generator handles a `d_nr` record at `rec` (offset `base`) holds —
    /// `false` where one sits somewhere this does not walk.
    fn record_frame_release(
        &mut self,
        d_nr: u32,
        rec: &Value,
        base: u16,
        ops: &mut Vec<Value>,
    ) -> bool {
        let kt = self.data.def(d_nr).known_type();
        let attrs: Vec<(String, Type)> = self
            .data
            .def(d_nr)
            .attributes
            .iter()
            .filter(|a| self.data.type_holds_generator(&a.typedef))
            .map(|a| (a.name.clone(), a.typedef.clone()))
            .collect();
        for (name, tp) in attrs {
            let pos = self.database.position(kt, &name);
            let content = match &self.database.types[kt as usize].parts {
                Parts::Struct(fs) => fs.iter().find(|f| f.name == name).map(|f| f.content),
                _ => None,
            };
            let (Some(content), true) = (content, pos != u16::MAX) else {
                return false;
            };
            let at = base + pos;
            match tp.base() {
                Type::Iterator(..) => {
                    let handle = self.cl("OpGetDbRef", &[rec.clone(), Value::Int(i32::from(at))]);
                    ops.push(self.cl("OpFreeRef", &[handle]));
                }
                Type::Reference(sub, _) if self.database.is_struct(content) => {
                    if !self.record_frame_release(*sub, rec, at, ops) {
                        return false;
                    }
                }
                Type::Vector(elm, _) => {
                    let field = self.cl(
                        "OpGetField",
                        &[
                            rec.clone(),
                            Value::Int(i32::from(at)),
                            Value::Int(i32::from(content)),
                        ],
                    );
                    if !self.vector_frame_release(&field, &elm.clone(), content, ops) {
                        return false;
                    }
                }
                // A keyed collection field: walked here, as its type's frames walk
                // walks it — that function is made after the parse, which a removal written
                // in the program precedes.
                keyed if self.data.keyed_holds_generator(keyed) => {
                    let field = self.cl(
                        "OpGetField",
                        &[
                            rec.clone(),
                            Value::Int(i32::from(at)),
                            Value::Int(i32::from(content)),
                        ],
                    );
                    let keyed = keyed.clone();
                    if !self.keyed_frame_release(&field, &keyed, ops) {
                        return false;
                    }
                }
                _ => return false,
            }
        }
        true
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn parse_index(&mut self, code: &mut Value, tp: &Type) -> Type {
        // `@FR-Slice-Value` — an indexed or re-sliced SLICE (`v[1..][0]`, `v[1..][1..]`) is a
        // vector-typed position like a method's receiver: the slice is materialised as the
        // fresh vector a bind makes (`iterator_as_vector`, the one home), then indexed.
        let mut tp = tp.clone();
        if let Type::Iterator(elm, ..) = tp.base()
            && Self::slice_shaped(code)
        {
            let want = Type::Vector(elm.clone(), crate::data::Deps::none());
            if let Some(vec_tp) = self.iterator_as_vector(code, &tp, &want) {
                tp = vec_tp;
            }
        }
        let tp = &tp;
        let mut t = tp.clone();
        let mut p = Value::Null;
        self.un_ref(&mut t, &mut p);
        // @PLN25 — index/slice dispatch peels an `Optional` receiver (`s: text?;
        // s[i]`, `s[a..b]`) to its base, mirroring method dispatch which already
        // peels (`s.starts_with(..)` works on a `text?`). Inert gate-OFF: no
        // `Optional` is ever constructed, so `.base()` is a no-op. A null-check
        // discharges the value; indexing the null sentinel behaves as gate-OFF.
        // `@FR-N-Domain` — an element
        // read cannot be more non-null than the collection it reads from, so the receiver's `?`
        // has to outlive the peel on the next line and reach the RESULT type.  The peel is what
        // makes `s: text?; s[i]` dispatch at all, and it discards exactly this fact.
        let receiver_optional = matches!(t, Type::Optional(_));
        t = t.base().clone();
        let mut elm_type = self.index_type(&t);
        for on in t.depend() {
            elm_type = elm_type.depending(on);
        }
        /*let nr = if self.types.exists("$") {
            self.types.var_nr("$")
        } else {
            self.create_var("$".to_string(), elm_type.clone())
        };
        self.data.definitions[self.context as usize].variables[nr as usize].uses = 0;
         */
        if let Type::Vector(etp, _) = &t {
            // loft#889 — the same naming the keyed arms below do.  A vector read out of
            // an inline call's FIELD (`make_bag().rows[i]`) views into the bag's store,
            // and the bag has no name until one is bound here.
            let dep = self.container_dep(code, &t);
            let mut subj_tp = if matches!(tp.base(), Type::RefVar(_)) {
                tp.unrewritten()
            } else {
                t.unrewritten()
            };
            if let Some(cv) = dep {
                elm_type = elm_type.depending(cv);
                subj_tp = subj_tp.depending(cv);
            }
            let iter_value = self.parse_vector_index(code, &elm_type, etp, &subj_tp);
            // A `v[i]` read is nullable — an out-of-bounds index yields the
            // null sentinel (exactly what the OOB defensive-check warns
            // about).  Clear `expr_not_null` (mirroring the keyed-collection
            // arms below) so `v[i] ?? default` is NOT flagged
            // "Redundant null coalescing" even when the vector's element
            // type — or the vector field itself — is `not null`.  Without
            // this, indexing a `not null` vector hit two contradictory
            // checks: bare `v[i]` warned OOB while `v[i] ?? d` warned
            // redundant, leaving no clean idiom.  Covers BOTH the scalar
            // path (`parse_vector_index` returns `None`, having mutated
            // `code`) and the iterator path (returns `Some`).
            self.expr_not_null = false;
            self.expr_not_null_name.clear();
            if let Some(value) = iter_value {
                return value;
            }
            if let Some((read, tp)) = self.element_value(code.clone(), &elm_type) {
                *code = read;
                return tp;
            }
            // @PLN25 DN3 (index): a scalar `v[i]` read is nullable (OOB → the null sentinel) unless
            // the index is provably in-bounds (`parse_vector_index` set `last_index_fit` from a
            // constant / for-loop iter var / `if idx < len(v)` guard). Wrap the element type
            // `Optional` so `(N-Store)` forces a `?? d` / `τ?` slot / guard at the store site.
            // The F1a landing (deps Optional-transparency + the corpus/lib migrations) cleared the
            // blast radius, so this is now folded into the DN1 default (was DEV-GATED `LOFT_INDEX_DEV`).
            // A tagged `__nullable<S>` element is ALREADY the slot's spelling of `S?`
            // (`@FR-L-Null-Tag`), and its absence is read through the tag when the value
            // leaves the slot; wrapping it here built `Optional(__nullable<S>)` — the `τ??`
            // `@FR-N-Idem` forbids, which `Type::optional` cannot see because the synthetic
            // is an `Enum` to it — and a `vector<S?>` read by a variable index then typed
            // its local `S?` on one pass and `__nullable<S>?` on the other and refused the
            // program as a type change.
            // `index_provably_fit` trusts the INDEX — the number the developer typed, a loop
            // variable, a bounded computation — and says nothing about whether the
            // COLLECTION exists.  Reading an element of an ABSENT vector yields the element
            // type's null (@C80) whatever the index, so a nullable receiver types the read `τ?`
            // even where the index is trusted, and `@FR-N-Store` asks for the discharge.
            // `@FR-N-Opt`'s side condition — the third constructor, and the one where the
            // missing question was not latent.  A `vector<fn() -> integer>` read by a plain
            // variable index minted `fn?`; `gen_set_first_at_tos` tests `Type::Function` BARE,
            // so the wrapper hid the fn-ref branch from it and the fall-through panicked — an
            // internal compiler error on both backends, for a type the rules never permitted.
            //
            // The same index also mints `(integer, text)?`, which `(T-Absent)` equally forbids,
            // and that one is NOT fixed here: `constructs_optional` keeps it deliberately.
            // Measured — stopping the wrap alone types the read `(integer, text)`, non-null
            // members holding nulls with no diagnostic, which trades a type the language cannot
            // spell for one that lies.  The tuple's cure is `(T-Absent)`'s member-nullable form,
            // and that is `D-tup-10`.
            if crate::keys::pln25_dn1_enabled()
                && (!self.last_index_fit || receiver_optional)
                && crate::data::constructs_optional(&elm_type)
                && self.tagged_pointer_type(&elm_type).is_none()
            {
                elm_type = Type::optional(elm_type);
            }
        } else if matches!(t, Type::Text(_)) {
            let index_start = *self.lexer.peek_pos();
            let index_t = if self.lexer.peek_token("..") {
                p = Value::Int(0);
                self.count_type()
            } else if self.text_rev_subscript() {
                // `@FR-Slice-Value` — a text is not reversed (`rev` takes a range, a vector, a
                // sorted or an index, and no rule reverses a text): `s[rev(a..b)]` is
                // refused by what it asks, where it failed inside a call's arguments with
                // "Expect token )".  The range is read and the subscript stands in as `s[0]`.
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "a text slice is not reversed — `rev` reverses a range, a vector, a sorted or \
                     an index; collect the characters first: `rev([for c in s[a..b] {{ c }}])`"
                );
                p = Value::Int(0);
                self.count_type()
            } else {
                self.expression(&mut p)
            };
            if self.parse_text_index(code, &mut p, &index_t, &index_start) == Type::Character {
                elm_type = Type::Character;
            }
        } else if let Some((el_nr, keys)) = match &t {
            Type::Hash(el, keys, _) | Type::Radix(el, keys, _) => Some((*el, keys.clone())),
            // A trie carries ONE key name; this path wants a list, so wrap rather
            // than fork it — the subscript logic below is identical for every keyed
            // collection, and only the RANGE forms differ (guarded per kind).
            Type::Trie(el, key, _) => Some((*el, vec![key.clone()])),
            _ => None,
        } {
            // @PLN25 E2 — key fields live in the `Some` variant when the element was
            // rewritten to `__nullable<S>`; resolve names against the key-bearing def.
            let el = crate::typedef::key_bearing_def(&self.data, el_nr);
            let mut key_types = Vec::new();
            let mut key_facts = Vec::new();
            for k in &keys {
                key_types.push(self.data.attr_type(el, self.data.attr(el, k)).clone());
                if self.abstract_on() {
                    key_facts.push(self.attr_fact_of(el, self.data.attr(el, k)));
                }
            }
            // @PLN48 S3 — a `spatial` RANGE SLICE `xs[(fx,fy)..(tx,ty)]` /
            // `xs[(fx,fy)..:n]` / `xs[(fx,fy)..]`: iterate the records whose Morton
            // code is in the interval (a bounding box is the raw code interval), in
            // natural order.  Lowers to `n_spatial_range(xs, tp, fx, fy, has_till, tx,
            // ty, limit)` — the same scratch path as iteration — and returns the Radix
            // type so `parse_for` iterates the already-built scratch.  A `(` opens the
            // coordinate tuple.
            // Only a POINT lookup answers an element, and only a point lookup is nullable.  A
            // spatial or trie RANGE slice answers the COLLECTION type for the enclosing `for`
            // to iterate, and iterating one is total — wrapping that in `Optional` would make
            // every slice loop demand a discharge it has no absence to discharge.
            let mut point_lookup = true;
            if matches!(t, Type::Radix(_, _, _)) && self.lexer.peek_token("(") {
                elm_type = self.parse_spatial_slice(code, &t, &key_types);
                point_lookup = false;
            } else if matches!(t, Type::Trie(_, _, _)) {
                // A trie subscript is `t[k]` (exact) or `t[pre..]` (prefix) — which one
                // is only known after the key expression is parsed, so both live in one
                // parse.  A prefix slice returns the Trie type, so the enclosing `for`
                // iterates the scratch the call builds.
                let dep = self.container_dep(code, &t);
                if let Some(slice) = self.parse_trie_slice(code, &t, &key_types) {
                    elm_type = slice;
                    point_lookup = false;
                } else if let Some(cv) = dep {
                    elm_type = elm_type.depending(cv);
                }
            } else {
                let dep = self.container_dep(code, &t);
                self.pending_key_facts = std::mem::take(&mut key_facts);
                self.parse_key(code, &t, &key_types);
                if let Some(cv) = dep {
                    elm_type = elm_type.depending(cv);
                }
            }
            // A keyed-collection lookup RESULT is nullable (an absent
            // key returns the null record).  `parse_key` parsed the KEY last,
            // so `expr_not_null` still reflects the key (e.g. a `not null`
            // field) — clear it so a following `lookup == null` membership
            // test doesn't fire a bogus "Redundant null check" attributed to
            // the key.
            self.expr_not_null = false;
            self.expr_not_null_name.clear();
            // …and the same `Value::Iter` check as the `Sorted`/`Index` arm below, so the two
            // arms answer "was this a point lookup?" the same way.  `point_lookup` is set by
            // the SHAPE tests above (a spatial `(`, a trie prefix); this adds what only
            // `parse_key` knows, and neither arm can now wrap an iterator.
            let point_lookup = point_lookup && !matches!(code.unspan(), Value::Iter(..));
            self.wrap_keyed_lookup_nullable(&mut elm_type, point_lookup);
            // `@FR-N-Domain` — an ABSENT keyed collection has no entry to answer with, so the
            // lookup is `τ?` whatever the key.  (The lookup's OWN nullability for a present
            // collection with a missing key is `(Col-Lookup)`, still carried by the
            // `expr_not_null` clear above rather than by the type.)
            //
            // DERIVED, not assumed: `parse_key` answers an ITERATOR for a PARTIAL key
            // (`m[1]` on a two-key kind is `m[1..=1]`) and for the `..` range form, and an
            // iterator is not a value `(Col-Lookup)` types `τ?`.  Wrapping one lost the
            // *"Cannot assign null to a partial-key lookup"* refusal, because the assignment
            // router does not expect an iterator carrying a `?` — while the partial-key READ
            // stayed diagnosed, so the shape looked covered (loft2-27, on the sibling leg).
            if receiver_optional
                && self.tagged_pointer_type(&elm_type).is_none()
                && !matches!(code.unspan(), Value::Iter(..))
            {
                elm_type = Type::optional(elm_type);
            }
        } else if let Type::Sorted(el, keys, _) | Type::Index(el, keys, _) = &t {
            let el = crate::typedef::key_bearing_def(&self.data, *el);
            let mut key_types = Vec::new();
            let mut key_facts = Vec::new();
            for (k, _) in keys {
                key_types.push(self.data.attr_type(el, self.data.attr(el, k)).clone());
                if self.abstract_on() {
                    key_facts.push(self.attr_fact_of(el, self.data.attr(el, k)));
                }
            }
            let dep = self.container_dep(code, &t);
            self.pending_key_facts = std::mem::take(&mut key_facts);
            self.parse_key(code, &t, &key_types);
            if let Some(cv) = Self::held_range_source(code).or(dep) {
                elm_type = elm_type.depending(cv);
            }
            // See the Hash/Radix arm above; the lookup result is nullable.
            self.expr_not_null = false;
            self.expr_not_null_name.clear();
            // Whether this arrival is a POINT lookup is DERIVED, never asserted.  The claim
            // here used to be "`sorted` / `index` subscripting has no RANGE form here, so
            // every arrival is a point lookup", and it is false twice over: `parse_key`
            // builds a `Value::Iter` for a PARTIAL key (`idx[k1]` on a two-key index,
            // rewritten `idx[k1..=k1]`) and for the `..` RANGE form, both inside the call
            // just made.  Wrapping either in `Optional` is exactly what `(Col-Lookup)`
            // forbids — a slice answers the COLLECTION for an enclosing `for`, and
            // iterating one is total.
            //
            // Measured cost of the assertion: `db.pe_map[1] = null` on a two-key `index`
            // lost its refusal ("Cannot assign null to a partial-key lookup"), because the
            // iterator arrived carrying a `?` the assignment router does not expect.  The
            // partial-key READ was still named, so the file looked diagnosed while the
            // statement it refused went through.
            //
            // `Value::Iter` is the one observable that answers for both spellings, so ask
            // the CODE what `parse_key` produced rather than predicting it from the type.
            let answered_an_iterator = matches!(code.unspan(), Value::Iter(..));
            self.wrap_keyed_lookup_nullable(&mut elm_type, !answered_an_iterator);
            // `@FR-N-Domain` — see the Hash/Radix arm above; an absent collection has no
            // entry to answer with whatever the key.
            // The same derived fact gates `(N-Domain)`: an iterator is not a value that can
            // be absent, so wrapping it here loses the refusal the same way the wrap above did.
            if receiver_optional
                && self.tagged_pointer_type(&elm_type).is_none()
                && !answered_an_iterator
            {
                elm_type = Type::optional(elm_type);
            }
        } else if let Type::Reference(d, _) | Type::Enum(d, _, _) = t.base()
            && !self.data.is_type_var_placeholder(*d)
            && !self.data.def(*d).is_stdlib()
            && matches!(
                self.data.def_type(*d),
                DefType::Struct | DefType::Enum | DefType::EnumValue
            )
        {
            // `@C132` (@PLN182 Q10) — `[…]` belongs to the built-in collections; a program's type
            // has no subscript.  Every index is read, so `m[r, c]` is one refusal and not a
            // syntax-error cascade at the comma.
            let name = self.data.def(*d).name().to_string();
            self.skip_bracket_content();
            // Not the receiver either: `b[0] = 9` must not read as `b = 9`.
            *code = Value::Null;
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`{name}` cannot be indexed: `[…]` belongs to the built-in collections — \
                     give `{name}` a method that reads an element, and call it"
                );
            }
            return Type::Never;
        } else if t.is_unknown() {
            // Pass-1 Unknown receiver: consume the
            // entire bracket content including range syntax
            // (`a..b`, `a..=b`, `a..`, `..b`, `..`) so the outer
            // caller's `]` consumption matches and no spurious
            // "Expect token ]" / "Expect token ;" cascade fires.
            // Pass-2 (with all defs registered) re-parses the body
            // cleanly and dispatches correctly — or emits the real
            // diagnostic if the receiver is genuinely unknown.
            // A COMPOUND key is one of those spellings: `hash<Tile[x, y]>` is read
            // `g.cells[1, 2]`, and consuming only the first expression left the `,`
            // for the caller's `]`.  That made the lookup depend on where its types
            // were DECLARED — fine above the use, `Expect token ]` below it — which
            // is the same ordering dependency a named argument had at
            // `skip_remaining_args`.  Whatever this pass cannot resolve, it still
            // has to be able to read.
            self.skip_bracket_content();
            // The element is not the receiver.  Left as the receiver's `Var`, a store
            // `v[0] = 2.5` read as `v = 2.5` and typed the variable `float` in this pass,
            // so pass 2 refused every later `v[i]` of a vector a forward-declared function
            // returned — and the refusal, a pass-1 error, hid the unknown-function error
            // pass 2 would have reported when the callee does not exist.
            *code = Value::Null;
        } else {
            // index_type() already emitted a diagnostic; consume the inner expression
            // so that the caller can still parse the closing `]` without cascading errors.
            let mut p = Value::Null;
            self.expression(&mut p);
        }
        elm_type
    }

    /// Read whatever stands between `[` and `]` — indices, a compound key `[a, b]`, and every
    /// range spelling (`a..b`, `a..=b`, `a..`, `..b`, `..`) — for a subscript that is refused or
    /// not resolvable yet, so the caller's `]` matches and no "Expect token ]" cascade follows.
    fn skip_bracket_content(&mut self) {
        if self.lexer.peek_token("]") {
            return;
        }
        if !self.lexer.peek_token("..") && !self.lexer.peek_token("..=") {
            let mut p = Value::Null;
            self.expression(&mut p);
        }
        if (self.lexer.has_token("..") || self.lexer.has_token("..="))
            && !self.lexer.peek_token("]")
        {
            let mut p2 = Value::Null;
            self.expression(&mut p2);
        }
        while self.lexer.has_token(",") && !self.lexer.peek_token("]") {
            let mut pn = Value::Null;
            self.expression(&mut pn);
        }
    }

    /// @PLN25 DN3 (index) — is a vector index provably in-bounds, so `v[i]` cannot be OOB-null?
    /// True for a non-negative constant literal (the developer typed it), a for-loop iteration
    /// variable (`for i in <range> { v[i] }` — the loop's bound is the contract), or
    /// an integer-arithmetic index built purely from those trusted leaves (`m[k*4+row]` — the
    /// matrix-indexing contract). Everything else (a general var, an index touching an untrusted
    /// var) can overrun → the read types `τ?`. Mirrors the pass-2 warning walk's skip patterns 2/3;
    /// the `i < len(v)` guard (pattern 5) is added separately.
    /// Does `code` read an ELEMENT out of a collection — `v[i]`, `m[k]` — possibly
    /// through a chain of field reads (`v[i].pos` for `v[i].pos.x`)?
    ///
    /// Such a read yields null at runtime when the element is absent, whatever the
    /// element type says: an out-of-range index and a missing key both produce the
    /// null value (@C80).  The index arms already clear `expr_not_null` for exactly
    /// that reason — a bare `v[i]` warning about an overrun while `v[i] ?? d`
    /// warned "redundant" left the author no clean idiom.  A following field read
    /// re-armed the flag from the FIELD's own non-nullness and put the trap back
    /// one level down, so `v[i].pos.x ?? 0.0` — the correct defence — was reported
    /// as dead code.  This carries the receiver's fact through the chain, which is
    /// the rule stated at the top of `field`: an access cannot be MORE non-null
    /// than the thing it reads from.
    ///
    /// Lint signal only: the element type is unchanged, so a constant index stays
    /// the trusted developer contract `index_provably_fit` makes it.
    pub(super) fn reads_a_collection_element(&self, code: &Value) -> bool {
        match code.unspan() {
            Value::Call(d, args) => {
                let name = self.data.def(*d).name.as_str();
                if matches!(
                    name,
                    "OpGetVector"
                        | "OpGetVectorNullable"
                        | "OpVectorRef"
                        | "OpVectorRefNullable"
                        | "OpGetHash"
                        | "OpGetSorted"
                        | "OpGetIndex"
                        | "OpGetRadix"
                ) {
                    return true;
                }
                // Walk down a field-read chain to the value it started from.
                name.starts_with("OpGet")
                    && args
                        .first()
                        .is_some_and(|a| self.reads_a_collection_element(a))
            }
            _ => false,
        }
    }

    /// ⚠ **One question, three decoders.**  `@FR-N-Domain` promises a SINGLE elision —
    /// "provably in-domain (constant / range / guard)" — over three families of partial
    /// operation, and it is answered here, in `Parser::divisor_provably_nonzero` /
    /// `divisor_proof_from_condition` for `÷0`, and in `Parser::math_arg_provably_in_domain`
    /// for the domain-partial float functions.  Each carries its own set of admissible
    /// spellings, and none reads the others.
    ///
    /// That is why the same gap has to be fixed three times: the guard-clause spelling
    /// (`if bad { return } …`) was added to the index and the divisor on 2026-09-08 and is
    /// still absent from the math family.  Before widening what THIS site accepts, check
    /// whether the other two accept it — a licence added here alone is the fourth family's
    /// bug waiting to be filed.
    fn index_provably_fit(&self, index: &Value, vec: &Value) -> bool {
        // A compile-time-constant index — positive OR negative (`v[-1]` is the Python-style
        // last-element idiom; `-1` lowers to a negation, so use `const_int`, not a literal match)
        // — is the developer's explicit contract: trust it, exactly as the runtime does (a genuine
        // overrun still raises the recoverable OOB fault). A variable index carries no such
        // contract, so it stays `τ?` unless proven fit below.
        if self.const_int(index).is_some() {
            return true;
        }
        match index.unspan() {
            Value::Var(v) => {
                // A for-loop iteration variable (`for i in <range> { v[i] }`) — the vars system
                // already tracks the active loop stack, so no separate parse-time stack is needed.
                if self.vars.is_active_loop_var(*v) {
                    return true;
                }
                // @FR-N-Index — the counter of a `for` over this same vector.
                if self.index_leaf_of(
                    *v,
                    crate::parser::operators::vec_key(vec, &self.data).as_ref(),
                ) {
                    return true;
                }
                // An `if idx < len(vec) { vec[idx] }` guard proved the (idx, vec) pair in-bounds
                // for this branch — match `v` AND the indexed vector's `VecKey`.
                crate::parser::operators::vec_key(vec, &self.data).is_some_and(|vk| {
                    self.index_bounded
                        .iter()
                        .any(|(iv, ik)| *iv == *v && *ik == vk)
                })
            }
            // A computed index like `m[k*4+row]` is the matrix-indexing contract: an
            // integer-arithmetic tree over constants and active loop vars. Trust it exactly as a
            // bare loop var (a real OOB still faults → null at runtime, @C80). This deliberately does
            // NOT thread the `i < len(v)` guard through arithmetic — that proof is specific to
            // `v[i]` and does not survive `v[i*2]` — so `index_arith_trusted` reads only the two
            // by-contract leaves, never `index_bounded`.
            _ => self.index_arith_trusted(
                index,
                crate::parser::operators::vec_key(vec, &self.data).as_ref(),
            ),
        }
    }

    /// Is `op` a `len` on a collection — the method spelling (`t_6vector_len`) or the free one?
    ///
    /// Named rather than matched inline because the answer decides a TRUST, and the method
    /// spelling carries the receiver type's name inside it (`t_<LEN><Type>_len`), so a literal
    /// list would have to grow with every collection kind.
    fn is_len_call(&self, op: u32) -> bool {
        crate::parser::length_locals::is_len_call(&self.data, op)
    }

    /// `(N-Index)` — is `v` a by-contract leaf for an index into the vector keyed `vec`: the
    /// counter of a `for` over that same vector (`for x in vec { vec[x#index] }`)?  Keyed on the
    /// vector's identity: a counter of ONE vector says nothing about the domain of ANOTHER.  A
    /// local holding a length is no such leaf (@PLN251 ruling R2): that it still equals the
    /// length would be read from every body the calls after it reach.
    fn index_leaf_of(&self, v: u16, vec: Option<&crate::parser::operators::VecKey>) -> bool {
        let Some(key) = vec else {
            return false;
        };
        crate::parser::operators::vec_key(self.vars.loop_value_of_index(v), &self.data).as_ref()
            == Some(key)
    }

    /// Is `index` an integer-arithmetic expression built purely from trusted leaves
    /// (constants and active for-loop iteration variables)? The recursive half of
    /// `index_provably_fit` for computed matrix/vector indices (`k * 4 + row`, `col * stride + k`).
    /// A leaf is a constant (`const_int`) or an active loop var; a node is one of the integer
    /// arithmetic ops. Any other var (a plain local, a guard-bounded var) or non-arithmetic call
    /// (`len(w)`, `f(i)`) breaks the chain → `false`, keeping the read `τ?`.
    fn index_arith_trusted(
        &self,
        index: &Value,
        vec: Option<&crate::parser::operators::VecKey>,
    ) -> bool {
        if self.const_int(index).is_some() {
            return true;
        }
        match index.unspan() {
            // @FR-N-Index — a loop variable, this vector's `for` counter, or a local holding
            // its length (`n = len(v); v[n - 1]`).
            Value::Var(v) => self.vars.is_active_loop_var(*v) || self.index_leaf_of(*v, vec),
            Value::Call(op, args) if self.is_index_arith_op(*op) => {
                args.iter().all(|a| self.index_arith_trusted(a, vec))
            }
            // `@FR-N-Domain` — the LAST-ELEMENT idiom, `v[len(v) - 1]`.  `len` OF THE VECTOR
            // BEING INDEXED is a trusted leaf for the same reason the arm above trusts a
            // constant: it is the developer's explicit contract, and a genuine overrun still
            // raises the recoverable OOB fault (@C80).  `v[-1]` — the same element, spelled
            // negatively — is trusted here too; spelling it with `len` is not
            // a weaker claim, and the rule's own elision names a GUARD, which `if len(v) >= 2`
            // is.  Published `web` 0.3.0 writes exactly this and stopped compiling when
            // `(N-Chain)` began carrying the `?` out of the index and into `as integer`.
            //
            // ⚠ The vector IDENTITY is the whole guard.  `for i in 0..len(v) { w[i] }` is
            // `LOFT_LINT_STRICT_INDEX`'s subject and must stay untrusted — the length of ONE
            // collection says nothing about the domain of ANOTHER.  So the leaf is admitted
            // only when its argument's `VecKey` is the indexed vector's, and an unkeyable
            // receiver (`None`) admits nothing.
            Value::Call(op, args) if args.len() == 1 && self.is_len_call(*op) => {
                vec.is_some_and(|k| {
                    crate::parser::operators::vec_key(&args[0], &self.data).as_ref() == Some(k)
                })
            }
            _ => false,
        }
    }

    /// Is `op` one of the integer/long arithmetic operators an index expression can be
    /// composed from (`+ - * / %`)? Bitwise / shift / comparison ops are intentionally excluded:
    /// the trusted set is ordinary index arithmetic, nothing wider.
    fn is_index_arith_op(&self, op: u32) -> bool {
        matches!(
            self.data.def(op).name.as_str(),
            // The 32-bit regime's narrowing of such an expression: its value, or
            // null, which faults as any out-of-range index does.
            "OpNarrow32"
                | "OpAddInt"
                | "OpMinInt"
                | "OpMulInt"
                | "OpDivInt"
                | "OpModInt"
                | "OpAddLong"
                | "OpMinLong"
                | "OpMulLong"
                | "OpDivLong"
                | "OpModLong"
        )
    }

    pub(crate) fn index_type(&mut self, t: &Type) -> Type {
        if let Type::Vector(v_t, _) = t {
            *v_t.clone()
        } else if let Type::Sorted(d_nr, _, _)
        | Type::Hash(d_nr, _, _)
        | Type::Index(d_nr, _, _)
        | Type::Radix(d_nr, _, _)
        | Type::Trie(d_nr, _, _) = t
        {
            let ret = self.data.def(*d_nr).returned().clone();
            // S16b: struct-enum variants have .returned = Type::Enum(parent, true, []).
            // For collection element access we need Type::Reference(variant_def_nr, [])
            // so that field access and range-query for-loops resolve fields against the
            // variant struct (not the parent enum), and for_type() can map the element type.
            if matches!(ret, Type::Enum(_, true, _)) {
                // @PLN25 E2 — a synth `__nullable<S>` element keeps its `Enum`
                // type (here `d_nr` IS the enum, not a variant), exactly as a
                // `vector<__nullable<S>>` element does, so the field-access
                // unwrap in `field()` resolves S's fields through `Some` and a
                // `lookup[k] == null` test works. Converting it to `Reference`
                // would point at the enum (no payload fields) → "Unknown field".
                if self.data.def(*d_nr).name.starts_with("__nullable<") {
                    ret
                } else {
                    Type::Reference(*d_nr, crate::data::Deps::none())
                }
            } else {
                ret
            }
        } else if matches!(t, Type::Text(_)) {
            t.clone()
        } else if let Type::RefVar(tp) = t {
            *tp.clone()
        } else if t.is_unknown() {
            // First pass: type not yet resolved; suppress error until second pass.
            Type::Unknown(0)
        } else if matches!(t, Type::Never) {
            // A poisoned receiver stays poisoned.  The receiver's own error (an
            // unknown function, an unknown struct) is already on screen, so
            // indexing it has nothing left to say — and reporting anyway names the
            // index line, which is correct as written, right beside the line that
            // is not (loft#868).  Mirrors the `Unknown | Never` recovery in
            // `field()`.
            Type::Never
        } else {
            // A struct or enum arriving here has a cause of its own: `[…]` is the built-in
            // collections' (`@C132`), so the message names the method the author writes instead,
            // where the keyed-collection message below would send them to a construct that has
            // nothing to do with it.
            //
            // A type VARIABLE gets the third message: the type may well define `OpIndex`,
            // but inside a generic only the BOUNDS may be relied on, so the fix is a bound
            // and not a method.
            match t.base() {
                Type::Reference(d, _) | Type::Enum(d, _, _)
                    if self.data.is_type_var_placeholder(*d) =>
                {
                    let name =
                        crate::data::Data::type_var_spelling(self.data.def(*d).name()).to_string();
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "generic type {name}: `[…]` belongs to the built-in collections — bound \
                         `{name}` by an interface with a method that reads an element, and \
                         call it"
                    );
                }
                Type::Reference(d, _) | Type::Enum(d, _, _) => {
                    let name = self.data.def(*d).name().to_string();
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "`{name}` cannot be indexed: `[…]` belongs to the built-in collections — \
                         give `{name}` a method that reads an element, and call it"
                    );
                }
                // A scalar VALUE indexed is plain misuse: name its type.
                scalar if crate::data::is_scalar(scalar) => {
                    let name = scalar.source_name(&self.data);
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "a value of type {name} cannot be indexed: `[…]` belongs to vector, \
                         text and the keyed collections"
                    );
                }
                // A type name read as a value (`hash<Row[id]>()`, `sorted<Elm[k]>()`) is an
                // attempted generic constructor, which the language does not have: point at
                // the type-annotated local idiom that does work (a struct field works too,
                // but the local form is usually what they want).
                _ => diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Indexing a non vector — keyed collections (hash/sorted/index/spatial) have no generic-constructor expression; name the key via a type annotation and initialise from a vector literal: `h: hash<Row[id]> = [Row {{ id: 1 }}];` (a struct field `struct Db {{ h: hash<Row[id]> }}` works too)"
                ),
            }
            Type::Unknown(0)
        }
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn parse_vector_index(
        &mut self,
        code: &mut Value,
        elm_type: &Type,
        etp: &Type,
        full_subject_tp: &Type,
    ) -> Option<Type> {
        let mut p = Value::Null;
        let orig_subject = code.clone();
        self.last_slice_bounds = None;
        // The subject's own type, so the slice's once-only naming (loft#1521) has something to
        // declare the name with.  Rebuilt from the element type rather than threaded down: this
        // is the vector arm, so `etp` IS the element and the dep list belongs to the name's
        // SOURCE, which borrows (`skip_free`) and frees nothing.
        // One that a local of its own is to hold keeps them: that local is an owner.
        let named_source = self.names_slice_source(code, full_subject_tp);
        let subject_tp = if named_source {
            full_subject_tp.base().clone()
        } else {
            Type::Vector(Box::new(etp.clone()), crate::data::Deps::none())
        };
        // The index's first token, for a diagnostic about a value with no span of its own.
        let index_start = *self.lexer.peek_pos();
        let index_t = self.parse_in_range(&mut p, code, &subject_tp, "$");
        let raw_slice = self.last_slice_bounds.take();
        // An element of a slice whose source has a local of its own views that local, as one of
        // `v[a..b]` views `v`.
        let of_source = match code.unspan() {
            Value::Var(v) if named_source => Some(elm_type.without_deps().depending(*v)),
            _ => None,
        };
        let elm_type = of_source.as_ref().unwrap_or(elm_type);
        // @PLN25 — a nullable `τ?` INDEX is ACCEPTED (not an (N-Store) violation): `v[i]`
        // is already `τ?` (out-of-bounds → null), so the caller must null-check the result
        // regardless, and a null index just propagates to that null result. (N-Store) governs
        // storing null INTO a non-null slot (decl/field/return/typed-store), not passing a
        // nullable THROUGH an op whose result stays honestly nullable. So no rejection here.
        // Pass-1 deferral: a `vector<S>` whose element `S` is not yet registered
        // (forward-referenced or cross-package, e.g. `vector<WallDef>` indexed
        // before `WallDef` is parsed) yields `type_elm == u32::MAX`, which would
        // panic the `def(elm_td)` below.  `etp` is still `Unknown` here, so the
        // op-dispatch matches (Tuple/Function/base) all fall through to the
        // generic linked-handle read.  Substitute the builtin `reference` def so
        // a placeholder read (stride + `OpVectorRef`) builds and the caller's
        // index chain / assignment stays well-formed; pass-2 sees the resolved
        // element, skips this branch, and rebuilds the real op + stride.  Only
        // reachable in pass-1 (pass-2 has every def); a genuinely-undefined
        // element surfaces its error at the type declaration, not here.
        let elm_td = match self.data.type_elm(etp) {
            u32::MAX => self.data.source_nr(0, "reference"),
            td => td,
        };
        let known = self.data.def(elm_td).known_type();
        // honour narrow vector-element stride when the content Type::Integer carries a
        // forced_size that registers a direct-encoded narrow type (see
        // `IntegerSpec::vector_narrow_width`, which accepts 1, 2 and 4 bytes).  Falls back
        // to the bounds-heuristic via `database.size(known_type)` otherwise.  @FR-H-Stride:
        // the width is the declared TYPE's, and `known` above cannot carry it — one
        // `integer` def serves every width.
        let elm_size_raw = if let Type::Integer(spec) = etp
            && let Some(n) = spec.vector_narrow_width(false)
        {
            i32::from(n)
        } else if let Some(elem) = self.data.vector_element_type(etp, &mut self.database) {
            // Read the stride from the SAME element-type derivation the storage
            // side uses (`Data::vector_element_type`), so the reader can never
            // stride differently from the writer.
            //
            // P214: Type::Function vector elements route through
            // `narrow_vector_content` to a `database.int(0, false)`
            // (size 4 d_nr storage).  The previous fallback via
            // `data.def(elm_td).known_type` returned `u16::MAX` for
            // synthetic `i32` defs without a registered known_type,
            // making `database.size(known) = 0` and producing a
            // stride-0 read that always hit slot 0 regardless of
            // index.
            //
            // A NESTED vector element resolves to a real `vector<…>` id (4-byte
            // handle) instead of the level-collapsed inner scalar; without that,
            // `v[i]` on a `vector<vector<u8>>` strode 8 while the rows were
            // written 4 apart, so every row but the first read as empty.
            i32::from(self.database.size(elem))
        } else {
            i32::from(self.database.size(known))
        };
        // A vector-typed element
        // is a 4-byte rec-id HANDLE.  The bounds-heuristic above yields the inner
        // scalar size — fine when ≥4, but a 1-byte `boolean` inner makes adjacent
        // handles overlap on read.  Clamp to ≥4, matching the construction-side
        // `known` fix in `new_record`.  A no-op for ≥4 strides; no classification
        // change (`known` / is_base / is_linked / deref type are untouched).
        let elm_size = if matches!(elm_type, Type::Vector(_, _)) {
            elm_size_raw.max(4)
        } else if let Some(open) = self.open_tuple_of(elm_type) {
            // An element that is a tuple of a type variable names its open tuple (`@FR-G-Type`).
            Self::type_var_stride(open)
        } else if let Type::Reference(tv, _) | Type::Enum(tv, _, _) = elm_type.base()
            && ((elm_size_raw == 0 && self.data.is_type_var_placeholder(*tv))
                || self.data.is_open_instance(*tv))
        {
            // A type variable's element has no width until an instance binds it: the read
            // names the variable instead (`Parser::type_var_stride`, @PLN165 C2) — and an
            // open instance's element (`vector<Box<T>>`, D5) names the open instance, which
            // the monomorph pairs with its concrete instance.
            Self::type_var_stride(*tv)
        } else {
            elm_size_raw
        };
        if let Value::Iter(var, init, next, extra_init) = p {
            if matches!(*next, Value::Block(_)) {
                // Plan-07 phase 4 step 4.6 — this is the for-loop
                // iteration branch (`Value::Iter` carrying the loop's
                // step block).  Use the *Nullable* peers so OOB at
                // end-of-iteration returns a null DbRef instead of
                // raising — matches the loop-driver expectation
                // documented at parser/collections.rs:1492-1499.
                // The explicit `v[i]` branch below (line 629-640) is
                // unchanged and emits the raising OpGetVector / OpVectorRef.
                //
                // Linked structs: array stores 4-byte record pointers → use OpVectorRefNullable
                // which internally uses elm_size=4 and dereferences to the actual record.
                // Base/primitive types: array stores inline values → use OpGetVectorNullable + get_val.
                let op = if self.database.is_linked(known) {
                    let r = self.cl("OpVectorRefNullable", &[code.clone(), *next.clone()]);
                    // `@C145`, `@FR-H-Stride` — a linked tuple's record is read through its id
                    // and unboxed into its members, as an inline one is.
                    if let Type::Tuple(elems) = etp.base() {
                        self.unbox_tuple_from_dbref(r, elems)
                    } else {
                        r
                    }
                } else {
                    let mut v = self.cl(
                        "OpGetVectorNullable",
                        &[code.clone(), Value::Int(elm_size), *next.clone()],
                    );
                    if self.database.is_base(known) || matches!(etp.base(), Type::Function(..)) {
                        // Pass the ELEMENT's declared nullability (its slot
                        // reserves a sentinel iff `τ?`), NOT the OOB-nullable
                        // read result — a nullable narrow element decodes via
                        // its sentinel op, a `vector<u8>` element stays raw.
                        v = self.get_val(etp, matches!(etp, Type::Optional(_)), 0, v, u32::MAX);
                    } else if let Type::Tuple(elems) = etp {
                        v = self.unbox_tuple_from_dbref(v, elems);
                    }
                    v
                };
                *code = Value::Iter(
                    var,
                    init,
                    Box::new(v_block(vec![op], etp.clone(), "Vector Index")),
                    extra_init,
                );
                if let Some((from, from_tp, till, till_tp, inclusive, open_end, rev)) = raw_slice
                    && let Some(ivar) = crate::parser::convert::slice_iter_ivar(code)
                {
                    self.slice_cursors.insert(
                        (self.context, ivar),
                        crate::parser::SliceCursorSpec {
                            subject: orig_subject,
                            subject_tp: full_subject_tp.clone(),
                            elm_tp: etp.clone(),
                            from,
                            from_tp,
                            till,
                            till_tp,
                            inclusive,
                            open_end,
                            rev,
                        },
                    );
                }
                return Some(Type::Iterator(
                    Box::new(elm_type.clone()),
                    Box::new(Type::Null),
                    crate::data::CursorKeeps::NONE,
                ));
            }
            diagnostic!(self.lexer, Level::Error, "Invalid iterator expression");
            return None;
        }
        // @PLN25 DN3 (index): decide this scalar read's element nullability. A `v[i]` is nullable
        // (OOB → the null sentinel) UNLESS the index is provably in-bounds — a non-negative constant
        // (the developer typed a literal), or a for-loop iteration variable (the loop's bound is the
        // contract). `parse_index` reads this flag to wrap the element type `Optional` when unfit.
        self.last_index_fit = self.index_provably_fit(&p, code);
        // The strict-index lint (gated by `LOFT_LINT_STRICT_INDEX`, advisory). The index is
        // trusted in-bounds because it is a for-loop iter var — but if that loop is bounded by
        // `len(<other vector>)`, `for i in 0..len(v) { w[i] }` types `w[i]` non-null yet reads
        // @C80-null on overrun. Warn on the mismatch; the type stays non-null (a real proof would
        // break the ubiquitous `for i in 0..n { v[i] }` idiom — see `strict_index_lint_enabled`).
        if self.last_index_fit
            && !self.first_pass
            && crate::keys::strict_index_lint_enabled()
            && let Value::Var(iv) = p.unspan()
            && let Some(bound) = self.vars.loop_len_bound(*iv)
            && let Some(indexed) = crate::parser::operators::vec_key(code, &self.data)
            && bound != indexed
        {
            let iname = self.vars.name(*iv).to_string();
            diagnostic!(
                self.lexer,
                Level::Warning,
                code = "index-bounds-other-vector",
                "index `{iname}` is bounded by `len(...)` of a different vector than the one \
                 indexed here — the index is typed non-null but reads null on overrun"
            );
            self.lexer.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: "bound the loop by the vector it indexes".to_string(),
                condition: Some("the two vectors are not guaranteed the same length".to_string()),
                edit: None,
                concept: "vector",
                concept_ref: "@F6",
            });
        }
        // @FR-N-Store — an index is a slot: `v[i]` with `i: integer?` reads null on a null
        // index, and nothing said so.
        if !self.first_pass
            && !self.convert_store_lenient(
                &mut p,
                &index_t,
                &crate::data::I32,
                "the index",
                Some(&index_start),
            )
        {
            let cure = self.enum_number_cure(&index_t, &crate::data::I32);
            diagnostic!(
                self.lexer,
                Level::Error,
                "Invalid index type {} on vector{cure}",
                index_t.source_name(&self.data)
            );
        }
        // Linked structs: array stores 4-byte record pointers → OpVectorRef dereferences correctly.
        // Base/primitive types: inline data → OpGetVector + get_val reads the primitive value.
        // Plain inline structs: OpGetVector only (field access happens at the next level).
        // Tuple elements: OpGetVector + per-field reads via the DbRef (P189b — see
        // `unbox_tuple_from_dbref`).  Without this the assignment `p = pairs[0]`
        // wrote DbRef bytes into the tuple slot and `p.0` / `p.1` decoded them
        // as garbage integers.
        // A VECTOR element is its own 4-byte handle, read through its record by `get_val`.  Its
        // `known` cannot say so: `type_elm` answers the generic `vector` definition, whose
        // known type is whichever slot the database registered first, not a property of this
        // element — so it is not asked here.
        let vector_element = matches!(etp.base(), Type::Vector(_, _));
        if let Some(kt) = self.link_word_elem_kt(etp) {
            *code = self.link_word_elem_read(code.clone(), p, kt);
        } else if !vector_element && self.database.is_linked(known) {
            *code = self.cl("OpVectorRef", &[code.clone(), p]);
            // `@C145`, `@FR-H-Stride` — a tuple holding a linked type inline is linked itself
            // (`Stores::link_inline_holders`): its record is read through its id, then unboxed
            // into its members as an inline element is.
            if let Type::Tuple(elems) = etp.base() {
                *code = self.unbox_tuple_from_dbref(code.clone(), elems);
            }
        } else {
            *code = self.cl("OpGetVector", &[code.clone(), Value::Int(elm_size), p]);
            if vector_element || self.database.is_base(known) {
                // Element's DECLARED nullability drives the sentinel decode (see
                // the Nullable-iterator branch above); the OOB-nullable read
                // result is orthogonal (the caller null-checks `v[i]` regardless).
                *code = self.get_val(
                    etp,
                    matches!(etp, Type::Optional(_)),
                    0,
                    code.clone(),
                    u32::MAX,
                );
            } else if let Type::Tuple(elems) = etp {
                *code = self.unbox_tuple_from_dbref(code.clone(), elems);
            } else if matches!(etp.base(), Type::Iterator(..)) {
                // A generator handle element: the slot holds the handle.
                *code = self.get_val(etp, false, 0, code.clone(), u32::MAX);
            } else if matches!(etp, Type::Function(..)) {
                // P214: vector elements of `fn(...) -> ...` type are
                // stored as 4-byte d_nr only (non-capturing — capturing
                // closures in vectors are deferred).  The variable's
                // stack representation is `(u32, DbRef)` (a fn-ref
                // tuple), so the read assembles the tuple from the
                // 4B slot d_nr + a null closure sentinel.  Mirrors the
                // struct-field non-capturing path in
                // `parser/mod.rs::get_val` Type::Function arm but uses
                // an explicit `OpNullRefSentinel` for the closure half
                // since vectors don't have a separate `__closure_rec`
                // sub-field.
                let slot = code.clone();
                let read_dnr = self.cl("OpGetInt4", &[slot, Value::Int(0)]);
                let read_clos = self.cl("OpNullRefSentinel", &[]);
                *code = crate::data::v_block(
                    vec![read_dnr, read_clos],
                    etp.clone(),
                    // Reuse the field-read block name so native codegen's
                    // tuple-emit shortcut (`((d_nr) as u32, closure_DbRef)`)
                    // fires here too — the block layout is identical.
                    "fn_ref_field_read",
                );
            }
        }
        None
    }

    /// `Some(deps)` when `v` reads an element out of a vector — the DbRef it yields is a
    /// pointer INTO that vector's store rather than a record of its own — carrying the
    /// deps a cursor over it should be typed with.  `None` for anything else.
    ///
    /// The two ops named here are the only borrowing producers that can reach
    /// [`Parser::unbox_tuple_from_dbref`]: the `is_linked` element paths emit
    /// `OpVectorRef`/`OpVectorRefNullable` and dereference to a record instead of
    /// unboxing, and every other caller hands over an expression it does not read out of
    /// a vector at all.  Anything unrecognised answers `None`, so a new producer keeps
    /// the owning treatment rather than silently inheriting a suppression.
    ///
    /// The receiver is a plain variable for `v[i]` and a field / call chain for
    /// `s.pts[i]`.  Only a variable can be named in a frame dep list, so a chain answers
    /// EMPTY deps: still exempt from the free, but read as owning by the assignment
    /// lowering, which keeps the copy it has always made there.
    fn vector_element_cursor_deps(&self, v: &Value) -> Option<crate::data::Deps> {
        // A `&(…)` binding is the other borrowing source: its `__tuple<…>` record is the
        // CALLER's (`@FR-T-Ref`), so the cursor over it borrows that binding.
        // Read as owning, the cursor a tuple pattern takes over the binding freed the caller's
        // record at scope exit — a use-after-free `LOFT_STRICT_STORES` names and a plain run
        // does not.
        if let Value::Var(x) = v.unspan()
            && matches!(self.vars.tp(*x).base(), Type::RefVar(_))
        {
            return Some(crate::data::Deps::frame1(*x));
        }
        let Value::Call(d_nr, args) = v.unspan() else {
            return None;
        };
        if !matches!(
            self.data.def(*d_nr).name(),
            "OpGetVector" | "OpGetVectorNullable" | "OpVectorRef" | "OpVectorRefNullable"
        ) {
            return None;
        }
        Some(match args.first().map(Value::unspan) {
            Some(Value::Var(x)) => crate::data::Deps::frame1(*x),
            // …and the container reached THROUGH a projection: `g.ts[i]` reads out of `g`
            // exactly as `t[i]` reads out of `t`, and the cursor borrows the same store either
            // way.  Only the `Var` spelling was recognised, so a field's vector took the
            // `Deps::none()` arm — and the two halves of "this is a borrow" then disagreed:
            // `borrows.is_some()` is TRUE for any `OpGetVector`, so the scope-exit free was
            // SUPPRESSED, while the empty deps left the cursor typed as owning nothing.  A
            // work-ref that is neither freed nor a borrow is a leak, and `--native` leaked one
            // `__tuple<…>` record per read while `--interpret` stayed clean (loft#1479).
            //
            // `projection_container_var` is asked of the WHOLE `OpGetVector` node, not of its
            // argument, because that walk starts at a projection op and peels: it takes this
            // node, then the `OpGetField` under it, and stops at the variable.  It is *"the ONE
            // derivation of which container did this view come out of"*, whose own doc records
            // two readers that had the loop byte-for-byte — this was a third, spelled inline
            // and only one level deep.
            //
            // A chain rooted at a CALL (`make_bag().rows[i]`) still answers `None` and keeps
            // today's `Deps::none()`: that base is a temporary nobody else owns, and naming it
            // here is `container_dep`'s separate question.  `OpGetVectorNullable` is off
            // `is_projection_op`'s list — deliberately, because this deps list IS the proxy its
            // doc warns about — so it too is unchanged.
            Some(_) => crate::use_analysis::projection_container_var(&self.data, v)
                .map_or_else(crate::data::Deps::none, crate::data::Deps::frame1),
            None => crate::data::Deps::none(),
        })
    }

    /// P189b: assemble a stack-tuple from a DbRef pointing to an
    /// inline tuple in vector storage.
    ///
    /// `dbref` is a Value that, at runtime, evaluates to a `DbRef`
    /// pointing at the start of an inline tuple's bytes (typically
    /// `OpGetVector(pairs, stride, idx)`).  This helper stashes the
    /// DbRef in a fresh work-ref of type `Reference(__tuple<…>)` so
    /// per-element loads (`OpGetInt(dbref, off)`, `OpGetText(dbref,
    /// off)`, etc. via `get_val`) read at the right field offsets,
    /// then wraps the per-element loads in `Value::Tuple` so the
    /// caller's `Set(p, …)` produces the correct stack-tuple
    /// representation (each element pushed onto contiguous slots).
    ///
    /// Heap-vs-stack layout differs for `text` and reference fields
    /// (heap stores a 4-byte interned pointer; stack uses a 16-byte
    /// `Str` / `DbRef`).  `get_val`'s per-type dispatch handles the
    /// inflation correctly because each type uses the same opcodes
    /// the struct-field path uses (`OpGetText` reads a 4-byte heap
    /// text pointer and pushes a 16-byte `Str` onto the stack).
    ///
    /// Whether that work-ref BORROWS what it points at or owns it is
    /// [`Parser::vector_element_cursor_deps`]' question — it decides both the deps the
    /// cursor is typed with and whether the scope-exit free applies (loft#857/#858).
    /// The OPEN tuple a type is, when it is a tuple of a type variable — `(T, U)` inside a
    /// template, whose record has no layout until a monomorph closes it (`@FR-G-Type`
    /// read for the anonymous tuple template).
    pub(crate) fn open_tuple_of(&mut self, tp: &Type) -> Option<u32> {
        let Type::Tuple(elems) = tp.base() else {
            return None;
        };
        if !elems.iter().any(|t| self.data.mentions_type_var(t)) {
            return None;
        }
        let d = self.data.tuple_def(&mut self.lexer, elems);
        (d != u32::MAX && self.data.is_open_instance(d)).then_some(d)
    }

    pub(crate) fn unbox_tuple_from_dbref(&mut self, dbref: Value, elems: &[Type]) -> Value {
        self.unbox_tuple_from_dbref_p2(dbref, elems, false)
    }

    /// `@FR-E-Once` — a tuple read off a record is the tuple of its members' reads, each with the
    /// base in it, so a base that runs a function ran it once per member: `made(4).t`,
    /// `v[next()].t`.  Where the chain ends as a VALUE the tuple is read out of one evaluation: what
    /// the base answers is held ([`Parser::hold_projection_root`]), the tuple's address stands in a
    /// cursor that borrows it, and the members view the held record, whose store its own local
    /// frees.  `t` as it is for a base that only reads, for one member (one read), and before an
    /// assignment operator, where the tuple is the place written.
    pub(crate) fn tuple_value_held_once(&mut self, code: &mut Value, t: Type) -> Type {
        let Some((base, pos, elems)) = self.tuple_read.take() else {
            return t;
        };
        let reads_it = match code.unspan() {
            Value::Tuple(members) => members.len() == elems.len(),
            Value::Block(b) => b.name == Self::TUPLE_FIELD_PLACE,
            _ => false,
        };
        if !reads_it || self.peek_assignment().is_some() || crate::keys::tuple_base_repeats() {
            return t;
        }
        let tuple_d_nr = self.data.tuple_def(&mut self.lexer, &elems);
        if tuple_d_nr == u32::MAX {
            return t;
        }
        let mut held = base;
        let Some(holder) = self.hold_projection_root(&mut held) else {
            return t;
        };
        let kt = i32::from(self.data.def(tuple_d_nr).known_type());
        let address = self.cl(
            "OpGetField",
            &[held, Value::Int(pos as i32), Value::Int(kt)],
        );
        let holder = crate::data::Deps::frame1(holder);
        *code.unspan_mut() = self.unbox_tuple(address, &elems, true, Some(&holder));
        t.with_deps(&holder)
    }

    /// Notes the base a tuple field was read off, for [`Parser::tuple_value_held_once`]: only one
    /// that may not be evaluated again.
    pub(crate) fn note_tuple_read(&mut self, base: &Value, pos: u32, elems: &[Type]) {
        self.tuple_read = (!matches!(base, Value::Null)
            && !Self::reads_only_value(&self.data, base))
        .then(|| (base.clone(), pos, elems.to_vec()));
    }

    /// The same for member `idx` of the tuple read last: a tuple in it lies at its own offset.
    pub(crate) fn note_nested_tuple_read(&mut self, idx: usize) {
        let Some((base, pos, elems)) = self.tuple_read.take() else {
            return;
        };
        let Some(member) = elems.get(idx) else {
            return;
        };
        let Type::Tuple(inner) = member.base() else {
            return;
        };
        let d_nr = self.data.tuple_def(&mut self.lexer, &elems);
        let at = crate::data::stored_tuple_offsets_for_def(
            &self.data,
            &self.database,
            d_nr,
            elems.len(),
        )
        .map_or_else(
            || crate::data::element_stack_offsets(&elems)[idx] as u32,
            |offsets| u32::from(offsets[idx]),
        );
        self.tuple_read = Some((base, pos + at, inner.clone()));
    }

    /// The local the record at the root of the projection chain `code` lives in.  A root that is no
    /// variable — a call, a function value's answer, a choice — is bound to one in place
    /// ([`Parser::bind_inline_container`]).  `None` where its type names no record.
    fn hold_projection_root(&mut self, code: &mut Value) -> Option<u16> {
        if let Some(v) = self.held_place_root(code) {
            return Some(v);
        }
        match code.unspan_mut() {
            Value::Call(d, args) if crate::use_analysis::names_a_place(&self.data, *d) => {
                return self.hold_projection_root(args.first_mut()?);
            }
            Value::Block(b) if b.name == "inline_container" => {
                return match b.operators.last().map(Value::unspan) {
                    Some(Value::Var(w)) => Some(*w),
                    _ => None,
                };
            }
            _ => {}
        }
        let tp = self.record_answered(code)?;
        if let Value::Call(..) = code.unspan() {
            return self.container_dep(code, &tp);
        }
        Some(self.bind_inline_container(code, &tp))
    }

    /// The variable `v` is a place in, through element and field reads and the `!` of an element
    /// (`v[i]!`, whose block names the element and tests it).
    fn held_place_root(&self, v: &Value) -> Option<u16> {
        match v.unspan() {
            Value::Var(x) => Some(*x),
            Value::Call(d, args) if crate::use_analysis::names_a_place(&self.data, *d) => {
                self.held_place_root(args.first()?)
            }
            Value::Block(b) if b.name == "ncr" => match b.operators.first()?.unspan() {
                Value::Set(_, element) => self.held_place_root(element),
                _ => crate::use_analysis::discharged_variable(v)
                    .and_then(|x| self.held_place_root(x)),
            },
            _ => None,
        }
    }

    /// The type of the record `v` answers — a call, a block, or a choice of them — with the deps
    /// that hold in this frame.
    pub(crate) fn record_answered(&self, v: &Value) -> Option<Type> {
        let tp = match v.unspan() {
            Value::Call(d, _) => self.data.def(*d).returned().base().without_deps(),
            Value::CallRef(f, _) => match self.vars.tp(*f).base() {
                Type::Function(_, ret, ..) => ret.base().without_deps(),
                _ => return None,
            },
            Value::Block(b) => b.result.base().clone(),
            Value::If(_, t, e) => {
                let (t, e) = (self.record_answered(t), self.record_answered(e));
                return t.or(e).map(|tp| tp.without_deps());
            }
            Value::Var(x) => self.vars.tp(*x).base().clone(),
            _ => return None,
        };
        matches!(tp.base(), Type::Reference(..) | Type::Enum(_, true, _)).then_some(tp)
    }

    /// The stored tuple `code` of type `tp`, read as the tuple of `elems`.  The record a choice or a
    /// block answers has an owner already: a work-ref a call or a literal filled, or the place an arm
    /// names.  The members are read through it (`@FR-O-Borrow`).
    pub(crate) fn read_stored_tuple(&mut self, code: Value, tp: &Type, elems: &[Type]) -> Value {
        let held = tp.depend();
        if held.is_empty()
            || !matches!(code.unspan(), Value::If(..) | Value::Block(_))
            || crate::keys::tuple_choice_shared()
            || self.data.type_owns_droppable_anywhere(tp)
        {
            self.unbox_tuple_from_dbref(code, elems)
        } else {
            self.unbox_tuple(code, elems, false, Some(&crate::data::Deps::frame(held)))
        }
    }

    pub(crate) fn unbox_tuple_from_dbref_p2(
        &mut self,
        dbref: Value,
        elems: &[Type],
        pass2_only: bool,
    ) -> Value {
        let borrows = self.vector_element_cursor_deps(&dbref);
        self.unbox_tuple(dbref, elems, pass2_only, borrows.as_ref())
    }

    /// The tuple at `dbref`, its address held in a work-ref the members are read through: a cursor
    /// that `borrows` what those deps name, or the owner of the record where it is `None`.
    pub(crate) fn unbox_tuple(
        &mut self,
        dbref: Value,
        elems: &[Type],
        pass2_only: bool,
        borrows: Option<&crate::data::Deps>,
    ) -> Value {
        // A tuple of a type variable has no member offsets yet: the read is unboxed by each
        // monomorph at the tuple it closes to (`@FR-G-Type`).
        if self.open_tuple_of(&Type::Tuple(elems.to_vec())).is_some() {
            return v_block(
                vec![dbref],
                Type::Tuple(elems.to_vec()),
                Self::TV_TUPLE_READ,
            );
        }
        let elems_vec = elems.to_vec();
        let tuple_d_nr = self.data.tuple_def(&mut self.lexer, &elems_vec);
        if tuple_d_nr == u32::MAX {
            // No record shape for this tuple, so there is nothing to unbox INTO — a member
            // never resolved.  Typing the temp `Reference(u32::MAX)` instead reached
            // `data.def(MAX)` and reported an internal compiler error for a plain undefined
            // name in a tuple element (loft#944).  The unresolved member is reported by the
            // type resolution that failed to find it; say nothing further and hand back the
            // cursor unchanged so the parse can finish and collect the rest.
            return dbref;
        }
        // Is this cursor a POINTER INTO somebody else's store, or a record of its own?
        // Both arrive at this one helper, and the answer is a property of the DbRef: read
        // an element out of a `vector<(…)>` and it points into that vector; unbox a
        // heap-carrying tuple RETURN and it is the callee's own record, which nobody else
        // will release.  A vector element read is the positive, checkable case and the
        // only borrowing producer that reaches here (the `is_linked` element paths never
        // unbox) beside a tuple read off a held record ([`Parser::tuple_value_held_once`]), so
        // everything unrecognised keeps the owning treatment it had.
        // loft#858 — say BORROW in the type, not merely "do not free".  The deps list is
        // what the assignment lowering reads: an owning `Reference` local must hold its
        // own store, so `__ref_1 = <foreign DbRef>` lowered to `OpDatabase` + `OpCopyRecord`
        // — every `v[i]` on a `vector<(…)>` allocated a store, deep-copied the element into
        // it and freed the previous one, then read the elements back out of the copy.  That
        // is the ~13× against `vector<struct>`, whose cursor has carried a dep on the
        // vector all along and therefore just copies a pointer; it is also why the gap
        // barely moved with arity (the allocate/free dominates, not the element loads).
        let ref_tp = Type::Reference(
            tuple_d_nr,
            borrows.map_or_else(crate::data::Deps::none, Clone::clone),
        );
        let tmp = if pass2_only {
            self.vars.work_refs_p2(&ref_tp, &mut self.lexer)
        } else {
            self.vars.work_refs(&ref_tp, &mut self.lexer)
        };
        if !self.first_pass {
            self.change_var_type(tmp, &ref_tp);
            // loft#857 — and the deps alone are not enough to stop the free, because the
            // scope-exit sweep frees a `__ref_N` on its NAME (`scopes.rs`: "work-refs …
            // accumulate unfreed stores") ahead of asking whether it owns anything — a rule
            // written for the work-refs that back ref-returning calls, which do own what
            // they hold.  So it freed the borrowing cursor too, and reading `v[i]` out of a
            // `vector<(…)>` PARAMETER destroyed the CALLER's vector store on return: the
            // slot was recycled, and the next call's `+=` appended through a handle that
            // now named another record entirely.  Suppressing the free for the OWNING
            // sources instead leaks their return buffer, which is what a blanket skip did
            // to the four `pair(…)` returns in `822-vector-tuple-spellings.loft`.
            //
            // Only the MARK is pass-2: the variable table persists across passes by name
            // while the `__ref_N` counter restarts, so a pass-1 mark could land on whatever
            // temp pass 2 gives that name (loft#848) and suppress a free that is real.
            if borrows.is_some() {
                self.vars.set_skip_free(tmp);
            }
        }
        let tuple_val = self.read_stored_tuple_var(tmp, tuple_d_nr, &elems_vec);
        v_block(
            vec![v_set(tmp, dbref), tuple_val],
            Type::Tuple(elems_vec),
            "tuple_unbox",
        )
    }

    pub(crate) fn read_stored_tuple_var(
        &mut self,
        var: u16,
        tuple_d_nr: u32,
        elems_vec: &[Type],
    ) -> Value {
        // Stored tuples MUST use the synthetic `__tuple<…>` struct's
        // post-finish field positions (the same offsets used by
        // `OpGetInt` for ordinary struct fields).  Falls back to the
        // alignment-aware `element_stack_offsets` only on early-parse paths
        // before `finish_type` has run.
        let offsets: Vec<u16> = crate::data::stored_tuple_offsets_for_def(
            &self.data,
            &self.database,
            tuple_d_nr,
            elems_vec.len(),
        )
        .unwrap_or_else(|| {
            crate::data::element_stack_offsets(elems_vec)
                .into_iter()
                .map(|x| x as u16)
                .collect()
        });
        let mut tuple_elems = Vec::new();
        for (i, et) in elems_vec.iter().enumerate() {
            let off = u32::from(offsets[i]);
            if let Some(read) =
                self.out_of_line_tuple_member(tuple_d_nr, i, et, off, &Value::Var(var))
            {
                tuple_elems.push(read);
                continue;
            }
            // @PLN25 — a member declared `S?` is STORED as the tagged `__nullable<S>`, so its
            // bytes at `off` are the discriminant followed by the payload.  Reading them as a
            // dense `S` starts one field early AND cannot spell absence, which is why an
            // indexed read answered the discriminant as the first field and a cleared element
            // came back as a record of zeroes.  Project through the tag instead.
            if let Some(tagged) = self.tuple_elem_tag_read(tuple_d_nr, i, &Value::Var(var), off, et)
            {
                tuple_elems.push(tagged);
                continue;
            }
            // loft#1503 — as in `get_val`'s own tuple arm: the STORED spelling decides the
            // read op, because that is what set the layout.
            let et = &crate::data::Data::tuple_member_stored(et);
            // A `τ?` member spells absence in its own bytes (`@FR-L-Null`), so it is read with
            // its nullability — the one encoding its write (`set_field`, `emit_set_one_element`)
            // stores.
            let nullable = matches!(et, Type::Optional(_));
            tuple_elems.push(self.get_val(et, nullable, off, Value::Var(var), u32::MAX));
        }
        Value::Tuple(tuple_elems)
    }

    /// The type a name taking member `i` of the tuple `code` gets where that member is a tuple
    /// itself: `tp`, its records and lists naming what the literal built them in.
    /// `(a, z) = ((L { … }, 1), 5)` released the record beside its work-ref (`@FR-H-FreeTwice`).
    pub(crate) fn nested_member_type(code: &Value, i: usize, tp: &Type) -> Type {
        fn named(tp: &Type, items: &[&Value]) -> Type {
            let Type::Tuple(elems) = tp.base() else {
                let mut of: Vec<u16> = Vec::new();
                for item in items {
                    if let Value::Block(b) = item.unspan() {
                        of.extend(b.result.depend());
                    }
                }
                return if of.is_empty() || tp.heap_dep().is_none() || !tp.depend().is_empty() {
                    tp.clone()
                } else {
                    tp.with_deps(&crate::data::Deps::frame(of))
                };
            };
            Type::Tuple(
                elems
                    .iter()
                    .enumerate()
                    .map(|(k, e)| {
                        let inner: Vec<&Value> = items
                            .iter()
                            .filter_map(|item| match item.unspan() {
                                Value::Tuple(ms) => ms.get(k),
                                _ => None,
                            })
                            .collect();
                        named(e, &inner)
                    })
                    .collect(),
            )
        }
        if unbox_member_deps_off() || !matches!(tp.base(), Type::Tuple(_)) {
            return tp.clone();
        }
        let mut ends = Vec::new();
        literal_tails(code, &mut ends);
        let items: Vec<&Value> = ends.iter().filter_map(|t| t.get(i)).collect();
        named(tp, &items)
    }

    /// The member types of a tuple held from `code`: `elems`, where every heap member of a
    /// [`Parser::unbox_tuple_from_dbref`] block borrows the work-ref the block binds.
    ///
    /// `@FR-B-View` — the unboxed members are READS of the record that work-ref holds
    /// (`OpGetField(__ref_N, …)`).  Typed dep-less, a local or stash holding the tuple owned
    /// them, and the scope end freed `t.0` — a DbRef into the work-ref's own store — and then
    /// the work-ref (`@FR-H-FreeTwice`).  Any other `code` answers `elems` unchanged.
    /// `LOFT_NO_UNBOX_MEMBER_DEPS=1` leaves the members owning.
    pub(crate) fn unboxed_member_types(code: &Value, elems: &[Type]) -> Vec<Type> {
        /// The work-refs the unboxes `code` answers bind, one per arm of a branch.  `binds` are the
        /// names the blocks around it bind: `{ x = <unbox>; …; x }` (`v[1]!`) answers that unbox.
        fn sources<'a>(code: &'a Value, binds: &mut Vec<(u16, &'a Value)>, out: &mut Vec<u16>) {
            match code.unspan() {
                Value::Block(b) if b.name == "tuple_unbox" => {
                    if let Some(Value::Set(w, _)) = b.operators.first().map(Value::unspan) {
                        out.push(*w);
                    }
                }
                value @ (Value::Block(_) | Value::Insert(_)) => {
                    let operators = match value {
                        Value::Block(b) => &b.operators,
                        Value::Insert(ops) => ops,
                        _ => return,
                    };
                    let outer = binds.len();
                    for o in operators {
                        if let Value::Set(t, rhs) = o.unspan() {
                            binds.push((*t, rhs));
                        }
                    }
                    if let Some(last) = operators.last() {
                        sources(last, binds, out);
                    }
                    binds.truncate(outer);
                }
                Value::If(_, then, other) => {
                    sources(then, binds, out);
                    sources(other, binds, out);
                }
                Value::Var(x) => {
                    if let Some(at) = binds.iter().rposition(|(t, _)| t == x) {
                        // Only the names bound before it can stand in what it was bound to.
                        let mut before = binds[..at].to_vec();
                        sources(binds[at].1, &mut before, out);
                    }
                }
                _ => {}
            }
        }
        /// `tp` as a read of the records `held` name; a tuple in a tuple reads its members there.
        fn view(tp: &Type, held: &[u16]) -> Type {
            match tp.base() {
                Type::Tuple(inner) => Type::Tuple(inner.iter().map(|e| view(e, held)).collect()),
                _ if tp.heap_dep().is_some() => {
                    tp.with_deps(&crate::data::Deps::frame(held.to_vec()))
                }
                _ => tp.clone(),
            }
        }
        if unbox_member_deps_off() {
            return elems.to_vec();
        }
        let mut held = Vec::new();
        sources(code, &mut Vec::new(), &mut held);
        elems
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let mut of = held.clone();
                if !matches!(code.unspan(), Value::Tuple(_)) {
                    built_member_owners(code, i, e, &mut of);
                    copied_member_owners(code, i, &mut of);
                }
                if of.is_empty() {
                    e.clone()
                } else {
                    view(e, &of)
                }
            })
            .collect()
    }

    /// loft#821 — the DbRef a [`Parser::unbox_tuple_from_dbref`] block reads FROM, if
    /// `code` is such a block.
    ///
    /// `v[i]` on a `vector<(…)>` parses as a READ: the element's DbRef is unboxed into a
    /// stack tuple.  As the left-hand side of `v[i] = t` that read is the wrong shape —
    /// the write needs the DbRef the elements live at.  Peel the unbox to recover it
    /// rather than re-deriving the element address, so the write can never address a
    /// different slot than the read.
    pub(crate) fn stored_tuple_dest(code: &Value) -> Option<Value> {
        let Value::Block(b) = code.unspan() else {
            return None;
        };
        // A tuple of a type variable defers its unbox (`TV_TUPLE_READ`), whose one
        // operand is the element's address.
        if b.name == Self::TV_TUPLE_READ && b.operators.len() == 1 {
            return Some(b.operators[0].clone());
        }
        // A struct field of tuple type read while a `&` link parses (loft#1883).
        if b.name == Self::TUPLE_FIELD_PLACE
            && let Some(Value::Drop(field)) = b.operators.first().map(Value::unspan)
        {
            return Some((**field).clone());
        }
        if b.name != "tuple_unbox" {
            return None;
        }
        match b.operators.first()?.unspan() {
            Value::Set(_, dbref) => Some((**dbref).clone()),
            _ => None,
        }
    }

    /// Member `idx` of a record-backed tuple `d_nr` (`__tuple<…>`, members `elems`) read off
    /// `base` — the ONE read the projection `t.i` and the destructuring `for (a, b) in v`
    /// share.  At the synthetic struct's own field offset; for an OPEN tuple (a tuple of a
    /// type variable, which has no offsets yet) deferred to each monomorph as an open
    /// instance's field is (`Parser::TV_FIELD`).
    pub(crate) fn stored_tuple_member_read(
        &mut self,
        d_nr: u32,
        idx: usize,
        elems: &[Type],
        base: Value,
    ) -> Value {
        if self.data.is_open_instance(d_nr) {
            return self.get_field(d_nr, idx, base);
        }
        let offset = if let Some(v) =
            crate::data::stored_tuple_offsets_for_def(&self.data, &self.database, d_nr, elems.len())
        {
            u32::from(v[idx])
        } else {
            crate::data::element_stack_offsets(elems)[idx] as u32
        };
        if let Some(read) = self.out_of_line_tuple_member(d_nr, idx, &elems[idx], offset, &base) {
            return read;
        }
        let nullable = matches!(elems[idx], Type::Optional(_));
        self.get_val(&elems[idx], nullable, offset, base, u32::MAX)
    }

    /// `@FR-L-OutOfLine`, `@C182` — member `idx` of the record-backed tuple `d_nr` read at
    /// `offset` off `base`, where it is a LINK WORD: a `τ?` of a type on a size cycle, as the
    /// struct field is, which the tuple's builder writes as one (`OpChildRecInPlace`).  It
    /// reads as a field's does, the child record it names.  `None` for a member held in
    /// line.  The one answer every read of a tuple member asks — the projection, a place
    /// pattern, a destructuring bind: read in line, it named the link word's own bytes as a
    /// record (@PLN236 P2 probe `a12_tuple`).
    pub(crate) fn out_of_line_tuple_member(
        &mut self,
        d_nr: u32,
        idx: usize,
        elem: &Type,
        offset: u32,
        base: &Value,
    ) -> Option<Value> {
        if d_nr == u32::MAX || !self.data.field_is_out_of_line(d_nr, idx) {
            return None;
        }
        self.expr_not_null = false;
        self.expr_not_null_name.clear();
        Some(self.out_of_line_read(elem, offset, base.clone()))
    }

    /// [`Self::stored_tuple_member_place`] for an element of a tuple of a TYPE VARIABLE
    /// (`@FR-G-Type`): the read is a deferred unbox (`TV_TUPLE_READ`), and `.k` of it is the
    /// element record's field `k`, deferred to each monomorph as an open instance's field is
    /// — a place a write reaches, where the unboxed copy was not.  Only for an element READ
    /// FROM A PLACE, as there.
    pub(crate) fn open_tuple_member_place(&mut self, code: &Value, idx: usize) -> Option<Value> {
        let Value::Block(b) = code.unspan() else {
            return None;
        };
        if b.name != Self::TV_TUPLE_READ || b.operators.len() != 1 {
            return None;
        }
        let open = self.open_tuple_of(&b.result)?;
        let dbref = b.operators[0].clone();
        self.vector_element_cursor_deps(&dbref)?;
        if idx >= self.data.def(open).attributes.len() {
            return None;
        }
        Some(self.get_field(open, idx, dbref))
    }

    /// `@FR-T-Proj` — `v[i].k` on a `vector<(…)>` as the member's PLACE: the member read off the
    /// element's own `__tuple<…>` record, the shape `r[i].b` has for a struct element.
    ///
    /// `v[i]` unboxes the element into a stack tuple (a READ, `(T-Cons)`), and `.k` of that
    /// was a member of the COPY — so a write through it wrote nowhere the program keeps:
    /// `v[i].1 = [66]` refilled a view of the member and appended, `+=` concatenated twice,
    /// a text member panicked or was refused as a value, a scalar member write was not
    /// implemented.  A tuple held in a struct FIELD never had this, because its read is a
    /// literal tuple of member reads and `.k` takes the member read itself (P197); this is
    /// the same answer for the element spelling.  Only where the element is READ FROM A
    /// PLACE (a borrowing cursor): an element of a call's result has no place to write
    /// and its temp owns the store it frees, so it keeps the copy.
    pub(crate) fn stored_tuple_member_place(&self, code: &Value, idx: usize) -> Option<Value> {
        let Value::Block(b) = code.unspan() else {
            return None;
        };
        // A struct field of tuple type read while a `&` link parses (`TUPLE_FIELD_PLACE`): each
        // member is already its own read of the field's record, so the member IS that read
        // (`c = &w.pair.0` links the field's member as `flip(w.pair.0)` does).
        if b.name == Self::TUPLE_FIELD_PLACE
            && let [Value::Drop(_), members] = b.operators.as_slice()
            && let Value::Tuple(members) = members.unspan()
        {
            return members.get(idx).cloned();
        }
        if b.name != "tuple_unbox" || b.operators.len() != 2 {
            return None;
        }
        let (Value::Set(tmp, dbref), Value::Tuple(members)) =
            (b.operators[0].unspan(), b.operators[1].unspan())
        else {
            return None;
        };
        let member = members.get(idx)?;
        // (The field of a held record is addressed as such, `Parser::tuple_value_held_once`.)
        // A `!` names the element it discharges.
        let address = match dbref.unspan() {
            Value::Block(b) if b.name == "ncr" => match b.operators.first().map(Value::unspan) {
                Some(Value::Set(_, address)) => address,
                _ => return None,
            },
            _ => dbref,
        };
        if !matches!(address.unspan(), Value::Call(d, _) if self.data.def(*d).name() == "OpGetField")
        {
            self.vector_element_cursor_deps(address)?;
        }
        // A member that reads its record more than once — a nested tuple, a tagged `S?` —
        // evaluates the address once per read once it is inlined, so the address must be
        // one that can be repeated: element and field lookups over locals and constants.  An
        // index computed by a call (`v[f()].1`) keeps the copy, which evaluates it once.
        let mut uses = 0;
        member.walk(&mut |n| {
            if matches!(n, Value::Var(v) if v == tmp) {
                uses += 1;
            }
        });
        if uses == 0 {
            return None;
        }
        if uses > 1 && !self.address_repeatable(dbref) {
            // A nested tuple read off an address that must be evaluated once: keep the
            // address in its temp and hand back the nested member as an unbox of its own, so
            // the next `.k` peels it again and reaches one member read.
            let Type::Tuple(elems) = b.result.base() else {
                return None;
            };
            if !matches!(member.unspan(), Value::Tuple(_)) {
                return None;
            }
            return Some(v_block(
                vec![b.operators[0].clone(), member.clone()],
                elems.get(idx)?.clone(),
                "tuple_unbox",
            ));
        }
        let mut place = member.clone();
        crate::parser::expressions::substitute_value(&mut place, &Value::Var(*tmp), dbref);
        Some(place)
    }

    /// Can `v` be evaluated twice with one answer and no effect?  Built-in operators over
    /// locals and constants only: no user function, no fn-ref call, no assignment.
    pub(crate) fn address_repeatable(&self, v: &Value) -> bool {
        let mut ok = true;
        v.walk(&mut |n| match n {
            Value::Call(d, _) => ok &= self.data.def(*d).name().starts_with("Op"),
            Value::CallRef(_, _) | Value::Set(_, _) | Value::Block(_) | Value::Loop(_) => {
                ok = false;
            }
            _ => {}
        });
        ok
    }

    /// loft#1072 — the PLACE a `fn_ref_field_read` block reads from: the host reference,
    /// the byte offset the 4-byte d_nr sits at, and whether the field carries a
    /// `__closure_rec` half at `pos + 4`.
    ///
    /// A fn-ref read is a Block, not the `Call` (a getter) or `Var` shape the assignment
    /// dispatcher recognises as a place, because @PLN114's split layout takes two reads to
    /// assemble the 20-byte pair. So `h.f = inc` was not recognised as writing ANYWHERE
    /// and fell through to *"Not implemented operation = for type function(…)"* — a
    /// message about the `=` operator, for a field that had accepted the same value in a
    /// literal one line earlier. Peel the read to recover the destination, exactly as
    /// [`Self::stored_tuple_dest`] does for a stored tuple, so the write can never address
    /// a different slot than the read.
    ///
    /// The layout answer comes from the READ's own shape — an `OpRefFromChildRec` second
    /// half means split, an `OpNullRefSentinel` means the legacy four bytes. That is the
    /// same source of truth the reader used, so reader and writer cannot disagree about
    /// where the closure half lives (or whether there is one).
    /// The sibling variants that declare `method`, when `t` is a struct-enum VARIANT value
    /// that does not — named for a refusal ("declared for Circle, Square"), or `None` when
    /// `t` is no variant or no sibling declares it.
    fn sibling_variants_with_method(&self, t: &Type, method: &str) -> Option<String> {
        let Type::Reference(child, _) = t.base() else {
            return None;
        };
        let parent = self.data.def(*child).parent();
        if parent == u32::MAX || !matches!(self.data.def_type(parent), DefType::Enum) {
            return None;
        }
        let declared: Vec<String> = self
            .data
            .children_of(parent)
            .filter(|&c| c != *child && self.data.def_type(c) == DefType::EnumValue)
            .filter(|&c| {
                let m = self.data.def_nr(&self.data.method_key(c, method, 0));
                m != u32::MAX
                    && matches!(self.data.def_type(m), DefType::Function | DefType::Generic)
            })
            .map(|c| self.data.def(c).name().to_string())
            .collect();
        (!declared.is_empty()).then(|| declared.join(", "))
    }

    pub(crate) fn fn_ref_place(&self, code: &Value) -> Option<(Value, Value, bool)> {
        let Value::Block(b) = code.unspan() else {
            return None;
        };
        if b.name != "fn_ref_field_read" || b.operators.len() != 2 {
            return None;
        }
        let Value::Call(get_nr, args) = b.operators[0].unspan() else {
            return None;
        };
        if self.data.def(*get_nr).name() != "OpGetInt4" {
            return None;
        }
        let host = args.first()?.clone();
        let pos = args.get(1)?.clone();
        let split = matches!(
            b.operators[1].unspan(),
            Value::Call(d, _) if self.data.def(*d).name() == "OpRefFromChildRec"
        );
        Some((host, pos, split))
    }

    /// The attribute index of the `fn(…)` field of `d_nr` stored at byte offset `pos`.
    ///
    /// Inverts [`Self::field_position`], which is what put the offset into the read in the
    /// first place — the assignment site has the offset and needs the attribute back, to
    /// hand the write to the same `set_field` the struct LITERAL uses. Only `fn(…)` fields
    /// are considered, so an offset shared with a differently-typed field cannot match.
    pub(crate) fn fn_ref_attr_at(&mut self, d_nr: u32, pos: i32) -> Option<usize> {
        let names: Vec<(usize, String)> = (0..self.data.def(d_nr).attributes().len())
            .filter(|&f| matches!(self.data.attr_type(d_nr, f).base(), Type::Function(..)))
            .map(|f| (f, self.data.attr_name(d_nr, f)))
            .collect();
        names.into_iter().find_map(|(f, nm)| {
            let p = self
                .database
                .position(self.data.def(d_nr).known_type(), &nm);
            (p != u16::MAX && i32::from(p) == pos).then_some(f)
        })
    }

    /// Bind an element accessor's INDEX to a local, so a destination that is written
    /// through more than once evaluates it exactly once.
    ///
    /// Returns the accessor with its index replaced by that local, plus the statement that
    /// binds it — prepend those to the writes.  An index that is already a variable or a
    /// constant is returned untouched (nothing to save), and so is any shape that is not an
    /// element accessor.
    pub(crate) fn hoist_index_arg(&mut self, dest: Value) -> (Value, Vec<Value>) {
        let Value::Call(d_nr, args) = dest.unspan() else {
            return (dest, Vec::new());
        };
        let Some(index) = args.last() else {
            return (dest, Vec::new());
        };
        if matches!(index.unspan(), Value::Var(_) | Value::Int(_)) {
            return (dest, Vec::new());
        }
        let (d_nr, mut args) = (*d_nr, args.clone());
        let tmp = self.create_unique("__elm_idx", &self.count_type());
        self.vars.defined(tmp);
        let bind = crate::data::v_set(tmp, args.pop().unwrap_or(Value::Null));
        args.push(Value::Var(tmp));
        (Value::Call(d_nr, args), vec![bind])
    }

    /// `@F97` — whether `v`, a text index or slice bound as written, counts a text's
    /// CHARACTERS: a `len` of a text (either spelling), a sum or difference with one as a term
    /// (`i + len(pat)`, `len(s) - 1`), or a local holding one (`char_count_locals`).  A bound
    /// is a BYTE offset, so such a bound lands short of where it was measured on any text with
    /// a multi-byte character, and `size` — the byte count — is right on every text.  Nothing
    /// else is a character count here: `len` of a `character` is its byte length, and a
    /// count reached through any other operator or call is not recognised (a miss, never a
    /// false warning).
    pub(crate) fn counts_text_chars(&self, v: &Value) -> bool {
        match v.unspan() {
            Value::Call(d, args) => match self.data.def(*d).name() {
                "t_4text_len" | "OpLengthText" => true,
                "OpAddInt" | "OpMinInt" => args.iter().any(|a| self.counts_text_chars(a)),
                _ => false,
            },
            Value::Var(n) => self.vars.char_count_locals.contains(n),
            _ => false,
        }
    }

    /// `@F97` — whether `v`, a bound of `char_slice` as written, is a BYTE offset: what a
    /// text's `find`, `rfind` or `size` answers, a text loop's `#index` or `#after`, a sum or
    /// difference with one as a term, one behind a `??` or a `!`, or a local holding one
    /// (`byte_offset_locals`).  A term that counts characters says the author converts, so such
    /// a bound is not judged.  The mirror of `counts_text_chars`; what it does not recognise is
    /// a miss, never a false warning.
    pub(crate) fn holds_byte_offset(&self, v: &Value) -> bool {
        if self.counts_text_chars(v) {
            return false;
        }
        match v.unspan() {
            Value::Call(d, args) => match self.data.def(*d).name() {
                "t_4text_find" | "t_4text_rfind" | "t_4text_size" | "OpSizeText"
                | "OpCursorNextPos" => true,
                "OpAddInt" | "OpMinInt" => args.iter().any(|a| self.holds_byte_offset(a)),
                _ => false,
            },
            Value::Var(n) => self.vars.byte_offset_locals.contains(n),
            // The value a `??` or a `!` tests is the first thing its block binds.
            Value::Block(b) if matches!(b.name, "ncc" | "ncr") => b.operators.first().is_some_and(
                |o| matches!(o.unspan(), Value::Set(_, x) if self.holds_byte_offset(x)),
            ),
            _ => false,
        }
    }

    /// `@F97` — warn when a text index or slice bound counts characters
    /// (`counts_text_chars`): `s[len(p)..]`, `s[i + len(pat)..]`, `s[0..len(p)]`,
    /// `n = len(p); s[n]`.  `what` names the bound for the message.
    fn warn_text_char_count_bound(&mut self, bound: &Value, what: &str) {
        if self.first_pass
            || !crate::keys::text_index_units_lint_enabled()
            || !self.counts_text_chars(bound)
        {
            return;
        }
        diagnostic!(
            self.lexer,
            Level::Warning,
            code = "text-slice-char-bound",
            "{what} counts characters with `len(text)`, but text positions are byte offsets — \
             it lands short on multi-byte text"
        );
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Mechanical,
            title: "use `size(text)` for the byte length".to_string(),
            condition: None,
            edit: None,
            concept: "len vs size",
            concept_ref: "@F97",
        });
    }

    /// `@F97` — `warn_text_char_count_bound` for a text index or a slice's start, `index` as
    /// written; a `..` after it names it a start.
    fn warn_text_index_counts_chars(&mut self, index: &Value) {
        let what = if self.lexer.peek_token("..") {
            "a text slice's start"
        } else {
            "a text index"
        };
        self.warn_text_char_count_bound(index, what);
    }

    /// @PLN110 3a / loft#749 — warn when a text slice ENDS at `len()` of the same text.
    ///
    /// `end` is the range end as written (before `convert` wraps it) and `subject` is the
    /// text being sliced.  Only a bound naming the SAME text warns: `s[i..len(other)]` is
    /// a different (and possibly deliberate) expression, and a bound held in a local is
    /// carried by `len_bound_locals` the same way the loop form carries it — that spelling
    /// is not a stylistic variant, it is the one real code reaches for.
    fn warn_text_len_slice_bound(
        &mut self,
        end: &Value,
        subject: &Value,
        bound_span: Option<(u32, u32, u32)>,
    ) {
        if self.first_pass || !crate::keys::text_index_units_lint_enabled() {
            return;
        }
        let bound = match end {
            Value::Call(d, largs)
                if matches!(
                    self.data.def(*d).original_name().as_str(),
                    "len" | "LengthVector"
                ) && largs.len() == 1 =>
            {
                crate::parser::operators::vec_key(&largs[0], &self.data)
            }
            Value::Var(n) => self.vars.len_bound_locals.get(n).copied(),
            _ => None,
        };
        if bound.is_none() || bound != crate::parser::operators::vec_key(subject, &self.data) {
            self.warn_text_char_count_bound(end, "a text slice's end");
            return;
        }
        diagnostic!(
            self.lexer,
            Level::Warning,
            code = "text-slice-char-bound",
            "a text slice ends at `len(text)` (a character count) but slice bounds are \
             byte offsets — this stops short on multi-byte text"
        );
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Mechanical,
            title: "use `size(text)` for the byte length".to_string(),
            condition: None,
            edit: None,
            concept: "len vs size",
            concept_ref: "@F97",
        });
        // loft#1003 — the applicable one of the two.  `len(t)` -> `size(t)` cannot carry an
        // edit from here: BOTH spellings warn (`s[i..len(s)]` and `s[i..s.len()]`) and they
        // put the `len` token in different places, so a 3-character rename at the bound's
        // start would turn `s.len()` into `sizelen()`.  That needs the `len` TOKEN's own
        // position, which this site does not have.
        //
        // Deleting the bound does not care which spelling it is: `s[i..<anything>]` becomes
        // `s[i..]`, which takes the rest — the cure this fix already names, and the one the
        // doc recommends for exactly this shape.  Measured on both spellings.
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Mechanical,
            title: "take the rest with `text[i..]`".to_string(),
            condition: None,
            edit: bound_span.map(|(line, col, len)| crate::diagnostics::Edit {
                line,
                col,
                len,
                text: String::new(),
            }),
            concept: "len vs size",
            concept_ref: "@F97",
        });
    }

    /// The type of a text slice `code` over bounds typed `from` and `till` (`@FR-N-Store`: "a
    /// null index reads null").  A nullable bound makes the slice `text?`, answering null when
    /// the bound is, through `(N-Prop)`'s guard; without it the runtime read a null bound as the
    /// position 0 — `t[1..maybe(0)]` answered "" and `t[maybe(0)..2]` the first two characters
    /// (loft#2306).
    fn text_slice_type(&mut self, code: &mut Value, from: &Type, till: Type) -> Type {
        let text = Type::Text(crate::data::Deps::none());
        if !matches!(from, Type::Optional(_)) && !matches!(till, Type::Optional(_)) {
            return text;
        }
        if self.first_pass {
            return Type::optional(text);
        }
        self.wrap_null_transparent(code, &[text.clone(), from.clone(), till], &text)
    }

    /// `@FR-E-Index`: the text is reduced first, then the index or the bounds left to right,
    /// each once; `code` arrives holding the reduced text and the bounds are parsed after it.
    pub(crate) fn parse_text_index(
        &mut self,
        code: &mut Value,
        p: &mut Value,
        index_t: &Type,
        index_start: &Position,
    ) -> Type {
        // @PLN110 3a — snapshot the raw index BEFORE `convert` may wrap it, so the
        // strict-index lint below can still recognise a bare loop variable.
        let raw_index = p.unspan().clone();
        // A first-pass UNRESOLVED index is not a wrong one — it is one whose type
        // pass 2 has not supplied yet, and refusing it here makes declaration order
        // decide whether a program compiles.  `heading_text = line[start..ln]` in the
        // published `markdown` broke exactly this way once operand deferral widened:
        // `start = hlevel + 1` correctly defers on pass 1, so the index arrives here
        // as `unknown` and this refusal fired on a program that had been compiling
        // for two releases.  Pass 2 sees the real type and still refuses a genuinely
        // non-integer index, which is the case this message is for.
        let deferred = self.first_pass && index_t.is_unknown();
        // @FR-N-Store — the index is a slot (see the vector index above).
        if !self.convert_store_lenient(
            p,
            index_t,
            &crate::data::I32,
            "the index",
            Some(index_start),
        ) && !deferred
        {
            // Name the offending type: the bare "invalid index" this used to
            // print reads as "indexing text is unsupported" and sent a consumer
            // hunting for a missing feature instead of at their index expression.
            diagnostic!(
                self.lexer,
                Level::Error,
                "Cannot index text with '{}' — an index must be an integer (`s[i]`, `s[i..]`, `s[i..j]`)",
                index_t.source_name(&self.data)
            );
        }
        self.warn_text_index_counts_chars(&raw_index);
        let mut other = Value::Null;
        if self.lexer.has_token("..") {
            let incl = self.lexer.has_token("=");
            // The end bound's type; an open end is the non-null `i32::MAX`.
            let mut end_t = self.count_type();
            if self.lexer.peek_token("]") {
                *code = self.cl(
                    "OpGetTextSub",
                    &[code.clone(), p.clone(), Value::Int(i32::MAX)],
                );
            } else {
                // loft#1003 — the bound's own extent, for the "take the rest" fix's edit:
                // the start of the end expression, and (after it is parsed) the start of the
                // `]` that closes the slice.  Taken here because this is the only point that
                // brackets the whole bound whatever it is spelled as.
                let bound_start = *self.lexer.peek_pos();
                let ot_type = self.expression(&mut other);
                let bound_end = *self.lexer.peek_pos();
                let bound_span = (bound_end.line == bound_start.line
                    && bound_end.pos > bound_start.pos)
                    .then(|| {
                        (
                            bound_start.line,
                            bound_start.pos,
                            bound_end.pos - bound_start.pos,
                        )
                    });
                // @PLN110 3a / loft#749 — snapshot the END before `convert` wraps it, for
                // the units lint below.
                let raw_end = other.unspan().clone();
                // Deferred on the first pass exactly as the START bound is, and for the
                // same reason: operand deferral can leave a bound untyped on pass 1, and
                // refusing it there makes declaration order decide whether a program
                // compiles.  `s[start..start + 2]` reaches this site with BOTH bounds
                // unresolved, which is why guarding only the start left the shape still
                // refused — with a different message, from four lines down.
                let end_deferred = self.first_pass && ot_type.is_unknown();
                if !self.convert_store_lenient(
                    &mut other,
                    &ot_type,
                    &crate::data::I32,
                    "the index",
                    Some(&bound_start),
                ) && !end_deferred
                {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Cannot end a text slice at '{}' — a range end must be an integer (`s[i..j]`)",
                        ot_type.source_name(&self.data)
                    );
                }
                // @PLN110 3a / loft#749 — `s[i..len(s)]` mixes units: a slice bound is a
                // BYTE offset but `len(text)` is a CHARACTER count, so on any text with a
                // multi-byte character the slice stops short.  It is the obvious spelling
                // of "from here to the end" and it is wrong for exactly the inputs an
                // ASCII test never produces — a `key=value` parse over an author-given
                // name reached it on the first accented character.  `size(s)` is the byte
                // count and is what this means; `s[i..]` says it without a bound at all.
                self.warn_text_len_slice_bound(&raw_end, code, bound_span);
                if incl {
                    other = self.cl("OpAddInt", &[other.clone(), Value::Int(1)]);
                }
                *code = self.cl("OpGetTextSub", &[code.clone(), p.clone(), other]);
                end_t = ot_type;
            }
            self.text_slice_type(code, index_t, end_t)
        } else {
            // @PLN110 3a — `for i in 0..len(s) { s[i] }` is a units error: `len(s)` is a
            // CHARACTER count but `s[i]` is byte-indexed, so the loop walks char-count byte
            // positions and under-runs / misreads multi-byte text. Warn (default-on) when the
            // index is a loop var bounded by `len` of the SAME text being indexed. Advisory —
            // iterate with `for c in s`, or use `0..size(s)` for a byte walk.
            if !self.first_pass
                && crate::keys::text_index_units_lint_enabled()
                && let Value::Var(iv) = &raw_index
                && let Some(bound) = self.vars.loop_len_bound(*iv)
                && crate::parser::operators::vec_key(code, &self.data) == Some(bound)
            {
                let iname = self.vars.name(*iv).to_string();
                diagnostic!(
                    self.lexer,
                    Level::Warning,
                    code = "text-index-char-bound",
                    "index `{iname}` walks `0..len(text)` (a character count) but `text[{iname}]` \
                     is byte-indexed — this under-runs / misreads multi-byte text"
                );
                self.lexer.fix_last(crate::diagnostics::Fix {
                    kind: crate::diagnostics::FixKind::Mechanical,
                    title: "iterate the characters with `for c in text`".to_string(),
                    condition: None,
                    edit: None,
                    concept: "len vs size",
                    concept_ref: "@F97",
                });
                self.lexer.fix_last(crate::diagnostics::Fix {
                    kind: crate::diagnostics::FixKind::Conditional,
                    title: "walk bytes with `0..size(text)`".to_string(),
                    condition: Some("you meant BYTES, not characters".to_string()),
                    edit: None,
                    concept: "len vs size",
                    concept_ref: "@F97",
                });
            }
            *code = self.cl("OpTextCharacter", &[code.clone(), p.clone()]);
            Type::Character
        }
    }

    /// Parse a trie subscript: `t[k]` (exact lookup) or `t[pre..]` / `t[pre..:n]`
    /// (the prefix slice).  Returns `Some(typedef)` for the slice — the caller uses it
    /// as the iterated type — and `None` for the exact lookup, which `parse_key` has
    /// already lowered to `OpGetRecord`.
    ///
    /// The prefix form does NOT go through `parse_key`'s range branch: that branch
    /// walks a key INTERVAL between two bounds, and a trie has one bound because the
    /// prefix is the entire query (`doc/claude/plans/text-keyed-trie.md` step 5).
    /// `t[a..b]` is therefore refused rather than silently answering an interval.
    fn parse_trie_slice(
        &mut self,
        code: &mut Value,
        typedef: &Type,
        key_types: &[Type],
    ) -> Option<Type> {
        let mut pre = Value::Null;
        let pt = self.expression(&mut pre);
        if !self.convert(&mut pre, &pt, &key_types[0]) && !self.first_pass {
            diagnostic!(self.lexer, Level::Error, "Invalid index key");
        }
        if !self.lexer.has_token("..") {
            // Exact lookup — same lowering every keyed collection uses.
            let known = if self.first_pass {
                Value::Null
            } else {
                self.type_info(typedef)
            };
            let ls = vec![code.clone(), known, Value::Int(1), pre];
            *code = self.cl("OpGetRecord", &ls);
            return None;
        }
        self.lexer.has_token("="); // `..=` reads the same: a prefix has no upper bound
        let limit = if self.lexer.has_token(":") {
            let mut n = Value::Null;
            let nt = self.expression(&mut n);
            if !self.convert(&mut n, &nt, &crate::data::I64) {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "trie prefix limit must be an integer"
                );
            }
            n
        } else {
            Value::Long(crate::database::SLICE_UNCAPPED)
        };
        if !self.first_pass && !self.lexer.peek_token("]") {
            diagnostic!(
                self.lexer,
                Level::Error,
                "a trie slice is a PREFIX, not an interval — write `t[\"kerk\"..]` (every key \
                 beginning with `kerk`) or `t[\"kerk\"..:n]` for the first n; an upper bound \
                 asks for a key interval, which `sorted<…>` answers"
            );
        }
        if !self.first_pass && !self.iterable_context {
            diagnostic!(
                self.lexer,
                Level::Error,
                "a trie prefix slice is a `for`-loop iterator, not a value — iterate it \
                 directly (`for x in t[pre..] {{ … }}`) or materialise a vector with a \
                 comprehension (`[for x in t[pre..] {{ x }}]`)"
            );
        }
        if !self.first_pass {
            let tp = self.get_type(typedef);
            let fn_nr = self.data.def_nr("n_trie_prefix");
            if tp != u16::MAX && fn_nr != u32::MAX {
                *code = Value::Call(
                    fn_nr,
                    vec![code.clone(), Value::Int(i32::from(tp)), pre, limit],
                );
            }
        }
        Some(typedef.clone())
    }

    /// @PLN48 S3 — parse a `spatial` range slice `xs[(fx,fy)..(tx,ty)]`,
    /// `xs[(fx,fy)..:n]`, or the open `xs[(fx,fy)..]`, and lower it to an
    /// `n_spatial_range` scratch-builder call.  Returns the Radix `typedef` so the
    /// enclosing `for` iterates the scratch it builds.  `(` has already been peeked.
    fn parse_spatial_slice(
        &mut self,
        code: &mut Value,
        typedef: &Type,
        key_types: &[Type],
    ) -> Type {
        // Parse a `(c0, c1, …)` coordinate tuple with exactly one value per axis of the
        // collection (`key_types.len()`), padded to MAX_AXES with `0` for the fixed-arity
        // `n_spatial_range` call.  The collection's own axis count drives how many the
        // range builder reads, so the padding is inert.
        let axes = key_types.len();
        let max_axes = crate::radix_db::MAX_AXES;
        let parse_tuple = |s: &mut Self| -> Vec<Value> {
            let mut out = Vec::new();
            s.lexer.token("(");
            loop {
                let i = out.len();
                let mut v = Value::Null;
                let vt = s.expression(&mut v);
                if !s.convert(&mut v, &vt, &key_types[i.min(axes - 1)]) {
                    diagnostic!(s.lexer, Level::Error, "Invalid spatial coordinate");
                }
                out.push(v);
                if !s.lexer.has_token(",") {
                    break;
                }
            }
            s.lexer.token(")");
            if out.len() != axes {
                diagnostic!(
                    s.lexer,
                    Level::Error,
                    "a spatial coordinate needs {axes} axes, got {}",
                    out.len()
                );
            }
            out.resize(max_axes, Value::Int(0));
            out
        };
        let from = parse_tuple(self);
        if !self.lexer.has_token("..") {
            diagnostic!(
                self.lexer,
                Level::Error,
                "a spatial slice needs a range: `xs[(x,y)..]`, `xs[(x,y)..:n]`, or `xs[(x1,y1)..(x2,y2)]`"
            );
        }
        // The `..` is followed by a till tuple `(tx,ty,…)`, a limit `:n`, or nothing.
        let (has_till, till, limit) = if self.lexer.peek_token("(") {
            (
                Value::Int(1),
                parse_tuple(self),
                Value::Long(crate::database::SLICE_UNCAPPED),
            )
        } else if self.lexer.has_token(":") {
            let mut n = Value::Null;
            let nt = self.expression(&mut n);
            // A first-pass UNRESOLVED limit is not a wrong one — the same escape the
            // start bound and the range end take a few hundred lines up, and for the
            // same reason: operand deferral can leave `xs[(0, 0)..: lim()]` untyped on
            // pass 1 when `lim` is declared lower in the file, and refusing it here makes
            // declaration order decide whether the program compiles.  Pass 2 has the real
            // type and still refuses a genuinely non-integer limit, which is the case this
            // message is for.
            //
            // Fifth site of one rule, and the one a behavioural sweep missed: 29 probes
            // over operation kinds and return types came back clean because nobody thinks
            // to write a spatial slice.  It was found by ENUMERATING the parser's
            // type-requirement refusals instead.
            let limit_deferred = self.first_pass && nt.is_unknown();
            if !self.convert(&mut n, &nt, &crate::data::I64) && !limit_deferred {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "spatial slice limit must be an integer"
                );
            }
            (Value::Int(0), vec![Value::Int(0); max_axes], n)
        } else {
            let uncapped = Value::Long(crate::database::SLICE_UNCAPPED);
            (Value::Int(0), vec![Value::Int(0); max_axes], uncapped)
        };
        // @FR-Slice-KeyedIter — the third keyed kind, refused like the other two: a slice
        // bound as a value answered one bogus record on both backends.
        if !self.first_pass && !self.iterable_context {
            diagnostic!(
                self.lexer,
                Level::Error,
                "a spatial slice is a `for`-loop iterator, not a value — iterate it \
                 directly (`for x in xs[(x1, y1)..(x2, y2)] {{ … }}`) or materialise a vector \
                 with a comprehension (`[for x in xs[(x1, y1)..(x2, y2)] {{ x }}]`)"
            );
        }
        if !self.first_pass {
            let tp = self.get_type(typedef);
            let fn_nr = self.data.def_nr("n_spatial_range");
            if tp != u16::MAX && fn_nr != u32::MAX {
                let mut args = vec![code.clone(), Value::Int(i32::from(tp))];
                args.extend(from); // fx, fy, fz
                args.push(has_till);
                args.extend(till); // tx, ty, tz
                args.push(limit);
                *code = Value::Call(fn_nr, args);
            }
        }
        typedef.clone()
    }

    /// Parse the key expression(s) of an index — `h[k]`, `h[k1, k2]`, `h[lo..hi]`.
    ///
    /// loft#683 — every "Invalid index key" below is reported in the SECOND pass only.
    /// Pass 1 collects definitions, so it sees an incomplete table by construction: a
    /// key whose type comes from a function declared further down the file reads as
    /// unknown there, and the conversion fails for a reason that has nothing to do
    /// with the program.  Raising it anyway aborted the parse before pass 2 — which
    /// knows every signature — ever ran, so `h[keys_declared_below()]` was rejected
    /// while the identical code with the callee moved up compiled.  File order is not
    /// otherwise significant in loft, which is what made it surprising.
    ///
    /// Nothing is lost by waiting: pass 2 re-parses the whole file and re-runs each
    /// check with the full type picture, so a genuinely wrong key is still rejected —
    /// just once, and pointing at a real mismatch.
    /// Expand a TUPLE key value into one value per element, so a lookup supplies exactly the
    /// key contents the collection's descriptors expect.
    ///
    /// A tuple key field is a compound key spelled as one field: `hash<Cell[pos]>` with
    /// `pos: (integer, integer)` registers TWO descriptors (`determine_keys_for`), so
    /// `h[(3, 4)]` has to hand over two contents.  Handing over the tuple whole left the
    /// runtime reading one content against two descriptors and indexing off the end of the
    /// collection reference — a panic inside `hash::find`, not a diagnostic.
    ///
    /// An operand that is not already a tuple local is bound to one first (its elements are
    /// read one by one, so an expression that does work must not be re-evaluated per
    /// element); the binding lands in `prelude` for the caller to run before the lookup.
    /// Nested tuples expand recursively, matching the descriptor side's flat element order.
    fn expand_tuple_key_values(
        &mut self,
        key: Vec<Value>,
        key_types: &[Type],
        prelude: &mut Vec<Value>,
    ) -> Vec<Value> {
        let mut out = Vec::with_capacity(key.len());
        for (i, val) in key.into_iter().enumerate() {
            let Some(tp) = key_types.get(i) else {
                out.push(val);
                continue;
            };
            self.expand_one_tuple_key(val, tp, prelude, &mut out);
        }
        out
    }

    fn expand_one_tuple_key(
        &mut self,
        val: Value,
        tp: &Type,
        prelude: &mut Vec<Value>,
        out: &mut Vec<Value>,
    ) {
        let Some(elems) = self.tuple_elements(tp) else {
            out.push(val);
            return;
        };
        // A tuple written AT the lookup — `h[(3, 4)]` — already has its elements as separate
        // expressions; take them directly rather than building a local to read them back
        // out of.
        if let Value::Tuple(written) = val.unspan()
            && written.len() == elems.len()
        {
            let written = written.clone();
            for (v, elem_tp) in written.into_iter().zip(elems.iter()) {
                self.expand_one_tuple_key(v, elem_tp, prelude, out);
            }
            return;
        }
        let holder = self.bind_tuple_operand(&val, tp, &elems, "__key_t", prelude);
        for (i, elem_tp) in elems.iter().enumerate() {
            let read = Value::TupleGet(holder, i as u16);
            self.expand_one_tuple_key(read, elem_tp, prelude, out);
        }
    }

    /// loft#882 / loft#889 — name the container a read VIEWS INTO, so the value read out
    /// of it can depend on it.
    ///
    /// A dep naming the owner is the whole reason a borrowed read is safe:
    /// `return_views_local` sees a borrow from a local and `materialize_view_return`
    /// copies the value into the return buffer BEFORE the container is freed.  A read
    /// that says nothing hands back a pointer into a store the same function frees on the
    /// way out.  (`--native` hides most of it: an empty dep list reads as OWNED there, so
    /// the assignment lowering inserts a defensive record copy — which is why such a
    /// program is deterministic garbage interpreted and correct natively.)
    ///
    /// Two container shapes need two moves.  A NAMED container — a local, a parameter, a
    /// field — is depended on directly.  An inline call producing a FRESH container has
    /// no name at parse time (`scopes.rs` lifts it into a `__lift_N` long after the
    /// materialisation decision has been made), so it is bound to a work-ref here and
    /// that is what the read depends on.  The work-ref comes from the `__ref_p2_N`
    /// sequence, which is separate from the one `ref_return` promotes out of, so a mint
    /// here cannot land on the name pass 1 left on the return buffer (loft#848).
    ///
    /// It binds on BOTH passes, and that is load-bearing rather than incidental: this
    /// dep is what tells `ref_return` the binding borrows, and a verdict that differs
    /// between the passes is worse than no verdict at all.  Skipping pass 1 read the
    /// binding as owned and renamed it ONTO the return buffer; pass 2 then saw the view
    /// and materialised — into the buffer the binding now was — so the copy read the
    /// record it had just re-minted and `e = make().f[0]; e` answered an empty one.
    ///
    /// Only a call that MINTS the container is bound — a loft-defined body whose return
    /// store is genuinely fresh.  WHICH call that is takes a step: `make_bag().h[k]` must
    /// name the BAG, because the element lives in the bag's store and not in the `h`
    /// projection's.  Naming the projection puts the bag in an inner scope, freed before
    /// the materialised copy reads it — worse than the borrow.
    ///
    /// The SUBSCRIPT is what asks, not the field read, and that placement is what keeps
    /// the binding to the reads that need it.  `return make().rows` returns the field
    /// itself, which the delivery machinery already copies out (loft#877, zt12) — binding
    /// a container there adds a holder nothing releases.  Only an element read out of the
    /// field views into the container, and only the subscript knows that is what this is.
    ///
    /// Returns the variable the read borrows from, if there is one to name.
    fn container_dep(&mut self, code: &mut Value, typedef: &Type) -> Option<u16> {
        if let Value::Var(x) = code.unspan() {
            return Some(*x);
        }
        // Reached THROUGH one or more field projections (`make_bag().h[k]`): bind the
        // ROOT call, because the element lives in the bag's store and not in the `h`
        // projection's.  Its type comes from the call's own return type, the only place
        // the bag is written down by the time the subscript asks.
        if let Some(root) = self.projection_root_mut(code) {
            let Value::Call(d_nr, args) = root.unspan() else {
                return None;
            };
            if !self.data.loft_defined(*d_nr) {
                return None;
            }
            // The return type's deps are the CALLEE's attribute numbers, bridged to this frame
            // (`@FR-O-Deps`): one naming the callee's hidden RETURN BUFFER is the buffer this
            // call hands it — the container is that buffer, as the pool reads it (`@FR-R-Reuse`).
            // One naming a visible parameter is dropped: the bind copies what a borrowing callee
            // answers (`@FR-O-Move`), and read as a caller variable it made the work-ref look
            // borrowed, so the copy had no owner (loft#2376).
            // A `-> &T` call IS the place its body returns (`@FR-B-RefType-Return`), and that place
            // lives in one argument: the read borrows what holds the argument, as a path through it
            // does, and copies nothing.  An argument no variable holds is a temporary, copied below.
            let def = self.data.def(*d_nr);
            if let Some(holder) = self.link_answer_holder(def, args) {
                return Some(holder);
            }
            let buffers: Vec<u16> = def
                .returned()
                .depend()
                .into_iter()
                .filter(|&a| def.attributes().get(a as usize).is_some_and(|at| at.hidden))
                .filter_map(|a| match args.get(a as usize).map(Value::unspan) {
                    Some(Value::Var(v)) => Some(*v),
                    _ => None,
                })
                .collect();
            let root_tp = def
                .returned()
                .without_deps()
                .with_deps(&crate::data::Deps::frame(buffers));
            return Some(self.bind_inline_container(root, &root_tp));
        }
        // A discharged call (`f()![k]`) is held by the work-ref its `!` bound it to.
        if let Value::Block(bl) = code.unspan()
            && bl.name == "ncr"
            && let Some(Value::Var(w)) = bl.operators.last().map(Value::unspan)
            && self.vars.is_inline_ref(*w)
        {
            return Some(*w);
        }
        // `f()![k]` and `(if c { f() } else { g() })[k]`: the list comes from one call buffer or
        // another, and is held whole, as a plain call's is (`@FR-H-Drop`).
        if let Some(buffers) = self.delivering_buffers(code, typedef) {
            let held = typedef
                .without_deps()
                .with_deps(&crate::data::Deps::frame(buffers));
            return Some(self.bind_inline_container(code, &held));
        }
        let Value::Call(d_nr, _) = code.unspan() else {
            return None;
        };
        if !self.data.loft_defined(*d_nr) {
            return None;
        }
        Some(self.bind_inline_container(code, typedef))
    }

    /// The variable that holds the place a call of `def`, a `-> &T` function, answers
    /// (`@FR-B-RefType-Return`): the root of the argument the place lives in, through further such
    /// calls.  `None` for any other call, and where the argument is a temporary.
    /// `LOFT_NO_LINK_IN_PLACE=1` answers `None`, and the read takes a copy of the record.
    fn link_answer_holder(&self, def: &crate::data::Definition, args: &[Value]) -> Option<u16> {
        if !def.returned_ref || !crate::keys::link_in_place_enabled() {
            return None;
        }
        let mut lives_in = def.returned().depend().into_iter().filter(|&a| {
            def.attributes()
                .get(a as usize)
                .is_some_and(|at| !at.hidden)
        });
        let (Some(at), None) = (lives_in.next(), lives_in.next()) else {
            return None;
        };
        self.link_argument_root(args.get(at as usize)?)
    }

    fn link_argument_root(&self, v: &Value) -> Option<u16> {
        if let Value::Call(d, args) = v.unspan() {
            let def = self.data.def(*d);
            if def.returned_ref {
                return self.link_answer_holder(def, args);
            }
            if def.name() == "OpCreateStack" || crate::use_analysis::names_a_place(&self.data, *d) {
                return self.link_argument_root(args.first()?);
            }
        }
        self.held_place_root(v)
    }

    /// The call buffers a list comes from, where a choice (`if`, `match`), a block, a check (`f()!`)
    /// or a default (`f() ?? g()`) answers it out of such buffers alone.  Each holds the list whole:
    /// one that holds a record the list is a field of is that record's.
    fn delivering_buffers(&self, code: &Value, tp: &Type) -> Option<Vec<u16>> {
        if !crate::keys::answer_holder_enabled()
            || !matches!(code.unspan(), Value::If(..) | Value::Block(_))
            || !matches!(tp.base(), Type::Vector(..))
        {
            return None;
        }
        let mut buffers = Vec::new();
        for d in tp.depend() {
            // The value a `??` checks stands in a temporary, a view of the buffer it came through.
            if self.vars.name(d).starts_with("__ncc_") {
                buffers.extend(self.vars.tp(d).depend());
            } else {
                buffers.push(d);
            }
        }
        let whole = |b: &u16| {
            let name = self.vars.name(*b);
            name.starts_with("__ref_")
                && !name.starts_with("__ref_p2_")
                && matches!(self.vars.tp(*b).base(), Type::Vector(..))
        };
        (!buffers.is_empty() && buffers.iter().all(whole)).then_some(buffers)
    }

    /// The innermost base of a chain of field projections, when `code` IS such a chain
    /// rooted at a CALL.  `None` for anything else, including a chain rooted at a
    /// variable — that root already has a name, and `parse_index` inherits its dep.
    fn projection_root_mut<'a>(&self, code: &'a mut Value) -> Option<&'a mut Value> {
        let Value::Call(d, args) = code.unspan_mut() else {
            return None;
        };
        // ONE list of the projection ops, shared with the bracket's witness walk
        // (`use_analysis::view_root_slots`), which asks the same question for the
        // opposite reason: this decides which inline container needs a NAME, that
        // decides which store the bracket MARKS.
        if !crate::use_analysis::is_projection_op(&self.data, *d) {
            return None;
        }
        let base = args.first_mut()?;
        match base.unspan() {
            Value::Call(bd, _) if crate::use_analysis::is_projection_op(&self.data, *bd) => {
                self.projection_root_mut(base)
            }
            Value::Call(_, _) => Some(base),
            _ => None,
        }
    }

    /// `@FR-B-View` — the temp that holds the answer of a call `place` lies in (`mk().y[1]`): a name
    /// bound to that place views it.  `None` for a place that starts elsewhere, and with
    /// `LOFT_NO_PLACE_HOLDER=1`.
    pub(crate) fn held_answer(&self, place: &Value) -> Option<u16> {
        if crate::env_once!(std::env::var_os("LOFT_NO_PLACE_HOLDER").is_some()) {
            return None;
        }
        match place.unspan() {
            Value::Call(d, args) if crate::use_analysis::names_a_place(&self.data, *d) => {
                self.held_answer(args.first()?)
            }
            Value::Block(b) if b.name == "inline_container" => match b.operators.last()?.unspan() {
                Value::Var(w) => Some(*w),
                _ => None,
            },
            _ => None,
        }
    }

    /// Is `v` read out of a value a call made (`mk().t[1]!`), which no name of the program holds?
    pub(crate) fn reads_an_answer(&self, v: &Value) -> bool {
        match v.unspan() {
            Value::Call(d, args) if crate::use_analysis::names_a_place(&self.data, *d) => {
                args.first().is_some_and(|a| self.reads_an_answer(a))
            }
            Value::Call(d, _) => {
                self.data.def(*d).is_loft_defined(self.data.body(*d))
                    && !self.data.def(*d).returned_ref
            }
            Value::Block(b) => b
                .operators
                .iter()
                .find_map(|op| match op.unspan() {
                    Value::Set(_, from) if !matches!(**from, Value::Null) => Some(from),
                    _ => None,
                })
                .is_some_and(|from| self.reads_an_answer(from)),
            _ => false,
        }
    }

    /// Replace `code` with `{ w = <code>; w }` and answer `w` — the work-ref that now
    /// NAMES the container, typed `tp`.
    fn bind_inline_container(&mut self, code: &mut Value, tp: &Type) -> u16 {
        let w = self.vars.work_refs_p2(tp, &mut self.lexer);
        self.vars.mark_inline_ref(w);
        let orig = std::mem::replace(code, Value::Null);
        *code = v_block(
            vec![v_set(w, orig), Value::Var(w)],
            tp.clone().depending(w),
            "inline_container",
        );
        w
    }

    /// @C99 — a keyed subscript is addressed by KEY (lookup, range, removal), never by position.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn parse_key(&mut self, code: &mut Value, typedef: &Type, key_types: &[Type]) {
        // A keyed kind with NO key only arrives after its declaration was refused
        // (`sorted<integer>` is "Expect token [" — `(Col-Sorted)` keys on a field), so the
        // lookup below has nothing to convert the key against.  Indexing `key_types[0]`
        // here was an internal compiler error on a program that had already been told
        // what was wrong; consume the subscript and leave the poisoned value instead.
        let Some(key_0) = key_types.first() else {
            let mut p = Value::Null;
            if !(self.lexer.peek_token("..") || self.lexer.peek_token("..=")) {
                self.expression(&mut p);
            }
            *code = Value::Null;
            return;
        };
        // detect open-start `col[..hi]` or `col[..]` before parsing expression.
        let open_start = self.lexer.peek_token("..") || self.lexer.peek_token("..=");
        let mut p = Value::Null;
        let _index_t = if open_start {
            Type::Null // from=[] → no lower bound
        } else {
            // A lookup key is a checked position like a call argument: the key field's type
            // is pushed on the one `⇐` channel, so a bare variant (`h[Green]`) resolves
            // against the key's enum exactly as `f(Green)` does against a parameter's.
            let saved_expected = std::mem::replace(&mut self.expected, key_0.clone());
            let key_at = *self.lexer.peek_pos();
            let t = self.expression(&mut p);
            let first_fact = std::mem::take(&mut self.operand_fact);
            self.check_key_fact(0, &first_fact);
            self.expected = saved_expected;
            // @FR-N-Store — a lookup KEY is a slot like an index: a null key reads null.
            if !self.convert_store_lenient(&mut p, &t, key_0, "the key", Some(&key_at))
                && !self.first_pass
            {
                // A tuple key is the one place the arity is worth naming: `h[(1, 2, 3)]` on
                // a `(integer, integer)` key is a plain miscount, and "Invalid index key"
                // leaves the reader comparing the two spellings by eye.
                if let (Some(given), Some(want)) =
                    (self.tuple_elements(&t), self.tuple_elements(&key_types[0]))
                    && given.len() != want.len()
                {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "this collection keys on {} — a {}-element tuple, but {} were given",
                        key_types[0].source_name(&self.data),
                        want.len(),
                        given.len()
                    );
                } else {
                    diagnostic!(self.lexer, Level::Error, "Invalid index key");
                }
            }
            t
        };
        let known = if self.first_pass {
            Value::Null
        } else {
            self.type_info(typedef)
        };
        let mut nr = usize::from(!open_start);
        let mut key = Vec::new();
        if !open_start {
            key.push(p);
        }
        if key_types.len() > 1 {
            while self.lexer.has_token(",") {
                if nr >= key_types.len() {
                    diagnostic!(self.lexer, Level::Error, "Too many key values on index");
                    break;
                }
                let mut ex = Value::Null;
                let saved_expected = std::mem::replace(&mut self.expected, key_types[nr].clone());
                let key_at = *self.lexer.peek_pos();
                let ex_t = self.expression(&mut ex);
                let ex_fact = std::mem::take(&mut self.operand_fact);
                self.check_key_fact(nr, &ex_fact);
                self.expected = saved_expected;
                if !self.convert_store_lenient(
                    &mut ex,
                    &ex_t,
                    &key_types[nr],
                    "the key",
                    Some(&key_at),
                ) && !self.first_pass
                {
                    diagnostic!(self.lexer, Level::Error, "Invalid index key");
                }
                key.push(ex);
                nr += 1;
            }
        }
        if self.lexer.has_token("..") || open_start {
            // Consume "..=" if present (open_start already peeked but didn't consume)
            let inclusive = if open_start {
                self.lexer.has_token(".."); // consume the ".."
                self.lexer.has_token("=")
            } else {
                self.lexer.has_token("=")
            };
            // D-key-1: a keyed range slice yields a `for`-only iterator (`Value::Iter`).
            // In a value position it would leave an un-consumed Iter (a parse-time panic in
            // `set_loop`, or a codegen "Iter should have been rewritten" panic) — emit one
            // clean diagnostic instead.  `set_loop` tolerates the missing loop so parsing
            // reaches here rather than panicking.
            if !self.first_pass && !self.iterable_context {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "a keyed range slice is a `for`-loop iterator, not a value — iterate it \
                     directly (`for x in coll[lo..hi] {{ … }}`) or materialise a vector with a \
                     comprehension (`[for x in coll[lo..hi] {{ x }}]`)"
                );
            }
            // loft#689 — a range asks the collection to walk its keys IN ORDER, which only
            // an ordered one can answer.  `hash` is unordered, and `spatial` is ordered by
            // Morton code rather than by a scalar key, so neither can step a scalar range:
            // both walked off the end of their iterator and SIGSEGV'd (open `coll[..]`
            // included — it is the same walk without bounds).  Single-key lookup `h[k]` and
            // whole-collection iteration are unaffected; they never step a range.
            if !self.first_pass {
                match typedef {
                    Type::Hash(_, _, _) => diagnostic!(
                        self.lexer,
                        Level::Error,
                        "a range needs an ordered collection, and `hash` is unordered — use \
                         `sorted<…>` or `index<…>` for a range, look one key up with `h[key]`, \
                         or iterate the whole collection with `for x in h`"
                    ),
                    Type::Radix(_, _, _) => diagnostic!(
                        self.lexer,
                        Level::Error,
                        "a `spatial` range is a COORDINATE slice, not a scalar one — write \
                         `s[(x1, y1)..(x2, y2)]` (the bounding box), or iterate the whole \
                         collection with `for x in s`"
                    ),
                    // `Type::Trie` is deliberately absent, not overlooked: a trie's range
                    // is a PREFIX, which is the reason the kind exists, and it never
                    // reaches here — the two `parse_key` callers route a trie subscript
                    // to `parse_trie_slice` before this branch is entered.
                    _ => {}
                }
            }
            let iter = self.create_unique("iter", &crate::data::I64);
            let mut walked = typedef.clone();
            let bind = self.hold_range_source(code, &mut walked);
            let typedef = &walked;
            // `@FR-I-Resume` — the collection this walk steps, for `iterator` to resume it by key.
            self.range_walks
                .insert((self.context, iter), typedef.clone());
            // A bounded range is the OTHER lowering of a keyed iteration, and this is its
            // cursor. Record it on the loop so `#remove` inside `for x in c[a..b]` reaches
            // the same local `OpStep` does (loft#1272).
            self.vars.set_loop_state_var(iter);
            let mut ls = Vec::new();
            if !self.first_pass {
                self.fill_iter(&mut ls, code, typedef, true, inclusive);
                ls.push(Value::Int(nr as i32));
                ls.append(&mut key);
            }
            // open-end — if next token is `]` or `,`, skip upper-bound expression.
            let open_end = self.lexer.peek_token("]") || self.lexer.peek_token(",");
            let mut nr = 0;
            if !open_end {
                let mut n = Value::Null;
                let key_at = *self.lexer.peek_pos();
                let n_t = self.expression(&mut n);
                if !self.convert_store_lenient(
                    &mut n,
                    &n_t,
                    &key_types[0],
                    "the key",
                    Some(&key_at),
                ) && !self.first_pass
                {
                    diagnostic!(self.lexer, Level::Error, "Invalid index key");
                }
                key.push(n);
                nr = 1;
            }
            if key_types.len() > 1 {
                while self.lexer.has_token(",") {
                    if nr >= key_types.len() {
                        diagnostic!(self.lexer, Level::Error, "Too many key values on index");
                        break;
                    }
                    let mut ex = Value::Null;
                    let key_at = *self.lexer.peek_pos();
                    let ex_t = self.expression(&mut ex);
                    if !self.convert_store_lenient(
                        &mut ex,
                        &ex_t,
                        &key_types[nr],
                        "the key",
                        Some(&key_at),
                    ) && !self.first_pass
                    {
                        diagnostic!(self.lexer, Level::Error, "Invalid index key");
                    }
                    key.push(ex);
                    nr += 1;
                }
            }
            ls.push(Value::Int(nr as i32));
            ls.append(&mut key);
            let mut start = v_set(iter, self.cl("OpIterate", &ls));
            if let Some(bind) = bind {
                start = Value::Insert(vec![bind, start]);
            }
            let mut ls = vec![Value::Var(iter)];
            self.fill_iter(&mut ls, code, typedef, false, inclusive);
            // S16b: annotate the step-block with the element type, not the collection type,
            // so that IR dumps and any type-driven passes see the correct element type.
            let elem_type = match typedef {
                Type::Sorted(el, _, dep) | Type::Index(el, _, dep) => {
                    Type::Reference(*el, dep.clone())
                }
                _ => typedef.clone(),
            };
            *code = Value::Iter(
                u16::MAX,
                Box::new(start),
                Box::new(v_block(
                    vec![self.cl("OpStep", &ls)],
                    elem_type,
                    "Iterate keys",
                )),
                Box::new(Value::Null),
            );
        } else if matches!(typedef, Type::Index(_, _, _) | Type::Sorted(_, _, _))
            && key_types.len() > 1
            && nr < key_types.len()
        {
            // partial-key match — rewrite idx[k1] as idx[k1..=k1].
            // Uses the existing inclusive-range iteration path with from=till=key.
            // D-key-1: like the range branch, a partial-key match yields a `for`-only
            // iterator — reject it in a value position with the same clean diagnostic.
            if !self.first_pass && !self.iterable_context {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "a keyed partial-key match is a `for`-loop iterator, not a value — iterate \
                     it directly (`for x in coll[key] {{ … }}`) or give every key field for a \
                     single-record lookup"
                );
            }
            let inclusive = true;
            let iter = self.create_unique("iter", &crate::data::I64);
            let mut walked = typedef.clone();
            let bind = self.hold_range_source(code, &mut walked);
            let typedef = &walked;
            // `@FR-I-Resume` — the collection this walk steps, for `iterator` to resume it by key.
            self.range_walks
                .insert((self.context, iter), typedef.clone());
            let mut ls = Vec::new();
            if !self.first_pass {
                // fill_iter calls set_loop which requires an active loop context.
                let loop_nr = self.vars.start_loop();
                self.fill_iter(&mut ls, code, typedef, true, inclusive);
                self.vars.finish_loop(loop_nr);
                ls.push(Value::Int(nr as i32));
                let from_key = key.clone();
                ls.append(&mut key);
                // till = same key values as from (inclusive prefix match)
                ls.push(Value::Int(nr as i32));
                ls.extend(from_key);
            }
            let mut start = v_set(iter, self.cl("OpIterate", &ls));
            if let Some(bind) = bind {
                start = Value::Insert(vec![bind, start]);
            }
            let mut ls = vec![Value::Var(iter)];
            {
                let loop_nr = self.vars.start_loop();
                self.fill_iter(&mut ls, code, typedef, false, inclusive);
                self.vars.finish_loop(loop_nr);
            }
            let elem_type = match typedef {
                Type::Sorted(el, _, dep) | Type::Index(el, _, dep) => {
                    Type::Reference(*el, dep.clone())
                }
                _ => typedef.clone(),
            };
            *code = Value::Iter(
                u16::MAX,
                Box::new(start),
                Box::new(v_block(
                    vec![self.cl("OpStep", &ls)],
                    elem_type,
                    "Partial key match",
                )),
                Box::new(Value::Null),
            );
        } else {
            // A tuple key field carries several key contents; `nr` counts the FIELDS the
            // caller supplied, which is what the too-few check below is about.
            let mut prelude = Vec::new();
            let mut vals = self.expand_tuple_key_values(key, key_types, &mut prelude);
            let mut ls = vec![code.clone(), known.clone(), Value::Int(vals.len() as i32)];
            ls.append(&mut vals);
            let lookup = self.cl("OpGetRecord", &ls);
            *code = if prelude.is_empty() {
                lookup
            } else {
                // The block DELIVERS the looked-up element, so it carries the element's
                // reference type.  Typed `Void` it type-checks and then hands the caller
                // nothing — the assigned variable read a garbage DbRef.
                let elem_type = match typedef {
                    Type::Sorted(el, _, dep)
                    | Type::Index(el, _, dep)
                    | Type::Hash(el, _, dep)
                    | Type::Radix(el, _, dep)
                    | Type::Trie(el, _, dep) => Type::Reference(*el, dep.clone()),
                    other => other.clone(),
                };
                prelude.push(lookup);
                v_block(prelude, elem_type, "keyed_tuple_lookup")
            };
            // @FR-Col-Spatial / @FR-Col-Trie — a short key is refused at every
            // keyed kind that has no partial-key ITERATION story, which is stated as the
            // COMPLEMENT of the kinds that do rather than by naming the kinds that do not.
            // Named the other way round this read `matches!(typedef, Type::Hash(…))`, and
            // `spatial` fell through both branches: `s[5]` on a `spatial<P[x, y]>` built a
            // complete lookup from a malformed key and answered null, indistinguishable from
            // a genuine miss, on both backends.  A kind added to the language now refuses by
            // default and someone has to argue it into the iterating set — which is the trade
            // the right way round, since the cost of an omission here is a silent null.
            //
            // `Index` and `Sorted` are the exception because a partial key is a real
            // operation there: it rewrites to `idx[k1..=k1]` and iterates, refused only in a
            // VALUE position (the branch above).  `spatial` is NOT that case even though its
            // Morton code has prefixes — a Z-order prefix is a quadrant, not a 1-D range, so
            // routing it through the range path would iterate the wrong records rather than
            // report.  And a raw Morton-code subscript is not a surface operation the rules
            // admit: `(Col-Trie)` shows what it looks like when a kind's own operation IS
            // admitted — *"a PREFIX slice — the operation the kind exists for"* — and
            // `(Col-Spatial)` names axes and an internal representation, nothing more.
            if nr < key_types.len()
                && !matches!(typedef, Type::Index(_, _, _) | Type::Sorted(_, _, _))
            {
                // Name the collection and both counts.  *"Too few key fields"* alone does not
                // say how many are wanted, which of several subscripts in a line is wrong, or
                // on what — and it made a guard with two cells VACUOUS, because two cells
                // expecting the identical string are satisfied by one error between them
                // (the first draft's; `1423-…` states the rule: each cell names what
                // the author wrote, which is what keeps the cells from making each other
                // vacuous).  `source_name` rather than `name`, per loft#1449.
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Too few key fields for `{}` — {} given, {} declared",
                    typedef.source_name(&self.data),
                    nr,
                    key_types.len()
                );
            }
        }
    }

    pub(crate) fn fill_iter(
        &mut self,
        ls: &mut Vec<Value>,
        code: &mut Value,
        typedef: &Type,
        add_keys: bool,
        inclusive: bool,
    ) {
        let known = self.get_type(typedef);
        if known == u16::MAX {
            return;
        }
        let mut on;
        let arg;
        // The element type, for the arms whose `arg` is a WIDTH rather than a type —
        // `e#remove` needs the type to free what an element owns.
        let mut elem_tp = u16::MAX;
        match self.database.types[known as usize].parts {
            Parts::Index(_, _) => {
                // The index TYPE: its walk steps by record and finds each record's slot
                // by key, so the stepper needs the keys, not a link offset.
                on = 1;
                arg = known;
            }
            Parts::Sorted(tp, _) => {
                on = 2;
                arg = self.database.size(tp);
                elem_tp = tp;
            }
            Parts::Ordered(tp, _) => {
                on = 3;
                arg = 4;
                elem_tp = tp;
            }
            Parts::Hash(_, _) | Parts::Radix(_, _) | Parts::Trie(_, _) => {
                // Route hash/radix iteration through the Ordered code as on=4.
                // The parser has substituted the iterated expression with a
                // `hash_scratch` ref to a fresh u32-stride rec-nr vector
                // (`build_rec_scratch`), so `data.pos` is always 4 and the source
                // (records) store_nr sits in the scratch header — on=4's `step`
                // yields there, which lets the scratch live in a writable store
                // when the source is read-only/exposed (expose-iteration-scratch).
                // In-place Ordered fields (a keyed struct field) stay on=3 above.
                on = 4;
                arg = 4;
            }
            _ => {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Cannot iterate; expected vector, sorted, index, text, or range"
                );
                return;
            }
        }
        if inclusive {
            on += 128;
        }
        // Key DIRECTION is the comparator's business and nothing else's: `keys::compare`
        // reverses per descending key, so the tree `btree::add` builds is already in the
        // declared order and a forward walk of it is the declared order.  The reverse bit
        // therefore carries ONE fact — did the user write `rev(...)` — the same way it
        // does for `sorted`, whose `ordered_range_cursors` reads no sign at all
        // (@FR-Col-Order-Sign).
        if self.reverse_iterator {
            on += 64;
        }
        if self.reverse_iterator {
            // Do not reset here — `iterator()` calls fill_iter twice and resets after both.
        }
        ls.push(code.clone());
        ls.push(Value::Int(i32::from(on)));
        ls.push(Value::Int(i32::from(arg)));
        // What `OpRemove` is handed, which is NOT always `arg`:
        //  - Index (on 1): the COLLECTION type, which is `arg` itself;
        //  - Sorted / Ordered (on 2 / 3): the ELEMENT type, because removing an
        //    element has to free what it owns and a width cannot say what that is
        //    (loft#903).  `arg` stays the STRIDE the stepper needs.
        //  - the rest: `arg`, which `#remove` never reads (hash iteration is
        //    rejected at the `#remove` site).
        let loop_db_tp = match on & 63 {
            1 => known,
            2 | 3 => elem_tp,
            _ => arg,
        };
        self.vars.set_loop(on, loop_db_tp, code);
        if add_keys {
            // loft#689 — the descriptor list is BAKED into the operand here, but the
            // table it reads is only filled by `determine_keys` at the end of a parse.
            // A collection type first created in pass 2 (`sorted<Rec[k]>` reached here
            // before any `finish()` had seen it) therefore baked an EMPTY list, and the
            // bounded range iterator then compared against `keys[0]` on it: SIGSEGV on
            // the interpreter, an out-of-bounds in `key_compare` on `--native`.  An open
            // range never compares, which is why `coll[..]` looked fine.
            //
            // Determine this one type's keys on demand instead of waiting for the sweep.
            // It is idempotent, so the end-of-parse pass still produces the same table.
            self.database.determine_keys_for(known as usize);
            ls.push(Value::Keys(
                self.database.types[known as usize].keys.clone(),
            ));
        }
    }
}

// `@FR-Cap-Read` / `@FR-Cap-Own` — the sandbox's read records for the operations that read a
// field without a `.field` site of their own.
impl Parser {
    /// Is `subject` a local this sandboxed function only ever assigned struct literals
    /// ([`Parser::sandbox_built`])?  Such data is the script's own.
    pub(crate) fn sandbox_built_local(&self, subject: &Value) -> bool {
        matches!(subject.unspan(), Value::Var(v)
            if self.sandbox_built.get(&(self.context, *v)) == Some(&true))
    }

    /// A sandboxed read of member `field` of `sd` other than through `.field` — a `match`
    /// pattern binding it or testing it.  Recorded when the member carries a `#read` link and
    /// `subject` is not data this function built.
    pub(crate) fn sandbox_read_member(&mut self, sd: u32, field: &str, subject: &Value) {
        if !self.in_sandbox || self.first_pass || self.sandbox_built_local(subject) {
            return;
        }
        self.note_open_field(sd, field);
        let reads = self.rights_to_read(sd, field);
        if reads.is_empty() {
            return;
        }
        let pos = *self.lexer.peek_pos();
        let entry = self.sandbox_field_reads.entry(self.context).or_default();
        for t in reads {
            entry.push((t, pos));
        }
    }

    /// `@FR-Cap-Read`, `@FR-Cap-Deny` — what a read of member `field` of `sd` asks for: its `#read`
    /// links.  A member that holds a function and carries none is asked for by its own name
    /// (`Host.act`, a word no policy grants): which function it is, is known only as the program
    /// runs, so nothing judges what it does.
    pub(crate) fn rights_to_read(&self, sd: u32, field: &str) -> Vec<String> {
        let links: Vec<String> = self
            .member_links(sd, field)
            .iter()
            .filter(|t| t.ends_with("#read"))
            .cloned()
            .collect();
        let a = self.data.attr(sd, field);
        if links.is_empty() && a != usize::MAX && hands_a_function(&self.data.attr_type(sd, a)) {
            return vec![self.member_name(sd, field)];
        }
        links
    }

    /// The member `field` of `sd` as its author names it.
    fn member_name(&self, sd: u32, field: &str) -> String {
        let named = self.declares_fields_of(sd);
        format!("{}.{field}", self.data.def(named).name())
    }

    /// A template reads a member whose type is one of its type variables: an instance that puts a
    /// function there reads a function (`@FR-G-Mono`).
    fn note_open_field(&mut self, sd: u32, field: &str) {
        let a = self.data.attr(sd, field);
        if a == usize::MAX
            || !self.member_links(sd, field).is_empty()
            || !self.data.mentions_type_var(&self.data.attr_type(sd, a))
        {
            return;
        }
        let read = (self.member_name(sd, field), *self.lexer.peek_pos());
        self.sandbox_open_fields
            .entry(self.context)
            .or_default()
            .push(read);
    }

    /// A sandboxed WHOLE-value read — the value rendered as text or JSON reads every field it
    /// reaches, so each `#read`-linked member anywhere in `tp` is a read (`@FR-Cap-Read`:
    /// `"{p}"` printed a field `p.hidden` was refused for).
    pub(crate) fn sandbox_read_whole(&mut self, tp: &Type, subject: &Value) {
        if !self.in_sandbox || self.first_pass {
            return;
        }
        let mut reads = Vec::new();
        // A literal is built here, and its own field expressions are recorded at their `.field` sites.
        if matches!(subject.unspan(), Value::Block(b) if b.name == "Object")
            || self.sandbox_built_local(subject)
        {
            self.collect_held_read_links(tp, &mut reads);
        } else {
            let mut seen = std::collections::HashSet::new();
            self.collect_read_links(tp, &mut seen, &mut reads);
        }
        let pos = *self.lexer.peek_pos();
        if self.data.mentions_type_var(tp) {
            self.sandbox_open_reads
                .entry(self.context)
                .or_default()
                .push(pos);
        }
        if reads.is_empty() {
            return;
        }
        let entry = self.sandbox_field_reads.entry(self.context).or_default();
        for t in reads {
            entry.push((t, pos));
        }
    }

    /// A sandboxed CONTENT comparison — `==` / `!=` read every field of both operands, so a
    /// `#read`-linked member reached through one that is not the script's own is a read: a
    /// loop of `p == P { …, hidden: c }` recovered a field `p.hidden` was refused for
    /// (`@FR-Cap-Read`).
    pub(crate) fn sandbox_read_compared(&mut self, tp: &Type, subject: &Value) {
        self.sandbox_read_whole(tp, subject);
    }

    /// The `#read` links a read of a whole record this function built meets.  Its plain members are
    /// what the function gave them; a record or a list in one may hold the host's data
    /// (`N { o: b.o }`), or lie behind a stored reference, and is read as `w.o` is.
    fn collect_held_read_links(&self, tp: &Type, out: &mut Vec<String>) {
        let (Type::Reference(d, _) | Type::Enum(d, _, _)) = tp.base() else {
            return self.collect_read_links(tp, &mut std::collections::HashSet::new(), out);
        };
        let mut seen = std::collections::HashSet::new();
        for holder in std::iter::once(*d).chain(self.data.children_of(*d)) {
            for a in self.data.def(holder).attributes() {
                self.collect_read_links(&a.typedef, &mut seen, out);
            }
        }
    }

    pub(crate) fn collect_read_links(
        &self,
        tp: &Type,
        seen: &mut std::collections::HashSet<u32>,
        out: &mut Vec<String>,
    ) {
        match tp.base() {
            Type::Reference(d, _) | Type::Enum(d, _, _) => {
                if !seen.insert(*d) {
                    return;
                }
                for a in 0..self.data.attributes(*d) {
                    let name = self.data.attr_name(*d, a);
                    out.extend(
                        self.member_links(*d, &name)
                            .iter()
                            .filter(|t| t.ends_with("#read"))
                            .cloned(),
                    );
                    let inner = self.data.attr_type(*d, a);
                    self.collect_read_links(&inner, seen, out);
                }
                let variants: Vec<u32> = self.data.children_of(*d).collect();
                for v in variants {
                    self.collect_read_links(
                        &Type::Reference(v, crate::data::Deps::none()),
                        seen,
                        out,
                    );
                }
            }
            Type::Vector(e, _) => self.collect_read_links(e, seen, out),
            Type::Hash(d, _, _)
            | Type::Sorted(d, _, _)
            | Type::Index(d, _, _)
            | Type::Radix(d, _, _)
            | Type::Trie(d, _, _) => {
                self.collect_read_links(&Type::Reference(*d, crate::data::Deps::none()), seen, out);
            }
            Type::Tuple(elems) => {
                for e in elems {
                    self.collect_read_links(e, seen, out);
                }
            }
            _ => {}
        }
    }
}

/// `LOFT_NO_UNBOX_MEMBER_DEPS=1` (STORE_RECORDS.md § The checks): a tuple held from a record's
/// unbox keeps its heap members owning — the re-free the store records must then report.
fn unbox_member_deps_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_UNBOX_MEMBER_DEPS").is_some())
}

/// Is a value of type `tp` a function, or a list or a tuple of them?  A record in it is no part of
/// the answer: its own members are asked for where they are read.
pub(crate) fn hands_a_function(tp: &Type) -> bool {
    match tp.base() {
        Type::Function(..) => true,
        Type::Vector(e, _) => hands_a_function(e),
        Type::Tuple(members) => members.iter().any(hands_a_function),
        _ => false,
    }
}
