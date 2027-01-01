// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! Conversion between types at a use site (`@FR-T-Sub`): [`Parser::convert`] accepts a
//! value synthesised as one type where another is expected, with its store, condition and
//! admitting faces; [`Parser::cast`] is the explicit `as`; [`Parser::can_convert`] answers the
//! question without emitting anything.

use super::{
    ArmMismatch, Deps, Level, Parser, Position, StoreCtx, Type, Value, diagnostic_format, v_block,
    v_if, v_set,
};

pub(crate) fn slice_iter_ivar(code: &Value) -> Option<u16> {
    let Value::Iter(_, init, _, _) = code.unspan() else {
        return None;
    };
    match init.unspan() {
        Value::Set(iv, _) => Some(*iv),
        Value::Insert(ops) => match ops.last().map(Value::unspan) {
            Some(Value::Set(iv, _)) => Some(*iv),
            _ => None,
        },
        _ => None,
    }
}

impl Parser {
    /// Bring a CONDITION to `boolean` — the `if` / `while` position, where LOFT.md
    /// § Conversions promises the coercion for every type: *"`false` and null are falsy;
    /// an `integer` holding its null, `i64::MIN`, is falsy; every other value is truthy"*.
    ///
    /// Separate from [`convert`](Parser::convert) because the promise is about this
    /// POSITION, not about the pair of types: passing a `vector` where a `boolean`
    /// PARAMETER is declared stays the error it has always been, and that error catches
    /// real mistakes.  Only a condition asks to be read as present-or-absent.
    ///
    /// The heap types register no `OpConv*FromX → Boolean`, so without this the raw
    /// `DbRef` reached the condition.  `--native` emitted `rec != 0` from its own
    /// lowering and obeyed the rule; the interpreter's `GotoFalseWord` read
    /// `*get_stack::<u8>()` — the FIRST BYTE of a twelve-byte pointer.  So `if [1, 2]`
    /// took the ELSE arm on one backend and the THEN arm on the other, a live collection
    /// FIELD read as absent, and the eleven extra bytes on the evaluation stack ran the
    /// next argument off its slot and ended a run in a SIGSEGV.  The type list is the one
    /// [`coalesce_not_null`](Parser::coalesce_not_null) uses, for the same reason.
    pub(crate) fn convert_condition(&mut self, code: &mut Value, tp: &Type) -> bool {
        self.convert_condition_at(code, tp, "a condition", None)
    }

    /// [`convert_condition`](Parser::convert_condition) anchored at the condition's own
    /// start, so the refusal below names the expression and not the `{` after it.
    ///
    /// **A store stays a statement (@C130).**  `if v[9] = 2 { … }` is the C `=`-for-`==`
    /// typo, and it is refused here rather than read as a flag: the expression answers
    /// NOTHING, so there is no value to test.  Nothing is wrong with the pair of types —
    /// the refusal is about the POSITION, as the heap-handle admission above it is.  Without
    /// it the interpreter read a stack byte as the flag, `if x = 5 { … }` then left `x`
    /// holding that byte's neighbours, and `--native` failed in rustc (`expected bool, found
    /// ()`): one program, two drivers disagreeing whether it is a program (measured on
    /// both `if` and `while`).  A `Never` condition (a `return` in it) is not
    /// this case and keeps its own path.
    pub(crate) fn convert_condition_at(
        &mut self,
        code: &mut Value,
        tp: &Type,
        place: &str,
        at: Option<&Position>,
    ) -> bool {
        if matches!(tp.base(), Type::Void) {
            if !self.first_pass {
                let msg = "A condition needs a value, and this expression answers nothing \
                           — write `==` to compare, or move the store to its own line";
                if let Some(at) = at {
                    diagnostic_at!(self.lexer, at, Level::Error, "{msg}");
                } else {
                    diagnostic!(self.lexer, Level::Error, "{msg}");
                }
            }
            return false;
        }
        if self.refuse_truth_of_present(code, tp, place, at) {
            *code = Value::Boolean(false);
            return true;
        }
        // `(Slice-Value)` — a vector slice is a FRESH vector, owed at every position a value
        // is read, and a condition reads one: it is materialised exactly as a bind would
        // (`iterator_as_vector`) and then tested like any vector.  Left an iterator, its
        // `Value::Iter` reached the scopes pass outside the loop its `break` belongs to — an
        // internal compiler error on both backends.
        if let Type::Iterator(elm, ..) = tp.base()
            && Self::slice_shaped(code)
        {
            let vec_tp = Type::Vector(elm.clone(), Deps::none());
            if self.iterator_as_vector(code, tp, &vec_tp).is_some() {
                if !self.first_pass {
                    let not_null = self.coalesce_not_null(&code.clone(), &vec_tp);
                    *code = not_null;
                }
                return true;
            }
        }
        if Self::is_heap_handle(tp) {
            if !self.first_pass {
                let mut not_null = self.coalesce_not_null(&code.clone(), tp.base());
                // `@FR-E-Report` — the test owns the null of the place it asks about.
                Self::silence_tag_test(&mut not_null, &self.data);
                *code = not_null;
            }
            return true;
        }
        // The truth of a number or a text IS its null test (`@FR-E-Truthy`), so it guards the
        // read as `== null` does; a `boolean` is tested for its value and is no guard.
        if !self.first_pass && !matches!(tp.base(), Type::Boolean) {
            Self::silence_guarded(code, &self.data);
        }
        self.convert_admitting(code, tp, &Type::Boolean)
    }

    /// The value-less placeholder an UNTYPED standalone `[]` parses to (`parse_vector`): an
    /// `Insert` of the incoming value, typed by an expected type that was itself unknown.
    pub(crate) fn is_untyped_empty_literal(code: &Value, tp: &Type) -> bool {
        tp.is_unknown()
            && matches!(code.unspan(), Value::Insert(v) if v.len() == 1 && matches!(v[0], Value::Null))
    }

    /// The STORE face of [`convert`](Parser::convert) — @FR-N-Store's home for every store
    /// that converts: `what` names the slot for the diagnostic ("the field", "parameter 2 of
    /// `f`", "the return value"), `at` anchors it (a block tail reports at the tail, not the
    /// `}`), and the rule's two halves are asked inside `convert` where the value meets the
    /// slot: a bare `null` at the entry, a `τ?` at the one arm that peels it.  Returns what
    /// `convert` returns; after a REFUSAL (a narrow width) it returns `true`, because the
    /// refusal has been reported and the caller's generic "cannot assign" would be a second
    /// diagnostic for one store.
    pub(crate) fn convert_store(
        &mut self,
        code: &mut Value,
        is_type: &Type,
        should: &Type,
        what: &str,
        at: Option<&Position>,
    ) -> bool {
        let ctx = StoreCtx {
            what: what.to_string(),
            at: at.copied(),
            never_error: false,
            dense: false,
        };
        self.convert_store_as(code, is_type, should, ctx)
    }

    /// [`convert_store`](Parser::convert_store) into a slot that can never be declared
    /// nullable — a `yield` into its `iterator<τ>` element — so the refusals name only the
    /// cures that compile there.
    pub(crate) fn convert_store_dense(
        &mut self,
        code: &mut Value,
        is_type: &Type,
        should: &Type,
        what: &str,
        at: Option<&Position>,
    ) -> bool {
        let ctx = StoreCtx {
            what: what.to_string(),
            at: at.copied(),
            never_error: false,
            dense: true,
        };
        self.convert_store_as(code, is_type, should, ctx)
    }

    /// [`convert_store`](Parser::convert_store) for a seam that warns at EVERY width — the
    /// collection-literal element (loft#1232) and every seam first covered by @PLN153 phase 3
    /// (a tuple literal's member, an index): where there was silence yesterday an ERROR
    /// today refuses a program that compiled, which the freeze forbids; a warning is the
    /// strict gain, and raising the tier is COMPATIBILITY.md's process.
    pub(crate) fn convert_store_lenient(
        &mut self,
        code: &mut Value,
        is_type: &Type,
        should: &Type,
        what: &str,
        at: Option<&Position>,
    ) -> bool {
        let ctx = StoreCtx {
            what: what.to_string(),
            at: at.copied(),
            never_error: true,
            dense: false,
        };
        self.convert_store_as(code, is_type, should, ctx)
    }

    /// The work-ref that carries a link to a place, for a `&` parameter.
    ///
    /// In a lambda it is numbered apart from the `__ref_N` that hold values: pass 1 reads a
    /// captured record as a local and pass 2 as a place in the closure record, so one pass takes
    /// a carrier where the other links directly.  Counted together, the return buffer behind it
    /// was `__ref_1` on one pass and `__ref_3` on the other.  A link handed over as the member it
    /// names is one more such argument (`hand_over_link`).
    fn link_carrier(&mut self, tp: &Type) -> u16 {
        if std::mem::take(&mut self.link_handed_over) {
            return self.vars.work_refs_p2(tp, &mut self.lexer);
        }
        // A constant of the file is read outside every definition.
        if self.context != u32::MAX
            && self
                .data
                .def(self.context)
                .label()
                .starts_with("n___lambda_")
        {
            self.vars.work_refs_p2(tp, &mut self.lexer)
        } else {
            self.vars.work_refs(tp, &mut self.lexer)
        }
    }

    pub(super) fn convert_store_as(
        &mut self,
        code: &mut Value,
        is_type: &Type,
        should: &Type,
        ctx: StoreCtx,
    ) -> bool {
        // `@FR-D-Json` — `JsonValue` is the one enum with a stated zero: a `null` stored into a
        // dense `JsonValue` place — an element of a literal or an appended one, an element or a
        // field assigned, a field of a literal — holds `JNull`, built as the literal is (as an
        // omitted field's default is, `objects.rs`).  Stored as the plain null, it read back as no
        // variant at all: `kind()` answered "JUnknown" and a `match` on `JNull` fell through.  A
        // `JsonValue?` place keeps its null (D-Opt).
        if *is_type == Type::Null
            && !should.is_optional()
            && let Type::Enum(e, true, _) = should.base()
            && self.data.def(*e).name == "JsonValue"
        {
            let e = *e;
            self.emit_variant_value(e, "JNull", code);
            return true;
        }
        self.store_ctx.push(ctx);
        let accepted = self.convert(code, is_type, should);
        self.store_ctx.pop();
        accepted
    }

    /// The TEST face of [`convert`](Parser::convert): the caller reads a `τ?` as a `τ` (or a
    /// `null` as a value) without STORING it anywhere — a null test (`x != null`, `valid`), a
    /// condition, an overload trial, `&&`/`||` operands — so @FR-N-Store has nothing to say
    /// and is not asked.  Every admitting caller is one of those and is named at its site; a
    /// caller that should admit and does not gets a spurious warning, which the corpus shows.
    pub(crate) fn convert_admitting(
        &mut self,
        code: &mut Value,
        is_type: &Type,
        should: &Type,
    ) -> bool {
        self.admit_unwrap += 1;
        let accepted = self.convert(code, is_type, should);
        self.admit_unwrap -= 1;
        accepted
    }

    /// The JOIN face: a value meets the type of the one beside it — the other arm of an `if` or a
    /// `match`, the left side of a `??`.  Beside a `boolean` it owes the test every reader of one
    /// asks for (`@FR-E-Truthy`), named by `place`; otherwise as [`Parser::convert_admitting`].
    pub(crate) fn convert_joined(
        &mut self,
        code: &mut Value,
        is_type: &Type,
        should: &Type,
        place: &str,
        at: Option<&Position>,
    ) -> bool {
        if matches!(should.peel_link(), Type::Boolean)
            && self.refuse_truth_of_present(code, is_type, place, at)
        {
            *code = Value::Boolean(false);
            return true;
        }
        self.convert_admitting(code, is_type, should)
    }

    /// Is this binding's type a commitment the AUTHOR wrote — an explicit `: τ` annotation,
    /// or a parameter of the signature?  The declared / inferred split the storage rules
    /// turn on (`@FR-N-Decl` keeps a declared slot's type and asks `@FR-N-Store`;
    /// `@FR-N-Join` widens an inferred one), refined past the variable table's own
    /// [`Function::is_declared`](crate::variables::Function::is_declared): a local the
    /// compiler PROMOTED to a hidden out-parameter — the text return buffer `text_return`
    /// hoists, `__work_ret` — carries `argument` too, but its type is the compiler's, not
    /// the author's, so for every rule that reads this split it is still the inferred local
    /// the author wrote.  Read off the definition (the attribute is `hidden`) rather than
    /// declared per hoist site, so a new promotion is covered by existing.
    pub(crate) fn author_declared(&self, var_nr: u16) -> bool {
        if !self.vars.is_declared(var_nr) {
            return false;
        }
        // (A parameter's default is read before its function is recorded: no hidden one yet.)
        if !self.vars.is_argument(var_nr) || self.context == u32::MAX {
            return true;
        }
        let name = self.vars.name(var_nr);
        !self
            .data
            .def(self.context)
            .attributes()
            .iter()
            .any(|a| a.hidden && a.name == name)
    }

    /// The slot the current store names, for @FR-N-Store's wording: the top of the context
    /// stack, or the generic spelling when a bare `convert` stores (lenient, so a seam nobody
    /// has classified yet can only warn).
    pub(super) fn store_slot(&self) -> (String, Option<Position>, bool) {
        match self.store_ctx.last() {
            Some(c) => (c.what.clone(), c.at, c.never_error),
            None => ("a slot".to_string(), None, true),
        }
    }

    /// `(Slice-Value)` — an ITERATOR at a vector-typed position is the fresh vector a bind
    /// would make of it: an argument, a return, a block tail, a struct field's value and a
    /// literal's element take `v[a..b]` exactly as `s = v[a..b]` does, through the same
    /// materialisation, bound to a hidden local and read as a block whose tail is that
    /// local.  Answers the vector type when the pair is that shape — in the FIRST pass the
    /// type alone (a bind's materialisation waits for the second pass the same way), in the
    /// second the rewrite too — and `None` for anything else.  Only a vector slice has the
    /// shape (`Value::Iter` whose step is a block); a keyed range slice is refused at its own
    /// site (`(Slice-KeyedIter)`) and never reaches here.  ONE home: every site that meets an
    /// iterator where it wants a vector asks this, so the coercion cannot differ by site.
    pub(crate) fn iterator_as_vector(
        &mut self,
        code: &mut Value,
        is_type: &Type,
        should: &Type,
    ) -> Option<Type> {
        let (Type::Iterator(elm, ..), Type::Vector(want, _)) = (is_type.base(), should.base())
        else {
            return None;
        };
        if !Self::slice_shaped(code) || !(elm.is_equal(want) || self.can_convert(elm, want)) {
            return None;
        }
        let vec_tp = Type::Vector(elm.clone(), Deps::none());
        if self.first_pass {
            return Some(vec_tp);
        }
        Some(self.materialise_slice_leaves(code, elm, &vec_tp))
    }

    /// `@FR-Slice-Value`, `@FR-I-Cursor` — a vector slice where an `iterator<τ>` is wanted: a
    /// slice is a vector, and a vector is no cursor until `as` makes one of it, so it is refused
    /// as the vector is.  The slice is typed `iterator<τ>` until a position makes a vector of
    /// it, so no comparison of the types can say it; every position that wants a cursor asks
    /// here.  Reported once, the value replaced; a trial (`convert_admitting`) is only told no.
    pub(crate) fn slice_as_cursor(
        &mut self,
        code: &mut Value,
        is_type: &Type,
        should: &Type,
    ) -> bool {
        let (Type::Iterator(elm, ..), Type::Iterator(..)) = (is_type.base(), should.base()) else {
            return false;
        };
        if self.first_pass || !Self::slice_shaped(code) {
            return false;
        }
        if self.admit_unwrap == 0 {
            let got = Type::Vector(elm.clone(), Deps::none()).source_name(&self.data);
            let want = should.base().source_name(&self.data);
            diagnostic!(
                self.lexer,
                Level::Error,
                "expected {want}, got {got}: a slice is a vector, and `v[a..b] as {want}` makes \
                 a cursor over it"
            );
            *code = self.cl("OpNullRefSentinel", &[]);
        }
        true
    }

    /// `@FR-I-Cursor` — a cursor where a vector is wanted, the other half of
    /// [`Self::slice_as_cursor`]: a generator or an `as iterator<τ>` value is a handle, and
    /// read as a vector it answered no element.  The type comparison admits it for the slice's
    /// sake (`can_convert`), so it is told apart by its shape here.
    fn cursor_as_vector(&mut self, code: &mut Value, is_type: &Type, should: &Type) -> bool {
        let (Type::Iterator(elm, ..), Type::Vector(want, _)) = (is_type.base(), should.base())
        else {
            return false;
        };
        if self.first_pass
            || matches!(code.unspan(), Value::Iter(..) | Value::Null)
            || Self::slice_shaped(code)
            || !(elm.is_equal(want) || self.can_convert(elm, want))
        {
            return false;
        }
        if self.admit_unwrap == 0 {
            let got = is_type.base().source_name(&self.data);
            let want = should.base().source_name(&self.data);
            diagnostic!(
                self.lexer,
                Level::Error,
                "expected {want}, got {got}: a cursor is no vector, and `[for x in it {{ x }}]` \
                 collects what it gives"
            );
            *code = self.cl("OpNullRefSentinel", &[]);
        }
        true
    }

