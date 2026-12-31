// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! Method calls: which definition a call reaches once its argument types exist (a user method,
//! a generic template, a `#builtin`), the hints a call's arguments parse under, and the call's
//! emission.  A part of control flow split out of `control.rs`; the others are listed there.

use super::control::MethodSelect;
use super::{DefType, Level, Parser, Position, Type, Value, diagnostic_format};
use crate::data::Deps;

impl Parser {
    /// May a bare vector literal take its ELEMENT type from this expected type — `(T-Chk-Vec)`
    /// (`@FR-T-Chk-Vec`): `[e₁ … eₙ] ⇐ vector<τ>` checks each `eᵢ ⇐ τ`, so a `vector<u8>`
    /// parameter builds a 1-byte-stride literal (#432), a `vector<float>` one converts `[1, 2]`
    /// member by member (`@FR-C-Num`), and a `vector<E>` one resolves `[North, South]` against
    /// `E`.  A typed local already did all three through its own `var_tp`; an argument, a
    /// function or lambda tail and a default reach the literal only through this channel, and
    /// it admitted narrow integers alone — so `f([1, 2])` into a `vector<float>` was refused
    /// while `v: vector<float> = [1, 2]` compiled.
    ///
    /// A NULLABLE element at any level (`vector<text?>`, `vector<P?>`,
    /// `vector<vector<integer>?>`) seeds too: `@FR-N-Decl` — a declared slot is a commitment,
    /// and an inferred literal stays dense, so the declared `?` is the one fact the literal
    /// cannot infer.  Built dense and converted after, it cannot be: a `P?` element is stored as
    /// `__nullable<P>` (`Data::is_nullable_wrapper`), a different layout, so `f(["a", null])`
    /// was refused where the same literal in a declared local is accepted.
    ///
    /// The one element type that must NOT seed is one still naming a TYPE VARIABLE (a generic
    /// `vector<T>` parameter): the literal cannot be built at an abstract element type, and
    /// seeding it wrongly fails `min_of([3, 1, 2])`.  An unresolved placeholder does not seed
    /// either — it is the parser's, not the author's.
    ///
    /// Read through `base()`, as [`crate::data::is_collection`] and `is_keyed` are: a
    /// `vector<τ>?` holds exactly what a `vector<τ>` holds (`@FR-L-Null`), so its literal is
    /// built the same way.  Matched bare, a `[]` handed to a `vector<τ>?` parameter had no
    /// element type and stayed the value-less placeholder: the frame lost its slot.
    pub(crate) fn seeds_vector_hint(&self, expected: &Type) -> bool {
        match expected.base() {
            // The element of this template's own `vector<T?>`: what a literal's items infer
            // (`T`) would lose the `?` the author declared.
            Type::Vector(elem, _) if self.names_own_nullable_element(elem) => true,
            Type::Vector(elem, _) => {
                !elem.is_unknown()
                    && !elem.any_node(&mut |t| t.is_unknown())
                    && !self.data.mentions_type_var(elem)
            }
            _ => false,
        }
    }

    /// Is `elem` the element of this template's own `vector<T?>`, or a vector of such vectors?  Or
    /// a tuple with such a member (`vector<(T?, integer)>`), all its type variables the template's.
    fn names_own_nullable_element(&self, elem: &Type) -> bool {
        match elem.base() {
            Type::Tuple(members) => {
                let own = |m: &Type| match m.base() {
                    Type::Reference(tv, _) => self.is_header_type_var(*tv),
                    _ => false,
                };
                members
                    .iter()
                    .all(|m| own(m) || !self.data.mentions_type_var(m))
                    && members
                        .iter()
                        .any(|m| own(m) && matches!(m, Type::Optional(_)))
            }
            Type::Vector(inner, _) => self.names_own_nullable_element(inner),
            Type::Reference(holder, _) => self
                .data
                .element_holder_var(*holder)
                .is_some_and(|tv| self.is_header_type_var(tv)),
            _ => false,
        }
    }

