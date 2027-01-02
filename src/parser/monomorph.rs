// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! Filling a monomorph: re-resolving the template's calls against the instance's types,
//! substituting `[T ↦ C]` through its IR, re-pointing the type rows and formats it inherited,
//! and lowering the open field, object and set spellings the template parsed as
//! type-variable placeholders.

use super::{
    Data, DefType, ElemRead, Function, HashMap, Level, Parser, Type, Value, diagnostic_format,
    v_block, v_set,
};

impl Parser {
    /// Re-resolve a Call target: if the called function's first parameter references
    /// the type variable, look up the correct overload for the concrete type.
    pub(super) fn re_resolve_call(d_nr: u32, tv_nr: u32, concrete: &Type, data: &Data) -> u32 {
        if d_nr == u32::MAX || d_nr as usize >= data.definitions.len() {
            return d_nr;
        }
        let def = &data.definitions[d_nr as usize];
        if def.attributes().is_empty() {
            return d_nr;
        }
        // Check if any attribute's type references the type variable.
        let has_tv = def
            .attributes
            .iter()
            .any(|a| data.type_mentions(&a.typedef, tv_nr));
        if !has_tv {
            // Also check for Integer(0, tv_nr) patterns — operators sometimes encode
            // type info in the Integer bounds.
            return d_nr;
        }
        // Resolve the concrete first-arg type by substituting tv_nr in the attribute type.
        // @FR-N-Shape — a `τ?` has `τ`'s shape, and its operators and methods are `τ`'s: the
        // concrete `x < y` on two `integer?` IS `OpLtInt`.  Looked up wrapped, `integer?` found
        // nothing and the bound stub stayed in the instance — `smaller<T: Ordered>(a, b)` at
        // `integer?` answered its first argument on the interpreter and did not compile on
        // native, and `min_of` over a `vector<integer?>` read a corrupt reference.
        let concrete_arg =
            Self::substitute_type(def.attributes()[0].typedef.clone(), tv_nr, concrete)
                .base()
                .clone();
        // Extract the user-facing function name from the mangled definition name.
        // Mangled names: "t_<LEN><Type>_<name>" or "n_<name>" or operator names.
        let name = def.name();
        let fn_name = if name.starts_with("t_") {
            Data::split_key(name).map_or(name, |k| k.rest)
        } else if let Some(rest) = name.strip_prefix("n_") {
            rest
        } else {
            // Operator name — use as-is for find_fn.
            name
        };
        let mut resolved = data.find_fn(u16::MAX, fn_name, &concrete_arg);
        // `@FR-Op-Std`, C132 — a bound's operator is never a program's `fn Op…`: `==` falls to
        // the content comparison (`G-Sat-Eq`), and satisfaction refused the rest already.
        if resolved != u32::MAX && fn_name.starts_with("Op") && !data.backs_operator(resolved) {
            return d_nr;
        }
        // `@FR-G-Sat` judges a bound against the SIGNATURE
        // `[Self ↦ C](p̄ -> R)` — the parameter list included — and `find_fn` takes a name and
        // a receiver and no arity.  `-` desugars to `OpMin` at BOTH arities, so an interface
        // declaring `op - (self: Self, other: Self)` resolved to the UNARY `OpMinSingleInt`
        // and the monomorph dropped the second operand: `diff(10, 3)` answered `-10`, on both
        // backends with no diagnostic.
        //
        // The stub's VISIBLE parameter count is the comparand — a stub carries hidden ones (a
        // return buffer), so its raw count is 3 where the operator takes 2.  Measured: the `+`
        // stub is 3 raw / 2 visible against `OpAddInt` (2) and the unary `-` stub is 2 raw / 1
        // visible against `OpMinSingleInt` (1); only binary `-` disagreed.
        //
        // Re-asked of the `possible` map rather than refused, because the right definition IS
        // there — `integer` has `OpMinInt` beside `OpMinSingleInt` — and it is the same list
        // `call_op` resolves a concrete `a - b` from, so the two paths cannot drift about
        // which definitions an operator has.  (Unresolving instead was tried and is worse: the
        // stub reaches runtime with no diagnostic to attach.)
        if resolved != u32::MAX {
            let want = def.attributes().iter().filter(|a| !a.hidden).count();
            // VISIBLE on both sides: a user operator returning a struct carries a hidden
            // return buffer, so its raw count matched the other arity's visible one and the
            // unary `OpMin(self: V) -> V` (raw 2) was kept for a binary `a - b`.
            if Self::visible_arity(data, resolved) != want {
                if let Some(by_signature) =
                    data.possible_with_signature(fn_name, want, &concrete_arg)
                {
                    resolved = by_signature;
                } else if Data::is_bound_stub_for(def.name(), Data::TO_TEXT_KEY, 1) {
                    // `(G-Sat-Print)` — a 2-parameter `operator to_text(self, spec: text)` meets
                    // `Printable`; leave the 1-argument stub unresolved so `TO_TEXT_PENDING`
                    // lowers it through `append_data` with `spec = ""` instead of calling the
                    // 2-argument definition one argument short.
                    return d_nr;
                }
            }
            // `@FR-F-Recv` — at ONE arity the incumbent is still only the member declared
            // first: over `OpMin(self: V, o: integer)` declared before `OpMin(self: V, o: V)`,
            // `diff<T: Subtractable>(a, b)` at `V` bound the integer member and passed it a
            // record (loft#1817).  The stub's own parameters, at this instance, name the member.
            let eq_stub = Data::is_bound_stub_for(def.name(), "OpEq", 2);
            let has_iface_default = data.bound_stub_default_fn(d_nr) != u32::MAX;
            if eq_stub || has_iface_default || data.has_overload_set(fn_name) {
                let params: Vec<Type> = def
                    .attributes()
                    .iter()
                    .filter(|a| !a.hidden)
                    .map(|a| {
                        Self::substitute_type(a.typedef.clone(), tv_nr, concrete)
                            .base()
                            .clone()
                    })
                    .collect();
                // A template member fits any list at its variables, and nothing here can
                // instantiate it: the concrete member of the set is the one to bind.
                // Also consult `overload_with_params` when an overload set holds a narrower
                // exact match (`u8` beside `integer`, `@FR-G-Mono`).
                if data.def(resolved).def_type == DefType::Generic
                    || !data.params_fit(resolved, &params)
                    || data.has_overload_set(fn_name)
                {
                    if let Some(by_params) = data.overload_with_params(fn_name, &params) {
                        resolved = by_params;
                    } else if !data.params_fit(resolved, &params) {
                        if eq_stub {
                            // `(G-Sat-Eq)`: an `OpEq` that does not take `(Self, Self)` is not the
                            // type's own `==`, and `satisfaction_failures` admitted the type for
                            // its CONTENT comparison — which the caller lowers for a stub left as
                            // it is, as the concrete `a == b` does.
                            return d_nr;
                        } else if has_iface_default {
                            // `@FR-G-Default` — `resolved` was an unrelated free function (`n_<name>`)
                            // whose parameters do not fit `concrete`; leave the bound stub intact so
                            // `instantiate_nested_generics` instantiates the interface's default body.
                            resolved = u32::MAX;
                        }
                    }
                }
            }
        }
        // @PLN25 E2 — a bounded-generic method call whose receiver monomorphises to a synth
        // `__nullable<S>` (a nullable vector element, e.g. `for x in v: vector<T>` where
        // `T = IfItem` → `__nullable<IfItem>`, then `x.is_valid()`) must resolve to S's CONCRETE
        // method via the `Some` payload — the nullable enum itself has no methods, so `find_fn`
        // returns MAX and the parametric bound stub `t_1T_<m>` (emitted `todo!()` in native)
        // would leak to runtime (86).  Mirror the interface-satisfaction unwrap above: retry
        // against S.  Gate-off-inert (no `__nullable<` type exists).
        if resolved == u32::MAX
            && let Type::Enum(nd, true, _) = &concrete_arg
            && data.def(*nd).name().starts_with("__nullable<")
        {
            let some = data.variant_of(*nd, "Some");
            let pa = if some == u32::MAX {
                usize::MAX
            } else {
                data.attr(some, "payload")
            };
            if pa != usize::MAX
                && let Type::Reference(s, _) = data.attr_type(some, pa)
            {
                let s_type = data.def(s).returned().clone();
                resolved = data.find_fn(u16::MAX, fn_name, &s_type);
            }
        }
        // loft#813 — the receiver monomorphised to a struct-enum VARIANT (`x = AsA { … }`
        // types as `Reference(AsA)`, not as the enum), and the method is declared on the
        // parent ENUM.  `find_fn` looks for `t_3AsA_one`, which does not exist, so the
        // call stayed on the type PARAMETER: `--interpret` answered the return type's
        // empty value and `--native` emitted a `todo!("t_1S_one")` stub — an empty answer
        // indistinguishable from a real one, with no diagnostic.
        //
        // The bound itself was already satisfied against the enum, because
        // `check_satisfaction` reads `def(variant).returned()` and for a variant that IS
        // the parent enum type.  So the two halves disagreed: satisfaction said yes on
        // `Any`'s method while the body bound `S` to the variant.  This makes them agree.
        //
        // Retried only AFTER the variant's own lookup fails, which is what keeps a
        // per-variant impl winning over the enum's — the same precedence
        // `parser/fields.rs`'s method-on-parent-enum dispatch already gives the DIRECT
        // call path, so `c1(v)` now answers what `v.one()` answers.  Inert for a plain
        // struct or a bare enum receiver (neither is an `EnumValue`).
        if resolved == u32::MAX
            && let Type::Reference(vd, _) = &concrete_arg
            && data.def_type(*vd) == DefType::EnumValue
        {
            let enum_type = data.def(*vd).returned().clone();
            resolved = data.find_fn(u16::MAX, fn_name, &enum_type);
        }
        if resolved != u32::MAX && resolved != d_nr {
            resolved
        } else {
            d_nr
        }
    }

    /// `@FR-G-Mono` — make a monomorph's collection FORMAT agree with the value it formats.
    ///
    /// `"{v}"` on a collection dumps through the schema, so the emitted call carries a
    /// storage-row id rather than an element type. In a template that id is the row the
    /// parser could see — a vector over the TYPE VARIABLE's own storage — and substitution
    /// replaces types, not constants, so the monomorph kept it and walked a
    /// `vector<integer>` through the wrong schema: `{}` instead of `[1, 2, 3]`, silently,
    /// on both backends. A bound does not help; `Printable` gives the ELEMENT a `to_text`,
    /// while the dump needs the element's ROW.
    ///
    /// The row is re-derived from the VALUE's own (already substituted) type rather than
    /// from the type variable's binding. That is the difference between a rule and a guess:
    /// the first attempt recomputed the parametric row from `concrete` and matched on it,
    /// and it did not reproduce what the emitter had chosen — an integer literal's inferred
    /// range picks the NARROW element row, so "the row for T = integer" and "the row this
    /// variable actually has" were two different numbers. Asking the variable removes the
    /// second derivation entirely, and makes the pass a no-op wherever the row was already
    /// right, since the registry is name-keyed.
    ///
    /// Both op spellings appear because they are one op with two delivery targets
    /// (`__work_N` on the stack vs a heap text); `append_data` chooses between them by the
    /// accumulator's storage, long before any of this.
    /// The operands of a step of a generator that gives `item` (`OpCoroutineNext`,
    /// `OpCursorPeek`), after the handle: the packed size and channel, then a tuple's member
    /// kinds — `coroutine_layout::next_operands`, the one decision every consumer shares.
    ///
    /// Inside a template an item of a type variable has no size yet, so the step also carries
    /// that type (`TV_STEP_ITEM`) and the instance decides its operands again.
    pub(crate) fn step_operands(&self, item: &Type) -> Vec<Value> {
        let (value_size, kinds) = crate::coroutine_layout::next_operands(item);
        let mut ops = vec![Value::Int(value_size)];
        ops.extend(kinds.into_iter().map(Value::Int));
        if !self.first_pass && self.data.mentions_type_var(item) {
            ops.push(crate::data::v_block(
                Vec::new(),
                item.clone(),
                Self::TV_STEP_ITEM,
            ));
        }
        ops
    }

    /// `@FR-G-Mono` — decide the operands of every generator step in a monomorph again, now
    /// that the item it gives has a type.
    ///
    /// The operands pair a SIZE with a CHANNEL, and both are a function of the item's type: a
    /// template's are those of the type variable (12 bytes on the `DbRef` channel), which at
    /// `T = integer` read a 12-byte reference out of an 8-byte slot.
    ///
    /// The type is read off the step itself (`TV_STEP_ITEM`), never off the handle: a handle
    /// is any place that holds a generator (`g`, `t.src`, `v[i]`), and a rule that knew only a
    /// variable left the others at the template's operands.  A step inside an instance that
    /// is still open keeps its type for the instance made from it.
    pub(super) fn retarget_parametric_steps(&mut self, d_nr: u32) {
        let next = self.data.def_nr("OpCoroutineNext");
        let peek = self.data.def_nr("OpCursorPeek");
        let is_step = |v: &Value| {
            matches!(v, Value::Call(d, args) if (*d == next || *d == peek)
                && matches!(args.last().map(Value::unspan), Some(Value::Block(bl))
                    if bl.name == Self::TV_STEP_ITEM))
        };
        if !self.data.body(d_nr).code.any_node(&mut |v| is_step(v)) {
            return;
        }
        let mut code = std::mem::replace(&mut self.data.bodies[d_nr as usize].code, Value::Null);
        code.map_nodes(&mut |v| {
            if is_step(v)
                && let Value::Call(_, args) = v
                && let Some(Value::Block(bl)) = args.last().map(Value::unspan)
            {
                let ops = self.step_operands(&bl.result);
                args.truncate(1);
                args.extend(ops);
            }
        });
        self.data.bodies[d_nr as usize].code = code;
    }

    /// Row `stale` of the template is row `fresh` of the instance.
    fn note_row(rows: &mut Vec<(i32, i32)>, stale: i32, fresh: i32) {
        let none = i32::from(u16::MAX);
        if stale != fresh
            && stale != none
            && fresh != none
            && !rows.iter().any(|(s, _)| *s == stale)
        {
            rows.push((stale, fresh));
        }
    }

    /// The stale and fresh rows of the lists over a type variable that no variable holds: what a
    /// call answers (`"{two(x)}"`), and the inner lists of a nested one (`"{vv[0]}"`).
    fn unnamed_vector_rows(
        &mut self,
        d_nr: u32,
        bindings: &[(u32, Type)],
        tmpl_vars: &Function,
    ) -> Vec<(i32, i32)> {
        let mut unnamed: Vec<Type> = Vec::new();
        let template = self.instance_template(d_nr);
        if template != u32::MAX {
            self.data.body(template).code.walk(&mut |v| match v {
                Value::Call(d, _) if (*d as usize) < self.data.definitions.len() => {
                    Self::vector_parts(self.data.def(*d).returned(), &mut unnamed);
                }
                Value::Block(bl) | Value::Loop(bl) => Self::vector_parts(&bl.result, &mut unnamed),
                _ => {}
            });
        }
        for v in 0..tmpl_vars.count() {
            Self::vector_parts(tmpl_vars.tp(v), &mut unnamed);
        }
        let mut rows = Vec::new();
        for tp in unnamed {
            if bindings
                .iter()
                .any(|(h, _)| self.data.type_mentions(&tp, *h))
            {
                let stale = i32::from(self.get_type(&tp));
                let fresh = i32::from(self.get_type(&Self::substitute_all(tp, bindings)));
                rows.push((stale, fresh));
            }
        }
        rows
    }

    /// The rows the type variables themselves had at template parse, each beside the row of what
    /// it is bound to: first the record's, then the one an operation on a LIST names.
    fn bound_rows(&mut self, bindings: &[(u32, Type)]) -> (Vec<(i32, i32)>, Vec<(i32, i32)>) {
        let mut rows: Vec<(i32, i32)> = Vec::new();
        // The rows an operation on a LIST names, where they differ from the record's: the
        // element of a record that may be absent is its tagged form (`@FR-L-Null-Tag`).
        let mut element_rows: Vec<(i32, i32)> = Vec::new();
        for (holder, bound_to) in bindings {
            if bound_to.is_stored_element_rule() {
                continue;
            }
            let stale = i32::from(self.data.def(*holder).known_type());
            if let Some(Type::Enum(wrapper, _, _)) = Self::stored_element_of(bound_to, bindings) {
                let fresh = i32::from(self.data.def(wrapper).known_type());
                Self::note_row(&mut element_rows, stale, fresh);
            }
            // A record or enum keeps its RECORD row, which is also its element row; any other
            // binding answers the element row every append and removal of it is lowered with.
            let fresh = match bound_to.base() {
                Type::Reference(d, _) | Type::Enum(d, _, _) => {
                    i32::from(self.data.def(*d).known_type())
                }
                other => self.append_elem_tp(other),
            };
            Self::note_row(&mut rows, stale, fresh);
        }
        (rows, element_rows)
    }

