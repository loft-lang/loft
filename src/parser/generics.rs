// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! Generic templates and their instances (`@FR-G-Mono`): the type variables a header
//! declares, predicting a template's return for a call, and instantiating a template — or a
//! lambda written inside one — for concrete argument types, body and variable table included.

use super::{
    Argument, Data, DefType, Deps, Function, Level, OutputState, Parser, Type, Value, collections,
    diagnostic_format, v_set,
};

impl Parser {
    /// The refusal for a type variable named outside the definition whose header declares
    /// it (`D-Scope`, @FR-G-Gen-Scope) — one wording for every site that finds one.
    pub(crate) fn type_var_out_of_scope(spelled: &str) -> String {
        format!(
            "`{spelled}` is not a type here — a type variable is a type only inside the \
             definition whose header declares it; declare it on this one \
             (`fn f<{spelled}>(x: {spelled})`) or name a type"
        )
    }

    /// Resolve a NAME the source wrote, giving the enclosing generic header first refusal.
    ///
    /// `@FR-G-Gen` — a header `fn f<T: I>` *introduces* `T`, so inside
    /// it the spelling names that header's variable and not whatever the flat namespace holds
    /// under the same letter.  Two headers may both write `T` while binding different
    /// placeholders, and the second's is minted under a name no source can spell, so this is
    /// the only route back to it.
    ///
    /// One home, because a spelling that resolves one way in a type position and another in a
    /// value position is two variables wearing one name.
    pub(crate) fn def_nr_in_scope(&self, name: &str) -> u32 {
        if let Some((_, holder)) = self.cur_type_vars.iter().find(|(n, _)| n == name) {
            return *holder;
        }
        self.data.def_nr(name)
    }

    /// Is `d_nr` one of the variables the enclosing generic header declares?
    pub(crate) fn is_header_type_var(&self, d_nr: u32) -> bool {
        self.cur_type_vars.iter().any(|(_, h)| *h == d_nr)
    }

    /// [`Data::element_bindings`] at the current reading position.
    pub(super) fn element_bindings(&mut self, bindings: &[(u32, Type)]) -> Vec<(u32, Type)> {
        self.data.element_bindings(&mut self.lexer, bindings)
    }

    /// The tagged definition an element of `vector<τ?>` is stored as, for `τ` a record that has
    /// one (`@FR-L-Null-Tag`); `None` where the element's own bytes hold its null.
    pub(super) fn tagged_element(&mut self, elem: &Type) -> Option<u32> {
        match self.e2_nullable_elem(elem.base().clone()) {
            Type::Enum(syn, true, _)
                if self.data.is_nullable_wrapper(&Type::Enum(
                    syn,
                    true,
                    crate::data::Deps::none(),
                )) =>
            {
                Some(syn)
            }
            _ => None,
        }
    }

    /// The type a value read out of an element of type `elem` has: `T?` for the element of a
    /// template's `vector<T?>`, `elem` itself for every other.
    pub(crate) fn element_type(&self, elem: Type) -> Type {
        if let Type::Reference(holder, deps) = elem.base()
            && let Some(tv) = self.data.element_holder_var(*holder)
        {
            return Type::optional(Type::Reference(tv, deps.clone()));
        }
        elem
    }

    /// The element a written `vector<S?>` stores a record value of type `tp` = `S?` (or `&S?`,
    /// `@FR-B-Ref-Uniform`) in, where that is a form of its own (`@FR-L-Null-Tag`); `None` for
    /// every other value.
    pub(crate) fn nullable_record_element(&mut self, tp: &Type) -> Option<Type> {
        if !tp.link_nullable() {
            return None;
        }
        let Type::Reference(d, deps) = tp.peel_link() else {
            return None;
        };
        if deps.is_pointer_marker() || self.data.is_tuple_def(*d) {
            return None;
        }
        let stored = self.e2_nullable_elem(tp.peel_link().without_deps());
        (self.element_value_type(&stored) != stored).then_some(stored)
    }

    /// The element a literal is built for where `expected` is the `vector<T?>` of a template being
    /// called ([`Parser::open_literal`]): its items say what `T` is, the parameter that each of
    /// them may be absent.  `None` for every other type.
    pub(crate) fn open_literal_element(&self, expected: &Type) -> Option<Type> {
        let Type::Vector(elem, _) = expected.base() else {
            return None;
        };
        let holds = match elem.base() {
            Type::Reference(holder, _) => self.data.element_holder_var(*holder).is_some(),
            _ => self.open_literal_element(elem).is_some(),
        };
        (holds && !self.seeds_vector_hint(expected)).then(|| (**elem).clone())
    }

    /// The type an item typed `item` gives the element `open` of such a literal: the element a
    /// written `vector<τ?>` has where `open` is the template's `T?`, else `item` itself.
    pub(crate) fn open_literal_item(&mut self, open: Option<&Type>, item: &Type) -> Type {
        if !open.is_some_and(|o| matches!(o.base(), Type::Reference(..))) || item.is_unknown() {
            return item.clone();
        }
        // A variant's literal is a value of its enum.
        let value = match item.base() {
            Type::Reference(v, _) if self.data.def(*v).def_type == DefType::EnumValue => {
                Type::Enum(self.data.def(*v).parent, true, Deps::none())
            }
            other => other.without_deps(),
        };
        self.data.element_binding(&mut self.lexer, value)
    }

    /// The type of the VALUE an element of type `elem` holds: `S?` for one stored tagged
    /// (`@FR-L-Null-Tag`), `T?` for a template's (`Self::element_type`), else `elem` itself.
    pub(crate) fn element_value_type(&self, elem: &Type) -> Type {
        if let Type::Enum(syn, true, _) = elem.base()
            && let Some(payload) = self.data.nullable_payload_struct(*syn)
        {
            return Type::optional(Type::Reference(payload, crate::data::Deps::none()));
        }
        self.element_type(elem.clone())
    }

    /// The value an element of `vector<T?>` reads as inside a template, and its type `T?`:
    /// `slot` reads the stored element, whose form each instance knows.
    pub(crate) fn element_value(&self, slot: Value, elem: &Type) -> Option<(Value, Type)> {
        let tp = self.element_type(elem.clone());
        (tp != *elem).then(|| {
            (
                crate::data::v_block(vec![slot], tp.clone(), Self::TV_ELEM_READ),
                tp,
            )
        })
    }

    /// The type `T?` of the element `place` reads out of a template's `vector<T?>`
    /// ([`Self::element_value`]); `None` for every other place.
    pub(crate) fn element_place(place: &Value) -> Option<&Type> {
        match place.unspan() {
            Value::Block(bl) if bl.name == Self::TV_ELEM_READ => Some(&bl.result),
            _ => None,
        }
    }

    /// Check if a type is a generic type variable (a dummy struct used as T).
    /// Returns the type variable name if it is, None otherwise.
    pub(crate) fn generic_type_name(&self, tp: &Type) -> Option<&str> {
        if let Type::Reference(d, _) = tp {
            let d = *d as usize;
            if d < self.data.definitions.len()
                && self.data.definitions[d].def_type == DefType::Struct
                // A placeholder is told by having no fields — or by being one of this generic's
                // header variables, which a REFUSED `fn m<T>(self: T)` (loft#1539) leaves with a
                // method hung on it: the placeholder is shared by every `T`, so a later `x.size()`
                // on another generic's `T` read "Unknown field T#4.size", the key and not the name.
                && (self.data.definitions[d].attributes.is_empty()
                    || self.is_header_type_var(d as u32))
                && self.context != u32::MAX
                && self.data.definitions[self.context as usize].def_type == DefType::Generic
            {
                // The placeholder's KEY (`T#2` for a second variable spelled alike) — a caller
                // may look the definition up by it; a message respells it with
                // `Data::type_var_spelling`.
                return Some(&self.data.definitions[d].name);
            }
        }
        None
    }

    /// The user-facing method name behind an interface child's internal one.
    ///
    /// An interface's method stubs are named `__iface_{interface}_{method}` so two
    /// interfaces can declare the same method without colliding (legacy stubs use
    /// `t_4Self_{method}`).  Three places need the name back — satisfaction, stub building,
    /// and companion inference — so it is derived here once.
    ///
    /// Answers `None` for a child that is not a method: an interface's children are its
    /// method stubs AND, since @PLN125 A2b, its associated-type placeholders.  A method
    /// stub is a `Function` and a placeholder a `Struct`, so the two are told apart by
    /// `DefType` rather than by name — a placeholder named `Rows` must never read as a
    /// demand for a `rows()` method.
    pub(crate) fn interface_method_name(data: &Data, child_nr: u32) -> Option<String> {
        if !matches!(data.def_type(child_nr), DefType::Function) {
            return None;
        }
        let name = data.def(child_nr).name();
        let self_prefix = format!("t_{}Self_", "Self".len());
        Some(if let Some(rest) = name.strip_prefix("__iface_") {
            // `__iface_<interface>#<arity>_<method>` — the arity keeps two signatures of one
            // name apart (loft#1275) and sits BEFORE the underscore, on the interface's side,
            // so what comes back here is the method name and nothing else.
            rest.split_once('_')
                .map_or_else(|| rest.to_string(), |(_, m)| m.to_string())
        } else if let Some(rest) = name.strip_prefix(&self_prefix) {
            rest.to_string()
        } else {
            name.to_string()
        })
    }

    /// Check whether the bounds that authorise `holder_nr`'s methods include an interface
    /// declaring `method`.
    ///
    /// The bounds are the HOLDER's, not the enclosing function's. For a generic's type
    /// variable the two are the same list (a bound `<T: A + B>` is recorded on the function
    /// that declares it), which is why this used to read only the function. An interface's
    /// ASSOCIATED type carries its own bounds — `type Rows: Cursor` says which methods a
    /// `Self.Rows` value has, and the enclosing generic's bounds say nothing about it.
    ///
    /// `arity` is the number of arguments the use site passes, INCLUDING the receiver, or
    /// `None` where the caller has no arity to offer (a field, a bare method name). It is not
    /// decoration: `@FR-G-Sat` satisfies a bound only when a function with
    /// the interface's SIGNATURE is visible, and a name alone is not a signature. `Numeric`
    /// declares `op - (self: Self) -> Self` — UNARY negation — and a binary `a - b` in a
    /// `<T: Numeric>` body desugars to the same `OpMin`, so a name-only test said the bound
    /// covered it. The call then bound one operand too many, dropped `b`, and computed `-a`
    /// on both backends with no diagnostic.
    pub(crate) fn has_bound_for_method(
        &self,
        method: &str,
        holder_nr: u32,
        arity: Option<usize>,
    ) -> bool {
        let from_holder = (holder_nr != u32::MAX)
            .then(|| &self.data.definitions[holder_nr as usize].bounds)
            .filter(|b| !b.is_empty());
        let bounds = match from_holder {
            Some(b) => b,
            None if self.context != u32::MAX => {
                &self.data.definitions[self.context as usize].bounds
            }
            None => return false,
        };
        let expanded = self.data.expand_interface_bounds(bounds);
        for iface_nr in expanded {
            for child_nr in self.data.children_of(iface_nr) {
                if Self::interface_method_name(&self.data, child_nr).as_deref() != Some(method) {
                    continue;
                }
                // A name is not a signature: where the caller knows the arity, it must match.
                if arity.is_none_or(|n| self.data.attributes(child_nr) == n) {
                    return true;
                }
            }
        }
        false
    }

    /// Scan all definitions for methods named `name` (encoded as
    /// `t_<LEN><TypeName>_<name>`) and return how to NAME each receiver, in
    /// definition order and de-duplicated, plus whether every one of them was
    /// declared by the stdlib.  Powers the 6c free→method hint in `call`.
    ///
    /// loft#850 — a receiver is named `pkg::Type` unless it is the stdlib's.
    /// The bare name is what the mangled key already spells, and it stops
    /// identifying anything once two packages declare it: a hint reading
    /// "did you mean `x.go(…)` on Thing?" points at a `Thing` the author is
    /// already holding one of. The qualified name says which package's, and
    /// is also what they would have to type to reach it.
    pub(super) fn find_method_receivers(&self, name: &str) -> (Vec<String>, bool) {
        let mut all_stdlib = true;
        let mut receivers: Vec<String> = Vec::new();
        for d_nr in 0..self.data.definitions() {
            if Data::is_bound_stub_name(self.data.def(d_nr).name()) {
                continue;
            }
            let Some(key) = Data::split_key(self.data.def(d_nr).name()) else {
                continue;
            };
            if key.kind != crate::data::KeyKind::Method || key.rest != name {
                continue;
            }
            let type_name = key.spelling;
            if type_name.is_empty() {
                continue;
            }
            // The receiver the definition itself declares outranks the name parsed out
            // of its key — that name is exactly what cannot tell two packages apart.
            let receiver_nr = self
                .data
                .def(d_nr)
                .attributes()
                .first()
                .map_or(u32::MAX, |a| self.data.referent_def_nr(&a.typedef));
            let display = if receiver_nr == u32::MAX {
                type_name.to_string()
            } else if self.data.def(receiver_nr).source == crate::data::STD_SOURCE {
                self.data.def(receiver_nr).name.clone()
            } else {
                all_stdlib = false;
                self.data.qualified_type_name(receiver_nr)
            };
            if !receivers.contains(&display) {
                receivers.push(display);
            }
        }
        (receivers, all_stdlib)
    }

    /// Plan-17 phase 01 (A) — predict the substituted return type of a
    /// generic call WITHOUT instantiating the def.  Used on first pass
    /// so the receiving variable's type is set correctly for downstream
    /// inference (e.g. `t = min_max(7, 3)` followed by `t.0`).  Returns
    /// `Type::Unknown(0)` if no prediction is possible (forward decl,
    /// unresolvable type variable, etc.) — caller falls back to the
    /// existing first-pass-Unknown path.
    ///
    /// #395 — route a monomorph's concrete `Type::Tuple` return through the
    /// synthetic `__tuple<…>` struct, exactly as `parser/definitions.rs`'s
    /// `needs_tuple_rewrite` (~line 897) does for a normally-parsed tuple return.
    /// A generic TEMPLATE deliberately defers that rewrite ("`T` resolves later")
    /// and nothing re-applied it once `T` was concrete — so the copied body returns
    /// a DbRef (the template compiled `T` as a `Reference` dummy) while the declared
    /// return stayed `Tuple`, and the caller read the DbRef inline as garbage
    /// (interp) / mismatched the native tuple ABI.  Both the first-pass
    /// prediction and the second-pass instantiation route through HERE so the
    /// receiving variable's type agrees across passes.  Wide (>8 B) or
    /// lifetime-bearing tuples are rewritten; an 8-byte pure-value tuple and
    /// fn-element tuples keep their existing ABI (mirrors the deferral predicate).
    /// Does `t` mention the type variable `tv_nr` anywhere?  A type variable appears
    /// as a `Reference`/`Enum` to its def; recurses `Vector`/`Optional`/`Tuple`.
    /// Does the current def's return SHAPE depend on its generic type variable
    /// (`-> T`, `-> (T, T)`, `-> vector<T>`)?  False for a non-generic context and
    /// for a generic template whose return is already CONCRETE (`-> (text, text)`).
    ///
    /// @PLN85 generic-tuple-return-fix.md — the pass-STABLE predicate that lets the
    /// return-promotion chokepoint (the `__tuple` sig rewrite + hidden `__retbuf`
    /// param in `definitions.rs`, the body rewrite + `ref_return` in `block_result`)
    /// run for a concrete-return generic template so the monomorph inherits it.
    /// Keying the guards on this (not on `is_generic_template`) collapses the 4
    /// re-assertion sites onto the one existing non-generic flow.  The type variables
    /// are the template's own ([`Self::template_vars`]) — NOT any `DefType::Generic` def
    /// (that is the FUNCTION, not a type parameter).
    pub(super) fn return_shape_depends_on_type_var_of(&self, d: u32, t: &Type) -> bool {
        if d == u32::MAX || self.data.def_type(d) != DefType::Generic {
            return false;
        }
        self.shape_mentions_type_var(t)
    }

    /// Does `t`'s SHAPE mention a type variable — one a later instantiation substitutes?
    /// Asked of the type alone, so it answers the same wherever the type is written: in a
    /// generic's own parameter list the enclosing definition is not yet the context
    /// (`self.context` is set once the parameters are parsed), and a question keyed on the
    /// context read `fn(T) -> (T, integer)` there as concrete (`parse_fn_type`).
    pub(super) fn shape_mentions_type_var(&self, t: &Type) -> bool {
        // The variables are read off the return type itself, not off `d`'s parameters: a
        // lambda written inside a template (`fn keep<T>(x: T) -> fn() -> T { fn() -> T { x } }`)
        // is a template too, but `T` belongs to the enclosing one, and a lambda whose
        // parameters do not mention it has none of its own (@FR-G-Mono).  Read that way, its
        // `-> T` looked concrete, the lambda took a return buffer, and an integer instance
        // kept a `__retbuf` no call through a function value hands it.  An interface's
        // associated type is no variable here, as in [`Self::template_vars`].
        let tvs = self.type_vars_in(t);
        // `Type::contains_def` is the keystone-backed answer to "does this type mention
        // `d_nr`?" — `any_node` over `Type::for_each_child`, so it descends every
        // child-bearing variant and a new one extends ONE match.  The hand-rolled
        // `type_mentions_tv` this replaces knew Vector / Optional / Tuple and answered
        // `_ => false` for the rest, so a type variable inside an `Iterator`, a
        // `Function`, a `RefVar` or a keyed collection read as "no type variable here".
        // `contains_def`'s own doc records being unified from two earlier copies with
        // exactly that drift; this was a third, two hundred lines from a call to it.
        // STRUCTURAL on purpose: this asks about the return's SHAPE, and an open instance
        // (`Box<T>`, @PLN165 D5) is a record whatever `T` becomes — the ABI its concrete twin
        // has (a `__retbuf`), so `type_mentions` would be the wrong question here.
        tvs.iter().any(|tv| t.contains_def(*tv))
    }

    /// The type variables `t` is written over, through an open instance (`Box<T>`) and an
    /// element that may be absent (`vector<T?>`) as well.
    pub(super) fn type_vars_in(&self, t: &Type) -> Vec<u32> {
        let mut tvs = Vec::new();
        self.data.placeholders_in(t, &mut tvs);
        tvs.retain(|tv| {
            let parent = self.data.def(*tv).parent;
            !((parent as usize) < self.data.definitions.len()
                && self.data.def_type(parent) == DefType::Interface)
        });
        tvs
    }

    pub(super) fn return_shape_depends_on_type_var(&self, t: &Type) -> bool {
        self.return_shape_depends_on_type_var_of(self.context, t)
    }

    /// Is the template's declared return the type VARIABLE itself, however it is wrapped?
    ///
    /// `-> T` spells it `Reference(tv)`; `-> T?` spells it `Optional(Reference(tv))`.  One
    /// notion, two spellings — and reading only the first answered "no, this return is a
    /// literal shape" for every `-> T?`, so the instantiation took the branch written for a
    /// signature that does not mention `T` (loft#1451).  Both call sites compute this on the
    /// PRE-substitution template return and must agree, which is why it is one function
    /// rather than the same `matches!` written twice.
    pub(super) fn return_is_the_type_var(tmpl_returned: &Type, tv_nr: u32) -> bool {
        matches!(tmpl_returned.base(), Type::Reference(d, _) if *d == tv_nr)
    }

    /// `@FR-B-RefType-Return` — map a substituted `-> &T` return type to its concrete carrier
    /// (`__tuple<…>` for tuples, `RefVar(T)` for scalars and `text`, `T` for heap records and
    /// collections).
    pub(super) fn apply_place_return_carrier(&mut self, mut tp: Type) -> Type {
        if matches!(tp.base(), Type::Tuple(_)) {
            tp = self.boxed_tuple_return(tp);
        } else if matches!(
            tp.base(),
            Type::Integer(..)
                | Type::Single
                | Type::Float
                | Type::Boolean
                | Type::Character
                | Type::Enum(_, false, _)
                | Type::Text(_)
        ) {
            tp = Type::RefVar(Box::new(tp));
        }
        tp
    }