    /// loft#703 — may a bare `[…]` argument take its CONTAINER from this parameter type?
    ///
    /// `seeds_vector_hint` above answers the narrower question — may the parameter give
    /// the literal's ELEMENTS their type.  A keyed parameter is a
    /// different question with no trade-off in it: `[K { … }]` infers `vector<K>`, which
    /// is not a `hash<K[k]>` at any width, so the parameter type is the only thing that
    /// can say what to build and passing one was simply impossible without it.
    pub(crate) fn seeds_collection_hint(&self, expected: &Type) -> bool {
        self.seeds_vector_hint(expected) || crate::parser::vectors::is_keyed(expected)
    }

    /// The definition a FREE call's arguments parse under: the free function `n_<name>` of
    /// the source the call names (`source`, `u16::MAX` for a bare call), or — for the free
    /// spelling of a method (`m(x, …)`, `@FR-F-Recv`) — the one method of that name at the
    /// first argument's type, the candidate the dot spelling parses under (`Disp-Hint`).
    /// `u32::MAX` when neither names one definition.
    pub(crate) fn free_call_hint(&self, source: u16, name: &str, types: &[Type]) -> u32 {
        let free = self.data.source_nr(source, &format!("n_{name}"));
        if free != u32::MAX {
            return free;
        }
        let Some(receiver) = types.first().filter(|t| !t.is_unknown()) else {
            return u32::MAX;
        };
        if self.data.receiver_shared_in_set(name, receiver) {
            return u32::MAX;
        }
        match self.data.candidates(u16::MAX, name, receiver).as_slice() {
            [one] if self.data.def(*one).name().starts_with("t_") => *one,
            _ => u32::MAX,
        }
    }

    /// The `fn(…)` hint a vector special form gives its callback argument — `map`'s
    /// `fn(T) -> U` with `U` left to the lambda (loft#945), `filter`/`any`/`all`/`count_if`'s
    /// `fn(T) -> boolean`, `reduce`'s `fn(U, T) -> U` with the accumulator the INIT's type
    /// (loft#1074) — and, the part no declared signature can say, the element parameter
    /// `const` exactly when the collection is a const place (loft#1540: an element of a const
    /// collection is read-only).  `None` for any other argument or name.
    ///
    /// One home for both spellings: the bare call asks it where no program definition
    /// steers the argument, and a method call asks it where the method is a `#builtin`
    /// declaration — whose lowering, and so whose argument hints, are the special form's.
    pub(crate) fn special_form_callback_hint(
        &self,
        name: &str,
        arg_idx: usize,
        types: &[Type],
        receiver: &Value,
    ) -> Option<Type> {
        // `map`, `filter` and `reduce` take every source their rule's loop walks
        // (`combinator_source_elem`, loft#2658); the other callbacks here still take a vector.
        let src = types.first()?.peel_link().base();
        let elem = if let Some(item) = self.collected_item(receiver) {
            item
        } else if let Type::Vector(boxed, _) = src {
            self.element_value_type(boxed)
        } else if matches!(name, "map" | "filter" | "reduce") {
            // A text is refused by the call (`refuse_combinator_source`); its lambda is still
            // typed with the character a `for` would bind, so the refusal is the one message
            // and not *"Cannot infer type for lambda parameter"* ahead of it.
            match self.combinator_source_elem(src) {
                Some(elem) => elem,
                None if matches!(src, Type::Text(_)) => Type::Character,
                None => return None,
            }
        } else {
            return None;
        };
        let elem_const = self.const_view_place(receiver, true).is_some();
        let elem_at =
            |i: usize| crate::data::ConstParams::from_flags((0..=i).map(|k| k == i && elem_const));
        match (name, arg_idx) {
            ("map", 1) => Some(Type::Function(
                vec![elem],
                Box::new(Type::Unknown(0)),
                Deps::none(),
                elem_at(0),
            )),
            ("filter" | "any" | "all" | "count_if", 1) => Some(Type::Function(
                vec![elem],
                Box::new(Type::Boolean),
                Deps::none(),
                elem_at(0),
            )),
            ("reduce", 2) => {
                // The init's VALUE type: a struct literal arrives `Rewritten`, the spelling of
                // an inline constructor, and a callback parameter typed that way took no return
                // buffer where the call reaches the declaration's body.  When the init is not
                // typed yet (pass 1 forward field/call, or `[]`), leave the accumulator `Unknown`
                // rather than guessing `elem` and locking a pass-1 local to the element type.
                let acc = types
                    .get(1)
                    .filter(|t| !t.is_unknown())
                    .map_or(Type::Unknown(0), |t| t.unrewritten().without_deps());
                let acc = self.fold_by_answers(arg_idx, acc);
                Some(Type::Function(
                    vec![acc.clone(), elem],
                    Box::new(acc),
                    Deps::none(),
                    elem_at(1),
                ))
            }
            _ => None,
        }
    }