    /// `@FR-G-Mono` — re-point every TYPE ROW this monomorph inherited from the template.
    ///
    /// A schema id is a `const u16` ARGUMENT (`OpDatabase(v, db_tp)`,
    /// `OpCopyRecord(src, dst, tp)`, …), not a type — so type substitution, which rewrites
    /// the variable table and the type annotations, walks straight past it.  Any site the
    /// template lowered while the type was still `T` therefore keeps `__typevar_T`'s row,
    /// and the record it allocates has the type variable's layout: reading a field lands on
    /// another word.  Measured, `f<T>(x: T, c: boolean) -> T { if c { y: T = x; y } else …
    /// }` answered `4294967198` — `-98` read as an unsigned 32-bit word — for a `-7` it was
    /// handed, on both backends, with no diagnostic, and leaked a `__typevar_T` store per
    /// call.
    ///
    /// The invariant makes this total rather than a list of known sites: after substitution
    /// the type variable does not exist, so EVERY surviving reference to its row is stale by
    /// construction, and there is no case where keeping one is right.  The rows are found by
    /// the op's own declaration — an argument named `tp` or `…_tp` — so an op added later is
    /// covered without being enumerated here, and `size: const u16` (which is a width, not a
    /// row) is not swept up with them.
    ///
    /// Why the arm-local in that repro was RIGHT while the return wrapper was wrong: the
    /// local is declared in source and re-derives its row from the substituted variable
    /// table, whereas the compiler-built `materialized_view_return` block was constructed
    /// once, at template parse, from the type the arm had THEN.
    ///
    /// The type variable's own row is not the only one.  A SCALAR or `text` binding has a row
    /// too — the element row an append or a removal carries is `integer`'s or `text`'s — and
    /// skipping those bindings left `OpAppendVector` and `OpRemoveVector` naming
    /// `__typevar_T`, whose width is zero: a divide by zero at `integer` and a slide of the
    /// wrong width at `text`.  And a type BUILT over the variable (`vector<T>`)
    /// was registered with a row of its own at template parse, which is just as stale.
    pub(super) fn retarget_parametric_type_rows(
        &mut self,
        d_nr: u32,
        bindings: &[(u32, Type)],
        tmpl_vars: &Function,
    ) {
        // stale row -> fresh row: one entry per bound type variable, then one per type in the
        // template's variable table that is built over one.
        let (mut rows, element_rows) = self.bound_rows(bindings);
        for v in 0..tmpl_vars.count() {
            let tmpl_tp = tmpl_vars.tp(v).clone();
            // loft#2156 — a vector backing's wrapper row: the rows the template baked for it
            // (`OpDatabase(__vdb, main_vector<K>)`) name the placeholder's layout.  The
            // instance's own table already holds the wrapper `fill_monomorph_body` re-derived
            // (`Self::instance_vector_wrapper`), at the same variable number.
            if let Type::Reference(stale_w, _) = tmpl_tp.base()
                && let Type::Reference(fresh_w, _) =
                    self.data.bodies[d_nr as usize].variables.tp(v).base()
                && stale_w != fresh_w
                && self.data.def(*stale_w).name().starts_with("main_vector<")
            {
                let stale = i32::from(self.data.def(*stale_w).known_type());
                let fresh = i32::from(self.data.def(*fresh_w).known_type());
                Self::note_row(&mut rows, stale, fresh);
                continue;
            }
            let over_a_variable = bindings
                .iter()
                .any(|(h, _)| self.data.type_mentions(&tmpl_tp, *h));
            let is_a_variable = matches!(tmpl_tp.base(),
                Type::Reference(d, _) if bindings.iter().any(|(h, _)| h == d));
            // A local that is a function names no row: only a field or an element has one.
            let is_a_function = matches!(tmpl_tp.base(), Type::Function(..));
            if !over_a_variable || is_a_variable || is_a_function {
                continue;
            }
            let stale = i32::from(self.get_type(&tmpl_tp));
            let fresh = i32::from(self.get_type(&Self::substitute_all(tmpl_tp, bindings)));
            Self::note_row(&mut rows, stale, fresh);
        }
        for (stale, fresh) in self.unnamed_vector_rows(d_nr, bindings, tmpl_vars) {
            Self::note_row(&mut rows, stale, fresh);
        }
        // @PLN165 D5 — the rows of the open instances this monomorph closes: none may survive
        // the rewrite below, or the instance would build a fieldless record where its twin
        // builds `Box<integer>` — a stale row, made loud here.
        let open_rows: Vec<i32> = bindings
            .iter()
            .filter(|(h, _)| self.data.is_open_instance(*h))
            .map(|(h, _)| i32::from(self.data.def(*h).known_type()))
            .filter(|r| *r != i32::from(u16::MAX))
            .collect();
        if rows.is_empty() && open_rows.is_empty() {
            return;
        }
        // Which ARGUMENT of each op is a type row.
        let row_arg = self.data.type_row_args();
        // `OpCopyRecord` carries two flag bits beside the row in its `tp`
        // ([`crate::keys::COPY_TP_MASK`]): the row is looked up with them masked off and
        // written back with them kept, or a flagged copy of a type built over the variable
        // kept the template's row.
        let copy_record = self.data.def_nr("OpCopyRecord");
        let mask = i32::from(crate::keys::COPY_TP_MASK);
        let mut code = self.data.bodies[d_nr as usize].code.clone();
        code.map_nodes(&mut |v| {
            if let Value::Call(d, args) = v
                && let Some(at) = row_arg.get(d)
            {
                for &k in at {
                    if let Some(Value::Int(row)) = args.get(k) {
                        let (bare, flags) = if *d == copy_record {
                            (row & mask, row & !mask)
                        } else {
                            (*row, 0)
                        };
                        let of_a_list = !element_rows.is_empty() && self.data.names_element_row(*d);
                        let fresh = element_rows
                            .iter()
                            .filter(|_| of_a_list)
                            .chain(&rows)
                            .find(|(stale, _)| *stale == bare);
                        if let Some((_, fresh)) = fresh {
                            args[k] = Value::Int(*fresh | flags);
                        }
                    }
                }
            }
        });
        let mut surviving: Option<i32> = None;
        code.map_nodes(&mut |v| {
            if let Value::Call(d, args) = v
                && let Some(at) = row_arg.get(d)
            {
                for &k in at {
                    if let Some(Value::Int(row)) = args.get(k) {
                        let bare = if *d == copy_record { row & mask } else { *row };
                        if open_rows.contains(&bare) {
                            surviving = Some(bare);
                        }
                    }
                }
            }
        });
        assert!(
            surviving.is_none(),
            "the instance `{}` still names an open instance's row ({}) after its rows were \
             retargeted — a template op that bakes a row was not remapped",
            self.data.def(d_nr).name(),
            surviving.unwrap_or(-1)
        );
        self.data.bodies[d_nr as usize].code = code;
    }

    /// The vector types in `tp`, itself included, without the borrows no row says.
    fn vector_parts(tp: &Type, out: &mut Vec<Type>) {
        match tp {
            Type::Vector(inner, _) => {
                let whole = tp.without_deps();
                if !out.contains(&whole) {
                    out.push(whole);
                }
                Self::vector_parts(inner, out);
            }
            Type::Optional(inner) | Type::RefVar(inner) => Self::vector_parts(inner, out),
            Type::Tuple(elems) => elems.iter().for_each(|e| Self::vector_parts(e, out)),
            _ => {}
        }
    }

    /// Drop the tuple-member copy this instantiation must not carry.
    ///
    /// `tuples.md (T-Cons)` copies a HEAP member into a tuple literal and leaves a scalar one
    /// alone, and a record, a vector and a keyed collection are each copied by a DIFFERENT
    /// step.  Which one a `T`-typed member needs does not exist while the template is parsed
    /// — only per instantiation — and the template has to guess, because a type variable is
    /// spelled `Type::Reference` to its placeholder and so looks exactly like a record.  So
    /// the template emits the RECORD copy, the guess that is right whenever `T` binds a
    /// record, and this pass removes it wherever that guess does not fit what this monomorph
    /// bound.
    ///
    /// The test is the block's own contents against that type
    /// ([`Self::tuple_member_copy_shape_fits`]), never "was this member a type variable" —
    /// which matters because a generic body also builds tuples from CONCRETE members, whose
    /// copies are already right and must not be touched.  A vector member's copy fits a
    /// `Type::Vector` and is left alone; a record copy sitting on an integer or on a vector
    /// is the template's guess, and is unwrapped to the source it was built from
    /// ([`Self::tuple_member_copy_source`], the matcher the return path shares).
    ///
    /// Both wrong answers this replaces were measured, and they are opposite errors.
    /// Declining the copy in the template left a struct-bound `T` ALIASING the local where
    /// `(T-Cons)` and `binding.md (B-Copy)` both say copy (D-tup-9).  Emitting it
    /// unconditionally allocated a record with the type variable's own row — the layout
    /// escape the record-row guard refuses — for a scalar binding and for a
    /// collection one alike, an ICE on both backends.
    ///
    /// Unwrapping the VALUE is only half of undoing the guess: the template also gave the
    /// tuple's element type the backing's dep, and a type that still names a backing whose
    /// copy is gone makes the element look owned by a variable nothing fills — the store the
    /// member actually holds is then freed by nobody.  So the dep goes with the copy, which
    /// is what leaves a collapsed member exactly as the pre-guess compiler had it.
    pub(super) fn collapse_parametric_tuple_member_copies(&mut self, d_nr: u32) {
        let mut code = self.data.bodies[d_nr as usize].code.clone();
        let this = &*self;
        let origins = &this.data.bodies[d_nr as usize].variables.tuphold_origin;
        // (backing the element depended on, the local the member now IS a view of — if any)
        let mut dropped: Vec<(u16, Option<u16>)> = Vec::new();
        code.map_nodes(&mut |v| {
            let Some(src) = this.tuple_member_copy_source(v) else {
                return;
            };
            let Value::Block(b) = v.unspan() else { return };
            if this.tuple_member_copy_shape_fits(&b.operators, &b.result) {
                return;
            }
            // The block's tail is the backing it filled, and that is the dep the element
            // type was given.  Unwrapped to a plain local, the member is that local's VIEW
            // (`(B-View)`): the dep moves to the local rather than vanishing, because an
            // element with no dep is read as OWNED and freed at scope exit — and here it is
            // the caller's store.  A member read off a held tuple is a view of the tuple the hold
            // was read out of, which outlives the hold.
            let backing = b.operators.last().and_then(|o| match o.unspan() {
                Value::Var(x) => Some(*x),
                _ => None,
            });
            let view_of = match src.unspan() {
                Value::Var(x) => Some(*x),
                Value::TupleGet(held, _) => {
                    let mut place = *held;
                    while let Some((parent, _)) = origins.get(&place) {
                        place = *parent;
                    }
                    Some(place)
                }
                _ => None,
            };
            if let Some(backing) = backing {
                dropped.push((backing, view_of));
            }
            *v = src;
        });
        if dropped.is_empty() {
            return;
        }
        self.data.bodies[d_nr as usize].code = code;
        let vars = &mut self.data.bodies[d_nr as usize].variables;
        for v in 0..vars.count() {
            for (backing, view_of) in &dropped {
                vars.retarget_tuple_member_deps(v, &[*backing], *view_of);
            }
        }
    }

    /// Does the copy the TEMPLATE emitted already suit `tp`?
    ///
    /// Each member kind is copied by its own step, so the step present in the block names the
    /// kind the copy was built for: `OpCopyRecord` a record, `OpAppendVector` (or, for a nullable
    /// one, `OpReplaceVector`) a vector,
    /// `OpReplaceKeyed` a keyed collection.  Comparing that against the type this monomorph
    /// bound is what tells a guess that happened to be right from one that has to be redone —
    /// and it asks the question of the block's own contents rather than of a flag set
    /// elsewhere, so a template that stops guessing cannot leave this stale.
    pub(super) fn tuple_member_copy_shape_fits(&self, ops: &[Value], tp: &Type) -> bool {
        let mut fits = false;
        for op in ops {
            match op.unspan() {
                Value::Call(d, _) => match self.data.def(*d).name() {
                    "OpCopyRecord" => {
                        fits |= matches!(tp.base(), Type::Reference(_, _) | Type::Enum(_, true, _));
                    }
                    "OpAppendVector" | "OpReplaceVector" => {
                        fits |= matches!(tp.base(), Type::Vector(_, _))
                    }
                    "OpReplaceKeyed" => {
                        fits |= matches!(
                            tp.base(),
                            Type::Sorted(_, _, _)
                                | Type::Index(_, _, _)
                                | Type::Hash(_, _, _)
                                | Type::Radix(_, _, _)
                                | Type::Trie(_, _, _)
                        );
                    }
                    _ => {}
                },
                Value::Block(inner) => {
                    fits |= self.tuple_member_copy_shape_fits(&inner.operators, tp)
                }
                Value::If(_, then, els) => {
                    fits |= self.tuple_member_copy_shape_fits(std::slice::from_ref(then), tp)
                        || self.tuple_member_copy_shape_fits(std::slice::from_ref(els), tp);
                }
                _ => {}
            }
        }
        fits
    }

    pub(super) fn retarget_parametric_vector_format(&mut self, d_nr: u32) {
        let ops: Vec<u32> = ["OpFormatDatabase", "OpFormatStackDatabase"]
            .iter()
            .map(|n| self.data.def_nr(n))
            .filter(|d| *d != u32::MAX)
            .collect();
        if ops.is_empty() {
            return;
        }
        // Collect first — re-deriving a row needs `&mut self` while the walk holds the IR.
        // Keyed on the ROW rather than on a traversal position: the two walkers treat
        // `Span` differently, so a positional pairing between them would be a coincidence.
        // A row is name-keyed on its content, so one stale row can only have come from one
        // element type, and the map is well defined.
        let mut want: Vec<(u16, Type)> = Vec::new();
        self.data.body(d_nr).code.walk(&mut |v| {
            if let Value::Call(d, args) = v
                && ops.contains(d)
                && args.len() == 4
                && let Value::Var(n) = args[1].unspan()
                && let Value::Int(row) = &args[2]
                && let Ok(stale) = u16::try_from(*row)
                && !want.iter().any(|(r, _)| *r == stale)
                && let Type::Vector(cont, _) = self.data.body(d_nr).variables.tp(*n).base()
            {
                want.push((stale, (**cont).clone()));
            }
        });
        let fixes: Vec<(u16, u16)> = want
            .into_iter()
            .map(|(stale, cont)| (stale, self.format_vector_row(&cont)))
            .filter(|(stale, fresh)| stale != fresh)
            .collect();
        if fixes.is_empty() {
            return;
        }
        let mut code = self.data.bodies[d_nr as usize].code.clone();
        code.map_nodes(&mut |v| {
            if let Value::Call(d, args) = v
                && ops.contains(d)
                && args.len() == 4
                && let Value::Int(row) = &args[2]
                && let Some((_, fresh)) = u16::try_from(*row)
                    .ok()
                    .and_then(|r| fixes.iter().find(|(stale, _)| *stale == r))
            {
                args[2] = Value::Int(i32::from(*fresh));
            }
        });
        self.data.bodies[d_nr as usize].code = code;
    }

    /// The template instance `d` was made of, `u32::MAX` for no instance.  The program that made
    /// it knows; only for one it did not make is the template looked up by the name in the key
    /// ([`crate::data::Data::instance_key_target`]), which another generic of that name may
    /// answer where the instance was made in a file that is not the template's (@FR-G-Mono).
    pub(super) fn instance_template(&self, d: u32) -> u32 {
        (self.instance_origins.get(&d))
            .map_or_else(|| self.data.instance_key_target(d), |(t, _)| *t)
    }

    /// The template of `d` when `d` is an instance bound to a type VARIABLE — minted while
    /// another template's body was parsed (`i_1S_n_inner`) — else `u32::MAX`.  An instance
    /// at a real type is its own answer; one at a variable stands for its template.
    pub(super) fn placeholder_instance_template(&self, d: u32) -> u32 {
        if !self.data.is_placeholder_instance(d) {
            return u32::MAX;
        }
        let template = self.instance_template(d);
        if template == u32::MAX || self.data.def_type(template) != DefType::Generic {
            return u32::MAX;
        }
        template
    }