    /// Is every VALUE position of `code` a vector slice — the `Value::Iter` a range
    /// subscript builds (its step a block), reached through the arms of an `if` and the
    /// tail of a block?  The shape [`Parser::iterator_as_vector`] materialises.
    pub(crate) fn slice_shaped(code: &Value) -> bool {
        match code.unspan() {
            Value::Iter(_, _, n, _) => matches!(n.as_ref(), Value::Block(_)),
            Value::If(_, a, b) => Self::slice_shaped(a) && Self::slice_shaped(b),
            Value::Block(bl) => bl.operators.last().is_some_and(Self::slice_shaped),
            _ => false,
        }
    }

    /// Is every VALUE position of `code` a VECTOR SLICE, recognised by the step block its
    /// builder names (`"Vector Index"`, `parse_vector_index` and a match's rest capture)?
    /// [`Parser::slice_shaped`] answers the node shape, and a format hole's loop
    /// (`"{for x in v { x }}"`) has that shape too: its step is an `"Iter For"` block, which
    /// the format renders element by element (`(F-Render)`, the format loop), never as a
    /// materialised vector.  Any leaf another builder made answers no, so its own rendering
    /// stays.
    pub(crate) fn vector_slice_marked(code: &Value) -> bool {
        match code.unspan() {
            Value::Iter(_, _, n, _) => {
                matches!(n.as_ref(), Value::Block(bl) if bl.name == "Vector Index")
            }
            Value::If(_, a, b) => Self::vector_slice_marked(a) && Self::vector_slice_marked(b),
            Value::Block(bl) => bl.operators.last().is_some_and(Self::vector_slice_marked),
            _ => false,
        }
    }

    /// Is `code` a vector built in a store of its own: one slice, made a vector by
    /// [`Parser::materialise_slice_leaves`], or a file read?
    pub(super) fn is_built_apart(code: &Value) -> bool {
        match code.unspan() {
            Value::Return(inner) => Self::is_built_apart(inner),
            Value::Block(bl) => matches!(bl.name, "iter_vec" | "reading file"),
            _ => false,
        }
    }

    /// Materialise each slice leaf of `code` (see [`Parser::slice_shaped`]) into a hidden
    /// local read in its place, and retype the blocks and `if`s on the way as the vector.
    ///
    /// Answers the vector type with the borrows of every leaf (`@FR-B-View`): a leaf's hidden
    /// local views the `__vdb` store its materialisation minted, and that store is released by
    /// the `__vdb`, so whatever binds the answer borrows it.  Typed dep-less, the binding owned
    /// the store beside its `__vdb` — two frees of one store.  A shape that carries no leaf
    /// answers the plain `vec_tp`: there is nothing it could borrow.
    pub(super) fn materialise_slice_leaves(
        &mut self,
        code: &mut Value,
        elm: &Type,
        vec_tp: &Type,
    ) -> Type {
        match code {
            Value::Iter(..) => {
                let tmp = self.create_unique("__iter_vec", vec_tp);
                self.vars.defined(tmp);
                let iter_tp = Type::Iterator(
                    Box::new(elm.clone()),
                    Box::new(Type::Null),
                    crate::data::CursorKeeps::NONE,
                );
                let mut mat = code.clone();
                let mut ops = self.snapshot_replaced_local(elm, &mut [&mut mat], false);
                self.materialize_iterator(&mut mat, &iter_tp, &Value::Var(tmp), vec_tp, tmp, "=");
                let tp = if slice_leaf_borrows_off() {
                    vec_tp.clone()
                } else {
                    self.vars.tp(tmp).clone()
                };
                ops.extend([mat, Value::Var(tmp)]);
                *code = v_block(ops, tp.clone(), "iter_vec");
                tp
            }
            Value::If(_, a, b) => {
                let ta = self.materialise_slice_leaves(a, elm, vec_tp);
                let tb = self.materialise_slice_leaves(b, elm, vec_tp);
                match (ta.deps_ref(), tb.deps_ref()) {
                    (Some(da), Some(db)) => vec_tp.with_deps(&da.union(db)),
                    _ => vec_tp.clone(),
                }
            }
            Value::Block(bl) => {
                let tp = match bl.operators.last_mut() {
                    Some(last) => self.materialise_slice_leaves(last, elm, vec_tp),
                    None => vec_tp.clone(),
                };
                bl.result = tp.clone();
                tp
            }
            other => {
                // Only a span wrapper carries a leaf; anything else is not slice-shaped.
                if matches!(other, Value::Span(..)) {
                    self.materialise_slice_leaves(other.unspan_mut(), elm, vec_tp)
                } else {
                    vec_tp.clone()
                }
            }
        }
    }

    /// @PLN219 `@FR-F-ParamRef`, `@FR-B-Ref-Lvalue` — an out-of-line FIELD handed to a `&S`
    /// parameter whose `S` is held out of line: the callee gets a cell of this frame naming the
    /// field ([`crate::keys::SLOT_FIELD_BIT`]), so its whole write is the field write, made when
    /// the callee makes it.  The field is the argument itself (`take_min(t.right)`) or what a
    /// local field link keeps (`n = &t.right; take_min(n)`); the link reads the field again
    /// once the call returns.  `None` for every other argument, which keeps its own path.
    fn slot_cell_argument(&mut self, should: &Type, orig: &Value) -> Option<Value> {
        if self.first_pass {
            // Pass 1 records that the link is handed on, so pass 2 keeps its field.
            if let Value::Var(v) = orig.unspan()
                && self.vars.exists(*v)
                && !self.vars.is_argument(*v)
                && self.data.slot_link_def(should).is_some()
            {
                self.slot_links
                    .note(self.context, *v, self.vars.name(*v))
                    .passed = true;
            }
            return None;
        }
        let d = self.data.slot_link_def(should)?;
        let (field, relink) = match orig.unspan() {
            Value::Var(v) if !self.vars.is_argument(*v) => {
                let (slot, _) = *self.slot_vars.get(&(self.context, *v))?;
                let read = self.cl("OpRefFromChildRec", &[Value::Var(slot)]);
                (Value::Var(slot), Some(v_set(*v, read)))
            }
            Value::Var(_) => return None,
            _ => (self.out_of_line_place(orig)?.0, None),
        };
        let tp = Type::Reference(d, Deps::none());
        let cell = self.vars.work_refs_p2(&tp, &mut self.lexer);
        self.vars.set_skip_free(cell);
        let tag = self.cl("OpSlotTag", &[field]);
        if let Some(relink) = relink {
            self.pending_arg_posts.push(relink);
        }
        Some(Value::Insert(vec![
            v_set(cell, tag),
            self.cl("OpCreateStack", &[Value::Var(cell)]),
        ]))
    }

