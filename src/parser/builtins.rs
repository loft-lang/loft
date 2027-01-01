// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent)

use super::{Context, DefType, Level, Parser, Type, Value, diagnostic_format, var_size};

impl Parser {
    pub(crate) fn skip_to_parallel_body(&mut self) {
        let mut depth = 1i32;
        loop {
            if self.lexer.peek_token("(") {
                depth += 1;
            } else if self.lexer.peek_token(")") {
                depth -= 1;
                if depth == 0 {
                    self.lexer.has_token(")");
                    break;
                }
            } else if self.lexer.peek_token("") {
                break;
            }
            let before = self.lexer.peek().position;
            let mut dummy = Value::Null;
            self.expression(&mut dummy);
            // Recovery must always make forward progress.  Consume an argument
            // separator (as consume_call_args does), and bail out if neither the
            // expression nor the comma advanced the lexer — otherwise a token
            // expression() cannot start (e.g. a leading `,`) spins this loop
            // forever instead of recovering to the body.
            let consumed_comma = self.lexer.has_token(",");
            if !consumed_comma && self.lexer.peek().position == before {
                break;
            }
        }
        let mut dummy = Value::Null;
        self.parse_block("parallel for", &mut dummy, &Type::Void);
    }

    /// Consume a parenthesised argument list, discarding all tokens.
    pub(crate) fn consume_call_args(&mut self) {
        let mut depth = 1i32;
        loop {
            if self.lexer.peek_token("(") {
                depth += 1;
            } else if self.lexer.peek_token(")") {
                depth -= 1;
                if depth == 0 {
                    self.lexer.has_token(")");
                    break;
                }
            } else if self.lexer.peek_token("") {
                break;
            }
            let mut dummy = Value::Null;
            self.expression(&mut dummy);
            self.lexer.has_token(",");
        }
    }