    // <call> ::= [ <expression> { ',' <expression> } ] ')'
    /// Parse a method call's `(arg, …)` and emit it, the definition FIXED by the caller (a
    /// bound's stub, an enum variant's method).  See [`Self::parse_method_selecting`].
    pub(crate) fn parse_method(&mut self, val: &mut Value, md_nr: u32, on: Type) -> Type {
        self.parse_method_selecting(val, md_nr, on, &MethodSelect::Fixed(md_nr))
    }

    /// Which definition a method call reaches, decided once the argument types exist:
    /// `Fixed` where the caller already knows it; `ByName` for `x.m(…)` on a concrete
    /// receiver — [`crate::data::Data::select_method`] over `dispatch` (the receiver's type
    /// with its nullability) and the argument types, or `fallback`, the attribute slot's
    /// routine, when that names no `t_` method (a free `n_<name>` and the operator map are
    /// not candidates on a receiver that carries the method).
    fn select_method_def(&mut self, select: &MethodSelect, types: &[Type]) -> u32 {
        match select {
            MethodSelect::Fixed(d_nr) => *d_nr,
            MethodSelect::ByName {
                name,
                dispatch,
                fallback,
            } => {
                // Selection over the name's overload set first (`parser::dispatch`,
                // @PLN162), with the receiver's `dispatch` type standing in for `types[0]`.
                // `Disp-Ambiguous` is reported here: the bare spelling refuses it, and the
                // method spelling used to take the slot's routine in silence.  The call still
                // binds to the slot so nothing cascades; the diagnostic refuses the program.
                // None applicable is NOT reported here: the slot's routine then refuses the
                // argument itself, naming the parameter, as it always did.
                let mut with_receiver: Vec<Type> = Vec::with_capacity(types.len().max(1));
                with_receiver.push(dispatch.clone());
                with_receiver.extend_from_slice(types.get(1..).unwrap_or(&[]));
                let routed = self.data.routed_types(&with_receiver);
                // A library type's set lives in its own source (`Data::receiver_overload_source`).
                let set_source = self.data.receiver_overload_source(name, dispatch);
                match self.select_overload(set_source, name, &routed) {
                    crate::parser::dispatch::Selection::One(d) => {
                        return self
                            .dynamic_dispatcher(set_source, name, &routed, Some(d))
                            .unwrap_or(d);
                    }
                    sel @ crate::parser::dispatch::Selection::Ambiguous(_) => {
                        if !self.first_pass {
                            self.report_selection(name, &routed, &sel, None);
                        }
                        if *fallback == u32::MAX {
                            self.reported_dynamic_refusal = true;
                        }
                        return *fallback;
                    }
                    // `Disp-Exhaustive`, as the bare spelling asks it (`Parser::call`): no
                    // definition takes the static types, but the set may cover every variant
                    // tuple of the enum-held positions, and then its dispatcher IS the call.
                    // Skipped here, `a.hits(b)` over a covering set fell to the slot's one
                    // routine and was refused on argument 2 while `hits(a, b)` dispatched —
                    // @FR-F-Recv's two spellings resolving apart (loft#1780).  A tuple the set
                    // does not cover is reported by the dispatcher itself, and its flag is left
                    // for `parse_method_selecting`, which ends the call there as the bare
                    // spelling does rather than refusing the slot's routine on top of it.
                    sel @ crate::parser::dispatch::Selection::NoneApplicable => {
                        let held = self.data.held_types(&with_receiver);
                        if let Some(dd) = self.dynamic_dispatcher(set_source, name, &held, None) {
                            return dd;
                        }
                        // The slot holds the SET itself (a `self` set that dispatches past its
                        // receiver, with no enum-level definition): there is no routine to
                        // fall back to, and the answer is the bare spelling's refusal.
                        // Nor is there one when several members take this receiver: the
                        // slot's routine is only the FIRST of them (`@FR-Disp-Exhaustive`).
                        if !self.reported_dynamic_refusal
                            && (*fallback == u32::MAX
                                || !self.placed_as(*fallback)
                                || self.data.def(*fallback).def_type == DefType::Dynamic
                                || self.data.receiver_shared_in_set(name, dispatch))
                        {
                            if !self.first_pass {
                                self.report_selection(name, &routed, &sel, None);
                            }
                            self.reported_dynamic_refusal = true;
                        }
                        return *fallback;
                    }
                    crate::parser::dispatch::Selection::NotDecidable => {}
                }
                let found = self.data.select_method(u16::MAX, name, dispatch, types);
                if found != u32::MAX && self.data.def(found).name.starts_with("t_") {
                    return found;
                }
                *fallback
            }
        }
    }