    /// `@FR-B-RefType-Return` — run `finalize_place_return_body` on a freshly instantiated
    /// generic monomorph `d_nr`.
    fn finalize_monomorph_place_return(&mut self, d_nr: u32) {
        let mut code = std::mem::replace(&mut self.data.bodies[d_nr as usize].code, Value::Null);
        std::mem::swap(
            &mut self.vars,
            &mut self.data.bodies[d_nr as usize].variables,
        );
        let outer_ctx = std::mem::replace(&mut self.context, d_nr);
        let pos = self.data.def(d_nr).position;
        if let Value::Block(bl) = &mut code {
            let expected = self.data.def(d_nr).returned().clone();
            for op in &mut bl.operators {
                self.prepare_place_returns_in_tree(op, &expected);
            }
            let mut tail_tp = bl.result.clone();
            if let Some(last) = bl
                .operators
                .iter_mut()
                .rev()
                .find(|o| !matches!(o.unspan(), Value::Line(_)))
                && !matches!(last.unspan(), Value::Return(_))
                && let Some(tt) = self.prepare_place_return_expr(last, &tail_tp, &expected)
            {
                tail_tp = tt;
                bl.result = tail_tp.clone();
            }
            self.finalize_place_return_body(&mut bl.operators, &tail_tp, &pos);
        }
        std::mem::swap(
            &mut self.vars,
            &mut self.data.bodies[d_nr as usize].variables,
        );
        self.context = outer_ctx;
        self.data.bodies[d_nr as usize].code = code;
    }

    fn prepare_place_returns_in_tree(&mut self, node: &mut Value, expected: &Type) {
        match node {
            Value::Return(inner) => {
                let _ = self.prepare_place_return_expr(inner, &Type::Unknown(0), expected);
            }
            Value::Span(b) => self.prepare_place_returns_in_tree(&mut b.1, expected),
            Value::If(_, t, e) => {
                self.prepare_place_returns_in_tree(t, expected);
                self.prepare_place_returns_in_tree(e, expected);
            }
            Value::Loop(lp) => {
                for op in &mut lp.operators {
                    self.prepare_place_returns_in_tree(op, expected);
                }
            }
            Value::Block(bl) => {
                for op in &mut bl.operators {
                    self.prepare_place_returns_in_tree(op, expected);
                }
            }
            Value::Insert(ops) => {
                for op in ops {
                    self.prepare_place_returns_in_tree(op, expected);
                }
            }
            _ => {}
        }
    }

    /// `@FR-F-Ret` / loft#2190 — a function TYPE whose return a substitution made a
    /// lifetime-bearing tuple names the boxed `__tuple<…>` record, exactly as the declared type
    /// `fn(…) -> (integer, text)` does (`parse_fn_type` boxes it there, and defers a return
    /// shaped by a type variable to here).  Left bare, the instance called its callback with
    /// the stack-tuple ABI, whose text member the callee could only hand up orphaned.
    pub(super) fn box_fn_tuple_return(&mut self, t: Type) -> Type {
        match t {
            // A nullable fn type boxes the function it may hold (`@FR-N-Shape`).
            Type::Optional(inner) => Type::Optional(Box::new(self.box_fn_tuple_return(*inner))),
            Type::Function(args, ret, deps, consts) if matches!(ret.base(), Type::Tuple(_)) => {
                let ret = self.boxed_tuple_return(*ret);
                Type::Function(args, Box::new(ret), deps, consts)
            }
            other => other,
        }
    }

    /// The calls through a boxed callback (`boxed_fn_vars`) that read no stack tuple: one a
    /// statement discards, and one that is instance `d_nr`'s own result.
    fn settle_boxed_callback_calls(&self, code: &mut Value, d_nr: u32) {
        if self.boxed_fn_vars.is_empty() {
            return;
        }
        Self::keep_discarded_callback_calls(code, &self.boxed_fn_vars);
        if let Type::Reference(ret_d, _) = self.data.def(d_nr).returned().base() {
            self.keep_returned_callback_calls(code, *ret_d, true);
        }
    }

    /// A boxed callback's call whose value a STATEMENT discards (`f(c);`) stays the bare call,
    /// as its concrete twin does — the scope pass lifts and frees the record it answers.
    /// Unboxed, the statement left a tuple expression nothing reads, which the C writer does
    /// not carry.  Only a block's statements are asked: its tail is its value.
    fn keep_discarded_callback_calls(code: &mut Value, boxed: &[u16]) {
        if let Value::Block(bl) = code.unspan_mut() {
            let count = bl.operators.len();
            let tail_is_value = !matches!(bl.result.base(), Type::Void);
            for (idx, op) in bl.operators.iter_mut().enumerate() {
                if tail_is_value && idx + 1 == count {
                    continue;
                }
                let bare = match op.unspan() {
                    Value::Drop(inner) => Self::boxed_callback_call(inner, boxed)
                        .map(|call| Value::Drop(Box::new(call))),
                    other => Self::boxed_callback_call(other, boxed),
                };
                if let Some(bare) = bare {
                    *op = bare;
                }
            }
        }
        code.for_each_child_mut(&mut |child| Self::keep_discarded_callback_calls(child, boxed));
    }

    /// A boxed callback's call that IS the instance's result — the body's tail or a `return`'s
    /// value — when the instance returns the same `__tuple<…>` record: it hands up the record
    /// the call answers, as the twin `fn last(f: fn(integer) -> (integer, text)) -> (integer,
    /// text) { f(3) }` does, instead of unboxing it into a stack tuple for the return to box
    /// again.  `tail` says whether `code` stands in result position.
    fn keep_returned_callback_calls(&self, code: &mut Value, ret_d: u32, tail: bool) {
        let returned_call = |me: &Self, x: &Value| -> Option<Value> {
            let call = Self::boxed_callback_call(x, &me.boxed_fn_vars)?;
            let Value::Block(blk) = x.unspan() else {
                return None;
            };
            let Some(Value::Set(tmp, _)) = blk.operators.first() else {
                return None;
            };
            matches!(me.vars.tp(*tmp).base(), Type::Reference(d, _) if *d == ret_d).then_some(call)
        };
        match code {
            Value::Return(inner) => {
                if let Some(call) = returned_call(self, inner) {
                    **inner = call;
                } else {
                    self.keep_returned_callback_calls(inner, ret_d, false);
                }
            }
            Value::Block(bl) if tail => {
                if let Some(last) = bl.operators.last_mut()
                    && let Some(call) = returned_call(self, last)
                {
                    *last = call;
                    // The block yields the record now, as the instance's signature says.
                    bl.result = Type::Reference(ret_d, Deps::none());
                }
                for op in &mut bl.operators {
                    self.keep_returned_callback_calls(op, ret_d, false);
                }
            }
            Value::Span(sp) => self.keep_returned_callback_calls(&mut sp.1, ret_d, tail),
            other => other.for_each_child_mut(&mut |child| {
                self.keep_returned_callback_calls(child, ret_d, false);
            }),
        }
    }

    /// The call inside an unbox of a boxed callback's answer (`tuple_unbox` whose first
    /// statement binds `CallRef(f, …)` with `f` in `boxed`), or `None`.
    fn boxed_callback_call(unbox: &Value, boxed: &[u16]) -> Option<Value> {
        let Value::Block(blk) = unbox.unspan() else {
            return None;
        };
        if blk.name != "tuple_unbox" {
            return None;
        }
        let Some(Value::Set(_, call)) = blk.operators.first() else {
            return None;
        };
        match call.unspan() {
            Value::CallRef(fv, _) if boxed.contains(fv) => Some(call.unspan().clone()),
            _ => None,
        }
    }

    /// The fn-typed variables of an instance whose return the substitution made a
    /// lifetime-bearing tuple, retyped to name the boxed record as the instance's signature
    /// does (`box_fn_tuple_return`); a call through one is unboxed where the template's code
    /// reads the tuple.
    fn box_instance_fn_vars(&mut self, vars: &mut Function) -> Vec<u16> {
        let mut boxed = Vec::new();
        for var in 0..vars.count() {
            let tp = vars.tp(var).clone();
            if matches!(tp.base(), Type::Function(..)) {
                let retyped = self.box_fn_tuple_return(tp.clone());
                if retyped != tp {
                    vars.set_type(var, retyped);
                    boxed.push(var);
                }
            }
        }
        boxed
    }

    pub(super) fn tuple_return_rewrite(&mut self, returned: Type, from_type_var: bool) -> Type {
        // `τ?` is a SECOND SPELLING of the shape this rewrites, and matching only the first
        // is what loft#1451 was.  A `-> T?` instantiated at a tuple arrives as
        // `Optional(Tuple(…))`, which is not a `Type::Tuple`, so it fell through unrewritten:
        // the monomorph declared `(integer, integer)?` — a type the language refuses at every
        // declaration and which has no layout — while its body still handed up the DbRef the
        // template compiled `T` as.  The interpreter read that pointer's bits as member 0
        // (`34359738371` is `(1 << 35) | 3`) and `--native` would not compile the function at
        // all, one shape emitting two different wrong answers.
        //
        // Peel, decide on the tuple, re-wrap.  The nullability rides along and the boxed form
        // `Optional(Reference(__tuple<…>))` is an ordinary nullable record reference — which
        // is exactly the shape the NON-GENERIC `v[i]` spelling produces for the same element
        // type, and that spelling is right on both backends.  Peeling also puts the bare tuple
        // in front of the `wide` size test below, which is the type that test means.
        if let Type::Optional(inner) = returned {
            return Type::optional(self.tuple_return_rewrite(*inner, from_type_var));
        }
        let Type::Tuple(elems) = &returned else {
            return returned;
        };
        // When the template return type IS the bare type variable (`-> T`), the body
        // delivers T as a DbRef (the template compiled T as a `Reference` dummy), so a
        // tuple substitution must wrap it in the synthetic struct — the arm below.
        //
        // A LITERAL tuple in the signature whose SHAPE depends on `T` (`-> (T, integer)`) is
        // the case the declaration DEFERRED to instantiation
        // (`return_shape_depends_on_type_var`), and this is the instantiation — reached from
        // the pass-1 prediction and the pass-2 signature alike, so the two agree.  A
        // pure-value shape (`-> (integer, integer)`) is constructed BY VALUE in the body and
        // keeps the bare tuple ABI, which is what the old unconditional gate protected
        // (p329/p330/p240/plan17); a lifetime-bearing one is boxed exactly as
        // `boxed_tuple_return` boxes a concrete declaration, and
        // `promote_monomorph_tuple_return` rewrites the body's tuple tails to match.  Left
        // bare, the instance handed up a stack tuple whose heap member was the ARGUMENT's own
        // store, on both backends (`@FR-F-Ret`).
        if !from_type_var {
            if !elems.iter().any(crate::data::has_lifetime_concern) {
                return returned;
            }
            // An instance still at a type variable (`mix<integer, T>`, called inside a generic)
            // answers as its template does: whether the shape is boxed turns on what `T` becomes,
            // and the real instance is asked again (`Parser::unbox_record_answers`).
            if elems.iter().any(|e| self.data.mentions_type_var(e)) {
                return returned;
            }
            let elems_clone = elems.clone();
            let synth = self.data.tuple_def(&mut self.lexer, &elems_clone);
            // A member still a forward stub mints no record yet (`Data::tuple_def`): keep the
            // bare tuple, as `boxed_tuple_return` does.  `Reference(u32::MAX)` reached
            // `data.def(u32::MAX)` — an internal compiler error (`@FR-F-Order`, D-call-33).
            if synth == u32::MAX {
                return returned;
            }
            return Type::Reference(synth, crate::data::Deps::none());
        }
        let wide = u32::from(crate::variables::size(
            &returned,
            &crate::data::Context::Argument,
        )) > 8;
        let has_fn = elems.iter().any(|e| matches!(e, Type::Function(..)));
        if elems.iter().any(crate::data::has_lifetime_concern) || (wide && !has_fn) {
            let elems_clone = elems.clone();
            let synth = self.data.tuple_def(&mut self.lexer, &elems_clone);
            if synth == u32::MAX {
                return returned;
            }
            Type::Reference(synth, crate::data::Deps::none())
        } else {
            returned
        }
    }

    /// Reads the generic template's already-populated `returned` field, applies
    /// the type substitution, then routes a concrete tuple return through the
    /// synthetic `__tuple` struct (see [`tuple_return_rewrite`]) so the predicted
    /// type matches what `try_generic_instantiation` later produces (else the
    /// receiving variable would "change type" between passes — #395).  Registers
    /// the synthetic struct on first encounter (idempotent via `tuple_def`);
    /// otherwise side-effect-free and safe to call repeatedly.
    /// `g_nr` is the definition the call names ([`Self::called_def`]), and `name` the spelling
    /// it wrote: a qualified call (`lib::f`) reaches the library's generic whether or not the
    /// caller imported its name (@C98).
    pub(super) fn predict_generic_return_type(
        &mut self,
        g_nr: u32,
        name: &str,
        types: &[Type],
    ) -> Type {
        if g_nr == u32::MAX || self.data.def(g_nr).def_type() != DefType::Generic {
            return Type::Unknown(0);
        }
        self.predict_template_return(g_nr, name, types)
    }

    /// [`Self::predict_generic_return_type`] for the template `g_nr` itself: a free generic
    /// found by its `n_` name, or a METHOD template (`t_6vector_head`) that a method call
    /// selected (loft#1539).  `name` is the spelling the call wrote.
    pub(super) fn predict_template_return(
        &mut self,
        g_nr: u32,
        name: &str,
        types: &[Type],
    ) -> Type {
        if types.is_empty() || (self.first_param_binds(g_nr) && types[0].is_unknown()) {
            return Type::Unknown(0);
        }
        let Some(mut bindings) = Self::bind_template(&self.data, g_nr, types) else {
            return Type::Unknown(0);
        };
        if bindings.iter().any(|(_, b)| b.is_unknown()) {
            return Type::Unknown(0);
        }
        let (assoc, _) = self.infer_associated(g_nr, &bindings);
        let elements = self.element_bindings(&bindings);
        bindings.extend(assoc);
        bindings.extend(elements);
        // `-> Box<T>` predicts the instance the binding names, as the monomorph declares it.
        let open = self.open_instance_bindings(&bindings, g_nr);
        bindings.extend(open);
        let tmpl_returned = self.data.definitions[g_nr as usize].returned.clone();
        let tmpl_ret_ref = self.data.definitions[g_nr as usize].returned_ref;
        let from_tv = bindings
            .iter()
            .any(|(tv, _)| Self::return_is_the_type_var(&tmpl_returned, *tv));
        let sub_ret = Self::substitute_all(tmpl_returned, &bindings);
        let predicted = if tmpl_ret_ref {
            self.apply_place_return_carrier(sub_ret)
        } else {
            self.tuple_return_rewrite(sub_ret, from_tv)
        };
        // Trace point: predicted return type for first-pass type
        // inference of generic call sites.  Used during plan-17 (A)
        // debugging.  Enable with `LOFT_TRACE=generic`.
        crate::loft_trace!(
            generic,
            "predict name={} types={:?} bindings={:?} → {:?}",
            name,
            types,
            bindings,
            predicted,
        );
        predicted
    }

    /// `@FR-B-RefType-Return`, `@FR-G-Default` — lower a pass-1 generic call whose template
    /// returns a place (`returned_ref`) through the same `_plink_N` / `_pslot_N` carrier that
    /// `call_nr` builds on pass 2, so `&call(...)` and expression reads infer identical variable
    /// types across both passes.
    pub(crate) fn wrap_predicted_place_call(
        &mut self,
        code: &mut Value,
        g_nr: u32,
        list: &[Value],
        types: &[Type],
        predicted: Type,
    ) -> Type {
        if g_nr == u32::MAX || predicted.is_unknown() || !self.data.def(g_nr).returned_ref {
            if g_nr != u32::MAX
                && !self.data.def(g_nr).returned_ref
                && matches!(predicted.base(), Type::Vector(_, _))
                && !self.data.def(g_nr).returned().takes_ret_buffer()
            {
                *code = crate::data::v_block(Vec::new(), predicted.clone(), "predicted_vec_call");
            } else {
                *code = Value::Null;
            }
            return predicted;
        }
        if matches!(predicted.base(), Type::RefVar(_)) {
            let store_text = matches!(
                predicted.base(),
                Type::RefVar(inner) if matches!(inner.base(), Type::Text(_))
            ) && {
                let p = if self.data.def(g_nr).returned_ref_param == u16::MAX {
                    types
                        .iter()
                        .position(|t| {
                            matches!(
                                t.base(),
                                Type::RefVar(inner) if matches!(inner.base(), Type::Text(_))
                            )
                        })
                        .unwrap_or(usize::MAX)
                } else {
                    self.data.def(g_nr).returned_ref_param as usize
                };
                if let Some(arg_tp) = types.get(p)
                    && matches!(
                        arg_tp.base(),
                        Type::RefVar(inner) if matches!(inner.base(), Type::Text(_))
                    )
                {
                    list.get(p).is_some_and(|a| self.data.is_store_text_arg(a))
                } else {
                    true
                }
            };
            *code = Value::Call(g_nr, list.to_vec());
            return self.wrap_refvar_place_call(code, &predicted, store_text, Vec::new());
        }
        if let Some(d) = self.data.out_of_line_def(&predicted) {
            let place_params: Vec<usize> = self
                .data
                .def(g_nr)
                .attributes
                .iter()
                .enumerate()
                .filter(|(i, a)| {
                    !a.hidden
                        && !a.label().starts_with("__")
                        && types.get(*i).is_some_and(|t| {
                            matches!(
                                t.base(),
                                Type::RefVar(_)
                                    | Type::Reference(_, _)
                                    | Type::Enum(_, true, _)
                                    | Type::Vector(_, _)
                                    | Type::Sorted(_, _, _)
                                    | Type::Hash(_, _, _)
                                    | Type::Index(_, _, _)
                                    | Type::Radix(_, _, _)
                                    | Type::Trie(_, _, _)
                            )
                        })
                })
                .map(|(i, _)| i)
                .collect();
            if let Some(&p) = place_params.first()
                && place_params
                    .iter()
                    .all(|&i| self.data.slot_link_def(&types[i]) == Some(d))
            {
                *code = Value::Call(g_nr, list.to_vec());
                return self.wrap_slot_place_call(code, p, &predicted, Vec::new());
            }
        }
        *code = Value::Null;
        predicted
    }

    /// Try to instantiate a generic function template for the given call-site types.
    /// Returns the `def_nr` of the instantiated function, or `u32::MAX` if no generic matches.
    /// May a call target this definition?
    ///
    /// Ordinarily only a `Function` — a `Generic` is a template and a call must name a
    /// monomorph. The exception is loft#761: a template calling ANOTHER generic (itself,
    /// a mutual partner, a helper declared later). Inside a template the argument is the
    /// type VARIABLE, so no monomorph can exist yet and `try_generic_instantiation`
    /// answers the template; `instantiate_nested_generics` retargets the call at the real
    /// monomorph while building one, for whatever concrete type a caller finally names.
    ///
    /// Gated on the CALLER being a template too, so a call to a generic from ordinary
    /// code stays the error it was — there the concrete type is known and an
    /// instantiation must happen.
    pub(super) fn callable_target(&self, d_nr: u32) -> bool {
        match self.data.def_type(d_nr) {
            DefType::Function => true,
            DefType::Generic => {
                self.context != u32::MAX
                    && matches!(self.data.def_type(self.context), DefType::Generic)
            }
            _ => false,
        }
    }

    /// The stride an element read of `vector<V>` bakes while `V` is a type VARIABLE: it has no
    /// width yet, so the read carries a marker naming the variable — negative, which no real
    /// stride is — and each instance rewrites the reads whose marker names the variable it
    /// binds (`substitute_type_in_value`).  A plain `0` could not say which of two variables a
    /// read was over, and the first binding's pass took every one (@PLN165 C2).
    pub(crate) fn type_var_stride(tv_nr: u32) -> i32 {
        -1 - i32::try_from(tv_nr).unwrap_or(i32::MAX - 1)
    }

    /// The instance the open instance `open` names in the monomorph being filled — its
    /// `(open ↦ concrete)` pair in `instance_bindings` — or `open` itself when those bindings
    /// leave it open (a template instantiated at another template's variable).
    pub(crate) fn bound_instance(&self, open: u32) -> u32 {
        // A variant of an open enum instance: the variant of that name in the bound instance.
        let d = self.data.def(open);
        if d.def_type == DefType::EnumValue && self.data.is_open_instance(open) {
            let parent = self.bound_instance(d.parent);
            return if parent == d.parent {
                open
            } else {
                self.data.variant_of(parent, &d.name)
            };
        }
        match Type::Reference(open, crate::data::Deps::none())
            .substitute_all(&self.instance_bindings)
            .base()
        {
            Type::Reference(d, _) => *d,
            _ => open,
        }
    }