    /// Parallel Form 2: `a.method()` — method call on the element.
    pub(crate) fn parse_parallel_worker_method(
        &mut self,
        elem_var: &str,
        elem_tp: &Type,
    ) -> (u32, Type) {
        if !self.lexer.has_token(".") {
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Expect '.' after '{elem_var}' in parallel clause (use a.method() or func(a))"
                );
            }
            return (u32::MAX, Type::Unknown(0));
        }
        let Some(method_name) = self.lexer.has_identifier() else {
            if !self.first_pass {
                diagnostic!(self.lexer, Level::Error, "Expect method name after '.'");
            }
            return (u32::MAX, Type::Unknown(0));
        };
        self.lexer.token("(");
        self.lexer.token(")");

        // Resolve the method on the element type.  @PLN25 E2 — a
        // `__nullable<S>` element resolves the method on the DENSE `S`
        // (`t_<len>S_<method>`), not the synthetic enum: the worker takes a
        // dense `S`, and (second pass) a `__par_nullable_w` wrapper adapts the
        // disc-prefixed element to it.  Resolving the dense name in BOTH passes
        // keeps `fn_d_nr != MAX` in pass 1 so `build_parallel_for_ir` emits a
        // `Value::Parallel` (not `Null`) — the block parser's `;`-exemption
        // keys on that, so an unresolved nullable worker otherwise tripped a
        // spurious "Expect token ;" on the statement after the loop.
        let (type_name, nullable_ctx) = match elem_tp.base() {
            Type::Enum(d, _, _) if self.data.def(*d).name().starts_with("__nullable<") => {
                let nm = self.data.def(*d).name().to_string();
                let sname = nm["__nullable<".len()..nm.len() - 1].to_string();
                let struct_d = self.data.def_nr(&sname);
                (sname, Some((*d, struct_d)))
            }
            Type::Reference(d, _) | Type::Enum(d, _, _) => {
                (self.data.def(*d).name().to_string(), None)
            }
            _ => {
                if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Parallel method call (form 2) requires a struct element type, not {}",
                        elem_tp.source_name(&self.data)
                    );
                }
                return (u32::MAX, Type::Unknown(0));
            }
        };
        // Method internal name: t_<len><TypeName>_<method>
        let internal = crate::data::Data::mangle_method(&type_name, &method_name);
        let mut d_nr = self.data.def_nr(&internal);
        if d_nr == u32::MAX {
            d_nr = self.data.def_nr(&method_name);
            // (A form of an overload set is filed under all its parameters.)
            if d_nr != u32::MAX && self.data.def_type(d_nr) == DefType::Dynamic {
                let Some(d) = self.par_worker_def(&method_name, std::slice::from_ref(elem_tp))
                else {
                    return (u32::MAX, Type::Unknown(0));
                };
                d_nr = d;
            }
        }
        if d_nr == u32::MAX {
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Unknown method '{method_name}' on type '{type_name}'"
                );
            }
            return (u32::MAX, Type::Unknown(0));
        }
        if !self.first_pass && !matches!(self.data.def_type(d_nr), DefType::Function) {
            diagnostic!(
                self.lexer,
                Level::Error,
                "'{method_name}' is not a function"
            );
            return (u32::MAX, Type::Unknown(0));
        }
        self.data.def_used(d_nr);
        let ret_type = self.data.def(d_nr).returned().clone();
        // S23: generator functions (return type iterator<T>) cannot be par() workers.
        // Worker threads do not have access to the main thread's coroutines table.
        // Return u32::MAX + Unknown in both passes so build_parallel_for_ir doesn't
        // type `b` as iterator<T> and downstream body code doesn't produce cascaded errors.
        if matches!(ret_type.base(), Type::Iterator(..)) {
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "parallel worker '{method_name}' returns {} — \
                     generator functions cannot be used as parallel workers",
                    ret_type.source_name(&self.data)
                );
            }
            return (u32::MAX, Type::Unknown(0));
        }
        // @PLN25 E2 — for a `__nullable<S>` element, wrap the dense-`S` method
        // in `__par_nullable_w` so the disc-prefixed element coerces to a
        // `ref(S)` at the payload offset (gap 2) before dispatch.  First pass
        // returns the raw method d_nr (so the `;`-exemption fires); the wrapper
        // is synthesized only in the second pass, like the `worker(a)` form.
        let _ = nullable_ctx;
        let d_nr = self.maybe_wrap_par_elem_worker(elem_tp, d_nr, &ret_type, &method_name);
        (d_nr, ret_type)
    }

    pub(crate) fn is_supported_par_extra_type(tp: &Type) -> bool {
        match tp.base() {
            Type::Integer(_)
            | Type::Float
            | Type::Single
            | Type::Boolean
            | Type::Character
            | Type::Enum(_, _, _)
            | Type::Text(_)
            | Type::Reference(_, _)
            | Type::Vector(_, _)
            | Type::Hash(_, _, _)
            | Type::Sorted(_, _, _)
            | Type::Index(_, _, _)
            | Type::Radix(_, _, _)
            | Type::Trie(_, _, _)
            | Type::Function(..) => true,
            Type::Tuple(_) => {
                usize::from(crate::variables::size(tp.base(), &super::Context::Argument))
                    <= crate::par_facts::INPUT_PRIMITIVE_MAX_BYTES
            }
            _ => false,
        }
    }

    fn type_contains_function(tp: &Type) -> bool {
        match tp.base() {
            Type::Function(..) => true,
            Type::Tuple(elems) => elems.iter().any(Self::type_contains_function),
            _ => false,
        }
    }

    fn is_non_capturing_fn_arg(data: &crate::data::Data, v: &Value) -> bool {
        match v.unspan() {
            Value::Int(d) => {
                *d >= 0
                    && (*d as usize) < data.definitions.len()
                    && data.def(*d as u32).closure_record() == u32::MAX
            }
            Value::Long(d) => {
                *d >= 0
                    && (*d as usize) < data.definitions.len()
                    && data.def(*d as u32).closure_record() == u32::MAX
            }
            Value::FnRef(d, w, _) => {
                *w == u16::MAX
                    && *d >= 0
                    && (*d as usize) < data.definitions.len()
                    && data.def(*d as u32).closure_record() == u32::MAX
            }
            Value::Block(bl) => bl
                .operators
                .last()
                .is_some_and(|t| Self::is_non_capturing_fn_arg(data, t)),
            Value::Insert(ops) => ops
                .last()
                .is_some_and(|t| Self::is_non_capturing_fn_arg(data, t)),
            _ => false,
        }
    }

    fn check_and_widen_par_fn_arg(data: &crate::data::Data, val: &mut Value, tp: &Type) -> bool {
        match tp.base() {
            Type::Function(..) => {
                if Self::is_non_capturing_fn_arg(data, val) {
                    crate::parser::widen_bare_fn_ref(val, tp.base());
                    true
                } else {
                    false
                }
            }
            Type::Tuple(elems) if elems.iter().any(Self::type_contains_function) => match val {
                Value::Span(b) => Self::check_and_widen_par_fn_arg(data, &mut b.1, tp),
                Value::Block(bl) => bl
                    .operators
                    .last_mut()
                    .is_some_and(|tail| Self::check_and_widen_par_fn_arg(data, tail, tp)),
                Value::Insert(ops) => ops
                    .last_mut()
                    .is_some_and(|tail| Self::check_and_widen_par_fn_arg(data, tail, tp)),
                Value::Tuple(vals) if vals.len() == elems.len() => vals
                    .iter_mut()
                    .zip(elems.iter())
                    .all(|(v, et)| Self::check_and_widen_par_fn_arg(data, v, et)),
                _ => false,
            },
            _ => true,
        }
    }

    /// `@FR-C-Det`, `@FR-C-Shared`, @C93 — validate and convert one extra context argument for a
    /// `par` worker (shared by `parse_parallel_worker_fn` and `parse_destructure_par_worker`).
    pub(crate) fn validate_and_convert_par_extra_arg(
        &mut self,
        worker_name: &str,
        param_name: &str,
        tp: &Type,
        arg_val: Option<&mut Value>,
        arg_tp: Option<&Type>,
    ) {
        if let Some(v) = arg_val.as_deref() {
            self.record_worker_carrier(worker_name, param_name, v);
        }
        if matches!(tp.base(), Type::RefVar(_)) {
            diagnostic!(
                self.lexer,
                Level::Error,
                "par worker '{worker_name}': parameter '{param_name}' is a '&' write-back \
                 parameter ({}); a par worker's inputs are read-only",
                tp.source_name(&self.data)
            );
        } else if !Self::is_supported_par_extra_type(tp) {
            diagnostic!(
                self.lexer,
                Level::Error,
                "par worker '{worker_name}': unsupported context parameter '{param_name}' ({})",
                tp.source_name(&self.data)
            );
        } else if let (Some(arg_val), Some(arg_tp)) = (arg_val, arg_tp)
            && !arg_tp.is_unknown()
        {
            if !arg_tp.is_equal(tp) && !self.convert(arg_val, arg_tp, tp) {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "par worker '{worker_name}': argument for '{param_name}' expected {}, got {}",
                    tp.source_name(&self.data),
                    arg_tp.source_name(&self.data)
                );
            } else if Self::type_contains_function(tp)
                && !Self::check_and_widen_par_fn_arg(&self.data, arg_val, tp)
            {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "par worker '{worker_name}': function argument for '{param_name}' must be a \
                     named function or non-capturing fn(...) — a closure or function \
                     variable may capture mutable parent state"
                );
            }
        }
    }

    /// Parallel Form 1: `func(a)` — global/user function call.
    /// Parse `worker(a, extra1, extra2)` in a parallel clause.
    /// Returns `(fn_d_nr, return_type, extra_arg_values, extra_arg_types)`.
    /// The first argument (the element variable) is skipped; extra args are returned.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub(crate) fn parse_parallel_worker_fn(
        &mut self,
        first_id: &str,
        elem_var: &str,
        elem_var_nr: u16,
        elem_tp: &Type,
    ) -> (u32, Type, Vec<Value>, Vec<Type>) {
        // Parse the argument list — skip first arg (element), collect extras.
        let mut extra_vals = Vec::new();
        let mut extra_types = Vec::new();
        let mut first_arg_is_element = true;
        if self.lexer.has_token("(") {
            // The first argument names the loop ELEMENT: the dispatcher passes each
            // element to the worker itself, so whatever stands here is not evaluated.
            // It is READ rather than discarded, because a first argument that is not the
            // element is a program the author did not write — `w(other)` silently became
            // `w(a)`, and `w(a.n)` handed the worker the whole record.
            let mut first = Value::Null;
            self.expression(&mut first);
            first_arg_is_element = matches!(first, Value::Var(nr) if nr == elem_var_nr);
            // Collect remaining arguments as extra context args.
            while self.lexer.has_token(",") {
                if self.lexer.peek_token(")") {
                    break;
                }
                let mut val = Value::Null;
                let tp = self.expression(&mut val);
                extra_vals.push(val);
                extra_types.push(tp);
            }
            self.lexer.token(")");
        } else if !self.first_pass {
            diagnostic!(
                self.lexer,
                Level::Error,
                "Expect '(' after function name '{first_id}' in parallel clause"
            );
        }
        let mut given = vec![elem_tp.clone()];
        given.extend(extra_types.iter().cloned());
        let Some(mut d_nr) = self.par_worker_def(first_id, &given) else {
            return (u32::MAX, Type::Unknown(0), extra_vals, extra_types);
        };
        // loft#1803 — a `self` function has both spellings everywhere, so `get_value(a)` is
        // `a.get_value()` here too: the worker is called with the element first, which is
        // exactly the receiver.  The method is filed under the element type's key
        // (`t_<len><Type>_<name>`) — the dense struct's for a nullable element, as the
        // method form resolves it — and not under the bare name this lookup asked.
        if d_nr == u32::MAX {
            let type_name = match elem_tp.base() {
                Type::Enum(d, _, _) if self.data.def(*d).name().starts_with("__nullable<") => {
                    let nm = self.data.def(*d).name();
                    Some(nm["__nullable<".len()..nm.len() - 1].to_string())
                }
                Type::Reference(d, _) | Type::Enum(d, _, _) => {
                    Some(self.data.def(*d).name().to_string())
                }
                _ => None,
            };
            if let Some(type_name) = type_name {
                d_nr = self
                    .data
                    .def_nr(&crate::data::Data::mangle_method(&type_name, first_id));
            }
        }
        if d_nr == u32::MAX {
            if !self.first_pass {
                if self
                    .vars
                    .name_exists(crate::variables::VarName::written(first_id))
                    && matches!(
                        self.vars
                            .tp(self.vars.var(crate::variables::VarName::written(first_id)))
                            .base(),
                        Type::Function(..)
                    )
                {
                    self.refuse_par_worker_value(&format!("`{first_id}` holds a function value"));
                } else if self
                    .vars
                    .name_exists(crate::variables::VarName::written(first_id))
                {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "`{first_id}` is a variable, not a function — a parallel worker is a \
                         function named at the call: `par(b = f(a), threads)`"
                    );
                } else {
                    diagnostic!(self.lexer, Level::Error, "Unknown function '{first_id}'");
                }
            }
            return (u32::MAX, Type::Unknown(0), extra_vals, extra_types);
        }
        // loft#1033 — a GENERIC worker is INSTANTIATED here, the way an ordinary call site
        // instantiates one.  This path resolved the NAME to a def and then demanded
        // `DefType::Function`; a template is `DefType::Generic`, so `par(r = idf(e), 1)`
        // was refused as "'idf' is not a function" while the same `idf` resolved
        // everywhere else in the same file.  Resolving a name and never instantiating is
        // the whole defect — the refusal was the symptom of a missing step, not a rule.
        //
        // The worker is called with the ELEMENT as its first argument: the first parsed
        // argument is skipped precisely because it names the element.  So the type that
        // resolves `T` is `elem_tp`, followed by the extra context arguments in order —
        // the same argument list an ordinary call would hand to the same function.
        if !self.first_pass && matches!(self.data.def_type(d_nr), DefType::Generic) {
            let mut types = vec![elem_tp.clone()];
            types.extend(extra_types.iter().cloned());
            let inst = self.try_generic_instantiation(d_nr, first_id, &types);
            if inst != u32::MAX {
                d_nr = inst;
            }
        }
        // loft#1040 — a worker that is STILL generic here is one whose element type is
        // this function's own type VARIABLE: a generic par worker inside a generic
        // function.  It is admitted, and the clause it belongs to is lowered per
        // MONOMORPH instead (`Parser::expand_deferred_par`), because a par lowering is
        // more than a call target — it picks a queue variant, an element and return SIZE,
        // a result accessor and a re-wrap, all from types that are not known yet here.
        // Deciding them against the type variable and letting substitution rewrite the
        // types underneath is what left the route behind: the result buffer was read with
        // the REFERENCE accessor and cast to the monomorph's scalar, so `--native` failed
        // to compile while `--interpret` answered correctly.
        //
        // The return type is already right for both passes: `predict_generic_return_type`
        // substitutes the worker's variable with the ELEMENT type, which inside a template
        // is the enclosing function's own variable — so the result binding is typed `T`
        // here and concrete in every monomorph.
        if !self.first_pass
            && !matches!(
                self.data.def_type(d_nr),
                DefType::Function | DefType::Generic
            )
        {
            diagnostic!(self.lexer, Level::Error, "'{first_id}' is not a function");
            return (u32::MAX, Type::Unknown(0), extra_vals, extra_types);
        }
        // Validate extra arg count against function signature.
        // Skip hidden __ref_* / __rref_* / __work_* parameters (work-refs
        // for text/vector returns) and any attribute marked
        // `hidden: true` by ref_return() (heap-typed return values
        // promoted to a hidden caller arg, e.g. `out: vector<integer>`).
        if !self.first_pass {
            let n_params = (0..self.data.attributes(d_nr))
                .filter(|&a| {
                    !self.data.attr_label(d_nr, a).starts_with("__")
                        && !self.data.def(d_nr).attributes()[a].hidden
                })
                .count();
            let n_extra = extra_vals.len();
            let expected_extra = if n_params > 0 { n_params - 1 } else { 0 };
            if n_extra != expected_extra {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "parallel_for: wrong number of extra arguments: \
                     worker expects {expected_extra}, got {n_extra}"
                );
            }
        }
        // `@FR-C-Det`, `@FR-C-Shared`, @C93 — a par worker shares its starter's stores
        // read-only, so `&` write-back parameters and capturing closures are refused, and every
        // extra argument is type-checked and converted against its declared parameter just as an
        // ordinary call converts its arguments.
        if !self.first_pass {
            let real_params: Vec<usize> = (0..self.data.attributes(d_nr))
                .filter(|&a| {
                    !self.data.attr_label(d_nr, a).starts_with("__")
                        && !self.data.def(d_nr).attributes()[a].hidden
                })
                .collect();
            // The first argument must BE the loop element, and the worker's first
            // parameter must accept it.  Both were unchecked, and each on its own produces a
            // wrong answer with nothing said:
            //
            //   par(b = dbl(other), 2)       ran dbl(a)   — the element, not `other`
            //   par(b = takes_int(a.n), 2)   ran takes_int(a) and read the record's FIRST
            //                                8 bytes as the integer: a `Sq{tag, n}` element
            //                                answered `tag * 100`, never touching `n`
            //
            // The type half is the sharper one: `@FR-C-Det` makes the
            // par form observably equal to the sequential `for a in src { b := worker(a) }`,
            // and the sequential form REFUSES `takes_int(a)` on a struct element —
            // "expected integer, got Sq on argument 1".  So the par path was accepting a
            // program the rule says must not compile, and the reinterpretation followed.
            // `can_convert` is the predicate the ordinary call site uses, so the two now
            // agree by construction rather than by two hand-rolled kind tests kept in step.
            //
            // These two replace the narrower kind test that stood here — a scalar element
            // paired with a COLLECTION first param, the `misordered(c, x)` shape.  That
            // condition is a strict subset of these: passing the container first fails the
            // identity test, and a worker whose param 0 cannot take the element fails the
            // type test.  One mistake earned three messages while all three stood, so the
            // subset went and its shape is still refused, by the first of these two.
            // A worker with NO parameter gets only that message: the argument complaint
            // below would tell the author to write `f(a, …)` against a function that has
            // nowhere to put `a`, which is advice they cannot take.
            if real_params.is_empty() {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "par worker '{first_id}': it declares no parameters, so it has nothing \
                     to receive the loop element '{elem_var}' with.  A par worker's first \
                     parameter IS the element."
                );
            } else if !first_arg_is_element {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "par worker '{first_id}': its first argument is the loop element \
                     '{elem_var}' — the dispatcher passes each element itself, so anything \
                     else written there is not evaluated.  Write '{first_id}({elem_var}, …)' \
                     and read what you need inside the worker."
                );
            }
            if let Some(&p0) = real_params.first() {
                let p0_tp = self.data.attr_type(d_nr, p0);
                if matches!(p0_tp.base(), Type::RefVar(_)) {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "par worker '{first_id}': parameter '{}' is a '&' write-back parameter \
                         ({}); a par worker's inputs are read-only",
                        self.data.attr_name(d_nr, p0),
                        p0_tp.source_name(&self.data)
                    );
                } else {
                    // A TUPLE element reaches its worker in the synthetic boxed spelling the par
                    // lowering promotes it to (`__tuple<integer,integer>`, `@FR-T-Record`), so
                    // the two names differ while the type does not.  Built with the same
                    // `format!` every other site resolves that def by, rather than a second
                    // spelling to keep in step.
                    let boxes_the_same_tuple = |data: &crate::data::Data, t: &Type, r: &Type| {
                        let (Type::Tuple(elems), Type::Reference(d, _)) = (t.base(), r.base())
                        else {
                            return false;
                        };
                        data.def(*d).name() == data.tuple_key(elems)
                    };
                    // Either side may carry the boxed spelling: the ELEMENT does when the source
                    // is a `vector<(integer, integer)>` (the collection stores the synthetic
                    // struct), the PARAMETER does when the worker's return promoted it.
                    let boxed_tuple = boxes_the_same_tuple(&self.data, &p0_tp, elem_tp)
                        || boxes_the_same_tuple(&self.data, elem_tp, &p0_tp);
                    // `is_equal` before `can_convert`: it compares a struct by DEFINITION, and the
                    // element's type carries the dep list of the collection it came out of while
                    // the declared parameter carries none — `can_convert`'s `!=` gate reads that
                    // as two different types and refuses `Num` against `Num`.  `can_convert` then
                    // covers the conversions an ordinary argument gets.
                    if !boxed_tuple
                        && !elem_tp.is_equal(&p0_tp)
                        && !self.can_convert(elem_tp, &p0_tp)
                    {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "par worker '{first_id}': its first parameter '{}' receives the loop \
                             element, but expected {}, got {}",
                            self.data.attr_name(d_nr, p0),
                            p0_tp.source_name(&self.data),
                            elem_tp.source_name(&self.data)
                        );
                    }
                }
            }
            // (B) Check and convert each extra context argument against its parameter.
            for (j, &a) in real_params.iter().skip(1).enumerate() {
                let tp = self.data.attr_type(d_nr, a);
                let pname = self.data.attr_name(d_nr, a);
                self.validate_and_convert_par_extra_arg(
                    first_id,
                    &pname,
                    &tp,
                    extra_vals.get_mut(j),
                    extra_types.get(j),
                );
            }
        }
        self.data.def_used(d_nr);
        // loft#1033 — the worker's return type must be the SAME on both passes.
        //
        // Instantiation above runs on the second pass only, so pass 1 reads the TEMPLATE's
        // `T` while pass 2 reads the monomorph's `integer`, and the result variable's table
        // entry carries the pass-1 answer into pass 2: "Variable '_discard_1' cannot change
        // type from T to integer".  `predict_generic_return_type` is the cross-pass contract
        // an ordinary generic call site already uses for exactly this — it substitutes `T`
        // without building a monomorph, so both passes agree.
        //
        // It answers `Unknown` when the argument type is itself a type VARIABLE (a template
        // calling a template), and the template's own `T` is the right answer there, so the
        // fallback is the unchanged read.
        let ret_type = if matches!(self.data.def_type(d_nr), DefType::Generic) {
            let mut types = vec![elem_tp.clone()];
            types.extend(extra_types.iter().cloned());
            let predicted = self.predict_generic_return_type(d_nr, first_id, &types);
            if predicted.is_unknown() {
                self.data.def(d_nr).returned().clone()
            } else {
                predicted
            }
        } else {
            self.data.def(d_nr).returned().clone()
        };
        // S23: generator functions (return type iterator<T>) cannot be par() workers.
        // Worker threads do not have access to the main thread's coroutines table.
        // Return u32::MAX + Unknown in both passes so build_parallel_for_ir doesn't
        // type `b` as iterator<T> and downstream body code doesn't produce cascaded errors.
        if matches!(ret_type.base(), Type::Iterator(..)) {
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "parallel worker '{first_id}' returns {} — \
                     generator functions cannot be used as parallel workers",
                    ret_type.source_name(&self.data)
                );
            }
            return (u32::MAX, Type::Unknown(0), extra_vals, extra_types);
        }
        let d_nr = self.maybe_wrap_par_elem_worker(elem_tp, d_nr, &ret_type, first_id);
        (d_nr, ret_type, extra_vals, extra_types)
    }

    /// Wrap `d_nr` when the source vector's element layout differs from the worker's first
    /// parameter ABI:
    /// 1. `__nullable<S>` element passed to a dense `S` worker (`synth_nullable_par_wrapper`).
    /// 2. Narrow-stored integer element (`i8`/`u8`/`i16`/`u16`/`i32`/`u32`, `i8?`/`u8?`/…,
    ///    `integer limit(lo, hi)`, or `#width 32` 4-byte `integer`) passed to a worker whose
    ///    integer parameter ABI otherwise raw-reads 1/4/8 unsigned bytes without offset-binary /
    ///    two's-complement / 2-byte decoding (`synth_narrow_int_par_wrapper`).
    pub(crate) fn maybe_wrap_par_elem_worker(
        &mut self,
        elem_tp: &Type,
        d_nr: u32,
        ret_type: &Type,
        label: &str,
    ) -> u32 {
        if self.first_pass || d_nr == u32::MAX || self.data.attributes(d_nr) == 0 {
            return d_nr;
        }
        let elem_is_linked_array = !matches!(elem_tp.base(), Type::Vector(_, _)) && {
            let elm_td = self.data.type_def_nr(elem_tp);
            elm_td != u32::MAX && {
                let known = self.data.def(elm_td).known_type();
                known != u16::MAX && self.database.is_linked(known)
            }
        };
        let elem_enum_d = match elem_tp.base() {
            Type::Enum(d, true, _) => Some(*d),
            Type::Reference(d, _) if self.data.def(*d).name().starts_with("__nullable<") => {
                Some(*d)
            }
            _ => None,
        };
        let nullable_struct = elem_enum_d.and_then(|enum_d| {
            let Type::Reference(struct_d, _) =
                self.data.def(d_nr).attributes()[0].typedef.base().clone()
            else {
                return None;
            };
            (self.data.def(enum_d).name
                == format!("__nullable<{}>", self.data.def(struct_d).name())
                && self.data.attributes(struct_d) > 0)
                .then_some((enum_d, struct_d))
        });
        if let Some(pair) = nullable_struct {
            return self.synth_nullable_par_wrapper(
                elem_tp,
                pair,
                elem_is_linked_array,
                d_nr,
                ret_type,
                label,
            );
        }
        if elem_is_linked_array {
            return self.synth_linked_array_par_wrapper(elem_tp, d_nr, ret_type, label);
        }
        if matches!(elem_tp.base(), Type::Integer(_)) && self.par_elem_size(elem_tp) < 8 {
            return self.synth_narrow_int_par_wrapper(elem_tp, d_nr, ret_type, label);
        }
        d_nr
    }

    /// @PLN25 E2 — synthesize `__par_nullable_w(e: __nullable<S>) -> ret {
    /// worker(<e Some-payload offset-coerced to ref(S)>) }`: the par wrapper
    /// that adapts a worker taking a dense `S` to a `vector<__nullable<S>>`
    /// element (whose element ref points at the discriminant @0).  Applies the
    /// SAME payload offset-ref coercion a normal `worker(v[i])` call does
    /// (gap 2).  Shared by both worker forms (`worker(a)` and `a.method()`).
    /// Returns the wrapper's def_nr.
    pub(crate) fn synth_nullable_par_wrapper(
        &mut self,
        elem_tp: &Type,
        (enum_d, struct_d): (u32, u32),
        linked_array: bool,
        worker_d_nr: u32,
        ret_type: &Type,
        label: &str,
    ) -> u32 {
        let pos = *self.lexer.pos();
        let wname = format!("__par_nullable_w_{}_{}_{label}", pos.line, pos.pos);
        let w_d_nr = self
            .data
            .add_made_def(&wname, &pos, crate::data::DefType::Function);
        let _ = self
            .data
            .add_attribute(&mut self.lexer, w_d_nr, "e", elem_tp.clone());
        self.data.set_returned(w_d_nr, ret_type.clone());
        let mut wvars = crate::variables::Function::new(&wname, pos.file.as_str());
        let e_var = wvars.add_variable(
            crate::variables::VarName::written("e"),
            elem_tp,
            &mut self.lexer,
        );
        wvars.become_argument(e_var);
        wvars.defined(e_var);
        let base_ref = if linked_array {
            self.cl("OpGetRef", &[Value::Var(e_var), Value::Int(0)])
        } else {
            Value::Var(e_var)
        };
        let some_d = self.data.variant_of(enum_d, "Some");
        let off = self
            .database
            .position(self.data.def(some_d).known_type(), "payload");
        let coerced = self.get_val(
            &Type::Reference(struct_d, crate::data::Deps::none()),
            false,
            u32::from(off),
            base_ref,
            u32::MAX,
        );
        let mut call_args = vec![coerced];
        let worker_attrs = self.data.attributes(worker_d_nr);
        for i in 1..worker_attrs {
            let pname = self.data.attr_name(worker_d_nr, i);
            let ptype = self.data.def(worker_d_nr).attributes()[i].typedef.clone();
            let src_hidden = self.data.def(worker_d_nr).attributes()[i].hidden;
            let a = self
                .data
                .add_attribute(&mut self.lexer, w_d_nr, &pname, ptype.clone());
            if src_hidden {
                self.data.definitions[w_d_nr as usize].attributes[a].hidden = true;
                self.data.definitions[w_d_nr as usize].attributes[a].name_made =
                    self.data.def(worker_d_nr).attributes()[i].name_made;
            }
            let pvar = wvars.add_variable(
                crate::variables::VarName::new(
                    &pname,
                    self.data.def(worker_d_nr).attributes[i].name_kind(),
                ),
                &ptype,
                &mut self.lexer,
            );
            wvars.become_argument(pvar);
            wvars.defined(pvar);
            call_args.push(Value::Var(pvar));
        }
        let call = Value::Call(worker_d_nr, call_args);
        let ops = if matches!(ret_type.base(), Type::Void) {
            vec![call, Value::Return(Box::new(Value::Null))]
        } else {
            vec![Value::Return(Box::new(call))]
        };
        let body = crate::data::v_block(ops, ret_type.clone(), "nullable_par_wrapper");
        self.data.bodies[w_d_nr as usize].code = body;
        self.data.set_body(w_d_nr, wvars);
        self.data.def_used(w_d_nr);
        w_d_nr
    }

    /// Synthesize `__par_linked_w_<line>_<pos>_<label>(e: elem_tp, ..params1..) -> ret`
    /// for a `Parts::Array` vector element (`is_linked` struct or struct-enum owning child
    /// claims), dereferencing the 4-byte record handle slot via `OpGetRef(e, 0)` before calling
    /// `worker_d_nr`.
    fn synth_linked_array_par_wrapper(
        &mut self,
        elem_tp: &Type,
        worker_d_nr: u32,
        ret_type: &Type,
        label: &str,
    ) -> u32 {
        let pos = *self.lexer.pos();
        let wname = format!("__par_linked_w_{}_{}_{label}", pos.line, pos.pos);
        let w_d_nr = self
            .data
            .add_made_def(&wname, &pos, crate::data::DefType::Function);
        let _ = self
            .data
            .add_attribute(&mut self.lexer, w_d_nr, "e", elem_tp.clone());
        self.data.set_returned(w_d_nr, ret_type.clone());
        let mut wvars = crate::variables::Function::new(&wname, pos.file.as_str());
        let e_var = wvars.add_variable(
            crate::variables::VarName::written("e"),
            elem_tp,
            &mut self.lexer,
        );
        wvars.become_argument(e_var);
        wvars.defined(e_var);
        let deref_rec = self.cl("OpGetRef", &[Value::Var(e_var), Value::Int(0)]);
        let mut call_args = vec![deref_rec];
        let worker_attrs = self.data.attributes(worker_d_nr);
        for i in 1..worker_attrs {
            let pname = self.data.attr_name(worker_d_nr, i);
            let ptype = self.data.def(worker_d_nr).attributes()[i].typedef.clone();
            let src_hidden = self.data.def(worker_d_nr).attributes()[i].hidden;
            let a = self
                .data
                .add_attribute(&mut self.lexer, w_d_nr, &pname, ptype.clone());
            if src_hidden {
                self.data.definitions[w_d_nr as usize].attributes[a].hidden = true;
                self.data.definitions[w_d_nr as usize].attributes[a].name_made =
                    self.data.def(worker_d_nr).attributes()[i].name_made;
            }
            let pvar = wvars.add_variable(
                crate::variables::VarName::new(
                    &pname,
                    self.data.def(worker_d_nr).attributes[i].name_kind(),
                ),
                &ptype,
                &mut self.lexer,
            );
            wvars.become_argument(pvar);
            wvars.defined(pvar);
            call_args.push(Value::Var(pvar));
        }
        let call = Value::Call(worker_d_nr, call_args);
        let ops = if matches!(ret_type.base(), Type::Void) {
            vec![call, Value::Return(Box::new(Value::Null))]
        } else {
            vec![Value::Return(Box::new(call))]
        };
        let body = crate::data::v_block(ops, ret_type.clone(), "linked_par_wrapper");
        self.data.bodies[w_d_nr as usize].code = body;
        self.data.set_body(w_d_nr, wvars);
        self.data.def_used(w_d_nr);
        w_d_nr
    }

    /// Synthesize `__par_narrow_w_<line>_<pos>_<label>(e: reference, ..params1..) -> ret`
    /// so narrow-stored integer vector elements (`i8`/`u8`/`i16`/`u16`/`i32`/`u32`, `i8?`/`u8?`/…,
    /// `integer limit(lo, hi)`, and `#width 32` 4-byte `integer`) decode through `get_val` using
    /// the exact same `NarrowSlot` reader sequential `for` uses, rather than raw unsigned byte
    /// loads in `read_primitive_at` / `loft_par_arg`.
    fn synth_narrow_int_par_wrapper(
        &mut self,
        elem_tp: &Type,
        worker_d_nr: u32,
        ret_type: &Type,
        label: &str,
    ) -> u32 {
        let pos = *self.lexer.pos();
        let wname = format!("__par_narrow_w_{}_{}_{label}", pos.line, pos.pos);
        let ref_d_nr = self.data.def_nr("reference");
        let e_ref_tp = Type::Reference(ref_d_nr, crate::data::Deps::none());
        let w_d_nr = self
            .data
            .add_made_def(&wname, &pos, crate::data::DefType::Function);
        let _ = self
            .data
            .add_attribute(&mut self.lexer, w_d_nr, "e", e_ref_tp.clone());
        self.data.set_returned(w_d_nr, ret_type.clone());
        let mut wvars = crate::variables::Function::new(&wname, pos.file.as_str());
        let e_var = wvars.add_variable(
            crate::variables::VarName::written("e"),
            &e_ref_tp,
            &mut self.lexer,
        );
        wvars.become_argument(e_var);
        wvars.defined(e_var);

        let mut decoded = self.get_val(
            elem_tp,
            matches!(elem_tp, Type::Optional(_)),
            0,
            Value::Var(e_var),
            u32::MAX,
        );
        let p0_tp = self.data.def(worker_d_nr).attributes()[0].typedef.clone();
        if !elem_tp.is_equal(&p0_tp) {
            self.convert(&mut decoded, elem_tp, &p0_tp);
        }

        let mut call_args = vec![decoded];
        let worker_attrs = self.data.attributes(worker_d_nr);
        for i in 1..worker_attrs {
            let pname = self.data.attr_name(worker_d_nr, i);
            let ptype = self.data.def(worker_d_nr).attributes()[i].typedef.clone();
            let src_hidden = self.data.def(worker_d_nr).attributes()[i].hidden;
            let a = self
                .data
                .add_attribute(&mut self.lexer, w_d_nr, &pname, ptype.clone());
            if src_hidden {
                self.data.definitions[w_d_nr as usize].attributes[a].hidden = true;
                self.data.definitions[w_d_nr as usize].attributes[a].name_made =
                    self.data.def(worker_d_nr).attributes()[i].name_made;
            }
            let pvar = wvars.add_variable(
                crate::variables::VarName::new(
                    &pname,
                    self.data.def(worker_d_nr).attributes[i].name_kind(),
                ),
                &ptype,
                &mut self.lexer,
            );
            wvars.become_argument(pvar);
            wvars.defined(pvar);
            call_args.push(Value::Var(pvar));
        }
        let call = Value::Call(worker_d_nr, call_args);
        let ops = if matches!(ret_type.base(), Type::Void) {
            vec![call, Value::Return(Box::new(Value::Null))]
        } else {
            vec![Value::Return(Box::new(call))]
        };
        let body = crate::data::v_block(ops, ret_type.clone(), "narrow_par_wrapper");
        self.data.bodies[w_d_nr as usize].code = body;
        self.data.set_body(w_d_nr, wvars);
        self.data.def_used(w_d_nr);
        w_d_nr
    }

    /// `elem_var` is the spelling the PROGRAM gave the loop variable, not the name the
    /// loop binds — the two differ from the second loop over a name onward (loft#915), and
    /// what this matches is a token the programmer wrote (`a.method()`), so it is the
    /// source spelling that decides the form and that a diagnostic must quote.
    pub(crate) fn parse_parallel_worker(
        &mut self,
        elem_var: &str,
        elem_var_nr: u16,
        elem_tp: &Type,
    ) -> (u32, Type, Vec<Value>, Vec<Type>) {
        let lnk = self.lexer.link();
        let headed = self.lexer.has_identifier().is_some()
            && (self.lexer.peek_token("(") || self.lexer.peek_token("."));
        self.lexer.revert(lnk);
        let mark = self.lexer.diagnostics().mark();
        let worker = if headed {
            self.parse_parallel_worker_call(elem_var, elem_var_nr, elem_tp)
        } else {
            (u32::MAX, Type::Unknown(0), Vec::new(), Vec::new())
        };
        // A worker is ONE call of a function named at the call.  Anything else in the worker
        // position — a lambda, a call through an element or a call's result, an expression
        // around the call — left tokens the clause could not read, and each was reported as
        // a missing `,` / `)` / `{` (eight errors for `b = f(a) + 1`).  One refusal, then the
        // clause resumes at the `,` before the thread count.  Reported on pass 2, beside the
        // worker refusals that need resolved names; pass 1 only steps over the tokens.
        if !headed || (!self.lexer.peek_token(",") && !self.lexer.peek_token(")")) {
            // What the worker's own parse said about a call that is not the whole worker
            // (`mk()(a)` — "mk declares no parameters") is beside the point; the shape is.
            self.lexer.rewind_diagnostics(mark);
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "a parallel worker is one call of a function named at the call — \
                     `par(b = f({elem_var}, k), threads)` or `par(b = {elem_var}.method(), \
                     threads)`; compute the rest from `b` in the loop body"
                );
            }
            self.skip_to_par_threads();
            return (u32::MAX, Type::Unknown(0), Vec::new(), Vec::new());
        }
        worker
    }

    /// Step over the rest of a worker the clause cannot read, to the `,` before the thread
    /// count (or the clause's `)`), at the clause's own nesting depth.
    fn skip_to_par_threads(&mut self) {
        let mut depth = 0u32;
        loop {
            if self.lexer.peek_token("") {
                return;
            }
            if depth == 0 && (self.lexer.peek_token(",") || self.lexer.peek_token(")")) {
                return;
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
                depth = depth.saturating_sub(1);
            }
            self.lexer.cont();
        }
    }

    /// `@FR-L-Escape` lets a function value travel anywhere a value goes, but a parallel
    /// worker is a function NAMED at the call: its safety (a worker writes no captured
    /// state, C93) is checked on the function the clause names, and one chosen at run time
    /// cannot be — the `par_fold` fold follows the same rule (loft#1958, loft#1960).
    fn refuse_par_worker_value(&mut self, what: &str) {
        diagnostic!(
            self.lexer,
            Level::Error,
            "{what}, and a parallel worker is a function named at the call, where its safety \
             is checked — call the function by its own name, `par(b = f(a), threads)`, and \
             declare a lambda as a named `fn` to do so"
        );
    }

    /// Is `var.field` a field of function type on a local's struct?
    fn var_field_holds_function(&self, var: &str, field: &str) -> bool {
        if !self
            .vars
            .name_exists(crate::variables::VarName::written(var))
        {
            return false;
        }
        let v = self.vars.var(crate::variables::VarName::written(var));
        let Some(d) = self.vars.tp(v).base().heap_def_nr() else {
            return false;
        };
        let a = self.data.attr(d, field);
        a != usize::MAX && matches!(self.data.attr_type(d, a).base(), Type::Function(..))
    }

    fn parse_parallel_worker_call(
        &mut self,
        elem_var: &str,
        elem_var_nr: u16,
        elem_tp: &Type,
    ) -> (u32, Type, Vec<Value>, Vec<Type>) {
        let Some(first_id) = self.lexer.has_identifier() else {
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Expect function name or '{elem_var}.method' inside |..|"
                );
            }
            return (u32::MAX, Type::Unknown(0), Vec::new(), Vec::new());
        };

        if first_id == elem_var {
            // ── Form 2: a.method() ────────────────────────────────────────────
            let (d, t) = self.parse_parallel_worker_method(elem_var, elem_tp);
            (d, t, Vec::new(), Vec::new())
        } else if self.lexer.peek_token(".") {
            // ── Form 3: c.method(a) — deferred ───────────────────────────────
            // Consume the rest of the call so parsing can continue.
            self.lexer.has_token(".");
            let method = self.lexer.has_identifier().unwrap_or_default();
            if !method.is_empty() && self.lexer.has_token("(") {
                self.consume_call_args();
            }
            // A worker runs on an isolated store clone, so a context argument is a SCALAR: the
            // receiver itself cannot be passed (a captured reference is refused), and the cure
            // names the scalar route rather than one that is refused in turn.
            if !self.first_pass && self.var_field_holds_function(&first_id, &method) {
                self.refuse_par_worker_value(&format!(
                    "`{first_id}.{method}` is a function held in a field"
                ));
            } else if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "a parallel worker is a function, not a method of a captured value \
                     (`{first_id}.{method}(…)`) — read what `{method}` needs from `{first_id}` \
                     into scalars first, and pass them after the element to a function: \
                     `f({elem_var}, k)`"
                );
            }
            (u32::MAX, Type::Unknown(0), Vec::new(), Vec::new())
        } else {
            // ── Form 1: func(a, extra...) ─────────────────────────────────────
            self.parse_parallel_worker_fn(&first_id, elem_var, elem_var_nr, elem_tp)
        }
    }

    pub(crate) fn parse_parallel_for(
        &mut self,
        val: &mut Value,
        list: &[Value],
        types: &[Type],
    ) -> Type {
        self.state_route("parse_parallel_for");
        let ref_d_nr = self.data.def_nr("reference");
        let result_ref_type = Type::Reference(ref_d_nr, crate::data::Deps::none());
        if self.first_pass {
            return result_ref_type;
        }
        if list.len() < 3 {
            diagnostic!(
                self.lexer,
                Level::Error,
                "parallel_for requires at least 3 arguments: worker, input_vector, threads"
            );
            return Type::Unknown(0);
        }
        let (worker_arg_types, worker_ret_type) =
            if let Type::Function(args, ret, ..) = types[0].base() {
                (args.clone(), (**ret).clone())
            } else {
                self.refuse_function_argument(
                    "parallel_for: first argument",
                    list.first(),
                    false,
                    "parallel_for: first argument must be a function — pass its name",
                );
                return Type::Unknown(0);
            };
        let elem_tp = if let Type::Vector(elem, _) = types[1].base() {
            (**elem).clone()
        } else {
            diagnostic!(
                self.lexer,
                Level::Error,
                "parallel_for: second argument must be a vector"
            );
            return Type::Unknown(0);
        };
        // Compute element size from the return type.
        // return_size = 0 signals text mode to n_parallel_for.
        let return_size: u32 = if matches!(worker_ret_type.base(), Type::Text(_)) {
            0
        } else {
            let sz = u32::from(var_size(&worker_ret_type, &Context::Argument));
            if sz == 0 || sz > 8 {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "parallel_for: worker return type '{}' (size {sz}) is not supported",
                    worker_ret_type.source_name(&self.data)
                );
                return Type::Unknown(0);
            }
            sz
        };
        // Validate extra arg count matches worker's extra params.
        let n_extra = list.len().saturating_sub(3);
        let n_worker_extra = worker_arg_types.len().saturating_sub(1);
        if n_extra != n_worker_extra {
            diagnostic!(
                self.lexer,
                Level::Error,
                "parallel_for: wrong number of extra arguments: worker expects {n_worker_extra}, got {n_extra}"
            );
            return Type::Unknown(0);
        }
        // Compute element size from T — use the actual inline database size, not the IR size.
        // var_size() returns size_of::<DbRef>() for reference types, which is wrong for inline
        // vector element storage (e.g. Score{value:integer} is 4 bytes inline, not 12).
        let elem_size = {
            let elm_td = self.data.type_elm(&elem_tp);
            let known = self.data.def(elm_td).known_type();
            let db_size = i32::from(self.database.size(known));
            if db_size > 0 {
                db_size
            } else {
                i32::from(var_size(&elem_tp, &Context::Argument))
            }
        };
        // A14.5/A14.6: check if the worker qualifies for the light path.
        // Light path: primitive return (not text, not reference), no recursive store alloc.
        // ARC.md A4 (closed 2026-05-07) — `n_parallel_for_light` was
        // retired and `n_parallel_for` is a panic stub.  This
        // user-facing `parallel_for(...)` builtin path has no
        // exerciser in the test corpus today; the `for ... par(...)`
        // clause goes through `build_parallel_for_ir` instead.  If
        // a future caller exercises this path, the panic stub fires
        // with a clear diagnostic pointing back to A4.  Keep the
        // routing wired so def-resolution succeeds even though the
        // landed call panics at runtime.
        let _ = worker_ret_type;
        let par_fn_name = "n_parallel_for";
        let par_for_d_nr = self.data.def_nr(par_fn_name);
        if par_for_d_nr == u32::MAX {
            diagnostic!(
                self.lexer,
                Level::Error,
                "internal error: {par_fn_name} not found"
            );
            return Type::Unknown(0);
        }
        // Build augmented call: [input, element_size, return_size, threads, func].
        let mut augmented = vec![
            list[1].clone(),                // input: vector<T>
            Value::Int(elem_size),          // element_size: synthesized
            Value::Int(return_size as i32), // return_size: synthesized
            list[2].clone(),                // threads: integer
            list[0].clone(),                // func: d_nr as integer
        ];
        // pool_m is hardcoded in the native function
        // Append any extra args (verified count above; types passed through).
        for extra in list.iter().skip(3) {
            augmented.push(extra.clone());
        }
        *val = Value::Call(par_for_d_nr, augmented);
        result_ref_type
    }

    // ARC.md A4 (closed 2026-05-07) — `check_light_eligible` and its
    // 5 call-graph-walk helpers (`has_recursive_allocation`,
    // `fn_allocates_stores`, `count_ref_vars`, `extract_callees`,
    // `collect_callees`) were removed when the light Concat path
    // was retired.  The eligibility check decided whether a worker
    // could skip per-thread store deep-copy by routing through the
    // light pool — irrelevant now that every par worker streams
    // through the Queue family.  ~110 LOC deleted.

    /// ARC.md A5 — user-facing `par_fold(items, init, fold, threads)`
    /// builtin.  Resolves the fold function reference to a d_nr at
    /// parse time and emits a single `Call` to `n_parallel_fold`.
    /// V1 restriction (mirrors the runtime, see
    /// `default/01_code.loft::parallel_fold`): `items` must be
    /// `vector<integer>`, `init` and the worker's accumulator /
    /// row / return types must all be `integer`.  Heterogeneous
    /// types (`vector<T>` + `fn(R, T) -> R`) await a follow-up
    /// when the runtime relaxes its V1 gate.
    ///
    /// A parallel worker is a function the compiler sees at the call — C93 checks its safety
    /// there, and the runtime dispatches it by definition number.  A function VALUE (a local,
    /// a parameter, a field) is chosen at run time, and a lambda that captures carries a record
    /// no worker receives; both are refused (loft#1958), as the `par(…)` clause refuses a
    /// function value.
    fn par_fold_names_its_fold(&mut self, fold: &Value) -> bool {
        if matches!(fold.unspan(), Value::Int(_)) {
            return true;
        }
        diagnostic!(
            self.lexer,
            Level::Error,
            "par_fold: the fold must be a function named at the call — its name, or a lambda \
             that captures nothing — so it can run as a parallel worker; to fold with context, \
             write `for x in v par(b = f(x, k), threads) {{ total += b; }}`"
        );
        false
    }

    /// Syntax: `par_fold(items, init, fold, threads)` — `fold` is a function named at the call
    /// (its name, or a lambda that captures nothing), which the parser lowers to
    /// `Value::Int(d_nr)` with `Type::Function(...)`.
    pub(crate) fn parse_par_fold(
        &mut self,
        val: &mut Value,
        list: &[Value],
        types: &[Type],
    ) -> Type {
        self.state_route("parse_par_fold");
        let int_tp = Type::Integer(crate::data::IntegerSpec::wide());
        if self.first_pass {
            return int_tp;
        }
        if list.len() != 4 {
            diagnostic!(
                self.lexer,
                Level::Error,
                "par_fold requires exactly 4 arguments: items, init, fold, threads"
            );
            return Type::Unknown(0);
        }
        // V1: items must be vector<integer>.
        let elem_tp = if let Type::Vector(elem, _) = types[0].base() {
            (**elem).clone()
        } else {
            diagnostic!(
                self.lexer,
                Level::Error,
                "par_fold: first argument must be a vector<integer>"
            );
            return Type::Unknown(0);
        };
        let is_plain_int = |t: &Type| !t.is_optional() && matches!(t.base(), Type::Integer(_));
        if !is_plain_int(&elem_tp) {
            diagnostic!(
                self.lexer,
                Level::Error,
                "par_fold (V1): items element type must be integer; got {}",
                elem_tp.source_name(&self.data)
            );
            return Type::Unknown(0);
        }
        // V1: init must be integer.
        if !is_plain_int(&types[1]) {
            diagnostic!(
                self.lexer,
                Level::Error,
                "par_fold (V1): init must be integer; got {}",
                types[1].source_name(&self.data)
            );
            return Type::Unknown(0);
        }
        // V1: fold must be fn(integer, integer) -> integer.
        let (fn_args, fn_ret) = if !types[2].is_optional()
            && let Type::Function(args, ret, ..) = types[2].base()
        {
            (args.clone(), (**ret).clone())
        } else {
            self.refuse_function_argument(
                "par_fold: third argument",
                list.get(2),
                false,
                "par_fold: third argument must be a function — pass its name, or a lambda with typed parameters `fn(acc: integer, x: integer) -> integer { … }`",
            );
            return Type::Unknown(0);
        };
        if fn_args.len() != 2
            || !is_plain_int(&fn_args[0])
            || !is_plain_int(&fn_args[1])
            || !is_plain_int(&fn_ret)
        {
            diagnostic!(
                self.lexer,
                Level::Error,
                "par_fold (V1): fold function must have signature `fn(integer, integer) -> integer`"
            );
            return Type::Unknown(0);
        }
        if !self.par_fold_names_its_fold(&list[2]) {
            return Type::Unknown(0);
        }
        // threads must be integer.
        if !is_plain_int(&types[3]) {
            diagnostic!(
                self.lexer,
                Level::Error,
                "par_fold: threads must be integer; got {}",
                types[3].source_name(&self.data)
            );
            return Type::Unknown(0);
        }
        let par_fold_d_nr = self.data.def_nr("n_parallel_fold");
        if par_fold_d_nr == u32::MAX {
            diagnostic!(
                self.lexer,
                Level::Error,
                "internal error: n_parallel_fold not found"
            );
            return Type::Unknown(0);
        }
        // Pop order in the runtime (top of stack first):
        //   n_extra → extras... → threads → fold → init → input
        // So the parser pushes (left-to-right) in declared order:
        //   input, init, fold, threads, then `n_extra` (= 0 for V1).
        // The `n_extra` count is emitted explicitly here, mirroring
        // `build_parallel_for_ir` at `src/parser/collections.rs:1902`
        // (the for-par desugar's analogous emit).  Codegen at
        // `src/state/codegen.rs:2007` would also generate any extras
        // beyond the 4 declared params, but the n_extra COUNT itself
        // must come from here.
        *val = Value::Call(
            par_fold_d_nr,
            vec![
                list[0].clone(), // input
                list[1].clone(), // init
                list[2].clone(), // fold (Value::Int(d_nr) — bare fn name)
                list[3].clone(), // threads
                Value::Int(0),   // n_extra (V1: no extras)
            ],
        );
        int_tp
    }
}