    /// `@FR-I-Cursor` (L4) — `x as iterator<T>`: a cursor over every source a `for` walks, made
    /// by the stdlib generator that IS that `for` (`default/05_coroutine.loft`), so it steps the
    /// same items in the same order — a vector's elements, a text's characters, a type with
    /// `operator next` (stepped in place: a cursor is a place).  `Some(true)` made, `Some(false)`
    /// refused with its own message, `None` for a cast this is not.
    #[expect(
        clippy::too_many_lines,
        reason = "one arm per source a `for` walks, each building its cursor beside the others"
    )]
    pub(crate) fn cursor_cast(
        &mut self,
        code: &mut Value,
        from: &Type,
        to: &mut Type,
    ) -> Option<bool> {
        let rev_pending = std::mem::take(&mut self.rev_cursor_pending);
        let Type::Iterator(want, _, _) = to.base().clone() else {
            self.pending_range_cursor = None;
            return None;
        };
        if let Some(made) = self.range_cursor_cast(code, to, &want) {
            return Some(made);
        }
        if let Some(made) = self.keyed_cursor_cast(code, from, to, &want, rev_pending) {
            return Some(made);
        }
        if let Some(made) = self.slice_cursor_cast(code, to, &want) {
            return Some(made);
        }
        let mut from_val = from.unrewritten();
        if !matches!(code.unspan(), Value::Iter(..))
            && Self::slice_shaped(code)
            && let Type::Iterator(elm, ..) = from_val.base().clone()
        {
            let vec_want = Type::Vector(elm, crate::data::Deps::none());
            if let Some(vt) = self.iterator_as_vector(code, &from_val, &vec_want) {
                from_val = vt;
            }
        }
        if matches!(code.unspan(), Value::Iter(..)) {
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "this iterator expression is a `for`-loop source, not a cursor — cast a \
                     collection or slice directly (`v[a..b] as {}`)",
                    to.source_name(&self.data)
                );
            }
            *code = Value::Null;
            return Some(false);
        }
        if from_val.is_unknown() || matches!(from_val.base(), Type::Iterator(..)) {
            return None;
        }
        if !rev_pending
            && matches!(from_val.peel_link().base(), Type::Text(_))
            && let Value::Call(d, sub_args) = code.unspan().clone()
            && self.data.def(d).name() == "OpGetTextSub"
            && sub_args.len() == 3
        {
            if !Type::Character.is_equal(&want) && !want.is_unknown() {
                if !self.first_pass {
                    let f = from_val.source_name(&self.data);
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "a `{f}` walks `character`, so its cursor is `iterator<character>`"
                    );
                }
                return Some(false);
            }
            let pos = *self.lexer.peek_pos();
            let arg_types = [
                Type::Text(crate::data::Deps::none()),
                crate::data::I32.clone(),
                crate::data::I32.clone(),
            ];
            let mut made = self.call(
                code,
                u16::MAX,
                "__cursor_text_slice",
                &sub_args,
                &arg_types,
                &[],
                &[pos; 3],
                &pos,
            );
            if matches!(to.base(), Type::Iterator(_, _, k) if k.has(crate::data::CursorKeeps::INDEX))
            {
                made = with_cursor_keep(&made, crate::data::CursorKeeps::INDEX);
            }
            self.convert_cursor_keeps(code, &made, to);
            return Some(true);
        }
        let (name, item) = match from_val.peel_link().base() {
            Type::Vector(e, _) => (
                if rev_pending {
                    "__cursor_vector_rev"
                } else {
                    "__cursor_vector"
                },
                // `@FR-L-Null-Tag` — a cursor yields values: an element stored tagged is `S?`.
                self.element_value_type(e),
            ),
            Type::Text(_) if !rev_pending => ("__cursor_text", Type::Character),
            Type::Reference(..) if !rev_pending => {
                let step = self.cursor_step(&from_val)?;
                (
                    "__cursor_steps",
                    self.data.def(step).returned().base().clone(),
                )
            }
            _ => {
                if rev_pending && !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "rev() on a non-range expression must wrap a sorted, index, or vector collection"
                    );
                    *code = Value::Null;
                    return Some(false);
                }
                return None;
            }
        };
        if !item.is_equal(&want) && !want.is_unknown() {
            if !self.first_pass {
                let f = from_val.source_name(&self.data);
                let i = item.source_name(&self.data);
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "a `{f}` walks `{i}`, so its cursor is `iterator<{i}>`"
                );
            }
            return Some(false);
        }
        let pos = *self.lexer.peek_pos();
        let arg = std::mem::replace(code, Value::Null);
        let arg_for_replace = arg.clone();
        let can_remove = matches!(name, "__cursor_vector" | "__cursor_vector_rev")
            && self.const_view_place(&arg_for_replace, true).is_none();
        // `@FR-R-CursorPlain` — the twin that notes nothing is instantiated beside it, for the
        // pass that picks it where the receiver's type keeps no position.
        if matches!(
            name,
            "__cursor_vector" | "__cursor_vector_rev" | "__cursor_text"
        ) {
            let mut unused = Value::Null;
            self.call(
                &mut unused,
                u16::MAX,
                &format!("{name}_plain"),
                std::slice::from_ref(&arg),
                std::slice::from_ref(&from_val),
                &[],
                &[pos],
                &pos,
            );
        }
        let mut made = self.call(code, u16::MAX, name, &[arg], &[from_val], &[], &[pos], &pos);
        if can_remove {
            made = with_cursor_keep(&made, crate::data::CursorKeeps::REMOVE);
            *to = with_cursor_keep(to, crate::data::CursorKeeps::REMOVE);
        }
        if matches!(
            name,
            "__cursor_vector" | "__cursor_vector_rev" | "__cursor_text"
        ) && matches!(to.base(), Type::Iterator(_, _, k) if k.has(crate::data::CursorKeeps::INDEX))
        {
            made = with_cursor_keep(&made, crate::data::CursorKeeps::INDEX);
        }
        if matches!(name, "__cursor_vector" | "__cursor_vector_rev")
            && let Value::Call(cursor_dnr, _) = code.unspan()
        {
            self.record_cursor_replace(&arg_for_replace, from, *cursor_dnr);
        }
        // A fresh generator: what `to` keeps is kept from here (`@FR-I-Keep`).
        self.convert_cursor_keeps(code, &made, to);
        Some(true)
    }

    /// `@FR-I-Cursor` — `v[a..b] as iterator<T>` (including `rev(v[a..b])`): rewrite the raw slice
    /// `Value::Iter` recorded by `parse_vector_index` into `__cursor_slice(v, from, till,
    /// inclusive, open_end, rev)`.
    fn slice_cursor_cast(&mut self, code: &mut Value, to: &mut Type, want: &Type) -> Option<bool> {
        let ivar = slice_iter_ivar(code)?;
        let spec = self.slice_cursors.remove(&(self.context, ivar))?;
        if !spec.elm_tp.is_equal(want) && !want.is_unknown() && !spec.elm_tp.is_unknown() {
            if !self.first_pass {
                let f = spec.subject_tp.source_name(&self.data);
                let i = spec.elm_tp.source_name(&self.data);
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "a `{f}` walks `{i}`, so its cursor is `iterator<{i}>`"
                );
            }
            *code = Value::Null;
            return Some(false);
        }
        let pos = *self.lexer.peek_pos();
        let subj_for_replace = spec.subject.clone();
        let subj_tp_for_replace = spec.subject_tp.clone();
        let can_remove = self.const_view_place(&subj_for_replace, true).is_none();
        let args = [
            spec.subject,
            spec.from,
            spec.till,
            Value::Boolean(spec.inclusive),
            Value::Boolean(spec.open_end),
            Value::Boolean(spec.rev),
        ];
        let arg_types = [
            spec.subject_tp,
            spec.from_tp,
            spec.till_tp,
            Type::Boolean,
            Type::Boolean,
            Type::Boolean,
        ];
        let positions = [pos; 6];
        let mut made = self.call(
            code,
            u16::MAX,
            "__cursor_slice",
            &args,
            &arg_types,
            &[],
            &positions,
            &pos,
        );
        if can_remove {
            made = with_cursor_keep(&made, crate::data::CursorKeeps::REMOVE);
            *to = with_cursor_keep(to, crate::data::CursorKeeps::REMOVE);
        }
        if matches!(to.base(), Type::Iterator(_, _, k) if k.has(crate::data::CursorKeeps::INDEX)) {
            made = with_cursor_keep(&made, crate::data::CursorKeeps::INDEX);
        }
        if let Value::Call(cursor_dnr, _) = code.unspan() {
            self.record_cursor_replace(&subj_for_replace, &subj_tp_for_replace, *cursor_dnr);
        }
        self.convert_cursor_keeps(code, &made, to);
        Some(true)
    }

    /// `@FR-I-Cursor`, `@FR-I-Resume` — `c as iterator<T>` over a keyed collection: a generator
    /// lambda that IS the `for` over it, `fn(c: <its type>) -> iterator<T> { for e in c { yield
    /// e; } }`, called with `c` — so the cursor walks what the loop walks, resuming by key, and
    /// keeps `#count`, `#break` and `peek` as any generator.  A lambda is made on the first pass
    /// and found on the second, so it is parsed at the same place on both: the first pass also
    /// takes this road where it cannot type the source yet (a struct declared below,
    /// `@FR-F-Order`), and the second uses the lambda only for a keyed source.  `None` for any
    /// other cast.
    fn keyed_cursor_cast(
        &mut self,
        code: &mut Value,
        from: &Type,
        to: &mut Type,
        want: &Type,
        rev_pending: bool,
    ) -> Option<bool> {
        let keyed_item = match from.peel_link().base() {
            Type::Hash(el, _, _)
            | Type::Sorted(el, _, _)
            | Type::Index(el, _, _)
            | Type::Radix(el, _, _)
            | Type::Trie(el, _, _) => Some(Type::Reference(*el, crate::data::Deps::none())),
            _ => None,
        };
        if rev_pending
            && matches!(
                from.peel_link().base(),
                Type::Hash(..) | Type::Radix(..) | Type::Trie(..)
            )
        {
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "rev() on a non-range expression must wrap a sorted, index, or vector collection"
                );
            }
            *code = Value::Null;
            return Some(false);
        }
        let at = *self.lexer.peek_pos();
        let site = (at.file.as_str().to_string(), at.line, at.pos);
        if self.first_pass {
            if keyed_item.is_none() && !from.is_unknown() {
                return None;
            }
            self.cursor_lambda_sites.insert(site);
        } else if !self.cursor_lambda_sites.contains(&site) {
            return None;
        }
        // The lambda yields what the collection walks; a cursor asked of another item is refused
        // below, naming the one to write.
        let d = self.cursor_lambda(
            from.peel_link(),
            keyed_item.as_ref().unwrap_or(want),
            rev_pending,
        );
        let Some(item) = keyed_item else {
            // Pass 1, the source not typed yet; or pass 2, a source that is not keyed after
            // all: the lambda stays unused and the cast is decided as any other.
            return if self.first_pass && d != u32::MAX {
                *code = Value::Call(d, vec![std::mem::replace(code, Value::Null)]);
                Some(true)
            } else {
                None
            };
        };
        if !item.is_equal(want) && !want.is_unknown() {
            if !self.first_pass {
                let f = from.source_name(&self.data);
                let i = item.source_name(&self.data);
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "a `{f}` walks `{i}`, so its cursor is `iterator<{i}>`"
                );
            }
            return Some(false);
        }
        if d == u32::MAX {
            return Some(false);
        }
        let arg = std::mem::replace(code, Value::Null);
        let can_remove = self.const_view_place(&arg, true).is_none();
        if !self.first_pass {
            self.stage_keyed_cursor_lambda_remove(d, from.peel_link());
        }
        let mut made = Type::Iterator(
            Box::new(item),
            Box::new(Type::Null),
            crate::data::CursorKeeps::NONE,
        );
        if can_remove {
            made = with_cursor_keep(&made, crate::data::CursorKeeps::REMOVE);
            *to = with_cursor_keep(to, crate::data::CursorKeeps::REMOVE);
        }
        self.record_cursor_replace(&arg, from, d);
        *code = Value::Call(d, vec![arg]);
        // A fresh generator: what `to` keeps is kept from here (`@FR-I-Keep`).
        self.convert_cursor_keeps(code, &made, to);
        Some(true)
    }

    fn stage_keyed_cursor_lambda_remove(&mut self, d: u32, source: &Type) {
        let op_stage = self.data.def_nr("OpCursorStageKeyedRemove");
        if op_stage == u32::MAX {
            return;
        }
        let Some(&c_var) = self.data.body(d).variables.arguments().first() else {
            return;
        };
        let coll_tp = source.without_deps();
        let coll_db_tp = self.get_type(&coll_tp);
        if coll_db_tp == u16::MAX {
            return;
        }
        let mut code = std::mem::replace(&mut self.data.bodies[d as usize].code, Value::Null);
        inject_keyed_stage_before_yield(&mut code, op_stage, c_var, coll_db_tp);
        self.data.bodies[d as usize].code = code;
    }

    /// The generator lambda [`Self::keyed_cursor_cast`] calls: parsed from its source by a lexer
    /// of its own, its parameter and item types handed to the type parser under the names it
    /// writes (`__cursor_source`, `__cursor_item`) rather than spelled — a library's type need
    /// not be nameable where the cast is.  The definition, or `u32::MAX` when it was not made.
    fn cursor_lambda(&mut self, source: &Type, item: &Type, rev: bool) -> u32 {
        const WALK: &str =
            "(c: __cursor_source) -> iterator<__cursor_item> { for e in c { yield e; } }";
        const WALK_REV: &str =
            "(c: __cursor_source) -> iterator<__cursor_item> { for e in rev(c) { yield e; } }";
        let mut lexer = crate::lexer::Lexer::default();
        lexer.parse_string(if rev { WALK_REV } else { WALK }, "<cursor>");
        let outer = std::mem::replace(&mut self.lexer, lexer);
        let outer_types = self
            .cursor_snippet
            .replace((source.clone(), item.clone(), None));
        let mut made = Value::Null;
        self.parse_lambda(&mut made);
        self.cursor_snippet = outer_types;
        let walked = std::mem::replace(&mut self.lexer, outer);
        if walked.diagnostics().level() >= Level::Error && !self.first_pass {
            diagnostic!(
                self.lexer,
                Level::Error,
                "the cursor over a `{}` could not be made",
                source.source_name(&self.data)
            );
        }
        let d = match made.unspan() {
            Value::FnRef(d, _, _) => u32::try_from(*d).unwrap_or(u32::MAX),
            Value::Int(d) => u32::try_from(*d).unwrap_or(u32::MAX),
            _ => u32::MAX,
        };
        // The first pass may not have known the source's type: the definition takes the one the
        // second pass parsed its parameter as.
        if d != u32::MAX
            && !self.first_pass
            && !source.is_unknown()
            && self.data.attr_type(d, 0).is_unknown()
        {
            self.data.set_attr_type(d, 0, source.clone());
        }
        d
    }

    #[expect(
        clippy::too_many_lines,
        reason = "handles whole-enum, variant-range, and integer-range cursor casts in one seam"
    )]
    fn range_cursor_cast(&mut self, code: &mut Value, to: &mut Type, want: &Type) -> Option<bool> {
        let spec = self.pending_range_cursor.take()?;
        let count_tp = self.count_type();
        fn widen_unforced_int(tp: &Type, count_tp: &Type) -> Type {
            match tp {
                Type::Optional(inner) => Type::optional(widen_unforced_int(inner, count_tp)),
                Type::RefVar(inner) | Type::Rewritten(inner) => widen_unforced_int(inner, count_tp),
                Type::Integer(s) if s.forced_size.is_none() => count_tp.clone(),
                other => other.clone(),
            }
        }
        if let Some((enum_name, enum_tp, struct_enum)) = spec.whole_enum {
            if struct_enum {
                if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "a cursor walks the variants of an enum without fields, and `{enum_name}`'s \
                         variants carry fields — `type_of(x).variants` lists their names"
                    );
                }
                *code = Value::Null;
                return Some(false);
            }
            let item = enum_tp.base().clone();
            let snippet = if spec.rev {
                format!(
                    "(c: __cursor_source) -> iterator<__cursor_item> {{ for e in rev({enum_name}) {{ yield e; }} }}"
                )
            } else {
                format!(
                    "(c: __cursor_source) -> iterator<__cursor_item> {{ for e in {enum_name} {{ yield e; }} }}"
                )
            };
            let dummy_src = crate::data::I64.clone();
            let d = self.range_cursor_lambda(&snippet, &dummy_src, &item, None);
            if !item.is_equal(want) && !want.is_unknown() {
                if !self.first_pass {
                    let i = item.source_name(&self.data);
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "a `{enum_name}` walks `{i}`, so its cursor is `iterator<{i}>`"
                    );
                }
                *code = Value::Null;
                return Some(false);
            }
            if d == u32::MAX {
                *code = Value::Null;
                return Some(false);
            }
            *code = Value::Call(d, vec![Value::Int(0)]);
            let made = Type::Iterator(
                Box::new(item),
                Box::new(Type::Null),
                crate::data::CursorKeeps::NONE,
            );
            self.convert_cursor_keeps(code, &made, to);
            return Some(true);
        }
        if !self.first_pass
            && (matches!(spec.from.unspan(), Value::Null)
                || (!spec.open_end && matches!(spec.till.unspan(), Value::Null)))
        {
            diagnostic!(
                self.lexer,
                Level::Error,
                "a range bound is `null`, so this cursor never yields an item"
            );
            *code = Value::Null;
            return Some(false);
        }
        let p_from = widen_unforced_int(&spec.from_tp, &count_tp);
        let p_till = (!spec.open_end).then(|| widen_unforced_int(&spec.till_tp, &count_tp));
        let item = if let Type::Enum(e, struct_enum, _) = p_from.base() {
            if *struct_enum {
                if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "a cursor walks the variants of an enum without fields, and `{}`'s \
                         variants carry fields — `type_of(x).variants` lists their names",
                        p_from.base().source_name(&self.data)
                    );
                }
                *code = Value::Null;
                return Some(false);
            }
            if !spec.open_end
                && !spec.till_tp.is_unknown()
                && !matches!(spec.till_tp.base(), Type::Enum(t, _, _) if t == e)
            {
                if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "a range of `{}` ends at a `{}`: both ends are variants of one enum",
                        p_from.base().source_name(&self.data),
                        spec.till_tp.base().source_name(&self.data)
                    );
                }
                *code = Value::Null;
                return Some(false);
            }
            p_from.base().clone()
        } else if matches!(p_from.base(), Type::Integer(_))
            && (spec.open_end
                || matches!(spec.till_tp.peel_link().base(), Type::Integer(_))
                || spec.till_tp.is_unknown())
        {
            let base_from = p_from.base().clone();
            let end_fits_start = !spec.open_end
                && self.int_range(&spec.till).is_some_and(|(_, hi)| {
                    let last = if spec.inclusive {
                        hi
                    } else {
                        hi.saturating_sub(1)
                    };
                    matches!(&base_from, Type::Integer(s)
                        if last <= s.max && last >= i64::from(s.min))
                });
            if spec.open_end || end_fits_start || spec.till_tp.is_unknown() {
                base_from
            } else if let Some(ref pt) = p_till {
                self.integer_arm_union(&base_from, pt.base())
                    .map_or(base_from, |joined| joined.base().clone())
            } else {
                base_from
            }
        } else if p_from.is_unknown() || (!spec.open_end && spec.till_tp.is_unknown()) {
            want.clone()
        } else {
            if !self.first_pass {
                // `@FR-I-Range`, `@FR-I-Enum` — the loop's answer for the same start.
                let why = self.range_start_refusal(&spec.from_tp).unwrap_or_else(|| {
                    format!(
                        "Cannot form a range cursor over `{}`",
                        spec.from_tp.source_name(&self.data)
                    )
                });
                diagnostic!(self.lexer, Level::Error, "{why}");
            }
            *code = Value::Null;
            return Some(false);
        };
        let snippet = if spec.open_end && spec.rev {
            // Only a plain enum's reversed open range gets here (`@FR-I-Enum`); over integers
            // the parse refused it.
            "(a: __cursor_source) -> iterator<__cursor_item> { for e in rev(a..) { yield e; } }"
        } else if spec.open_end {
            "(a: __cursor_source) -> iterator<__cursor_item> { for e in a.. { yield e; } }"
        } else if spec.rev && spec.inclusive {
            "(a: __cursor_source, b: __cursor_till) -> iterator<__cursor_item> { for e in rev(a..=b) { yield e; } }"
        } else if spec.rev {
            "(a: __cursor_source, b: __cursor_till) -> iterator<__cursor_item> { for e in rev(a..b) { yield e; } }"
        } else if spec.inclusive {
            "(a: __cursor_source, b: __cursor_till) -> iterator<__cursor_item> { for e in a..=b { yield e; } }"
        } else {
            "(a: __cursor_source, b: __cursor_till) -> iterator<__cursor_item> { for e in a..b { yield e; } }"
        };
        let d = self.range_cursor_lambda(snippet, &p_from, &item, p_till.as_ref());
        if !item.is_equal(want) && !want.is_unknown() && !item.is_unknown() {
            if !self.first_pass {
                let i = item.source_name(&self.data);
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "a range of `{i}` walks `{i}`, so its cursor is `iterator<{i}>`"
                );
            }
            *code = Value::Null;
            return Some(false);
        }
        if d == u32::MAX {
            *code = Value::Null;
            return Some(false);
        }
        let mut from_arg = spec.from;
        if !self.first_pass {
            self.convert(&mut from_arg, &spec.from_tp, &p_from);
        }
        let mut args = vec![from_arg];
        if let Some(ref pt) = p_till {
            let mut till_arg = spec.till;
            if !self.first_pass {
                self.convert(&mut till_arg, &spec.till_tp, pt);
            }
            args.push(till_arg);
        }
        *code = Value::Call(d, args);
        let made = Type::Iterator(
            Box::new(item),
            Box::new(Type::Null),
            crate::data::CursorKeeps::NONE,
        );
        self.convert_cursor_keeps(code, &made, to);
        Some(true)
    }

    fn range_cursor_lambda(
        &mut self,
        snippet: &str,
        source: &Type,
        item: &Type,
        till: Option<&Type>,
    ) -> u32 {
        let mut lexer = crate::lexer::Lexer::default();
        lexer.parse_string(snippet, "<range-cursor>");
        let outer = std::mem::replace(&mut self.lexer, lexer);
        let outer_types =
            self.cursor_snippet
                .replace((source.clone(), item.clone(), till.cloned()));
        let mut made = Value::Null;
        self.parse_lambda(&mut made);
        self.cursor_snippet = outer_types;
        let walked = std::mem::replace(&mut self.lexer, outer);
        if walked.diagnostics().level() >= Level::Error && !self.first_pass {
            diagnostic!(
                self.lexer,
                Level::Error,
                "the cursor over `{}` could not be made",
                source.source_name(&self.data)
            );
        }
        let d = match made.unspan() {
            Value::FnRef(d, _, _) => u32::try_from(*d).unwrap_or(u32::MAX),
            Value::Int(d) => u32::try_from(*d).unwrap_or(u32::MAX),
            _ => u32::MAX,
        };
        if d != u32::MAX && !self.first_pass {
            if !source.is_unknown() && self.data.attr_type(d, 0).is_unknown() {
                self.data.set_attr_type(d, 0, source.clone());
            }
            if let Some(t) = till
                && !t.is_unknown()
                && self.data.def(d).attributes.len() > 1
                && self.data.attr_type(d, 1).is_unknown()
            {
                self.data.set_attr_type(d, 1, t.clone());
            }
            if !item.is_unknown()
                && matches!(
                    self.data.definitions[d as usize].returned.base(),
                    Type::Iterator(inner, _, _) if inner.is_unknown()
                )
            {
                self.data.definitions[d as usize].returned = Type::Iterator(
                    Box::new(item.clone()),
                    Box::new(Type::Null),
                    crate::data::CursorKeeps::NONE,
                );
            }
        }
        d
    }

    /// `@FR-I-Keep` — a cursor arriving where its type is asked to keep more than it does.  A
    /// fresh generator is MADE here, so it starts to keep its count from its first item; any
    /// other cursor cannot make up the items already taken, and is refused.
    pub(crate) fn convert_cursor_keeps(&mut self, code: &mut Value, is_type: &Type, should: &Type) {
        let (Type::Iterator(_, _, have), Type::Iterator(_, _, want)) =
            (is_type.peel_link().base(), should.peel_link().base())
        else {
            return;
        };
        let missing = have.missing_for(*want);
        if missing.0 == 0 {
            return;
        }
        if missing.has(crate::data::CursorKeeps::REMOVE) {
            if !self.first_pass {
                let tp = is_type.source_name(&self.data);
                let asked = should.source_name(&self.data);
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`{asked}` asks for `#remove`, which only a cursor made by `as` over a \
                     mutable collection supports — `{tp}` cannot remove from a collection"
                );
            }
            return;
        }
        let fresh_positioned = matches!(code.unspan(), Value::Call(d, _)
            if matches!(self.data.def_type(*d), crate::data::DefType::Function)
                && (self.data.def(*d).name().contains("___cursor_vector")
                    || self.data.def(*d).name().contains("___cursor_slice")
                    || self.data.def(*d).name().contains("___cursor_text")));
        if missing.has(crate::data::CursorKeeps::INDEX) && !fresh_positioned {
            if !self.first_pass {
                let tp = is_type.source_name(&self.data);
                let asked = should.source_name(&self.data);
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`{asked}` asks for `#index`, which only a cursor made by `as` over a \
                     vector, slice, or text keeps — `{tp}` keeps no source position"
                );
            }
            return;
        }
        let fresh = match code.unspan() {
            Value::Call(d, _) => {
                matches!(self.data.def_type(*d), crate::data::DefType::Function)
                    && matches!(self.data.def(*d).returned().base(), Type::Iterator(..))
            }
            _ => false,
        };
        if fresh {
            if missing.has(crate::data::CursorKeeps::COUNT) {
                let made = std::mem::replace(code, Value::Null);
                *code = self.cl("OpCursorKeepCount", &[made]);
            }
        } else if !self.first_pass {
            let tp = is_type.source_name(&self.data);
            let asked = should.source_name(&self.data);
            diagnostic!(
                self.lexer,
                Level::Error,
                "`{asked}` is asked of a `{tp}`, and a count cannot be made up for the items \
                 already taken — keep it where the cursor is made: on the generator's return type, \
                 or `gen() as {asked}`"
            );
        }
    }

    /// `@FR-Op-EnumNum` — the cure a refusal appends when a plain enum stands where a number
    /// is expected: `as` the number type, which takes the variant number; for a function value,
    /// [`crate::data::Data::fewer_parameters_cure`].  Empty otherwise.
    pub(crate) fn enum_number_cure(&self, from: &Type, to: &Type) -> String {
        if matches!(from.base(), Type::Function(..)) {
            return self.data.fewer_parameters_cure(from, to);
        }
        let from = from.peel_link();
        match (from, to.peel_link()) {
            (Type::Character, Type::Integer(_)) => {
                return " — write `as integer` for the character's number".to_string();
            }
            (Type::Integer(_), Type::Character) => {
                return " — write `as character` for the character of that number".to_string();
            }
            _ => {}
        }
        if !matches!(from.base(), Type::Enum(_, false, _))
            || !matches!(to.base(), Type::Integer(..) | Type::Float | Type::Single)
        {
            return String::new();
        }
        let n = if matches!(to.base(), Type::Integer(..)) {
            to.base().source_name(&self.data)
        } else {
            "integer".to_string()
        };
        format!(
            " — a `{}` is an enum, not a number: write `as {n}` for its variant number (the first \
             variant is 1)",
            from.base().source_name(&self.data)
        )
    }

    /// `@FR-T-Chk-Vec` — the cure a refusal appends where a list whose elements are always there
    /// is given for one whose elements may be absent: a `null` written through the second name
    /// would stand in the first.
    fn present_list_cure(&self, from: &Type, to: &Type) -> String {
        let (Type::Vector(have, _), Type::Vector(want, _)) = (from.base(), to.base()) else {
            return String::new();
        };
        if have.is_unknown()
            || have.peel_optional().1
            || self.data.is_nullable_wrapper(have)
            || !(want.peel_optional().1 || self.data.is_nullable_wrapper(want))
        {
            return String::new();
        }
        let list = to.base().source_name(&self.data);
        format!(
            " — a `null` stored through the one would stand in the other: declare the list \
             `{list}`, or fill such a list with `[for x in list {{ x }}]`"
        )
    }

    /// `@FR-Op-EnumNum` — a plain enum bound to a local declared as a number, refused with the
    /// cure.
    pub(crate) fn refuse_enum_as_number(
        &mut self,
        from: &Type,
        to: &Type,
        local: &str,
        at: &crate::lexer::Position,
    ) {
        if self.first_pass {
            return;
        }
        let cure = self.enum_number_cure(from, to);
        let msg = format!(
            "expected {}, got {} on `{local}`, declared `{}`{cure}",
            to.base().source_name(&self.data),
            from.base().source_name(&self.data),
            to.base().source_name(&self.data)
        );
        self.lexer.pos_diagnostic(Level::Error, at, &msg);
    }

    /// `@FR-T-Sub` — a value synthesised as `is_type` is accepted where `should` is expected
    /// when `is_type ⤳ should`, and `code` is rewritten to deliver it (a widening, a member-wise
    /// tuple rebuild, a variant into its enum).  `false` when no conversion is licensed; the
    /// caller owns the diagnostic.
    #[track_caller]
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn convert(&mut self, code: &mut Value, is_type: &Type, should: &Type) -> bool {
        // `@FR-G-Mono` — a value is stored into the element of a template's `vector<T?>` as the
        // `T?` it is: how the slot holds it is the instance's to say (`Parser::TV_ELEM_SET`).
        let element = self.element_type(should.clone());
        if element != *should && self.element_type(is_type.clone()) == *is_type {
            return self.convert(code, is_type, &element);
        }
        // `@FR-E-Truthy` — a list, a keyed collection or a record with a `?` answers whether it is
        // there; none of them has an operator that says so.
        if !self.in_explicit_cast
            && matches!(should.base(), Type::Boolean)
            && is_type.link_nullable()
            && Self::is_heap_handle(is_type)
        {
            if !self.first_pass {
                *code = self.coalesce_not_null(&code.clone(), is_type.base());
            }
            return true;
        }
        // `@FR-E-Truthy` — a slot declared `boolean` asks whether a value with a `?` is there, and
        // takes no other value: an absent one answers `false`, so there is no null to report.
        if self.admit_unwrap == 0
            && !self.in_explicit_cast
            && matches!(should.base(), Type::Boolean)
            && !matches!(is_type.peel_link(), Type::Boolean)
        {
            let (what, at, _) = self.store_slot();
            if self.refuse_truth_of_present(code, is_type, &what, at.as_ref()) {
                *code = Value::Boolean(false);
                return true;
            }
            if is_type.link_nullable() {
                return self.convert_admitting(code, is_type, should);
            }
        }
        // `@FR-Op-EnumNum` — a plain enum becomes its variant number only where the program asks
        // for it (`enum_number_asked`): `k as integer`, never a slot that happens to hold one.
        if !self.enum_number_asked
            && !self.first_pass
            && matches!(is_type.base(), Type::Enum(_, false, _))
            && matches!(should.base(), Type::Integer(..))
        {
            return false;
        }
        // `@FR-C-Only` — a number is a character, and a character a number, only by an `as`.
        if !self.first_pass
            && !self.character_number_asked
            && !self.in_explicit_cast
            && matches!(
                (is_type.peel_link(), should.peel_link()),
                (Type::Character, Type::Integer(_)) | (Type::Integer(_), Type::Character)
            )
        {
            return false;
        }
        // Reported: `true` keeps the caller from a second refusal of the same value.
        if Self::is_untyped_empty_literal(code, is_type) && self.refuses_empty_vector(should) {
            return true;
        }
        if self.slice_as_cursor(code, is_type, should) {
            return self.admit_unwrap == 0;
        }
        self.convert_cursor_keeps(code, is_type, should);
        // `@FR-N-Intro`, `@FR-C-Never` — a value typed `null` that is not the literal itself is
        // an `if` or `match` whose other arms never finish (`if c { return x } else { null }`):
        // the conversion is the null LEAF's, and the expression is still evaluated.  Replacing
        // the whole expression with the typed null skipped the arms that return, so every call
        // answered null.
        if *is_type == Type::Null
            && !matches!(code.unspan(), Value::Null)
            && self.convert_null_leaves(code, should)
        {
            return true;
        }
        // @FR-N-Reserve — a CONSTANT stored into a NULLABLE narrow slot must lie in
        // its usable range: one code at the edge is the slot's null, so `255` into a `u8?`, or
        // `300`, could only ever be stored as null.  Asked at the top because a literal that
        // fits the FULL width (`255`) needs no narrowing and takes no later branch; the
        // assignment seam asks the same predicate (`narrow_store_checks`).  An author's own
        // `e as u8?` never reaches a slot as a bare constant, so asking for null still works.
        if !self.first_pass
            && let Some(msg) = self.nullable_narrow_constant_refusal(code, should)
        {
            self.refuse_nullable_narrow_constant(&msg);
            // The null it would have become, so a later check of the same value (the
            // assignment seam's) meets a null and does not report it again.
            *code = self.cl("OpConvIntFromNull", &[]);
            return true;
        }
        // @PLN167 C3 (loft#1656) — a text field or element reaching a `&text` parameter HERE
        // comes through a FUNCTION VALUE: a direct call lowers it to the place before any
        // conversion (`process_call_args`).  It is lowered the same way: the argument is the
        // slot's `DbRef`, and the call's store mask (`Data::store_text_mask`) makes both
        // backends dispatch to the STORE instance of whichever function the value holds —
        // minted for every candidate of the value's type after pass 2 (`store_text.rs`).
        if matches!(should.base(), Type::RefVar(inner) if matches!(inner.base(), Type::Text(_)))
            && self.is_text_place(code)
            && let Some(place) = self.scalar_place_ref(code)
        {
            self.store_text_args = true;
            *code = place;
            return true;
        }
        // loft#1540 — a function value meets a function-typed slot only in the direction `const`
        // allows: a function whose parameter is plain may not stand where the slot promises that
        // parameter is `const` (`ConstParams::stands_for`), or a caller trusting the promise hands a
        // read-only value to a function that may write it.  Asked before every accept below,
        // because `is_equal` compares function types by shape and would take it.
        // Pass 2 only, as every refusal here: on pass 1 a function declared further down has not
        // yet said which of its parameters are `const`.
        if !self.first_pass
            && let (Type::Function(.., have), Type::Function(.., want)) =
                (is_type.base(), should.base())
            && !have.stands_for(*want)
        {
            return false;
        }
        // Implicitly narrowing a loft `integer` to a smaller explicit
        // width (e.g. `integer` → `i32`) loses data and must be an explicit `as`.
        // A constant that provably fits is exempt.  Emit here, then fall through to
        // the `is_equal` accept — the Error fails compilation, and returning via
        // `is_equal` avoids a second (generic) diagnostic from the caller's
        // `validate_convert` (which still sees integer/i32 as can_convert-compatible).
        // `null` is not a narrowing store: there is no value to lose, and whether the
        // target may HOLD null is the separate (N-Store) nullability rule.  It reaches
        // here typed as the full `integer` — a nullable narrow field left out of a struct
        // literal takes its default this way — so the widened width test would
        // otherwise refuse `n.c = null` and `N { t: 1 }` on an `i32?` field.
        // @PLN152 — an author-written `??` names what happens when the value does not fit,
        // so a discharged store is not an unanswered narrowing.  The guard goes inside the
        // discharge and this seam then leaves the store alone: no refusal, and no second
        // guard around the outside.
        let discharged = !self.first_pass
            && !self.in_explicit_cast
            && self.range_guard_inside_discharge(code, should);
        let narrows = if self.in_explicit_cast {
            Self::is_narrowing_int(is_type, should)
        } else {
            Self::is_narrowing_int_store(is_type, should)
        } && !self.is_null_source(code)
            // A plain `integer` into an `i32` under the 32-bit regime is narrowed (`@FR-W-Store`).
            && (self.first_pass
                || self.in_explicit_cast
                || !self.width32_narrow_store(code, is_type, should));
        // A value that may not fit a narrow slot is refused where the author can choose (@C127).
        if !discharged
            && !self.first_pass
            && narrows
            && !self.int_value_fits(code, should)
            && !self.narrow_into_u32_with_default(code, should)
        {
            let src = self.narrow_source_name(code, is_type);
            let dst = self.int_type_name(should);
            let dense = self.store_ctx.last().is_some_and(|c| c.dense);
            let cures = self.narrowing_cures(code, should, &dst, dense);
            diagnostic!(
                self.lexer,
                Level::Error,
                "cannot implicitly narrow {src} to {dst} (may lose data) — {cures}"
            );
        }
        // loft#984 — a value meeting a slot that DECLARES a range is guarded here, which
        // is what reaches the shapes the assignment seam does not: a struct LITERAL's
        // field, a call ARGUMENT, a return.  An explicit `as` is excluded — a cast has its
        // own answer for a value that does not fit (`400 as u8` is null), and folding the
        // default in would silently change it.
        if !discharged && !self.first_pass && !self.in_explicit_cast && !self.is_null_source(code) {
            // A struct LITERAL's field, an ARGUMENT and a RETURN all name a DECLARED type,
            // so the wrapper is the answer here — the element-write ambiguity
            // `target_holds_null` exists for cannot arise at this seam.
            let holds_null = matches!(should, Type::Optional(_));
            self.guard_declared_range(code, should, is_type, holds_null);
        }
        // @FR-N-Store, the bare-`null` half, asked where every converting store passes.  An
        // explicit cast (`null as integer?`) is the author naming the type, not a store.
        if !self.first_pass
            && self.admit_unwrap == 0
            && !self.in_explicit_cast
            && matches!(is_type, Type::Null)
        {
            if crate::env_once!(std::env::var_os("LOFT_TRACE_UNWRAP").is_some()) {
                let (what, _, _) = self.store_slot();
                eprintln!(
                    "[null] -> {} what={} at {}",
                    should.name(&self.data), // schema-key — a developer trace behind `LOFT_TRACE_UNWRAP`, not a user diagnostic
                    what.replace(' ', "_"),
                    std::panic::Location::caller()
                );
            }
            let (what, at, lenient) = self.store_slot();
            if self.nstore_null_report(should, &what, at.as_ref(), lenient) {
                return true;
            }
        }
        // An `E?` slot value meeting an `E?` store is the pointer on the far side
        // (`(L-Null-Which)`).  Asked before the equality accept, which is the path it takes:
        // the two types are the same and nothing else would convert it.  Only a STORE: a
        // comparison or a null test asks the slot itself.
        if !self.store_ctx.is_empty() && matches!(should, Type::Optional(_)) {
            if self.returning_enum_slot() {
                self.enum_slot_exit(code, is_type);
            } else {
                self.read_through_enum_slot(code, is_type);
            }
        }
        // A tuple's members are narrow slots of their own (`narrow_tuple_members`).
        if !self.first_pass
            && !self.in_explicit_cast
            && let (Type::Tuple(slots), Type::Tuple(values)) = (should.base(), is_type.base())
        {
            let (slots, values) = (slots.clone(), values.clone());
            self.narrow_tuple_members(code, &slots, &values);
        }
        if is_type.is_equal(should) {
            return true;
        }
        // Never (return/break/continue) is compatible with any type.
        if matches!(is_type, Type::Never) {
            return true;
        }
        // `(Slice-Value)` — an ITERATOR at a vector-typed position is the fresh vector a bind
        // would make of it ([`Parser::iterator_as_vector`]).
        if self.iterator_as_vector(code, is_type, should).is_some() {
            return true;
        }
        if self.cursor_as_vector(code, is_type, should) {
            return self.admit_unwrap == 0;
        }
        // `LOFT_TRACE_ITERVEC=1` — name an iterator that meets a vector slot and is NOT
        // materialised: the shape the arm above declined.
        if !self.first_pass
            && matches!(is_type.base(), Type::Iterator(..))
            && matches!(should.base(), Type::Vector(_, _))
            && crate::env_once!(std::env::var_os("LOFT_TRACE_ITERVEC").is_some())
        {
            let shown = format!("{:?}", code.unspan());
            eprintln!(
                "[itervec] declined: {} -> {} shape={}",
                is_type.source_name(&self.data),
                should.source_name(&self.data),
                &shown[..shown.len().min(160)]
            );
        }
        // @FR-L-Ref — a `reference<E>` over a STRUCT-enum is a record pointer, and a value of
        // that enum is a record (`Enum(E, true)`), so the value meets the slot as the pointer
        // to its own record — the relation a struct value already has with `reference<S>`,
        // where both sides are `Reference(S)`.  A PLAIN enum's value is a discriminant with no
        // record to point at, so it is not admitted.
        // A nullable side is left to the `?` arms below, which peel both and ask again.
        if !matches!(is_type, Type::Optional(_))
            && !matches!(should, Type::Optional(_))
            && let (Type::Enum(e, true, _), Type::Reference(r, _)) = (is_type.base(), should.base())
            && e == r
        {
            return true;
        }
        let _ = code;
        // Struct-literal inline constructors are typed as Rewritten(Reference(...)); strip
        // the wrapper so method calls chained on the constructor are accepted correctly.
        if let Type::Rewritten(inner) = is_type {
            return self.convert(code, inner, should);
        }
        if let Type::Rewritten(inner) = should {
            return self.convert(code, is_type, inner);
        }
        // @PLN25 slice (b): `Optional(τ)` is the nullable former. Behaviour-preserving until
        // DN1/DN3 give it teeth — peel and recurse on the base. A nullable TARGET also accepts
        // a bare `null`; a nullable SOURCE still implicitly unwraps to its base (DN2 removes
        // that unwrap later). Both arms converge: `Optional==Optional` is caught by `is_equal`
        // above, and a differing pair peels each side once.
        // @FR-N-Intro — `τ ⤳ τ?` is the ONE null-direction conversion the rules admit, and
        // this arm is it: a nullable TARGET accepts the base.  The arm below it (a nullable
        // SOURCE recursing on its base) is the implicit unwrap the rules say does not exist;
        // it stands because `convert` also services comparisons, and @FR-N-Store's teeth
        // refuse it at the store sites instead (the scattered shape @PLN153 phase 3 folds).
        if let Type::Optional(inner) = should {
            if matches!(is_type, Type::Null) {
                // null into a nullable target: run the base's null→typed-null coercion so
                // `code` becomes the base sentinel op (e.g. `OpConvIntFromNull`, not a bare
                // `null` that natively renders `()`), but a nullable target ALWAYS accepts
                // null regardless of the base's own nullability.  The recursion is the
                // base's null→sentinel coercion, not a second store: the OUTER target holds
                // null, so @FR-N-Store's bare-null ask at the entry must not see the peeled
                // base (`File { ref: null }` on an `i32?` field read as a narrow refusal).
                // A tuple has no sentinel op: `f(t, null)` at a generic's `d: T?` passes the
                // absent tuple.
                if let Some(absent) = self.absent_tuple(inner) {
                    *code = absent;
                    return true;
                }
                self.convert_admitting(code, is_type, inner);
                return true;
            }
            // Implicit CHECKED narrowing into a nullable narrow target — see
            // `implicit_checked_narrow`, which is the one home for it.
            if self.implicit_checked_narrow(code, is_type, should) {
                return true;
            }
            // `@FR-L-Null-Tag` — a tagged `__nullable<S>` flowing into a NULLABLE target has to
            // keep its absence.  The dense unwrap this would otherwise recurse into projects
            // the `Some` payload without consulting the discriminant, and a sub-ref into an
            // absent slot is a perfectly valid `DbRef` — so `null` arrived as a record of
            // zeroes at every function boundary, in the argument position and the return
            // position alike.  Read through the tag, which answers the reference
            // null sentinel: what `S?` means once it is out of the slot.
            //
            // A STORE into a dense `S` is read through the tag too, on its way to the
            // `(N-Store)` junction below.  Only a caller that admits the unwrap (a test, an
            // explicit cast) keeps the bare payload sub-ref, the shape
            // `control.rs::tail_is_nullable_unwrap` matches.
            if !self.first_pass
                && let Type::Enum(syn, true, _) = is_type
                && let Type::Reference(struct_d, _) = inner.base()
                && self.data.def(*syn).name
                    == format!("__nullable<{}>", self.data.def(*struct_d).name())
            {
                let syn = *syn;
                let src = is_type.clone();
                *code = self.emit_nullable_slot_read(syn, code.clone(), &src);
                return true;
            }
            // Both sides nullable: `τ? ⤳ σ?` is `τ ⤳ σ` inside the wrapper.  A null the source
            // holds lands in a slot that holds null, so @FR-N-Intro's widening is the whole
            // conversion and there is no store for @FR-N-Store to ask about.  Peeling only the
            // target sent the source's unwrap to a DENSE `σ`, which reported a store the
            // program never makes (a `Fireball?` "stored into the non-null type `Entity`" on an
            // `Entity?` parameter, loft#1528).
            if let Type::Optional(src_inner) = is_type {
                return self.convert(code, src_inner, inner);
            }
            // A LINK to a nullable is the same source read through `(C-Ref)`: `&integer?` is
            // `RefVar(Optional(Integer))`, and peeling the target alone sent it to a dense
            // `integer`, reporting a store no program makes — formatting `"{e}"` with
            // `e = &z; z: integer?` warned that a nullable "becomes null there".
            if let Type::RefVar(pointee) = is_type.base()
                && pointee.peel_optional().1
            {
                return self.convert(code, pointee, should);
            }
            return self.convert(code, is_type, inner);
        }
        // `@FR-L-Null-Which`, `@FR-N-Store` — a tagged `__nullable<S>` stored where a dense `S`
        // or a `&S` is wanted is the slot's spelling of `S?`: it is read through its tag, and the pointer
        // it answers meets the junction below as any `S?` does.  Taken as the bare payload
        // sub-ref, an absent slot arrived as the record it last held, with nothing reported.  A
        // caller that only TESTS (`convert_admitting`) and an explicit cast keep the sub-ref.
        if !self.first_pass
            && self.admit_unwrap == 0
            && !self.in_explicit_cast
            && self.tagged_for_dense(
                is_type,
                match should.base() {
                    Type::RefVar(linked) => linked,
                    _ => should,
                },
            )
        {
            let viewed = match code.unspan() {
                Value::Var(v) if matches!(should.base(), Type::RefVar(_)) => Some(*v),
                _ => None,
            };
            let mut held = is_type.clone();
            self.read_through_tag(code, &mut held);
            let accepted = self.convert(code, &held, should);
            // `@FR-N-Guard` — the callee may write the place: what was proven ends here.
            if let Some(v) = viewed {
                self.end_proofs_of(v);
            }
            return accepted;
        }
        if let Type::Optional(inner) = is_type {
            // @FR-N-Store — THE junction: every `τ? ⤳ τ` peel in the compiler passes this arm
            // (measured over the whole corpus, @PLN153 phase 3 — no peel happens anywhere
            // else), so the rule's τ? half is asked HERE and at no store site.  A caller that
            // TESTS nullability rather than storing (`x == null`, a condition, an overload
            // trial) admits the peel through `convert_admitting`; a store names its slot
            // through `convert_store`; a bare `convert` is asked with generic wording.  The
            // one-time census instrument stays: `LOFT_TRACE_UNWRAP=1` names every peel's
            // caller, face and slot.
            if !self.first_pass && !matches!(should, Type::Optional(_)) {
                if crate::env_once!(std::env::var_os("LOFT_TRACE_UNWRAP").is_some()) {
                    let (what, _, _) = self.store_slot();
                    eprintln!(
                        "[unwrap] {} -> {} admit={} what={} at {}",
                        is_type.name(&self.data), // schema-key — a developer trace behind `LOFT_TRACE_UNWRAP`
                        should.name(&self.data), // schema-key — a developer trace behind `LOFT_TRACE_UNWRAP`
                        self.admit_unwrap,
                        what.replace(' ', "_"),
                        std::panic::Location::caller()
                    );
                }
                // `@FR-T-Absent` — an in-flight `(τ₁, …, τₙ)?` landing in a slot whose members are
                // EACH nullable is the sanctioned store (owner ruling 2026-09-16, `tuples.md`
                // D-tup-10): the nulls land, and the slot then holds a tuple that exists.  Asked
                // here, the whole-type report named `(integer?, text?)` as "the non-null type" —
                // a type whose members are exactly what the value carries.
                //
                // The conversion itself was never wrong: this arm peels and recurses into the
                // element-wise tuple arm below, which converts each member.  Only the REPORT is,
                // so only the report is skipped — and only for this shape.  A destination with a
                // NON-null member keeps it, which is the half `(N-Store)` exists for: peeled, a
                // `(integer, text)` destination is identical to the source and reports nothing
                // at all, so dropping the report for every tuple pair would lose that warning.
                let sanctioned_tuple = self
                    .tuple_elements(inner)
                    .zip(self.tuple_elements(should))
                    .is_some_and(|(v, t)| {
                        v.len() == t.len() && t.iter().all(|m| matches!(m, Type::Optional(_)))
                    });
                if self.admit_unwrap == 0 && !self.in_explicit_cast && !sanctioned_tuple {
                    let (what, at, lenient) = self.store_slot();
                    // The caret goes on the value when it carries its own position — the arm
                    // the cure describes first, then the value itself: that is the code the
                    // cure rewrites, where the slot is only where it lands.
                    let cure = self.null_cure(
                        code,
                        &what,
                        &inner.source_name(&self.data),
                        matches!(should.base(), Type::RefVar(_)),
                    );
                    let at = cure
                        .as_ref()
                        .and_then(|(_, at)| *at)
                        .or_else(|| code.span_pos().copied())
                        .or(at);
                    if self.nstore_unwrap_report_as(
                        inner,
                        should,
                        &what,
                        at.as_ref(),
                        lenient,
                        None,
                        cure.as_ref().map(|(text, _)| text.as_str()),
                    ) {
                        return true;
                    }
                }
            }
            return self.convert(code, inner, should);
        }
        // Plan-06 phase 4d: tuple-to-tuple convert is element-wise.
        // Without this, a value with a `Rewritten(Reference)` element
        // (e.g. `(Inner { … }, 11)` from inline struct construction)
        // fails to match a field declared as `(Inner, integer)` even
        // though the underlying types are compatible.
        //
        // When `code` IS the tuple literal, each element is converted IN PLACE —
        // a shape-only check accepts the tuple and leaves every element
        // un-coerced, which for a bare `null` element means no op is emitted at
        // all and the slot keeps whatever the stack held (loft#808:
        // `fn f() -> (integer?, integer) { (null, 2) }` read back 8051).  The
        // element needs the same `null` → `OpConvIntFromNull` coercion the
        // synthetic-struct path gets from its per-field assignment.  Elements
        // are converted through a temporary so a failing element leaves `code`
        // untouched for the caller's fallback arms.
        // `@FR-T-Absent` — an in-flight `(τ₁, …, τₙ)?` reaching a member-nullable slot is the
        // SANCTIONED store: the nulls land, and the slot then holds a tuple that exists (owner
        // ruling 2026-09-16, `tuples.md` D-tup-10).  Read BARE, the `Optional` wrapper made this
        // arm decline, the value fell through to the `τ? ⤳ τ` report one level down, and a field
        // declared `(integer?, text?)` was told that a nullable `(integer, text)?` "is stored
        // into the field of the non-null type `(integer?, text?)`" — naming a type whose members
        // are exactly what the value carries.  `n_store_violation`'s own walk already peels this
        // way; one question with two decoders is what let them disagree.
        let tuple_convert_elems = |tp: &Type| -> Option<Vec<Type>> {
            let (base, absent) = tp.peel_optional();
            let Type::Tuple(elems) = base else {
                return None;
            };
            Some(if absent {
                elems.iter().cloned().map(Type::optional).collect()
            } else {
                elems.clone()
            })
        };
        if let (Some(src_elems), Some(dst_elems)) =
            (tuple_convert_elems(is_type), tuple_convert_elems(should))
            && src_elems.len() == dst_elems.len()
        {
            let mut items = match code.unspan_mut() {
                Value::Tuple(elements) if elements.len() == src_elems.len() => {
                    std::mem::take(elements)
                }
                _ => Vec::new(),
            };
            let mut all_compatible = true;
            let reported = self.lexer.diagnostics().error_count();
            // @FR-N-Store — a tuple stores ELEMENT-WISE, so each member is its own slot and
            // the diagnostic names which (`element 0 of the field`); the tuple-literal
            // cells were silent while nothing named them.
            // With no enclosing store named, a member is still a SLOT (`@FR-N-Reserve`, and
            // `@FR-L-Tuple` lays it out as a field), so a narrow one keeps `@FR-N-Store`'s hard
            // error: `never_error` defaulted to true here, and `t: (integer, u8) = (1, x as
            // u8?)` warned and stored null into the non-null `u8`.  Only a narrow
            // integer member is affected — a heap member never escalates either way.
            let (what, at, lenient, dense) = match self.store_ctx.last() {
                Some(c) => (c.what.clone(), c.at, c.never_error, c.dense),
                None => ("this tuple".to_string(), None, false, false),
            };
            for (i, (s, d)) in src_elems.iter().zip(dst_elems.iter()).enumerate() {
                let mut placeholder = Value::Null;
                let elem = items.get_mut(i).unwrap_or(&mut placeholder);
                self.store_ctx.push(StoreCtx {
                    what: format!("element {i} of {what}"),
                    at,
                    never_error: lenient,
                    dense,
                });
                let ok = self.convert(elem, s, d);
                self.store_ctx.pop();
                if !ok {
                    all_compatible = false;
                    break;
                }
            }
            let literal = !items.is_empty();
            if literal && let Value::Tuple(elements) = code.unspan_mut() {
                *elements = items;
            }
            // `@FR-C-Tuple` over `@FR-C-Num` — a member whose conversion changes the
            // REPRESENTATION (`integer` → `float`) needs that conversion applied, and a tuple
            // that is not a literal has no member expression to apply it to: the loop above
            // converted a placeholder, and the tuple was copied bit for bit — `(1, 2)` held in a
            // variable read back `(1, 1e-323)` as `(integer, float)` on the interpreter and did
            // not compile natively.  Such a tuple is rebuilt from its members, each converted.
            // `@FR-N-Reserve` — and so is one whose member meets a slot that BOUNDS it: an
            // `integer?` member stored into a `u8?` one keeps the same stack word, so nothing
            // above rebuilt it, and `(255, 1)` held as `(integer?, integer)` read `255` out of
            // the `u8?` member it was stored into.  The member's own `convert`
            // applies the guard.  A member refused above is not converted, and reported, again.
            if all_compatible
                && !literal
                && !self.first_pass
                && self.lexer.diagnostics().error_count() == reported
                && !matches!(is_type, Type::Optional(_))
                && !matches!(should, Type::Optional(_))
                && src_elems.iter().zip(dst_elems.iter()).any(|(s, d)| {
                    self.member_changes_representation(s, d)
                        || Self::member_owes_range_guard(code, s, d)
                })
            {
                let tmp = self.create_unique("_tconv", is_type);
                let mut members = Vec::with_capacity(src_elems.len());
                let mut types = dst_elems.clone();
                for (i, (s, d)) in src_elems.iter().zip(dst_elems.iter()).enumerate() {
                    let mut member = Value::TupleGet(tmp, i as u16);
                    self.convert(&mut member, s, d);
                    // The member is READ out of the temporary, so its type names it — which is
                    // what makes a heap member take the copy a hand-written `(t.0, …)` gets.
                    if let Some(owned) =
                        self.tuple_member_owned_copy(&mut member, &d.with_deps(&Deps::frame1(tmp)))
                    {
                        types[i] = owned;
                        // `@FR-H-Move` — the temporary ends here, so its member moves.
                        if let Value::Block(b) = member.unspan_mut() {
                            b.name = "tuple_member_move";
                        }
                    }
                    members.push(member);
                }
                *code = v_block(
                    vec![v_set(tmp, code.clone()), Value::Tuple(members)],
                    Type::Tuple(types),
                    "tuple_convert",
                );
            }
            if all_compatible {
                return true;
            }
        }
        // loft#822 — the STORED spelling of a tuple reaching a STACK-tuple slot.
        //
        // A tuple is one loft type written two ways: `Type::Tuple(…)` (its elements on
        // contiguous stack slots) and `Reference(__tuple<…>)` (a DbRef at the element's
        // inline bytes).  The stored spelling is what a `vector<(…)>` loop variable
        // carries (`for_type`, P189b) and what a HEAP-carrying tuple return carries
        // (`tuple_return_rewrite`), so it arrives wherever such a value is used as the
        // plain type: a call argument, a `return`, a declared local, a vector append.
        // Every one of those answered "expected (float, float, float), got
        // __tuple<float,float,float>" — a type error between a type and itself.
        //
        // Accepting the pair as EQUAL would be worse than the error: the slot would take
        // 12 bytes of DbRef where the reader expects the elements.  So the conversion is
        // a real one — `unbox_tuple_from_dbref` reads each element at its stored offset
        // and rebuilds the stack tuple, exactly as `v[i]` already does.
        // …and a stored tuple that goes into another one (`@FR-C-Tuple`: a member takes a `?`, or
        // changes representation, `@FR-C-Num`) is unboxed at its OWN members — the destination's
        // would name another `__tuple` def with other offsets — and then converted member by
        // member like a stack tuple.
        if matches!(should.base(), Type::Tuple(_)) && self.stored_tuple_widens(is_type, should) {
            let elems = self.declared_tuple_elements(is_type);
            if !self.first_pass && !matches!(code.unspan(), Value::Null) {
                *code = self.read_stored_tuple(code.clone(), is_type, &elems);
            }
            // The members are reads of the record the unbox holds (`@FR-B-View`): typed as owners,
            // each was released beside that record where an `if` chooses it.
            let mut held = Self::unboxed_member_types(code, &elems);
            // A member refused for its width (`@FR-I-Narrow`) is typed as its slot, so that no
            // later check says it again.
            if !self.first_pass
                && !self.in_explicit_cast
                && let Type::Tuple(slots) = should.base()
            {
                for i in self.refuse_narrow_members(slots, &elems) {
                    held[i] = slots[i].clone();
                }
            }
            return self.convert(code, &Type::Tuple(held), should);
        }
        if self.unboxes_stored_tuple(is_type, should) {
            // A `Value::Null` here is the shape-only probe the Tuple→Tuple arm above
            // runs for a non-literal source; there is no expression to unbox.
            if !self.first_pass && !matches!(code.unspan(), Value::Null) {
                // The DESTINATION spellings, not the stored ones.  `unbox_tuple_from_dbref`
                // re-derives the `__tuple<…>` def from what it is handed, and the def is
                // NAMED by the source-level spelling — so handing it a tagged member yields
                // `__tuple<__nullable<S>,integer>`, a different def with different offsets,
                // and every member after it reads at the wrong one.  Passing the destination
                // types re-derives the SAME def the value is stored in, and each member's
                // declared type is what tells the unboxer to read a tagged slot through its
                // tag.  Offsets and types then come from one def, which is the same rule the
                // write side answers.
                let dst_elems = match should {
                    Type::Tuple(elems) => elems.clone(),
                    _ => self.stored_tuple_elements(is_type),
                };
                *code = self.read_stored_tuple(code.clone(), is_type, &dst_elems);
            }
            return true;
        }
        // loft#1065 — `should.base()`, so a variant literal lands in a NULLABLE struct-enum
        // as readily as in a bare one.  `s: Shape? = Shape::Circle { r: 7 }` was refused
        // ("cannot change type from Shape? to Circle") while `s: Shape = …` beside it was
        // accepted, and a no-payload `Shape::Dot` was accepted either way — so the `?` was
        // the axis and only for the variants that carry a record.  Whether the slot may be
        // absent says nothing about which variants it can hold.
        if let (Type::Reference(ref_tp, _), Type::Enum(enum_tp, true, _)) = (is_type, should.base())
        {
            for a in self.data.def(*enum_tp).attributes() {
                if a.name == self.data.def(*ref_tp).name() {
                    return true;
                }
            }
            // @PLN25 — a nullable struct SOURCE (`Reference(S)`, possibly the null
            // sentinel) flows into a synthetic `__nullable<S>` field.  Accept it here;
            // `handle_field` emits the wrap (null → discriminant 0, present → `Some`).
            if self.data.def(*enum_tp).name
                == format!("__nullable<{}>", self.data.def(*ref_tp).name())
            {
                return true;
            }
        }
        // @PLN25 single-payload — the REVERSE coercion: a `__nullable<S>` value flows
        // into a dense `S` slot (`f(v[i])` where `fn f(r: S)`, a `??` result, a
        // dense-local assign, a return).  The dense `S` IS the `Some` variant's inline
        // `payload` field, so unwrap by SUB-REFERENCING the payload — the sub-ref is a
        // valid dense `S` reference (it shares S's offset table), with NO copy.
        // (NOTE: the by-REF `&S` arg form is NOT handled here — a sub-ref reaches the
        // arg path as a by-VALUE `Reference` and gets copied, so a `&mut` write would not
        // propagate.  That seam is handled at the call-arg site, not in `convert`.)
        if let (Type::Enum(enum_d, true, _), Type::Reference(struct_d, _)) = (is_type, should)
            && self.data.def(*enum_d).name
                == format!("__nullable<{}>", self.data.def(*struct_d).name())
        {
            if !self.first_pass {
                let enum_d = *enum_d;
                let struct_d = *struct_d;
                let some_d = self.data.variant_of(enum_d, "Some");
                if some_d != u32::MAX {
                    // `get_val` for an INLINE struct field produces a sub-ref (pos+offset),
                    // not a pointer deref — the same form the field-access unwrap uses
                    // (fields.rs).  A raw `OpGetField` with the struct type would deref the
                    // payload bytes as a DbRef → garbage.  The payload IS dense `S`.
                    let payload_pos = u32::from(
                        self.database
                            .position(self.data.def(some_d).known_type(), "payload"),
                    );
                    *code = self.get_val(
                        &Type::Reference(struct_d, crate::data::Deps::none()),
                        false,
                        payload_pos,
                        code.clone(),
                        u32::MAX,
                    );
                }
            }
            return true;
        }
        // @PLN25 E2 — a synth `__nullable<S>` value used as a BOOLEAN (a condition
        // or bool arg, e.g. `if hash[k]` / `assert(hash[k])`) coerces to its
        // truthiness = "is present" = discriminant != 0.  Read the disc directly
        // (`OpGetEnum` @ offset 0, which has the rec==0 null-record guard, so an
        // ABSENT lookup result — rec 0 — reads disc 0 = not present), mirroring the
        // inline branch of `null_check_builder`.  Without this the raw nullable
        // DbRef reaches the bool context and native emits `(DbRef) as u8`;
        // a dense `Reference` lookup gets `OpConvBoolFromRef` on the same path.
        if let (Type::Enum(enum_d, true, _), Type::Boolean) = (is_type, should)
            && self.data.def(*enum_d).name.starts_with("__nullable<")
        {
            if !self.first_pass {
                let get_enum = self.cl("OpGetEnum", &[code.clone(), Value::Int(0)]);
                let disc = self.cl("OpConvIntFromEnum", &[get_enum]);
                let is_null = self.cl("OpEqInt", &[disc, Value::Int(0)]);
                *code = self.cl("OpNot", &[is_null]);
            }
            return true;
        }
        if let Type::RefVar(ref_tp) = is_type
            && self.convert(code, ref_tp, should)
        {
            return true;
        }
        // loft#2146, `@FR-B-Ref-Lvalue` — a nullable struct SLOT (a field `b.s`, an element of
        // a `vector<S?>`, stored inline as `__nullable<S>`) handed to a `&S?` parameter.  The
        // slot holds a four-byte record pointer, `0` when absent (loft#1071), which no `&S?`
        // link can name: the link reads and writes a handle.  So the slot is linked through an
        // OWNED temp — null when the slot is absent, else its own copy of the payload, so a
        // whole-value write-back in the callee releases the copy and never the holder's store —
        // and the temp is stored back with the slot's own write once the call returns
        // (`call_nr` places both halves around the call).  The argument stays the bare
        // `OpCreateStack(temp)` both backends pass as a link.
        if let Type::RefVar(ref_tp) = should
            && let Type::Optional(inner) = &**ref_tp
            && let Type::Reference(struct_d, _) = &**inner
            && let Type::Enum(enum_d, true, _) = is_type
            && self.data.def(*enum_d).name
                == format!("__nullable<{}>", self.data.def(*struct_d).name())
        {
            if !self.first_pass {
                let (struct_d, syn) = (*struct_d, *enum_d);
                let kt = Value::Int(i32::from(self.data.def(struct_d).known_type()));
                let held = Type::Optional(Box::new(Type::Reference(struct_d, Deps::none())));
                let slot = code.clone();
                let read = self.emit_nullable_slot_read(syn, slot.clone(), is_type);
                // The view BORROWS the holder's store — typed with its deps, as the slot read's
                // own name is — so neither backend copies the payload into it; the one copy is
                // the temp's below.
                let viewed = Type::Optional(Box::new(
                    Type::Reference(struct_d, Deps::none()).with_deps_of(is_type),
                ));
                let view = self.link_carrier(&viewed);
                self.vars.set_skip_free(view);
                self.vars.mark_inline_ref(view);
                let tmp = self.link_carrier(&held);
                let absent = self.cl("OpRefIsNull", &[Value::Var(view)]);
                let present = self.cl("OpNot", &[absent]);
                let mint = self.cl("OpDatabase", &[Value::Var(tmp), kt.clone()]);
                let copy = self.cl("OpCopyRecord", &[Value::Var(view), Value::Var(tmp), kt]);
                let sentinel = self.cl("OpNullRefSentinel", &[]);
                self.pending_arg_pres.extend([
                    v_set(view, read),
                    v_set(tmp, sentinel.clone()),
                    v_if(present, Value::Insert(vec![mint, copy]), Value::Null),
                ]);
                let mut post = vec![self.nullable_slot_write_from(syn, &slot, tmp, false)];
                // The slot took its own copy of whatever the temp holds — the payload copy,
                // or the store a write-back installed — so the temp releases it here and is
                // left at the sentinel, which a loop's next pass and the scope exit find empty.
                post.push(self.cl("OpFreeRef", &[Value::Var(tmp)]));
                post.push(v_set(tmp, sentinel));
                self.pending_arg_posts.extend(post);
                *code = self.cl("OpCreateStack", &[Value::Var(tmp)]);
            }
            return true;
        }
        // @PLN25 single-payload — a `__nullable<S>` value flows into a `&S` (`RefVar(Reference
        // (S))`) parameter (`fn f(r: &S)` that may MUTATE through `r`).  Unwrap to the payload
        // sub-ref, then pass it BY-REFERENCE via a work-ref + `OpCreateStack` (with `skip_free`,
        // since the work-ref holds only a borrowed DbRef into the element, not its own store) —
        // exactly the complex-expression by-ref path below.  A `&mut` write through the sub-ref
        // then propagates straight back to the source element's payload.  This must run BEFORE
        // the `ref_tp.is_equal(is_type)` arm (which fails: `Reference(S)` != `Enum(__nullable<S>)`).
        if let Type::RefVar(ref_tp) = should
            && let Type::Reference(struct_d, _) = &**ref_tp
            && let Type::Enum(enum_d, true, _) = is_type
            && self.data.def(*enum_d).name
                == format!("__nullable<{}>", self.data.def(*struct_d).name())
        {
            if !self.first_pass {
                let struct_d = *struct_d;
                let enum_d = *enum_d;
                let some_d = self.data.variant_of(enum_d, "Some");
                if some_d != u32::MAX {
                    let payload_pos = u32::from(
                        self.database
                            .position(self.data.def(some_d).known_type(), "payload"),
                    );
                    let dense = Type::Reference(struct_d, Deps::none());
                    let sub = self.get_val(&dense, false, payload_pos, code.clone(), u32::MAX);
                    let wv = self.link_carrier(&dense);
                    self.vars.set_skip_free(wv);
                    *code = Value::Insert(vec![
                        v_set(wv, sub),
                        self.cl("OpCreateStack", &[Value::Var(wv)]),
                    ]);
                }
            }
            return true;
        }
        // tuples.md T-Ref — a tuple LOCAL passed to a `&(…)` parameter whose elements are
        // not all scalars.  The parameter is a reference to the `__tuple<…>` record, and the
        // local is a stack tuple on pass 1: record that it must be BUILT as that record, and
        // let pass 1 through.  On pass 2 the bind has already made it one, so a stack tuple
        // still arriving here is not a local this function declares (a by-value parameter,
        // a projection), and a link cannot name it — B-Ref-Reshape's rule: refuse rather
        // than downgrade to a copy.
        if let Type::RefVar(ref_tp) = should
            && let Type::Reference(d, _) = &**ref_tp
            && self.data.def(*d).name().starts_with("__tuple<")
            && let Type::Tuple(elems) = is_type
            && crate::data::ref_tuple_is_record(elems)
        {
            // `@FR-T-Ref-Src` — a vector element or a struct field of tuple type, read with
            // its address: the parameter names that record, through a borrowed work-ref as
            // any `&S` argument that is not a variable is passed.
            if !self.first_pass
                && let Some(dbref) = Self::stored_tuple_dest(code)
                && dbref.is_place_read(&self.data)
            {
                // Typed as the place's VIEW (it borrows the container), so neither backend
                // copies the element into a store of its own.  Pass 2 only, so it draws from
                // the pass-2 sequence (loft#848).
                let mut rec = (**ref_tp).clone();
                if let Some(root) = dbref.base_var() {
                    rec = rec.depending(root);
                }
                let wv = self.vars.work_refs_p2(&rec, &mut self.lexer);
                self.vars.set_skip_free(wv);
                *code = Value::Insert(vec![
                    v_set(wv, dbref),
                    self.cl("OpCreateStack", &[Value::Var(wv)]),
                ]);
                return true;
            }
            if let Value::Var(v) = code.unspan() {
                self.ref_linked_tuple_locals
                    .insert((self.context, self.vars.name(*v).to_string()));
            }
            if !self.first_pass {
                let what = match code.unspan() {
                    Value::Var(v) if self.vars.is_argument(*v) => "a by-value parameter",
                    Value::Var(_) => "a variable this function did not declare",
                    _ => "not a tuple variable",
                };
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "a `&(…)` reference tuple with a heap element links to a tuple LOCAL \
                     of the calling function, and this argument is {what} — bind it to a \
                     local first and pass that"
                );
            }
            return true;
        }
        // Matched through the SLOT.  A `&τ?` parameter's referent is
        // `Optional(τ)` while the argument expression reads as plain `τ` (`Optional(τ)`
        // shares `τ`'s storage, and the read yields the base), so an exact comparison
        // answered no and the argument was passed BY VALUE with no `OpCreateStack` — the
        // callee then deref'd a plain integer as a stack ref and the store accessor went out
        // of bounds.  Nullability is @FR-N-Store's question, asked where a value lands, not
        // what decides whether this argument is a LINK.
        if let Type::RefVar(ref_tp) = should
            && (ref_tp.is_equal(is_type) || ref_tp.base().is_equal(is_type.base()))
        {
            // #266: a receiver/argument that is ITSELF an already-borrowed
            // reference (its declared var type is `RefVar(_)`, e.g. a `&self`
            // parameter) must be forwarded to a `&`-parameter by VALUE, not
            // re-wrapped in `OpCreateStack`.  A borrowed-reference var's slot
            // already holds a DbRef that points one level up (toward the
            // owning struct); `OpCreateStack` would build a DbRef pointing at
            // *that slot*, so the callee's single `OpGetStackRef` deref lands
            // on the borrowing frame instead of the struct — the inner
            // method's writes hit the stack store and never persist (and
            // clobber the caller's reference slot).  Passing the var through
            // unchanged gives the callee exactly the same live borrow the
            // current frame holds.  Native passes the reference by the Rust
            // ABI and is immune, so this is interpreter-correctness parity.
            // Only non-text references need this — `&text` borrows have their
            // own work-text copy semantics handled in the Text arm below.
            if let Value::Var(v) = code
                && matches!(self.vars.tp(*v), Type::RefVar(vinner) if vinner.is_equal(ref_tp))
            {
                // `@FR-N-Guard` — the callee may write the place: what was proven ends here.
                let v = *v;
                self.end_proofs_of(v);
                return true;
            }
            if matches!(**ref_tp, Type::Text(_)) {
                // Text → &text: use OpCreateStack for plain variables (write-back),
                // allocate a work-text copy for complex expressions (read-only).
                let orig = std::mem::replace(code, Value::Null);
                if let Value::Var(v) = &orig {
                    // `@FR-N-Guard` — handed to a `&` parameter: what was proven ends here.
                    self.end_proofs_of(*v);
                    *code = self.cl("OpCreateStack", &[orig]);
                } else if let Value::TupleGet(t, i) = orig.unspan() {
                    // `@FR-T-Record` / `@FR-B-Ref-Lvalue` — a tuple's text member is a place: the
                    // parameter links to it, as `&s` links to a text local, so the callee's write
                    // reaches the tuple.  A member no link can honour is refused, never copied —
                    // a work copy would take the write and drop it.
                    let (t, i) = (*t, *i);
                    if let Some(place) = self.scalar_place_ref(&orig) {
                        *code = place;
                    } else {
                        if let Err(elem) = self.linkable_tuple_member(t, i) {
                            self.refuse_tuple_member_link(t, &elem, i);
                        }
                        *code = orig;
                    }
                } else {
                    let wv = self.vars.work_text(&mut self.lexer);
                    let mut ls = Vec::new();
                    if orig != Value::Text(String::new()) {
                        ls.push(self.cl("OpAppendText", &[Value::Var(wv), orig]));
                    }
                    ls.push(self.cl("OpCreateStack", &[Value::Var(wv)]));
                    *code = v_block(
                        ls,
                        Type::Reference(self.data.def_nr("reference"), Deps::frame1(wv)),
                        "text_ref",
                    );
                }
            } else {
                let orig = std::mem::replace(code, Value::Null);
                if let Some(linked) = self.slot_cell_argument(should, &orig) {
                    *code = linked;
                } else if let Value::Var(v) = orig {
                    self.note_handed_local(v);
                    // `@FR-N-Guard` — the callee may write the local: what was proven ends here.
                    self.end_proofs_of(v);
                    // @PLN167 decision 1 — handed to a `&` parameter, a narrow local holds its
                    // field encoding from here on (`Variable::linked_narrow`).
                    self.vars.set_linked_narrow(v);
                    // @C118 — a null collection local is given its slot before the callee
                    // links to it, or an append in the callee has no place to land.
                    let mut ls = self.null_local_slot(v);
                    let create = self.cl("OpCreateStack", &[orig]);
                    *code = if ls.is_empty() {
                        create
                    } else {
                        ls.push(create);
                        Value::Insert(ls)
                    };
                } else if crate::data::is_scalar(ref_tp)
                    && Self::is_amp_place(&orig, &self.data)
                    && let Some(place) = self.scalar_place_ref(&orig)
                {
                    // A scalar field or element: the parameter links to the place itself, the
                    // reference the `&` bind would hold (@FR-B-Ref-Lvalue).  A copy in a work
                    // variable would take the callee's write and drop it.
                    *code = place;
                } else if let Value::TupleGet(t, i) = orig.unspan()
                    && let Err(elem) = self.linkable_tuple_member(*t, *i)
                {
                    // A tuple member no link can honour: refused, never copied (the copy would
                    // take the callee's write and drop it).  The argument stays in the call, so
                    // the refusal is the only diagnostic.
                    let (t, i) = (*t, *i);
                    self.refuse_tuple_member_link(t, &elem, i);
                    *code = orig;
                } else {
                    // produce a `Value::Insert` so that scope
                    // analysis (`scopes::scan_args`) hoists the
                    // pre-call Set into the enclosing statement list.
                    // Insert does not form a scope, so the work-ref
                    // lives at function scope and its slot survives
                    // the call.  Using `v_block` instead would create
                    // a block scope whose exit FreeStack clobbers the
                    // ref-target bytes and corrupts preceding args.
                    //
                    // The work-ref holds only a COPY of an existing
                    // DbRef — it does not own a store — so tell
                    // scopes to suppress the scope-exit `OpFreeRef`.
                    // Without `skip_free`, the shared store would
                    // be decremented once per call and eventually
                    // reach ref_count 0, dangling the caller's
                    // owning reference across loop iterations.
                    //
                    // Pass-2 ONLY: `skip_free` is a GLOBAL per-var bit on a
                    // NAME-pooled work-ref (`__ref_N`, counter-numbered per
                    // pass), and it persists in the stored var table across
                    // the pass boundary.  When the two passes' `work_refs`
                    // call sequences differ, pass 1's carrier NAME can be
                    // pass 2's OWNED literal temp — the pass-1 stamp then
                    // disarms that temp's scope-exit free and its store
                    // leaks (the p179 `&`-field-arg cell; the counter-
                    // coupling hazard, COMPILER.md).  Pass-1 IR is discarded,
                    // so the stamp's only lasting effect IS the poison.
                    let wv = self.link_carrier(is_type);
                    if !self.first_pass {
                        self.vars.set_skip_free(wv);
                        // The carrier links the place (`@FR-B-Ref-Lvalue`): a value struct's
                        // bind copies, this one does not (P5-D2).
                        self.vars.set_place_argument_link(wv);
                    }
                    *code = Value::Insert(vec![
                        v_set(wv, orig),
                        self.cl("OpCreateStack", &[Value::Var(wv)]),
                    ]);
                }
            }
            return true;
        }
        let mut check_type = is_type;
        let r = Type::Reference(self.data.def_nr("reference"), Deps::none());
        let e = Type::Enum(0, false, Deps::none());
        if let Type::Vector(_nr, _) = is_type {
            if let Type::Vector(v, _) = should
                && v.is_unknown()
            {
                return true;
            }
        } else if let Type::Reference(_, _) = is_type {
            if matches!(*should, Type::Reference(0, _)) {
                return true;
            }
            check_type = &r;
        } else if crate::parser::vectors::is_keyed(is_type) {
            // A keyed-collection handle IS a `DbRef`, so it satisfies a bare
            // `reference` parameter unchanged — no conversion op.  Used by the
            // store builtins (`store_persist_copy`, `store_load*`), which act on the
            // whole dedicated Store regardless of the collection kind.
            if let Type::Reference(rd, _) = should
                && *rd == self.data.def_nr("reference")
            {
                return true;
            }
        } else if let Type::Enum(_, false, _) = is_type {
            if *should == e {
                return true;
            }
            check_type = &e;
        }
        // @PLN25: a null literal returned/assigned where a COLLECTION is expected becomes
        // the null sentinel (store_nr=u16::MAX), reusing the reference sentinel producer
        // — distinct from an empty `[]` (a valid store with length 0).
        //
        // @FR-L-Null, through the one home `vectors::is_collection` rather than a hand-
        // spelled variant list: every store-backed collection has the same twelve-byte slot,
        // so the same thing means absent in all of them.  Spelled `Type::Vector` alone, the
        // five KEYED kinds kept a bare `Value::Null` — which writes nothing — and the
        // scope-exit `OpFreeRef` then read the untouched bytes as store #0 and tried to free
        // the STACK, exactly the fault the struct-enum arm below records for its own shape.
        // `base()` for the same reason that arm gives: the shape needing this most is the
        // nullable one (`h: hash<S[k]>? = null`).
        if *is_type == Type::Null && Self::is_collection_type(should.base()) {
            let sentinel_nr = self.data.def_nr("OpNullRefSentinel");
            *code = Value::Call(sentinel_nr, vec![]);
            return true;
        }
        // loft#1065 — and a STRUCT-enum target, for the same reason: its slot is a
        // twelve-byte `DbRef`, so the only thing that can mean absent in it is the
        // reference sentinel.  Read through `base()`, because the shape that needs this
        // most is the nullable one (`s: Shape? = null`) — without it the slot kept a bare
        // `Value::Null`, which writes nothing, and the scope-exit `OpFreeRef` then read
        // the untouched bytes as store #0 and tried to free the STACK ("a stack-record
        // ref was treated as an owned heap store", BUG #306).
        if *is_type == Type::Null
            && matches!(should.base(), Type::Enum(_, true, _) | Type::Iterator(..))
        {
            let sentinel_nr = self.data.def_nr("OpNullRefSentinel");
            *code = Value::Call(sentinel_nr, vec![]);
            return true;
        }
        // @PLN102 — `null` assigned to a value-enum target (`n: Color? = null`, a
        // return, an arg, a field) must become the enum's typed null
        // (`OpConvEnumFromNull` → the 255 sentinel), NOT stay a bare `Value::Null`
        // (byte 0).  The `FromNull` loop below matches by RETURN type, but
        // `OpConvEnumFromNull` returns the generic `enumerate`, never `is_equal` to a
        // specific `Enum(Color)` — so the conversion was skipped and the slot held 0
        // while every consumer (`== null`, `??`, `!`, `{n}`) tests the 255 sentinel,
        // leaving the value un-null-checkable.  Mirrors `Parser::null`'s Enum arm.
        // Inline `__nullable<S>` fields keep their own disc-0 representation (excluded);
        // a value-enum VECTOR element has no wired per-element null and is rejected in
        // `parse_vector` (which no longer relies on this convert failing).
        //
        // loft#1065 — the `false` is load-bearing: THREE shapes share the `Type::Enum`
        // spelling and take three different nulls, and this arm is only right for one of
        // them.  A VALUE enum is a discriminant byte, so its null is the `255` sentinel.
        // A STRUCT-enum is carried as a twelve-byte `DbRef`, so its null is the reference
        // sentinel — `formal/types.md` derives the representation from the base type's
        // storage, and a handle's is `nullref`.  Undiscriminated, this wrote one byte
        // into a handle slot: `--interpret` then read the slot as a live ref and tripped
        // its own store-lifetime guard, and `--native` would not compile at all
        // (`non-primitive cast: u8 as loft::keys::DbRef`).
        if *is_type == Type::Null
            && let Type::Enum(tp, false, _) = should.base()
            && !self.data.def(*tp).name.starts_with("__nullable<")
        {
            *code = self.cl(
                "OpConvEnumFromNull",
                &[Value::Int(i32::from(self.data.def(*tp).known_type()))],
            );
            return true;
        }
        // loft#1028 — the target is still a TYPE VARIABLE, so which null this is has not
        // been decided yet.  A template's `T` is an attribute-less placeholder STRUCT, so
        // the `Reference` arm of the loop below wins and every monomorph keeps
        // `OpNullRefSentinel`: a 12-byte DbRef written into whatever slot `T` turned out
        // to be.  Substitution rewrites the TYPE and leaves the already-chosen OP, and
        // nothing downstream re-asks.  The interpreter then read the sentinel's own bytes
        // back as the answer — `65535` for an `integer`, U+FFFF for a `character`, a
        // denormal for a `float`, the empty text for a `text` — while `--native` refused
        // the program outright, `DbRef` having no `Display`.  A `boolean` came out right,
        // but by coincidence: the sentinel's low byte is `0xFF`, which is also boolean
        // null, so it is a control that does not control.
        //
        // Stamp the site and let `rewrite_generic_type_defaults` re-run THIS conversion
        // once `T` is concrete, exactly as loft#1016 does for that declaration's DEFAULT
        // and loft#1020 for its `== null`.  Re-running the same dispatch rather than
        // answering here is what keeps one spelling of "what is `τ`'s null?" — minting a
        // second would answer it twice (`formal/types.md`).  The wrapped sentinel keeps the template's
        // own IR as well-formed as it was — a template is type-checked and slot-allocated
        // even though it never runs — and the rewrite discards it.
        // A bare `null` written THROUGH a `&` link is a null value of the SLOT
        // (`@FR-C-Ref` on the write side: a `&τ` reads and writes as its referent).  Asked
        // against the LINK type, no `OpConv…FromNull` returns a `&integer?`, the conversion
        // failed, and the whole store was dropped in silence — `q = null` through a link
        // left the source holding its old value on both backends, with nothing said.
        if *is_type == Type::Null
            && let Type::RefVar(inner) = should
        {
            let inner = inner.as_ref().clone();
            return self.convert(code, is_type, &inner);
        }
        if *is_type == Type::Null
            && let Type::Reference(target, _) = should.base()
            && self.data.is_type_var_placeholder(*target)
        {
            let placeholder = Value::Call(self.data.def_nr("OpNullRefSentinel"), vec![]);
            *code = v_block(vec![placeholder], should.clone(), Self::TV_NULL_BLOCK);
            return true;
        }
        // @PLN99 Arc C — a struct/reference-returning user conversion carries a hidden
        // destination parameter (attributes() > 1), so it must go through `call_nr` (whose
        // `add_defaults` appends the dest).  But `call_nr` needs `&mut self`, and this scan
        // borrows `self.data` immutably — so record the winner and dispatch it AFTER the loop.
        let mut struct_conv: Option<u32> = None;
        for &dnr in self.data.get_possible("OpConv", &self.lexer) {
            if self.data.def(dnr).name().ends_with("FromNull") {
                if *is_type == Type::Null {
                    if matches!(self.data.def(dnr).returned(), Type::Reference(_, _))
                        && let Type::Reference(_, _) = *should
                    {
                        // Use the non-allocating sentinel instead of OpConvRefFromNull so that
                        // null comparisons (`s == null`, `s != null`) do not leak a store.
                        let sentinel_nr = self.data.def_nr("OpNullRefSentinel");
                        *code = Value::Call(sentinel_nr, vec![]);
                        return true;
                    } else if self.data.def(dnr).returned().is_equal(should) {
                        *code = Value::Call(dnr, vec![]);
                        return true;
                    }
                }
            } else if self.data.converts_with(dnr, check_type, is_type, should) {
                // @PLN99 Arc C — for a `Reference` source, `check_type` was flattened to the
                // generic `reference` (line ~2408) so stdlib `OpConv…FromRef` match any handle.
                // That hides a specific struct→struct user conversion (`fn OpConvBFromA(a: A)`),
                // so we ALSO try the concrete `is_type`.  The `returned().is_equal(should)` guard
                // keeps this exact: a candidate only wins when BOTH its source and target align.
                if self.data.attributes(dnr) > 1 {
                    struct_conv = Some(dnr); // struct-returning: dispatch after the loop
                    break;
                }
                // A character LITERAL met as an integer is its code point: the literal is
                // spelled `OpConvCharacterFromInt(cp)`, so the conversion would only undo it
                // (`c == 'x'` compared through three conversions on every evaluation).  Not for
                // NUL, the character null, which converts to the integer null rather than 0.
                if self.data.def(dnr).name() == "OpConvIntFromCharacter"
                    && let Value::Call(inner, args) = code.unspan()
                    && self.data.def(*inner).name() == "OpConvCharacterFromInt"
                    && let [arg] = args.as_slice()
                    && let Value::Int(cp) = arg.unspan()
                    && *cp != 0
                    && u32::try_from(*cp).ok().and_then(char::from_u32).is_some()
                {
                    *code = Value::Int(*cp);
                    return true;
                }
                self.fraction_lost(dnr, code);
                // Stdlib primitive conversions (attributes() == 1) keep the direct Call.
                *code = Value::Call(dnr, vec![code.clone()]);
                return true;
            }
        }
        if let Some(dnr) = struct_conv {
            // Pass the CONCRETE source type (`is_type`), not the flattened `check_type` —
            // `process_call_args` needs the real type to wire the argument.  A Null result
            // means the arg couldn't be wired; leave `code` untouched and report no match.
            let src = code.clone();
            let rtp = self.call_nr(
                code,
                dnr,
                &[src],
                std::slice::from_ref(is_type),
                false,
                &[],
                None,
            );
            if rtp == Type::Null {
                return false;
            }
            // The conversion allocated a fresh owned store; hand its real return type
            // (Owned deps) to the `as` handler so it does NOT graft the source's deps.
            self.conv_owned_result = Some(rtp);
            return true;
        }
        false
    }

    /// Does casting `is_type` to `should` ALLOCATE — hand back a store of its own
    /// rather than a view of what it read?
    ///
    /// True for a text source and a heap target: the only way to answer a `vector`
    /// or a struct `ref` from text is to intern it into a new store, which is what
    /// `OpCastVectorFromText` (`db_from_text`) does. Every other cast either
    /// produces a scalar, where ownership means nothing, or reinterprets a handle it
    /// was given.
    ///
    /// Asked of the two TYPES rather than of the op that gets emitted, because the
    /// answer has to be the same on both parse passes — pass 1 has not resolved the
    /// op table yet, and its answer is the one that freezes the signature (see
    /// `cast_allocated`).
    pub(super) fn cast_allocates(is_type: &Type, should: &Type) -> bool {
        matches!(is_type, Type::Text(_))
            && matches!(
                should,
                Type::Vector(_, _) | Type::Reference(_, _) | Type::Enum(_, true, _)
            )
    }

    /// The type a text read as a list of `elem` names to the runtime: the list's own `list`, or,
    /// where its storage does not say what `elem` declares, the record that wraps such a list,
    /// whose field does (`Stores::text_shape`): the range of a number (`@FR-L-Narrow-Spare`), and
    /// elements that may be null (`@FR-N-Dense`).
    pub(super) fn text_list_type(&mut self, elem: &Type, list: u16) -> u16 {
        let tp = Type::Vector(Box::new(elem.without_deps()), crate::data::Deps::none());
        if crate::typedef::declared_range(&tp, &self.database, list).is_none()
            && crate::typedef::nullable_elements(&tp) == 0
        {
            return list;
        }
        let wrapper = self.data.vector_def(&mut self.lexer, elem);
        if self.data.def(wrapper).known_type() == u16::MAX {
            crate::typedef::fill_database(&mut self.data, &mut self.database, wrapper);
        }
        self.data.def(wrapper).known_type()
    }

    /// Record that this cast ALLOCATED its result, so the `as` handler hands back
    /// `should` as written instead of grafting the source's deps onto it.
    ///
    /// Call it for any cast that allocates, the same way `convert`'s allocating user
    /// conversions do. `text as Struct` / `text as vector<T>` intern the text into a
    /// NEW store, so grafting makes the result read as a view of the text it parsed
    /// rather than as the fresh value it is. A borrow crossing a function
    /// return is then delivered as one, and the return-buffer machinery renames its
    /// source onto `__retbuf`: a text local retyped to the record type and sharing
    /// its slot, or a lifted temp bound as the buffer with the cast's value dropped on the
    /// floor (an empty vector, silently).
    ///
    /// The return-buffer decisions run on PASS 1 and freeze the signature, so this
    /// must be set on both passes. A pass-2-only correction arrives after the text
    /// local has already become a parameter, and nothing later can take that back.
    pub(super) fn cast_allocated(&mut self, should: &Type) {
        self.conv_owned_result = Some(should.without_deps());
    }

    /// `@FR-F-Render` — `t as (integer, text)`, the cursor at the `(`: a text read as the tuple it
    /// writes, `(1,"a")`, as `t as vector<integer>` reads a list.  The answer is the record a
    /// tuple is stored as, as a call's is.
    pub(super) fn parse_tuple_cast(&mut self, code: &mut Value, ctp: &mut Type) {
        let Some(target) = self.parse_type_full(u32::MAX, false) else {
            diagnostic!(self.lexer, Level::Error, "Expect type after as");
            return;
        };
        if target.any_node(&mut Type::is_unknown) {
            // A member's type declared below is known on the second pass.
            *ctp = target;
            return;
        }
        if !matches!(ctp.peel_link().base(), Type::Text(_)) {
            if !self.first_pass && !ctp.is_unknown() && !matches!(ctp.base(), Type::Never) {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "only a text is read as a tuple: `as {}` stands after a {}",
                    target.source_name(&self.data),
                    ctp.source_name(&self.data),
                );
            }
            *ctp = target;
            return;
        }
        let record = match target.base() {
            Type::Tuple(elems) => match self.data.tuple_def(&mut self.lexer, elems) {
                u32::MAX => target.clone(),
                d => {
                    if !self.first_pass {
                        crate::typedef::lay_out_late(&mut self.data, &mut self.database, d);
                    }
                    Type::Reference(d, crate::data::Deps::none())
                }
            },
            other => other.clone(),
        };
        if !self.first_pass
            && let Some(reason) = self.data.parse_unfillable(&record)
        {
            diagnostic!(
                self.lexer,
                Level::Error,
                code = "text-parse-may-leave-a-field-unfilled",
                "`as {}` asserts the text fills every member, and it cannot: {reason}",
                target.source_name(&self.data),
            );
        }
        // (A null text reads as no member at all: each takes its type's default.)
        let source = ctp.peel_link().base().clone();
        self.cast(code, &source, &record, false);
        *ctp = self.conv_owned_result.take().unwrap_or(record);
    }

    /// Cast a type to another type when possible
    /// Returns false when impossible.  `checked` is the form that may miss, `as T?` or `as T ?? d`
    /// (`@FR-N-Cast?`).
    #[expect(
        clippy::too_many_lines,
        reason = "one arm per source and target type pair the cast admits"
    )]
    pub(super) fn cast(
        &mut self,
        code: &mut Value,
        is_type: &Type,
        should: &Type,
        checked: bool,
    ) -> bool {
        if Self::cast_allocates(is_type, should) {
            self.cast_allocated(should);
        }
        if self.first_pass {
            return true;
        }
        let mut should_nr = self.data.type_def_nr(should);
        let mut text_list = None;
        if let Type::Vector(c_tp, _) = should {
            let c_nr = self.data.type_def_nr(c_tp);
            // route through `vector_of` so narrow aliases
            // (vector<i32>, vector<u8>) get the correct narrow element
            // type — matching what fill_database registers for struct
            // fields.
            let tp = self.vector_of(c_tp);
            should_nr = self.data.check_vector(c_nr, c_tp, tp, self.lexer.pos());
            if Self::cast_allocates(is_type, should) {
                text_list = Some(self.text_list_type(c_tp, tp));
            }
        }
        let should_kt = if let Some(list) = text_list {
            list
        } else if should_nr == u32::MAX {
            u16::MAX
        } else {
            self.data.def(should_nr).known_type()
        };
        let is_nr = self.data.type_def_nr(is_type);
        let is_kt = if is_nr == u32::MAX {
            u16::MAX
        } else {
            self.data.def(is_nr).known_type()
        };
        if let Type::Reference(tp, _) = should
            && self.data.def(*tp).returned().is_equal(is_type)
            && matches!(is_type, Type::Enum(_, true, _))
        {
            let get_e = self.cl("OpGetEnum", &[code.clone(), Value::Int(0)]);
            let get = self.cl("OpConvIntFromEnum", &[get_e]);
            if let Value::Enum(nr, _) = self.data.def(*tp).attributes()[0].value {
                *code = v_if(
                    self.cl("OpEqInt", &[get, Value::Int(i32::from(nr))]),
                    code.clone(),
                    self.cl("OpConvRefFromNull", &[]),
                );
            }
            return true;
        }
        if matches!(is_type, Type::Text(_))
            && (matches!(should, Type::Enum(_, true, _) | Type::Reference(_, _))
                || (matches!(should, Type::Vector(_, _)) && should_kt != u16::MAX))
        {
            *code = self.cl(
                "OpCastVectorFromText",
                &[
                    code.clone(),
                    Value::Int(i32::from(should_kt)),
                    Value::Int(i32::from(checked)),
                ],
            );
            return true;
        }
        for &dnr in self.data.get_possible("OpCast", &self.lexer) {
            if self.data.attributes(dnr) == 1
                && self.data.attr_type(dnr, 0).is_same(is_type)
                && self.data.def(dnr).returned().is_same(should)
            {
                if let Type::Enum(tp, false, _) = should {
                    // `@FR-Op-EnumNum` — an integer names a variant of a plain enum only in `1..=n` (the variants
                    // in declaration order): outside it the cast answers null, as `0` and a
                    // null integer already do.  Unchecked, `4 as Color` was a value that
                    // printed `null` and was not null on the interpreter, and read past the
                    // variant names on the C backend (SIGSEGV).  The operand is bound once; the
                    // op takes the one operand it declares (a type number appended here was a
                    // surplus the C backend refused, so `i as Color` ran on one backend, @C170).
                    let variants = self
                        .data
                        .children_of(*tp)
                        .filter(|&c| self.data.def_type(c) == crate::data::DefType::EnumValue)
                        .count();
                    let tmp = self.create_unique("_enum_of", is_type);
                    let null = self.cl("OpConvIntFromNull", &[]);
                    let below = self.cl("OpLtInt", &[Value::Var(tmp), Value::Int(1)]);
                    let above = self.cl(
                        "OpLtInt",
                        &[
                            Value::Int(i32::try_from(variants).unwrap_or(i32::MAX)),
                            Value::Var(tmp),
                        ],
                    );
                    let named = v_if(below, null.clone(), v_if(above, null, Value::Var(tmp)));
                    *code = v_block(
                        vec![v_set(tmp, code.clone()), Value::Call(dnr, vec![named])],
                        should.clone(),
                        "enum of an integer",
                    );
                } else {
                    *code = Value::Call(dnr, vec![code.clone()]);
                    // `@FR-W-Name` — in a file under the 32-bit regime the `integer` a cast
                    // names is the `i32`: a float or a single that does not fit one reads null
                    // at the cast, not at whatever later stores the result (@PLN217).
                    if self.data.width32()
                        && matches!(is_type.base(), Type::Float | Type::Single)
                        && matches!(should.base(), Type::Integer(spec) if spec.is_width32())
                    {
                        let inner = std::mem::replace(code, Value::Null);
                        *code = self.cl("OpNarrow32", &[inner]);
                    }
                }
                return true;
            } else if self.data.attributes(dnr) == 2
                && self.data.attr_type(dnr, 0).is_same(is_type)
                && self.data.def(dnr).returned().is_same(should)
                && should_kt != u16::MAX
            {
                *code = Value::Call(dnr, vec![code.clone(), Value::Int(i32::from(should_kt))]);
                return true;
            } else if self.data.attributes(dnr) == 2
                && self.data.attr_type(dnr, 0).is_same(is_type)
                && self.data.def(dnr).returned().is_same(should)
                && is_kt != u16::MAX
            {
                *code = Value::Call(dnr, vec![code.clone(), Value::Int(i32::from(is_kt))]);
                return true;
            }
        }
        false
    }

    /// Validate that two types are equal
    pub(crate) fn can_convert(&mut self, test_type: &Type, should: &Type) -> bool {
        if *test_type != *should && !test_type.is_unknown() {
            // `(Slice-Value)` — a vector slice is a value wherever a vector is expected
            // (`Parser::convert` materialises it); a keyed slice is refused at its own site.
            if self.can_convert_optional(test_type, should) {
                return true;
            }
            if let (Type::Iterator(elm, ..), Type::Vector(want, _)) =
                (test_type.base(), should.base())
                && (elm.is_equal(want) || self.can_convert(elm, want))
            {
                return true;
            }
            if self.can_convert_tuple(test_type, should) {
                return true;
            }
            if let Type::RefVar(tp) = should
                && tp.is_equal(test_type)
            {
                return true;
            }
            // `@FR-C-Ref` — the mirror of that arm, on the argument side.  `convert` peels a
            // `RefVar` SOURCE before deciding (a `&τ` value satisfies whatever `τ` does),
            // and this predicate has to answer the same question or the two disagree.  They
            // did: `len(h)` on `h: &hash<Row[id]>` needs no conversion op — a bare
            // `hash` parameter takes any parameterised hash — so `convert` emitted nothing
            // and `validate_convert` then read the UNPEELED `&hash<Row[id]>` against the
            // bare-collection arm below, which matches only `Type::Hash`, and refused the
            // call.  The plain `hash<Row[id]>` spelling took that arm and compiled.
            if let Type::RefVar(inner) = test_type
                && self.can_convert(inner, should)
            {
                return true;
            }
            if let (Type::Enum(_e, _, _), Type::Enum(o, _, _)) = (test_type, should)
                && self.data.def(*o).name() == "enumerate"
            {
                return true;
            }
            if let (Type::Reference(r_nr, _), Type::Enum(e_nr, true, _)) = (test_type, should)
                && e_nr == r_nr
            {
                return true;
            }
            // @FR-C-Var — a VARIANT satisfies the enum it belongs to: `Reference(S) ⤳
            // Enum(E)` when `S ∈ variants(E)`.  The argument, return and struct-field
            // positions all accept `Named { … }` where a `Tagged` is declared, so a
            // predicate that answers *"may this value satisfy that slot"* has to say the
            // same — asked from a fourth position it said no, and the caller then read a
            // legal value as unrelated to the slot it was going into (`@FR-C-Var`).
            if let (Type::Reference(v_nr, _), Type::Enum(e_nr, _, _)) = (test_type, should)
                && self.data.def_type(*v_nr) == crate::data::DefType::EnumValue
                && self.data.def(*v_nr).parent == *e_nr
            {
                return true;
            }
            // @PLN25 E2 — a `__nullable<S>` value is accepted into a dense `S`
            // slot; `convert` emits the payload sub-ref (gap 2).
            if let (Type::Enum(enum_d, true, _), Type::Reference(struct_d, _)) = (test_type, should)
                && self.data.def(*enum_d).name
                    == format!("__nullable<{}>", self.data.def(*struct_d).name())
            {
                return true;
            }
            if let (Type::Enum(t, false, _), Type::Enum(s, false, _)) = (test_type, should)
                && *t == *s
            {
                return true;
            }
            // `@FR-Op-EnumNum` — a plain enum is its variant number only where the program asks
            // (`enum_number_asked`); `convert` says the same.
            if let (Type::Enum(_, false, _), Type::Integer(_)) = (test_type, should)
                && (self.enum_number_asked || self.first_pass)
            {
                return true;
            }
            if let Type::Reference(r, _) = should
                && *r == self.data.def_nr("reference")
                && let Type::Reference(_, _) = test_type
                && self.generic_type_name(test_type).is_none()
            {
                return true;
            }
            // A keyed-collection argument (hash / sorted / index / spatial)
            // also satisfies a bare `reference` parameter — its handle is a
            // `DbRef`.  Mirrors the `convert` branch; used by the store builtins.
            if let Type::Reference(r, _) = should
                && *r == self.data.def_nr("reference")
                && crate::parser::vectors::is_keyed(test_type)
            {
                return true;
            }
            // Bare collection parameter (sorted / hash / index / spatial)
            // accepts the corresponding parameterised collection
            // argument.  Mirrors how `Type::Vector(_, _)` matches via
            // is_same: the parameter type carries no element-type
            // constraint, so any concrete instantiation is structurally
            // compatible.  Used for stdlib helpers like `len(both: sorted)`.
            if let Type::Reference(r, _) = should {
                let r = *r;
                // Through the value's `?`: whether a keyed collection may be absent is
                // `@FR-N-Store`'s question, which `convert`'s junction has already asked and
                // warned about before this is reached, and it says nothing about which generic
                // parameter the collection is.  Matching the bare shape only refused
                // `len(h)` on a `hash<…>?` with a second verdict — after the warning — where a
                // `vector<…>?` warns and compiles.
                let (keyed, _) = test_type.peel_optional();
                let bare = (r == self.data.def_nr("sorted")
                    && matches!(keyed, Type::Sorted(_, _, _)))
                    || (r == self.data.def_nr("hash") && matches!(keyed, Type::Hash(_, _, _)))
                    || (r == self.data.def_nr("index") && matches!(keyed, Type::Index(_, _, _)))
                    || (r == self.data.def_nr("spatial") && matches!(keyed, Type::Radix(_, _, _)))
                    || (r == self.data.def_nr("trie") && matches!(keyed, Type::Trie(_, _, _)));
                if bare {
                    return true;
                }
            }
            // Text types with different dep lists are structurally compatible.
            if matches!((test_type, should), (Type::Text(_), Type::Text(_))) {
                return true;
            }
            // Function types with compatible params and return type.
            // loft#1540 — and the direction of `const`: a function whose parameter is plain may
            // not stand where the expected signature promises that parameter is `const`
            // (`ConstParams::stands_for`), or a caller trusting the promise hands a read-only
            // value to a function that may write it.
            if let (Type::Function(tp, tr, _, tc), Type::Function(sp, sr, _, sc)) =
                (test_type, should)
                && tc.stands_for(*sc)
                && tp.len() == sp.len()
                // `@FR-I-Break` — a parameter's `#break` is a hidden flag in the call: the two
                // types agree on it exactly.
                && tp
                    .iter()
                    .zip(sp.iter())
                    .all(|(a, b)| a.is_equal(b) && a.declares_break() == b.declares_break())
                && tr.is_equal(sr)
            {
                return true;
            }
            false
        } else {
            true
        }
    }

    fn can_convert_optional(&mut self, test_type: &Type, should: &Type) -> bool {
        let Type::Optional(should_inner) = should else {
            return false;
        };
        let (ti, _) = test_type.peel_optional();
        let fits = !matches!(
            (test_type.base(), should_inner.base()),
            (Type::Integer(a), Type::Integer(b)) if a.min < b.min || a.max > b.max
        );
        fits && (ti.is_equal(should_inner) || self.can_convert(ti, should_inner))
    }

    fn can_convert_tuple(&mut self, test_type: &Type, should: &Type) -> bool {
        if self.unboxes_stored_tuple(test_type, should) {
            return true;
        }
        if matches!(test_type, Type::Optional(_)) || matches!(should, Type::Optional(_)) {
            return false;
        }
        let (Type::Tuple(src_elems), Type::Tuple(dst_elems)) = (test_type.base(), should.base())
        else {
            return false;
        };
        src_elems.len() == dst_elems.len()
            && src_elems
                .iter()
                .zip(dst_elems.iter())
                .all(|(s, d)| s.is_equal(d) || self.can_convert(s, d))
    }

    /// loft#1382 — an arm-agreement mismatch deferred until statement position is known.
    pub(crate) fn arm_mismatch_report(&mut self, m: &ArmMismatch) {
        let (test, should, context, at) =
            (m.test.clone(), m.should.clone(), m.context.clone(), m.at);
        self.validate_convert(&context, &test, &should, &at);
    }

    pub(super) fn validate_convert(
        &mut self,
        context: &str,
        test_type: &Type,
        should: &Type,
        pos: &Position,
    ) {
        if !self.first_pass && !self.can_convert(test_type, should) {
            self.refuse_convert(context, test_type, should, pos);
        }
    }

    /// The refusal of [`Self::validate_convert`], for a caller that asked the question itself.
    pub(super) fn refuse_convert(
        &mut self,
        context: &str,
        test_type: &Type,
        should: &Type,
        pos: &Position,
    ) {
        // The block CONTEXT doubles as the internal name `parse_block` and `block_result`
        // key on, so the one that reads as a token gets a reader's spelling here — the
        // message says *"on a match arm"* beside the twin's *"on else"*, and the keying
        // stays untouched.
        let context = if context == "match_arm" {
            "a match arm"
        } else {
            context
        };
        // Plan-07 phase 6 (partial) — "expected E, got G on context"
        // reads the same direction as English ("we expected this,
        // we got that"); the old shape "G should be E on context"
        // forced a mental flip and confused users new to the
        // language.  `pos` is the offending value's start, captured at
        // parse time — the lexer cursor has drifted to the `;` by now.
        let want = should.source_name(&self.data);
        let have = test_type.source_name(&self.data);
        // Two DIFFERENT definitions can render the same name — loft#1094: a package
        // declaring `Frame` while a module beside it wildcard-imports a dependency
        // that also has one.  Then "expected Frame, got Frame" names the two types
        // identically and the reader has nothing to go on; the collision is exactly
        // what they need told, and it is the one case where the position of a TYPE
        // (rather than of the value) is the useful fact.
        //
        // The two can sit INSIDE a former as well — `vector<Fill>` against `vector<Fill>`
        // when two modules each declare a `Fill` (loft#2435) — so the pair is the first
        // two declared types, in the same place in both, that differ under one name.
        let pair = if want == have {
            self.same_named_pair(should, test_type)
        } else {
            None
        };
        if let Some((want_nr, have_nr)) = pair {
            // The pair is the whole type (`Fill`, `Fill?`), or the type a former holds,
            // named on its own after the former the reader wrote.
            let (named, former) = if want_nr == self.data.type_def_nr(should) {
                (want, String::new())
            } else {
                (
                    self.data.def(want_nr).name().to_string(),
                    format!("`{want}` with "),
                )
            };
            // @C101 — the program's type shadows a standard-library one wherever the bare
            // name is written; `std::` names the standard library's.
            let std_cure = if self.data.def(have_nr).source == crate::data::STD_SOURCE
                || self.data.def(want_nr).source == crate::data::STD_SOURCE
            {
                format!(
                    "; the program's `{named}` shadows the standard library's — write \
                     `std::{named}` where the standard library's is meant"
                )
            } else {
                String::new()
            };
            diagnostic_at!(
                self.lexer,
                pos,
                Level::Error,
                "expected {former}the `{named}` declared at {}, got the one declared at {} \
                 — two different types share this name on {context}{std_cure}",
                self.data.def(want_nr).position(),
                self.data.def(have_nr).position()
            );
        } else {
            let cure = self.enum_number_cure(test_type, should);
            let list_cure = self.present_list_cure(test_type, should);
            diagnostic_at!(
                self.lexer,
                pos,
                Level::Error,
                "expected {want}, got {have} on {context}{cure}{list_cure}"
            );
        }
    }
}

