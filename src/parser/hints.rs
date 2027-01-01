// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! The expected-type hints a parse hands DOWN into an expression (`⇐`, `@FR-T-Chk`): the
//! element type a vector literal builds with, the enum a bare variant belongs to, the lambda
//! parameter types a call seeds, the tuple shape a push carries, the struct a format string
//! builds — and whether a constant may be handed to a parameter at all (C124).

use super::{ConstHandOff, DefType, Level, Parser, Type, Value, diagnostic_format};

impl Parser {
    /// canonical entry point for building a vector
    /// database type from a content `Type`.  Resolves the element id
    /// through `Data::vector_element_type` (the single derivation of
    /// that fact — narrow leaf, nested vector, or plain `known_type`;
    /// shared with `typedef.rs::fill_database` for struct fields).
    /// Falls back to the default `integer` slot (0) when the content
    /// has no registered type yet.  Every `database.vector(...)` call
    /// in `src/parser/` should route through this helper so locals,
    /// parameters, returns, and literals get the same narrow storage
    /// that struct fields get via fill_database.
    pub(crate) fn vector_of(&mut self, content: &Type) -> u16 {
        if let Some(elem) = self.data.vector_element_type(content, &mut self.database) {
            return self.database.vector(elem);
        }
        let c_nr = self.data.type_elm(content);
        if c_nr == u32::MAX {
            return self.database.vector(u16::MAX);
        }
        let c_tp = self.data.def(c_nr).known_type();
        // Known_type may be unset for forward references; fall back to
        // the default integer slot (0) so the vector type still
        // registers correctly.  The content's own fill pass will
        // update once it runs.
        //
        // EXCEPT inside a generic template: there the unresolved content is
        // the type VARIABLE, which never fills.  Registering the placeholder
        // `vector<integer>` row from the template's parse SHIFTS the runtime
        // type table for everything registered after it, silently breaking
        // the layout-coincident derivations downstream (#483 — a stdlib
        // generic made an unrelated nested-vector literal read garbage).
        // Bake the MAX sentinel without registering anything; the
        // instantiation fixups re-derive the concrete ids.
        if c_tp == u16::MAX
            && self.context != u32::MAX
            && self.data.def_type(self.context) == DefType::Generic
        {
            return u16::MAX;
        }
        let resolved = if c_tp == u16::MAX { 0 } else { c_tp };
        self.database.vector(resolved)
    }

    /// Element storage type id passed as the `tp` argument to `OpAppendVector` /
    /// `vector_add` for a vector whose element type is `content`.
    ///
    /// Routes through `Data::vector_element_type` (falling back to `vector_of`) so narrow
    /// integer aliases (`u8`/`i16`/`i32`) keep their packed 1-/2-/4-byte stride instead of
    /// widening to 8-byte `integer`.
    pub(crate) fn append_elem_tp(&mut self, content: &Type) -> i32 {
        // `Data::vector_element_type` derives every element shape uniformly: a nested
        // vector (`content` is itself a vector) resolves to the inner vector's 4-byte
        // handle database type rather than the outer container's `vector_of(content)`.
        // Unresolved elements such as template type variables return `u16::MAX` ("no such
        // type") instead of indexing the schema; monomorphisation re-queries with the
        // concrete element type.
        i32::from(
            self.data
                .vector_element_type(content, &mut self.database)
                .unwrap_or_else(|| {
                    let vec_tp = self.vector_of(content);
                    if vec_tp == u16::MAX {
                        u16::MAX
                    } else {
                        self.database.content(vec_tp)
                    }
                }),
        )
    }

    /// Get an iterator.
    /// The iterable expression is in *code.
    /// Creating the iterator will be in *code afterward.
    /// Return the next expression; with `Value::None` the iterator creation was impossible.
    /// Expected function type for a short-form lambda (`|x| {…}`) — the `⇐` push
    /// ([`Self::expected`]) filtered to `Type::Function` (D1: one channel, not four).
    ///
    /// Read through `base()`, so a nullable expectation (`Optional(fn(…) -> R)`)
    /// still names the parameter types. Nullability is about whether the SLOT may be
    /// absent; it says nothing about the signature a value in it would have, and a
    /// hint that dropped out on `?` would make the rule depend on it (loft#1067).
    pub(crate) fn lambda_hint(&self) -> Type {
        if matches!(self.expected.base(), Type::Function(..)) {
            self.expected.base().clone()
        } else {
            Type::Unknown(0)
        }
    }