    /// loft#1539 — a method call that selected a generic METHOD template (`fn head<T>(self:
    /// vector<T>)`, stored as `t_6vector_head`).  A template is not callable, so the
    /// call names its monomorph, exactly as a bare call to a free generic does in
    /// `parse_call`: the first pass predicts the return type so a receiving binding is typed
    /// (`Ok`), the second instantiates.  `Err` carries the definition to call — the monomorph,
    /// or the selection unchanged when it is not a template or cannot be instantiated, which
    /// `call_nr` then reports as before.
    ///
    /// Inside another template too (`@FR-G-Mono`, loft#2957): the instance is then the one at the
    /// CALLER's variable, whose bounds `(G-Check)` judges there.  Naming the template itself
    /// matched its own variable against the caller's, and only two headers spelled alike agreed.
    fn generic_method_call(
        &mut self,
        val: &mut Value,
        md_nr: u32,
        list: &[Value],
        types: &[Type],
    ) -> Result<Type, u32> {
        if md_nr == u32::MAX || self.data.def_type(md_nr) != DefType::Generic {
            return Err(md_nr);
        }
        let name = Self::method_spelling(self.data.def(md_nr).name());
        if self.first_pass {
            // `@FR-G-Default` — even when the template's return type names a forward-referenced
            // declaration (`predicted.is_unknown()`), keep that stub type on pass 1 rather than
            // falling through to `call_nr(DefType::Generic)` ("Unknown definition …").
            let predicted = self.predict_template_return(md_nr, &name, types);
            return Ok(self.wrap_predicted_place_call(val, md_nr, list, types, predicted));
        }
        let inst = self.instantiate_template(md_nr, &name, types);
        Err(if inst == u32::MAX { md_nr } else { inst })
    }

    /// @PLN165 arc E — a method call that selected a `#builtin` declaration (`v.reverse()`
    /// reaching the stdlib's `reverse<T>(self: vector<T>)`) is the call its bare spelling is:
    /// `reverse(v)`, lowered by the compiler's special form of the name, on both passes.  The
    /// declaration gives the method spelling, its place in the name's set and its signature;
    /// the lowering stays the one the bare call has always had, so the two spellings cannot
    /// emit differently.  `None` for any other selection.
    fn builtin_method_call(
        &mut self,
        val: &mut Value,
        selected: u32,
        list: &[Value],
        types: &[Type],
        named_args: &[(String, Value, Type)],
        arg_pos: &[Position],
    ) -> Option<Type> {
        if selected == u32::MAX || !self.data.def(selected).builtin() {
            return None;
        }
        let name = Self::method_spelling(self.data.def(selected).name());
        let at = arg_pos
            .first()
            .copied()
            .unwrap_or_else(|| *self.lexer.peek_pos());
        Some(self.dispatch_call(
            val,
            u16::MAX,
            &name,
            list,
            types,
            named_args,
            &at,
            arg_pos,
            &at,
        ))
    }