impl Parser {
    /// The first two DIFFERENT declared types that `a` and `b` hold at the same place under one
    /// name — the pair a message reading "expected X, got X" has to tell apart — or `None`.
    /// Read in the order the type's nodes are visited, which is the same order for two types
    /// that render alike.  A type without a declared one at some place (a scalar, a function's
    /// arity) adds nothing there, so a pair is only reported where the two lists agree in
    /// length; `None` otherwise is the plain message, which is all a caller falls back to.
    fn same_named_pair(&self, a: &Type, b: &Type) -> Option<(u32, u32)> {
        let declared = |tp: &Type| {
            let mut out = Vec::new();
            tp.any_node(&mut |t| {
                match t {
                    Type::Reference(d, _)
                    | Type::Enum(d, _, _)
                    | Type::Hash(d, _, _)
                    | Type::Sorted(d, _, _)
                    | Type::Index(d, _, _)
                    | Type::Radix(d, _, _)
                    | Type::Trie(d, _, _) => out.push(*d),
                    _ => {}
                }
                false
            });
            out
        };
        let (da, db) = (declared(a), declared(b));
        if da.len() != db.len() {
            return None;
        }
        da.into_iter().zip(db).find(|&(x, y)| {
            x != y
                && x != u32::MAX
                && y != u32::MAX
                && self.data.def(x).name() == self.data.def(y).name()
        })
    }