    /// Specialise a generic `name` for the concrete argument types `types`, returning the
    /// monomorph's def_nr (or `u32::MAX` when `name` names no generic).
    ///
    /// Enforces @FR-G-Mono: a call with concrete argument types produces ONE specialised
    /// copy per distinct instantiation, in the PARSER — so a generic never survives into
    /// the IR and every backend sees ordinary monomorphic functions.  Re-instantiating the
    /// same types reuses the existing monomorph rather than building a second.
    ///
    /// Also the gate for @FR-G-Gen's bound half: the `bindings` computed here are handed to
    /// [`Self::check_satisfaction`], so a type that does not satisfy the declared bounds is
    /// rejected at the instantiation rather than inside the specialised body.
    /// `g_nr` as in [`Self::predict_generic_return_type`].
    pub(super) fn try_generic_instantiation(
        &mut self,
        g_nr: u32,
        name: &str,
        types: &[Type],
    ) -> u32 {
        if g_nr == u32::MAX || self.data.def(g_nr).def_type() != DefType::Generic {
            return u32::MAX;
        }
        let inst = self.instantiate_template(g_nr, name, types);
        if inst != u32::MAX {
            self.state_route("try_generic_instantiation");
        }
        inst
    }

    /// The instance key before `D-Key` — `t_<LEN><first bound type>_<name>`, the spelling of a
    /// METHOD on that type — kept for `LOFT_NO_INSTANCE_KEY=1` and for the rename map
    /// `LOFT_TRACE_INSTANCE_KEY=1` prints (old key -> new key).
    pub(super) fn method_shaped_instance_key(
        &self,
        g_nr: u32,
        name: &str,
        concrete: &Type,
        type_nr: u32,
    ) -> String {
        if type_nr == u32::MAX {
            format!("n_{name}")
        } else {
            // This mangled name becomes a Rust function identifier in
            // native codegen.  A concrete element type whose NAME carries angle
            // brackets / commas (synthetic wrappers — `__nullable<Row>`,
            // `__tuple<…>`) would emit `fn t_15__nullable<Row>_count(…)`, which
            // rustc parses as a chained comparison.  Flatten those to
            // identifier-safe chars.  The replacement is 1:1 (each bracket/comma
            // → one `_`), so the LEN prefix that `original_name` /
            // `find_method_receivers` parse back stays correct.  Plain names
            // (user structs, `vector`) contain none of these and are unchanged.
            //
            // Key on the CONCRETE type's own name for a collection (`@FR-G-Mono`).  A
            // collection's type DEF is the bare `vector` / `hash` / … , which erases the
            // element: `T = vector<integer>` and `T = vector<text>` both mangled to
            // `t_6vector_idl`, and that name is the spelling of a METHOD ON `vector`.  So
            // the first collection instantiation captured every later call whose argument
            // was any vector at all — including the call that wanted `T = integer`, which
            // was then refused against the monomorph's `vector<vector<integer>>` parameter
            // and never reached generic resolution.  Order-dependent, and the message
            // named the innocent second call site.
            //
            // An INTEGER keys on its own name for the same reason a collection
            // does: its type DEF erases the WIDTH.  Every `Integer(_)` resolves to the one
            // `integer` def, so `T = u8` and `T = u16` both mangled to `t_7integer_id` and
            // the second call was checked against the FIRST instantiation — narrow first
            // refused the wider call outright, wide first admitted the narrower one by
            // widening, so the program's meaning depended on the ORDER of two statements.
            // `Type::name` carries the range (`integer(0, 255)` vs `integer(0, 65535)`),
            // which is the identity `@FR-G-Mono` wants: ONE copy per DISTINCT instantiation.
            // Collapsing the width is right for CONVERSION (`(C-Int)` admits a widening) and
            // wrong for identity, which is why one predicate could not serve both.
            //
            // Non-collection, non-integer concretes are unchanged: a struct's, a float's and
            // a text's type-def name IS their own name.
            //
            // The RANGE is not the whole of an integer's identity either, and
            // `IntegerSpec`'s own doc says so: *"Test `forced_size` to tell an alias from a
            // template; the range alone cannot."*  `i32`'s range IS the signed-32
            // template's, so `Type::name` spells both `integer` and the two collided where
            // `u8` and `u32` did not — a call at `i32` bound the monomorph and the next call
            // at plain `integer` was checked against it and refused as a narrowing, in a
            // function that may be nowhere near the one that bound it.  The declared WIDTH
            // is part of which instantiation this is, so it belongs in the key.
            let base = if Self::is_collection_type(concrete.base()) {
                concrete.name(&self.data) // schema-key — the method-name IDENTITY `t_<LEN><Type>_`; @FR-G-Mono wants the range in it
            } else if let Type::Integer(spec) = concrete.base() {
                // schema-key — same identity; the forced WIDTH is part of which
                // instantiation this is, so the suffix stays and the two cannot collide.
                let named = concrete.name(&self.data); // schema-key — the method-name identity, as above
                match spec.forced_size {
                    Some(n) => format!("{named}s{n}"),
                    None => named,
                }
            } else {
                self.data.def(type_nr).name().to_string()
            };
            // The parentheses come from an integer's range spelling; the replacement stays
            // 1:1 so the LEN prefix `original_name` / `find_method_receivers` parse back is
            // still correct.
            let safe = base.replace(['<', '>', ',', ' ', '(', ')'], "_");
            // loft#1539 — a METHOD template and a free template of one name on DIFFERENT
            // receivers (`f<T>(self: vector<T>)` beside `f<T>(x: (T, integer))`; one receiver
            // type is refused by (F-OneBody)) bound at the same `T` would otherwise mint ONE
            // name, and whichever instantiated first would answer both calls.  The marker is a
            // spelling no source identifier can take (`__` is the compiler's).
            let safe = if self.data.def(g_nr).name().starts_with("t_") {
                format!("__self_{safe}")
            } else {
                safe
            };
            crate::data::Data::mangle_method(&safe, name)
        }
    }

    /// [`Self::try_generic_instantiation`] for the template `g_nr` itself: a free generic
    /// found by its `n_` name, or a METHOD template (`t_6vector_head`) that a method call
    /// selected (loft#1539).  `name` is the spelling the call wrote, and the monomorph is
    /// named from it exactly as a free generic's is.
    /// Does the template `g_nr`'s FIRST parameter name one of its type variables?  Until
    /// `D-Every-Var` (@PLN165 C1) it always did, and an unknown first argument meant nothing
    /// could bind yet; a variable elsewhere is bound by its own argument, and a missing one is
    /// then [`Self::bind_template`]'s to report.
    pub(super) fn first_param_binds(&self, g_nr: u32) -> bool {
        self.data
            .def(g_nr)
            .attributes
            .iter()
            .find(|a| !a.hidden)
            .is_some_and(|a| self.data.mentions_type_var(&a.typedef))
    }

    /// `D-Key` (@FR-G-Key) — the key of the template `g_nr`'s instance at `var_bindings`: every
    /// bound type by its full identity, then the template.  A template's name is unique only
    /// within its source, and the instance lookup is program-wide, so a library's template adds
    /// its library to the spelling (`@<library>`): two modules each declaring a private
    /// `pick<T>` and calling it at `integer` minted one key, and the second module's call ran
    /// the first module's body (loft#2435).  A program's template adds `@` alone, which no
    /// library's name can be (one may be called `main`), where the standard library has one of that
    /// name: its `sort` ran the program's `null_first_less`.  The template's own name stays the
    /// key's rest, the part every decoder reads back (`Data::split_key`).
    pub(super) fn instance_key(&self, g_nr: u32, var_bindings: &[(u32, Type)]) -> String {
        let mut spelling = var_bindings
            .iter()
            .map(|(_, b)| self.data.identity_spelling(b))
            .collect::<Vec<_>>()
            .join("#");
        let template = self.data.def(g_nr);
        match template.source {
            crate::data::STD_SOURCE => {}
            // A program may take a name the library keeps private (`@FR-F-Std`).
            crate::data::MAIN_SOURCE => {
                let std = crate::data::STD_SOURCE;
                if self.data.source_nr(std, template.name()) != u32::MAX {
                    spelling.push('@');
                }
            }
            library => {
                spelling.push('@');
                spelling.push_str(&self.data.source_label(library));
            }
        }
        crate::data::Data::mangle_instance(&spelling, template.name())
    }