    /// `@FR-I-Map`, `@FR-I-Filter` (@C212) — `x.map(f)` and `x.filter(f)` over a CURSOR reach
    /// the standard library's generators as any method does, without the lowering's dispatch
    /// that notes a callback over a collection.  The callback is noted here, so a combinator
    /// never changes its source whichever spelling hands the callback over
    /// (`report_chain_callback_writes`).
    fn note_cursor_chain_callback(
        &mut self,
        selected: u32,
        list: &[Value],
        types: &[Type],
        arg_pos: &[Position],
    ) {
        if self.first_pass
            || selected == u32::MAX
            || list.len() != 2
            || types.len() != 2
            || !matches!(types[1].peel_link().base(), Type::Function(..))
            || !self.data.def(selected).is_stdlib()
        {
            return;
        }
        let taker = match self.data.def(selected).name() {
            "t_8iterator_map" => "map",
            "t_8iterator_filter" => "filter",
            _ => return,
        };
        let at = arg_pos.get(1).copied().unwrap_or(*self.lexer.pos());
        self.chain_callbacks.push((at, taker, list[1].clone()));
    }

    /// The method a `t_<LEN><type>_<method>` key names — the spelling a call wrote.  A key of
    /// any other shape is answered whole.
    pub(crate) fn method_spelling(key: &str) -> String {
        if let Some((_, _, m)) = crate::data::Data::parse_iface_default_fn(key) {
            return m.to_string();
        }
        crate::data::Data::split_key(key)
            .filter(|k| k.kind == crate::data::KeyKind::Method)
            .map_or_else(|| key.to_string(), |k| k.rest.to_string())
    }