    /// The null leaves of a `null`-typed control-flow value converted to `should` in place: an
    /// `if`'s arms, a block's (or insert's) last operator, through spans.  A leaf that never
    /// finishes (`return`, `break`, `continue`, a halt) stays.  False — nothing changed — when
    /// a leaf is neither, so the caller converts the value whole as before.
    fn convert_null_leaves(&mut self, code: &mut Value, should: &Type) -> bool {
        let mut leaves = 0;
        if !self.null_leaves_only(code, &mut leaves) || leaves == 0 {
            return false;
        }
        self.retype_null_leaves(code, should);
        true
    }

    fn null_leaves_only(&self, code: &Value, leaves: &mut usize) -> bool {
        match code {
            Value::Null => {
                *leaves += 1;
                true
            }
            Value::Span(b) => self.null_leaves_only(&b.1, leaves),
            Value::If(_, t, f) => {
                self.null_leaves_only(t, leaves) && self.null_leaves_only(f, leaves)
            }
            Value::Block(bl) => bl
                .operators
                .last()
                .is_some_and(|o| self.null_leaves_only(o, leaves)),
            Value::Insert(ops) => ops.last().is_some_and(|o| self.null_leaves_only(o, leaves)),
            Value::Return(_) | Value::Break(_) | Value::Continue(_) => true,
            other => crate::parser::control::ends_in_halt(&self.data, other),
        }
    }