    /// Is every one of the template's variables bound to one of its variables, each used once?
    /// `T?` is another type than the variable, so it is none of them.
    fn reorders_variables(bindings: &[(u32, Type)]) -> bool {
        let mut taken: Vec<u32> = Vec::new();
        bindings.iter().all(|(_, b)| {
            let Type::Reference(d, _) = b.base() else {
                return false;
            };
            let free =
                !b.is_optional() && bindings.iter().any(|(tv, _)| tv == d) && !taken.contains(d);
            taken.push(*d);
            free
        })
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(super) fn instantiate_template(&mut self, g_nr: u32, name: &str, types: &[Type]) -> u32 {
        if types.is_empty() || (self.first_param_binds(g_nr) && types[0].is_unknown()) {
            // First-pass argument types may be incomplete; defer the diagnostic
            // to second pass when types are stable.  Returning MAX here is the
            // same effect; it just doesn't emit a noisy first-pass error.
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Cannot infer type for generic parameter — provide an explicit type annotation"
                );
            }
            return u32::MAX;
        }
        // loft#1538 — a template refused at its declaration has no instance; the refusal
        // already names why, and the call site answers its declared return.
        if self.refused_templates.contains(&g_nr) {
            return u32::MAX;
        }
        // What each of the template's variables binds to at this call.
        let Some(var_bindings) = Self::bind_template(&self.data, g_nr, types) else {
            return u32::MAX;
        };
        if !self.first_pass && self.binding_clash(g_nr, name, types, &var_bindings) {
            self.reported_binding_clash = true;
            return u32::MAX;
        }
        let tvs: Vec<u32> = var_bindings.iter().map(|(tv, _)| *tv).collect();
        // loft#761 — a SELF-recursive generic arrives here while its own template is
        // still being parsed, and the argument type is the type VARIABLE, so `concrete`
        // resolves to that variable rather than to any type. Instantiating against it
        // built a def by cloning the template's variable table — which the parser has
        // not written back yet, so the clone was EMPTY. That def is a plain `Function`,
        // so codegen emitted it and indexed a table of length 0: "index out of bounds:
        // the len is 0 but the index is 1", before any of the program ran.
        //
        // There is nothing to instantiate at this point, and nothing to diagnose
        // either: the call is perfectly good, it just has no concrete type YET. Answer
        // the TEMPLATE. A real caller then instantiates for its own concrete type, and
        // `instantiate_nested_generics` retargets this call at that monomorph while
        // building it — the same path any other call to a generic takes from inside a
        // template. Self-recursion terminates there on the `existing` check.
        // Only from inside a template: OUTSIDE one, a variable bound to the template's own
        // variable came from a value that names none (`has(No)`, a variant with no field of
        // `T`), and `(G-Type)` refuses that naming the variable — answered the template, the
        // call reported an internal `Unknown definition n_has` (@PLN236 P2-G1).
        let in_template =
            self.context != u32::MAX && self.data.def_type(self.context) == DefType::Generic;
        if var_bindings
            .iter()
            .any(|(_, b)| tvs.iter().any(|tv| self.data.type_mentions(b, *tv)))
        {
            // The placeholders of two generics that spell a variable alike are one, so a call
            // that binds it to another type (`g([x])`, both over `T`) mentions it too.  It is
            // checked at its own bindings, as it is where the callee spells it apart.
            // A call to the template being parsed is checked that way only where it hands its own
            // variables over in another order (`f(b, a)`): any other binding would ask for an
            // instance of an instance, without end.
            let renames = in_template
                && (g_nr != self.context || Self::reorders_variables(&var_bindings))
                && var_bindings.iter().any(|(tv, b)| {
                    b.is_optional() || !matches!(b.base(), Type::Reference(d, _) if d == tv)
                });
            if renames {
                // Falls through to the instance at these bindings.
            } else if in_template
                || self.first_pass
                || crate::env_once!(std::env::var_os("LOFT_NO_VARIANT_TYPE_BIND").is_some())
            {
                return g_nr;
            } else {
                let unbound: Vec<String> = var_bindings
                    .iter()
                    .filter(|(_, b)| tvs.iter().any(|tv| self.data.type_mentions(b, *tv)))
                    .map(|(v, _)| Data::type_var_spelling(self.data.def(*v).name()).to_string())
                    .collect();
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`{name}` cannot tell what {} is — no argument's type names it (a variant with no \
                 field of that type names none); give it a type where it is bound: `x: {}<…> = …`",
                    unbound.join(" and "),
                    self.data
                        .def(g_nr)
                        .attributes()
                        .first()
                        .map_or(String::new(), |a| {
                            let t = a.typedef.base();
                            match t {
                                Type::Reference(d, _) | Type::Enum(d, _, _) => {
                                    let i = self.data.def(*d).instance_of;
                                    self.data
                                        .def(if i == u32::MAX { *d } else { i })
                                        .original_name()
                                        .clone()
                                }
                                _ => String::new(),
                            }
                        })
                );
                self.reported_binding_clash = true;
                return u32::MAX;
            }
        }
        // An INFERRED tuple bound to a variable (`same((1, 2), (1, 2))`) has no stored form
        // until something registers it, and the monomorph's body is built on that form —
        // the same registration an inferred tuple literal takes (`Data::ensure_tuple_defs`,
        // loft#943).  Without it the instance looked up `def(u32::MAX)`: an ICE.
        for (_, b) in &var_bindings {
            self.data.ensure_tuple_defs(&mut self.lexer, b);
        }
        if var_bindings.iter().any(|(_, b)| b.is_unknown()) {
            if !self.first_pass {
                let unbound: Vec<String> = var_bindings
                    .iter()
                    .filter(|(_, b)| b.is_unknown())
                    .map(|(v, _)| Data::type_var_spelling(self.data.def(*v).name()).to_string())
                    .collect();
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`{name}` cannot tell what {} is — no argument's type names it (a `null`, \
                     or a lambda that answers only `null`, names none)",
                    unbound.join(" and ")
                );
                // Refused at the binding, as a clash is: nothing further to say.
                self.reported_binding_clash = true;
            }
            return u32::MAX;
        }
        // `concrete` is the first variable's binding: what the associated types and the
        // bound check are read against (C3 carries them per variable).
        let concrete = var_bindings[0].1.clone();
        let type_nr = self.data.type_def_nr(&concrete);
        // `D-Key` (@FR-G-Key) — the instance's key names its template and every bound type.
        let mangled = if crate::keys::instance_key_enabled() {
            self.instance_key(g_nr, &var_bindings)
        } else {
            self.method_shaped_instance_key(g_nr, name, &concrete, type_nr)
        };
        if crate::env_once!(std::env::var_os("LOFT_TRACE_INSTANCE_KEY").is_some()) {
            eprintln!(
                "[instance-key] {} -> {}",
                self.method_shaped_instance_key(g_nr, name, &concrete, type_nr),
                self.instance_key(g_nr, &var_bindings)
            );
        }
        // Return existing instantiation if already created — by any source: `@FR-G-Mono` is
        // one instance per distinct instantiation PROGRAM-wide, and two modules instantiating
        // one template each minted their own under one key, which both native backends then
        // emitted as two definitions of one function.
        let existing = match self.data.def_nr(&mangled) {
            u32::MAX => self.data.any_source_nr(&mangled),
            found => found,
        };
        if existing != u32::MAX {
            if crate::env_once!(std::env::var_os("LOFT_DBG_ACC").is_some()) {
                eprintln!(
                    "[acc-mono] existing {mangled} pass1={} buffers={}",
                    self.first_pass,
                    self.data.def(existing).text_work_buffers()
                );
            }
            return existing;
        }
        // @PLN125 A2c — a monomorph substitutes a LIST of holders, not one.  The type
        // variable is the first, and each associated type the bounds declare follows: the
        // template holds `Source.Rows` wherever the interface wrote `Self.Rows`, and this
        // is where that name becomes the implementor's own companion.  With no associated
        // types the list is one long and every step below reads exactly as it did.
        let mut bindings: Vec<(u32, Type)> = var_bindings.clone();
        bindings.extend(self.associated_bindings(g_nr, &var_bindings));
        bindings.extend(self.element_bindings(&var_bindings));
        // @PLN165 D5 — each open instance the bindings close (`Box<T>` ↦ `Box<integer>`),
        // substituted wherever the template's types mention it.
        let open = self.open_instance_bindings(&bindings, g_nr);
        bindings.extend(open);
        // Clone the template data before mutating self.data.
        let tmpl_code = self.data.bodies[g_nr as usize].code.clone();
        let tmpl_returned = self.data.definitions[g_nr as usize].returned.clone();
        let tmpl_attr_types: Vec<Type> = self.data.definitions[g_nr as usize]
            .attributes
            .iter()
            .map(|a| a.typedef.clone())
            .collect();
        let inst_attr_types: Vec<Type> = tmpl_attr_types
            .into_iter()
            .map(|t| {
                let t = Self::substitute_all(t, &bindings);
                let t = match t {
                    Type::RefVar(inner) => self.ref_var_type(*inner),
                    other => other,
                };
                self.box_fn_tuple_return(t)
            })
            .collect();
        let tmpl_attrs: Vec<_> = self.data.definitions[g_nr as usize]
            .attributes
            .iter()
            .zip(inst_attr_types)
            .map(|(a, typedef)| Argument {
                name: a.name.clone(),
                typedef,
                default: a.value.clone(),
                // C124 — a parameter's `const` is part of the SIGNATURE a call is judged by, so
                // the monomorph keeps the template's: `sum<T>(v: const vector<T>)` answered a
                // plain `v` once instantiated, and refused `sum(ps, 0)` over a const `ps`.
                constant: a.value_const,
                // A generic instantiation copies the template's parameters; the modifier
                // position belongs to the template's own source, not this synthetic copy.
                ref_pos: (0, 0),
                const_pos: (0, 0),
                name_made: a.name_made,
            })
            .collect();
        // Which parameters are HIDDEN (a record return's `__retbuf`, a text return's buffer):
        // `Argument` carries no such flag, so it rides beside the list and is set below.
        let tmpl_hidden: Vec<(bool, bool)> = self.data.definitions[g_nr as usize]
            .attributes
            .iter()
            .map(|a| (a.hidden, a.name_made))
            .collect();
        let tmpl_vars = self.data.bodies[g_nr as usize].variables.clone();
        let tmpl_pos = self.data.definitions[g_nr as usize].position;
        // The per-element iteration stride for vector<T=concrete> — from the
        // ONE home (`vector_elem_iter_stride`), threaded into the fixup so the
        // generic path can never drift from the direct-emission stride again.
        // Per binding, because an associated type is as much a element type as the
        // type variable is.
        let mut new_code = tmpl_code;
        new_code = self.substitute_bindings_in_value(new_code, &bindings, &tmpl_vars);
        // `from_tv` computed on the PRE-substitution template return, identically to
        // `predict_generic_return_type`, so the second-pass instantiated return type
        // matches the first-pass prediction (the cross-pass H5 contract).
        let from_tv = tvs
            .iter()
            .any(|tv| Self::return_is_the_type_var(&tmpl_returned, *tv));
        let tmpl_ret_ref = self.data.definitions[g_nr as usize].returned_ref;
        let tmpl_ret_const = self.data.definitions[g_nr as usize].returned_const;
        let tmpl_ret_deps: Vec<u16> = tmpl_returned.depend();
        let sub_ret = Self::substitute_all(tmpl_returned, &bindings);
        let mut new_returned = if tmpl_ret_ref {
            self.apply_place_return_carrier(sub_ret)
        } else {
            self.tuple_return_rewrite(sub_ret, from_tv)
        };
        // @FR-F-Ret — the template's RETURN DEPS come along.  `substitute_all` replaces the
        // type variable and drops the deps it carried, and those deps are what say *this
        // result borrows argument N*: without them a `fn g<T>(x: T) -> T { x }` instance
        // reads as a fresh owner, the caller binds the raw argument store, and mutating
        // the result mutated the argument on both backends — where the
        // concrete twin, whose `-> Ctr["x"]` says so, is copied by the caller.  Attribute
        // indices are frame-independent and the instance copies the template's parameters
        // in order, so re-attaching is exact; `expand_deferred_par` does the same for a
        // par worker's return.  A tuple carries no dep list of its own and is boxed below.
        // ATTR space, all of them, and NOTHING the substitution dragged in.  The
        // paragraph above says these entries are attribute indices, and
        // `Definition.returned` is the DEF-space home `call_dependencies` reads with
        // `as_attr_indices` — so `Type::depending`, which builds `Deps::frame1`, tagged
        // them as caller frame variables.  It also REPLACES the list rather than
        // appending, so a template returning more than one dep kept only the last.
        //
        // The unconditional write is the other half: `substitute_all` puts the CONCRETE
        // type where the type variable was, and that type was read at the CALL SITE, so
        // it arrives carrying the CALLER's frame deps.  Those name nothing in the
        // callee's attribute space and must not survive into this home — a keyed
        // monomorph reached `as_attr_indices` holding a caller local's frame number.
        // Setting the list even when the template had none is what drops them; an empty
        // ATTR list is the owned answer, and the `Own::Borrowed` block below re-derives
        // any real borrow from the instance's own body.
        if !matches!(new_returned.base(), Type::Tuple(_)) {
            new_returned = new_returned.with_deps(&crate::data::Deps::attrs(tmpl_ret_deps));
        }
        // Register the new definition.
        let d_nr = self.data.add_def(&mangled, &tmpl_pos, DefType::Function);
        self.instance_origins
            .insert(d_nr, (g_nr, var_bindings.clone()));
        // `@FR-Cap-Call` — the instance is the template at these types, behind the same gate.
        let gate = self.data.def(g_nr).cap.clone();
        self.data.definitions[d_nr as usize].cap = gate;
        // The body is the template's: 64-bit when the template's file is.
        if !self.data.width32_source(self.data.def(g_nr).source) {
            self.data.mark_wide_instance(d_nr);
        }
        for (a, (hidden, name_made)) in tmpl_attrs.iter().zip(&tmpl_hidden) {
            let a_nr = self
                .data
                .add_attribute(&mut self.lexer, d_nr, &a.name, a.typedef.clone());
            self.data.set_attr_value(d_nr, a_nr, a.default.clone());
            // C124 — registered here and not through `Data::add_fn`, so the template's
            // `const` has to be carried by hand, or the instance answers a plain parameter.
            self.data.definitions[d_nr as usize].attributes[a_nr].value_const = a.constant;
            // `(G-Mono)` — and so does HIDDEN: an instance whose `__retbuf` read as a declared
            // parameter was not its twin's signature.  Native kept the buffer where the twin's
            // value record drops it, and a variant decision that forwards its leaves' hidden
            // buffers minted an undeclared one for the instance (@PLN165 B7).
            self.data.definitions[d_nr as usize].attributes[a_nr].hidden = *hidden;
            self.data.definitions[d_nr as usize].attributes[a_nr].name_made = *name_made;
        }
        self.data.set_returned(d_nr, new_returned.clone());
        self.data.definitions[d_nr as usize].returned_ref = tmpl_ret_ref;
        self.data.definitions[d_nr as usize].returned_const = tmpl_ret_const;
        self.data.definitions[d_nr as usize].returned_ref_param =
            self.data.definitions[g_nr as usize].returned_ref_param;
        // Trace point: full instantiation result.  Used during plan-17
        // (A) debugging when verifying that the second-pass def
        // creation produced the right monomorphised signature.
        // Enable with `LOFT_TRACE=generic`.
        crate::loft_trace!(
            generic,
            "instantiate name={} mangled={} d_nr={} concrete={:?} returned={:?}",
            name,
            mangled,
            d_nr,
            concrete,
            new_returned,
        );
        // I6: the concrete type satisfies every declared bound — judged BEFORE the body is
        // parsed for it.  An unsatisfied instance's body only repeats the mistake the bound
        // names (`"{x}"` refused for the plain `to_text` that fails `Printable`), so it is left
        // unfilled and the bound's diagnostic is the one the program gets.  `d_nr` is still
        // the answer, so the call reports no "unknown function"; parsing halts on the error.
        if !self.check_satisfaction(g_nr, &var_bindings, &bindings[var_bindings.len()..]) {
            return d_nr;
        }
        if !self.first_pass {
            let own = self.data.def(d_nr);
            let mut shapes: Vec<Type> =
                own.attributes().iter().map(|a| a.typedef.clone()).collect();
            shapes.push(own.returned().clone());
            shapes.extend(
                (0..tmpl_vars.count())
                    .map(|v| Self::substitute_all(tmpl_vars.tp(v).clone(), &bindings)),
            );
            if !self.check_instance_shapes(&shapes) {
                return d_nr;
            }
        }
        self.fill_monomorph_body(d_nr, g_nr, new_code, &tmpl_vars, &bindings);
        let declared = self.data.def(d_nr).returned().clone();
        self.derive_monomorph_return_deps(d_nr, g_nr);
        self.row_instance(d_nr, g_nr);
        // loft#1023 — a template declared BELOW its caller has not had its pass-2 body
        // parsed yet when the call instantiates, so the monomorph above was built from the
        // PASS-1 body.  Record it and re-derive once the whole file is through.
        if !self.first_pass {
            if self.pass2_bodies.contains(&g_nr) || self.data.final_templates.contains(&g_nr) {
                self.pass2_bodies.insert(d_nr);
            } else {
                self.stale_monomorphs.push((d_nr, g_nr, bindings.clone()));
            }
        }
        self.instantiate_nested_generics(d_nr, &bindings);
        self.lower_monomorph_place_calls(d_nr);
        self.data.definitions[d_nr as usize].returned = declared.clone();
        self.derive_monomorph_return_deps(d_nr, g_nr);
        self.own_handed_values(d_nr);
        // loft#1934 — and again once the nested calls name their INSTANCES: a tail that
        // forwards a nested generic's borrow (`g5<T>(x) -> T { g1(x) }`) read the TEMPLATE's
        // dep-free `-> T` above, and a name bound to one is a copy of its own.
        self.data.definitions[d_nr as usize].returned = declared;
        self.derive_monomorph_return_deps(d_nr, g_nr);
        // loft#2179 — what the deps could not name, the body now copies: an instance declared
        // fresh returns no parameter's store.
        if !self.data.def(d_nr).returned_ref {
            self.copy_param_returns_of_fresh_instance(d_nr);
            if self.data.def(d_nr).text_work_buffers() == 0 {
                self.promote_monomorph_text_return(d_nr);
            }
        }
        self.warn_instance_tail(d_nr, g_nr, &bindings);
        d_nr
    }

    /// A template's `code` with every pair of `bindings` applied, in order.
    fn substitute_bindings_in_value(
        &mut self,
        mut code: Value,
        bindings: &[(u32, Type)],
        tmpl_vars: &Function,
    ) -> Value {
        for (holder, bound_to) in bindings {
            if let Some((payload, stored)) = bound_to.stored_element(*holder) {
                code.map_nodes(&mut |v| {
                    if let Value::Block(bl) | Value::Loop(bl) = v {
                        let result = std::mem::replace(&mut bl.result, Type::Void);
                        bl.result = result.store_elements(payload, &stored);
                    }
                });
                continue;
            }
            // The stride is of the element as it is stored.
            let stored = Self::stored_element_of(bound_to, bindings);
            let iter_stride = self.vector_elem_read(stored.as_ref().unwrap_or(bound_to));
            code = Self::substitute_type_in_value(
                code,
                *holder,
                bound_to,
                iter_stride,
                tmpl_vars,
                &self.data,
            );
        }
        code
    }

    /// F9 (@PLN165 C1): does one type variable take two types from two parameters at this
    /// call — `same(1, "x")` for `same<T>(a: T, b: T)`?  The variable is bound by the first
    /// parameter that relates to its argument; a later one whose argument cannot take the
    /// parameter AS BOUND is the clash, refused naming both parameters.  The predicate is the
    /// argument check's own (`convert_admitting`, as an overload trial asks it), so this
    /// refuses exactly what the check after instantiation would, and says why.
    pub(super) fn binding_clash(
        &mut self,
        g_nr: u32,
        name: &str,
        types: &[Type],
        var_bindings: &[(u32, Type)],
    ) -> bool {
        let params: Vec<(String, Type)> = self
            .data
            .def(g_nr)
            .attributes
            .iter()
            .filter(|a| !a.hidden)
            .map(|a| (a.name.clone(), a.typedef.clone()))
            .collect();
        for (v, bound) in var_bindings {
            if bound.is_unknown() || self.data.mentions_type_var(bound) {
                continue;
            }
            let binders: Vec<usize> = params
                .iter()
                .zip(types)
                .enumerate()
                .filter(|(_, ((_, p), a))| {
                    self.data.type_mentions(p, *v)
                        && !Self::resolve_type_var(&self.data, p, *v, a).is_unknown()
                })
                .map(|(i, _)| i)
                .collect();
            let Some(&first) = binders.first() else {
                continue;
            };
            for &i in &binders[1..] {
                // A parameter that also names a variable no argument binds cannot be judged
                // here: that variable's refusal is the one to give (`|x| { null }` for
                // `f: fn(T) -> U` read as a clash on `T`).
                if var_bindings
                    .iter()
                    .any(|(u, b)| b.is_unknown() && self.data.type_mentions(&params[i].1, *u))
                {
                    continue;
                }
                let other = Self::resolve_type_var(&self.data, &params[i].1, *v, &types[i]);
                // The SAME type through both: what failed is not the variable but the rest of
                // the parameter (`fn(D)` for `fn(const T)`), and the argument check names it.
                // Checked before `convert_admitting` so a `&T` trial never mints a work buffer
                // for `Value::Null`.
                if other == *bound {
                    continue;
                }
                // Closed: `b: Grid<T>` at `T = text` is `Grid<text>`, where a plain substitution
                // leaves the open instance `Grid<T>`, which no argument converts to.
                let expected = self.close_open(&params[i].1, var_bindings);
                if let Type::RefVar(inner) = expected.base() {
                    if self.data.key_identity(types[i].peel_link().base())
                        == self.data.key_identity(inner.base())
                    {
                        continue;
                    }
                } else {
                    let mut trial = Value::Null;
                    if self.convert_admitting(&mut trial, &types[i], &expected) {
                        continue;
                    }
                }
                let spelled = Data::type_var_spelling(self.data.def(*v).name()).to_string();
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`{name}` binds {spelled} to {} through `{}` and to {} through `{}` — a type \
                     variable is one type at a call; pass `{}` a value of the same type, or give \
                     the two parameters a variable each",
                    bound.source_name(&self.data),
                    params[first].0,
                    other.source_name(&self.data),
                    params[i].0,
                    params[i].0
                );
                return true;
            }
        }
        false
    }

    /// Is `d` a lambda written inside a template ([`Parser::mark_template_lambda`])?
    pub(crate) fn is_template_lambda(&self, d: u32) -> bool {
        (d as usize) < self.data.definitions.len()
            && self.data.def_type(d) == DefType::Generic
            && self.data.def(d).label().starts_with("n___lambda_")
    }

    /// Is the function being filled an instance of the template lambda `d`?
    pub(crate) fn is_instance_of_lambda(&self, d: u32) -> bool {
        self.is_template_lambda(d)
            && self.context != u32::MAX
            && self
                .data
                .def(self.context)
                .name()
                .strip_prefix(self.data.def(d).name())
                .is_some_and(|rest| rest.starts_with("_in_"))
    }

    /// The instance of the template lambda `d` that belongs to the instance being filled
    /// (`self.context`), bound with that instance's bindings — `(G-Mono)` for a lambda: an
    /// instance's lambda is the lambda its concrete twin would have written.  Named after the
    /// enclosing instance (`n___lambda_3_in_t_7integer_f`), so each instance owns its own
    /// and a re-derivation finds it again.  Its closure record is instantiated beside it,
    /// because a capture typed by a variable has no width in the template's.
    pub(crate) fn instantiate_template_lambda(&mut self, d: u32) -> u32 {
        let bindings = self.instance_bindings.clone();
        let owner = self.data.def(self.context).name().to_string();
        let name = format!("{}_in_{owner}", self.data.def(d).name());
        let mut inst = self.data.made_nr(&name);
        let rec = self.data.def(d).closure_record();
        if inst == u32::MAX {
            let pos = self.data.definitions[d as usize].position;
            let attrs: Vec<(String, Type, Value, bool, bool, bool)> = self.data.definitions
                [d as usize]
                .attributes
                .iter()
                .map(|a| {
                    (
                        a.name.clone(),
                        Self::substitute_all(a.typedef.clone(), &bindings),
                        a.value.clone(),
                        a.value_const,
                        a.hidden,
                        a.name_made,
                    )
                })
                .collect();
            let tmpl_returned = self.data.definitions[d as usize].returned.clone();
            let ret_deps = tmpl_returned.depend();
            let mut returned = Self::substitute_all(tmpl_returned, &bindings);
            if !matches!(returned.base(), Type::Tuple(_)) {
                returned = returned.with_deps(&crate::data::Deps::attrs(ret_deps));
            }
            inst = self.data.add_made_def(&name, &pos, DefType::Function);
            self.data.definitions[inst as usize].synthetic = Some("lambda_instance");
            let rec_inst = if rec == u32::MAX {
                u32::MAX
            } else {
                self.instantiate_closure_record(rec, &owner, &bindings)
            };
            self.data.definitions[inst as usize].closure_record = rec_inst;
            for (a_name, a_tp, a_value, a_const, a_hidden, a_made) in attrs {
                let a_tp = match a_tp.base() {
                    Type::Reference(r, _) if *r == rec && rec != u32::MAX => {
                        Type::Reference(rec_inst, crate::data::Deps::none())
                    }
                    _ => a_tp,
                };
                let a_nr = self
                    .data
                    .add_attribute(&mut self.lexer, inst, &a_name, a_tp);
                self.data.set_attr_value(inst, a_nr, a_value);
                self.data.definitions[inst as usize].attributes[a_nr].value_const = a_const;
                self.data.definitions[inst as usize].attributes[a_nr].hidden = a_hidden;
                self.data.definitions[inst as usize].attributes[a_nr].name_made = a_made;
            }
            self.data.set_returned(inst, returned);
        }
        let rec_inst = self.data.def(inst).closure_record();
        let tmpl_code = self.data.bodies[d as usize].code.clone();
        let tmpl_vars = self.data.bodies[d as usize].variables.clone();
        self.sandbox_lambda_forms
            .insert(inst, (d, bindings.clone()));
        let mut code = tmpl_code;
        code = self.substitute_bindings_in_value(code, &bindings, &tmpl_vars);
        self.fill_monomorph_body(inst, d, code, &tmpl_vars, &bindings);
        self.lambda_instance_returns_own(inst);
        // The `__closure` parameter names the TEMPLATE's record in the copied table; the
        // instance reads its own.
        if rec != u32::MAX {
            let vars = &mut self.data.bodies[inst as usize].variables;
            for v in 0..vars.count() {
                if matches!(vars.tp(v).base(), Type::Reference(r, _) if *r == rec) {
                    vars.set_type(v, Type::Reference(rec_inst, crate::data::Deps::none()));
                }
            }
            self.closure_parameter_last(inst);
        }
        if !bindings.is_empty() {
            self.instantiate_nested_generics(inst, &bindings);
            self.lower_monomorph_place_calls(inst);
        }
        inst
    }

    /// `@FR-G-Mono`, `@FR-B-Copy` — a generic lambda's instance hands its caller a store of the
    /// caller's own, as its concrete twin does.
    ///
    /// The twin delivers a record or vector answer through its return buffer, copying a view
    /// (a capture, a parameter, an element of either, or a local bound from one) and placing a
    /// store it made.  The instance is the template's body with its types substituted, and
    /// the template decided its return before `T` had a shape, so it has no buffer and its
    /// signature carries no deps: every caller reads its answer as a store the call made.
    /// Each `return x` therefore binds `x` into an owned local first and returns that, and
    /// the bind's own lowering copies a view and adopts a fresh store.  An `x` that already
    /// is an owned local needs nothing.  `LOFT_NO_LAMBDA_INSTANCE_COPY=1` switches it off.
    fn lambda_instance_returns_own(&mut self, inst: u32) {
        if !crate::keys::lambda_instance_copy() {
            return;
        }
        let ret = self.data.def(inst).returned().clone();
        // By name: `__closure` is a hidden reference attribute too, so the general
        // `hidden_return_buffer_attr` reads every capturing lambda as buffered.
        if let Some(&a) = self.data.def(inst).attr_names.get("__retbuf") {
            self.lambda_instance_delivers(inst, &ret, a);
            return;
        }
        // A keyed answer takes no buffer, and is copied by the same bind (the twin copies a
        // keyed capture at its exit, `keyed_field_leaves_copy_out`).
        if !ret.takes_ret_buffer() && !crate::data::is_keyed(&ret) {
            return;
        }
        let owned_tp = ret.ret_promo_base().without_deps();
        // A collection has no copying bind: a vector is copied by appending into a fresh one,
        // as the twin appends into its buffer, and a keyed collection by the whole-value copy
        // its twin's exit makes (`generic_collection_copy`'s two ops).
        let vec_copy = match &owned_tp {
            Type::Vector(elm, _) => {
                let elm = (**elm).clone();
                Some(CollectionCopy::Append(
                    self.data.def_nr("OpAppendVector"),
                    self.append_elem_tp(&elm),
                ))
            }
            tp if crate::data::is_keyed(tp) => self
                .keyed_known_type(tp)
                .map(|kt| CollectionCopy::Keyed(self.data.def_nr("OpReplaceKeyed"), i32::from(kt))),
            _ => None,
        };
        let mut code = std::mem::replace(&mut self.data.bodies[inst as usize].code, Value::Null);
        let vars = &mut self.data.bodies[inst as usize].variables;
        Self::bind_returns_into_owned(&mut code, vars, &owned_tp, vec_copy);
        // The body's own answer is its block's TAIL: the `return` around it comes later.
        if let Value::Block(bl) = &mut code
            && let Some(last) = bl.operators.last_mut()
            && !matches!(last.unspan(), Value::Return(_) | Value::Insert(_))
            && !Self::is_owned_local(last, vars)
        {
            let x = std::mem::replace(last, Value::Null);
            let (binds, rv) = Self::owned_answer(x, vars, &owned_tp, vec_copy);
            *last = Value::Var(rv);
            let at = bl.operators.len() - 1;
            for (i, b) in binds.into_iter().enumerate() {
                bl.operators.insert(at + i, b);
            }
        }
        self.data.bodies[inst as usize].code = code;
    }

    /// `@FR-G-Mono`, `@FR-R-WorkBuffer` — an instance whose answer the template could type (a
    /// vector that names no type variable) has the return buffer every lambda answering a
    /// vector takes, and every exit answers it, as its concrete twin's do.
    ///
    /// A lambda written in a template is a template too, and part of the parser's exit
    /// delivery stands down for one: an exit answering a capture or a parameter is not copied,
    /// and a fresh build may be answered as built.  So the instance answered a store of its
    /// own, a capture the caller then owned and freed (loft#2947), or a build that left the
    /// buffer the call handed in to the run-time hand-up.  Each exit's leaves (through the arms
    /// of an `if` and the tail of a block) are copied into the buffer here as the twin copies
    /// them (`materialize_vector_return_into`): a variable only where it is not the buffer's
    /// store, and a leaf that already answers the buffer, or a written `null` (`null_exit`
    /// delivers it), as it stands.  The signature then names the buffer, as the twin's does.
    fn lambda_instance_delivers(&mut self, inst: u32, ret: &Type, a: usize) {
        let Type::Vector(elm, _) = ret.ret_promo_base() else {
            return;
        };
        let elm = (**elm).clone();
        let buf = self
            .data
            .body(inst)
            .variables()
            .var(crate::variables::VarName::made("__retbuf"));
        if buf == u16::MAX || !self.data.body(inst).variables().is_argument(buf) {
            return;
        }
        let cx = Delivery {
            buf,
            clear: self.data.def_nr("OpClearVector"),
            append: self.data.def_nr("OpAppendVector"),
            replace: Self::nullable_place(ret).then(|| self.data.def_nr("OpReplaceVector")),
            distinct: self.data.def_nr("OpDistinctStore"),
            elm_tp: self.append_elem_tp(&elm),
            tp: Type::Vector(Box::new(elm), crate::data::Deps::frame1(buf)),
        };
        let mut code = std::mem::replace(&mut self.data.bodies[inst as usize].code, Value::Null);
        cx.returns(&self.data, &mut code);
        if let Value::Block(bl) = &mut code
            && let Some(last) = bl.operators.last_mut()
        {
            cx.leaf(&self.data, last);
        }
        self.data.bodies[inst as usize].code = code;
        self.data.definitions[inst as usize].returned =
            ret.with_deps(&crate::data::Deps::attrs(vec![a as u16]));
    }

    /// A local of the instance's own, which its answer hands up as it is; any other answer is
    /// copied (`@FR-B-Copy`).
    // @FR-O-Proxy asks copy — chooses copy-vs-alias for the answer; authorises no free.
    fn is_owned_local(x: &Value, vars: &Function) -> bool {
        matches!(x.unspan(), Value::Var(v)
            if !vars.is_argument(*v) && vars.tp(*v).depend().is_empty())
    }

    /// The binds that give `x` an owned local, and that local.  A variable is copied by the
    /// bind (`@FR-B-Copy`'s `v = src`).  Any other answer is read into a VIEW of the arguments
    /// it reads first — inside a lambda a capture read binds as a view of the capture
    /// (`@FR-L-CapHeap`), so a direct bind would not copy — and the view is then copied the
    /// same way.  A view that reads no argument holds a store the body made, which the copy
    /// leaves to the view's own release.
    fn owned_answer(
        x: Value,
        vars: &mut Function,
        owned_tp: &Type,
        vec_copy: Option<CollectionCopy>,
    ) -> (Vec<Value>, u16) {
        let mut binds = Vec::new();
        let src = if let Value::Var(v) = x.unspan() {
            *v
        } else {
            let mut read = Vec::new();
            Self::arguments_read(&x, vars, &mut read);
            let view = vars.add_unique(
                "lambda_view",
                &owned_tp.with_deps(&crate::data::Deps::frame(read)),
                u16::MAX,
            );
            binds.push(crate::data::v_set(view, x));
            view
        };
        let rv = vars.add_unique("lambda_ret", owned_tp, u16::MAX);
        match vec_copy {
            Some(CollectionCopy::Append(append, elm_tp)) => {
                binds.push(crate::data::v_set(rv, Value::Null));
                binds.push(Value::Call(
                    append,
                    vec![Value::Var(rv), Value::Var(src), Value::Int(elm_tp)],
                ));
            }
            // Source first, destination second, as the keyed local's own assignment spells it.
            Some(CollectionCopy::Keyed(replace, kt)) => {
                binds.push(crate::data::v_set(rv, Value::Null));
                binds.push(Value::Call(
                    replace,
                    vec![Value::Var(src), Value::Var(rv), Value::Int(kt)],
                ));
            }
            None => binds.push(crate::data::v_set(rv, Value::Var(src))),
        }
        (binds, rv)
    }

    fn arguments_read(x: &Value, vars: &Function, out: &mut Vec<u16>) {
        if let Value::Var(v) = x
            && vars.is_argument(*v)
            && !out.contains(v)
        {
            out.push(*v);
        }
        x.for_each_child(&mut |c| Self::arguments_read(c, vars, out));
    }

    fn bind_returns_into_owned(
        op: &mut Value,
        vars: &mut Function,
        owned_tp: &Type,
        vec_copy: Option<CollectionCopy>,
    ) {
        if let Value::Return(x) = op {
            if !Self::is_owned_local(x, vars) {
                let x = std::mem::replace(&mut **x, Value::Null);
                let (mut binds, rv) = Self::owned_answer(x, vars, owned_tp, vec_copy);
                binds.push(Value::Return(Box::new(Value::Var(rv))));
                *op = Value::Insert(binds);
            }
            return;
        }
        op.for_each_child_mut(&mut |c| Self::bind_returns_into_owned(c, vars, owned_tp, vec_copy));
    }

    /// Keep a lambda's `__closure` parameter LAST.  A closure call hands the record over after
    /// every other argument, work buffers included, so it must be the last attribute and the
    /// last argument variable.  A template lambda's instance gains a text-return buffer only
    /// once its return is known to be `text` — after the closure parameter it copied from the
    /// template — so the two are swapped back: the attributes, the return's attribute-space
    /// deps, and the argument variables with every reference to them (the 3-way renumbering
    /// `av_renumber_retbuf` uses for a late return buffer).
    pub(super) fn closure_parameter_last(&mut self, d: u32) {
        loop {
            let def = &self.data.definitions[d as usize];
            let def_body = &self.data.bodies[d as usize];
            let n = def.attributes.len();
            let Some(ci) = def.attributes.iter().position(|a| a.label() == "__closure") else {
                return;
            };
            if ci + 1 >= n {
                return;
            }
            let args = def_body.variables.arguments();
            let (Some(&a), Some(&b)) = (args.get(ci), args.get(ci + 1)) else {
                return;
            };
            self.data.definitions[d as usize]
                .attributes
                .swap(ci, ci + 1);
            // The name index answers the same question as the list, so it moves with it.
            for i in [ci, ci + 1] {
                let n = self.data.definitions[d as usize].attributes[i].name.clone();
                self.data.definitions[d as usize].attr_names.insert(n, i);
            }
            let ret = self.data.definitions[d as usize].returned.clone();
            let deps: Vec<u16> = ret
                .depend()
                .into_iter()
                .map(|x| {
                    if x as usize == ci {
                        (ci + 1) as u16
                    } else if x as usize == ci + 1 {
                        ci as u16
                    } else {
                        x
                    }
                })
                .collect();
            if !ret.depend().is_empty() {
                self.data.definitions[d as usize].returned =
                    ret.with_deps(&crate::data::Deps::attrs(deps));
            }
            let mut code = std::mem::replace(&mut self.data.bodies[d as usize].code, Value::Null);
            let vars = &mut self.data.bodies[d as usize].variables;
            let tmp = vars.count();
            Self::renumber_frame_var(&mut code, a, tmp);
            Self::renumber_frame_var(&mut code, b, a);
            Self::renumber_frame_var(&mut code, tmp, b);
            vars.renumber_frame_in_types(a, tmp);
            vars.renumber_frame_in_types(b, a);
            vars.renumber_frame_in_types(tmp, b);
            vars.swap_variables(a, b);
            self.data.bodies[d as usize].code = code;
        }
    }

    /// The closure record of a template lambda's instance: the template's record with every
    /// capture's type bound, stored the way a concrete capture of that type is
    /// ([`Parser::closure_attr_type`]), and laid out now — the instance's closure is built
    /// before the pass ends.
    pub(super) fn instantiate_closure_record(
        &mut self,
        rec: u32,
        owner: &str,
        bindings: &[(u32, Type)],
    ) -> u32 {
        let name = format!("{}_in_{owner}", self.data.def(rec).name());
        let existing = self.data.made_nr(&name);
        if existing != u32::MAX {
            return existing;
        }
        let pos = self.data.definitions[rec as usize].position;
        // `@FR-G-Mono`, `@FR-L-CapHeap` — each field takes the storage of the capture's type in
        // this instance.  The template's field is already the STORED form, and that form does
        // not say what it stores: a captured `vector<T>` and a captured `T` are both a
        // reference to `T`'s definition there, so substituting it read the vector as its
        // element (an `integer` field holding a vector, loft#2947).  The capture's own type is
        // the variable of that name in the instance being filled; a field no variable names (a
        // lambda in a lambda reads it through the outer record) takes the type the template's
        // capture was written with.
        let fields: Vec<(String, Type, bool)> = self.data.definitions[rec as usize]
            .attributes
            .iter()
            .map(|a| {
                let v = self.vars.var(crate::variables::VarName::written(&a.name));
                // A shared vector's attribute names its ELEMENT, which for a `vector<T>` would
                // bind to the bare `T`: the vector itself is what the instance captures.
                let written = self
                    .data
                    .closure_shared_vectors
                    .get(&(rec, a.name.clone()))
                    .unwrap_or(&a.typedef);
                let tp = if v != u16::MAX && !self.data.mentions_type_var(self.vars.tp(v)) {
                    self.vars.tp(v).clone()
                } else {
                    Self::substitute_all(written.clone(), bindings)
                };
                (a.name.clone(), tp, a.value_const)
            })
            .collect();
        let r = self.data.add_made_def(&name, &pos, DefType::Struct);
        self.data.definitions[r as usize].synthetic = Some("closure_instance");
        self.data.definitions[r as usize].returned = Type::Reference(r, crate::data::Deps::none());
        for (f_name, f_tp, f_const) in fields {
            let stored = self.closure_attr_type(&f_tp);
            let a = self.data.add_attribute(&mut self.lexer, r, &f_name, stored);
            self.data.definitions[r as usize].attributes[a].value_const = f_const;
            self.note_shared_vector(r, &f_name, &f_tp);
        }
        crate::typedef::fill_database(&mut self.data, &mut self.database, r);
        self.database.lay_out_record(self.data.def(r).known_type());
        r
    }

    /// Substitute a template's body + variable table into the monomorph `d_nr`.
    ///
    /// Split out of [`Self::try_generic_instantiation`] so loft#1023's re-derivation can
    /// run exactly the same steps once the template's own pass-2 body exists.  The
    /// SIGNATURE is not re-derived: attributes and the return type come from the
    /// template's declaration, which pass 1 already has — only the body was ever stale.
    /// P223 in a monomorph (@PLN165 D11): the interpreter's text `Set` clears its destination
    /// before it evaluates the value, so an assignment whose value READS its destination is
    /// staged through a work text — `acc = f(acc)` otherwise hands `f` the cleared `acc`.  The
    /// parse decides that where it sees a text variable; a template's `acc: T` is not one, so
    /// each instance where a variable BECAME text decides it here, the parse's own way.
    pub(super) fn stage_text_self_reads(&mut self, code: &mut Value, tmpl_vars: &Function) {
        let became_text: Vec<u16> = (0..self.vars.count())
            .filter(|&v| {
                matches!(self.vars.tp(v).peel_link().base(), Type::Text(_))
                    && (v as usize) < tmpl_vars.count() as usize
                    && !matches!(tmpl_vars.tp(v).peel_link().base(), Type::Text(_))
            })
            .collect();
        if became_text.is_empty() {
            return;
        }
        code.map_nodes(&mut |n| {
            let Value::Set(v, value) = n else {
                return;
            };
            if !became_text.contains(v) || !value.reads_var(*v) {
                return;
            }
            // A branch delivers per ARM into the destination, as the parse binds one
            // (`try_branch_text_bind`); each arm's assignment is then staged on its own if it
            // reads the destination — the walk visits them next.  Appended whole, the two
            // arms' values met as `String` and `&String` in the native emission.
            if let Value::If(..) = value.unspan() {
                let v = *v;
                let Value::If(c, t, e) = std::mem::replace(value.as_mut(), Value::Null)
                    .unspan()
                    .clone()
                else {
                    return;
                };
                *n = Value::If(c, Box::new(v_set(v, *t)), Box::new(v_set(v, *e)));
                return;
            }
            let (v, value) = (*v, std::mem::replace(value.as_mut(), Value::Null));
            let work = self.vars.work_text_p2(&mut self.lexer);
            *n = Value::Insert(vec![
                self.cl("OpClearText", &[Value::Var(work)]),
                self.cl("OpAppendText", &[Value::Var(work), value]),
                v_set(v, Value::Var(work)),
            ]);
        });
    }

    /// `@FR-G-Sat-Print` — lower each marked `.to_text()` / `as text` call on a
    /// `<T: Printable>` bound whose concrete type has no 1-argument `operator to_text` (a struct,
    /// enum, vector, or 2-parameter `operator to_text(self, spec: text)`) through `append_data`
    /// with the default empty spec, matching concrete `"{x}"`.
    pub(super) fn resolve_pending_to_text(&mut self, code: &mut Value, bindings: &[(u32, Type)]) {
        code.for_each_child_mut(&mut |c| self.resolve_pending_to_text(c, bindings));
        if let Value::Call(_, args) = code.unspan_mut()
            && args.len() == 4
            && matches!(args[2].unspan(), Value::Int(Self::TO_TEXT_PENDING))
            && let Value::Int(holder) = *args[3].unspan()
        {
            let concrete = bindings
                .iter()
                .find(|(h, _)| *h as i32 == holder)
                .map_or(Type::Unknown(0), |(_, t)| t.clone());
            let expr = args[0].clone();
            let create_stack = self.data.def_nr("OpCreateStack");
            let wv = if let Value::Block(bl) = args[1].unspan()
                && let Some(Value::Call(op, a)) = bl.operators.last().map(Value::unspan)
                && *op == create_stack
                && let Some(Value::Var(w)) = a.first().map(Value::unspan)
            {
                *w
            } else {
                self.vars.work_text_p2(&mut self.lexer)
            };
            let append_value = match expr.unspan() {
                Value::Var(v) => *v,
                _ => u16::MAX,
            };
            let mut list = vec![v_set(wv, Value::Text(String::new()))];
            self.append_data(
                concrete,
                &mut list,
                wv,
                append_value,
                &expr,
                crate::parser::OUTPUT_DEFAULT,
            );
            list.push(Value::Var(wv));
            *code = crate::parser::v_block(list, Type::Text(Deps::frame1(wv)), "Formatted string");
        }
    }

    /// Lower each marked format hole of a fresh monomorph with the type the instance binds its
    /// type variable to: `append_data`, the lowering a concrete hole gets, spec checks and all.
    /// Run inside the instance's frame, as [`Self::resolve_content_eq`] is.
    pub(super) fn resolve_pending_formats(&mut self, code: &mut Value, bindings: &[(u32, Type)]) {
        if let Value::Call(_, args) = code.unspan_mut()
            && args.len() == 14
            && matches!(args[5].unspan(), Value::Int(Self::FORMAT_PENDING))
            && let (Value::Var(append), Value::Int(holder), Value::Int(append_value)) =
                (args[0].unspan(), args[6].unspan(), args[7].unspan())
            && let (Value::Int(dir), Value::Int(radix)) = (args[3].unspan(), args[8].unspan())
            && let (Value::Boolean(plus), Value::Boolean(note), Value::Boolean(float)) =
                (args[9].unspan(), args[10].unspan(), args[11].unspan())
            && let (Value::Text(spec), Value::Text(token)) = (args[12].unspan(), args[13].unspan())
        {
            let concrete = bindings
                .iter()
                .find(|(h, _)| *h as i32 == *holder)
                .map_or(Type::Unknown(0), |(_, t)| t.clone());
            let may_miss = *append_value & Self::FORMAT_MAY_MISS != 0;
            let (append, append_value) = (*append, *append_value as u16);
            let mut spec = spec.clone();
            let mut token = token.clone();
            let (mut eff_radix, mut dir) = (*radix, *dir);
            let (mut plus, mut note, mut float) = (*plus, *note, *float);
            let mut width = args[2].clone();
            // `@FR-G-Mono` × `@FR-F-Spec` — the hole kept its spec as written; when the concrete
            // type owns its spec, the instance reads it as the hand-written twin does: the
            // field-shaping front pads, the rest reaches the type's `operator to_text`.  The
            // template's built-in reading stands for every other type.  `@C177`, `@FR-F-Mode` —
            // except the DATA form, `:j`, which never reaches the override.
            if !spec.is_empty() && self.type_owns_spec(&concrete) {
                let shape = Self::field_shape(&spec);
                if Self::spec_is_data(&shape.rest) {
                    spec.clear();
                } else {
                    let mut rest = shape.rest;
                    if shape.width > 0 {
                        width = Value::Int(shape.width);
                    } else if matches!(width.unspan(), Value::Var(_))
                        && let Some((_, after)) = Self::leading_name(&rest)
                    {
                        // The template read the name as the width (`{x:cols}`).
                        rest = after.to_string();
                    } else {
                        width = Value::Int(0);
                    }
                    if let Some(fill) = shape.fill {
                        token = fill.to_string();
                    } else {
                        token = " ".to_string();
                    }
                    dir = shape.dir.unwrap_or(2);
                    spec = rest;
                    eff_radix = 10;
                    (plus, note, float) = (false, false, false);
                }
            } else {
                spec.clear();
            }
            let state = OutputState {
                radix: eff_radix,
                width,
                token: &token,
                plus,
                note,
                dir,
                float,
                spec: &spec,
            };
            let mut format = args[1].clone();
            let mut list = Vec::new();
            let mut state = state;
            let mut concrete = concrete;
            // `@FR-G-Sat-Print` — a scalar has one rendering, so a program that writes `{7:j}` is
            // refused; the author of a generic does not know the type, and their hole writes what
            // the value is inside a list: a text and a character with their quotes.
            if state.radix < 0 {
                let quoted = match concrete.base() {
                    Type::Text(_) => "n___text_as_json",
                    Type::Character => "n___character_as_json",
                    Type::Integer(_) | Type::Float | Type::Single | Type::Boolean => {
                        state.radix = 10;
                        ""
                    }
                    _ => "",
                };
                if !quoted.is_empty() {
                    format = self.text_fn_call(self.data.def_nr(quoted), vec![format]);
                    concrete = Type::Text(Deps::none());
                    state.radix = 10;
                }
            }
            let shown = if may_miss {
                Type::optional(concrete)
            } else {
                concrete
            };
            self.append_data(shown, &mut list, append, append_value, &format, state);
            *code = Value::Insert(list);
            return;
        }
        code.for_each_child_mut(&mut |c| self.resolve_pending_formats(c, bindings));
    }

    /// `@FR-G-Mono` — the end test of a `for` over a cursor whose item is a type variable, decided
    /// in the instance with the type it binds (`Parser::item_absent`, `NULL_PENDING`).
    pub(super) fn resolve_pending_absent(&mut self, code: &mut Value, bindings: &[(u32, Type)]) {
        if let Value::Call(_, args) = code.unspan_mut()
            && args.len() == 3
            && matches!(args[1].unspan(), Value::Int(Self::NULL_PENDING))
            && let (Value::Var(item), Value::Int(holder)) = (args[0].unspan(), args[2].unspan())
        {
            let item = *item;
            let concrete = bindings
                .iter()
                .find(|(h, _)| *h as i32 == *holder)
                .map_or(Type::Unknown(0), |(_, t)| t.clone());
            *code = self.item_absent(item, &concrete);
            return;
        }
        code.for_each_child_mut(&mut |c| self.resolve_pending_absent(c, bindings));
    }

    /// `@FR-G-Mono` — specialise deferred `type_of`, `field_value`, and `type_name` markers inside
    /// a fresh monomorph against the instance's concrete types.
    pub(super) fn resolve_pending_reflection(
        &mut self,
        code: &mut Value,
        bindings: &[(u32, Type)],
    ) {
        code.for_each_child_mut(&mut |c| self.resolve_pending_reflection(c, bindings));
        let concrete_from = |this: &mut Self, expr: Option<Value>, asked: &Type| -> Type {
            if let Some(Value::Var(v)) = expr.as_ref().map(Value::unspan)
                && (*v as usize) < this.vars.count() as usize
            {
                return this.vars.tp(*v).clone();
            }
            let sub = Self::substitute_all(asked.clone(), bindings);
            this.close_open(&sub, bindings)
        };
        if let Value::Call(d_nr, args) = code.unspan() {
            let d_nr = *d_nr;
            if args.len() == 3
                && matches!(args[0].unspan(), Value::Int(Self::REFLECT_TYPE_PENDING))
                && let Value::Block(asked) = args[2].unspan()
            {
                let a1 = args[1].clone();
                let concrete = concrete_from(self, Some(a1), &asked.result);
                let kt = self.reflect_type_id(&concrete);
                *code = Value::Call(d_nr, vec![Value::Int(i32::from(kt))]);
                return;
            }
            if args.len() == 5
                && matches!(args[2].unspan(), Value::Int(Self::REFLECT_FIELD_PENDING))
                && let (Value::Int(stride), Value::Block(asked)) =
                    (args[3].unspan(), args[4].unspan())
            {
                let stride = *stride;
                let (a0, a1) = (args[0].clone(), args[1].clone());
                let concrete = concrete_from(self, Some(a0.clone()), &asked.result)
                    .peel_link()
                    .clone();
                let is_record = matches!(&concrete, Type::Reference(cd, _)
                    if !self.data.def(*cd).name().starts_with("__tuple<"));
                let kt = if is_record {
                    self.get_type(&concrete)
                } else {
                    if !self.first_pass {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "field_value needs a record — {} has no fields to read",
                            concrete.source_name(&self.data)
                        );
                    }
                    u16::MAX
                };
                *code = Value::Call(
                    d_nr,
                    vec![a0, a1, Value::Int((stride << 16) | i32::from(kt))],
                );
                return;
            }
            if args.len() == 4
                && matches!(args[2].unspan(), Value::Int(Self::HANDED_PENDING))
                && let Value::Block(asked) = args[3].unspan()
            {
                let (a0, a1) = (args[0].clone(), args[1].clone());
                let concrete = concrete_from(self, None, &asked.result);
                let name = match self.data.def(d_nr).name() {
                    "OpDeliver" => "deliver",
                    "OpExpose" => "expose",
                    _ => "release",
                };
                let at = *self.lexer.pos();
                let row = self.handed_row(name, &concrete, &at).unwrap_or(u16::MAX);
                *code = Value::Call(d_nr, vec![a0, a1, Value::Int(i32::from(row))]);
                return;
            }
            if args.len() == 2
                && matches!(args[0].unspan(), Value::Int(Self::TYPE_NAME_PENDING))
                && let Value::Block(asked) = args[1].unspan()
            {
                let concrete = concrete_from(self, None, &asked.result);
                *code = Value::Text(self.data.display_type_name(&concrete));
            }
        }
    }

    /// `@FR-G-Mono` — unroll each deferred `for f in x#fields` inside a fresh monomorph against
    /// its concrete struct type, or refuse at instantiation when the bound type is not a struct.
    pub(super) fn resolve_pending_fields(&mut self, code: &mut Value, bindings: &[(u32, Type)]) {
        code.for_each_child_mut(&mut |c| self.resolve_pending_fields(c, bindings));
        let pending = match code.unspan() {
            Value::Block(bl)
                if bl.name == "field_iter"
                    && bl.operators.len() == 1
                    && let Value::Call(_, args) = bl.operators[0].unspan()
                    && args.len() == 5
                    && matches!(args[0].unspan(), Value::Int(Self::FIELDS_PENDING))
                    && let (Value::Int(holder), Value::Int(loop_var)) =
                        (args[1].unspan(), args[2].unspan()) =>
            {
                Some((*holder, *loop_var, args[3].clone(), args[4].clone()))
            }
            Value::Call(_, args)
                if args.len() == 5
                    && matches!(args[0].unspan(), Value::Int(Self::FIELDS_PENDING))
                    && let (Value::Int(holder), Value::Int(loop_var)) =
                        (args[1].unspan(), args[2].unspan()) =>
            {
                Some((*holder, *loop_var, args[3].clone(), args[4].clone()))
            }
            _ => None,
        };
        if let Some((holder, loop_var, source_expr, body)) = pending {
            let var_tp = match source_expr.unspan() {
                Value::Var(v) if (*v as usize) < self.vars.count() as usize => {
                    Some(self.vars.tp(*v).clone())
                }
                _ => None,
            };
            let concrete = if let Some(ref tp) = var_tp {
                tp.peel_link().clone()
            } else {
                let tmpl = Type::Reference(holder as u32, Deps::none());
                let sub = Self::substitute_all(tmpl, bindings);
                self.close_open(&sub, bindings).peel_link().clone()
            };
            if let Type::Reference(concrete_nr, _) = &concrete
                && self.data.def_type(*concrete_nr) == DefType::Struct
                && !self.data.def(*concrete_nr).name().starts_with("__tuple<")
            {
                let before_refs: std::collections::HashSet<u16> =
                    self.vars.work_references().into_iter().collect();
                let mut unrolled = Value::Null;
                self.unroll_field_iteration_blocks(
                    *concrete_nr,
                    loop_var as u16,
                    &source_expr,
                    &body,
                    &mut unrolled,
                );
                for r in self.vars.work_references() {
                    if !before_refs.contains(&r) {
                        // Match pass 2's `uses = 0` reset (`Function::copy_names`) so the
                        // monomorph lowers `f = __ref_k` identically to its concrete twin.
                        self.vars.clear_uses(r);
                        if !matches!(self.vars.tp(r).base(), Type::Text(_))
                            && self.work_ref_takes_preamble(r)
                        {
                            self.set_call_refs.push(r);
                        }
                    }
                }
                *code = unrolled;
            } else {
                if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "#fields requires a struct variable, got {}",
                        concrete.source_name(&self.data)
                    );
                }
                *code = Value::Null;
            }
        }
    }

    /// `@FR-G-Mono` — size each pending `sizeof` of a fresh monomorph at the type its holder is
    /// bound to, with the lowering a concrete `sizeof` gets.
    pub(super) fn resolve_pending_sizeof(&mut self, code: &mut Value, bindings: &[(u32, Type)]) {
        if let Value::Call(_, args) = code.unspan()
            && args.len() == 2
            && matches!(args[0].unspan(), Value::Int(Self::SIZEOF_PENDING))
            && let Value::Int(holder) = *args[1].unspan()
            && let Some((_, concrete)) = bindings.iter().find(|(h, _)| *h as i32 == holder)
        {
            let concrete = concrete.clone();
            *code = Value::Int(self.packed_size(&concrete, u32::MAX));
            return;
        }
        code.for_each_child_mut(&mut |c| self.resolve_pending_sizeof(c, bindings));
    }

    /// Lower each marked bound `==` of a fresh monomorph (`(G-Sat-Eq)`): the call
    /// `OpEqContent(a, b, PENDING, holder)` becomes the CONCRETE `a == b` for the type the
    /// monomorph binds `holder` to — `call_op`, the one lowering a concrete site gets, so a
    /// generic and a concrete `==` cannot answer differently.  Run inside the instance's frame
    /// (`fill_monomorph_body`), where a lowering that needs a temporary (a tuple's) makes it.
    pub(super) fn resolve_content_eq(&mut self, code: &mut Value, bindings: &[(u32, Type)]) {
        if let Value::Call(_, args) = code.unspan_mut()
            && args.len() == 4
            && matches!(args[2].unspan(), Value::Int(Self::CONTENT_EQ_PENDING))
            && let Value::Int(holder) = *args[3].unspan()
        {
            let concrete = bindings
                .iter()
                .find(|(h, _)| *h as i32 == holder)
                .map_or(Type::Unknown(0), |(_, t)| t.clone());
            let operands = [args[0].clone(), args[1].clone()];
            let mut lowered = Value::Null;
            let tp = self.call_op(
                &mut lowered,
                "==",
                &operands,
                &[concrete.clone(), concrete.clone()],
            );
            if matches!(tp.peel_link(), Type::Boolean) && lowered != Value::Null {
                *code = lowered;
            } else if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Internal error: `==` on `{}` inside a generic has no comparison \
                     (report this as a bug)",
                    concrete.source_name(&self.data)
                );
                *code = Value::Boolean(false);
            }
            return;
        }
        code.for_each_child_mut(&mut |c| self.resolve_content_eq(c, bindings));
    }

    /// @FR-F-ParamScalar / @FR-G-Mono — a generic's `p: T` is spelled as a reference to `T`'s
    /// placeholder, so the template lowered a rebind of `p` as a HEAP-parameter rebind: an entry
    /// witness, a guarded release and a detach of `p`.  That is
    /// the twin's answer for a record instance and the wrong one for any other: an `integer`
    /// or `float` instance was an internal error on the witness's slot, and a `text` one wrote
    /// the borrowed argument.  An instance whose parameter is not a heap type drops the
    /// witness's statements and its mapping, so the scope pass adds no exit release either.
    pub(super) fn strip_scalar_instance_rebinds(&mut self, code: &mut Value) {
        fn strip(code: &mut Value, data: &Data, p: u16, orig: u16) {
            let is_var = |v: &Value, n: u16| matches!(v.unspan(), Value::Var(x) if *x == n);
            let witness_op = |v: &Value| match v.unspan() {
                Value::Call(op, a) => match data.def(*op).name() {
                    "OpFreeRefIfDistinct" => {
                        a.len() == 2 && is_var(&a[0], p) && is_var(&a[1], orig)
                    }
                    "OpInitRefSentinel" => a.len() == 1 && is_var(&a[0], p),
                    "OpPutRef" => a.len() == 2 && is_var(&a[0], orig),
                    _ => false,
                },
                Value::Set(v, _) => *v == orig,
                _ => false,
            };
            match code {
                Value::Block(bl) => bl.operators.retain(|o| !witness_op(o)),
                Value::Insert(list) => list.retain(|o| !witness_op(o)),
                _ => {}
            }
            code.for_each_child_mut(&mut |c| strip(c, data, p, orig));
        }
        for p in 0..self.vars.count() {
            let Some(orig) = self.vars.rebind_orig(p) else {
                continue;
            };
            // A value-struct instance's parameter is shadowed (`promote_value_params`): the
            // rebind is the shadow's, a local's, and needs no witness either.
            let heap = (matches!(
                self.vars.tp(p).base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            ) && !self.is_value_param(self.vars.tp(p)))
                || crate::parser::vectors::is_keyed(self.vars.tp(p));
            if heap {
                continue;
            }
            strip(code, &self.data, p, orig);
            self.vars.clear_rebind_orig(p);
        }
    }

    /// @FR-F-ParamScalar / @FR-G-Mono — a `text` PARAMETER the instance body assigns or links
    /// (`OpCreateStack`, e.g. a `&Self` method call `x.reset_val()`) gets the owned shadow local
    /// a plain function's parse gives it (`__tp_<name>`, seeded from the argument at entry, every
    /// use renamed).  The template decided its assignments and `&` links while the parameter was
    /// still `T`, so the instance wrote or linked the BORROWED argument slot:
    /// `fn g<T>(p: T, q: T) -> T { p = q; p }` at `T = text` answered the argument on
    /// `--interpret` and did not build on `--native`, and `x.reset_val()` crashed reading the
    /// `Str` slot as an owned `String`.  The instance takes the twin's answer.
    pub(super) fn promote_assigned_text_params(&mut self, code: &mut Value) {
        let create_stack = self.data.def_nr("OpCreateStack");
        let params = self.vars.count();
        for p in 0..params {
            if !self.vars.is_argument(p)
                || self.vars.label(p).starts_with("__")
                || !matches!(self.vars.tp(p).base(), Type::Text(_))
            {
                continue;
            }
            let mut assigned = false;
            code.walk(&mut |n| match n.unspan() {
                Value::Set(v, _) if *v == p => assigned = true,
                Value::Call(op, args)
                    if *op == create_stack
                        && matches!(
                            args.first().map(Value::unspan),
                            Some(Value::Var(v)) if *v == p
                        ) =>
                {
                    assigned = true;
                }
                _ => {}
            });
            if !assigned {
                continue;
            }
            let name = self.vars.name(p).to_string();
            let shadow = self.vars.add_variable(
                crate::variables::VarName::made(&format!("__tp_{name}")),
                &Type::Text(Deps::none()),
                &mut self.lexer,
            );
            self.vars.set_promoted_from(shadow, p);
            collections::rename_var(code, p, shadow);
            if let Value::Block(bl) = code {
                bl.operators.insert(0, v_set(shadow, Value::Var(p)));
            }
        }
    }

    /// `@FR-F-ParamValue` (@C198) — a parameter the instance binds to a value struct (`p: T` at
    /// `T = V`) gets the shadow a plain function's parse gives it (`__tp_<name>`, seeded with a
    /// copy of the argument at entry, every use renamed, the name remapped), so a write through
    /// it stays in the callee and a closure that captures it captures a local.  A parameter the
    /// template already shadowed (declared a value struct) keeps its one.
    pub(super) fn promote_value_params(&mut self, code: &mut Value) {
        for p in 0..self.vars.count() {
            if !self.vars.is_argument(p)
                || self.vars.label(p).starts_with("__")
                || !self.is_value_param(self.vars.tp(p))
                || (0..self.vars.count()).any(|v| self.vars.promoted_from(v) == p)
            {
                continue;
            }
            let Type::Reference(d, _) = *self.vars.tp(p).base() else {
                continue;
            };
            let own = if self.vars.tp(p).peel_optional().1 {
                Type::Optional(Box::new(Type::Reference(d, Deps::none())))
            } else {
                Type::Reference(d, Deps::none())
            };
            let name = self.vars.name(p).to_string();
            let shadow = self.vars.add_variable(
                crate::variables::VarName::made(&format!("__tp_{name}")),
                &own,
                &mut self.lexer,
            );
            self.vars.set_promoted_from(shadow, p);
            // A closure that captured the parameter now captures the shadow: it takes the mark
            // a plain function's parse gives a captured shadow, so its release is the closure's
            // (`@FR-L-CapOwn`), not the frame's.
            if self.vars.is_captured(p) {
                self.vars.set_captured(shadow);
            }
            collections::rename_var(code, p, shadow);
            self.vars.remap_name(
                crate::variables::VarName::new(&name, self.vars.name_kind(p)),
                shadow,
            );
            self.vars.defined(shadow);
            if let Some(seed) = self.value_param_seed(shadow, p)
                && let Value::Block(bl) = code
            {
                bl.operators.insert(0, seed);
            }
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "runs full monomorph body substitution and return finalisation"
    )]
    pub(super) fn fill_monomorph_body(
        &mut self,
        d_nr: u32,
        g_nr: u32,
        code: Value,
        tmpl_vars: &Function,
        bindings: &[(u32, Type)],
    ) {
        // Copy the variable table with substituted types.
        let mut vars = Function::copy(tmpl_vars);
        // `done` says *this function's code already carries the scope pass's output*, and an
        // instance's code is new: nothing has scoped it yet.  The copy inherits the TEMPLATE's
        // flag, which a template loaded from the stdlib bundle carries as `true` (a snapshot is
        // reconstructed as scoped) — so on a warm start `scopes::check` skipped every stdlib
        // generic's instance, no variable got a slot, and `tree_walk<Crate>` was an internal
        // compiler error on both backends where a cold start ran it.
        vars.done = false;
        for (holder, bound_to) in bindings {
            vars.substitute_type(*holder, bound_to);
        }
        let boxed_fn_vars = self.box_instance_fn_vars(&mut vars);
        // loft#2156 — and each vector backing's wrapper, which names the variable only
        // through its field (`Self::instance_vector_wrapper`).
        for v in 0..vars.count() {
            let tp = vars.tp(v).clone();
            if let Some(fresh) = self.instance_vector_wrapper(&tp, bindings) {
                vars.set_type(v, fresh);
            }
        }
        vars.drop_scalar_deps();
        // @FR-G-Mono — a match payload binding is decided by its FIELD's type, and the template
        // decided it before that type was known: a field of type `T` reads as a record, so the
        // binding became a VIEW of the subject (a dep on it, never freed).  Bound to `text`, the
        // twin's binding is an owned copy — `OpGetText` hands it a `String` of its own, freed at
        // scope exit — and keeping the view marking leaked that copy once per call on the
        // interpreter.  The instance takes the twin's answer.  A payload binding is named
        // `_mv_<field>` and marked `skip_free` when it is a view — the pair
        // `Function::is_overwritten_view` reads — and the template's `mv_field_origin` is gone
        // by now (it is per pass, cleared when the parse hands the table back).  A slice
        // binding (`[.., z]`) keeps the name the program gave it, which has no label: the mark
        // on it is the view's too, set while the template held the element as a record.
        for v in 0..vars.count() {
            let label = vars.label(v);
            let (payload, programs) = (label.starts_with("_mv_"), label.is_empty());
            if (payload || (programs && !matches!(tmpl_vars.tp(v).base(), Type::Text(_))))
                && matches!(vars.tp(v).base(), Type::Text(_))
                && vars.is_skip_free(v)
            {
                vars.clear_skip_free(v);
                let owned = vars.tp(v).without_deps();
                vars.set_type(v, owned);
            }
            // @FR-T-Record — bound to a tuple, the slot holds a text of its own for each text
            // member, which ends with the name.  The other members stay views, by their deps.
            if programs
                && vars.is_skip_free(v)
                && vars.tuple_owns_text(v)
                && Self::tuple_carries_text(vars.tp(v))
            {
                vars.clear_skip_free(v);
            }
        }
        // P241 fix (2026-05-11): post-substitution rewrite of the
        // parametric vector-element-write triplet to the primitive
        // shape, plus elm-var type patch.  Runs after both code
        // substitution AND vars substitution because the patch needs
        // to override `vars`' substituted-to-primitive elm var type
        // back to `Reference(...)` (it holds a DbRef, not the
        // primitive value).  See `rewrite_generic_vector_writes`.
        let code = Self::rewrite_generic_vector_writes(
            code,
            bindings,
            &mut vars,
            &self.data,
            &mut self.database,
        );
        // loft#1016 — fill in every `x?` whose default the TEMPLATE could not decide.
        // Runs in the MONOMORPH's frame (the `self.vars` / `self.context` swap the
        // drop-cascade builder uses), because a record default parses `S {}` and its
        // work-ref belongs to the function the code lands in, not to whoever happens to
        // be calling.
        let outer_vars = std::mem::replace(&mut self.vars, vars);
        let outer_context = self.context;
        self.context = d_nr;
        // The frame a template lambda is re-lowered in: this instance's bindings, and — for a
        // lambda instance — its own `__closure` parameter, which its capture reads go through.
        let outer_bindings = std::mem::replace(&mut self.instance_bindings, bindings.to_vec());
        let outer_closure_param = self.closure_param;
        self.closure_param = if self.data.def(d_nr).closure_record() == u32::MAX {
            u16::MAX
        } else {
            self.vars.var(crate::variables::VarName::made("__closure"))
        };
        let outer_assign_target = std::mem::replace(&mut self.assign_target, u16::MAX);
        let before_work: std::collections::HashSet<u16> =
            self.vars.work_texts().into_iter().collect();
        let outer_set_call_refs = std::mem::take(&mut self.set_call_refs);
        let outer_boxed_fn_vars = std::mem::replace(&mut self.boxed_fn_vars, boxed_fn_vars);
        let mut code = code;
        self.settle_parametric_amp_links(&mut code, tmpl_vars, bindings);
        // Inside the instance's own frame (its variables, its context), so a comparison that
        // needs a temporary — a tuple's element-wise one — makes it in the right function.
        self.resolve_content_eq(&mut code, bindings);
        self.resolve_pending_sizeof(&mut code, bindings);
        self.resolve_pending_formats(&mut code, bindings);
        self.resolve_pending_to_text(&mut code, bindings);
        self.resolve_pending_absent(&mut code, bindings);
        self.resolve_pending_reflection(&mut code, bindings);
        self.resolve_pending_fields(&mut code, bindings);
        let returned = self.data.def(d_nr).returned().clone();
        if matches!(returned, Type::Optional(_)) && Self::every_result_is_a_tuple_read(&code, true)
        {
            Self::keep_returned_tuple_reads(&mut code, true, &returned);
        }
        let before_refs: std::collections::HashSet<u16> =
            self.vars.work_references().into_iter().collect();
        let mut code = self.rewrite_generic_type_defaults(code);
        self.own_unboxed_binds(&mut code, tmpl_vars);
        // `@FR-I-Snapshot` — the template's walk records name its deferred fields: each
        // becomes the field this instance reads, and each source a rewrite splices back is
        // lowered as the code was, so the copy is made of what the instance walks.
        if let Some(mut wr) = self.vars.walk_replace.take() {
            wr.resolve_open_fields(&mut |open, f_nr| {
                let d = self.bound_instance(open);
                // An instance still bound to a type variable (`Grid<A>` while a template
                // instantiates another, `map_grid(g, f)` inside `twice_map<A, B>`) is never
                // laid out: its field stays deferred until a concrete monomorph binds it.
                if d == open || self.data.is_open_instance(d) {
                    return None;
                }
                let name = self.data.attr_name(d, usize::from(f_nr));
                Some(self.field_position(d, &name))
            });
            for sub in wr.sub_exprs_mut() {
                *sub = self.rewrite_generic_type_defaults(std::mem::replace(sub, Value::Null));
            }
            self.vars.walk_replace = Some(wr);
        }
        // P3-D8 — every work ref the rewrite mints is declared at the instance's top, as the
        // twin's parse declares its own: a nullable slot write lowered here (a field of an
        // open instance's literal, `Node { v: x, next: slot }`) stashes into work refs that,
        // declared inside its block, were freed there before the write that displaced the
        // record they name.
        for r in self.vars.work_references() {
            if !before_refs.contains(&r) && !self.set_call_refs.contains(&r) {
                self.set_call_refs.push(r);
            }
        }
        self.settle_boxed_callback_calls(&mut code, d_nr);
        self.settle_parametric_yield_copies(&mut code);
        self.settle_returned_looks(&mut code, d_nr);
        self.stage_text_self_reads(&mut code, tmpl_vars);
        let set_call_refs = std::mem::replace(&mut self.set_call_refs, outer_set_call_refs);
        self.boxed_fn_vars = outer_boxed_fn_vars;
        self.instance_bindings = outer_bindings;
        self.closure_param = outer_closure_param;
        self.assign_target = outer_assign_target;
        // loft#1175 — a work buffer minted by the rewrite above is not declared at the top
        // level, so `scopes::check` would scope it to the ARGUMENT block it appears in and
        // free it there, before the callee fills it.  Hoisting a top-level `Set` is the same
        // replay `patch_tret_callers` and `retarget_parametric_*` already do for a buffer
        // minted after the parse; without it `--native` declared the `String` inside the
        // argument block and emitted an empty `OpCreateStack`, which does not compile.
        // A call a deferred set-call site lowered here (`TV_SELECT`, @PLN165 B3b) mints its
        // return buffer the same way, and takes the null-init the function parse gives every
        // work-ref — the one predicate, `work_ref_takes_preamble`.  Only those: a buffer
        // another deferred site mints is declared where that site's lowering sets it.
        if let Value::Block(bl) = &mut code {
            for wt in self.vars.work_texts() {
                if !before_work.contains(&wt) {
                    bl.operators
                        .insert(0, v_set(wt, Value::Text(String::new())));
                }
            }
            for r in set_call_refs {
                if self.work_ref_takes_preamble(r) {
                    bl.operators.insert(0, v_set(r, Value::Null));
                }
            }
        }
        self.strip_scalar_instance_rebinds(&mut code);
        self.promote_assigned_text_params(&mut code);
        self.promote_value_params(&mut code);
        let vars = std::mem::replace(&mut self.vars, outer_vars);
        self.context = outer_context;
        self.data.bodies[d_nr as usize].code = code;
        self.data.set_body(d_nr, vars);
        // @PLN85 category A — engage the text-return promotion the parse-time
        // path skips for IR-substituted monomorphs, so a `-> text` monomorph
        // delivers through a hidden `&text` buffer (no orphaned owned String).
        // Runs BEFORE returning `d_nr` so the call site sees the promoted ABI.
        if self.data.def(d_nr).returned_ref {
            // @FR-B-RefType-Return — validate and record the place-return deps on the monomorph.
            self.finalize_monomorph_place_return(d_nr);
        } else {
            self.promote_monomorph_text_return(d_nr);
            self.promote_monomorph_tuple_return(d_nr);
            self.settle_absent_tuples(d_nr);
            let from_open = matches!(self.data.def(d_nr).returned().base(),
                Type::Reference(td, _) if bindings.iter().any(|(h, b)|
                    self.data.is_open_instance(*h)
                        && matches!(b.base(), Type::Reference(c, _) if c == td)));
            self.promote_monomorph_record_return(d_nr, from_open);
            let holders: Vec<u32> = bindings.iter().map(|(h, _)| *h).collect();
            self.promote_monomorph_vector_return(d_nr, g_nr, tmpl_vars, &holders);
            self.bind_monomorph_join_return(d_nr);
        }
        // `@FR-G-Mono`'s schema rows: a `"{v}"` on a `vector<T>` was emitted against the row the TEMPLATE
        // could see, which is a vector over the type variable's own storage.  Substitution
        // replaces the type and leaves that row behind, so the dump walked a
        // `vector<integer>` through the wrong schema and printed `{}`.
        self.retarget_parametric_steps(d_nr);
        self.retarget_parametric_vector_format(d_nr);
        // And any TYPE ROW the template baked as a constant.  Substitution
        // rewrites types, never the `const u16` schema id an op already carries, so a site
        // that was lowered while the element was still `T` kept pointing at
        // `__typevar_T`'s row.
        // And drop the tuple-member copy this instantiation does not need (its concrete twin
        // has none), BEFORE the rows are retargeted: a scalar binding contributes no row
        // mapping, so the copy left standing would keep the type variable's own row.
        self.collapse_parametric_tuple_member_copies(d_nr);
        self.retarget_parametric_type_rows(d_nr, bindings, tmpl_vars);
        // loft#1040 — and lower any `par` clause the template could not: it needs the
        // types this body now carries, so it runs after every substitution above.
        self.expand_deferred_par(d_nr, bindings);
    }

    /// `@FR-B-Copy`, `@FR-G-Mono` — a name bound to an element (`x = v[1]`, `x = v[1]!`) holds
    /// copies of the members where the instance reads the element as a tuple, as a named function's
    /// bind does (`copy_unboxed_members`).  A loop's item and a pattern's capture are views of the
    /// element.
    fn own_unboxed_binds(&mut self, code: &mut Value, tmpl_vars: &Function) {
        code.map_nodes(&mut |v| {
            let Value::Set(x, rhs) = v else {
                return;
            };
            if *x >= tmpl_vars.count()
                || matches!(tmpl_vars.name_kind(*x), crate::variables::NameKind::Made)
                || tmpl_vars.was_loop_var(*x)
                || tmpl_vars.pattern_captures.contains(x)
                || !matches!(tmpl_vars.tp(*x).base(), Type::Reference(t, _)
                    if self.data.is_type_var_placeholder(*t))
                // `y = x` is copied once the nested calls are known (`own_handed_values`).
                || matches!(rhs.unspan(), Value::Var(_))
            {
                return;
            }
            let mut tp = self.vars.tp(*x).clone();
            if self.own_tuple_tails(rhs, &mut tp) {
                self.vars.set_type(*x, tp);
            }
        });
    }

    /// Copies the members of each tuple `v` can end in that is a place's own — an element read, or a
    /// name that holds one (`v[1]!`, `v[1] ?? d`, an arm) — with `tp` the type of the last one.
    /// Whether any was copied.  What a call answers is a value of its own already.
    pub(super) fn own_tuple_tails(&mut self, v: &mut Value, tp: &mut Type) -> bool {
        match v {
            Value::Span(b) => self.own_tuple_tails(&mut b.1, tp),
            Value::If(_, t, e) => {
                let then = self.own_tuple_tails(t, tp);
                self.own_tuple_tails(e, tp) || then
            }
            Value::Insert(ops) => ops
                .last_mut()
                .is_some_and(|last| self.own_tuple_tails(last, tp)),
            Value::Block(b) if b.name == "tuple_unbox" => {
                let place = matches!(b.operators.first().map(Value::unspan), Some(Value::Set(_, read))
                    if matches!(read.unspan(), Value::Call(d, _)
                        if self.data.def(*d).name().starts_with("OpGet")));
                if place {
                    self.copy_members_kept(v, tp);
                }
                place
            }
            Value::Block(b) => {
                let owned = b
                    .operators
                    .last_mut()
                    .is_some_and(|last| self.own_tuple_tails(last, tp));
                if owned {
                    b.result = tp.clone();
                }
                owned
            }
            Value::Var(w) => {
                let Type::Tuple(elems) = self.vars.tp(*w).base().clone() else {
                    return false;
                };
                if elems.iter().all(|e| crate::data::is_scalar(e.base())) {
                    return false;
                }
                *v = Value::Tuple(
                    (0..elems.len())
                        .map(|i| Value::TupleGet(*w, i as u16))
                        .collect(),
                );
                *tp = Type::Tuple(elems);
                self.copy_members_kept(v, tp);
                true
            }
            _ => false,
        }
    }

    /// `@FR-L-Null` — [`Self::copy_unboxed_members`] of a tuple that may be absent, as `v[i]` is past
    /// the end: its members are read as ones that may be, so none of them comes back as a record or
    /// a list where there was no tuple.
    pub(super) fn copy_members_kept(&mut self, v: &mut Value, tp: &mut Type) {
        /// Each record and list in `tp` as one that may be absent.
        fn leaves(tp: &Type) -> Type {
            match tp.base() {
                Type::Tuple(elems) => Type::Tuple(elems.iter().map(leaves).collect()),
                heap if heap.heap_dep().is_some() => Type::optional(heap.clone()),
                _ => tp.clone(),
            }
        }
        /// The deps of the copies `of`, on the types the members `had`.
        fn kept(had: &Type, of: &Type) -> Type {
            let (Type::Tuple(h), Type::Tuple(o)) = (had.base(), of.base()) else {
                return had.with_deps(&crate::data::Deps::frame(of.depend()));
            };
            let whole = Type::Tuple(h.iter().zip(o).map(|(h, o)| kept(h, o)).collect());
            if had.is_optional() {
                Type::optional(whole)
            } else {
                whole
            }
        }
        let had = tp.base().clone();
        let optional = tp.is_optional();
        let mut wide = leaves(&had);
        self.copy_unboxed_members(v, &mut wide);
        let owned = kept(&had, &wide);
        *tp = if optional {
            Type::optional(owned)
        } else {
            owned
        };
    }

    /// `@FR-L-Null`, `@FR-G-Mono` — a template's `null` for a `T?` (`TV_NULL_BLOCK`) that is bound or
    /// passed at a tuple is the absent tuple.  Runs once the answers are boxed: a `null` answered
    /// as a tuple's record is that record's absence, and is typed as the record by then.
    fn settle_absent_tuples(&mut self, d_nr: u32) {
        fn settle(p: &mut Parser, v: &mut Value) {
            if let Value::Block(bl) = v
                && bl.name == Parser::TV_NULL_BLOCK
                && let Some(absent) = p.absent_tuple(&bl.result)
            {
                *v = absent;
                return;
            }
            v.for_each_child_mut(&mut |c| settle(p, c));
        }
        let mut code = std::mem::replace(&mut self.data.bodies[d_nr as usize].code, Value::Null);
        settle(self, &mut code);
        self.data.bodies[d_nr as usize].code = code;
    }

    /// `@FR-F-Ret`, `@FR-I-Peek` — a monomorph that returns an item a cursor keeps (`peek(c)`,
    /// or a local bound to one) returns a copy of it.
    ///
    /// The item lies in a store of the cursor's, which is neither this frame's nor an
    /// argument's, so the caller cannot tell it is borrowed and would release it beside the
    /// step that hands it over.  A concrete function copies it into its return buffer; an
    /// instance has none (its template could not know it returns a record), and what the copy
    /// is turns on the bound type: a scalar or a text needs none.
    fn settle_returned_looks(&mut self, code: &mut Value, d_nr: u32) {
        let def = self.data.def(d_nr);
        let ret = def.returned().clone();
        if def.returned_ref
            || matches!(ret.base(), Type::Tuple(_))
            || !crate::coroutine_layout::yield_handed_over(&ret)
        {
            return;
        }
        let peek = self.data.def_nr("OpCursorPeek");
        if !code.any_node(&mut |n| matches!(n, Value::Call(d, _) if *d == peek)) {
            return;
        }
        let mut looks: std::collections::HashSet<u16> = std::collections::HashSet::new();
        loop {
            let before = looks.len();
            code.walk(&mut |n| {
                if let Value::Set(v, rhs) = n
                    && Self::any_result(rhs, &|r| Self::is_look(r, peek, &looks))
                {
                    looks.insert(*v);
                }
            });
            if looks.len() == before {
                break;
            }
        }
        let first = self.vars.count();
        code.map_nodes(&mut |n| {
            if let Value::Return(inner) = n {
                self.copy_looks(inner, &ret, peek, &looks);
            }
        });
        self.copy_looks(code, &ret, peek, &looks);
        for r in first..self.vars.count() {
            if self.work_ref_takes_preamble(r) {
                self.set_call_refs.push(r);
            }
        }
    }

    fn is_look(v: &Value, peek: u32, looks: &std::collections::HashSet<u16>) -> bool {
        match v.unspan() {
            Value::Call(d, _) => *d == peek,
            Value::Var(v) => looks.contains(v),
            _ => false,
        }
    }

    /// Does any value `v` can result in — through its blocks and arms — satisfy `test`?
    fn any_result(v: &Value, test: &dyn Fn(&Value) -> bool) -> bool {
        match v.unspan() {
            Value::Block(bl) => bl
                .operators
                .last()
                .is_some_and(|l| Self::any_result(l, test)),
            Value::Insert(ops) => ops.last().is_some_and(|l| Self::any_result(l, test)),
            Value::If(_, t, f) => Self::any_result(t, test) || Self::any_result(f, test),
            other => test(other),
        }
    }

    /// Replace each result of `v` that is a look by the copy its type needs.
    fn copy_looks(
        &mut self,
        v: &mut Value,
        tp: &Type,
        peek: u32,
        looks: &std::collections::HashSet<u16>,
    ) {
        match v.unspan_mut() {
            Value::Block(bl) if bl.name != "yield_copy" => {
                if let Some(last) = bl.operators.last_mut() {
                    self.copy_looks(last, tp, peek, looks);
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last_mut() {
                    self.copy_looks(last, tp, peek, looks);
                }
            }
            Value::If(_, t, f) => {
                self.copy_looks(t, tp, peek, looks);
                self.copy_looks(f, tp, peek, looks);
            }
            other if Self::is_look(other, peek, looks) => self.yield_copied_value(other, tp),
            _ => {}
        }
    }

    /// `(G-Own)`, @FR-G-Own — decide every `yield` copy the TEMPLATE made again, now that this
    /// monomorph knows the type it yields.
    ///
    /// A template yielding a `T` it holds copied it while `T` was still the type variable, so
    /// the copy was built for a record and named the variable's own row.  Substitution rewrites
    /// the types and leaves that choice behind: at `T = integer` the copy allocated a record for
    /// a scalar (`OpDatabase` of an `i64`).  So each copy is rebuilt from its source against the
    /// concrete type, through the copy a non-generic yield makes
    /// ([`Self::yield_copied_value`]): a scalar or text yield keeps the source, a record or a
    /// vector gets the copy its kind needs, and a type that owns a droppable is refused.  Runs in
    /// the monomorph's frame; a work ref the rebuild mints takes the top-level declaration every
    /// other late work ref takes (`set_call_refs`).
    pub(super) fn settle_parametric_yield_copies(&mut self, code: &mut Value) {
        let first = self.vars.count();
        code.map_nodes(&mut |v| {
            let Value::Block(b) = v.unspan() else {
                return;
            };
            if b.name != "yield_copy" {
                return;
            }
            let tp = b.result.clone();
            let Some(mut src) = self.tuple_member_copy_source(v) else {
                return;
            };
            self.yield_copied_value(&mut src, &tp);
            *v = src;
        });
        for r in first..self.vars.count() {
            if self.work_ref_takes_preamble(r) {
                self.set_call_refs.push(r);
            }
        }
    }

    /// loft#1040 — lower every `par` clause the TEMPLATE deferred, now that this monomorph
    /// has the types the route is picked from.
    ///
    /// The template left a marker call carrying everything substitution had to reach: the
    /// parsed body, the input vector expression, the thread count, the pre-loop fill and
    /// the worker's extra arguments — all already rewritten for this monomorph by the
    /// time this runs.  What it did NOT carry is the types: they are read back here from
    /// the monomorph's own variable table (the element) and from the worker instantiated
    /// for that element (the return).  Re-running the ordinary lowering against them
    /// picks the queue variant, the sizes, the accessor and the re-wrap the same way any
    /// non-generic par site does — which is the whole point of waiting.
    ///
    /// Runs in the MONOMORPH's frame: the lowering creates its own index / length /
    /// result variables, and they belong to the function the code lands in.
    fn resolve_deferred_par_worker(
        &mut self,
        d_nr: u32,
        id: usize,
        bindings: &[(u32, Type)],
    ) -> (u32, Type, Type, Vec<Type>) {
        let plan = self.par_deferred[id].clone();
        let elem_tp = self.data.body(d_nr).variables.tp(plan.elem_var).clone();
        let extra_types: Vec<Type> = plan
            .extra_types
            .iter()
            .map(|tp| Self::substitute_all(tp.clone(), bindings))
            .collect();
        let template = if matches!(self.data.def_type(plan.worker), DefType::Generic) {
            plan.worker
        } else {
            let ph = self.placeholder_instance_template(plan.worker);
            if ph == u32::MAX {
                self.data.bound_stub_default_fn(plan.worker)
            } else {
                ph
            }
        };
        let raw_worker = if template == u32::MAX {
            plan.worker
        } else {
            let key = self.data.def(template).name().to_string();
            let name = if let Some((_, _, m)) = Data::parse_iface_default_fn(&key) {
                m.to_string()
            } else if let Some(free) = key.strip_prefix("n_") {
                free.to_string()
            } else if key.starts_with("t_") {
                Self::method_spelling(&key)
            } else {
                key
            };
            let mut call_tps = vec![elem_tp.clone()];
            call_tps.extend(extra_types.iter().cloned());
            let inst = self.instantiate_template(template, &name, &call_tps);
            if inst == u32::MAX { plan.worker } else { inst }
        };
        // Re-attach template return deps (`substitute_type` drops deps from the monomorph's
        // signature, and return deps are frame-independent attribute indices).
        let mut ret_type = self.data.def(raw_worker).returned().clone();
        for d in self.data.def(plan.worker).returned().depend() {
            ret_type = ret_type.depending(d);
        }
        let worker = self.maybe_wrap_par_elem_worker(&elem_tp, raw_worker, &ret_type, "deferred");
        self.data.def_used(raw_worker);
        self.data.def_used(worker);
        self.par_worker_defs.insert(raw_worker);
        self.par_worker_defs.insert(worker);
        if !self.first_pass
            && raw_worker != plan.worker
            && worker != u32::MAX
            && crate::scopes::worker_calls_parent_write_deep(&self.data, plan.worker).is_none()
            && let Some(chain) = crate::scopes::worker_calls_parent_write_deep(&self.data, worker)
        {
            diagnostic!(
                self.lexer,
                Level::Error,
                "par() worker {} — a par worker's captured state is READ-ONLY: a \
                     write to shared parent state is a data race, which loft disallows rather \
                     than run.  Return the value from the worker and accumulate it in the fold \
                     body instead.",
                chain
            );
        }
        (worker, ret_type, elem_tp, extra_types)
    }

    pub(super) fn expand_deferred_par(&mut self, d_nr: u32, bindings: &[(u32, Type)]) {
        let marker = self.data.made_nr(crate::parser::collections::PAR_MARKER_FN);
        if marker == u32::MAX || self.par_deferred.is_empty() {
            return;
        }
        // Collect first — re-lowering needs `&mut self` while the walk holds the IR.
        let mut sites: Vec<(usize, Vec<Value>)> = Vec::new();
        self.data.body(d_nr).code.walk(&mut |v| {
            if let Value::Call(d, args) = v
                && *d == marker
                && let Some(Value::Int(id)) = args.first().map(Value::unspan)
                && let Ok(id) = usize::try_from(*id)
                && id < self.par_deferred.len()
                && !sites.iter().any(|(seen, _)| *seen == id)
            {
                sites.push((id, args.clone()));
            }
        });
        if sites.is_empty() {
            return;
        }
        // Instantiate the workers BEFORE the context swap below: instantiation parses
        // against `self.vars` / `self.context` and must see the ordinary ones, not this
        // monomorph's (the same ordering `instantiate_nested_generics` keeps).
        let mut plans: Vec<(usize, Vec<Value>, u32, Type, Type, Vec<Type>)> = Vec::new();
        for (id, args) in sites {
            let (worker, ret_type, elem_tp, extra_types) =
                self.resolve_deferred_par_worker(d_nr, id, bindings);
            let (worker, ret_type) = self.par_worker_value(worker, ret_type);
            plans.push((id, args, worker, ret_type, elem_tp, extra_types));
        }
        // Now the monomorph's frame: the lowering creates its own index / length / result
        // variables, and they belong to the function the code lands in.
        let saved_ctx = self.context;
        std::mem::swap(
            &mut self.vars,
            &mut self.data.bodies[d_nr as usize].variables,
        );
        self.context = d_nr;
        let before_work: std::collections::HashSet<u16> =
            self.vars.work_texts().into_iter().collect();
        let mut built: Vec<(usize, Value)> = Vec::new();
        for (id, args, worker, ret_type, elem_tp, extra_types) in plans {
            let plan = self.par_deferred[id].clone();
            let return_size = self.par_return_size(&ret_type, worker);
            let elem_size = self.par_elem_size(&elem_tp);
            let mut it = args.into_iter().skip(1);
            let (Some(body), Some(vec_expr), Some(threads_expr), Some(fill)) =
                (it.next(), it.next(), it.next(), it.next())
            else {
                continue;
            };
            let extra_args: Vec<Value> = it.collect();
            self.par_replay_body = Some((body, plan.count));
            let mut out = Value::Null;
            self.build_parallel_for_ir(
                &mut out,
                &plan.result_name,
                worker,
                &ret_type,
                elem_size,
                return_size,
                &vec_expr,
                threads_expr,
                fill,
                plan.loop_nr,
                extra_args,
                extra_types,
                plan.elem_var,
                &elem_tp,
            );
            self.par_replay_body = None;
            self.wrap_value_text_dest(&mut out);
            built.push((id, out));
        }
        let new_work: Vec<u16> = self
            .vars
            .work_texts()
            .into_iter()
            .filter(|wt| !before_work.contains(wt))
            .collect();
        std::mem::swap(
            &mut self.vars,
            &mut self.data.bodies[d_nr as usize].variables,
        );
        self.context = saved_ctx;
        let mut code = std::mem::replace(&mut self.data.bodies[d_nr as usize].code, Value::Null);
        code.map_nodes(&mut |v| {
            if let Value::Call(d, args) = v
                && *d == marker
                && let Some(Value::Int(id)) = args.first().map(Value::unspan)
                && let Ok(id) = usize::try_from(*id)
                && let Some((_, lowered)) = built.iter().find(|(b, _)| *b == id)
            {
                *v = lowered.clone();
            }
        });
        if let Value::Block(bl) = &mut code {
            for wt in new_work {
                bl.operators
                    .insert(0, v_set(wt, Value::Text(String::new())));
            }
        }
        self.data.bodies[d_nr as usize].code = code;
    }

    /// loft#1023 — re-derive every monomorph that was built from a template's PASS-1 body.
    ///
    /// The second pass re-parses the file in source order, so a call instantiates a generic
    /// declared BELOW it before that template's own pass-2 body has been produced.  The
    /// monomorph then keeps whatever pass 1 left, and anything a construct emits only on
    /// the second pass is missing from it.  Declaration order is not supposed to matter —
    /// the two-pass parser exists so a function may be used before it is written — so this
    /// runs where every template body finally exists and derives the bodies again.
    ///
    /// Re-deriving reaches further generics (a template body that calls another one), and
    /// those are stale for the same reason, so it drains to a fixpoint.  Bounded because a
    /// re-derived monomorph is never recorded again.
    /// `@FR-R-TailSelf` (@C155) — the warning the template could not decide: whether a frame
    /// can be reused depends on the type arguments (a text passed through only as itself, a
    /// record result delivered), so it is asked of EACH instance once its body is final — at
    /// instantiation, and again when a stale instance is rebuilt.  The self-call names the
    /// instance, or still the template when the nested calls have not been renamed yet; both
    /// are read.  The same predicate as `definitions.rs` and the pass.
    fn warn_instance_tail(&mut self, d_nr: u32, g_nr: u32, bindings: &[(u32, Type)]) {
        if self.first_pass || crate::tail_frame::off() || !crate::keys::tail_warn_enabled() {
            return;
        }
        self.data.tail_self_admitted.remove(&d_nr);
        // An instance at type variables never runs, so it has no tail call to make a jump.
        if self.data.is_placeholder_instance(d_nr) {
            return;
        }
        let def = &self.data.definitions[d_nr as usize];
        let def_body = &self.data.bodies[d_nr as usize];
        let (d_self, calls) = {
            let own = crate::tail_frame::tail_calls(
                &def_body.code,
                d_nr,
                &def_body.variables,
                &self.data,
            );
            if own.is_empty() {
                (
                    g_nr,
                    crate::tail_frame::tail_calls(
                        &def_body.code,
                        g_nr,
                        &def_body.variables,
                        &self.data,
                    ),
                )
            } else {
                (d_nr, own)
            }
        };
        if std::env::var_os("LOFT_TRACE_TAIL_SELF").is_some() {
            eprintln!(
                "tail-rule: instance {} — {} tail call(s)",
                self.data.def(d_nr).name(),
                calls.len()
            );
        }
        let Some(call) = calls.into_iter().next() else {
            return;
        };
        let Err(why) = crate::tail_frame::admit_frame(
            &def_body.variables,
            def.returned(),
            &def_body.code,
            &self.data,
            &crate::tail_frame::declared_params(def),
            d_self,
        ) else {
            // Admitted: the pass must find this tail call again in the lowered body.
            self.data.tail_self_admitted.insert(d_nr);
            return;
        };
        let name = self
            .data
            .def(g_nr)
            .name()
            .trim_start_matches("n_")
            .to_string();
        let shown: Vec<String> = bindings
            .iter()
            .filter(|(_, t)| !t.is_stored_element_rule())
            .map(|(_, t)| t.source_name(&self.data))
            .collect();
        let msg = format!(
            "`{name}<{}>` calls itself in tail position, but this call stays an ordinary call, \
             which a development build stops at 10 000 frames: {why}.  Write the recursion as a loop (`while`), or \
             keep that value outside the frame",
            shown.join(", ")
        );
        let level = crate::diagnostics::Level::Warning;
        match call.at {
            Some(pos) => {
                diagnostic_at!(
                    self.lexer,
                    &pos,
                    level,
                    code = "tail-call-not-jumped",
                    "{msg}"
                )
            }
            None => diagnostic!(self.lexer, level, code = "tail-call-not-jumped", "{msg}"),
        }
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: format!(
                "keep it an ordinary call on purpose: bind its value first, `r = {name}(…); r`"
            ),
            condition: Some(
                "the recursion stays well under 10 000 frames for every input it is given"
                    .to_string(),
            ),
            edit: None,
            concept: "functions",
            concept_ref: "@F16",
        });
    }

    pub(super) fn rebuild_stale_monomorphs(&mut self) {
        let mut rounds = 0;
        while !self.stale_monomorphs.is_empty() && rounds < 16 {
            rounds += 1;
            for (d_nr, g_nr, bindings) in std::mem::take(&mut self.stale_monomorphs) {
                let tmpl_code = self.data.bodies[g_nr as usize].code.clone();
                if tmpl_code == Value::Null {
                    continue;
                }
                // (Every file is read by now: the instance is built again as it was the first
                // time, in the file that asked for it.)
                let home = self.data.def(d_nr).source;
                let here = std::mem::replace(&mut self.data.source, home);
                let tmpl_vars = self.data.bodies[g_nr as usize].variables.clone();
                let mut code = tmpl_code;
                code = self.substitute_bindings_in_value(code, &bindings, &tmpl_vars);
                self.fill_monomorph_body(d_nr, g_nr, code, &tmpl_vars, &bindings);
                self.pass2_bodies.insert(d_nr);
                self.data.rows.walked.insert((self.first_pass, d_nr));
                self.derive_monomorph_return_deps(d_nr, g_nr);
                // The body is fresh, so every call it makes to ANOTHER generic has to be
                // retargeted at that one's monomorph again.
                self.instantiate_nested_generics(d_nr, &bindings);
                self.lower_monomorph_place_calls(d_nr);
                self.derive_monomorph_return_deps(d_nr, g_nr);
                // loft#2179 — and the refilled body copies its parameter returns again: the
                // deps kept from the first instantiation still say fresh.
                self.copy_param_returns_of_fresh_instance(d_nr);
                // And the text-return promotion has to be asked again: the first
                // instantiation asked it of the pass-1 body, whose tail call still named
                // the nested TEMPLATE (`-> S?` — not text, so nothing to promote), and the
                // re-derived body is what the program runs.  Only where the first pass
                // promoted nothing — a second hidden buffer would move the ABI (loft#1357).
                if self.data.def(d_nr).text_work_buffers() == 0 {
                    if crate::env_once!(std::env::var_os("LOFT_DBG_ACC").is_some()) {
                        eprintln!(
                            "[acc-mono] re-derived stale monomorph {}",
                            self.data.def(d_nr).name()
                        );
                    }
                    self.promote_monomorph_text_return(d_nr);
                }
                self.warn_instance_tail(d_nr, g_nr, &bindings);
                self.data.source = here;
            }
        }
        self.complete_unbuffered_calls();
    }

    /// `@FR-F-ParamRef` / `@FR-G-Mono` — settle every `&` link whose referent type named a
    /// template type variable once the monomorph knows the concrete type:
    /// * a record-backed `&T` at a tuple `T = (…)` takes the `__tuple<…>` record carrier its
    ///   concrete `&(…)` twin uses (`@FR-T-Ref-Rep`), unboxing reads from an owned copy and
    ///   writing whole tuples through `ref_tuple_write`;
    /// * a template `materialized_amp_field` copy emitted while `T` was a record placeholder is
    ///   kept for records, an `OpReplaceKeyed` into the place for keyed collections, lowered
    ///   to `OpClearVector` + `OpAppendVector` for vectors, and unwrapped for scalars and `text`.
    pub(super) fn settle_parametric_amp_links(
        &mut self,
        code: &mut Value,
        tmpl_vars: &Function,
        bindings: &[(u32, Type)],
    ) {
        let holders: Vec<u32> = bindings.iter().map(|(h, _)| *h).collect();
        let amp_tv_vars: Vec<u16> = (0..self.vars.count())
            .filter(|&v| {
                (v as usize) < tmpl_vars.count() as usize
                    && matches!(
                        tmpl_vars.tp(v).base(),
                        Type::RefVar(inner) if holders.iter().any(|h| inner.contains_def(*h))
                    )
            })
            .collect();
        if amp_tv_vars.is_empty() {
            return;
        }
        let first_var = self.vars.count();
        let mut tuple_amp_vars: Vec<(u16, u32, Vec<Type>)> = Vec::new();
        for &v in &amp_tv_vars {
            if let Type::RefVar(inner) = self.vars.tp(v).base().clone()
                && let Type::Tuple(elems) = inner.base().clone()
                && crate::data::ref_tuple_is_record(&elems)
            {
                let synth = self.data.tuple_def(&mut self.lexer, &elems);
                if synth != u32::MAX {
                    crate::typedef::lay_out_late(&mut self.data, &mut self.database, synth);
                    self.vars.set_type(
                        v,
                        Type::RefVar(Box::new(Type::Reference(synth, Deps::none()))),
                    );
                    tuple_amp_vars.push((v, synth, elems));
                }
            }
        }
        let mut dropped: Vec<u16> = Vec::new();
        let copy_d = self.data.def_nr("OpCopyRecord");
        if !tuple_amp_vars.is_empty() {
            self.unbox_tuple_amp_reads(code, &tuple_amp_vars, copy_d, &mut dropped);
        }
        self.settle_amp_link_sets(code, &amp_tv_vars, &tuple_amp_vars, copy_d, &mut dropped);
        if !dropped.is_empty()
            && let Value::Block(bl) = code
        {
            bl.operators.retain(|op| {
                if let Value::Set(w, rhs) = op.unspan()
                    && matches!(rhs.unspan(), Value::Null)
                    && dropped.contains(w)
                {
                    return false;
                }
                true
            });
        }
        for r in first_var..self.vars.count() {
            if self.work_ref_takes_preamble(r) {
                self.set_call_refs.push(r);
            }
        }
    }

    fn peel_amp_materialise(rhs: &Value, copy_d: u32) -> Option<(u16, Value)> {
        let Value::Block(bl) = rhs.unspan() else {
            return None;
        };
        if bl.name != "materialized_amp_field" {
            return None;
        }
        // A `T?` source is held first where reading it twice would run it twice, and copied only
        // where it is there.
        let held = match bl.operators.as_slice() {
            [first, _, _, _] => match first.unspan() {
                Value::Set(h, view) if !matches!(view.unspan(), Value::Null) => Some((h, view)),
                _ => None,
            },
            _ => None,
        };
        let copy = bl.operators.iter().find_map(|op| match op.unspan() {
            Value::If(_, _, fill) => match fill.unspan() {
                Value::Block(f) if f.name == "materialized_amp_fill" => f.operators.last(),
                _ => None,
            },
            Value::Call(d, _) if *d == copy_d => Some(op),
            _ => None,
        })?;
        let Value::Call(d, args) = copy.unspan() else {
            return None;
        };
        if *d != copy_d || args.len() != 3 {
            return None;
        }
        let Some(Value::Var(w)) = bl.operators.last().map(Value::unspan) else {
            return None;
        };
        if let (Some((h, view)), Value::Var(read)) = (held, args[0].unspan())
            && h == read
        {
            return Some((*w, (**view).clone()));
        }
        Some((*w, args[0].clone()))
    }

    fn unbox_tuple_amp_reads(
        &mut self,
        node: &mut Value,
        tuple_amp_vars: &[(u16, u32, Vec<Type>)],
        copy_d: u32,
        dropped: &mut Vec<u16>,
    ) {
        match node {
            Value::Span(b) => self.unbox_tuple_amp_reads(&mut b.1, tuple_amp_vars, copy_d, dropped),
            Value::Set(lhs, rhs) => {
                if tuple_amp_vars.iter().any(|(tv, _, _)| tv == lhs)
                    && let Some((w, view)) = Self::peel_amp_materialise(rhs, copy_d)
                {
                    dropped.push(w);
                    **rhs = view;
                }
                self.unbox_tuple_amp_reads(rhs, tuple_amp_vars, copy_d, dropped);
                let had = self.vars.tp(*lhs).clone();
                if let Type::Tuple(dst_elems) = had.base()
                    && matches!(rhs.unspan(), Value::Block(b) if b.name == "tuple_unbox")
                {
                    let whole = Type::Tuple(Self::unboxed_member_types(rhs, dst_elems));
                    // (`@FR-L-Null` — a name that may hold no tuple keeps its `?`.)
                    let whole = if had.is_optional() {
                        Type::optional(whole)
                    } else {
                        whole
                    };
                    self.vars.set_type(*lhs, whole);
                }
            }
            Value::Call(callee, args) => {
                if (*callee as usize) < self.data.definitions.len()
                    && matches!(self.data.def(*callee).name(), "OpCreateStack" | "OpVarRef")
                {
                    return;
                }
                for (idx, arg) in args.iter_mut().enumerate() {
                    let forwards_amp = matches!(arg.unspan(), Value::Var(_))
                        && (*callee as usize) < self.data.definitions.len()
                        && self
                            .data
                            .def(*callee)
                            .attributes
                            .get(idx)
                            .is_some_and(|a| matches!(a.typedef.base(), Type::RefVar(_)));
                    if !forwards_amp {
                        self.unbox_tuple_amp_reads(arg, tuple_amp_vars, copy_d, dropped);
                    }
                }
            }
            Value::Var(v) => {
                if let Some((_, synth, elems)) = tuple_amp_vars.iter().find(|(tv, _, _)| tv == v) {
                    let v = *v;
                    let synth = *synth;
                    let elems = elems.clone();
                    let rec_tp = Type::Reference(synth, Deps::none());
                    let kt = i32::from(self.data.def(synth).known_type());
                    let copy_w = self.vars.work_refs(&rec_tp, &mut self.lexer);
                    let copied = crate::data::v_block(
                        vec![
                            self.cl("OpDatabase", &[Value::Var(copy_w), Value::Int(kt)]),
                            self.cl(
                                "OpCopyRecord",
                                &[Value::Var(v), Value::Var(copy_w), Value::Int(kt)],
                            ),
                            Value::Var(copy_w),
                        ],
                        Type::Reference(synth, Deps::frame1(copy_w)),
                        "tuple_amp_copy",
                    );
                    *node = self.unbox_tuple_from_dbref(copied, &elems);
                }
            }
            _ => node.for_each_child_mut(&mut |c| {
                self.unbox_tuple_amp_reads(c, tuple_amp_vars, copy_d, dropped);
            }),
        }
    }

    fn settle_amp_link_sets(
        &mut self,
        node: &mut Value,
        amp_tv_vars: &[u16],
        tuple_amp_vars: &[(u16, u32, Vec<Type>)],
        copy_d: u32,
        dropped: &mut Vec<u16>,
    ) {
        node.for_each_child_mut(&mut |c| {
            self.settle_amp_link_sets(c, amp_tv_vars, tuple_amp_vars, copy_d, dropped);
        });
        let Value::Set(lhs, rhs) = node.unspan_mut() else {
            return;
        };
        let lhs = *lhs;
        if !amp_tv_vars.contains(&lhs) {
            return;
        }
        let peeled = Self::peel_amp_materialise(rhs, copy_d);
        if let Some(&(_, synth, _)) = tuple_amp_vars.iter().find(|(tv, _, _)| *tv == lhs) {
            if let Some((w, view)) = peeled {
                dropped.push(w);
                **rhs = view;
            }
            let rec = Type::Reference(synth, Deps::none());
            if Self::yields_stack_tuple(rhs, &self.data, &self.vars, true) {
                let w_tup = self.vars.work_refs(&rec, &mut self.lexer);
                let kt = self.data.def(synth).known_type();
                let mut built = std::mem::replace(rhs.as_mut(), Value::Null);
                self.rewrite_tail_tuple_with_work_ref(synth, kt, w_tup, &mut built);
                let copy = self.copy_ref(&Value::Var(lhs), &Value::Var(w_tup), &rec);
                *node = crate::data::v_block(vec![built, copy], Type::Void, "ref_tuple_write");
            } else {
                let built = std::mem::replace(rhs.as_mut(), Value::Null);
                *node = self.copy_ref(&Value::Var(lhs), &built, &rec);
            }
            return;
        }
        let Type::RefVar(inner) = self.vars.tp(lhs).base().clone() else {
            return;
        };
        match inner.base() {
            Type::Reference(_, _) | Type::Enum(_, true, _) => {}
            Type::Vector(elm, _) => {
                if let Some((w, view)) = peeled {
                    dropped.push(w);
                    **rhs = view;
                }
                if matches!(rhs.unspan(), Value::Var(r) if *r == lhs) {
                    *node = Value::Insert(Vec::new());
                } else {
                    let elm = (**elm).clone();
                    let rec_tp = self.append_elem_tp(&elm);
                    let dep_free_tp = Type::Vector(Box::new(elm.clone()), Deps::none());
                    let tmp = self.create_unique("_refvec_rhs", &dep_free_tp);
                    self.vars.defined(tmp);
                    let src = std::mem::replace(rhs.as_mut(), Value::Null);
                    let clear = self.cl("OpClearVector", &[Value::Var(lhs)]);
                    // As the concrete `&vector<T>?` write: a nullable place takes an absence.
                    let fill = if Self::nullable_place(&inner) {
                        "OpReplaceVector"
                    } else {
                        "OpAppendVector"
                    };
                    let write = Value::Insert(vec![
                        v_set(tmp, Value::Null),
                        self.cl(
                            "OpReplaceVector",
                            &[Value::Var(tmp), src, Value::Int(rec_tp)],
                        ),
                        clear,
                        self.cl(
                            fill,
                            &[Value::Var(lhs), Value::Var(tmp), Value::Int(rec_tp)],
                        ),
                    ]);
                    *node = write;
                }
            }
            other if crate::parser::vectors::is_keyed(other) => {
                if let Some((w, view)) = peeled {
                    if self.vars.is_argument(lhs)
                        && let Some(kt) = self.keyed_known_type(&inner.without_deps())
                    {
                        // `@FR-F-ParamRef` — a whole write through a `&` keyed parameter fills
                        // the place it names, as its concrete `&hash<…>` twin's does
                        // (`Parser::keyed_place`).
                        dropped.push(w);
                        *node = self.cl(
                            "OpReplaceKeyed",
                            &[view, Value::Var(lhs), Value::Int(i32::from(kt))],
                        );
                    } else {
                        dropped.push(w);
                        **rhs = view;
                    }
                }
            }
            _ => {
                if let Some((w, view)) = peeled {
                    dropped.push(w);
                    **rhs = view;
                }
            }
        }
    }
}