    /// Parse a method call's `(arg, …)` and emit it.  `hint_nr` steers how the arguments
    /// PARSE — `Disp-Hint` (@PLN162): the one candidate the name has at this receiver, or the
    /// attribute slot's routine — an expected collection or interpolation type, a named
    /// argument's parameter.  `select` names the definition the call REACHES, asked once the
    /// argument types exist ([`Self::select_method_def`]).
    pub(crate) fn parse_method_selecting(
        &mut self,
        val: &mut Value,
        hint_nr: u32,
        on: Type,
        select: &MethodSelect,
    ) -> Type {
        // @PLN187 — a method's receiver and arguments are checked like a free call's: the
        // receiver's fact (`method_receiver`, from `parse_part`) and each argument's, against
        // the definition the call selects.
        let name = std::mem::take(&mut self.postfix_member);
        let receiver = std::mem::take(&mut self.method_receiver);
        let outer = std::mem::replace(&mut self.method_facts, (vec![receiver], Vec::new()));
        // loft#2409 — the arguments are read with expectations of their own; the caller's
        // (an `if` arm's, a return's) is what it was once the call is read.
        let ambient = self.expected.clone();
        let sorted = matches!(name.as_str(), "sort" | "sort_by").then(|| on.clone());
        let tp = self.parse_method_selecting_inner(val, hint_nr, on, select, &name);
        self.expected = ambient;
        let (positional, named) = std::mem::replace(&mut self.method_facts, outer);
        if self.abstract_on() {
            self.recall_vector_builtin(&name, positional.first());
            self.check_call_arguments(&name, val, &positional, &named);
            self.method_checked = true;
        }
        if let Some(list) = sorted {
            self.refile_after_sort(val, &list);
        }
        self.width32_call_result(val, tp)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the empty and the filled argument list share one selection tail"
    )]
    fn parse_method_selecting_inner(
        &mut self,
        val: &mut Value,
        hint_nr: u32,
        on: Type,
        select: &MethodSelect,
        method: &str,
    ) -> Type {
        let mut list = vec![val.clone()];
        let mut types = vec![on];
        // arg_pos aligns with `list` by index; slot 0 is the receiver (its
        // position is the method-name token, the best available caret).
        let mut arg_pos: Vec<Position> = vec![*self.lexer.peek_pos()];
        // @F17 — named arguments reach the METHOD spelling too.  `parse_call` and
        // this loop are the language's two argument lists, and only the free one
        // collected `name: value`, so `show(c, loud: true)` compiled while
        // `c.show(loud: true)` was a parse error — the same function, the same
        // argument, the same default.  The gap was only ever this parse loop:
        // `call_with_named` already takes `is_method` and resolves names against the
        // callee's own attributes, so both spellings now emit the same call.
        // It is the dot spelling that needs this most, because `advice[trailing-
        // boolean-parameters]` sends a method's author here ("give them defaults so
        // callers pass only what they change") and only a named argument can change
        // one that is not a prefix.
        let mut named_args: Vec<(String, Value, Type)> = Vec::new();
        let mut in_named = false;
        if self.lexer.has_token(")") {
            let selected = self.select_method_def(select, &types);
            self.refuse_unpublished_method(selected, false);
            if std::mem::take(&mut self.reported_dynamic_refusal) {
                return if self.first_pass {
                    Type::Unknown(0)
                } else {
                    Type::Never
                };
            }
            if let Some(tp) =
                self.builtin_method_call(val, selected, &list, &types, &named_args, &arg_pos)
            {
                return tp;
            }
            let md_nr = match self.generic_method_call(val, selected, &list, &types) {
                Ok(predicted) => return predicted,
                Err(md_nr) => md_nr,
            };
            return self.call_nr(val, md_nr, &list, &types, true, &arg_pos, None);
        }
        let mut reduce_fwd_init: Option<String> = None;
        let given_at = Self::call_at(&arg_pos[0]);
        loop {
            self.variant_answers.at = Some(given_at);
            if let Some(arg_name) = self.lexer.peek_named_arg() {
                in_named = true;
                self.lexer.has_identifier(); // consume name
                self.lexer.has_token(":"); // consume :
                // #432 seeding, keyed by NAME rather than by position — a named
                // vector-literal or format-string argument builds at its own
                // parameter's type, not at the one this slot would have held.
                self.expected = Type::Unknown(0);
                let hint_nr = match select {
                    MethodSelect::ByName { name, dispatch, .. } => {
                        let source = self.data.receiver_overload_source(name, dispatch);
                        self.named_hint(source, name, types.len(), &named_args, &arg_name)
                            .unwrap_or(hint_nr)
                    }
                    MethodSelect::Fixed(_) => hint_nr,
                };
                if hint_nr != u32::MAX {
                    let a = self.data.attr(hint_nr, &arg_name);
                    if a != usize::MAX {
                        let expected = self.callee_param_hint(hint_nr, a, &types);
                        if let Some(h) = self.argument_hint(expected) {
                            self.expected = h;
                        }
                    }
                }
                let mut p = Value::Null;
                let opens = self.argument_opens();
                let t = self.expression(&mut p);
                self.note_given(given_at, usize::MAX, &arg_name, opens, &t);
                self.expected = Type::Unknown(0);
                let fact = std::mem::take(&mut self.operand_fact);
                self.method_facts.1.push((arg_name.clone(), fact));
                named_args.push((arg_name, p, t));
                // accept a trailing comma on the last named arg.
                if !self.lexer.has_token(",") || self.lexer.peek_token(")") {
                    break;
                }
                continue;
            }
            if in_named && !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Positional argument after named argument"
                );
            }
            // #432 — `list[0]` is the receiver (attribute 0), so `list.len()` is the
            // attribute index of the explicit argument about to be parsed.  Seed a
            // bare vector-literal argument's element width from that parameter type,
            // matching the free-function path in `parse_call`.
            // Same rule as the free-function path: the channel is this argument's,
            // so a nested call does not inherit the enclosing one's expectation.
            self.expected = Type::Unknown(0);
            if hint_nr != u32::MAX && list.len() < self.data.attributes(hint_nr) {
                let expected = self.callee_param_hint(hint_nr, list.len(), &types);
                // @PLN124 — a format-string argument to a METHOD builds the
                // parameter's type too (`db.run("… {id} …")`), which is the shape a
                // library API actually presents.  A `fn(…)` parameter types a short
                // lambda, as it does for the free spelling of the same call.
                if let Some(h) = self.argument_hint(expected) {
                    self.expected = h;
                }
            }
            // @PLN165 arc E — a `#builtin` method's lowering is its special form, and so are
            // its callback's hints: the element parameter is `const` when the receiver is a
            // const collection (loft#1540), which no declared signature can say.  The bare
            // spelling asks the same helper, so `v.filter(f)` and `filter(v, f)` type the
            // lambda alike.
            if hint_nr != u32::MAX
                && self.data.def(hint_nr).builtin()
                && let Some(receiver) = list.first()
                && let Some(h) = self.special_form_callback_hint(
                    &Self::method_spelling(self.data.def(hint_nr).name()),
                    list.len(),
                    &types,
                    receiver,
                )
            {
                self.expected = h;
            }
            let mut p = Value::Null;
            self.state_trace("arg");
            arg_pos.push(*self.lexer.peek_pos());
            let before = self.method_facts.0.clone();
            self.prepare_lambda_argument(method, list.len(), &before); // @PLN187
            // `@FR-Disp-Hint` — as the bare spelling does (`parse_call`).
            self.unhinted_set = match select {
                MethodSelect::ByName { name, dispatch, .. }
                    if !self.first_pass && hint_nr == u32::MAX =>
                {
                    self.unhinted_set_names(name, Some(dispatch))
                }
                _ => None,
            };
            let is_reduce_method = match select {
                MethodSelect::ByName { name, .. } => name == "reduce",
                MethodSelect::Fixed(d) => {
                    *d != u32::MAX && Self::method_spelling(self.data.def(*d).name()) == "reduce"
                }
            };
            let prev_fwd_init = std::mem::replace(
                &mut self.pending_reduce_fwd_init,
                if self.first_pass && is_reduce_method && list.len() == 2 {
                    reduce_fwd_init.take()
                } else {
                    None
                },
            );
            let opens = self.argument_opens();
            let t = self.expression(&mut p);
            self.note_given(given_at, list.len(), "", opens, &t);
            self.pending_reduce_fwd_init = prev_fwd_init;
            if self.first_pass && is_reduce_method && list.len() == 1 && t.is_unknown() {
                reduce_fwd_init = self.last_forward_call.take();
            }
            self.unhinted_set = None;
            self.expected = Type::Unknown(0);
            let fact = std::mem::take(&mut self.operand_fact);
            self.method_facts.0.push(fact);
            types.push(t);
            list.push(p);
            if !self.lexer.has_token(",") {
                break;
            }
        }
        self.lexer.token(")");
        // @PLN187 — what the arguments called is not this call (a special form records none)
        self.last_called = u32::MAX;
        // The untyped lambda refused above is the whole answer (`@FR-Disp-Hint`).
        if std::mem::take(&mut self.unhinted_set_refused) {
            return Type::Never;
        }
        // The names first, as the bare spelling does (`Parser::call`).
        if let MethodSelect::ByName { name, dispatch, .. } = select
            && !named_args.is_empty()
        {
            use crate::parser::named_arguments::Named;
            let set_source = self.data.receiver_overload_source(name, dispatch);
            let mut given = types.clone();
            given[0] = dispatch.clone();
            match self.place_named(set_source, name, false, (&list, &given), &named_args, None) {
                Named::Apart => {}
                Named::Refused if self.first_pass => return Type::Unknown(0),
                Named::Refused => return Type::Never,
                Named::Placed(placed) => {
                    let receiver = types[0].clone();
                    list = placed.list;
                    types = placed.types;
                    types[0] = receiver;
                    named_args.clear();
                    arg_pos.clear();
                    self.placed_names = placed.names;
                }
            }
        }
        let selected = self.select_method_def(select, &types);
        self.placed_names.clear();
        self.refuse_unpublished_method(selected, false);
        // `Disp-Exhaustive` refused the call inside the selection (loft#1780): the refusal is
        // the whole answer, as `Parser::call` makes it for the bare spelling.
        if std::mem::take(&mut self.reported_dynamic_refusal) {
            return if self.first_pass {
                Type::Unknown(0)
            } else {
                Type::Never
            };
        }
        if let Some(tp) =
            self.builtin_method_call(val, selected, &list, &types, &named_args, &arg_pos)
        {
            return tp;
        }
        self.note_cursor_chain_callback(selected, &list, &types, &arg_pos);
        let md_nr = match self.generic_method_call(val, selected, &list, &types) {
            Ok(predicted) => return predicted,
            Err(md_nr) => md_nr,
        };
        if md_nr == u32::MAX {
            // No callee to resolve names against — `call_with_named` would index a
            // definition that is not there.  Hand it on unchanged; the missing method
            // is what gets reported.
            return self.call_nr(val, md_nr, &list, &types, true, &arg_pos, None);
        }
        self.call_with_named(val, md_nr, &list, &types, &named_args, true, &arg_pos, None)
    }
}