    fn retype_null_leaves(&mut self, code: &mut Value, should: &Type) {
        match code {
            Value::Null => {
                self.convert(code, &Type::Null, should);
            }
            Value::Span(b) => self.retype_null_leaves(&mut b.1, should),
            Value::If(_, t, f) => {
                self.retype_null_leaves(t, should);
                self.retype_null_leaves(f, should);
            }
            Value::Block(bl) => {
                if let Some(last) = bl.operators.last_mut() {
                    let yields = !matches!(
                        last,
                        Value::Return(_) | Value::Break(_) | Value::Continue(_)
                    );
                    self.retype_null_leaves(last, should);
                    if yields && matches!(bl.result.base(), Type::Null) {
                        bl.result = should.clone();
                    }
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last_mut() {
                    self.retype_null_leaves(last, should);
                }
            }
            _ => {}
        }
    }
}

/// `LOFT_NO_SLICE_LEAF_BORROWS=1` (STORE_RECORDS.md § The checks): a slice materialised at a
/// vector position is typed dep-less, so whatever binds it owns the store its `__vdb` releases —
/// the re-free the store records must then report.
fn slice_leaf_borrows_off() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var("LOFT_NO_SLICE_LEAF_BORROWS").is_ok_and(|v| v != "0"))
}

pub(crate) fn with_cursor_keep(tp: &Type, bit: u8) -> Type {
    match tp {
        Type::Optional(inner) => Type::Optional(Box::new(with_cursor_keep(inner, bit))),
        Type::RefVar(inner) => Type::RefVar(Box::new(with_cursor_keep(inner, bit))),
        Type::Rewritten(inner) => Type::Rewritten(Box::new(with_cursor_keep(inner, bit))),
        Type::Iterator(step, state, keeps) => {
            Type::Iterator(step.clone(), state.clone(), keeps.with(bit))
        }
        other => other.clone(),
    }
}

fn inject_keyed_stage_before_yield(node: &mut Value, op_stage: u32, c_var: u16, coll_db_tp: u16) {
    match node {
        Value::Span(bx) => inject_keyed_stage_before_yield(&mut bx.1, op_stage, c_var, coll_db_tp),
        Value::Yield(inner) => {
            let elem_expr = (**inner).clone();
            let orig = std::mem::replace(node, Value::Null);
            let stage = Value::Call(
                op_stage,
                vec![
                    Value::Var(c_var),
                    elem_expr,
                    Value::Int(i32::from(coll_db_tp)),
                ],
            );
            *node = Value::Insert(vec![stage, orig]);
        }
        other => other.for_each_child_mut(&mut |child| {
            inject_keyed_stage_before_yield(child, op_stage, c_var, coll_db_tp);
        }),
    }
}