/// The copy of a template lambda instance's exits into its return buffer
/// ([`Parser::lambda_instance_delivers`]).
struct Delivery {
    buf: u16,
    clear: u32,
    append: u32,
    /// `OpReplaceVector`, which a `vector<T>?` is copied with: it carries an absent list over, and
    /// an append to a cleared buffer answers an empty one (`@FR-L-Null`).
    replace: Option<u32>,
    distinct: u32,
    elm_tp: i32,
    tp: Type,
}

impl Delivery {
    /// Every `return x` in `op`: its leaves delivered.
    fn returns(&self, data: &crate::data::Data, op: &mut Value) {
        if let Value::Return(x) = op {
            self.leaf(data, x);
            return;
        }
        op.for_each_child_mut(&mut |c| self.returns(data, c));
    }

    /// The leaves of an exit's value: the arms of an `if`, the tail of a block, each copied
    /// into the buffer unless it already answers it.
    fn leaf(&self, data: &crate::data::Data, v: &mut Value) {
        if Parser::written_null(data, v) {
            return;
        }
        match v {
            Value::Return(_) => {}
            Value::Var(b) if *b == self.buf => {}
            Value::Span(s) => self.leaf(data, &mut s.1),
            Value::If(_, t, f) => {
                self.leaf(data, t);
                self.leaf(data, f);
            }
            Value::Block(bl) => {
                if let Some(last) = bl.operators.last_mut() {
                    self.leaf(data, last);
                }
            }
            Value::Insert(items) => {
                if let Some(last) = items.last_mut() {
                    self.leaf(data, last);
                }
            }
            // A call that answers through a return buffer of its own delivers into the one it
            // is handed: it is handed this one, as the twin's rename of its buffer onto the
            // call's does, and nothing is copied (a copy would read the buffer it just cleared).
            Value::Call(d, args)
                if let Some(i) = data.def(*d).hidden_return_buffer_attr()
                    && matches!(args.get(i), Some(Value::Var(_))) =>
            {
                args[i] = Value::Var(self.buf);
            }
            _ => {
                let x = std::mem::replace(v, Value::Null);
                let src = if let Value::Var(s) = x.unspan() {
                    Some(*s)
                } else {
                    None
                };
                let buf = Value::Var(self.buf);
                let copy = vec![buf.clone(), x, Value::Int(self.elm_tp)];
                let fill = match self.replace {
                    Some(replace) => vec![Value::Call(replace, copy)],
                    None => vec![
                        Value::Call(self.clear, vec![buf.clone()]),
                        Value::Call(self.append, copy),
                    ],
                };
                let mut ops = match src {
                    Some(s) => vec![crate::data::v_if(
                        Value::Call(self.distinct, vec![Value::Var(s), buf.clone()]),
                        Value::Insert(fill),
                        Value::Null,
                    )],
                    None => fill,
                };
                ops.push(buf);
                *v = crate::data::v_block(ops, self.tp.clone(), "one_buffer_vec_copy");
            }
        }
    }
}

/// How a template lambda's instance copies a collection it answers into a local of its own
/// ([`Parser::lambda_instance_returns_own`]).
#[derive(Clone, Copy)]
enum CollectionCopy {
    /// `OpAppendVector(dest, src, elm)` into a fresh vector.
    Append(u32, i32),
    /// `OpReplaceKeyed(src, dest, kt)` into a fresh keyed collection.
    Keyed(u32, i32),
}