    /// The half of [`re_resolve_call`] that has to CREATE rather than look up.
    ///
    /// `re_resolve_call` re-points a call whose target depends on the type variable at the
    /// concrete function, with `find_fn`. That is enough when the concrete function already
    /// exists — a user's `area(self: Box)` does. It cannot be enough when the target is
    /// another GENERIC, because that one's monomorph does not exist until somebody makes it,
    /// and a lookup only finds. So the lookup fell back to the template itself and the
    /// monomorph shipped a call to a definition nothing ever emits: native cannot find
    /// `n_inner`, and the interpreter enters a template whose frame does not match the call,
    /// losing it whole — no output, exit 0.
    ///
    /// A generic reached ONLY through another generic gets no other chance. Instantiation
    /// happens at a call site with a concrete argument type, and inside a template that
    /// argument is the type variable — so `fn outer<S>(s: S) { inner(s) }` is the one shape
    /// where nobody ever names `inner`'s concrete form. Adding any direct `inner(box)` call
    /// elsewhere in the program hid the bug, which is why it survived: the fixtures that
    /// exercise nested generics happen to call the inner one directly as well.
    ///
    /// The substitution has already replaced the type variable throughout, so the argument
    /// that was `S` is now `concrete` — which is exactly the instantiation to ask for.
    ///
    /// Called after `add_def` has registered THIS monomorph, so a self-recursive generic
    /// (`fn f<T>(t: T) { f(t) }`) finds itself in the `existing` check and stops, rather
    /// than instantiating forever.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(super) fn instantiate_nested_generics(&mut self, d_nr: u32, bindings: &[(u32, Type)]) {
        // An instance at type VARIABLES stands for its template and never runs: the instance made
        // from it for a real caller aims its own calls, and here they have no type to be aimed by.
        if self.data.is_placeholder_instance(d_nr) {
            return;
        }
        let concrete = &bindings
            .first()
            .map_or(Type::Unknown(0), |(_, b)| b.clone());
        // The nested call's own FIRST ARGUMENT type, not the outer binding.
        //
        // This used to instantiate every nested generic at `concrete` — the type the OUTER
        // monomorph bound its variable to.  That is right only when the nested generic's
        // first parameter is a bare `T`; with `vector<T>` — the ordinary spelling — the
        // callee was handed `integer` where its parameter reads `vector<T>`, resolution
        // answered `Unknown`, and the program was refused with *"Cannot resolve generic
        // type parameter from argument type"*.  A generic calling a generic is the whole
        // point of the feature, so the shape is not exotic.
        //
        // The argument's type comes from the monomorph's own variable table, which
        // `fill_monomorph_body` has already substituted, so it is the CONCRETE type the
        // call really passes.  Anything that is not a plain variable falls back to
        // `concrete`, which is what every caller got before.
        let mut targets: Vec<(u32, Type)> = Vec::new();
        // `(instance called, its template)` for a call the template aimed at an instance of
        // ANOTHER generic bound to one of its own type variables (`outer<S>` calling `inner(s)`
        // binds `inner`'s variable to `S`).  That instance is keyed by `S`, so no lookup by
        // the outer binding finds it; its call is aimed through the template it names.
        let mut via_template: Vec<(u32, u32)> = Vec::new();
        let mono_vars = self.data.body(d_nr).variables.clone();
        self.data.body(d_nr).code.walk(&mut |v| {
            if let Value::Call(d, args) = v
                && *d != u32::MAX
                && (*d as usize) < self.data.definitions.len()
                && !targets.iter().any(|(t, _)| t == d)
            {
                let template = if self.data.def(*d).def_type() == DefType::Generic {
                    *d
                } else {
                    let ph = self.placeholder_instance_template(*d);
                    if ph == u32::MAX {
                        // `@FR-G-Default` — an un-overridden bound-method stub whose bound
                        // supplies a default `{ … }` body instantiates that default template.
                        self.data.bound_stub_default_fn(*d)
                    } else {
                        ph
                    }
                };
                if template == u32::MAX {
                    return;
                }
                if template != *d {
                    via_template.push((*d, template));
                }
                // A first argument that is not a plain variable takes the callee's first
                // parameter under this instance's bindings — the callee is the template or an
                // instance bound to this template's variables, so that is the argument's type
                // at a variable position.  The FIRST binding is only the last resort: with two
                // variables it is often the other one's (`inner(bs[i], a)` inside
                // `outer<A, B>` bound `inner` at `A`, and read a text as an integer).
                let from_param = self
                    .data
                    .def(*d)
                    .attributes
                    .iter()
                    .find(|a| !a.hidden)
                    .map(|a| Self::substitute_all(a.typedef.clone(), bindings))
                    .filter(|t| !t.is_unknown() && !self.data.mentions_type_var(t));
                let arg_tp = match args.first().map(Value::unspan) {
                    Some(Value::Var(a)) if *a < mono_vars.count() => mono_vars.tp(*a).clone(),
                    Some(Value::Call(op, inner))
                        if self.data.def(*op).name() == "OpCreateStack"
                            && let Some(Value::Var(a)) = inner.first().map(Value::unspan)
                            && *a < mono_vars.count() =>
                    {
                        mono_vars.tp(*a).clone()
                    }
                    _ => from_param.unwrap_or_else(|| concrete.clone()),
                };
                targets.push((*d, arg_tp));
            }
        });
        // loft#1033 — a par WORKER is a generic too, and it does not ride in the IR as a
        // `Value::Call`: the parallel ops carry their worker as a d_nr INTEGER argument
        // (`parallel_for(input, elem_size, return_size, threads, fn_d_nr, …)`), so the walk
        // above cannot see it and a template's worker stayed the template. The interpreter
        // dispatches by d_nr and survived that; `--native` emits a direct call and died on
        // `cannot find function n_idf`, because a template emits no code.
        //
        // Recognised by TWO facts at once rather than by argument position: the enclosing
        // call is one of the `n_parallel_*` family, and the integer is a d_nr this parser
        // already recorded as a par worker (`par_worker_defs`) whose def is a template.
        // Either test alone could match an ordinary integer that happens to equal a d_nr;
        // together they cannot, and neither hardcodes the operand index, which is the
        // layout's own business at the build site.
        let par_workers: Vec<(u32, Type)> = {
            let mut found: Vec<(u32, Type)> = Vec::new();
            self.data.body(d_nr).code.walk(&mut |v| {
                if let Value::Call(d, args) = v
                    && *d != u32::MAX
                    && (*d as usize) < self.data.definitions.len()
                    && self.data.def(*d).name().starts_with("n_parallel_")
                    // C23-R2: the stdlib's builtin, not a program's `parallel_…` (`@FR-F-Std`).
                    && self.data.def(*d).is_stdlib()
                {
                    for a in args {
                        if let Value::Int(w) = a.unspan()
                            && let Ok(w) = u32::try_from(*w)
                            && (w as usize) < self.data.definitions.len()
                            && self.par_worker_defs.contains(&w)
                            && !found.iter().any(|(t, _)| *t == w)
                        {
                            let template = if self.data.def(w).def_type() == DefType::Generic {
                                w
                            } else {
                                let ph = self.placeholder_instance_template(w);
                                if ph == u32::MAX {
                                    self.data.bound_stub_default_fn(w)
                                } else {
                                    ph
                                }
                            };
                            if template != u32::MAX {
                                if template != w {
                                    via_template.push((w, template));
                                }
                                let first_tp = self
                                    .data
                                    .def(w)
                                    .attributes
                                    .iter()
                                    .find(|attr| !attr.hidden)
                                    .map(|attr| {
                                        Self::substitute_all(attr.typedef.clone(), bindings)
                                    })
                                    .filter(|t| !t.is_unknown() && !self.data.mentions_type_var(t))
                                    .unwrap_or_else(|| concrete.clone());
                                found.push((w, first_tp));
                            }
                        }
                    }
                }
            });
            found
        };
        let par_worker_callees: std::collections::HashSet<u32> =
            par_workers.iter().map(|(w, _)| *w).collect();
        targets.extend(par_workers);
        // Create the monomorphs FIRST, before the context swap below: instantiation
        // parses against `self.vars` / `self.context`, and it must see the ordinary
        // ones, not this monomorph's.
        let mut remap: HashMap<u32, u32> = HashMap::new();
        for (callee, arg_tp) in targets {
            let t = via_template
                .iter()
                .find(|(c, _)| *c == callee)
                .map_or(callee, |(_, tmpl)| *tmpl);
            // A free template is stored `n_<name>`; a METHOD template under its receiver's
            // key, `t_6vector_head` (loft#1539).  Both instantiate from the template itself.
            let key = self.data.def(t).name().to_string();
            let name = if let Some((_, _, m)) = Data::parse_iface_default_fn(&key) {
                m.to_string()
            } else {
                match key.strip_prefix("n_") {
                    Some(free) => free.to_string(),
                    None if key.starts_with("t_") => Self::method_spelling(&key),
                    None => continue,
                }
            };
            // The call's own first argument, and — for a variable named in a LATER parameter
            // (`D-Every-Var`) — the callee's parameters with this instance's bindings: the
            // callee is the template or an instance bound to this template's variables, so
            // its parameter types are the arguments' static types at every variable position.
            let mut arg_types = vec![arg_tp];
            arg_types.extend(
                self.data
                    .def(callee)
                    .attributes
                    .iter()
                    .filter(|a| !a.hidden)
                    .skip(1)
                    .map(|a| Self::substitute_all(a.typedef.clone(), bindings)),
            );
            let inst = self.instantiate_template(t, &name, &arg_types);
            if inst != u32::MAX && inst != t && inst != callee {
                if par_worker_callees.contains(&callee) {
                    self.data.def_used(inst);
                    self.par_worker_defs.insert(inst);
                }
                remap.insert(callee, inst);
            }
        }
        // Repair the ARG LISTS too, and not only for the calls remapped above:
        // `re_resolve_call` retargets a type-variable-dependent call by LOOKUP during
        // the substitution, so a call in this body can already point at a monomorph
        // whose ABI grew — `promote_monomorph_text_return` gives a `-> text` callee a
        // hidden `&text` buffer — while still carrying the template's argument count.
        // That is the "Too few parameters on t_6Sqlite_dump (got 4, need 5)" ICE, and a
        // lookup-retargeted call reaches it without ever having been in `remap`. So the
        // set is every call this body makes that is short of its target's arity.
        let mut short_calls: crate::fxhash::FxHashSet<u32> = crate::fxhash::FxHashSet::default();
        let mut needs_abi_reconcile = false;
        let mut unbuffered: Vec<u32> = Vec::new();
        self.data.body(d_nr).code.walk(&mut |v| {
            if let Value::Call(d, args) = v {
                let target = remap.get(d).copied().unwrap_or(*d);
                if target != u32::MAX
                    && (target as usize) < self.data.definitions.len()
                    && self.data.def(target).def_type() == DefType::Function
                    && !self.data.def(target).name().starts_with("Op")
                {
                    let n_attrs = self.data.attributes(target);
                    if target != d_nr
                        && matches!(self.data.def(target).returned().base(), Type::Text(_))
                        && self.data.def(target).text_work_buffers() == 0
                    {
                        unbuffered.push(target);
                    }
                    if args.len() < n_attrs {
                        short_calls.insert(target);
                    } else if args.len() > n_attrs
                        && args[n_attrs..].iter().all(|a| {
                            matches!(a.unspan(), Value::Var(v) if {
                                let nm = mono_vars.label(*v);
                                nm.starts_with("__ref_") || nm.starts_with("__work_")
                            })
                        })
                    {
                        needs_abi_reconcile = true;
                    } else {
                        for (i, attr) in self.data.def(target).attributes().iter().enumerate() {
                            if attr.hidden
                                && matches!(
                                    attr.typedef.base(),
                                    Type::RefVar(inner) if matches!(inner.base(), Type::Text(_))
                                )
                                && let Some(arg) = args.get(i)
                                && let Value::Var(vr) = arg.unspan()
                                && !matches!(mono_vars.tp(*vr).base(), Type::RefVar(_))
                            {
                                needs_abi_reconcile = true;
                            }
                        }
                    }
                }
            }
        });
        if !self.first_pass {
            self.unbuffered_calls
                .extend(unbuffered.into_iter().map(|t| (d_nr, t)));
        }
        if crate::env_once!(std::env::var_os("LOFT_DBG_ACC").is_some()) {
            let names: Vec<String> = remap
                .iter()
                .map(|(a, b)| format!("{}->{}", self.data.def(*a).name(), self.data.def(*b).name()))
                .collect();
            eprintln!(
                "[acc-mono] nested in {}: remap={names:?} short={}",
                self.data.def(d_nr).name(),
                short_calls.len()
            );
        }
        if remap.is_empty() && short_calls.is_empty() && !needs_abi_reconcile {
            return;
        }
        let promoted = short_calls;
        // Swap this monomorph's parse context in — `add_defaults`, reached through
        // `patch_tret_call`, mints a work-text into `self.vars`, which must be THIS
        // function's table. Same swap `promote_monomorph_text_return` performs.
        let saved_ctx = self.context;
        std::mem::swap(
            &mut self.vars,
            &mut self.data.bodies[d_nr as usize].variables,
        );
        self.context = d_nr;
        let before: std::collections::HashSet<u16> = self.vars.work_texts().into_iter().collect();
        self.vars.sync_work_counters();
        let mut code = std::mem::replace(&mut self.data.bodies[d_nr as usize].code, Value::Null);
        Self::retarget_calls(&mut code, &remap);
        self.unbox_record_answers(&mut code, &remap, d_nr);
        // …and the par-worker d_nr INTEGERS, which `retarget_calls` does not reach
        // (loft#1033). Same two-fact recognition as the collection walk above.
        if !remap.is_empty() {
            let par_names: std::collections::HashSet<u32> = remap.keys().copied().collect();
            code.map_nodes(&mut |v| {
                if let Value::Call(d, args) = v
                    && *d != u32::MAX
                    && (*d as usize) < self.data.definitions.len()
                    && self.data.def(*d).name().starts_with("n_parallel_")
                    // C23-R2: the stdlib's builtin, not a program's `parallel_…` (`@FR-F-Std`).
                    && self.data.def(*d).is_stdlib()
                {
                    for a in args.iter_mut() {
                        if let Value::Int(w) = a
                            && let Ok(w32) = u32::try_from(*w)
                            && par_names.contains(&w32)
                            && let Some(fresh) = remap.get(&w32)
                        {
                            *a = Value::Int(*fresh as i32);
                        }
                    }
                }
            });
        }
        // A `-> text` callee was promoted to deliver through a hidden `&text` buffer
        // (`promote_monomorph_text_return`, inside the instantiation above), so the call
        // this body already carries is one argument short of the ABI it now targets —
        // the "Too few parameters on t_6Sqlite_inner (got 3, need 4)" ICE. This is the
        // same mismatch `patch_tret_callers` fixes for a directly-parsed caller, so it is
        // the same repair.
        self.patch_tret_call(&mut code, &promoted);
        self.reconcile_monomorph_call_abis(&mut code);
        // A minted retbuf is not declared at the top level, so `scopes::check` would
        // scope it to the arg block and free it there — before the callee fills it.
        // Replay the hoist `patch_tret_callers` does for exactly this reason.
        if let Value::Block(bl) = &mut code {
            for wt in self.vars.work_texts() {
                if !before.contains(&wt) {
                    bl.operators
                        .insert(0, v_set(wt, Value::Text(String::new())));
                }
            }
        }
        self.data.bodies[d_nr as usize].code = code;
        std::mem::swap(
            &mut self.vars,
            &mut self.data.bodies[d_nr as usize].variables,
        );
        self.context = saved_ctx;
    }

    /// Reconcile hidden return-buffer arguments after monomorphisation (`#2704`, `@PLN235`):
    /// - trim excess trailing hidden `__retbuf` arguments when a `-> Self` / `-> T` callee
    ///   specialised to a stack-returned type (or an unpromoted `-> text` callee);
    /// - wrap a substituted `Type::Text` `__ref_N` variable in `OpCreateStack` (`#default ref`)
    ///   when a `-> Self` bound stub's `__retbuf` specialised to a `&text` (`RefVar(Text)`)
    ///   work buffer, and initialise `__ref_N` to `""` rather than `null`.
    fn reconcile_monomorph_call_abis(&mut self, code: &mut Value) {
        let ref_def = self.data.def_nr("reference");
        let mut promoted_text_refs: std::collections::HashSet<u16> =
            std::collections::HashSet::new();
        let mut retired_retbufs: std::collections::HashSet<u16> = std::collections::HashSet::new();
        code.map_nodes(&mut |v| {
            let Value::Call(d, args) = v else {
                return;
            };
            let callee = *d;
            if callee == u32::MAX
                || (callee as usize) >= self.data.definitions.len()
                || self.data.def(callee).def_type() != DefType::Function
                || self.data.def(callee).name().starts_with("Op")
            {
                return;
            }
            let n_attrs = self.data.attributes(callee);
            if args.len() > n_attrs
                && args[n_attrs..].iter().all(|a| {
                    matches!(a.unspan(), Value::Var(v) if {
                        let nm = self.vars.label(*v);
                        nm.starts_with("__ref_") || nm.starts_with("__work_")
                    })
                })
            {
                for dropped in &args[n_attrs..] {
                    if let Value::Var(buf_v) = dropped.unspan() {
                        retired_retbufs.insert(*buf_v);
                    }
                }
                args.truncate(n_attrs);
            }
            for i in 0..n_attrs.min(args.len()) {
                let (is_hidden_text_buf, is_unused_retbuf) = {
                    let def = self.data.def(callee);
                    let attr = &def.attributes()[i];
                    let text_buf = attr.hidden
                        && matches!(
                            attr.typedef.base(),
                            Type::RefVar(inner) if matches!(inner.base(), Type::Text(_))
                        );
                    // `@FR-G-Default` × `@FR-G-Mono` — a bodyless bound-method stub defaults to
                    // borrowing its hidden `__retbuf`, stamping `["__ref_N"]` onto the caller's
                    // destination local.  When the retargeted monomorph keeps `__retbuf` in its
                    // signature (inherited from the template) yet answers an OWNED collection or
                    // record (`returned` does not depend on attribute `i`), strip `buf_v` from
                    // the caller's deps so the caller frees the returned store as well as its
                    // unused `__ref_N` buffer.
                    let unused_retbuf = attr.hidden
                        && !text_buf
                        && matches!(
                            attr.typedef.base(),
                            Type::Vector(_, _) | Type::Reference(_, _) | Type::Enum(_, true, _)
                        )
                        && !def.returned().depend().contains(&(i as u16));
                    (text_buf, unused_retbuf)
                };
                if is_unused_retbuf {
                    if let Value::Var(buf_v) = args[i].unspan() {
                        retired_retbufs.insert(*buf_v);
                    }
                    continue;
                }
                if !is_hidden_text_buf {
                    continue;
                }
                let Value::Var(vr) = args[i].unspan() else {
                    continue;
                };
                let vr = *vr;
                if matches!(self.vars.tp(vr).base(), Type::RefVar(_)) {
                    continue;
                }
                promoted_text_refs.insert(vr);
                let stack_call = self.cl("OpCreateStack", &[Value::Var(vr)]);
                args[i] = v_block(
                    vec![v_set(vr, Value::Text(String::new())), stack_call],
                    Type::Reference(ref_def, crate::data::Deps::frame1(vr)),
                    "default ref",
                );
            }
        });
        if !promoted_text_refs.is_empty() {
            code.map_nodes(&mut |v| {
                if let Value::Set(vr, rhs) = v
                    && promoted_text_refs.contains(vr)
                    && matches!(rhs.unspan(), Value::Null)
                {
                    **rhs = Value::Text(String::new());
                }
            });
        }
        if !retired_retbufs.is_empty() {
            self.strip_retired_retbuf_deps(code, &retired_retbufs);
        }
    }

    /// Drop retired hidden `__ref_N` / `__work_N` buffers from variable and block-result deps.
    fn strip_retired_retbuf_deps(
        &mut self,
        code: &mut Value,
        retired_retbufs: &std::collections::HashSet<u16>,
    ) {
        for v in 0..self.vars.count() {
            let cur = self.vars.tp(v).depend();
            if cur.iter().any(|d| retired_retbufs.contains(d)) {
                let kept: Vec<u16> = cur
                    .into_iter()
                    .filter(|d| !retired_retbufs.contains(d))
                    .collect();
                let updated = self.vars.tp(v).with_deps(&crate::data::Deps::frame(kept));
                self.vars.set_type(v, updated);
            }
        }
        code.map_nodes(&mut |v| {
            if let Value::Block(bl) = v {
                let cur = bl.result.depend();
                if cur.iter().any(|d| retired_retbufs.contains(d)) {
                    let kept: Vec<u16> = cur
                        .into_iter()
                        .filter(|d| !retired_retbufs.contains(d))
                        .collect();
                    bl.result = bl.result.with_deps(&crate::data::Deps::frame(kept));
                }
            }
        });
    }

    /// Re-point every `Call` in the tree whose target appears in `remap`.
    pub(super) fn retarget_calls(v: &mut Value, remap: &HashMap<u32, u32>) {
        if let Value::Call(d, _) = v
            && let Some(&to) = remap.get(d)
        {
            *d = to;
        }
        v.for_each_child_mut(&mut |c| Self::retarget_calls(c, remap));
    }

    /// Substitute all occurrences of `Type::Reference(tv_nr, _)` with `concrete` in a type.
    /// Apply every `(holder → bound-to)` pair of a monomorph to one type, in order.
    ///
    /// The pairs are disjoint by construction — a type variable and each associated type
    /// are separate definitions — so the order only fixes which is tried first, never the
    /// result.
    pub(super) fn substitute_all(tp: Type, bindings: &[(u32, Type)]) -> Type {
        tp.substitute_all(bindings)
    }

    /// loft#2156 — a vector backing's wrapper type at this instance's bindings.
    ///
    /// The template mints a vector local's backing (`__vdb_N`) as `ref(main_vector<E>)`, a
    /// NAMED wrapper struct whose only field is `vector<E>`.  A reference to that struct does
    /// not mention the type variable — only its field does — so substitution walks past it
    /// and the instance kept `main_vector<K>`: its backing was built with the placeholder's
    /// zero-size element, and a deep copy of it (`OpCopyRecord` through that row) copied
    /// `length * 0` bytes.  `sort_by` answered a scrambled vector wherever the store swap
    /// that hides the copy is declined.  The wrapper is a function of its element, so the
    /// instance's wrapper is the one over the substituted element (@FR-G-Mono).
    ///
    /// `None` for every other type, and for a wrapper over a concrete element.
    pub(super) fn instance_vector_wrapper(
        &mut self,
        tp: &Type,
        bindings: &[(u32, Type)],
    ) -> Option<Type> {
        let Type::Reference(w, deps) = tp.base() else {
            return None;
        };
        if self.first_pass
            || !matches!(self.data.def_type(*w), DefType::Struct)
            || !self.data.def(*w).name().starts_with("main_vector<")
        {
            return None;
        }
        let Some(Type::Vector(elem, _)) = self
            .data
            .def(*w)
            .attributes()
            .first()
            .map(|a| a.typedef.base())
        else {
            return None;
        };
        if !bindings
            .iter()
            .any(|(h, _)| self.data.type_mentions(elem, *h))
        {
            return None;
        }
        let mut elem = Self::substitute_all((**elem).clone(), bindings);
        // `@FR-L-Null-Tag` — a variable bound to `S?` has its elements behind their tag, as a
        // written `vector<S?>` has: over the bare `S?` the wrapper's row had the width of `S`.
        if matches!(&elem, Type::Optional(_)) && matches!(elem.base(), Type::Reference(..)) {
            elem = self.data.element_binding(&mut self.lexer, elem);
        }
        self.refuse_closure_carrying_collection(&elem);
        let fresh = self.data.vector_def(&mut self.lexer, &elem);
        self.vector_wrapper_known_type(fresh);
        let fresh = Type::Reference(fresh, deps.clone());
        // A nullable backing stays nullable.
        Some(match tp {
            Type::Optional(_) => Type::Optional(Box::new(fresh)),
            _ => fresh,
        })
    }

    /// `[T ↦ C]` over one type — @FR-G-Mono's *"applied throughout"*, for the signature
    /// half.  Its twin for the variable table is `Function::subst_type`.
    pub(super) fn substitute_type(tp: Type, tv_nr: u32, concrete: &Type) -> Type {
        // Every former descends through the keystone (`Type::substitute`), so `[T ↦ C]`
        // reaches a type variable wherever it sits.  The four arms that one home replaced
        // were added one defect at a time (the tuple, the optional, the iterator), each the
        // same omission a former further out.
        tp.substitute(tv_nr, concrete)
    }

    /// Recursively substitute types in a Value IR tree and re-resolve Call targets
    /// whose first parameter references the type variable.
    /// Walks a generic-template's IR and substitutes the type variable
    /// `tv_nr` with the concrete `concrete` type, both in variable types
    /// and in IR-shape decisions that depend on T's resolved shape.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(super) fn substitute_type_in_value(
        val: Value,
        tv_nr: u32,
        concrete: &Type,
        iter_stride: ElemRead,
        tmpl_vars: &Function,
        data: &Data,
    ) -> Value {
        match val {
            Value::Call(d, args) => {
                let new_args: Vec<_> = args
                    .into_iter()
                    .map(|a| {
                        Self::substitute_type_in_value(
                            a,
                            tv_nr,
                            concrete,
                            iter_stride,
                            tmpl_vars,
                            data,
                        )
                    })
                    .collect();
                // `@FR-Op-Bound` — `Ordered`'s `<` at a type whose order is its `operator
                // compare`: `a < b` is `a.compare(b) == Less`, one call (`@FR-Op-Order`).
                // `@FR-Op-Bound` — `Addable`'s `+`, `Subtractable`'s `-` and `Numeric`'s `*` at
                // such a type are its `operator plus` / `minus` / `times`, one call each.  The
                // stub is matched at its VISIBLE arity: a member answering a struct carries a
                // hidden return buffer, which the stub and the member both take, in place.
                if let Some(form) = [
                    ("OpAdd", 2),
                    ("OpMin", 2),
                    ("OpMul", 2),
                    ("OpDiv", 2),
                    ("OpRem", 2),
                    ("OpMin", 1),
                ]
                .into_iter()
                .find(|(op, n)| Data::is_bound_stub_for(data.def(d).name(), op, *n))
                .and_then(|(op, n)| Data::operator_form_of_member(op, n))
                    && let Some(m) = data.operator_member_with(
                        form,
                        &data
                            .visible_params(d)
                            .into_iter()
                            .map(|t| Self::substitute_type(t.clone(), tv_nr, concrete))
                            .collect::<Vec<_>>(),
                        Some(&Self::substitute_type(
                            data.def(d).returned().clone(),
                            tv_nr,
                            concrete,
                        )),
                    )
                    && data.def(m).attributes().len() == new_args.len()
                {
                    return Value::Call(m, new_args);
                }
                // The stub must be THIS type variable's: substituting `T` leaves a `<` over
                // another variable `K` alone, or `sort_by<T, K>` compared its keys with `T`'s
                // `operator compare` (loft#2269).
                let names_tv = |d: u32| {
                    data.visible_params(d).first().is_some_and(|t| {
                        Self::substitute_type((*t).clone(), tv_nr, concrete) != **t
                    })
                };
                if new_args.len() == 2
                    && Data::is_bound_stub_for(data.def(d).name(), "OpLt", 2)
                    && names_tv(d)
                    && let Some(cmp) = data.operator_compare_for(concrete)
                {
                    let read = Value::Call(
                        data.def_nr("OpConvIntFromEnum"),
                        vec![Value::Call(cmp, new_args)],
                    );
                    return Value::Call(
                        data.def_nr("OpEqInt"),
                        vec![read, Value::Int(data.ordering_discriminant("Less"))],
                    );
                }
                // `@FR-Op-EnumNum`, `@FR-Op-Bound`, `@C204` — at a plain enum, `Ordered`'s `<` and
                // `compare` are the order of its declaration: the variant numbers compared, as a
                // `<` written on the enum itself is (`OpLtInt` over `OpConvIntFromEnum`).
                if new_args.len() == 2
                    && names_tv(d)
                    && matches!(concrete.base(), Type::Enum(_, false, _))
                    && crate::keys::enum_declared_order_enabled()
                {
                    let lt = Data::is_bound_stub_for(data.def(d).name(), "OpLt", 2);
                    let cmp =
                        Data::is_bound_stub_for(data.def(d).name(), &Data::op_key("compare"), 2);
                    let int_cmp = data.find_op_method(u16::MAX, "compare", &crate::data::I32);
                    let to_int = data.def_nr("OpConvIntFromEnum");
                    if (lt || (cmp && int_cmp != u32::MAX)) && to_int != u32::MAX {
                        let ords = new_args
                            .into_iter()
                            .map(|a| Value::Call(to_int, vec![a]))
                            .collect();
                        return Value::Call(
                            if lt { data.def_nr("OpLtInt") } else { int_cmp },
                            ords,
                        );
                    }
                }
                // Re-resolve call target if it references the type variable.
                let new_d = Self::re_resolve_call(d, tv_nr, concrete, data);
                // `(G-Sat-Eq)`, @C91 — a bound `==` over a type with no `OpEq` of its own is its
                // content `==`.  Its schema row is not reachable from here, so the call is
                // marked and `resolve_content_eq` (parser side) fills the row in.
                if new_args.len() == 2
                    && Data::is_bound_stub_for(data.def(d).name(), "OpEq", 2)
                    && names_tv(d)
                    && (new_d == u32::MAX || new_d == d || data.def(new_d).name() == "OpEqRef")
                {
                    let mut marked = new_args;
                    marked.push(Value::Int(Self::CONTENT_EQ_PENDING));
                    marked.push(Value::Int(tv_nr as i32));
                    return Value::Call(data.def_nr("OpEqContent"), marked);
                }
                // `(G-Sat-Print)`, `@FR-G-Sat-Print` — a bound `.to_text()` / `as text` on a
                // type with no 1-argument `operator to_text` lowers through `append_data`
                // (`resolve_pending_to_text`), matching `"{x}"`.
                if new_args.len() == 2
                    && Data::is_bound_stub_for(data.def(d).name(), Data::TO_TEXT_KEY, 1)
                    && names_tv(d)
                    && (new_d == u32::MAX || new_d == d)
                {
                    let mut marked = new_args;
                    marked.push(Value::Int(Self::TO_TEXT_PENDING));
                    marked.push(Value::Int(tv_nr as i32));
                    return Value::Call(d, marked);
                }
                // I9-vec: fix vector element access with baked-in elm_size=0.
                // The template bakes elm_size=0 for type-variable elements and omits the
                // value-extraction wrapper (OpGetInt/OpGetFloat/etc.).  Fix both here.
                //
                // P252 fix (2026-05-11): also recognise `OpGetVectorNullable`
                // — plan-07 phase 4 step 4.6 swapped the for-loop iter step
                // from `OpGetVector` to its Nullable peer (so OOB at end-of-
                // iteration returns null instead of raising).  Without this
                // arm, bounded-generic for-loops over a struct vector left
                // the iter step at `OpGetVectorNullable(v, 0, idx)` with
                // size=0 — every iteration read element 0, producing the
                // FIRST item's value for every iteration (P252).  The
                // Nullable peer's arg shape is identical to OpGetVector
                // (r, size, idx) so the elm_size fixup logic is unchanged.
                // **Only a TYPE-VARIABLE element is rewritten**, and the baked
                // stride of 0 is how one is recognised — that is what the
                // paragraph above means by "the template bakes elm_size=0 for
                // type-variable elements".  A read with a NON-ZERO stride is a
                // vector of some concrete type that merely happens to live in a
                // generic body, and its stride is already right.
                //
                // Without this guard every `OpGetVector` in the body was
                // retargeted to T's stride, so a plain `vector<float>` local was
                // written with stride 8 and read with the stride of whatever T
                // happened to be.  Silent: an 8-byte T (a one-field struct — the
                // shape most tests use) gives the correct answer by coincidence,
                // and anything wider reads garbage from element 1 onward, while
                // `len()` and the same vector passed to a NON-generic helper stay
                // correct.
                // @PLN165 C2 — with several variables the stride names WHICH variable's element
                // it reads (`type_var_stride`), so this pass rewrites only its own; a legacy `0`
                // (a cached one-variable template) is still that one variable's.
                if new_d != u32::MAX
                    && (new_d as usize) < data.definitions.len()
                    && (data.def(new_d).name() == "OpGetVector"
                        || data.def(new_d).name() == "OpGetVectorNullable")
                    && new_args.len() == 3
                    && matches!(&new_args[1], Value::Int(n)
                        if *n == 0 || *n == Self::type_var_stride(tv_nr))
                {
                    let cur_size = if let Value::Int(n) = &new_args[1] {
                        *n
                    } else {
                        0
                    };
                    // The stride comes from `vector_elem_iter_stride` (the one
                    // home, computed by the caller) — NOT a re-derived byte-sum;
                    // see that helper for why the two drifted.
                    // A linked element is a record id in the slot: the read dereferences it,
                    // as the concrete path's `OpVectorRef` does.  Reading the slot's address
                    // instead handed the body the id's bytes as the record.
                    if iter_stride.linked {
                        let deref = if data.def(new_d).name() == "OpGetVector" {
                            "OpVectorRef"
                        } else {
                            "OpVectorRefNullable"
                        };
                        let mut it = new_args.into_iter();
                        let (vec, _, idx) = (it.next(), it.next(), it.next());
                        return Value::Call(
                            data.def_nr(deref),
                            vec![vec.unwrap_or(Value::Null), idx.unwrap_or(Value::Null)],
                        );
                    }
                    let elm_size = iter_stride.stride;
                    if elm_size != cur_size {
                        let mut fixed = new_args;
                        fixed[1] = Value::Int(elm_size);
                        let call = Value::Call(new_d, fixed);
                        return Self::wrap_vector_get_val(call, concrete, data);
                    }
                    return Self::wrap_vector_get_val(Value::Call(new_d, new_args), concrete, data);
                }
                // P239 fix (2026-05-11): the for-loop iter-termination
                // check generated by `parser/collections.rs::iter_for`
                // emits `OpConvBoolFromRef(Var(loop_var))` for any
                // loop variable typed `Reference` — including
                // `Reference(T_d_nr, …)` for generic-T element
                // iteration.  When T monomorphises to a primitive
                // (integer / text / float / single / character /
                // enum), the substituted Var is now that primitive
                // type but the IR still has `OpConvBoolFromRef`,
                // which crashes interp (treats `i64` as a `DbRef` —
                // SIGSEGV) and breaks native.
                // Swap the conversion op to the matching primitive
                // peer when the substituted concrete type tells us
                // what shape the value actually is.
                // `@FR-G-Mono` — only rewrite `OpConvBoolFromRef` when its operand was typed as
                // `Reference(tv_nr, …)` in the template (`tmpl_vars`); an unrelated concrete
                // `DbRef` local (`reduce` over `sorted<Entry[k]>`, `if opt_rec`, …) keeps
                // `OpConvBoolFromRef` even when `tv_nr` binds to `integer` or `text`.
                let conv_is_this_tv = new_args.len() == 1
                    && matches!(new_args[0].unspan(), Value::Var(v)
                        if *v < tmpl_vars.count()
                            && matches!(tmpl_vars.tp(*v).base(), Type::Reference(r, _) if *r == tv_nr));
                if new_d != u32::MAX
                    && (new_d as usize) < data.definitions.len()
                    && data.def(new_d).name() == "OpConvBoolFromRef"
                    && conv_is_this_tv
                {
                    // EXHAUSTIVE, and the arms answer what `coalesce_not_null` answers
                    // for the same type — this map is a MIRROR of that decision, and the
                    // two spellings it was missing (`boolean`, `character`) are the two
                    // the `??` null check was missing for the same reason.  This fixup
                    // fires on no program, because a `for` over a vector now terminates on the LENGTH
                    // rather than on a null element, so the `OpConvBoolFromRef` the P239
                    // comment below describes is no longer emitted.  It is completed
                    // rather than deleted because completing can only repair more paths
                    // than today and never fewer: if some lowering revives that shape, a
                    // scalar loop variable gets the right test instead of a `rec` read.
                    let conv: Option<Value> = match concrete.base() {
                        Type::Integer(_) => {
                            Self::conv_bool_call("OpConvBoolFromInt", &new_args, data)
                        }
                        Type::Text(_) => {
                            Self::conv_bool_call("OpConvBoolFromText", &new_args, data)
                        }
                        Type::Float => Self::conv_bool_call("OpConvBoolFromFloat", &new_args, data),
                        Type::Single => {
                            Self::conv_bool_call("OpConvBoolFromSingle", &new_args, data)
                        }
                        Type::Character => {
                            Self::conv_bool_call("OpConvBoolFromCharacter", &new_args, data)
                        }
                        Type::Enum(_, false, _) => {
                            Self::conv_bool_call("OpConvBoolFromEnum", &new_args, data)
                        }
                        // A boolean's "is not null" is not a single op — it is `!= 255`,
                        // the same two-op form `coalesce_not_null` builds — so it is the
                        // one arm that cannot be a name.
                        Type::Boolean => {
                            let ne = data.def_nr("OpNeBool");
                            // @C73 — a boolean's null is 255, a third state beside 0 and 1.
                            let null_b = data.def_nr("OpConvBoolFromNull");
                            if ne == u32::MAX || null_b == u32::MAX {
                                None
                            } else {
                                Some(Value::Call(
                                    ne,
                                    vec![new_args[0].clone(), Value::Call(null_b, vec![])],
                                ))
                            }
                        }
                        // DbRef-shaped: `OpConvBoolFromRef` IS the right test, so the
                        // site is left as the template built it.
                        Type::Reference(_, _)
                        | Type::Enum(_, true, _)
                        | Type::Vector(_, _)
                        | Type::Sorted(_, _, _)
                        | Type::Hash(_, _, _)
                        | Type::Index(_, _, _)
                        | Type::Radix(_, _, _)
                        | Type::Trie(_, _, _)
                        | Type::Iterator(..)
                        | Type::Function(..)
                        | Type::Routine(_)
                        | Type::RefVar(_)
                        | Type::Tuple(_) => None,
                        // Not loop-variable types: these carry no value to test.
                        Type::Unknown(_)
                        | Type::Null
                        | Type::Void
                        | Type::Never
                        | Type::Keys
                        | Type::Rewritten(_)
                        | Type::Optional(_) => None,
                    };
                    if let Some(call) = conv {
                        return call;
                    }
                }
                // I9-text fixup: when a T-stub had an extra __work_1 parameter
                // (for text-returning interface methods) but the concrete method
                // doesn't, drop the trailing argument to match the concrete signature.
                if new_d != d
                    && new_d != u32::MAX
                    && (new_d as usize) < data.definitions.len()
                    && data.def(new_d).def_type() != DefType::Generic
                {
                    let concrete_params = data.def(new_d).attributes().len();
                    if new_args.len() > concrete_params {
                        let mut trimmed = new_args;
                        trimmed.truncate(concrete_params);
                        return Value::Call(new_d, trimmed);
                    }
                }
                Value::Call(new_d, new_args)
            }
            Value::Block(bl) => {
                let recursed: Vec<Value> = bl
                    .operators
                    .into_iter()
                    .map(|v| {
                        Self::substitute_type_in_value(
                            v,
                            tv_nr,
                            concrete,
                            iter_stride,
                            tmpl_vars,
                            data,
                        )
                    })
                    .collect();
                Value::Block(Box::new(crate::data::Block {
                    operators: recursed,
                    result: Self::substitute_type(bl.result, tv_nr, concrete),
                    name: bl.name,
                    scope: bl.scope,
                    var_size: bl.var_size,
                }))
            }
            Value::Set(v, expr) => Value::Set(
                v,
                Box::new(Self::substitute_type_in_value(
                    *expr,
                    tv_nr,
                    concrete,
                    iter_stride,
                    tmpl_vars,
                    data,
                )),
            ),
            Value::Return(expr) => Value::Return(Box::new(Self::substitute_type_in_value(
                *expr,
                tv_nr,
                concrete,
                iter_stride,
                tmpl_vars,
                data,
            ))),
            Value::If(cond, t, f) => Value::If(
                Box::new(Self::substitute_type_in_value(
                    *cond,
                    tv_nr,
                    concrete,
                    iter_stride,
                    tmpl_vars,
                    data,
                )),
                Box::new(Self::substitute_type_in_value(
                    *t,
                    tv_nr,
                    concrete,
                    iter_stride,
                    tmpl_vars,
                    data,
                )),
                Box::new(Self::substitute_type_in_value(
                    *f,
                    tv_nr,
                    concrete,
                    iter_stride,
                    tmpl_vars,
                    data,
                )),
            ),
            Value::Loop(bl) => Value::Loop(Box::new(crate::data::Block {
                operators: bl
                    .operators
                    .into_iter()
                    .map(|v| {
                        Self::substitute_type_in_value(
                            v,
                            tv_nr,
                            concrete,
                            iter_stride,
                            tmpl_vars,
                            data,
                        )
                    })
                    .collect(),
                result: Self::substitute_type(bl.result, tv_nr, concrete),
                name: bl.name,
                scope: bl.scope,
                var_size: bl.var_size,
            })),
            Value::Drop(expr) => Value::Drop(Box::new(Self::substitute_type_in_value(
                *expr,
                tv_nr,
                concrete,
                iter_stride,
                tmpl_vars,
                data,
            ))),
            Value::Insert(ops) => Value::Insert(
                ops.into_iter()
                    .map(|v| {
                        Self::substitute_type_in_value(
                            v,
                            tv_nr,
                            concrete,
                            iter_stride,
                            tmpl_vars,
                            data,
                        )
                    })
                    .collect(),
            ),
            Value::Iter(name, create, next, extra) => Value::Iter(
                name,
                Box::new(Self::substitute_type_in_value(
                    *create,
                    tv_nr,
                    concrete,
                    iter_stride,
                    tmpl_vars,
                    data,
                )),
                Box::new(Self::substitute_type_in_value(
                    *next,
                    tv_nr,
                    concrete,
                    iter_stride,
                    tmpl_vars,
                    data,
                )),
                Box::new(Self::substitute_type_in_value(
                    *extra,
                    tv_nr,
                    concrete,
                    iter_stride,
                    tmpl_vars,
                    data,
                )),
            ),
            Value::Span(b) => {
                let (pos, inner) = *b;
                let new_inner = Self::substitute_type_in_value(
                    inner,
                    tv_nr,
                    concrete,
                    iter_stride,
                    tmpl_vars,
                    data,
                );
                Value::with_span(pos, new_inner)
            }
            // P237: tuple-constructor elements may contain calls to
            // bound-supplied operator stubs (`t_1T_OpAdd(x, x)` etc.).
            // Without this recursion the call stayed pointing at the
            // generic stub instead of the concrete `t_<len>integer_OpAdd`,
            // producing a native compile error and silent garbage / SIGSEGV under interp.
            Value::Tuple(elems) => Value::Tuple(
                elems
                    .into_iter()
                    .map(|e| {
                        Self::substitute_type_in_value(
                            e,
                            tv_nr,
                            concrete,
                            iter_stride,
                            tmpl_vars,
                            data,
                        )
                    })
                    .collect(),
            ),
            Value::TuplePut(v, idx, val) => Value::TuplePut(
                v,
                idx,
                Box::new(Self::substitute_type_in_value(
                    *val,
                    tv_nr,
                    concrete,
                    iter_stride,
                    tmpl_vars,
                    data,
                )),
            ),
            Value::Yield(val) => Value::Yield(Box::new(Self::substitute_type_in_value(
                *val,
                tv_nr,
                concrete,
                iter_stride,
                tmpl_vars,
                data,
            ))),
            Value::CallRef(v_nr, args) => Value::CallRef(
                v_nr,
                args.into_iter()
                    .map(|a| {
                        Self::substitute_type_in_value(
                            a,
                            tv_nr,
                            concrete,
                            iter_stride,
                            tmpl_vars,
                            data,
                        )
                    })
                    .collect(),
            ),
            other => other,
        }
    }

    /// loft#1016 — replace every deferred `x?` default with the one the CONCRETE
    /// type has.
    ///
    /// `x?` is `x ?? construct_default(T)` (`@FR-N-Default`), and
    /// `construct_default` is a function of `T`.  In a template `T` is a type
    /// VARIABLE, so the answer does not exist yet; [`Parser::build_default`] stamps
    /// those sites [`TV_DEFAULT_BLOCK`](Parser::TV_DEFAULT_BLOCK) and this pass answers
    /// them here, where the monomorph knows what `T` became.
    ///
    /// Runs AFTER type substitution, so a nested generic (`concrete` still a type
    /// variable — `fn outer<S>(s: S?) { inner(s?) }`) re-marks the site and stays
    /// deferred until the outer instantiation names a real type.
    /// Push the hidden `&text` work buffers a monomorph's fn-ref call needs and the
    /// template could not know about — loft#1175.
    ///
    /// The count is a function of the fn-type's RETURN, which only becomes concrete at
    /// substitution, so this asks [`Data::fnref_text_buffers`] again with the monomorph's
    /// own table and pushes what it now answers.  Same count, same order and same builder
    /// as the four parse-time sites, so the callee's slot layout has one description.
    ///
    /// **`args.len() == params.len()` is what says the buffers are still missing.** The
    /// visible arguments are all a parse-time site pushes when the count was zero; a site
    /// whose return was ALREADY concrete text pushed its buffers then and arrives longer,
    /// so it is left alone rather than served twice.
    ///
    /// The variables come from `caller_text_buf`, not the shared `__work_N` counter: this
    /// mint happens after both passes, and taking it from the shared counter would shift
    /// every later `__work_N` (loft#662's class, the reason
    /// `collections::callback_call_ref` already mints this way).
    pub(super) fn push_deferred_fnref_buffers(&mut self, v_nr: u16, args: &mut Vec<Value>) {
        let Type::Function(params, ret, ..) = self.vars.tp(v_nr).clone() else {
            return;
        };
        if args.len() != params.len() {
            return;
        }
        let n = self.data.fnref_text_buffers(params.len(), &ret);
        if n == 0 {
            return;
        }
        let work_vars: Vec<u16> = (0..n)
            .map(|_| self.vars.caller_text_buf(&mut self.lexer))
            .collect();
        self.push_fnref_text_buffers(args, &work_vars);
    }

    /// A NULLABLE result at a tuple `T` (`fn first<T>(v: vector<T>) -> T? { v[0] }`) is the
    /// stored element's REFERENCE — `(τ, σ)?` has no stack spelling, and
    /// `an-absent-tuple-meets-the-type-its-author-declares` pins what it answers — so a tuple
    /// element read that IS the result keeps the reference instead of being unboxed
    /// (`TV_TUPLE_READ`).  Unboxed, the return boxed the tuple again into a record of its own
    /// that no caller freed: one `__tuple` store leaked per call.  `tail` says whether `v`
    /// is in a result position: the body's tail, a tail block's tail, a tail `if`'s arms, and
    /// every `return`'s value wherever it stands.  Answers whether `v` now yields that
    /// reference; a block that does is retyped to the result `ret`, as a hand-written
    /// function's is — left at the stack tuple, an `if` arm's block exit was sized for the
    /// tuple while it held a reference (the interpreter read past the frame).  An `if` yields
    /// it when every arm does; an absent result (`null`) is retyped to it.
    ///
    /// Only where EVERY result is such a read or absent ([`Self::every_result_is_a_tuple_read`]):
    /// a result that also mints on some path (a tuple parameter, a local, a literal) would
    /// be a borrow on one path and an owned record on another, which a call read without a
    /// binding does not free (`@FR-O-Complete`'s join).
    /// There every read stays unboxed, every path mints, and the caller owns the result.
    pub(super) fn keep_returned_tuple_reads(v: &mut Value, tail: bool, ret: &Type) -> bool {
        // A `null` that is a result of its own (`if c { return v[1]; } null`) is that reference
        // absent, as an arm's is.
        if tail && Self::is_absent_arm(v) {
            Self::retype_absent_arm(v, ret);
            return true;
        }
        match v {
            Value::Block(bl)
                if tail && bl.name == Self::TV_TUPLE_READ && bl.operators.len() == 1 =>
            {
                *v = bl.operators.remove(0);
                true
            }
            Value::Span(b) => Self::keep_returned_tuple_reads(&mut b.1, tail, ret),
            Value::Return(inner) => {
                Self::keep_returned_tuple_reads(inner, true, ret);
                false
            }
            Value::Block(bl) => {
                let last = bl.operators.len().saturating_sub(1);
                let mut yields = false;
                for (i, op) in bl.operators.iter_mut().enumerate() {
                    let got = Self::keep_returned_tuple_reads(op, tail && i == last, ret);
                    yields = tail && i == last && got;
                }
                if yields && matches!(bl.result.base(), Type::Tuple(_)) {
                    bl.result = ret.clone();
                }
                yields
            }
            Value::If(c, t, e) => {
                Self::keep_returned_tuple_reads(c, false, ret);
                let then = Self::keep_returned_tuple_reads(t, tail, ret);
                let other = Self::keep_returned_tuple_reads(e, tail, ret);
                tail && then && other
            }
            _ => {
                v.for_each_child_mut(&mut |child| {
                    Self::keep_returned_tuple_reads(child, false, ret);
                });
                false
            }
        }
    }

    /// Is every result of `v` a tuple element read (`TV_TUPLE_READ`) or absent?  `tail`
    /// says whether `v` is in a result position, as in [`Self::keep_returned_tuple_reads`];
    /// a statement is searched for the `return`s it holds.
    pub(super) fn every_result_is_a_tuple_read(v: &Value, tail: bool) -> bool {
        match v {
            Value::Block(bl) if tail && bl.name == Self::TV_TUPLE_READ => true,
            Value::Span(b) => Self::every_result_is_a_tuple_read(&b.1, tail),
            Value::Return(inner) => Self::every_result_is_a_tuple_read(inner, true),
            Value::Block(bl) if !Self::is_deferred_null(bl) => {
                let last = bl.operators.len().saturating_sub(1);
                bl.operators
                    .iter()
                    .enumerate()
                    .all(|(i, op)| Self::every_result_is_a_tuple_read(op, tail && i == last))
            }
            Value::If(c, t, e) => {
                Self::every_result_is_a_tuple_read(c, false)
                    && Self::every_result_is_a_tuple_read(t, tail)
                    && Self::every_result_is_a_tuple_read(e, tail)
            }
            _ if tail => Self::is_absent_arm(v),
            _ => {
                let mut all = true;
                v.for_each_child(&mut |child| {
                    all &= Self::every_result_is_a_tuple_read(child, false);
                });
                all
            }
        }
    }

    /// An `if` arm that answers `null` — a bare `null`, the template's deferred null of `T`
    /// (`TV_NULL_BLOCK`), or a block ending in either: beside an arm answering the stored
    /// element's reference it is that reference absent.
    pub(super) fn is_absent_arm(arm: &Value) -> bool {
        match arm.unspan() {
            Value::Null => true,
            Value::Block(bl) if Self::is_deferred_null(bl) => true,
            Value::Block(bl) => bl.operators.last().is_some_and(Self::is_absent_arm),
            _ => false,
        }
    }

    /// Is `bl` a template's null of a type variable, in either of its marks: the one a conversion
    /// of `null` leaves, or the one a `match` gives its arms and its fallback?
    fn is_deferred_null(bl: &crate::data::Block) -> bool {
        bl.name == Self::TV_NULL_BLOCK || bl.name == Self::TV_NULL_VALUE
    }

    /// Retypes an absent arm's blocks to the result type, the deferred null's included, so
    /// its per-instance null is the reference's (a no-op on any other arm).
    pub(super) fn retype_absent_arm(arm: &mut Value, ret: &Type) {
        if !Self::is_absent_arm(arm) {
            return;
        }
        if let Value::Block(bl) = arm.unspan_mut() {
            if matches!(bl.result.base(), Type::Tuple(_)) {
                bl.result = ret.clone();
            }
            if !Self::is_deferred_null(bl)
                && let Some(tail) = bl.operators.last_mut()
            {
                Self::retype_absent_arm(tail, ret);
            }
        }
    }

    /// The local a template's view copy (`materialized_view_return`) fills, where this
    /// instance's type of it is no record.
    fn view_copy_target(&self, bl: &crate::data::Block) -> Option<u16> {
        let [_, _, Value::Call(_, args), Value::Var(w)] = bl.operators.as_slice() else {
            return None;
        };
        (bl.name == "materialized_view_return"
            && matches!(args.as_slice(), [_, Value::Var(to), _] if to == w)
            && !matches!(
                self.vars.tp(*w).base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            ))
        .then_some(*w)
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(super) fn rewrite_generic_type_defaults(&mut self, val: Value) -> Value {
        match val {
            Value::Block(bl) if bl.name == Self::TV_TUPLE_READ && bl.operators.len() == 1 => {
                let mut bl = *bl;
                let read = self.rewrite_generic_type_defaults(bl.operators.remove(0));
                let Type::Tuple(elems) = bl.result.base().clone() else {
                    return read;
                };
                self.unbox_tuple_from_dbref(read, &elems)
            }
            // @FR-T-Proj — `b.p.1` in a template holds the tuple of a type variable in a temp and
            // reads the member from it.  In the instance the tuple is a list of member reads, so
            // the member IS its own read, as the concrete spelling has it: held in the temp, a
            // record member was a view nobody copied out of the place that ends here.
            Value::Block(bl)
                if bl.name == "tuple_tmp"
                    && let [Value::Set(w, _), Value::TupleGet(from, _)] =
                        bl.operators.as_slice()
                    && w == from =>
            {
                let mut bl = *bl;
                let (Some(Value::TupleGet(w, i)), Some(Value::Set(_, source))) =
                    (bl.operators.pop(), bl.operators.pop())
                else {
                    unreachable!("matched above");
                };
                let mut source = self.rewrite_generic_type_defaults(*source);
                match source.unspan_mut() {
                    Value::Tuple(members) if (i as usize) < members.len() => {
                        return members.swap_remove(i as usize);
                    }
                    Value::Block(held)
                        if held.name == "tuple_unbox"
                            && matches!(held.operators.last(), Some(Value::Tuple(m)) if (i as usize) < m.len()) =>
                    {
                        let Some(Value::Tuple(mut members)) = held.operators.pop() else {
                            unreachable!("matched above");
                        };
                        held.operators.push(members.swap_remove(i as usize));
                        held.result = bl.result;
                        return source;
                    }
                    _ => {}
                }
                bl.operators = vec![crate::data::v_set(w, source), Value::TupleGet(w, i)];
                Value::Block(Box::new(bl))
            }
            // The presence test of the copy below reads a record; any other type of value
            // carries its own absence.
            Value::If(_, absent, copied)
                if matches!(absent.unspan(), Value::Call(d, _)
                    if self.data.def(*d).name() == "OpNullRefSentinel")
                    && matches!(copied.unspan(), Value::Block(bl)
                        if self.view_copy_target(bl).is_some()) =>
            {
                self.rewrite_generic_type_defaults(*copied)
            }
            // @FR-G-Mono — a template returns a local that VIEWS a record through an owned
            // copy (`materialize_return_into`: `w = null; OpDatabase(w); OpCopyRecord(src, w);
            // w`), because `T` compiled as a record there.  The instance copies as its own type
            // does: a collection through its own copy (loft#3195), a tuple, a text or a number
            // by handing up the value read, as its twin does (the tuple return boxes it,
            // `synthetic_tuple_return`).
            Value::Block(mut bl) if self.view_copy_target(&bl).is_some() => {
                let (Some(Value::Var(w)), Some(Value::Call(_, mut args))) =
                    (bl.operators.pop(), bl.operators.pop())
                else {
                    unreachable!("matched above");
                };
                let source = self.rewrite_generic_type_defaults(args.swap_remove(0));
                let owned = self.vars.tp(w).without_deps();
                let rec_tp = match owned.base() {
                    Type::Vector(elm, _) => self.append_elem_tp(elm),
                    _ => 0,
                };
                match self.collection_copy_into(w, source.clone(), &owned, rec_tp) {
                    Some(copy) => {
                        bl.operators = vec![copy, Value::Var(w)];
                        bl.result = owned.depending(w);
                        Value::Block(bl)
                    }
                    None => source,
                }
            }
            Value::Block(bl) if bl.name == Self::TV_TUPLE_BOX && bl.operators.len() == 2 => {
                let mut bl = *bl;
                let mut boxed = self.rewrite_generic_type_defaults(bl.operators.remove(1));
                if let (Some(Value::Var(w)), Type::Reference(open, _)) =
                    (bl.operators.first(), bl.result.base())
                {
                    let record = self.bound_instance(*open);
                    let kt = self.data.def(record).known_type();
                    self.rewrite_tail_tuple_with_work_ref(record, kt, *w, &mut boxed);
                }
                boxed
            }
            Value::Block(bl) if bl.name == Self::TV_ELEM_READ && bl.operators.len() == 1 => {
                let mut bl = *bl;
                let mut slot = bl.operators.remove(0);
                // The template's own `T?` read and the binding's (`wrap_vector_get_val`) are one.
                while let Value::Block(inner) = &mut slot
                    && inner.name == Self::TV_ELEM_READ
                    && inner.operators.len() == 1
                {
                    slot = inner.operators.remove(0);
                }
                let slot = self.rewrite_generic_type_defaults(slot);
                if let Some(syn) = self.tagged_element(&bl.result) {
                    return self.emit_nullable_slot_read(syn, slot, &bl.result);
                }
                if let Type::Enum(e, true, _) = bl.result.base()
                    && !self.data.is_nullable_wrapper(&bl.result)
                {
                    // `(L-Null)` — an enum's record is absent by its own first word.
                    let kt = i32::from(self.data.def(*e).known_type());
                    let mut read = match self.inline_slot_word(&slot) {
                        Some(_) => slot,
                        None => self.cl("OpGetField", &[slot, Value::Int(0), Value::Int(kt)]),
                    };
                    self.read_through_enum_slot(&mut read, &bl.result);
                    return read;
                }
                slot
            }
            Value::Block(bl)
                if bl.name == Self::TV_ELEM_SET && matches!(bl.operators.len(), 2 | 3) =>
            {
                let mut bl = *bl;
                let fresh = bl.operators.len() == 3;
                let value = self.rewrite_generic_type_defaults(bl.operators.remove(1));
                let slot = self.rewrite_generic_type_defaults(bl.operators.remove(0));
                if matches!(bl.result.base(), Type::Function(..)) {
                    return self.fn_element_write(slot, Value::Int(0), &value, &bl.result);
                }
                let ops = self.nullable_element_write(&bl.result, slot, value, fresh);
                v_block(ops, Type::Void, "nullable_elem_set")
            }
            Value::Block(bl)
                if bl.name == Self::TV_TUPLE_ELEM && matches!(bl.operators.len(), 2 | 3) =>
            {
                let mut bl = *bl;
                // The member offset a template's tuple FIELD write sits at (loft#1868).
                let base_pos = match bl.operators.get(2) {
                    Some(Value::Int(p)) => u16::try_from(*p).unwrap_or(0),
                    _ => 0,
                };
                let src = self.rewrite_generic_type_defaults(bl.operators.remove(1));
                let elm = self.rewrite_generic_type_defaults(bl.operators.remove(0));
                let Type::Tuple(elems) = bl.result.base().clone() else {
                    return Value::Null;
                };
                // An element being appended is a new one: no member of its value reads it.
                let appended = matches!(elm.unspan(), Value::Var(v) if self.vars.is_inline_ref(*v));
                let ops = if appended {
                    self.emit_tuple_set_ops(&elm, base_pos, &elems, src)
                } else {
                    self.tuple_place_write(&elm, base_pos, &elems, src)
                };
                v_block(ops, Type::Void, "tuple_elem_set")
            }
            // `@FR-G-Mono` — the deferred `== null` / `!= null`.  `bl.result` came through
            // type substitution, so it is the CONCRETE operand type by now, and
            // `null_test` is the same dispatch the parse site uses.  `None` is the
            // ordinary path (an integer, a text): compare against the typed null, which
            // is what the concrete spelling of this declaration already emits.
            Value::Block(bl)
                if bl.name == Self::TV_NULLTEST_EQ || bl.name == Self::TV_NULLTEST_NE =>
            {
                let negate = bl.name == Self::TV_NULLTEST_NE;
                let mut bl = *bl;
                let operand = self.rewrite_generic_type_defaults(bl.operators.remove(0));
                let tp = bl.result.clone();
                if let Some(mut test) = self.null_test(operand.clone(), &tp, negate) {
                    Self::silence_tag_test(&mut test, &self.data);
                    return test;
                }
                let mut out = operand.clone();
                self.call_op(
                    &mut out,
                    if negate { "!=" } else { "==" },
                    &[operand, Value::Null],
                    &[tp, Type::Null],
                );
                Self::rewrite_direct_null_test(&mut out, &self.data);
                out
            }
            // The deferred `??` null CHECK.  `bl.result` came through type
            // substitution, so it is the CONCRETE subject type by now, and
            // `coalesce_not_null` is the same dispatch the parse site uses — the ONE
            // place that answers *"is a `τ` not null?"* for a coalesce.  A nested
            // generic (`concrete` still a type variable) re-stamps through that same
            // call and stays deferred until an outer instantiation names a real type.
            Value::Block(bl) if bl.name == Self::TV_NULLCHECK => {
                let mut bl = *bl;
                let subject = self.rewrite_generic_type_defaults(bl.operators.remove(0));
                // `T` may be bound to a `τ?`: the test is `τ`'s, as at a concrete `??`.
                let mut tp = bl.result.base();
                while let Type::RefVar(inner) = tp {
                    tp = inner.base();
                }
                let tp = tp.clone();
                self.coalesce_not_null(&subject, &tp)
            }
            // `@FR-G-Mono` — the deferred `null`.  `bl.result` came through type
            // substitution, so it names the CONCRETE type by now, and `null` is the same
            // dispatch the parse site uses — the ONE place that answers "what is `τ`'s
            // null?".  A nested generic (`concrete` still a type variable) re-stamps
            // through that same call and stays deferred until an outer instantiation
            // names a real type.
            // `@FR-L-Null` — a tuple's null is one of two: the absent tuple where it is bound or
            // passed, the record's absence where it is answered.  Which is known once the answers
            // are boxed (`settle_absent_tuples`), as for the other mark.
            Value::Block(mut bl)
                if bl.name == Self::TV_NULL_VALUE && matches!(bl.result.base(), Type::Tuple(_)) =>
            {
                bl.name = Self::TV_NULL_BLOCK;
                Value::Block(bl)
            }
            Value::Block(bl) if bl.name == Self::TV_NULL_VALUE => match self.null_value(&bl.result)
            {
                Value::Null => bl.operators.first().cloned().unwrap_or(Value::Null),
                null => null,
            },
            Value::Block(bl) if bl.name == Self::TV_NULL_BLOCK => {
                let tp = bl.result.clone();
                let mut null = Value::Null;
                // "What is `τ`'s null?" builds a VALUE; it stores nothing, so @FR-N-Store's
                // bare-null ask is not for it.
                if self.convert_admitting(&mut null, &Type::Null, &tp) {
                    null
                } else {
                    // The conversion the template deferred does not exist for this `T`.
                    // Leave the site as parsed rather than dropping the value: the call
                    // is already an error, and the same reasoning loft#1016 uses.
                    Value::Block(bl)
                }
            }
            // @FR-G-Mono — a builtin whose lowering is a function of the ELEMENT type, deferred
            // by the template (`parse_insert`, `parse_reverse`).  `bl.result` came through type
            // substitution, so it is the CONCRETE vector type by now, and the same parse
            // function the concrete spelling uses lowers it — width, row and setter from one
            // home.  A nested generic re-stamps through that call and stays deferred.
            Value::Block(bl) if bl.name == Self::TV_REDUCE => {
                let bl = *bl;
                let list: Vec<Value> = bl
                    .operators
                    .into_iter()
                    .map(|a| self.rewrite_generic_type_defaults(a))
                    .collect();
                let Type::Tuple(types) = bl.result.clone() else {
                    return Value::Null;
                };
                if self.reduce_is_special(u16::MAX, &list, &types) {
                    let mut out = Value::Null;
                    self.parse_reduce(&mut out, &list, &types);
                    out
                } else if let Some(d) = self.builtin_selected(u16::MAX, "reduce", &types) {
                    // The declaration's template: the nested-generic pass aims the call at its
                    // instance.
                    Value::Call(d, list)
                } else {
                    Value::Null
                }
            }
            Value::Block(bl) if bl.name == Self::TV_SORT => {
                let bl = *bl;
                let list: Vec<Value> = bl
                    .operators
                    .into_iter()
                    .map(|a| self.rewrite_generic_type_defaults(a))
                    .collect();
                let types = [bl.result.clone()];
                if self.sort_is_special(u16::MAX, &types) {
                    let mut out = Value::Null;
                    self.parse_sort(&mut out, &list, &types);
                    out
                } else if let Some(d) = self.builtin_selected(u16::MAX, "sort", &types) {
                    // The declaration's template: the monomorph's nested-generic pass aims
                    // the call at its instance, as it does every call to a template.
                    Value::Call(d, list)
                } else {
                    // The template's bound held where the site was stamped; a concrete type
                    // that fails it was refused at the instantiation.
                    Value::Null
                }
            }
            Value::Block(bl)
                if bl.name == Self::TV_INSERT
                    || bl.name == Self::TV_REVERSE
                    || bl.name == Self::TV_RESERVE =>
            {
                let bl = *bl;
                let list: Vec<Value> = bl
                    .operators
                    .into_iter()
                    .map(|a| self.rewrite_generic_type_defaults(a))
                    .collect();
                let mut out = Value::Null;
                if bl.name == Self::TV_INSERT {
                    self.parse_insert(&mut out, &list, std::slice::from_ref(&bl.result), &[]);
                } else if bl.name == Self::TV_REVERSE {
                    self.parse_reverse(&mut out, &list, std::slice::from_ref(&bl.result));
                } else {
                    // The count was checked an integer where the template stamped the site.
                    let count = Type::Integer(crate::data::IntegerSpec::wide());
                    self.parse_reserve(&mut out, &list, &[bl.result.clone(), count]);
                }
                out
            }
            // @PLN165 B3b — a set call at a type variable, decided again with this instance's
            // argument types: the call the instance's concrete twin makes.  Resolved in the
            // source the generic was written in, as its other calls were.  A member returning
            // another type than the body was typed with is refused naming it; a nested
            // generic (a type still a variable) re-stamps through the same call.
            Value::Block(bl) if bl.name == Self::TV_SELECT => self.lower_set_call(&bl),
            Value::Block(bl) if bl.name == Self::TV_FIELD => self.lower_open_field(*bl),
            Value::Block(bl) if bl.name == Self::TV_SLOT_FIELD => self.lower_open_slot_field(*bl),
            Value::Block(bl) if bl.name == Self::TV_FIELD_SET => self.lower_open_field_set(*bl),
            Value::Block(bl) if bl.name == Self::TV_PARAM_SET => {
                self.lower_instance_param_write(*bl)
            }
            Value::Block(bl) if bl.name == Self::TV_OBJECT => self.lower_open_object(&bl),
            // `@FR-L-FnNested` — a nested `fn`'s own name inside its body: this instance of it.
            Value::FnRef(d, w, tp) if d >= 0 && self.is_instance_of_lambda(d as u32) => {
                let bindings = self.instance_bindings.clone();
                let tp = Self::substitute_all(*tp, &bindings);
                Value::FnRef(self.context as i32, w, Box::new(tp))
            }
            // A template lambda, non-capturing: the instance calls its own instance of it.
            Value::FnRef(d, w, _)
                if w == u16::MAX && d >= 0 && self.is_template_lambda(d as u32) =>
            {
                Value::Int(self.instantiate_template_lambda(d as u32) as i32)
            }
            // A template lambda that captures: its record is re-built for the instance, whose
            // captured values may have a width the template's record could not give them.
            Value::Block(bl)
                if bl.name == "fn_ref_with_closure"
                    && matches!(bl.operators.last().map(Value::unspan),
                        Some(Value::FnRef(d, _, _)) if *d >= 0 && self.is_template_lambda(*d as u32)) =>
            {
                let Some(Value::FnRef(d, w, _)) = bl.operators.last().map(Value::unspan).cloned()
                else {
                    return Value::Block(bl);
                };
                let inst = self.instantiate_template_lambda(d as u32);
                // loft#2831 — a local the template noted as holding `d` holds `inst` here.
                self.vars.remap_fn_lambda(d as u32, inst);
                let mut out = Value::Null;
                self.emit_lambda_code_in(&mut out, inst, Some(w));
                out
            }
            // A capture read inside a template lambda, re-lowered against this instance's
            // record by the capture's name.
            Value::Block(bl) if bl.name == Self::TV_CAPTURE => {
                let rec = self.data.def(self.context).closure_record();
                let name = match bl.operators.get(1).map(Value::unspan) {
                    Some(Value::Text(n)) => n.clone(),
                    _ => String::new(),
                };
                let fnr = if rec == u32::MAX {
                    usize::MAX
                } else {
                    self.capture_attr(self.context, rec, &name)
                };
                if fnr == usize::MAX || self.closure_param == u16::MAX {
                    return Value::Block(bl);
                }
                let fresh = self.closure_capture_read(rec, fnr);
                // The stamp holds the read, or what the template lowered AROUND it: a bind that
                // copies the capture (`x = base` in a template lambda) is lowered where the read
                // stood, so the stamp holds `x = null; …; OpAppendVector(x, <read>)`.  Only the
                // read is the template's; the code around it is the bind, re-walked as any other
                // (loft#2947: the whole stamp was replaced by the read, and `x` stayed null).
                let mut bl = *bl;
                let (Some(Value::Var(cp)), Some(lowered)) =
                    (bl.operators.first().cloned(), bl.operators.get_mut(2))
                else {
                    return fresh;
                };
                if Self::is_closure_read(lowered, cp) {
                    return fresh;
                }
                let mut lowered = std::mem::replace(lowered, Value::Null);
                Self::replace_closure_reads(&mut lowered, cp, &fresh);
                self.rewrite_generic_type_defaults(lowered)
            }
            // loft#1016 — the deferred `x?` default.  `bl.result` came through type
            // substitution, so it is the CONCRETE operand type by now, the way each sibling
            // above reads its own.
            Value::Block(bl) if bl.name == Self::TV_DEFAULT_BLOCK => {
                let tp = bl.result.clone();
                match self.monomorph_default(&tp) {
                    Some((v, _)) => v,
                    // No default for this `T` — `has_default` refuses a bare reference,
                    // and the template could not have known.  Leave the site as parsed
                    // rather than dropping the value: the call is already an error.
                    None => Value::Block(bl),
                }
            }
            // `@FR-B-View` — a tuple local whose value this walk turned into an UNBOX (a boxed
            // callback's call, a type variable's tuple read) holds reads of the record the
            // unbox's work-ref keeps, as every holder the parser types does
            // (`unboxed_member_types`: a destructure's stash, an `&` tuple's read).  The
            // template typed it for the value it parsed — a stack tuple that owned its
            // members — and left so, the destructure `(a, b) = f(x)` released the member,
            // the stash released it again, and the work-ref released the record they live
            // in (`@FR-H-FreeTwice`).
            Value::Set(lhs, rhs) => {
                let unbox =
                    |v: &Value| matches!(v.unspan(), Value::Block(b) if b.name == "tuple_unbox");
                let was_unbox = unbox(&rhs);
                let rhs = self.rewrite_generic_type_defaults(*rhs);
                if !was_unbox
                    && unbox(&rhs)
                    && let Type::Tuple(elems) = self.vars.tp(lhs).base().clone()
                {
                    let held = Self::unboxed_member_types(&rhs, &elems);
                    self.vars.set_type(lhs, Type::Tuple(held));
                }
                Value::Set(lhs, Box::new(rhs))
            }
            // loft#1175 — the hidden `&text` work buffers a fn-ref call needs, which the
            // TEMPLATE could not count.  `Data::fnref_text_buffers` reads the count off the
            // fn-type's RETURN, and inside a template that return is the type variable, so
            // every such site was lowered with zero.  Substitution rewrites the type and
            // leaves the count behind — `(G-Mono)`'s recurring class — and the `text`
            // monomorph then enters its callee one buffer short: a corrupt frame the
            // interpreter faults on.  Answered here, where `T` is real and the fn-ref
            // variable's type in the monomorph's own table is already concrete.
            Value::CallRef(v_nr, args) => {
                let mut args: Vec<Value> = args
                    .into_iter()
                    .map(|a| self.rewrite_generic_type_defaults(a))
                    .collect();
                self.push_deferred_fnref_buffers(v_nr, &mut args);
                // `@FR-F-Ret` — a callback whose return the instance boxed answers the
                // `__tuple<…>` record; the template's code reads the stack tuple, so the call
                // is unboxed here as a concrete call through that fn type is.
                if self.boxed_fn_vars.contains(&v_nr)
                    && let Type::Function(_, ret, ..) = self.vars.tp(v_nr).base().clone()
                    && let Type::Reference(d, _) = ret.base()
                    && self.data.def(*d).name().starts_with("__tuple<")
                {
                    let elems: Vec<Type> = self
                        .data
                        .def(*d)
                        .attributes()
                        .iter()
                        .map(|a| self.source_spelling(&a.typedef))
                        .collect();
                    // The record the call answers is held by a work-ref the unbox mints; it is
                    // declared at the instance's top level, as the function parse declares its
                    // own, so it outlives the member reads that borrow from it.
                    let before = self.vars.count();
                    let read = self.unbox_tuple_from_dbref(Value::CallRef(v_nr, args), &elems);
                    self.set_call_refs.extend(before..self.vars.count());
                    return read;
                }
                Value::CallRef(v_nr, args)
            }
            // `@FR-G-Mono` — a template lambda CALLED where it is made: the generator a cursor
            // over a keyed collection walks (`keyed_cursor_cast`).  The instance calls its own
            // instance of it, as it does one it only names.
            Value::Call(d, args) if self.is_template_lambda(d) => {
                let args = args
                    .into_iter()
                    .map(|a| self.rewrite_generic_type_defaults(a))
                    .collect();
                Value::Call(self.instantiate_template_lambda(d), args)
            }
            // Everything else just carries children.  Recursion goes through the
            // `Value::for_each_child_mut` keystone rather than being re-enumerated here:
            // this walk must be TOTAL, because a marker it does not reach ships to the
            // monomorph as the placeholder, and the arms it used to list covered ten of
            // the seventeen child-bearing variants.  A `Tuple` was among the missing
            // seven, so `t = (a?, 1)` answered the placeholder's bytes as data — silently
            // at `T = integer`, as a SIGSEGV in `OpFreeText` at `T = text`, and as code
            // that would not compile on `--native`.
            //
            // Mutating in place also keeps every non-child field (a block's `scope`,
            // `var_size`, `result`) by construction, where rebuilding the node restated
            // them and a forgotten one would be silent.
            mut other => {
                other.for_each_child_mut(&mut |child| {
                    let taken = std::mem::replace(child, Value::Null);
                    *child = self.rewrite_generic_type_defaults(taken);
                });
                other
            }
        }
    }

    /// A field read of the closure record `cp` holds (`OpGet…(__closure, pos)`).
    fn is_closure_read(v: &Value, cp: u16) -> bool {
        matches!(v.unspan(), Value::Call(_, args) if matches!(args.first().map(Value::unspan), Some(Value::Var(c)) if *c == cp))
    }

    /// Every read of the closure record `cp` in `v`, outside a nested capture stamp (which the
    /// walk re-lowers on its own), replaced by the instance's `fresh` read.
    fn replace_closure_reads(v: &mut Value, cp: u16, fresh: &Value) {
        if let Value::Block(bl) = v
            && bl.name == Self::TV_CAPTURE
        {
            return;
        }
        if Self::is_closure_read(v, cp) {
            *v = fresh.clone();
            return;
        }
        v.for_each_child_mut(&mut |c| Self::replace_closure_reads(c, cp, fresh));
    }

    /// Does the work-ref `r` take a null-init in its function's preamble?  The one answer for
    /// the function parse and for a monomorph whose deferred sites minted a buffer after it.
    ///
    /// @FR-O-Proxy asks alloc — this decides which work-refs get a null-init in the preamble,
    /// which is the opposite direction from a free: it puts a slot in a known-absent state, and
    /// releases nothing.
    pub(crate) fn work_ref_takes_preamble(&self, r: u16) -> bool {
        !self.vars.is_argument(r)
            && !self.vars.is_inline_ref(r)
            // Also null-init caller-side hidden-buffer work-refs even when
            // their typedef carries a non-empty dep list (e.g. Reference(td, [arg_idx]) for
            // if-tail / recursion / explicit-return-in-if shapes).  Without it, the slot
            // allocator skips them ("no first_def") and codegen panics at codegen.rs:2529.
            // Empty-dep refs still take this path (the original arm); caller_hidden_buf is
            // the additional gate.  #319: `__ncc_N` heap-DbRef temps likewise — their only
            // Set is inside the ncc block, so they need the preamble init regardless of their
            // dep list.
            && (self.vars.tp(r).depend().is_empty()
                || self.vars.is_caller_hidden_buf(r)
                || self.vars.label(r).starts_with("__ncc_"))
    }

    /// The [`Parser::TV_SELECT`] arm of [`Parser::rewrite_generic_type_defaults`].
    /// Lower a [`Parser::TV_FIELD`] read for the monomorph being filled: `get_field` on the
    /// instance the open one names here, exactly as the twin's `b.v` reads.  Still open (a
    /// nested template) re-stamps the site against that instance.
    pub(super) fn lower_open_field(&mut self, bl: crate::data::Block) -> Value {
        let mut ops = bl.operators.into_iter();
        let (Some(Value::Int(open)), Some(Value::Int(f_nr)), Some(receiver)) =
            (ops.next(), ops.next(), ops.next())
        else {
            return Value::Null;
        };
        let receiver = self.rewrite_generic_type_defaults(receiver);
        let d = self.bound_instance(open as u32);
        let mut read = self.get_field(d, f_nr as usize, receiver);
        // `@FR-L-Null-Which` — the template typed this read as its declared `τ?`, the POINTER
        // a value position holds; an instance field stored as a tagged `__nullable<τ>` slot
        // (`@C182`'s linked child among them) is read through its tag, as the twin's `b.next`
        // is where it is bound or projected.
        let mut tp = self.data.attr_type(d, f_nr as usize);
        if self.tagged_pointer_type(&tp).is_some() {
            self.read_through_tag(&mut read, &mut tp);
        }
        read
    }

    /// Lower a [`Parser::TV_SLOT_FIELD`]: the ADDRESS of the instance's out-of-line child
    /// field, `OpGetField(receiver, pos, kt)` — what the twin's re-point tags
    /// (`Parser::repoint_slot_param`), not the record the field holds.
    pub(super) fn lower_open_slot_field(&mut self, mut bl: crate::data::Block) -> Value {
        let Some(Value::Block(field)) = bl.operators.pop() else {
            return Value::Null;
        };
        let mut ops = field.operators.into_iter();
        let (Some(Value::Int(open)), Some(Value::Int(f_nr)), Some(receiver)) =
            (ops.next(), ops.next(), ops.next())
        else {
            return Value::Null;
        };
        let receiver = self.rewrite_generic_type_defaults(receiver);
        let d = self.bound_instance(open as u32);
        let read = self.get_field(d, f_nr as usize, receiver);
        match read {
            Value::Call(c, mut args)
                if self.data.def(c).name() == "OpRefFromChildRec" && !args.is_empty() =>
            {
                args.swap_remove(0)
            }
            other => other,
        }
    }

    /// Lower a [`Parser::TV_FIELD_SET`] write: the instance's field read, turned into its
    /// store by `towards_set` as the twin's `b.v = x` is.
    pub(super) fn lower_open_field_set(&mut self, bl: crate::data::Block) -> Value {
        let mut ops = bl.operators.into_iter();
        let (
            Some(Value::Int(open)),
            Some(Value::Int(f_nr)),
            Some(Value::Text(op)),
            Some(receiver),
            Some(Value::Block(val)),
        ) = (ops.next(), ops.next(), ops.next(), ops.next(), ops.next())
        else {
            return Value::Null;
        };
        let receiver = self.rewrite_generic_type_defaults(receiver);
        let val = *val;
        let src_tp = val.result.clone();
        let value = self
            .rewrite_generic_type_defaults(val.operators.into_iter().next().unwrap_or(Value::Null));
        let d = self.bound_instance(open as u32);
        let f_nr = f_nr as usize;
        let to = self.get_field(d, f_nr, receiver);
        let f_type = self.data.attr_type(d, f_nr);
        let parent_tp = Type::Reference(d, crate::data::Deps::none());
        let lhs = crate::parser::collections::AssignPlace {
            parent_tp: &parent_tp,
            fn_attr: None,
            rhs_link: false,
        };
        // `(E-Asgn)` — a whole write of a vector field empties it and refills it from the value,
        // which the template built apart.
        if op == "=" && matches!(f_type.base(), Type::Vector(_, _)) {
            let mut code = value.clone();
            if self.assign_vector_field(&mut code, &to, &f_type, &src_tp, &parent_tp, 0) {
                return code;
            }
        }
        // `@FR-E-Asgn` — a whole tuple is stored member by member at the field's place, as the
        // twin's write is.
        if op == "="
            && let Type::Tuple(elems) = f_type.base()
            && let Value::Tuple(reads) = to.unspan()
            && let Some((host, first)) = reads
                .first()
                .and_then(crate::parser::expressions::leaf_tuple_lhs)
        {
            let elems = elems.clone();
            let at = (first as u16).saturating_sub(self.first_leaf_offset(&elems));
            let mut value = value;
            self.convert(&mut value, &src_tp, &f_type);
            let ops = self.tuple_place_write(&host, at, &elems, value);
            return v_block(ops, Type::Void, "tuple_field_set_via_assign");
        }
        // `+=` (deferred as `+`) on a keyed field files the records the template built apart into the field, as
        // the twin's literal files each into it: through `record_finish`, by the field's number
        // (`OpFillKeyed`).  The template's buffer is released by its scope.  `FILL_KEYED_SOURCE`
        // says the records are walked as a keyed collection: only when the value IS one — a
        // vector value (`q.m += src()`) is walked as the vector it is (`(Col-Insert)`).
        if matches!(op.as_str(), "+" | "+=")
            && let Some(kt) = self.keyed_type_id(&f_type)
            && !self.group_holders(&to, Some(&parent_tp)).is_empty()
        {
            let flag = if crate::parser::vectors::is_keyed(&src_tp) {
                crate::database::FILL_KEYED_SOURCE
            } else {
                0
            };
            let tp_val = i32::from(kt) & 0x7FFF;
            return self.fill_keyed_op(&to, &parent_tp, kt, tp_val, &value, flag);
        }
        // `@FR-H-TextReplace` — a text field's write releases the text it replaces, as the twin's
        // does (`assign_text`); `scopes::text_replace` takes back the one that cannot be proven.
        if op == "="
            && matches!(f_type.base(), Type::Text(_))
            && let Value::Call(get, place) = to.unspan()
            && self.data.def(*get).name() == "OpGetText"
        {
            let mut args = place.clone();
            args.push(value);
            return self.cl("OpSetTextReplace", &args);
        }
        self.towards_set(&to, &value, &f_type, &src_tp, &op, &lhs)
    }

    /// Lower a [`Parser::TV_PARAM_SET`] write: an instance whose `&T` parameter names a
    /// record writes the value INTO the record the link names, as a concrete `&R` parameter's
    /// whole write does (@C185); any other instance keeps the template's own lowering.
    pub(super) fn lower_instance_param_write(&mut self, bl: crate::data::Block) -> Value {
        // The parameter is carried as its NUMBER: an instance's own rewrites reach a `Var` of a
        // tuple parameter first (its read unboxes), and a lost match dropped the write.
        let mut ops = bl.operators.into_iter();
        let (Some(Value::Int(v)), Some(lowered), Some(Value::Block(val))) =
            (ops.next(), ops.next(), ops.next())
        else {
            return Value::Null;
        };
        let Ok(v) = u16::try_from(v) else {
            return Value::Null;
        };
        let chosen = val
            .operators
            .first()
            .is_some_and(|x| self.link_writes_into(v, x, &val.result));
        if !self.param_writes_into(v, &val.result) && !chosen {
            return self.rewrite_generic_type_defaults(lowered);
        }
        let src = val.result.clone();
        let Type::RefVar(inner) = self.vars.tp(v).base().clone() else {
            return self.rewrite_generic_type_defaults(lowered);
        };
        // A TUPLE instance's value is a stack tuple, written back through the template's own
        // tuple lowering (`(T-Ref)`), not copied as a record.
        if matches!(inner.base(), Type::Reference(d, _) if self.data.def(*d).name().starts_with("__tuple<"))
        {
            return self.rewrite_generic_type_defaults(lowered);
        }
        let value = self
            .rewrite_generic_type_defaults(val.operators.into_iter().next().unwrap_or(Value::Null));
        self.write_into_link(&Value::Var(v), v, &value, &inner, &src)
    }

    /// Lower a [`Parser::TV_OBJECT`] literal: a fresh record of the instance the open one
    /// names here, its declared defaults, then each given field written through
    /// `handle_field` — the field write a literal of the twin makes.
    #[expect(
        clippy::too_many_lines,
        reason = "one literal, lowered in the order its record is built: the instance, its defaults, each field"
    )]
    pub(super) fn lower_open_object(&mut self, bl: &crate::data::Block) -> Value {
        let Some(Value::Int(open)) = bl.operators.first().map(Value::unspan) else {
            return Value::Null;
        };
        let d = self.bound_instance(*open as u32);
        let (file, line) = match (
            bl.operators.get(1).map(Value::unspan),
            bl.operators.get(2).map(Value::unspan),
        ) {
            (Some(Value::Text(f)), Some(Value::Int(l))) => (f.clone(), *l),
            _ => (
                match self.site_file(self.lexer.pos().file.as_str()) {
                    Value::Text(t) => t,
                    _ => String::new(),
                },
                self.lexer.pos().line as i32,
            ),
        };
        let mut given: Vec<(String, Value, Type)> = Vec::new();
        let mut base: Option<(Value, Type)> = None;
        for op in &bl.operators[3..] {
            if let Value::Block(f) = op.unspan()
                && f.name == Self::TV_OBJECT_FIELD
                && let [name, value] = &f.operators[..]
                && let Value::Text(name) = name.unspan()
            {
                let value = self.rewrite_generic_type_defaults(value.clone());
                given.push((name.clone(), value, f.result.clone()));
            } else if let Value::Block(f) = op.unspan()
                && f.name == Self::TV_OBJECT_BASE
                && let [value] = &f.operators[..]
            {
                let value = self.rewrite_generic_type_defaults(value.clone());
                base = Some((value, f.result.clone()));
            }
        }
        let tp = self.literal_type(d);
        if self.data.is_open_instance(d) {
            // A template instantiated at another's variable: still open, still deferred.
            let mut out = vec![Value::Int(d as i32), Value::Text(file), Value::Int(line)];
            for (name, value, t) in given {
                out.push(v_block(
                    vec![Value::Text(name), value],
                    t,
                    Self::TV_OBJECT_FIELD,
                ));
            }
            if let Some((value, t)) = base {
                out.push(v_block(vec![value], t, Self::TV_OBJECT_BASE));
            }
            return v_block(out, tp, Self::TV_OBJECT);
        }
        if let Some((value, _)) = base {
            return self.lower_open_update(d, &value, given);
        }
        self.data.set_referenced(d, self.context, Value::Null);
        // Minted on pass 2 only (a monomorph is filled there), so from the pass-2 sequence,
        // as `parse_object`'s pass-2 arm draws (loft#848, loft#1078).
        let w = if crate::keys::p2_object_workref_enabled() {
            self.vars.work_refs_p2(&tp, &mut self.lexer)
        } else {
            self.vars.work_refs(&tp, &mut self.lexer)
        };
        self.set_call_refs.push(w);
        let known = i32::from(self.data.def(d).known_type());
        let mut list = vec![
            v_set(w, Value::Null),
            self.cl("OpDatabase", &[Value::Var(w), Value::Int(known)]),
        ];
        let mut code = Value::Var(w);
        let found: std::collections::HashSet<String> =
            given.iter().map(|(n, _, _)| n.clone()).collect();
        // `@FR-Col-Group` — a linked group is written here as `parse_object` writes it: its
        // headers first, what is given, the defaults, and then what the other members are owed.
        let primed = self.linked_group_offsets(d);
        let mut offsets: Vec<u16> = primed.iter().copied().collect();
        offsets.sort_unstable();
        for off in offsets {
            let zero = [code.clone(), Value::Int(i32::from(off)), Value::Int(0)];
            list.push(self.cl("OpSetInt4", &zero));
        }
        let mut fills = Vec::new();
        let mut before = std::collections::HashSet::new();
        for (name, mut value, value_tp) in given {
            if self.data.attr(d, &name) == usize::MAX {
                continue;
            }
            let shared = self.group_given(d, &name, &before);
            before.insert(name.clone());
            if let Some(bulk) = self.handle_field(
                d,
                &mut code,
                &mut list,
                &name,
                &mut value,
                &value_tp,
                (None, shared),
            ) {
                fills.push(bulk);
            }
        }
        self.object_init(&mut list, d, 0, &code, &found, &primed);
        let filled = before
            .into_iter()
            .filter(|f| {
                let tp = self.data.attr_type(d, self.data.attr(d, f));
                crate::parser::vectors::is_collection(tp.base())
            })
            .collect();
        self.group_fills_owed(&mut list, &code, d, &fills, &filled);
        // The field checks a literal of the twin runs once it is built (`parse_object`).
        let assert_dnr = self.data.def_nr("n_assert");
        for a_nr in 0..self.data.def(d).attributes().len() {
            let check = self.field_check(d, a_nr);
            if check == Value::Null {
                continue;
            }
            let bound = Self::replace_record_ref(check, &code);
            let msg = match self.field_check_message(d, a_nr) {
                Value::Text(s) => Value::Text(s),
                _ => Value::Text(format!(
                    "field constraint failed on {}.{}",
                    self.data.def(d).name(),
                    self.data.attr_name(d, a_nr)
                )),
            };
            list.push(Value::Call(
                assert_dnr,
                vec![bound, msg, Value::Text(file.clone()), Value::Int(line)],
            ));
        }
        list.push(Value::Var(w));
        // The type `parse_object` gives a fresh record: it names the work-ref it is built in,
        // which the return delivery re-points at the caller's buffer.
        v_block(
            list,
            Type::Reference(d, crate::data::Deps::frame1(w)),
            "Object",
        )
    }

    /// Lower a [`Parser::TV_OBJECT`] UPDATE of the instance `d` (`@FR-B-Copy`, @PLN236 P4-G2):
    /// the update of a concrete type built as a temporary — a fresh record, the base copied
    /// into it, each named field then assigned over the copy as `r.f = e` is
    /// (`towards_set`, the write [`Parser::lower_open_field_set`] makes).  The base is read
    /// first and once; a field value never sees the copy, which no name reaches.
    fn lower_open_update(
        &mut self,
        d: u32,
        base: &Value,
        given: Vec<(String, Value, Type)>,
    ) -> Value {
        self.data.set_referenced(d, self.context, Value::Null);
        let rec = Type::Reference(d, crate::data::Deps::none());
        let w = if crate::keys::p2_object_workref_enabled() {
            self.vars.work_refs_p2(&rec, &mut self.lexer)
        } else {
            self.vars.work_refs(&rec, &mut self.lexer)
        };
        self.set_call_refs.push(w);
        let known = self.data.def(d).known_type();
        let mut list = vec![
            v_set(w, Value::Null),
            self.cl("OpDatabase", &[Value::Var(w), Value::Int(i32::from(known))]),
        ];
        list.push(self.copy_ref(&Value::Var(w), base, &rec));
        crate::copy_manifest::record(
            &self.data,
            self.context,
            w,
            known,
            crate::copy_manifest::Origin::ParserMaterialise,
        );
        let parent_tp = rec.clone();
        for (name, value, value_tp) in given {
            let f_nr = self.data.attr(d, &name);
            if f_nr == usize::MAX {
                continue;
            }
            let to = self.get_field(d, f_nr, Value::Var(w));
            let f_type = self.data.attr_type(d, f_nr);
            // A vector field REPLACES what the copy holds, as `r.f = [e]` does.  `towards_set`
            // leaves that write to the assignment it serves (`parse_assign_op`), which this
            // lowering is not: the value arrives built in a store of its own, so it is copied
            // in by the replace a tuple member's write makes (loft#1689) — nothing when it is
            // the field's own vector, the clear alone for `[]`, which reaches here as `null`.
            if let Type::Vector(content, _) = f_type.base() {
                let empty = match value.unspan() {
                    Value::Null => true,
                    Value::Insert(ops) => ops.iter().all(|o| matches!(o.unspan(), Value::Null)),
                    _ => false,
                };
                if empty {
                    list.push(self.cl("OpClearVector", &[to]));
                } else {
                    let vec_tp = self.vector_of(content);
                    let elem_db_tp = self.database.content(vec_tp);
                    list.push(self.cl(
                        "OpReplaceVector",
                        &[to, value, Value::Int(i32::from(elem_db_tp))],
                    ));
                }
                continue;
            }
            let lhs = crate::parser::collections::AssignPlace {
                parent_tp: &parent_tp,
                fn_attr: None,
                rhs_link: false,
            };
            list.push(self.towards_set(&to, &value, &f_type, &value_tp, "=", &lhs));
        }
        list.push(Value::Var(w));
        v_block(
            list,
            Type::Reference(d, crate::data::Deps::frame1(w)),
            "Object",
        )
    }

    /// The file [`Parser::file_member`] held as definition `d`.
    fn file_of_member(&self, d: i32) -> Option<u16> {
        u32::try_from(d)
            .ok()
            .filter(|&d| d < self.data.definitions())
            .map(|d| self.data.def(d).source)
    }

    pub(super) fn lower_set_call(&mut self, bl: &crate::data::Block) -> Value {
        let expected = bl.result.clone();
        let mut source = u16::MAX;
        let mut home = self.data.source;
        let mut name = String::new();
        let mut list: Vec<Value> = Vec::new();
        let mut types: Vec<Type> = Vec::new();
        let mut named: Vec<(String, Value, Type)> = Vec::new();
        for (i, op) in bl.operators.iter().enumerate() {
            match (i, op.unspan().clone()) {
                (0, Value::Int(d)) => source = self.file_of_member(d).unwrap_or(u16::MAX),
                (1, Value::Int(d)) => home = self.file_of_member(d).unwrap_or(home),
                (2, Value::Text(n)) => name = n,
                (_, Value::Block(a)) if a.name == Self::TV_SELECT_ARG => {
                    let a = *a;
                    let v = a.operators.into_iter().next().unwrap_or(Value::Null);
                    list.push(self.rewrite_generic_type_defaults(v));
                    types.push(a.result);
                }
                (_, Value::Block(a)) if a.name == Self::TV_SELECT_NAMED => {
                    let a = *a;
                    let mut ops = a.operators.into_iter();
                    let param = match ops.next() {
                        Some(Value::Text(p)) => p,
                        _ => String::new(),
                    };
                    let v = ops.next().unwrap_or(Value::Null);
                    let v = self.rewrite_generic_type_defaults(v);
                    named.push((param, v, a.result));
                }
                _ => {}
            }
        }
        let pos = *self.lexer.pos();
        let arg_pos = vec![pos; list.len()];
        let saved = self.data.source;
        self.data.source = home;
        let before_refs: std::collections::HashSet<u16> =
            self.vars.work_references().into_iter().collect();
        let mut out = Value::Null;
        let got = self.call(
            &mut out, source, &name, &list, &types, &named, &arg_pos, &pos,
        );
        for r in self.vars.work_references() {
            if !before_refs.contains(&r) {
                self.set_call_refs.push(r);
            }
        }
        self.data.source = saved;
        let differs = !got.is_unknown()
            && !expected.is_unknown()
            && !self.data.mentions_type_var(&got)
            && self.data.key_identity(&got) != self.data.key_identity(&expected);
        if differs {
            let shown: Vec<String> = types.iter().map(|t| t.source_name(&self.data)).collect();
            let routed = self.data.routed_types(&types);
            self.data.source = home;
            let reached = match self.select_overload(source, &name, &routed) {
                crate::parser::dispatch::Selection::One(d) => {
                    self.data.overload_signature(&name, d)
                }
                _ => format!("{name}({})", shown.join(", ")),
            };
            self.data.source = saved;
            diagnostic!(
                self.lexer,
                Level::Error,
                "inside `{}`, the call `{name}` reaches {reached} at ({}), which returns {} — the generic body was typed with {}; give {reached} that return type, or make the call outside the generic",
                self.data.def(self.context).display_name(),
                shown.join(", "),
                got.source_name(&self.data),
                expected.source_name(&self.data)
            );
        }
        out
    }

    /// `construct_default(concrete)` as a VALUE, for a monomorph's deferred `x?`.
    ///
    /// [`build_default`](Parser::build_default) answers every type except the
    /// collections, which it leaves to the caller because a collection default is a real
    /// empty collection whose construction has to be parsed in the position it lands in
    /// (a standalone `[]` leaks).  Here that position IS this parse, so the same
    /// sub-parse route serves both.
    ///
    /// `build_default` takes the already-peeled non-null base, and `concrete` is `T` as the
    /// monomorph bound it — nullable when the call site's `T` was (`sum(v: vector<integer?>)`
    /// binds `T = integer?`).  `x?` at `x: T?` discharges to the default of that base
    /// (`@FR-N-Default` over `T? = integer?` by `@FR-N-Idem`): `0`, not a record built for
    /// `integer?`.
    pub(super) fn monomorph_default(&mut self, concrete: &Type) -> Option<(Value, Type)> {
        let (base, _) = concrete.peel_optional();
        let base = base.clone();
        if crate::parser::vectors::is_collection(&base) {
            return Some(self.subparse_default("[]", &base));
        }
        self.build_default(&base)
    }

    /// `@FR-B-RefType-Return` × `@FR-G-Mono` — once every bound-method stub and nested generic
    /// call in monomorph `d_nr` names its concrete definition, wrap value-position calls whose
    /// callee now returns `Type::RefVar(inner)` (`-> &scalar` / `-> &text`) in
    /// [`Self::wrap_vector_get_val`] so value reads unpack the 12-byte `DbRef` slot, while
    /// leaving genuine place slots (`OpGet*` / `OpSet*` target, `OpCopyRecord` operands, `&`
    /// parameters, first local `&` link init, and `returned_ref` exits) as the `DbRef` place.
    ///
    /// Every `Value` variant not named in [`Self::lower_place_calls_in`] (`Loop`, `Iter`,
    /// `Tuple`, `TuplePut`, scalar literals) evaluates its children as values, so its fallback
    /// recurses with `in_place_slot = false` — none of those shapes can hold an addressable
    /// `&` place slot directly.
    pub(super) fn lower_monomorph_place_calls(&mut self, d_nr: u32) {
        let mut code = std::mem::replace(&mut self.data.bodies[d_nr as usize].code, Value::Null);
        let mono_vars = self.data.body(d_nr).variables.clone();
        let ret_ref = self.data.def(d_nr).returned_ref;
        let saved_ctx = std::mem::replace(&mut self.context, d_nr);
        let mut seen_refvar_init = std::collections::HashSet::new();
        self.lower_place_calls_in(&mut code, &mono_vars, ret_ref, &mut seen_refvar_init);
        self.context = saved_ctx;
        self.data.bodies[d_nr as usize].code = code;
    }

    #[expect(
        clippy::too_many_lines,
        reason = "single recursive walk classifying place-slot vs value-slot positions across Value forms"
    )]
    fn lower_place_calls_in(
        &mut self,
        node: &mut Value,
        mono_vars: &Function,
        in_place_slot: bool,
        seen_refvar_init: &mut std::collections::HashSet<u16>,
    ) {
        match node {
            Value::Span(boxed) => {
                self.lower_place_calls_in(&mut boxed.1, mono_vars, in_place_slot, seen_refvar_init);
                return;
            }
            Value::Block(bl) => {
                let tail_idx = bl
                    .operators
                    .iter()
                    .rposition(|o| !matches!(o.unspan(), Value::Line(_)));
                for (i, op) in bl.operators.iter_mut().enumerate() {
                    let child_place = Some(i) == tail_idx && in_place_slot;
                    self.lower_place_calls_in(op, mono_vars, child_place, seen_refvar_init);
                }
                if !in_place_slot && matches!(bl.result.base(), Type::RefVar(_)) {
                    bl.result = bl.result.peel_link().clone();
                }
                return;
            }
            Value::Insert(ops) => {
                let tail_idx = ops
                    .iter()
                    .rposition(|o| !matches!(o.unspan(), Value::Line(_)));
                for (i, op) in ops.iter_mut().enumerate() {
                    let child_place = Some(i) == tail_idx && in_place_slot;
                    self.lower_place_calls_in(op, mono_vars, child_place, seen_refvar_init);
                }
                return;
            }
            Value::If(cond, t_br, f_br) => {
                self.lower_place_calls_in(cond, mono_vars, false, seen_refvar_init);
                self.lower_place_calls_in(t_br, mono_vars, in_place_slot, seen_refvar_init);
                self.lower_place_calls_in(f_br, mono_vars, in_place_slot, seen_refvar_init);
                return;
            }
            Value::Return(inner) => {
                let fn_ret_ref = self.context != u32::MAX
                    && (self.context as usize) < self.data.definitions.len()
                    && self.data.def(self.context).returned_ref;
                let ret_place = in_place_slot || fn_ret_ref;
                self.lower_place_calls_in(inner, mono_vars, ret_place, seen_refvar_init);
                return;
            }
            Value::Set(v, rhs) => {
                let init_link = *v < mono_vars.count()
                    && !mono_vars.is_argument(*v)
                    && matches!(mono_vars.tp(*v).base(), Type::RefVar(_))
                    && seen_refvar_init.insert(*v);
                self.lower_place_calls_in(rhs, mono_vars, init_link, seen_refvar_init);
                return;
            }
            Value::Call(callee, args) => {
                let callee_nr = *callee;
                let valid =
                    callee_nr != u32::MAX && (callee_nr as usize) < self.data.definitions.len();
                let callee_name = if valid {
                    self.data.def(callee_nr).name().to_string()
                } else {
                    String::new()
                };
                let is_op = callee_name.starts_with("Op");
                for (i, arg) in args.iter_mut().enumerate() {
                    let arg_place = if !valid {
                        false
                    } else if is_op {
                        match callee_name.as_str() {
                            "OpCopyRecord" => i == 0 || i == 1,
                            "OpGetInt" | "OpGetLong" | "OpGetFloat" | "OpGetSingle"
                            | "OpGetText" | "OpGetBoolean" | "OpGetCharacter" | "OpGetEnum"
                            | "OpGetField" | "OpGetStackRef" | "OpSetInt" | "OpSetLong"
                            | "OpSetFloat" | "OpSetSingle" | "OpSetText" | "OpSetBoolean"
                            | "OpSetCharacter" | "OpSetEnum" => i == 0,
                            other
                                if crate::narrow::NarrowIntKind::is_get_op(other)
                                    || crate::narrow::NarrowIntKind::is_set_op(other) =>
                            {
                                i == 0
                            }
                            _ => self
                                .data
                                .def(callee_nr)
                                .attributes
                                .get(i)
                                .is_some_and(|a| matches!(a.typedef.base(), Type::RefVar(_))),
                        }
                    } else {
                        let attr_tp = self
                            .data
                            .def(callee_nr)
                            .attributes
                            .get(i)
                            .map(|a| a.typedef.clone());
                        let is_ref = attr_tp
                            .as_ref()
                            .is_some_and(|tp| matches!(tp.base(), Type::RefVar(_)));
                        if is_ref
                            && attr_tp.as_ref().is_some_and(|tp| {
                                matches!(tp.base(), Type::RefVar(inner) if matches!(inner.base(), Type::Text(_)))
                            })
                            && self.data.is_store_text_arg(arg)
                        {
                            self.store_text_args = true;
                        }
                        is_ref
                    };
                    self.lower_place_calls_in(arg, mono_vars, arg_place, seen_refvar_init);
                }
                if !in_place_slot
                    && valid
                    && !is_op
                    && self.data.def(callee_nr).returned_ref
                    && let Type::RefVar(inner) = self.data.def(callee_nr).returned().base().clone()
                {
                    let call_val = std::mem::replace(node, Value::Null);
                    *node = Self::wrap_vector_get_val(call_val, &inner, &self.data);
                }
                return;
            }
            Value::CallRef(fv, args) => {
                let fn_tp = if *fv < mono_vars.count() {
                    Some(mono_vars.tp(*fv).base().clone())
                } else {
                    None
                };
                for (i, arg) in args.iter_mut().enumerate() {
                    let param_tp = match &fn_tp {
                        Some(Type::Function(params, ..)) => params.get(i).cloned(),
                        _ => None,
                    };
                    let arg_place = param_tp
                        .as_ref()
                        .is_some_and(|tp| matches!(tp.base(), Type::RefVar(_)));
                    if arg_place
                        && param_tp.as_ref().is_some_and(|tp| {
                            matches!(tp.base(), Type::RefVar(inner) if matches!(inner.base(), Type::Text(_)))
                        })
                        && self.data.is_store_text_arg(arg)
                    {
                        self.store_text_args = true;
                    }
                    self.lower_place_calls_in(arg, mono_vars, arg_place, seen_refvar_init);
                }
                if !in_place_slot
                    && let Some(Type::Function(_, ret, _, _)) = fn_tp
                    && let Type::RefVar(inner) = ret.base()
                {
                    let call_val = std::mem::replace(node, Value::Null);
                    *node = Self::wrap_vector_get_val(call_val, inner, &self.data);
                }
                return;
            }
            _ => {}
        }
        node.for_each_child_mut(&mut |child| {
            self.lower_place_calls_in(child, mono_vars, false, seen_refvar_init);
        });
    }
}