    /// Does a binding of this type NAME the value it was given — a record, a struct-enum or a
    /// collection — rather than hold its own copy, as a scalar and `text` do?  The question
    /// C124 asks of a parameter (`calls.md` F-ParamHeap) and loft#1540 of a closure's capture
    /// (LOFT_LITERALS.md § Closures: a record or collection capture shares the value).  A `&` link is
    /// peeled first; whether the binding IS a link is the caller's separate question.
    pub(crate) fn names_callers_value(tp: &Type) -> bool {
        matches!(
            tp.peel_link().base(),
            Type::Reference(_, _)
                | Type::Enum(_, true, _)
                | Type::Vector(_, _)
                | Type::Sorted(_, _, _)
                | Type::Index(_, _, _)
                | Type::Radix(_, _, _)
                | Type::Trie(_, _, _)
                | Type::Hash(_, _, _)
        )
    }

    /// loft#1540 / C124 — may this value be handed to this parameter?  The one question every
    /// hand-off asks: a value-const value (a `const` parameter or local, a view of one, a read
    /// through a value-const field) reaches a `&` parameter never, and a record or collection
    /// parameter only when that parameter is `const`.  `text` and scalar parameters take their
    /// own copy and are not asked.
    ///
    /// Decided by the SIGNATURE the hand-off names — a declared function's, a function type's
    /// (`fn(const T)`), a builtin callback's — never by the body behind it: what a call means is
    /// judged from the call and the declaration it names (@C121), while a proof that a body does
    /// not write stays an optimisation's to use (@C122).  A `&` parameter is refused as an error
    /// (plan 40's rule 4), and so is a plain one, `const-to-plain-parameter` (@C124): the
    /// warning that rolled it out ended once every shipped library declared its read-only
    /// parameters `const`.  The cure is in the message.
    ///
    /// `@FR-N-Shape` — "is this parameter a `&` link" is a shape question, and a `&τ?` parameter
    /// links exactly as its dense twin does, so it is asked through `base()`.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn report_const_argument(
        &mut self,
        actual: &Value,
        param_tp: &Type,
        param_const: bool,
        at: ConstHandOff<'_>,
    ) {
        if param_const {
            return;
        }
        let is_link = matches!(param_tp.base(), Type::RefVar(_));
        let is_heap = !is_link && Self::names_callers_value(param_tp);
        if !is_link && !is_heap {
            return;
        }
        let Some(place) = self.const_view_place(actual, true) else {
            return;
        };
        // A view names itself and what it views: the author passed `f`, not `ps`.
        let what = match (&at, actual.unspan()) {
            (ConstHandOff::Callback { .. }, _) => format!("the elements of {place}"),
            (_, Value::Var(v)) if self.const_views.contains_key(&(self.context, *v)) => {
                format!("'{}', a view of {place},", self.vars.written_name(*v))
            }
            _ => place,
        };
        let (fix_title, fix_condition) = match at {
            ConstHandOff::Declared { callee, nr, param } => {
                if is_link {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Cannot pass {what} to the `&` parameter {} of `{callee}`, which may \
                         modify it; its value is read-only — pass a local copy, or make the \
                         parameter `const` if `{callee}` only reads it",
                        nr + 1
                    );
                    return;
                }
                let param = param.map_or_else(String::new, |a| format!(" `{a}`"));
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    code = "const-to-plain-parameter",
                    "Cannot pass {what} to parameter {}{param} of `{callee}`, which is not \
                     `const`: its value is read-only, and a plain parameter names the caller's \
                     value — declare the parameter `const` if `{callee}` only reads it, or \
                     pass a local copy",
                    nr + 1
                );
                (
                    format!("declare parameter{param} of `{callee}` `const`"),
                    format!("`{callee}` only reads that parameter"),
                )
            }
            ConstHandOff::FnRef { callee, nr } => {
                let label = callee.map_or_else(
                    || "the called function value".to_string(),
                    |c| format!("the function reference `{c}`"),
                );
                if is_link {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Cannot pass {what} to the `&` parameter {} of {label}, which may modify \
                         it; its value is read-only — pass a local copy, or declare the \
                         parameter `const` in the function type (`fn(const …)`) if every \
                         function it holds only reads it",
                        nr + 1
                    );
                    return;
                }
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    code = "const-to-plain-parameter",
                    "Cannot pass {what} to parameter {} of {label}, whose function type does not \
                     declare it `const`: its value is read-only, and a plain parameter names the \
                     caller's value — declare it `const` in the function type (`fn(const …)`) if \
                     every function it holds only reads it, or pass a local copy",
                    nr + 1
                );
                (
                    format!("declare parameter {} of {label}'s type `const`", nr + 1),
                    format!("every function {label} holds only reads that parameter"),
                )
            }
            ConstHandOff::Callback { builtin, nr } => {
                if is_link {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Cannot pass {what} to `{builtin}`'s callback, whose parameter {} is `&` \
                         and may modify them; their value is read-only — pass a copy of the \
                         collection",
                        nr + 1
                    );
                    return;
                }
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    code = "const-to-plain-parameter",
                    "Cannot pass {what} to `{builtin}`'s callback, whose parameter {} is not \
                     `const`: their value is read-only, and a plain parameter names the caller's \
                     value — declare that parameter `const` if the callback only reads it, or \
                     pass a copy of the collection",
                    nr + 1
                );
                (
                    format!(
                        "declare parameter {} of the callback passed to `{builtin}` `const`",
                        nr + 1
                    ),
                    "the callback only reads that parameter".to_string(),
                )
            }
        };
        // Conditional, and without an edit: whether the callee only reads is the author's to
        // affirm (C124 decides by the signature, not by reading the body for them), and the
        // parameter is usually declared in another place than this hand-off.
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: fix_title,
            condition: Some(fix_condition),
            edit: None,
            concept: "const parameters",
            concept_ref: "@F18",
        });
    }

    /// The library functions that write the list they are called on, and nothing else of the
    /// caller's.
    const WRITES_ITS_LIST: [&'static str; 6] =
        ["clear", "insert", "remove", "reverse", "sort", "sort_by"];

    /// `d_nr` is called with `list` as its first argument: judge the write where it is one of
    /// the library's that make one (`@FR-Cap-Write`).  A generic one is an instance registered
    /// under the caller's source (the `sort` of a list of records), and keeps its template's
    /// position.
    pub(crate) fn note_list_call(&mut self, d_nr: u32, list: &Value, tp: &Type) {
        if !self.in_sandbox || self.first_pass {
            return;
        }
        let Some(callee) = self.list_writer(d_nr) else {
            return;
        };
        self.judge_list_write(callee, list, tp);
    }

    /// The standard-library function `d_nr` is, where it is one that changes the list it is
    /// called on (`WRITES_ITS_LIST`).
    pub(crate) fn list_writer(&self, d_nr: u32) -> Option<&'static str> {
        let def = self.data.def(d_nr);
        let library = def.source == 0 || (def.is_instance() && def.is_stdlib());
        Self::WRITES_ITS_LIST
            .into_iter()
            .find(|n| library && def.original_name() == *n)
    }

    /// `@FR-H-WriteLocked-Static` — the top-level constant whose store `node` names a place in
    /// (`ROWS`, `ROWS[0]!`, the variable of a loop over it, an arm of a choice), or `None`.
    ///
    /// The one question every way to such a place asks: a write (`refuse_constant_write`), a
    /// list method that changes its receiver, `#remove`, and the copy a writing parameter gets.
    /// Fallback (`None`): a plain bind copies and a call answers a value of its own, so a local
    /// and a call's answer lie in no constant.
    /// `LOFT_NO_CONSTANT_PLACE=1` knows only the constant itself and an element read off it.
    pub(crate) fn constant_place(&self, node: &Value) -> Option<String> {
        let wide = || !crate::env_once!(std::env::var_os("LOFT_NO_CONSTANT_PLACE").is_some());
        match node.unspan() {
            Value::Call(d, args) if self.data.def(*d).name() == "OpConstRef" => {
                match args.first().map(Value::unspan) {
                    Some(Value::Int(c)) => Some(self.data.def(*c as u32).original_name()),
                    _ => None,
                }
            }
            Value::Call(_, args) if wide() && self.reads_a_capture_whole(node) => {
                let Some(Value::Int(off)) = args.get(1).map(Value::unspan) else {
                    return None;
                };
                let (name, _) = self.captured_slot(*off)?;
                self.capture_constants.get(&name).cloned()
            }
            Value::Call(d, args) if crate::use_analysis::names_a_place(&self.data, *d) => {
                args.first().and_then(|a| self.constant_place(a))
            }
            Value::Var(v) if wide() => self.constant_loops.get(&(self.context, *v)).cloned(),
            Value::If(_, then, other) if wide() => self
                .constant_place(then)
                .or_else(|| self.constant_place(other)),
            // A discharge (`!`, `?`, `??`) binds its subject to a temporary the tail names; any
            // other block's own locals are the author's, whose binds copied.
            Value::Block(bl) if wide() => {
                let discharge = bl.name == "ncc" || bl.name == "ncr";
                let subject = bl.operators.iter().find_map(|op| match op.unspan() {
                    Value::Set(_, subject) if discharge => self.constant_place(subject),
                    _ => None,
                });
                subject.or_else(|| bl.operators.last().and_then(|t| self.constant_place(t)))
            }
            Value::Insert(ops) if wide() => ops.last().and_then(|t| self.constant_place(t)),
            _ => None,
        }
    }

    /// `@FR-H-WriteLocked-Static` — `view` names places in the constant `source` lies in: a
    /// loop variable over its elements, or the place a compound write binds once.  Asked at every
    /// binding of the two, so a slot a later loop binds again forgets the constant.
    pub(crate) fn mark_constant_view(&mut self, view: u16, source: &Value) {
        if view == u16::MAX {
            return;
        }
        match self.constant_place(source) {
            Some(name) => self.constant_loops.insert((self.context, view), name),
            None => self.constant_loops.remove(&(self.context, view)),
        };
    }

    /// Which of a lambda's captures `ctx` name a place in a constant.  A name bound outside answers
    /// with its own mark, one the enclosing lambda relays with what that lambda received.
    pub(crate) fn enter_capture_constants(
        &mut self,
        ctx: &[(String, Type)],
        outer_vars: &crate::variables::Function,
        outer_context: u32,
    ) {
        let constants = ctx
            .iter()
            .filter_map(|(name, _)| {
                let v = outer_vars.var(crate::variables::VarName::written(name));
                let constant = if v == u16::MAX {
                    self.capture_constants.get(name)
                } else {
                    self.constant_loops.get(&(outer_context, v))
                };
                constant.map(|c| (name.clone(), c.clone()))
            })
            .collect();
        let saved = std::mem::replace(&mut self.capture_constants, constants);
        self.capture_constants_saved.push(saved);
    }

    /// What the walk `iter` of a slice (`v[1..]`) steps through, or `None` for any other source.
    pub(crate) fn slice_source(&self, iter: &Value) -> Option<Value> {
        crate::parser::convert::slice_iter_ivar(iter)
            .and_then(|iv| self.slice_cursors.get(&(self.context, iv)))
            .map(|spec| spec.subject.clone())
    }

    /// [`Self::mark_constant_view`] for a pattern's capture `view`, which names a place in the
    /// subject of the `match`.
    pub(crate) fn mark_capture_view(&mut self, view: u16) {
        let subject = std::mem::replace(&mut self.match_place, Value::Null);
        self.mark_constant_view(view, &subject);
        self.match_place = subject;
    }

    /// `@FR-H-WriteLocked-Static` — refuse a write into the constant `name`, at the cursor.
    pub(crate) fn refuse_constant_write(&mut self, name: &str) {
        diagnostic!(
            self.lexer,
            Level::Error,
            "Cannot modify constant '{name}': a constant is read-only — bind it to a local \
             first (`v = {name}`), which copies, and write through the local"
        );
    }

    /// `@FR-H-WriteLocked-Static` — refuse `NAME = …` and `NAME += …` where `NAME`, the statement
    /// from `start` to the cursor, is a constant whose value stands in its place (a number, a
    /// character, a boolean, an enum value).  A constant with a store of its own is refused by the
    /// place it names ([`Self::constant_place`]), and a text by the text assignment.
    pub(crate) fn refuse_scalar_constant_write(
        &mut self,
        start: &crate::lexer::Position,
        code: &mut Value,
    ) -> bool {
        let Some(op) = ["=", "+=", "-=", "*=", "%=", "/="]
            .into_iter()
            .find(|op| self.lexer.peek_token(op))
        else {
            return false;
        };
        let Some(name) = self.lexer.text_between(start, self.lexer.peek_pos()) else {
            return false;
        };
        let d = self.data.def_nr(&name);
        if d == u32::MAX
            || self.vars.var(crate::variables::VarName::written(&name)) != u16::MAX
            || !matches!(self.data.def_type(d), DefType::Constant)
            || matches!(
                self.data.def(d).returned.base(),
                Type::Text(_) | Type::Vector(..)
            )
            || self.constant_place(code).is_some()
        {
            return false;
        }
        self.lexer.has_token(op);
        if !self.first_pass {
            self.refuse_constant_write(&name);
        }
        let mut value = Value::Null;
        self.expression(&mut value);
        *code = Value::Null;
        true
    }

    /// A library function that writes the vector it is called on, lowered here instead of called:
    /// `insert`, `remove`, `reverse`, `sort`, and the `clear` of a vector whose records others
    /// name.  No argument is bound to its declared `self`, so what the binding asks is asked here,
    /// and every such lowering asks it: may a `const` list be handed to it (`@C124`,
    /// [`Self::report_const_argument`]), and is the list a sandboxed function's to change
    /// (`@FR-Cap-Write`).
    pub(crate) fn note_list_write(&mut self, callee: &str, args: &[Value], types: &[Type]) {
        let (Some(list), Some(tp)) = (args.first(), types.first()) else {
            return;
        };
        if self.first_pass || !matches!(tp.peel_link().base(), Type::Vector(..)) {
            return;
        }
        self.judge_list_write(callee, list, tp);
        if let Some(name) = self.constant_place(list) {
            self.refuse_constant_write(&name);
            return;
        }
        let tp = tp.peel_link();
        self.report_const_argument(
            list,
            tp,
            false,
            ConstHandOff::Declared {
                callee,
                nr: 0,
                param: Some("self"),
            },
        );
    }

    /// May this expected type seed a short lambda's parameter types?
    ///
    /// The one predicate behind every `⇐` push site that can carry a `fn(…)`, so the
    /// answer cannot differ between a call argument, a struct-literal field, a vector
    /// element, a block tail and a parameter default (loft#1067). LOFT.md states the
    /// rule as *the expected type wherever there is one* — this is "wherever".
    /// @PLN165 D3 — is `tp` an INSTANCE of a generic struct (`Box<integer>`)?  A literal of
    /// the template (`Box { … }`) cannot say which instance it builds, so an expected type
    /// that is one tells it — the way an empty `[]` learns its element type.
    pub(crate) fn seeds_instance_hint(&self, tp: &Type) -> bool {
        matches!(tp.base(), Type::Reference(d, _)
            if (*d as usize) < self.data.definitions.len()
                && self.data.def(*d).instance_of != u32::MAX)
    }

    pub(crate) fn seeds_lambda_hint(tp: &Type) -> bool {
        matches!(tp.base(), Type::Function(..))
    }

    /// The tuple type a `⇐` push should carry for `tp` — the one home for the tuple
    /// question on that channel, asked identically at every push site a tuple literal can
    /// stand in: a block tail / `return`, and a call argument (positional and named).
    /// [`Self::seeds_tuple_member_hint`] then answers for each MEMBER once the literal has
    /// the tuple type in hand.
    ///
    /// A member whose PARSE needs the expected type has nothing else to resolve against: a
    /// bare variant (`(Dot, 9)`) has no enum context, and an empty collection literal
    /// (`([], 9)`) has no element type. Both were accepted in a DECLARED LOCAL and refused
    /// one position over, because the local reads its destination from `var_tp` while a
    /// return and an argument have only this channel (loft#1122).
    ///
    /// ⚠ **The notion has two spellings, and a return only ever shows the second.** A
    /// source-level `(τ₁, …, τₙ)` is a `Type::Tuple`; a tuple RETURN is PROMOTED to
    /// `Reference(__tuple<…>)` — the synthetic struct carrying the caller's `__retbuf` ABI
    /// — before the body is parsed, so a matcher that knows only `Type::Tuple` is blind at
    /// exactly the position the defect is about, and is blind SILENTLY (it answers "no
    /// tuple here" and the member parses with nothing). The members come back off the
    /// struct's `tuple_group`, which is element ORDER rather than attribute order.
    ///
    /// Seed the `⇐` expected-type channel for a value LEAVING this function.
    ///
    /// One home for the admission list two spellings of one act share: the block tail /
    /// `return`, and `yield`.  Both hand a value out of the function against a type the
    /// DECLARATION already names, and a literal that cannot say its own shape — an empty
    /// collection literal, a keyed literal (`[K { … }]` is a `vector<K>` wherever it
    /// stands), a bare enum variant, an interpolation target, a lambda whose parameter
    /// types come from context, a tuple member — has no other way to learn it.
    ///
    /// The list grew one `||` per bug at the block tail while `yield` had NO seeding at
    /// all, so a keyed collection yielded as a literal was built as a `vector<T>` and the
    /// consumer received a collection with the wrong length and no keys, on both backends
    /// and with no diagnostic (loft#1130).  The general rule LOFT.md already states is
    /// *the expected type wherever there is one*; the census of this channel's remaining
    /// push sites and their differing admission lists is QUALITY-history.md § B6t.
    pub(crate) fn seed_leaving_value_hint(&mut self, result: &Type) {
        if self.enum_context(result)
            || crate::parser::vectors::is_collection(result)
            || self.interpolation_target(result) != u32::MAX
            || Self::seeds_lambda_hint(result)
            || self.seeds_instance_hint(result)
        {
            self.expected = result.clone();
        } else if let Some(tuple) = self.tuple_hint_type(result) {
            // The tuple hint is the promoted type read BACK to the source spelling, so
            // what reaches the literal is `(τ₁, …, τₙ)` and not the synthetic struct
            // reference the retbuf ABI turned it into.
            self.expected = tuple;
        }
    }

    /// The `⇐` push an ARGUMENT or a parameter DEFAULT makes (`@FR-T-Chk`): which shapes of
    /// the parameter's type reach the value being parsed.  One list for every spelling of
    /// the position — positional or named, free function or method, or the default a caller
    /// omits — because the spelling is not the axis: `f(X)` resolved a bare variant against
    /// the parameter's enum while `f(p: X)`, `h.m(X)` and `fn f(p: B = X)` reported it
    /// ambiguous, and a method argument took no tuple member types (`@FR-T-Chk-Var`).
    pub(crate) fn argument_hint(&self, expected: Type) -> Option<Type> {
        if Self::seeds_lambda_hint(&expected)
            || self.enum_context(&expected)
            || self.seeds_instance_hint(&expected)
            || self.seeds_collection_hint(&expected)
            || self.open_literal_element(&expected).is_some()
            || self.interpolation_target(&expected) != u32::MAX
            // `@FR-W-Lit` — a wide integer parameter in a regime file: a literal past i32
            // handed to it checks at the parameter's width.
            || (self.data.width32()
                && matches!(expected.base(), Type::Integer(s) if s.is_wide()))
        {
            Some(expected)
        } else {
            self.tuple_hint_type(&expected)
        }
    }

    /// Read through `base()`, so a nullable tuple asks what its base asks — whether a slot
    /// may be absent says nothing about what its members are.
    pub(crate) fn tuple_hint_type(&self, tp: &Type) -> Option<Type> {
        match tp.base() {
            Type::Tuple(_) => Some(tp.base().clone()),
            // A tuple whose member names an undefined type has no record behind it: its
            // reference is `u32::MAX`, and the member's own "Undefined type" is the report.
            Type::Reference(d_nr, _) if *d_nr != u32::MAX => {
                let group = self.data.def(*d_nr).tuple_group()?;
                let members: Vec<Type> = group
                    .field_indices
                    .iter()
                    .map(|&f| self.data.attr_type(*d_nr, f as usize))
                    .collect();
                (!members.is_empty()).then_some(Type::Tuple(members))
            }
            _ => None,
        }
    }

    /// Whether a declared tuple member type seeds the expected-type (`⇐`) channel when
    /// parsing the corresponding tuple literal element (loft#1069, loft#1073).
    ///
    /// Any known member type seeds — giving bare enum variants (`(Dot, 9)`), empty
    /// collection literals (`([], 9)`), and lambdas (`(|x| x + 1, 9)`) their expected
    /// context; only `Type::Unknown` has nothing to propagate.
    pub(crate) fn seeds_tuple_member_hint(tp: &Type) -> bool {
        !matches!(tp.base(), Type::Unknown(_))
    }

    /// Expected enum type for a bare value-position variant (`f(Red)`) — `expected`
    /// filtered to enum context.
    pub(crate) fn enum_hint(&self) -> Type {
        if self.enum_context(&self.expected) {
            self.expected.without_deps()
        } else {
            Type::Unknown(0)
        }
    }

    /// Expected `vector<…>` element type for a bare literal — `expected` filtered to a vector
    /// whose element type names no type variable ([`Self::seeds_vector_hint`]).
    pub(crate) fn vector_hint(&self) -> Type {
        if self.seeds_vector_hint(&self.expected) {
            self.expected.without_deps()
        } else {
            Type::Unknown(0)
        }
    }

    /// Expected destination type for an `f#read` (no `(n)`, no `as T`) — the raw `⇐` push,
    /// any shape; the read infers its byte width from it.
    pub(crate) fn read_target_type(&self) -> Type {
        self.expected.without_deps()
    }

    /// @PLN124 — the struct a format string should BUILD rather than render into
    /// text, or `u32::MAX` when the string is ordinary text.
    ///
    /// The TARGET TYPE decides, which is why the hook needs no new syntax:
    /// `q: SqlText = "… {id} …"` and `f("… {id} …")` are the same string, and only
    /// what receives it differs.  Satisfaction is structural — the rule every loft
    /// interface already uses — and `lit` is the whole test: a type that can accept
    /// the author's literal bytes is a type that can be built, and the `hole_*`
    /// methods it goes on to define say which value kinds it takes natively.
    ///
    /// This is a fifth SHAPE read off the one `⇐` channel, beside `lambda_hint` /
    /// `enum_hint` / `vector_hint` / `read_target_type` — not a sixth side-channel.
    ///
    /// Pass-stable: method defs are collected on BOTH parser passes, so both take
    /// the same branch — the same property the `to_text` hook relies on.  That
    /// matters more here than it looks, because taking the branch mints an
    /// accumulator variable, and a mint that fired on only one pass would shift
    /// the name-keyed variable tables underneath every later work variable.
    /// The method `method` of the type `d_nr` by its mangled name, looked up in the source
    /// that DEFINES the type: `def_nr` searches the current source and the stdlib, so a
    /// type imported by name (`use pkg::(T);`, or a type trigger) kept its methods out of
    /// reach of the hooks that ask for them by name — `lit`, `hole_*`, `to_text` — while a
    /// call on it dispatched fine through the receiver.  `u32::MAX` when there is none.
    pub(crate) fn type_method(&self, d_nr: u32, method: &str) -> u32 {
        let def = self.data.def(d_nr);
        let nm = def.name();
        if nm.is_empty() {
            return u32::MAX;
        }
        let mangled = crate::data::Data::mangle_method(nm, method);
        // The key is spelled from the bare name, so either lookup can find the hook of another
        // type of that name (a program's `Material` beside a library's): keep a candidate only
        // when it takes THIS type (`Data::type_hook` is the same rule for the drop and copy hooks).
        let found = self.data.def_nr(&mangled);
        if found != u32::MAX && self.data.hook_takes(found, d_nr) {
            return found;
        }
        let own = self.data.source_nr(def.source, &mangled);
        if own != u32::MAX && self.data.hook_takes(own, d_nr) {
            own
        } else {
            u32::MAX
        }
    }

    /// `@FR-I-Cursor` — the lexer is at `as iterator`: a literal before it is a receiver.
    /// Looked at, not consumed.
    pub(crate) fn as_iterator_follows(&mut self) -> bool {
        if !self.lexer.peek_token("as") {
            return false;
        }
        let link = self.lexer.link();
        self.lexer.has_token("as");
        let it = matches!(&self.lexer.peek().has, crate::lexer::LexItem::Identifier(t) if t == "iterator");
        self.lexer.revert(link);
        it
    }

    /// `@FR-I-Cursor` — does the range END about to be parsed carry `as iterator<…>` at its own
    /// level (`a.. as iterator<T>`, `a..b as iterator<T>`)?  `as` binds tighter than `..`, so
    /// that cast is applied to the end bound alone, never to the range: the writer meant
    /// `(a..b) as iterator<T>`, and the end it leaves behind is a cursor, which only produced
    /// errors naming an operator.  Looked at, not consumed: the scan stops at the end's own
    /// closing token at depth 0 (`{` `}` `)` `]` `;` `,`), and after a bounded number of
    /// tokens.
    pub(crate) fn range_end_casts_to_cursor(&mut self) -> bool {
        // The cast is spelled `as iterator<…>`.  Where the rest of the line holds no
        // `iterator` and a mark that ends the range (`{ ; , ) ] }`), nothing ahead can be
        // that cast, and the scan's link — which records every token it reads — is not taken.
        // A range whose end runs past its line is scanned.
        let at = self.lexer.peek().position;
        if let Some(line) = self.lexer.source_line(&at) {
            let col = (at.pos as usize).saturating_sub(1);
            let rest = line.char_indices().nth(col).map_or("", |(b, _)| &line[b..]);
            if !rest.contains("iterator") && rest.contains(['{', ';', ',', ')', ']', '}']) {
                return false;
            }
        }
        let link = self.lexer.link();
        let mut depth = 0u32;
        let mut found = false;
        for _ in 0..64 {
            if depth == 0 && self.as_iterator_follows() {
                found = true;
                break;
            }
            if matches!(self.lexer.peek().has, crate::lexer::LexItem::None) {
                break;
            }
            if ["(", "["].iter().any(|t| self.lexer.peek_token(t)) {
                depth += 1;
            } else if [")", "]"].iter().any(|t| self.lexer.peek_token(t)) {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            } else if depth == 0
                && ["{", "}", ";", ","]
                    .iter()
                    .any(|t| self.lexer.peek_token(t))
            {
                break;
            }
            self.lexer.cont();
        }
        self.lexer.revert(link);
        found
    }

    /// `@FR-Slice-Value` — is a text's subscript `rev(a..b)` (no user `rev` in scope)?  Consumes
    /// the `rev( … )` when it is, so the subscript's `]` follows; leaves the lexer untouched
    /// otherwise.
    pub(crate) fn text_rev_subscript(&mut self) -> bool {
        if self
            .vars
            .name_exists(crate::variables::VarName::written("rev"))
            || !matches!(&self.lexer.peek().has, crate::lexer::LexItem::Identifier(t) if t == "rev")
        {
            return false;
        }
        let link = self.lexer.link();
        self.lexer.has_identifier();
        if !self.lexer.has_token("(") {
            self.lexer.revert(link);
            return false;
        }
        let mut from = Value::Null;
        if !self.lexer.peek_token("..") {
            self.expression(&mut from);
        }
        if !self.lexer.has_token("..") {
            self.lexer.revert(link);
            return false;
        }
        self.lexer.has_token("=");
        if !self.lexer.peek_token(")") {
            let mut till = Value::Null;
            self.expression(&mut till);
        }
        self.lexer.token(")");
        true
    }

    /// `@FR-I-Cursor` — the refusal [`Self::range_end_casts_to_cursor`] answers yes to.
    pub(crate) fn refuse_range_end_cast(&mut self) {
        diagnostic!(
            self.lexer,
            Level::Error,
            "`as` binds tighter than `..`, so this casts the range's end alone — put the range in \
             parentheses to make it a cursor: `(a..b) as iterator<T>`, `(a..) as iterator<T>`"
        );
    }

    /// `@FR-I-Cursor` — whether `as iterator` follows after any enclosing `)`.
    pub(crate) fn paren_as_iterator_follows(&mut self) -> bool {
        let link = self.lexer.link();
        while self.lexer.peek_token(")") {
            self.lexer.cont();
        }
        let ok = self.as_iterator_follows();
        self.lexer.revert(link);
        ok
    }

    /// `@FR-I-Cursor`, `@FR-I-Enum` — whether the current identifier (an enum type name) is
    /// followed (after any enclosing `)`) by `as iterator`: looked at, not consumed, so `Ew.Red`
    /// stays variant access.
    pub(crate) fn enum_as_iterator_follows(&mut self) -> bool {
        let link = self.lexer.link();
        self.lexer.has_identifier();
        while self.lexer.peek_token(")") {
            self.lexer.cont();
        }
        let ok = self.as_iterator_follows();
        self.lexer.revert(link);
        ok
    }

    /// `@FR-I-Cursor` — whether `rev(…)` at the lexer is followed (after its matching `)` and any
    /// enclosing `)`) by `as iterator`: looked at, not consumed, so an author-defined `fn rev(…)`
    /// called normally stays a function call.
    pub(crate) fn rev_as_iterator_follows(&mut self) -> bool {
        if !matches!(&self.lexer.peek().has, crate::lexer::LexItem::Identifier(t) if t == "rev") {
            return false;
        }
        let link = self.lexer.link();
        self.lexer.has_identifier();
        if !self.lexer.has_token("(") {
            self.lexer.revert(link);
            return false;
        }
        let mut depth: i32 = 1;
        while depth > 0 {
            if matches!(
                self.lexer.peek().has,
                crate::lexer::LexItem::None | crate::lexer::LexItem::CString(_)
            ) {
                self.lexer.revert(link);
                return false;
            }
            if self.lexer.peek_token("(")
                || self.lexer.peek_token("[")
                || self.lexer.peek_token("{")
            {
                depth += 1;
            } else if self.lexer.peek_token(")")
                || self.lexer.peek_token("]")
                || self.lexer.peek_token("}")
            {
                depth -= 1;
            }
            self.lexer.cont();
        }
        while self.lexer.peek_token(")") {
            self.lexer.cont();
        }
        let ok = self.as_iterator_follows();
        self.lexer.revert(link);
        ok
    }

    /// `@C177`, `(F-Mode)` — a type's own spec, past its field-shaping part, is the DATA
    /// form, `j` or `#j` (JSON, `json` too).
    pub(crate) fn spec_is_data(rest: &str) -> bool {
        crate::parser::radix_for(rest.strip_prefix('#').unwrap_or(rest)) == Some(-1)
    }

    pub(crate) fn interpolation_target(&self, tp: &Type) -> u32 {
        let Type::Reference(d_nr, _) = tp else {
            return u32::MAX;
        };
        if self.data.def_type(*d_nr) != DefType::Struct {
            return u32::MAX;
        }
        if self.type_method(*d_nr, crate::data::Data::LIT_KEY) == u32::MAX {
            return u32::MAX;
        }
        *d_nr
    }
}
