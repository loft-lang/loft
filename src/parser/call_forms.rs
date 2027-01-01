// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! The forms a call takes in the source: `assert` and `panic`, a call by name, a call through a
//! function value, `reduce`, and a generator's step.

use super::left_values::IN_CALL;
use super::{
    Level, Parser, Position, Type, Value, diagnostic_format, v_block, v_if, v_loop, v_set,
};
use crate::data::Deps;
use crate::data::IntegerSpec;
use crate::variables::VarName;

impl Parser {
    // <operator> ::= '..' ['='] |
    //                '||' | 'or' |
    //                '&&' | 'and' |
    //                '==' | '!=' | '<' | '<=' | '>' | '>=' |
    //                '|' |
    //                '^' |
    //                '&' |
    //                '<<' | '>>' |
    //                '-' | '+' |
    //                '*' | '/' | '%'
    // <operators> ::= <single>  { '.' <field> | '[' <index> ']' } | <operators> <operator> <operators>

    // @F27 — if / else as an expression

    /// Deliver an indirect call THROUGH a `&fn(…)` link.
    ///
    /// `Value::CallRef` names a VARIABLE, and `State::fn_call_ref` reads the 20-byte fn-ref pair
    /// straight out of that variable's slot (`get_var`, behind an `assert!(fn_var >= 20)`).  A
    /// link's slot holds a 12-byte stack reference instead, so naming the link is not something
    /// the call can be taught — the pair has to EXIST at a slot first.
    ///
    /// So the pair is materialised into a temp of plain `fn(…)` type and the call names the
    /// temp.  Reading the link already yields the pair (`OpGetStackFnRef`, loft#1455), which is
    /// why this needs no new primitive.  `@FR-B-Ref-Uniform`: a `&τ` variable is used exactly
    /// like a τ variable, and this is what "exactly like" costs for a call.
    ///
    /// ONE home for both arities.  The zero-argument call and `try_fn_ref_call` each resolve a
    /// fn-ref call in their own place, and a second spelling of this materialisation is how the
    /// two would come to disagree.
    fn call_through_fn_link(
        &mut self,
        v_nr: u16,
        slot_tp: &Type,
        args: Vec<Value>,
        ret: &Type,
    ) -> Value {
        let temp = self.create_unique("__fnlink", slot_tp);
        // `@FR-L-CapOwn` — the pair read out of the link is the closure the link's owner holds: the
        // temp borrows it for the call and releases nothing.
        // `LOFT_NO_FN_LINK_BORROW=1` releases it after the call.
        if !crate::env_once!(std::env::var_os("LOFT_NO_FN_LINK_BORROW").is_some()) {
            self.vars.set_skip_free(temp);
        }
        v_block(
            vec![
                Value::Set(temp, Box::new(Value::Var(v_nr))),
                Value::CallRef(temp, args),
            ],
            ret.clone(),
            "fnlink",
        )
    }

    /// `@FR-L-Apply` — convert argument `nr` of a call to the function value `callee`, and
    /// refuse it as a named function's is where it cannot be: the callee reads the argument by
    /// its declared type, so a value of another type is other bytes to it.
    pub(crate) fn convert_fn_value_arg(
        &mut self,
        arg: &mut Value,
        is_type: &Type,
        expected: &Type,
        (nr, callee): (usize, &str),
        at: Option<&Position>,
    ) {
        if self.convert(arg, is_type, expected) {
            return;
        }
        let context = format!("argument {} of call to {callee}", nr + 1);
        let at = at.copied().unwrap_or(*self.lexer.pos());
        self.validate_convert(&context, is_type, expected, &at);
    }

    /// The fn-ref slot a variable names, looking THROUGH a `&` link.
    ///
    /// `@FR-B-Ref-Uniform` — a `&τ` variable is used exactly like a τ variable, so a
    /// `&fn(…)` local names a fn-ref slot and is callable.  Both indirect-call sites ask
    /// through this rather than each peeling for itself.
    pub(crate) fn fn_slot_type(tp: &Type) -> &Type {
        match tp {
            Type::RefVar(inner) => inner.base(),
            other => other.base(),
        }
    }

    /// Parse an assert or panic keyword call: `assert(expr, msg)` / `panic(msg)`.
    /// The opening `(` is consumed by the caller; this function parses args and `)`.
    pub(crate) fn parse_intrinsic_call(&mut self, val: &mut Value, name: &str) -> Type {
        let call_pos = *self.lexer.pos();
        let mut list = Vec::new();
        let mut types = Vec::new();
        if !self.lexer.has_token(")") {
            loop {
                let mut p = Value::Null;
                let t = self.expression(&mut p);
                types.push(t);
                list.push(p);
                if !self.lexer.has_token(",") {
                    break;
                }
            }
            self.lexer.token(")");
        }
        let ret = self.parse_call_diagnostic(val, name, &list, &types, &call_pos);
        // Plan-07 phase 1, step 1.13 — wrap intrinsic-keyword calls
        // (`assert(...)`, `panic(...)`) at the `(` token so runtime
        // failure inside `n_panic` / `n_assert` carries the call site
        // position into `state.source_spans`.  Mirrors the wrap in
        // `parse_call` for the regular fn-call dispatch path.
        if !self.first_pass && matches!(val, Value::Call(_, _) | Value::CallRef(_, _)) {
            let inner = std::mem::replace(val, Value::Null);
            *val = Value::with_span(call_pos, inner);
        }
        ret
    }

    /// Extract the assert condition expression from the source line.
    /// Reads the line at `pos.file:pos.line`, finds `assert(`, and extracts
    /// the text up to the matching `)`.
    fn extract_assert_expr(&self, pos: &crate::lexer::Position) -> String {
        let line = self.read_source_line(pos.file.as_str(), pos.line);
        // Find "assert(" and extract the condition
        if let Some(start) = line.find("assert(") {
            let after = start + 7; // skip "assert("
            let bytes = line.as_bytes();
            let mut depth = 1;
            let mut end = after;
            while end < bytes.len() && depth > 0 {
                match bytes[end] {
                    b'(' => depth += 1,
                    b')' => depth -= 1,
                    b'"' => {
                        // Skip string literals
                        end += 1;
                        while end < bytes.len() && bytes[end] != b'"' {
                            if bytes[end] == b'\\' {
                                end += 1;
                            }
                            end += 1;
                        }
                    }
                    _ => {}
                }
                if depth > 0 {
                    end += 1;
                }
            }
            // An assert whose `(` does not close on this line, or whose last string escape
            // ends it, leaves `end` past the line: the text is then the rest of the line.
            let expr = line[after..end.min(bytes.len())].trim();
            // If it contains a comma, only take up to the first top-level comma
            // (the rest is the user message argument).  A comma inside a string literal is
            // part of the condition.
            let mut comma_depth = 0;
            let mut in_string = false;
            let mut escaped = false;
            for (i, b) in expr.bytes().enumerate() {
                if in_string {
                    match b {
                        _ if escaped => escaped = false,
                        b'\\' => escaped = true,
                        b'"' => in_string = false,
                        _ => {}
                    }
                    continue;
                }
                match b {
                    b'"' => in_string = true,
                    b'(' | b'[' | b'{' => comma_depth += 1,
                    b')' | b']' | b'}' => comma_depth -= 1,
                    b',' if comma_depth == 0 => return expr[..i].trim().to_string(),
                    _ => {}
                }
            }
            expr.to_string()
        } else {
            "assert failure".to_string()
        }
    }

    /// Read a single source line: from the text this parse read, else from a file (or VirtFS
    /// under WASM).  The disk comes last because a name as short as `default/01_code.loft` is
    /// found from one working directory and not from another, and the C must not tell them apart.
    fn read_source_line(&self, file: &str, line: u32) -> String {
        if let Some(content) = self
            .lexer
            .source_text(file)
            .or_else(|| self.lexer.page_file(file))
        {
            return content
                .lines()
                .nth(line as usize - 1)
                .unwrap_or("")
                .to_string();
        }
        if let Ok(content) = crate::file_access::read_to_string(file) {
            content
                .lines()
                .nth(line as usize - 1)
                .unwrap_or("")
                .to_string()
        } else {
            String::new()
        }
    }

    // <call> ::= [ <expression> { ',' <expression> } ] ')'
    pub(crate) fn parse_call_diagnostic(
        &mut self,
        val: &mut Value,
        name: &str,
        list: &[Value],
        types: &[Type],
        call_pos: &Position,
    ) -> Type {
        if name == "assert" {
            let mut test = list[0].clone();
            // A CONDITION, not an ordinary argument — LOFT.md § Conversions names `assert`
            // beside `if` and `while` for the any-type coercion, and a plain `convert` left
            // a heap handle raw here: the interpreter accepted `assert(v)` while `--native`
            // refused to compile it (`(DbRef) as u8`), which is one program and two drivers
            // disagreeing about whether it is a program at all.
            self.convert_condition_at(&mut test, &types[0], "`assert`", Some(call_pos));
            let message = if list.len() > 1 {
                list[1].clone()
            } else {
                // Extract the assert expression from the source line.
                let expr = self.extract_assert_expr(call_pos);
                Value::str(&expr)
            };
            if self.first_pass {
                *val = Value::Null;
                return Type::Void;
            }
            // loft#1147 — the declared signature carries `file` / `line` and the doc says
            // *"do not pass them manually"*, which is right for a call in user code and
            // wrong for the one case that must: a stdlib FORWARDER (`assert_eq`) has
            // already been handed the caller's position and has to hand it on, or every
            // failure it reports names `01_code.loft` instead of the test.  When the two
            // are supplied they are honoured; the injection stays the default.
            let (a_file, a_line) = if list.len() >= 4 {
                (list[2].clone(), list[3].clone())
            } else {
                (
                    self.site_file(call_pos.file.as_str()),
                    Value::Int(call_pos.line as i32),
                )
            };
            let d_nr = self.data.def_nr("n_assert");
            // `@FR-E-Assert` (loft#2090) — the message is evaluated only when the assertion
            // fails (#873's promise).  A constant message costs nothing to build and keeps the one call; a
            // built one (`"element {i} is {x}"`) is formatted on the failing branch alone, and
            // the passing branch hands `n_assert` the condition's own text, which is what a
            // run that lists its passing assertions (the playground's `report_asserts`) shows.
            if matches!(message.unspan(), Value::Text(_)) {
                *val = Value::Call(d_nr, vec![test, message, a_file, a_line]);
            } else {
                let condition = Value::str(&self.extract_assert_expr(call_pos));
                let pass = Value::Call(
                    d_nr,
                    vec![
                        Value::Boolean(true),
                        condition,
                        a_file.clone(),
                        a_line.clone(),
                    ],
                );
                let fail = Value::Call(d_nr, vec![Value::Boolean(false), message, a_file, a_line]);
                // Inside a block: a bare statement `if` testing a local reads as an author's
                // GUARD of the read that bound it (`rewrite_defended_fault_sites`), and an
                // assert is not one — it must leave that read's fault report as it was.
                *val = v_block(vec![v_if(test, pass, fail)], Type::Void, "assert");
            }
            Type::Void
        } else if name == "panic" {
            let message = if list.is_empty() {
                Value::str("panic")
            } else {
                list[0].clone()
            };
            // Emitted on the first pass too: a `?? panic("…")` default is recognised by the
            // call it is, and a pass that left `Null` there typed the coalesce from a void
            // default instead (@PLN179 finding 019).
            let d_nr = self.data.def_nr("n_panic");
            *val = Value::Call(
                d_nr,
                vec![
                    message,
                    self.site_file(call_pos.file.as_str()),
                    Value::Int(call_pos.line as i32),
                ],
            );
            Type::Void
        } else {
            // log_info / log_warn / log_error / log_fatal
            let message = if list.is_empty() {
                Value::str("")
            } else {
                list[0].clone()
            };
            if self.first_pass {
                *val = Value::Null;
                return Type::Void;
            }
            let fn_name = format!("n_{name}");
            let d_nr = self.data.def_nr(&fn_name);
            *val = Value::Call(
                d_nr,
                vec![
                    message,
                    self.site_file(call_pos.file.as_str()),
                    Value::Int(call_pos.line as i32),
                ],
            );
            Type::Void
        }
    }

    /// `@FR-F-Std` (C23-R6) — the definition a name the source WROTE reaches: in the standard
    /// library any of its own, elsewhere the source's own and then the stdlib's `pub` items
    /// ([`crate::data::Data::written_nr`]).  The compiler's own lookups stay `def_nr`.
    pub(crate) fn written_def(&self, key: &str) -> u32 {
        if self.default {
            self.data.def_nr(key)
        } else {
            self.data.written_nr(key)
        }
    }

    /// `@FR-F-Std` — the free function `name` a call reaches: [`Self::written_def`] for a bare
    /// call (`source` is `u16::MAX`), that library's for a qualified one.  Asked of
    /// [`crate::data::Data::def_nr`], a private routine of the standard library answered before the
    /// program's own function (loft#3689).
    pub(crate) fn called_def(&self, source: u16, name: &str) -> u32 {
        let key = format!("n_{name}");
        if source == u16::MAX {
            self.written_def(&key)
        } else {
            self.data.source_nr(source, &key)
        }
    }

    /// Does a call of `name` reach a function outside the standard library by that name alone?
    fn names_program_fn(&self, source: u16, name: &str) -> bool {
        let d = self.called_def(source, name);
        d != u32::MAX
            && !crate::file_access::is_stdlib_source(self.data.def(d).position().file.as_str())
    }

    pub(crate) fn parse_call(
        &mut self,
        val: &mut Value,
        source: u16,
        name: &str,
        name_pos: &Position,
    ) -> Type {
        // loft#2409 — the arguments are read with expectations of their own; the caller's
        // (an `if` arm's, a return's) is what it was once the call is read.
        let ambient = self.expected.clone();
        let around = self.stands_in(IN_CALL);
        let t = self.parse_call_inner(val, source, name, name_pos);
        self.stands_again(around);
        self.expected = ambient;
        t
    }

    #[expect(
        clippy::too_many_lines,
        reason = "reads the arguments once and carries every fact noted about them to the dispatch"
    )]
    fn parse_call_inner(
        &mut self,
        val: &mut Value,
        source: u16,
        name: &str,
        name_pos: &Position,
    ) -> Type {
        let call_pos = *self.lexer.pos();
        let mut list = Vec::new();
        let mut types: Vec<Type> = Vec::new();
        let mut arg_pos: Vec<Position> = Vec::new();
        if self.lexer.has_token(")") {
            // `@FR-L-Fn` — a fn-ref captured from an enclosing scope is called through the one
            // home every other arity takes, which registers the capture and reads the value out
            // of the closure record; resolved here as a plain local it was `Unknown function`.
            if self
                .capture_context
                .iter()
                .any(|(n, t)| n == name && matches!(t.base(), Type::Function(..)))
                && let Some(tp) = self.try_fn_ref_call(val, name, &[], &[], &[], name_pos)
            {
                return tp;
            }
            // Check for zero-argument fn-ref call
            if self.vars.name_exists(VarName::written(name)) {
                let v_nr = self.vars.var(VarName::written(name));
                // Through the LINK as well as bare (`@FR-B-Ref-Uniform`).  A `&fn(…)` local
                // names a fn-ref slot and is callable; read bare this matched nothing and the
                // call fell through to `Unknown function`.
                let slot_tp = Self::fn_slot_type(self.vars.tp(v_nr)).clone();
                let through_link = matches!(self.vars.tp(v_nr), Type::RefVar(_));
                if let Type::Function(param_types, ret_type, _, consts) = slot_tp.clone()
                    && param_types.is_empty()
                {
                    // `@FR-B-Scope` is asked HERE because this site resolves the name itself
                    // rather than through the bare-name read that asks it.
                    if !self.first_pass {
                        self.check_block_scope(v_nr, name, name_pos);
                        if self.known_var_or_type(&Value::Var(v_nr), name_pos) {
                            return Type::Never;
                        }
                    }
                    // @PLN85 L1 — callee-attr-space deps must not leak into the
                    // caller (see `fnref_result_type`), and an index naming no visible
                    // argument names the closure this slot carries.
                    let ret_type = Box::new(Self::fnref_result_type(
                        self.fnref_slot_return(*ret_type, consts, &param_types),
                        &[],
                        Self::capturing_fnref_var(&self.vars, v_nr),
                    ));
                    // P227: a text-returning fn-ref call carries its target's `&text`
                    // work buffers at caller-function scope, because a `&text` is a
                    // pointer into the CALLER's frame — the callee cannot conjure one
                    // that outlives its own return.  The call site cannot know which
                    // function the slot holds, so it pushes what the widest candidate of
                    // this signature wants and `State::fn_call_ref` pops the excess once
                    // the target IS known (loft#1116).
                    let work_vars = self.fnref_text_buffer_vars(0, ret_type.as_ref());
                    if self.first_pass {
                        // Pass 1 answers the call's SHAPE too: the expression around it
                        // decides by it (a text `+=` folds into its target only while its
                        // first operand IS the target), and a decision that differs between
                        // the passes shifts every later work buffer's number (loft#662).
                        *val = Value::CallRef(v_nr, Vec::new());
                    } else {
                        self.var_usages(v_nr, true);
                        let mut args = vec![];
                        // inject work-buffer DbRef blocks before __closure (zero-param case).
                        // clear the work buffer before each call so loop iterations start fresh.
                        self.push_fnref_text_buffers(&mut args, &work_vars);
                        // closure is embedded in the 16-byte fn-ref slot; fn_call_ref
                        // pushes it automatically — no explicit injection needed here.
                        // mark captured vars as read at the call site
                        for &cv in &std::mem::take(&mut self.last_closure_captured_vars) {
                            self.var_usages(cv, true);
                        }
                        let call = if through_link {
                            self.call_through_fn_link(v_nr, &slot_tp, args, ret_type.as_ref())
                        } else {
                            Value::CallRef(v_nr, args)
                        };
                        *val = self.step_from_link_slot(call, ret_type.as_ref(), consts);
                    }
                    return *ret_type;
                }
                if matches!(slot_tp.base(), Type::Function(..))
                    && let Some(tp) = self.try_fn_ref_call(val, name, &[], &[], &[], name_pos)
                {
                    return tp;
                }
            }
            if self.first_pass {
                let mut def = std::mem::take(&mut self.call_def_name);
                def.clear();
                def.push_str("n_");
                def.push_str(name);
                let d = self.written_def(&def);
                self.last_forward_call = (d == u32::MAX).then(|| def.clone());
                self.last_forward_value = self.forward_value(d, &def);
                self.call_def_name = def;
            }
            self.written_call = true;
            return self.call(val, source, name, &list, &Vec::new(), &[], &[], name_pos);
        }
        // The callee as the call names it: a qualified `pkg::f(…)` is `pkg`'s `f`, not a
        // same-named function of the calling source.
        let fn_def_nr = if self.first_pass {
            None
        } else {
            let d_nr = self.called_def(source, name);
            (d_nr != u32::MAX).then_some(d_nr)
        };
        let mut arg_idx = 0usize;
        // @PLN187 — each positional argument's abstract alias, checked against the callee's
        // parameters once `dispatch_call` has chosen it.
        let mut arg_aliases: Vec<crate::data::AliasFact> = Vec::new();
        let mut named_facts: Vec<(String, crate::data::AliasFact)> = Vec::new();
        let mut named_args: Vec<(String, Value, Type)> = Vec::new();
        let mut in_named = false;
        let mut reduce_fwd_init: Option<String> = None;
        // `@FR-C-Var` — an argument may hold a call of its own, so the place is set per argument.
        let given_at = Self::call_at(&call_pos);
        loop {
            self.variant_answers.at = Some(given_at);
            // @F17 — collect named arguments (`name: expr`) at the call site
            // Check for named argument: `name: expr`
            if let Some(arg_name) = self.lexer.peek_named_arg() {
                in_named = true;
                self.lexer.has_identifier(); // consume name
                self.lexer.has_token(":"); // consume :
                // #432 — a named vector-literal argument (`f(v: [10, 255, 20])`)
                // builds at the parameter's element width too.  Map the name to its
                // parameter to seed the hint, then clear it after parsing.
                let hint_d_nr = self
                    .named_hint(source, name, types.len(), &named_args, &arg_name)
                    .unwrap_or_else(|| self.free_call_hint(source, name, &types));
                if hint_d_nr != u32::MAX {
                    for a in 0..self.data.attributes(hint_d_nr) {
                        if self.data.attr_name(hint_d_nr, a) == arg_name {
                            let expected = self.callee_param_hint(hint_d_nr, a, &types);
                            // loft#1067 — `takes(f: |x| { x * 2 })` names the same
                            // parameter the positional form does, so it must infer the
                            // same way; the spelling of the argument is not the axis.
                            if let Some(h) = self.argument_hint(expected) {
                                self.expected = h;
                            }
                            break;
                        }
                    }
                }
                let mut p = Value::Null;
                let opens = self.argument_opens();
                let t = self.expression(&mut p);
                self.note_given(given_at, usize::MAX, &arg_name, opens, &t);
                self.expected = Type::Unknown(0);
                let fact = std::mem::take(&mut self.operand_fact);
                if self.abstract_on() {
                    named_facts.push((arg_name.clone(), fact));
                }
                named_args.push((arg_name, p, t));
                // accept trailing comma on the last named arg.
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
            // The `⇐` push belongs to THIS argument. Whatever is still in the
            // channel is the ENCLOSING call's expectation, and a nested call must
            // not inherit it: in `take(build_one("arg"))` the string is
            // `build_one`'s `text` parameter, but the channel still held `take`'s
            // parameter type, so the literal was checked against the wrong one.
            // The hints below each set it when they apply; none of them cleared it
            // when they did not.
            self.expected = Type::Unknown(0);
            if let Some(d_nr) = fn_def_nr
                && arg_idx < self.data.attributes(d_nr)
            {
                let expected = self.data.attr_type(d_nr, arg_idx);
                if matches!(expected, Type::Function(..)) {
                    self.expected = expected;
                }
            }
            // Hint the expected enum so a bare value-position
            // variant argument (`f(Red)`) resolves against the parameter's enum.
            // Resolved on BOTH passes (unlike the pass-2-only `fn_def_nr` above):
            // on pass 1 the callee is already registered, and skipping the hint
            // there would let a bare variant become a stray placeholder var that
            // shadows the real variant on pass 2.
            if !in_named {
                // The parameter type this argument is checked against, from whichever
                // spelling of the callee is in scope: a NAMED function's attribute, or a
                // fn-ref VARIABLE's parameter list.  Both answer "the callee's parameter at
                // this position", and reading only the named one is why the whole chain
                // below was unreachable through a lambda — `axis(North)` resolved the bare
                // variant against `fn axis(d: D)` while `lam(North)` was refused for the
                // IDENTICAL declared parameter type, with a message whose cure ("give the
                // target an enum type") the target already satisfied (loft#1280).
                let hint_d_nr = self.free_call_hint(source, name, &types);
                let hinted = if hint_d_nr != u32::MAX && arg_idx < self.data.attributes(hint_d_nr) {
                    Some(self.callee_param_hint(hint_d_nr, arg_idx, &types))
                } else {
                    self.fnref_param_hint(name, arg_idx)
                };
                // Every spelling of an argument position pushes the same shapes
                // (`argument_hint`): a `fn(…)` for a short lambda, an enum for a bare variant,
                // a collection for a bare literal's element type (#432), a format string's
                // target (@PLN124), and a tuple's member types — on BOTH passes, because a bare variant
                // seeded on one pass only becomes a stray placeholder on the other.
                if let Some(expected) = hinted
                    && let Some(h) = self.argument_hint(expected)
                {
                    self.expected = h;
                }
            }
            // for map/filter/reduce, infer lambda hint from the vector
            // element type so that short-form |x| lambdas can infer types.
            // Hint from the receiver's BASE, so a `vector<T>?` seeds the lambda exactly as its
            // dense twin does.  The call is still REFUSED below — `map` does not unwrap a
            // nullable receiver any more than `for` iterates one — but the refusal is the only
            // thing the author should hear.  Read through the `?`, `map(v, |e| e.x)` on a
            // `vector<It>?` had nothing to seed `e` with and reported three errors about the
            // LAMBDA before the one about the receiver: *"Cannot infer type for lambda
            // parameter 'e'"*, *"Unknown variable 'e'"*, *"Field of unknown variable"*, and only
            // then *"map: first argument must be a vector"*.  The author was sent to annotate a
            // parameter the dense spelling infers fine (loft#1453).
            // A program definition of the name steers the argument where it has a `fn(…)`
            // parameter here.  Where it has none — it takes another arity, or another type at
            // this position — and the argument IS a lambda, the program's definition cannot be
            // what the call reaches with it, so the builtin's hint stands: withholding it
            // refused `count_if(v, |x| …)` beside an unrelated three-parameter `count_if`.
            let lambda_unsteered = fn_def_nr.is_none()
                || (!Self::seeds_lambda_hint(&self.expected)
                    && (self.lexer.peek_token("|") || self.lexer.peek_token("||")));
            if lambda_unsteered
                && let Some(receiver) = list.first()
                && let Some(h) = self.special_form_callback_hint(name, arg_idx, &types, receiver)
            {
                self.expected = h;
            }
            let mut p = Value::Null;
            // Capture each argument's start so a later type-mismatch diagnostic
            // (in `process_call_args`) points the caret at the argument, not at
            // the cursor drifted to `)` / `,`.
            self.state_trace("arg");
            arg_pos.push(*self.lexer.peek_pos());
            // `@FR-T-Ref-Rep` — a record-backed `&(…)` parameter names its argument's record, so a
            // struct field of tuple type is read with its address.
            let prev_place = self.tuple_place_wanted;
            self.tuple_place_wanted = fn_def_nr.is_some_and(|d| {
                arg_idx < self.data.attributes(d)
                    && matches!(self.data.attr_type(d, arg_idx).base(), Type::RefVar(inner)
                        if matches!(inner.base(), Type::Reference(t, _)
                            if self.data.def(*t).name().starts_with("__tuple<")))
            });
            self.prepare_lambda_argument(name, arg_idx, &arg_aliases); // @PLN187
            // `@FR-Disp-Hint` — an argument a set's definitions do not hint is parsed knowing
            // which set it is for, so an untyped lambda in it is refused naming them.
            self.unhinted_set = if self.first_pass
                || fn_def_nr.is_some()
                || self.free_call_hint(source, name, &types) != u32::MAX
            {
                None
            } else {
                self.unhinted_set_names(name, types.first())
            };
            let prev_fwd_init = std::mem::replace(
                &mut self.pending_reduce_fwd_init,
                if self.first_pass && name == "reduce" && arg_idx == 2 {
                    reduce_fwd_init.take()
                } else {
                    None
                },
            );
            let opens = self.argument_opens();
            let mut t = self.expression(&mut p);
            self.note_given(given_at, arg_idx, "", opens, &t);
            self.pending_reduce_fwd_init = prev_fwd_init;
            if self.first_pass && name == "reduce" && arg_idx == 1 && t.is_unknown() {
                reduce_fwd_init = self.last_forward_call.take();
            }
            self.unhinted_set = None;
            self.tuple_place_wanted = prev_place;
            // A member of a call result handed on as an argument is read where it lives
            // (`call_member_view`): the argument binds without copying, so the copy the terminal
            // projection made would be a structure nobody wrote.
            if let Value::Block(bl) = p.unspan()
                && bl.name == "inline ref copy"
                && let Some(Value::Call(_, cargs)) = bl.operators.get(2).map(Value::unspan)
                && let Some(src) = cargs.first().cloned()
                && let Type::Reference(d_nr, _) = *t.base()
                && let Some((viewed, view_tp)) = self.call_member_view(&src, d_nr)
            {
                p = viewed;
                t = view_tp;
            }
            self.expected = Type::Unknown(0);
            let fact = std::mem::take(&mut self.operand_fact);
            if self.abstract_on() {
                arg_aliases.push(fact);
            }
            types.push(t);
            list.push(p);
            arg_idx += 1;
            // accept trailing comma on the last positional arg —
            // matching the struct-enum field list and enum variant list.
            if !self.lexer.has_token(",") || self.lexer.peek_token(")") {
                break;
            }
        }
        self.lexer.token(")");
        // `@FR-T-Ref-Rep` — a tuple LOCAL handed to a callee pass 1 cannot see yet; whether its
        // parameter is a record-backed `&(…)` is judged between the passes
        // (`record_forward_ref_tuple_links`).  A call to an unknown name leaves no IR to walk.
        if self.first_pass {
            for (i, arg) in list.iter().enumerate() {
                if let Value::Var(v) = arg.unspan()
                    && !self.vars.is_argument(*v)
                    && matches!(self.vars.tp(*v).base(), Type::Tuple(_))
                {
                    self.pending_tuple_args.push((
                        self.context,
                        format!("n_{name}"),
                        i,
                        self.vars.name(*v).to_string(),
                    ));
                }
            }
        }
        self.last_called = u32::MAX;
        // The callee a pass-1 call names before it is dispatched: `u32::MAX` for a name no
        // definition holds yet (`note_unsettled_call` reads it with the call's result).
        let mut named = u32::MAX;
        if self.first_pass {
            // The definition name is built in a reused buffer: a call to a declared function, the
            // common case, allocates nothing here (the front-end allocation pins).
            let mut def = std::mem::take(&mut self.call_def_name);
            def.clear();
            def.push_str("n_");
            def.push_str(name);
            named = self.written_def(&def);
            self.last_forward_call = (named == u32::MAX).then(|| def.clone());
            self.last_forward_value = self.forward_value(named, &def);
            self.call_def_name = def;
        }
        // The untyped lambda refused above is the whole answer (`@FR-Disp-Hint`).
        if std::mem::take(&mut self.unhinted_set_refused) {
            return Type::Never;
        }
        let ret = self.dispatch_call(
            val,
            source,
            name,
            &list,
            &types,
            &named_args,
            &call_pos,
            &arg_pos,
            name_pos,
        );
        if self.first_pass {
            self.note_unsettled_call(named, &list, &types, &ret);
        }
        self.recall_vector_builtin(name, arg_aliases.first());
        self.check_call_arguments(name, val, &arg_aliases, &named_facts);
        if matches!(name, "sort" | "sort_by")
            && let Some(list) = types.first()
        {
            self.refile_after_sort(val, list);
        }
        // Plan-07 phase 1, step 1.13 — wrap user-typed Call / CallRef
        // at the `(` token position so runtime errors inside the call
        // (panic, divide-by-zero in callee, etc.) can be reported with
        // the call site's source location.  Skip on first pass and skip
        // when dispatch left val unchanged (e.g. early-return paths).
        if !self.first_pass && matches!(val, Value::Call(_, _) | Value::CallRef(_, _)) {
            let inner = std::mem::replace(val, Value::Null);
            *val = Value::with_span(call_pos, inner);
        }
        ret
    }

    /// loft#757 — `store_persist_copy(x, path)` writes the whole STORE `x` lives in,
    /// not `x`.  A keyed collection reached through a struct FIELD shares its struct's
    /// store, so copying it writes a file rooted at that struct, holding the struct and
    /// every sibling collection — and the file then refuses to load into a bare
    /// collection of the same type, which is how every other tool in a pipeline reads it.
    ///
    /// Measured: `struct Wrap { recs: hash<Rec[k]>, other: hash<Oth[j]> }` written via
    /// `w.recs` names `Rec`, `Oth` AND `Wrap` in its sidecar; a bare `hash<Rec[k]>`
    /// local names only `Rec`.  The records are never damaged and a program that loads
    /// through the same container reads its own output perfectly, so nothing surfaces
    /// until a DIFFERENT program loads the file.
    ///
    /// ADVICE, not a warning: writing a field is CORRECT for a program that also loads
    /// through that container.  What goes wrong is a SECOND program loading the same
    /// collection type as a bare local, and no compile-time check can see that program.
    fn check_persist_copy_root(&mut self, name: &str, list: &[Value], arg_pos: &[Position]) {
        if self.first_pass || name != "store_persist_copy" {
            return;
        }
        // A root local reads as `Var`; anything reached THROUGH something else — a
        // field read, an index — is a call to a getter op, and that is exactly the
        // shape whose store belongs to the container rather than to the collection.
        let Some(arg) = list.first() else { return };
        if matches!(arg.unspan(), Value::Var(_)) {
            return;
        }
        let Some(pos) = arg_pos.first().copied() else {
            return;
        };
        diagnostic_at!(
            self.lexer,
            &pos,
            Level::Advice,
            code = "persist-through-field",
            "store_persist_copy writes the whole store this collection lives in, and a \
             collection reached through a field shares its container's store — so the file \
             is written for the container (with every sibling collection in it) and will \
             not load back into a bare collection of this type"
        );
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: "copy a local of the collection\'s own type".to_string(),
            condition: Some("another program loads this file — it is fine as-is when the same container reads it back".to_string()),
            edit: None,
            concept: "store image",
            concept_ref: "@F40",
        });
    }

    /// The store row of a value `deliver`, `expose` or `release` names, told where it has none: the
    /// host reads the bytes of a record or a collection in place, and a number, a text or an
    /// absent value has no such place (loft#3452).
    pub(crate) fn handed_row(&mut self, name: &str, tp: &Type, at: &Position) -> Option<u16> {
        let held = tp.peel_link();
        // `peel_link` reads through a `?`, so whether the value may be absent is asked of `tp`.
        if tp.link_nullable() {
            let given = tp.source_name(&self.data);
            diagnostic_at!(
                self.lexer,
                at,
                Level::Error,
                "`{name}` takes a value that is there, and this `{given}` may be null — test it first, or read it with `!`"
            );
            return None;
        }
        let given = held.source_name(&self.data);
        if !matches!(
            held,
            Type::Reference(..) | Type::Enum(_, true, _) | Type::Vector(..)
        ) && !crate::parser::vectors::is_keyed(held)
        {
            diagnostic_at!(
                self.lexer,
                at,
                Level::Error,
                "`{name}` takes a record or a collection, and a `{given}` is neither — put it in a record"
            );
            return None;
        }
        Some(self.get_type(&held.clone()))
    }

    /// @PLN196 — a call that hands a value to a store file or to the next build: its type
    /// outlives this program, so its layout changes must convert (`Data::surviving`).
    fn note_store_handoff(&mut self, name: &str, types: &[Type]) {
        if self.first_pass
            || self.default
            || !(name.starts_with("store_load")
                || name.starts_with("store_persist")
                || name == "swap_world")
        {
            return;
        }
        if let Some(t) = types.first() {
            self.store_handoffs.push(t.clone());
        }
    }

    /// `@FR-I-Cursor` — one step of the generator `list[0]` (its type `types[0]`): the advance
    /// `g#next` lowers to, and `next(g)` (refused, still lowered).  `None` when the value is no
    /// generator.
    pub(crate) fn generator_step(
        &mut self,
        val: &mut Value,
        list: &[Value],
        types: &[Type],
    ) -> Option<Type> {
        // CO1.6a: next(gen) — advance a coroutine iterator.
        // Encode value_size as second parameter so codegen can emit it.
        // Same encoding as the for-loop's `iterator()` path
        // in `parser/collections.rs`: high byte = channel tag
        // (1 = unified `next_into` for tuple yields).  Without this,
        // manual `next()` on `iterator<(integer, integer)>` routes
        // through the legacy text channel (size 16 ≡ `&str`) and
        // returns a `String` where Rust expected a tuple.
        // A nullable handle is one too — an element read with a computed index
        // (`next(tasks[i])`, loft#1585) — and a null one advances to done.
        if let Type::Iterator(inner, ..) = types[0].peel_link().base() {
            let yield_tp = (**inner).clone();
            let op = self.data.def_nr("OpCoroutineNext");
            let mut args = list.to_vec();
            args.extend(self.step_operands(&yield_tp));
            // A TUPLE has no null of its own: an exhausted advance answers a present
            // tuple whose every member is null — what a missed read of a tuple answers
            // (`v[i]` past the end, `@FR-T-Absent`).  The channel cannot say so (the
            // interpreter's null is chosen by byte size, and an `(integer, integer)` is
            // a `Str`'s), so the advance is followed by the generator's own state: the
            // handle is bound once, and an advance that found it done is replaced.
            if let Type::Tuple(members) = yield_tp.base()
                && !members.is_empty()
                && !args.is_empty()
            {
                let members = members.clone();
                let handle_tp = types[0].peel_link().clone();
                let handle = self.create_unique("next_gen", &handle_tp);
                self.vars.defined(handle);
                // A view of the caller's handle: advancing it must not release it.
                self.vars.set_skip_free(handle);
                let got = self.create_unique("next_val", &yield_tp);
                self.vars.defined(got);
                // A pass-through: the tuple is handed to whoever binds this `next()`
                // (`@FR-G-Own`), so this temporary releases nothing it holds.
                self.vars.set_skip_free(got);
                let source = std::mem::replace(&mut args[0], Value::Var(handle));
                let done = self.cl("OpCoroutineExhausted", &[Value::Var(handle)]);
                let nulls = Value::Tuple(members.iter().map(|m| self.null_value(m)).collect());
                *val = v_block(
                    vec![
                        v_set(handle, source),
                        v_set(got, Value::Call(op, args)),
                        v_if(done, nulls, Value::Var(got)),
                    ],
                    yield_tp.clone(),
                    "next_tuple",
                );
                self.expr_not_null = false;
                return Some(yield_tp);
            }
            *val = Value::Call(op, args);
            // The advance answers null once the generator is done, whatever the
            // argument was: a handle read out of a field (`next(t.g)`, loft#1585) must
            // not leave that field's not-null mark for a `??` to call redundant.
            self.expr_not_null = false;
            return Some(yield_tp);
        }
        None
    }

    /// [`Self::dispatch_call_inner`], and what a call lowered in place became: a statement that is
    /// only `v.map(…)` drops that call's answer (`@FR-F-Unread`), and nothing in the code says so.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn dispatch_call(
        &mut self,
        val: &mut Value,
        source: u16,
        name: &str,
        list: &[Value],
        types: &[Type],
        named_args: &[(String, Value, Type)],
        call_pos: &Position,
        arg_pos: &[Position],
        name_pos: &Position,
    ) -> Type {
        let t = self.dispatch_call_inner(
            val, source, name, list, types, named_args, call_pos, arg_pos, name_pos,
        );
        if !self.first_pass && !self.default && !matches!(t, Type::Void | Type::Never) {
            self.lowered_call = match val.unspan() {
                Value::Call(d, _) if !self.data.def(*d).name().starts_with("Op") => None,
                Value::CallRef(..) => None,
                made => Some((name.to_string(), made.clone())),
            };
        }
        t
    }

    /// Dispatch a parsed call to the appropriate handler: diagnostics, special
    /// forms (`map/filter/reduce/sort/parallel_for`), fn-ref calls, or normal calls.
    #[allow(clippy::too_many_arguments)]
    #[expect(
        clippy::too_many_lines,
        reason = "one list of the call names with a lowering of their own, tried in order before a normal call"
    )]
    fn dispatch_call_inner(
        &mut self,
        val: &mut Value,
        source: u16,
        name: &str,
        list: &[Value],
        types: &[Type],
        named_args: &[(String, Value, Type)],
        call_pos: &Position,
        arg_pos: &[Position],
        name_pos: &Position,
    ) -> Type {
        // Every special case below is the compiler's own lowering of a call NAME, and it is a
        // candidate of last resort: taken only when no definition the program declares takes
        // these argument types (`program_definition_applies`).  A program's `sort(r: Roster)`
        // is what `sort(r)` reaches, and `sort(v)` over a vector still takes the lowering.
        // Pass 1 cannot see a definition below the call yet, so there the file's own
        // declarations defer the special form to pass 2, as any later definition is deferred.
        let special = if self.program_definition_applies(source, name, types)
            // (`types` are those given by place: no built-in form takes an argument by its name.)
            || (!named_args.is_empty() && self.names_program_fn(source, name))
            || (self.first_pass && self.file_has_pending_fn(name))
        {
            ""
        } else {
            name
        };
        if matches!(
            special,
            "assert" | "panic" | "log_info" | "log_warn" | "log_error" | "log_fatal"
        ) {
            return self.parse_call_diagnostic(val, name, list, types, call_pos);
        }
        // `@FR-Slice-Value` — the collection a built-in walks (`map`, `filter`, `reduce`,
        // `par_fold`, `parallel_for`) is a vector-typed position: a vector slice there
        // (`map(v[1..3], f)`) is the fresh vector a bind makes of it (`iterator_as_vector`, the
        // one home), where each lowering refused it as "first argument must be a vector".
        let mut slice_list;
        let mut slice_types;
        let (list, types) = if matches!(
            special,
            "map" | "filter" | "reduce" | "par_fold" | "parallel_for"
        ) && let Some(first) = types.first()
            && let Type::Iterator(elm, ..) = first.base()
            && list.first().is_some_and(Self::slice_shaped)
        {
            slice_list = list.to_vec();
            slice_types = types.to_vec();
            let want = Type::Vector(elm.clone(), crate::data::Deps::none());
            if let Some(vec_tp) = self.iterator_as_vector(&mut slice_list[0], &types[0], &want) {
                slice_types[0] = vec_tp;
            }
            (&slice_list[..], &slice_types[..])
        } else {
            (list, types)
        };
        // `@FR-I-Map`, `@FR-I-Filter` (@C212) — over a CURSOR the two answer a cursor: the call
        // reaches the standard library's generator (`05_coroutine.loft`) as any call does, and
        // the lowering below, which builds a vector, is for a vector or a keyed collection.  A
        // slice was made a vector above, so what is left as `iterator<T>` here is a cursor.
        // `@FR-I-Reduce` (@C212) — a fold over the chain a `map` or `filter` just collected
        // walks the chain's cursor, as a `for` over it does: no vector stands between the
        // stages and the fold, whatever kind of function folds.
        let chain_list;
        let chain_types;
        let (list, types) = if special == "reduce"
            && !self.first_pass
            && list.len() == 3
            && types.len() == 3
            && let Some((cursor, cursor_tp)) = self.collected_cursor(&list[0])
        {
            chain_list = [cursor, list[1].clone(), list[2].clone()];
            chain_types = [cursor_tp, types[1].clone(), types[2].clone()];
            (&chain_list[..], &chain_types[..])
        } else {
            (list, types)
        };
        if !self.first_pass
            && list.len() == 2
            && matches!(types[1].peel_link().base(), Type::Function(..))
            && let Some(taker) = ["map", "filter"].into_iter().find(|n| *n == special)
        {
            let at = arg_pos.get(1).copied().unwrap_or(*self.lexer.pos());
            self.chain_callbacks.push((at, taker, list[1].clone()));
        }
        let special = if matches!(special, "map" | "filter")
            && types
                .first()
                .is_some_and(|t| matches!(t.peel_link(), Type::Iterator(..)))
        {
            ""
        } else {
            special
        };
        self.check_persist_copy_root(name, list, arg_pos);
        self.note_store_handoff(name, types);
        if matches!(
            special,
            "map" | "filter" | "reduce" | "any" | "all" | "count_if"
        ) {
            self.open_calls = self.open_calls.saturating_add(1);
        }
        match special {
            // @PLN105 — `deliver(tag, value)` hands the host the value's descriptor, `expose`
            // hands it for longer and `release` takes it back: each lowers to its operator with
            // the row of the value's static type.  The value is passed by VALUE (its code), so
            // one body serves both backends.
            "deliver" | "expose" | "release" if types.len() == 2 => {
                self.state_route(if name == "deliver" {
                    "call:deliver"
                } else {
                    "call:expose"
                });
                if name == "deliver" {
                    self.state_route("call:assert");
                }
                if self.first_pass {
                    return Type::Void;
                }
                if !matches!(types[0].peel_link().base(), Type::Integer(_)) {
                    let given = types[0].source_name(&self.data);
                    diagnostic_at!(
                        self.lexer,
                        &arg_pos.first().copied().unwrap_or(*self.lexer.pos()),
                        Level::Error,
                        "the tag of `{name}` is an integer, not `{given}`"
                    );
                    return Type::Void;
                }
                let op = self.data.def_nr(match name {
                    "deliver" => "OpDeliver",
                    "expose" => "OpExpose",
                    _ => "OpRelease",
                });
                let mut args = list[..2].to_vec();
                if self.data.mentions_type_var(&types[1]) {
                    args.push(Value::Int(Self::HANDED_PENDING));
                    args.push(Self::pending_type(&types[1]));
                } else {
                    let at = arg_pos.get(1).copied().unwrap_or(*self.lexer.pos());
                    let Some(row) = self.handed_row(name, &types[1], &at) else {
                        return Type::Void;
                    };
                    args.push(Value::Int(i32::from(row)));
                }
                *val = Value::Call(op, args);
                return Type::Void;
            }
            // @PLN127 arc B — `type_of(x)`: the declared shape of x's TYPE.
            //
            // The id is resolved HERE, so it is a parse-time constant on both
            // backends — the same mechanism `to_json` uses, and the reason the
            // answer needs no runtime name lookup (which `--native` could not
            // give, since it REPLAYS the type table rather than minting it).
            //
            // The argument is not evaluated. Nothing about the answer depends on
            // the value, and evaluating it would mean discarding a result — the
            // one operation loft's ownership model gets wrong most easily. The
            // contract is C's `sizeof`, and it is stated in the doc comment.
            "type_of" if types.len() == 1 => {
                self.state_route("call:type_of");
                if self.first_pass {
                    // First pass still needs the RESULT type, so an enclosing
                    // `t = type_of(v)` infers `TypeInfo` on both passes and the
                    // name-keyed variable tables do not shift underneath.
                    let ti = self.data.def_nr("TypeInfo");
                    return if ti == u32::MAX {
                        Type::Unknown(0)
                    } else {
                        Type::Reference(ti, crate::data::Deps::none())
                    };
                }
                // `get_type` answers the STORAGE type, which is right for its own
                // callers and wrong here for two scalars: a character is stored as
                // an integer, and a boolean has no entry at all. Reflection must
                // answer what the author DECLARED where the descriptor can express
                // it, so those two are named directly; everything else keeps the one
                // derivation, because a second one would be a second thing to drift.
                let d_nr = self.data.def_nr("n_reflect_type");
                let ti = self.data.def_nr("TypeInfo");
                if d_nr == u32::MAX || ti == u32::MAX {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "type_of is unavailable — default/07_reflect.loft did not load"
                    );
                    return Type::Unknown(0);
                }
                if self.data.mentions_type_var(&types[0]) {
                    *val = Value::Call(
                        d_nr,
                        vec![
                            Value::Int(Self::REFLECT_TYPE_PENDING),
                            list[0].clone(),
                            Self::pending_type(&types[0]),
                        ],
                    );
                    return Type::Reference(ti, crate::data::Deps::none());
                }
                let kt = self.reflect_type_id(&types[0]);
                *val = Value::Call(d_nr, vec![Value::Int(i32::from(kt))]);
                return Type::Reference(ti, crate::data::Deps::none());
            }
            // @PLN23 S5 — `field_value(x, position)`: the VALUE half of
            // reflection, and the other half of the same parse-time trick.
            //
            // The type id is resolved HERE for the reason `type_of` resolves it
            // here: `--native` REPLAYS the type table rather than minting it, so
            // a runtime name lookup would have nothing to answer from. Unlike
            // `type_of`, the argument IS evaluated — the value is what is being
            // read.
            "field_value" if types.len() == 2 => {
                self.state_route("call:field_value");
                let fv = self.data.def_nr("ValueInfo");
                // Every refusal below still answers `ValueInfo`. The error is
                // already reported, and handing back `Unknown` would cascade a
                // second, misleading complaint about the enclosing variable
                // changing type — which buries the one that says what to fix.
                let answer = if fv == u32::MAX {
                    Type::Unknown(0)
                } else {
                    Type::Reference(fv, crate::data::Deps::none())
                };
                if self.first_pass {
                    // First pass needs the RESULT type so an enclosing
                    // `v = field_value(row, p)` infers `ValueInfo` on both
                    // passes and the name-keyed variable tables do not shift
                    // underneath — the same reason `type_of` does this.
                    return answer;
                }
                // Only a record (or a type variable / open generic instance that may specialise
                // to a record under `@FR-G-Mono`) has fields to read. Refusing non-record types
                // here beats answering `OtherKind` at run time; for a type variable, the check is
                // repeated per monomorph in `resolve_pending_reflection`.
                if !matches!(types[0].peel_link(), Type::Reference(_, _)) {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "field_value needs a record — {} has no fields to read",
                        types[0].source_name(&self.data)
                    );
                    return answer;
                }
                // @PLN23 S7b — a PATH reads through inline records, and it is
                // the same operation at a greater depth rather than a second
                // one: a one-element path answers what the bare position does.
                // So the two share a name and the argument's type picks the
                // lowering, which is the same decision `types.len()` already
                // makes one line up.
                let path_stride: u8 = match &types[1] {
                    Type::Vector(elm, _)
                        if matches!(elm.base(), Type::Integer(_) | Type::Unknown(_)) =>
                    {
                        crate::data::Data::narrow_vector_element(elm).map_or(8, |(_, _, w)| w)
                    }
                    _ => 0,
                };
                let path_form = path_stride != 0;
                if !path_form && !matches!(types[1], Type::Integer(_)) {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "field_value takes a position or a path of positions — {} is neither",
                        types[1].source_name(&self.data)
                    );
                    return answer;
                }
                let fname = if path_form {
                    "n_reflect_field_path"
                } else {
                    "n_reflect_field"
                };
                let d_nr = self.data.def_nr(fname);
                if d_nr == u32::MAX || fv == u32::MAX {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "field_value is unavailable — default/07_reflect.loft did not load"
                    );
                    return answer;
                }
                let stride_bits = if path_form {
                    i32::from(path_stride) << 16
                } else {
                    0
                };
                if self.data.mentions_type_var(&types[0]) {
                    *val = Value::Call(
                        d_nr,
                        vec![
                            list[0].clone(),
                            list[1].clone(),
                            Value::Int(Self::REFLECT_FIELD_PENDING),
                            Value::Int(i32::from(path_stride)),
                            Self::pending_type(&types[0]),
                        ],
                    );
                    return Type::Reference(fv, crate::data::Deps::none());
                }
                let kt = self.get_type(&types[0].peel_link().clone());
                *val = Value::Call(
                    d_nr,
                    vec![
                        list[0].clone(),
                        list[1].clone(),
                        Value::Int(stride_bits | i32::from(kt)),
                    ],
                );
                return Type::Reference(fv, crate::data::Deps::none());
            }
            "parallel_for" => return self.parse_parallel_for(val, list, types),
            "par_fold" => return self.parse_par_fold(val, list, types),
            "map" => return self.parse_map(val, list, types),
            "filter" => return self.parse_filter(val, list, types),
            "reduce" if self.reduce_is_special(source, list, types) => {
                return self.parse_reduce(val, list, types);
            }
            "sort" if self.sort_is_special(source, types) => {
                self.note_list_write("sort", list, types);
                return self.parse_sort(val, list, types);
            }
            "clear"
                if types.len() == 1
                    && matches!(types[0].peel_link().base(), Type::Vector(_, _))
                    && let Some(ops) = self.vector_clear_lowering(&list[0], &types[0]) =>
            {
                self.state_route("call:clear");
                self.note_list_write("clear", list, types);
                *val = Value::Insert(ops);
                return Type::Void;
            }
            "insert" => {
                self.note_list_write("insert", list, types);
                return self.parse_insert(val, list, types, arg_pos);
            }
            "reverse" => {
                self.note_list_write("reverse", list, types);
                return self.parse_reverse(val, list, types);
            }
            "reserve" => return self.parse_reserve(val, list, types),
            "any" => return self.parse_any(val, list, types),
            "all" => return self.parse_all(val, list, types),
            "count_if" => return self.parse_count_if(val, list, types),
            "next" if types.len() == 1 => {
                self.state_route("call:next");
                // `@FR-I-Cursor` (C23-R9) — the step a program writes is `g#next`; `next(g)` is
                // refused and still lowered, so the refusal is all that is said.
                if let Some(tp) = self.generator_step(val, list, types) {
                    self.refuse_step_by_name(&list[0], name_pos, false);
                    return tp;
                }
                if self.first_pass {
                    return Type::Unknown(0);
                }
            }
            // A nullable iterator is one too: a null handle answers true (`coroutine_exhausted`).
            // `@FR-I-Peek` — `peek(c)`: the item the next step gives, left in the cursor.  A
            // record or vector it answers is a view of the one the cursor keeps (the step that takes it
            // hands it over); a text is a copy.
            "peek"
                if types.len() == 1
                    && matches!(types[0].peel_link().base(), Type::Iterator(..)) =>
            {
                let Type::Iterator(inner, ..) = types[0].peel_link().base() else {
                    return Type::Unknown(0);
                };
                let yield_tp = (**inner).clone();
                if matches!(yield_tp.base(), Type::Tuple(_)) {
                    if !self.first_pass {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "`peek` shows the end as null, and a tuple has no null of its own — \
                             step with `next` and keep what it gave"
                        );
                    }
                    return yield_tp;
                }
                let mut look = vec![list[0].clone()];
                look.extend(self.step_operands(&yield_tp));
                *val = Value::Call(self.data.def_nr("OpCursorPeek"), look);
                // Null at the end, whatever the place that holds the cursor is (`generator_step`).
                self.expr_not_null = false;
                // Whatever place holds the cursor — a variable, a field, an element — the item
                // is its, and is released with it.
                return match crate::use_analysis::place_root(&list[0], &self.data) {
                    Some(v) if crate::coroutine_layout::yield_handed_over(&yield_tp) => {
                        yield_tp.depending(v)
                    }
                    _ => yield_tp,
                };
            }
            "exhausted"
                if types.len() == 1
                    && matches!(types[0].peel_link().base(), Type::Iterator(..)) =>
            {
                self.state_route("call:exhausted");
                // CO1.3c: exhausted(gen) on a coroutine iterator.
                let op = self.data.def_nr("OpCoroutineExhausted");
                *val = Value::Call(op, list.to_vec());
                return Type::Boolean;
            }
            // `type_name(x)` / `typedef(x)` reach here only when the program declares a function
            // of that name (`parse_variable` then parses an ordinary call) and none of its
            // definitions takes `x`: the special form answers for the argument's type, as it
            // does when nothing is declared.  The argument is not evaluated — `type_of`'s rule.
            "type_name" if types.len() == 1 => {
                self.state_route("call:type_name");
                if !self.first_pass {
                    *val = self.type_name_value(&types[0]);
                }
                return Type::Text(Deps::none());
            }
            "typedef" if types.len() == 1 => {
                self.state_route("call:typedef");
                let tp = self.data.def(self.data.type_def_nr(&types[0])).known_type();
                *val = Value::Int(i32::from(tp));
                return Type::Integer(IntegerSpec {
                    min: 0,
                    max: 65536,
                    not_null: false,
                    forced_size: None,
                });
            }
            _ => {}
        }
        // loft#1147 — `assert_eq` / `assert_ne` take the CALLER's position, exactly as
        // `assert` does and for the same reason: a failure that names `01_code.loft` names
        // the forwarder rather than the test that broke.  Unlike `assert` they are NOT
        // rewritten here — they are ordinary generic loft functions whose bodies live in the
        // stdlib, and their bound is what makes them work on any type — so this supplies the
        // two position arguments and nothing else.  The label is optional: with two
        // arguments the message is the two values alone, which a source position already
        // qualifies.
        if matches!(name, "assert_eq" | "assert_ne")
            && (list.len() == 2 || list.len() == 3)
            && named_args.is_empty()
            // `n_`-prefixed: user-level functions live under that namespace (CODE.md), and
            // the bare name resolves to nothing.  The guard keeps a project that has not
            // loaded the stdlib — or one defining its own two-argument `assert_eq` — on the
            // ordinary call path instead of being handed arguments its signature lacks.
            && self.data.def_nr(&format!("n_{name}")) != u32::MAX
        {
            let mut args = list.to_vec();
            let mut tps = types.to_vec();
            if args.len() == 2 {
                args.push(Value::str(""));
                tps.push(Type::Text(Deps::none()));
            }
            args.push(self.site_file(call_pos.file.as_str()));
            tps.push(Type::Text(Deps::none()));
            args.push(Value::Int(call_pos.line as i32));
            tps.push(Type::Integer(IntegerSpec::wide()));
            self.written_call = true;
            return self.call(
                val, source, name, &args, &tps, named_args, arg_pos, name_pos,
            );
        }
        if let Some(tp) = self.try_fn_ref_call(val, name, list, types, arg_pos, name_pos) {
            return tp;
        }
        self.written_call = true;
        self.call(
            val, source, name, list, types, named_args, arg_pos, name_pos,
        )
    }

    /// The parameter type at `arg_idx` when `name` is a fn-ref in scope — a local of
    /// `Type::Function`, or one this lambda can capture from the enclosing scope.
    ///
    /// The `⇐` expected-type channel's argument push reads a NAMED function's attribute, and
    /// a lambda has no `n_<name>` definition to read.  Its declared parameter list says the
    /// same thing, so this is the second spelling of one question rather than a second
    /// question (loft#1280).
    fn fnref_param_hint(&self, name: &str, arg_idx: usize) -> Option<Type> {
        let v_nr = self.vars.var(VarName::written(name));
        let tp = if v_nr == u16::MAX {
            // A fn-ref reached only through the capture context — the same lookup
            // `try_fn_ref_call` makes before the variable exists in this scope.
            self.capture_context
                .iter()
                .find(|(n, t)| n == name && matches!(t, Type::Function(..)))
                .map(|(_, t)| t.clone())?
        } else {
            self.vars.tp(v_nr).clone()
        };
        match tp.base() {
            Type::Function(params, ..) => params.get(arg_idx).cloned(),
            _ => None,
        }
    }

    /// Try to dispatch as a call through a function-reference variable.
    /// Returns `Some(return_type)` if `name` is a fn-ref variable, `None` otherwise.
    #[expect(
        clippy::too_many_lines,
        reason = "finds the function value, checks its arguments and emits the call over one signature"
    )]
    fn try_fn_ref_call(
        &mut self,
        val: &mut Value,
        name: &str,
        list: &[Value],
        types: &[Type],
        arg_pos: &[Position],
        name_pos: &Position,
    ) -> Option<Type> {
        // P215: name lookup for outer-scope fn-ref captures.
        //
        // Bare-name reads route through `parser/objects.rs:162-200`
        // which scans `capture_context`; call syntax `name(args)`
        // bypasses that path and lands here.  When `name` matches a
        // `Type::Function` capturable from the outer scope, we need
        // to (a) push it to `captured_names` (drives
        // `synthesize_closure_record`'s attribute set), (b) create a
        // placeholder local var on the first pass so subsequent
        // lookups find it.  At call-emit time below, an
        // `is_outer_fnref` test on `capture_context` decides whether
        // to wrap the CallRef in a closure-record load.
        let outer_fnref_type = self
            .capture_context
            .iter()
            .find(|(n, t)| n == name && matches!(t, Type::Function(..)))
            .cloned()
            .map(|(_, t)| t);
        if !self.vars.name_exists(VarName::written(name)) {
            let ctype = outer_fnref_type.clone()?;
            if !self.captured_names.iter().any(|(n, _)| n == name) {
                self.captured_names.push((name.to_string(), ctype.clone()));
            }
            let v_nr = self.create_var(VarName::written(name), &ctype);
            self.var_usages(v_nr, true);
        } else if outer_fnref_type.is_some() && !self.captured_names.iter().any(|(n, _)| n == name)
        {
            // Second-pass: var exists from first pass but
            // captured_names is fresh (reset per-lambda).  Re-record.
            if let Some(ctype) = outer_fnref_type.clone() {
                self.captured_names.push((name.to_string(), ctype));
            }
        }
        let v_nr = self.vars.var(VarName::written(name));
        // Through the LINK as well as bare (`@FR-B-Ref-Uniform`) — see the zero-argument twin.
        // A CAPTURE is typed as the outer scope types it NOW: its local here was made on the
        // first pass and keeps that pass's type, when the captured lambda's answer could still
        // name its parameter where its published type names none (`@PLN239` P4 S7 step 4a).
        let slot_tp = match &outer_fnref_type {
            Some(t) if !self.first_pass && !crate::parser::vector_value_body_off() => {
                Self::fn_slot_type(t).clone()
            }
            _ => Self::fn_slot_type(self.vars.tp(v_nr)).clone(),
        };
        let through_link = matches!(self.vars.tp(v_nr), Type::RefVar(_));
        let Type::Function(param_types, ret_type, _, param_consts) = slot_tp.clone() else {
            return None;
        };
        let filled =
            self.fill_held_defaults(v_nr, name, param_types.len(), (list, types), name_pos);
        let (list, types) = filled
            .as_ref()
            .map_or((list, types), |(l, t)| (l.as_slice(), t.as_slice()));
        // `@FR-B-Scope`, asked only once the name is known to BE a fn-ref slot: a name that is
        // no local's falls through to the ordinary call below, where the function's own
        // spelling decides.  The zero-argument twin asks the same question at its own site.
        if !self.first_pass {
            self.check_block_scope(v_nr, name, name_pos);
            // A local called ahead of its binding holds nothing (`@FR-B-Scope`), as one read
            // there does.  A capture's local is a placeholder; its record is what is read.
            if outer_fnref_type.is_none() && self.known_var_or_type(&Value::Var(v_nr), name_pos) {
                return Some(Type::Never);
            }
        }
        // @PLN85 L1 — callee-attr-space deps must not leak into the caller
        // (see `fnref_result_type`): map visible-param deps through the actual
        // argument types; an index naming no visible argument names the closure this slot
        // carries, and only a CAPTURING slot has one.
        let mut ret_type = Box::new(Self::fnref_result_type(
            self.fnref_slot_return(*ret_type, param_consts, &param_types),
            types,
            Self::capturing_fnref_var(&self.vars, v_nr),
        ));
        // `@FR-O-Opaque` — an OPAQUE target's heap return may be one of the arguments, and the fn
        // TYPE cannot say so.
        //
        // `(O-Move)` puts the obligation on the return type: *"if the return borrows a
        // parameter, the return type records it"*.  A DEFINITION records it — that is what
        // `fnref_result_type` above maps into the caller's space.  A fn TYPE has nowhere to
        // write it: `fn(vector<integer>?) -> vector<integer>` is the whole of what the author
        // may spell, so the deps arrive empty whatever the target does.  Empty deps then read
        // as *"the callee minted this"*, `u` is typed an owner, and scope exit frees it —
        // releasing the CALLER's vector on the arm where the closure handed its argument back,
        // silently, with the next allocation reusing the slot.
        //
        // A fn-typed PARAMETER is the case where the target is unknowable from this body: no
        // assignment in it can be read to resolve one.  So the return borrows what it might
        // borrow — every heap argument, rooted through the same walk the runtime bracket uses —
        // and a non-empty dep is what stops the free.  It costs the MINTING arm its owner (one
        // store per call, announced at exit); that trade is the standing one, because a leak is
        // recoverable where a premature free is not.
        //
        // Narrow to a parameter deliberately: a fn-ref LOCAL is resolved from its assignment by
        // `Scopes::fnref_target`, and every route built on that (the lift, the identity free)
        // reads the empty deps this leaves alone.  A local assigned two different lambdas is
        // opaque too and is NOT covered here — the parser cannot see that, and the same free
        // reaches it.
        //
        // A RECORD or a VECTOR answer is the exception, and owned: every function made a value
        // answers it in a store of the caller's (`variants::value_call_answers_owned`,
        // `@PLN239` P4 S7 — a value body or a lambda copies an exit that answered a parameter,
        // `variants::fill_value_bodies`, `variants::vector_forwarder`), so `u` owns it and its
        // scope exit frees it in the iteration.  Read as a borrow, a vector was held to the
        // frame's return (loft#2922), and a record reached through a block or a `!`
        // (`[for x in v { f(x) }]`, `y = { f(x) }`) had no owner at all (loft#3362).  A place
        // return (`-> &…`) answers a place, and a keyed collection may be an argument's own:
        // both stay here.
        if self.vars.is_argument(v_nr)
            && crate::data::is_dbref(ret_type.base())
            && ret_type.depend().is_empty()
            && !crate::variants::value_call_answers_owned(&slot_tp)
        {
            let borrows: Vec<u16> = list
                .iter()
                .zip(types.iter())
                .filter(|(_, t)| crate::data::is_dbref(t.base()))
                .filter_map(
                    |(v, _)| match crate::use_analysis::view_root_slots(&self.data, v) {
                        Some(roots) => roots.first().copied(),
                        None => None,
                    },
                )
                .collect();
            if !borrows.is_empty() {
                *ret_type = ret_type.with_deps(&Deps::frame(borrows));
            }
        }
        let ret_type = ret_type;
        // P227 — see the zero-argument twin above: the call site pushes the widest
        // candidate's `&text` buffer count and the dispatcher pops the excess, because a
        // `&text` points into the CALLER's frame and only the caller can supply one that
        // outlives the call (loft#1116).
        let store_text_ret = param_consts.ret_ref()
            && matches!(
                ret_type.base(),
                Type::RefVar(inner) if matches!(inner.base(), Type::Text(_))
            )
            && {
                let cands = slot_tp
                    .base()
                    .fn_return_deps_attrs()
                    .unwrap_or_else(|| vec![0]);
                cands.len() == 1 && {
                    let p = cands[0];
                    !param_types
                        .get(p)
                        .is_some_and(|pt| matches!(pt.base(), Type::RefVar(_)))
                        || list.get(p).is_some_and(|a| self.is_text_place(a))
                }
            };
        let slot_ret_param = if param_consts.ret_ref()
            && let Some(d) = self.data.out_of_line_def(ret_type.as_ref())
        {
            let cands = slot_tp
                .base()
                .fn_return_deps_attrs()
                .unwrap_or_else(|| vec![0]);
            (cands.len() == 1
                && param_types
                    .get(cands[0])
                    .is_some_and(|pt| self.data.slot_link_def(pt) == Some(d)))
            .then(|| cands[0])
        } else {
            None
        };
        let work_vars = self.fnref_text_buffer_vars(param_types.len(), ret_type.as_ref());
        if self.first_pass {
            // Pass 1 answers the call's shape, as the zero-argument twin above does.
            self.note_fn_value_hand_ons(&param_types, list);
            let mut callref_pres = Vec::new();
            for (i, expected) in param_types.iter().enumerate() {
                if matches!(expected.base(), Type::RefVar(_))
                    && let Some(arg) = list.get(i)
                    && let Some((setup, _, _)) = Self::peel_place_ref_call(arg)
                {
                    callref_pres.extend(setup);
                }
            }
            let mut handed = list.to_vec();
            for (i, expected) in param_types.iter().enumerate() {
                if let Some(arg) = handed.get_mut(i) {
                    self.copy_constant_fn_value_arg(arg, &types[i], expected, param_consts.is(i));
                }
            }
            *val = Value::CallRef(v_nr, handed);
            if let Some(p) = slot_ret_param {
                return Some(self.wrap_slot_place_call(val, p, ret_type.as_ref(), callref_pres));
            }
            if param_consts.ret_ref() && matches!(ret_type.base(), Type::RefVar(_)) {
                return Some(self.wrap_refvar_place_call(
                    val,
                    ret_type.as_ref(),
                    store_text_ret,
                    callref_pres,
                ));
            }
            return Some(*ret_type);
        }
        {
            if list.len() != param_types.len() {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Function reference '{name}' expects {} argument(s), got {}",
                    param_types.len(),
                    list.len()
                );
                return Some(*ret_type);
            }
            for (i, expected) in param_types.iter().enumerate() {
                self.report_const_argument(
                    &list[i],
                    expected,
                    param_consts.is(i),
                    crate::parser::ConstHandOff::FnRef {
                        callee: Some(name),
                        nr: i,
                    },
                );
            }
            let mut converted = list.to_vec();
            let mut callref_pres = Vec::new();
            self.pending_arg_pres.clear();
            self.pending_arg_posts.clear();
            for (i, expected) in param_types.iter().enumerate() {
                if matches!(expected.base(), Type::RefVar(_))
                    && let Some((setup, call, tail)) = Self::peel_place_ref_call(&converted[i])
                {
                    if !param_consts.is(i) && self.call_is_const_place_ref(&call) {
                        diagnostic!(
                            self.lexer,
                            Level::Error,
                            "Cannot pass a `const &` return place to mutable `&` parameter {} of '{name}' — \
                             declare the parameter `const &` or pass a local copy",
                            i + 1
                        );
                    }
                    callref_pres.extend(setup);
                    converted[i] = tail;
                }
                // `@FR-B-Ref-Source` — a binder handed whole to a function value's `&`
                // parameter, as to a named function's (a `&const` one writes nothing).
                if matches!(expected.base(), Type::RefVar(_))
                    && !param_consts.is(i)
                    && let Value::Var(v) = converted[i].unspan()
                {
                    let here = *self.lexer.pos();
                    let how = crate::parser::binder_assign::LinkOf::Arg {
                        callee: name.to_string(),
                        param: String::new(),
                    };
                    self.refuse_binder_link(*v, &how, &here);
                }
                if matches!(expected.base(), Type::RefVar(inner) if crate::data::is_collection(inner.base()))
                    && !param_consts.is(i)
                {
                    self.hand_over_link(&mut converted[i]);
                }
                self.convert_fn_value_arg(
                    &mut converted[i],
                    &types[i],
                    expected,
                    (i, name),
                    arg_pos.get(i),
                );
                self.copy_constant_fn_value_arg(
                    &mut converted[i],
                    &types[i],
                    expected,
                    param_consts.is(i),
                );
            }
            // loft#2146 — the temps `convert` linked an argument through, set up and stored back.
            let arg_pres = std::mem::take(&mut self.pending_arg_pres);
            let arg_posts = std::mem::take(&mut self.pending_arg_posts);
            // `@FR-F-ParamText` — a closure may grow the store a text argument views.
            self.copy_store_text_args_to(&param_types, &mut converted);
            // inject hidden work-buffer DbRef args for text-returning lambdas.
            // Each block emits OpCreateStack → 12-byte DbRef, matching callee's &text param.
            // Order: visible params → work bufs → __closure (must match callee slot layout).
            // prepend v_set(wv, "") to clear the buffer so loop iterations start fresh.
            // `@FR-I-Break` — a parameter the function type writes `iterator<T[#break]>` takes
            // a flag right after the visible arguments, where the callee's signature put it.
            let break_mark = self.break_checks.len();
            for (i, pt) in param_types.iter().enumerate() {
                if pt.declares_break() {
                    let arg = converted.get(i).cloned();
                    let written = match arg.as_ref().map(Value::unspan) {
                        Some(Value::Var(v)) => self.vars.name(*v).to_string(),
                        _ => format!("argument {}", i + 1),
                    };
                    let flag = self.break_flag_arg(arg.as_ref(), name, &written);
                    converted.push(flag);
                }
            }
            self.push_fnref_text_buffers(&mut converted, &work_vars);
            // inject hidden __closure argument — the closure allocation
            // expression is generated inline so it runs at the call site, avoiding
            // closure is embedded in the 16-byte fn-ref slot; fn_call_ref
            // pushes it automatically — no explicit injection needed at call sites.
            // mark captured vars as read at the call site
            for &cv in &std::mem::take(&mut self.last_closure_captured_vars) {
                self.var_usages(cv, true);
            }
            self.var_usages(v_nr, true);
            // P215: if we just captured this name from outer scope,
            // populate the placeholder var from the closure record's
            // field BEFORE the CallRef.  Without this the CallRef
            // reads garbage from the uninitialised local slot.  The
            // closure-record attribute was registered in
            // `synthesize_closure_record` (parser/vectors.rs:762);
            // `closure_param` (parser/vectors.rs:419) holds the DbRef
            // at runtime.  `get_field` produces the (d_nr,
            // closure_DbRef) tuple via the new fn_ref_field_read
            // gate added in P215 (parser/mod.rs::get_field).
            let mut call_ir = if through_link {
                self.call_through_fn_link(v_nr, &slot_tp, converted, ret_type.as_ref())
            } else {
                Value::CallRef(v_nr, converted)
            };
            self.wrap_break_checks(&mut call_ir, &ret_type, break_mark);
            // `@C182` — a function value of a link-slot return hands back the link word.
            if slot_ret_param.is_none() {
                call_ir = self.step_from_link_slot(call_ir, ret_type.as_ref(), param_consts);
            }
            // The write-backs around the stepped call, as a named call's are (`calls.rs`).
            self.wrap_arg_write_backs(&mut call_ir, &ret_type, arg_pres, arg_posts);
            // P215: detect "this name was captured from outer scope" by
            // checking `captured_names` (populated either in this turn
            // through Step 1 above, or in a prior pass).  `name_exists`
            // returns true on the second pass even for captured names
            // (placeholder var was created in first pass), so we can't
            // gate just on `captured_via_closure` — that flag only
            // fires on the first pass when the var is created fresh.
            // P215: detect captured-from-outer status via
            // `capture_context` rather than `captured_names`, since
            // `captured_names` only tracks captures ADDED during the
            // current pass — second-pass `inner(y)` lookups don't
            // re-add and the flag would miss them.  `capture_context`
            // is populated at `parse_lambda` entry from the outer
            // scope's all-names (parser/vectors.rs:364) and is stable
            // across both passes.
            let was_captured = self
                .capture_context
                .iter()
                .any(|(n, t)| n == name && matches!(t, Type::Function(..)));
            if was_captured
                && self.closure_param != u16::MAX
                && let closure_rec_d = self.data.def(self.context).closure_record()
                && closure_rec_d != u32::MAX
            {
                let f_nr = self.capture_attr(self.context, closure_rec_d, name);
                if f_nr != usize::MAX {
                    // loft#1869, `@FR-L-CapOwn` — the local is a VIEW of the captured fn-ref:
                    // the closure record it names belongs to this closure's record, never to
                    // the call that reads it.
                    if !self.first_pass {
                        let tp = self.vars.tp(v_nr).depending(self.closure_param);
                        self.change_var_type(v_nr, &tp);
                    }
                    let load = self.closure_capture_read(closure_rec_d, f_nr);
                    *val = v_block(
                        vec![crate::data::v_set(v_nr, load), call_ir],
                        *ret_type.clone(),
                        "captured_fn_ref_call",
                    );
                    return Some(*ret_type);
                }
            }
            *val = call_ir;
            if let Some(p) = slot_ret_param {
                return Some(self.wrap_slot_place_call(val, p, ret_type.as_ref(), callref_pres));
            }
            if param_consts.ret_ref() && matches!(ret_type.base(), Type::RefVar(_)) {
                return Some(self.wrap_refvar_place_call(
                    val,
                    ret_type.as_ref(),
                    store_text_ret,
                    callref_pres,
                ));
            }
            if !callref_pres.is_empty() {
                let call = std::mem::replace(val, Value::Null);
                callref_pres.push(call);
                *val = v_block(callref_pres, *ret_type.clone(), "amp arg setup");
            }
            // for void-return capturing lambdas, write updated closure
            // record fields back to the corresponding outer variables so the caller
            // observes mutations made inside the lambda body (e.g. `count += x`).
            // Non-void returns are not handled here — they require a temp to hold
            // the return value while writing back, which is left for A5.6 (1.1+).
            if matches!(*ret_type, Type::Void)
                && let Some(closure_w) = self.vars.closure_var_of(v_nr)
                && let Type::Reference(closure_rec_d, _) = self.vars.tp(closure_w).clone()
            {
                let n_attrs = self.data.attributes(closure_rec_d);
                let mut block: Vec<Value> = vec![val.clone()];
                for aid in 0..n_attrs {
                    let cap_name = self.data.attr_name(closure_rec_d, aid).clone();
                    let outer_v = self.vars.var(crate::variables::VarName::written(&cap_name));
                    // Skip the
                    // write-back for ALL shared-reference captures,
                    // i.e. those stored in the closure record via the
                    // auto-Reference 12-byte DbRef encoding (the
                    // closure attribute is `Reference(d, deps)` with
                    // NON-EMPTY deps).  This covers boxed `__cell_<T>`
                    // scalars (02d-iii.e, the original case) AND struct
                    // / reference captures such as a captured `Mesh`
                    // whose `.vertices` vector is appended to inside the
                    // lambda.
                    //
                    // For these the closure holds a DbRef into the LIVE
                    // outer value, so body mutations already propagate
                    // through the shared store.  A bare
                    // `v_set(outer, OpGetDbRef(rec, off))` copies that
                    // 12-byte DbRef back over itself — a value no-op —
                    // but the reassignment's free-old-ref step releases
                    // the store the closure record still references.
                    // That premature free lets the next call reuse the
                    // store, clobbering the captured value: silent data
                    // loss when the trampled field is at offset 0 (a
                    // `len` reads back 0), or a SIGSEGV in `new_record`
                    // when it is at a non-zero offset.  Native compiles
                    // the same IR without the free, so this corrupted
                    // only the interpreter.  Only genuine by-VALUE
                    // captures (inline-bytes encoding, empty deps) need
                    // the write-back to observe their mutations.
                    // Nor a captured function name (`@FR-L-CapOnce`): its closure is the one the
                    // variable holds, and given back to it, it had two owners.
                    let held = self.data.attr_type(closure_rec_d, aid);
                    if matches!(held.base(), Type::Function(..))
                        || matches!(held, Type::Reference(_, ref deps) if !deps.is_empty())
                    {
                        continue;
                    }
                    // The binding may be no variable of THIS scope at all: the lambda being
                    // called reaches past it, and this scope is itself a lambda that captured
                    // the name on its behalf.  Then the write-back goes into this lambda's own
                    // closure record, so the next level out observes it the same way.  Asked
                    // BEFORE the value is built, because emitting the read and discarding it
                    // changes what every other function compiles to.
                    let relayed = if outer_v == u16::MAX {
                        self.relayed_capture_attr(&cap_name)
                    } else {
                        None
                    };
                    if outer_v == u16::MAX && relayed.is_none() {
                        continue;
                    }
                    let field_val = self.get_field(closure_rec_d, aid, Value::Var(closure_w));
                    if outer_v != u16::MAX {
                        block.push(v_set(outer_v, field_val));
                    } else if let Some((rec, fnr)) = relayed {
                        let back = self.set_field_no_check(
                            rec,
                            fnr,
                            0,
                            Value::Var(self.closure_param),
                            field_val,
                        );
                        block.push(back);
                    }
                }
                if block.len() > 1 {
                    // Use Insert rather than Block: we must NOT create a new scope
                    // here because ___clos_1 (closure_w) is owned by the outer scope.
                    // A Block would cause scopes.rs to emit OpFreeRef at the inner
                    // scope exit, leaving a dangling ref for the next call.
                    *val = Value::Insert(block);
                }
            }
        }
        Some(*ret_type)
    }

    // Validate and rewrite a user-friendly `parallel_for(fn f, vec, threads)` call
    // into a `Value::Call(n_parallel_for_d_nr, [input, elem_size, return_size, threads, func])`.
    //
    // The parser intercepts calls by name "parallel_for" before normal overload
    // resolution.  Compile-time checks performed here:
    // - First arg must be `Type::Function(args, ret)` (a function's bare name or a lambda).
    // - Second arg must be `Type::Vector(T, _)`.
    // - Worker's first parameter must be a reference to T (type checked by name).
    // - Return type must be a primitive: integer, long, float, or boolean.
    // - Extra arg count must match the worker's extra parameters (args[1..]).
    /// loft#1959 — does a named fold's signature fit `fn(U, T) -> U` for this call?  Refuses
    /// the first part that does not, naming it, and converts `init` into the accumulator
    /// parameter's type.  A `[]` init carries no type, so it fits only a collection accumulator.
    fn reduce_signature_fits(
        &mut self,
        init: &mut Value,
        init_tp: &Type,
        elem_tp: &Type,
        params: &[Type],
        ret: &Type,
    ) -> bool {
        let acc = &params[0].without_deps();
        let elem_param = &params[1].without_deps();
        let ret = &ret.without_deps();
        let init_bare = init_tp.without_deps();
        let misfit = if init_bare.is_unknown() {
            (!acc.is_unknown() && !Self::is_collection_type(acc.base())).then(|| {
                format!(
                    "the initial value gives no type, and the fold accumulates `{}`",
                    acc.source_name(&self.data)
                )
            })
        } else if !acc.is_unknown() && !self.convert(init, &init_bare, acc) {
            Some(format!(
                "the initial value is `{}`, but the fold's accumulator parameter takes `{}`",
                init_bare.source_name(&self.data),
                acc.source_name(&self.data)
            ))
        } else if !elem_param.is_unknown() && !self.can_convert(&elem_tp.without_deps(), elem_param)
        {
            Some(format!(
                "the elements are `{}`, but the fold's element parameter takes `{}`",
                elem_tp.source_name(&self.data),
                elem_param.source_name(&self.data)
            ))
        } else if !acc.is_unknown() && !ret.is_unknown() && !self.can_convert(ret, acc) {
            Some(format!(
                "the fold answers `{}`, but its accumulator parameter takes `{}` — it answers \
                 what it accumulates",
                ret.source_name(&self.data),
                acc.source_name(&self.data)
            ))
        } else {
            None
        };
        let Some(why) = misfit else {
            return true;
        };
        diagnostic!(
            self.lexer,
            Level::Error,
            "reduce: {why}; the fold is `fn(accumulator, element) -> accumulator`"
        );
        false
    }

    /// Compiler special-case for `reduce(v: vector<T>, init: U, f: fn(U, T) -> U) -> U`.
    /// Generates inline bytecode equivalent to a left-fold over the vector.
    /// Does a value of this type live in a STORE (or a text buffer) rather than in the
    /// stack slot itself?  The question the callback builtins ask (loft#945/#951): a
    /// callee answering one of these is handed a caller-allocated buffer, and the
    /// hand-built per-element call each builtin lowers cannot always supply one.
    pub(crate) fn is_heap_storage(t: &Type) -> bool {
        match t.base() {
            Type::Text(_)
            | Type::Vector(_, _)
            | Type::Reference(_, _)
            | Type::Enum(_, true, _)
            | Type::RefVar(_)
            | Type::Sorted(_, _, _)
            | Type::Hash(_, _, _)
            | Type::Index(_, _, _)
            | Type::Radix(_, _, _)
            | Type::Trie(_, _, _) => true,
            Type::Tuple(elems) => elems.iter().any(Self::is_heap_storage),
            _ => false,
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "builds one fold loop: the accumulator, the callback and the element share its variables"
    )]
    pub(crate) fn parse_reduce(&mut self, val: &mut Value, list: &[Value], types: &[Type]) -> Type {
        self.state_route("parse_reduce");
        if self.first_pass {
            // The accumulator is the fold's first parameter (loft#1959); the initial value
            // answers only when the fold does not say.
            let predicted = if let Some(Type::Function(params, ..)) = types.get(2)
                && let Some(acc) = params.first()
                && !acc.is_unknown()
            {
                acc.without_deps()
            } else if types.len() >= 2 {
                types[1].clone()
            } else {
                Type::Unknown(0)
            };
            *val = v_block(Vec::new(), predicted.clone(), "reduce");
            return predicted;
        }
        if list.len() != 3 {
            diagnostic!(
                self.lexer,
                Level::Error,
                "reduce requires 3 arguments: reduce(vector, init, f)"
            );
            return Type::Unknown(0);
        }
        let Some(in_elem_type) = self.combinator_source_elem(&types[0]) else {
            if !self.nullable_collection_refusal(
                &types[0],
                "reduce over",
                "can be folded",
                "the initial value",
            ) {
                self.refuse_combinator_source("reduce", &types[0]);
            }
            return Type::Unknown(0);
        };
        let (fn_param_types, fn_ret_type) = if let Type::Function(params, ret, ..) = &types[2] {
            (params.clone(), *ret.clone())
        } else {
            diagnostic!(
                self.lexer,
                Level::Error,
                "reduce: third argument must be a function — pass its name, or a lambda `|acc, x| {{ … }}`"
            );
            return Type::Unknown(0);
        };
        if fn_param_types.len() != 2 {
            diagnostic!(
                self.lexer,
                Level::Error,
                "reduce: function must take exactly two arguments (accumulator, element)"
            );
            return Type::Unknown(0);
        }
        // loft#1540 — the elements of a const collection reach the callback's parameter only when
        // it is `const` (a short lambda over a const subject is hinted so; see `lambda_hint`'s
        // callers).
        if !self.first_pass
            && let Some(consts) = types.get(2).and_then(Type::function_consts)
            && let Some(elem_param) = fn_param_types.get(1)
        {
            let elem_param = elem_param.clone();
            self.report_const_argument(
                &list[0],
                &elem_param,
                consts.is(1),
                crate::parser::ConstHandOff::Callback {
                    builtin: "reduce",
                    nr: 1,
                },
            );
        }
        // loft#956 — the FOLD FUNCTION's first parameter is what the accumulator type is.
        //
        // An empty `[]` written as the init argument carries no element type of its own, so
        // it arrives here as `Unknown(0)` — and every question asked below is asked of the
        // init's type.  `is_heap_storage` answers false for `Unknown`, so the collection
        // refusal did not fire, and `reduce_acc` was minted with no type at all: the
        // interpreter read it back EMPTY and `--native` reached `rust_type` with a `Never`
        // and panicked (*"Incorrect type Never"*).  Both silent about the real cause, which
        // is that nothing had said what `[]` was empty OF.
        //
        // The signature has always known.  `f: fn(U, T) -> U` names `U` in its first
        // parameter, and the init only has to be assignable to it, so read the accumulator
        // off the fold rather than off the literal.  That makes the diagnostic below name
        // the type the program actually meant, and it is the inference the fold needs
        // anyway on the day a collection accumulator is supported.
        let mut acc_type = types[1].clone();
        if acc_type.is_unknown() && !fn_param_types[0].is_unknown() {
            acc_type = fn_param_types[0].without_deps();
        }
        // @PLN165 E7 — which lowering a template's accumulator takes is the monomorph's to
        // decide: the fold below for a scalar or `text`, the declaration's instance for any
        // other `U`.  The three argument types ride in the stamp's result (`TV_REDUCE`).
        if self.is_type_var_element(&acc_type) {
            let carried = Type::Tuple(vec![types[0].clone(), acc_type.clone(), types[2].clone()]);
            *val = v_block(list.to_vec(), carried, Self::TV_REDUCE);
            return acc_type;
        }
        // loft#1959 — the fold's signature must fit `fn(U, T) -> U`: the initial value is the
        // accumulator parameter's type, the element the element parameter's, and the fold
        // answers what it accumulates.  The accumulator IS the fold's first parameter, so the
        // initial value is converted into it rather than the other way round; unchecked, a
        // float init folded through an integer function read the float's bits as an integer.
        let mut init_code = list[1].clone();
        if !self.reduce_signature_fits(
            &mut init_code,
            &types[1],
            &in_elem_type,
            &fn_param_types,
            &fn_ret_type,
        ) {
            return Type::Unknown(0);
        }
        if !fn_param_types[0].is_unknown() {
            acc_type = fn_param_types[0].without_deps();
        }
        // Still unresolved: neither the init nor the signature said what this folds into.
        // Refuse and name the hole — a variable with no type reaches codegen as `Never`,
        // which is an internal compiler error on `--native` and an empty read on the
        // interpreter (loft#956).
        if acc_type.is_unknown() {
            diagnostic!(
                self.lexer,
                Level::Error,
                "`reduce` cannot tell what its accumulator holds — the initial value gives \
                 no type (`[]` is empty of nothing in particular) and the fold function's \
                 first parameter does not say either. Annotate it: \
                 `acc: <type> = <init>; v.reduce(acc, f)`"
            );
            return Type::Unknown(0);
        }
        // A function named at the call lowers to its definition number, which the fold calls.
        // A function VALUE reaches here only when the declaration `reduce<T, U>` did not take
        // it although its signature fits — an initial value that converts to the accumulator
        // without being it, which a type variable does not do.
        // `@FR-I-Reduce`: a source that is not a vector has no
        // declaration to take a function value or a non-`text` heap accumulator (`reduce<T, U>`
        // is declared over `vector<T>`), so the fold calls through a `reduce_fn` local here,
        // letting `CallRef`'s scope-pass lift manage heap return buffers per step.
        let source_is_vector = matches!(types[0].peel_link(), Type::Vector(_, _));
        let heap_acc =
            Self::is_heap_storage(&acc_type) && !matches!(acc_type.base(), Type::Text(_));
        let fn_ref_var =
            if !heap_acc && (source_is_vector || matches!(list[2].unspan(), Value::Int(_))) {
                None
            } else {
                let v = self.create_unique("reduce_fn", &types[2]);
                self.vars.defined(v);
                Some(v)
            };
        let fn_d_nr = if let Value::Int(d) = list[2].unspan() {
            *d as u32
        } else if fn_ref_var.is_some() {
            u32::MAX
        } else {
            diagnostic!(
                self.lexer,
                Level::Error,
                "reduce: a function held in a variable takes the initial value as exactly its \
                 accumulator type `{}`, and this one is `{}` — write `{}`",
                acc_type.source_name(&self.data),
                types[1].source_name(&self.data),
                format_args!("<init> as {}", acc_type.source_name(&self.data))
            );
            return Type::Unknown(0);
        };

        // loft#951 — a TEXT accumulator is minted as a WORK BUFFER, which puts it at
        // FUNCTION scope rather than inside the `reduce` block.  The block's tail is the
        // accumulator, and generated Rust ends a text block with a BORROW of it
        // (`&var…`), so a block-scoped accumulator is dropped while still borrowed:
        // the accumulator does not live long enough.  Every other
        // text-valued block loft emits — a formatted string, say — already builds into a
        // function-scope `__work_N` for exactly this reason.
        //
        // `work_text_p2`, not `work_text`: this function returns early on pass 1, so a
        // mint here fires on pass 2 ONLY.  Drawing from the shared sequence would shift
        // every later `__work_N` relative to pass 1, and the variable tables persist BY
        // NAME — which is loft#662, pass 2 re-finding pass 1's variables under the wrong
        // roles.  The `_p2` sequence has no pass-1 counterpart to collide with.
        // A KEYED accumulator (`sorted`/`hash`/`index`/`radix`/`trie`) likewise takes a
        // function-scoped `__kvb_N` work-ref (`loft#703`): a keyed collection has
        // no wrapper record, so a block-local temp returned as `#reduce`'s tail has its
        // block-exit free suppressed while the outer `OpReplaceKeyed` copies out of it without
        // freeing a `Block` source, leaking one store per fold.
        let boxed_tuple: Option<(u32, Vec<Type>)> = if self
            .unboxes_stored_tuple(&fn_ret_type, &acc_type)
            && let Type::Reference(td, _) = fn_ret_type.base()
        {
            let dst_elems = match acc_type.base() {
                Type::Tuple(elems) => elems.clone(),
                _ => self.stored_tuple_elements(&fn_ret_type),
            };
            Some((*td, dst_elems))
        } else {
            None
        };
        let acc_store_tp = boxed_tuple
            .as_ref()
            .map(|(td, _)| Type::Reference(*td, crate::data::Deps::none()));
        let acc_var = if matches!(acc_type.base(), Type::Text(_)) {
            self.vars.work_text_p2(&mut self.lexer)
        } else if crate::parser::vectors::is_keyed(acc_type.base()) {
            self.vars.work_keyed(&acc_type, &mut self.lexer)
        } else if let Some(ref store_tp) = acc_store_tp {
            self.create_unique("reduce_acc", store_tp)
        } else {
            self.create_unique("reduce_acc", &acc_type)
        };
        self.vars.defined(acc_var);

        let (source_fill, mut create_iter_code, in_type, held) =
            self.combinator_source("reduce", &list[0], &types[0]);
        // A keyed source's snapshot is released as the fold ends, as a `for` releases it.
        let snapshot = match (held, source_fill.unspan()) {
            (None, Value::Set(s, _)) => Some(*s),
            _ => None,
        };

        let iter_var = self.create_unique("reduce_idx", &self.count_type());
        self.vars.defined(iter_var);

        let var_tp = self.for_type(&in_type);
        let for_var = self.create_unique("reduce_elm", &var_tp);
        self.vars.defined(for_var);

        let it = Type::Iterator(
            Box::new(var_tp.clone()),
            Box::new(Type::Null),
            crate::data::CursorKeeps::NONE,
        );
        let loop_nr = self.vars.start_loop();
        let (iter_next, walk_keep) =
            self.iterator_by_key(&mut create_iter_code, &in_type, &it, iter_var, None);
        self.vars.loop_var(for_var);
        self.vars.finish_loop(loop_nr);
        let mut for_next = v_set(for_var, iter_next);

        let coroutine_gen_var = if matches!(in_type.base(), Type::Iterator(..))
            && let Value::Set(_, rhs) = for_next.unspan()
            && let Value::Call(d, next_args) = rhs.unspan()
            && self.data.def(*d).name() == "OpCoroutineNext"
            && let Some(Value::Var(v)) = next_args.first().map(Value::unspan)
        {
            *v
        } else {
            u16::MAX
        };

        let step_var = if coroutine_gen_var == u16::MAX {
            self.split_loop_item_view_unconditional(
                for_var,
                &var_tp,
                &in_type,
                &[&list[0]],
                &mut for_next,
            )
        } else {
            for_var
        };
        self.record_combinator_walk_replace(
            &list[0],
            &types[0],
            &source_fill,
            held,
            for_var,
            step_var,
        );

        // loft#1000 / loft#2415 — match `build_comprehension_code`'s loop termination:
        // a vector ends on its length, a coroutine generator on `OpCoroutineExhausted`, a
        // slice/range iterator inside `for_next`, and every other source on `item_absent`
        // (never truthiness, which ended a `boolean` generator at `false` and failed C
        // compilation on a tuple yield).
        let break_if_null = if let Some(v) = held
            && matches!(in_type.base(), Type::Vector(_, _))
        {
            Value::Insert(self.vector_loop_break(&Value::Var(v), iter_var, false))
        } else if !matches!(in_type.base(), Type::Iterator(..)) {
            let test_for = self.item_absent(step_var, &var_tp);
            v_if(
                test_for,
                v_block(vec![Value::Break(0)], Type::Void, "break"),
                Value::Null,
            )
        } else if coroutine_gen_var != u16::MAX {
            let test_exhausted = self.cl("OpCoroutineExhausted", &[Value::Var(coroutine_gen_var)]);
            v_if(
                test_exhausted,
                v_block(vec![Value::Break(0)], Type::Void, "break"),
                Value::Null,
            )
        } else {
            Value::Null
        };

        // Use Value::Call(d_nr, ...) directly — no fn_ref_var local needed.  loft#945:
        // through `callback_call`, so a fold whose accumulator is TEXT gets the hidden
        // buffer its callee takes (`xs.reduce("", |a, x| { "{a}{x}" })` was an ICE).
        // The ELEMENT parameter takes the same unboxing map/filter/any do: a tuple loop
        // var is a `Reference(__tuple<…>)` and the callee declares the tuple by VALUE, so
        // the fold read a packed DbRef as its element (loft#1074).  The accumulator is
        // untouched — it is a local of the init's own type, never an element reference.
        let (elem_arg, elem_arg_tp) = self.callback_element_arg(&in_type, for_var, &var_tp);
        let acc_arg = if let Some((td, ref dst_elems)) = boxed_tuple {
            self.read_stored_tuple_var(acc_var, td, dst_elems)
        } else {
            Value::Var(acc_var)
        };
        let mut fold_call = if let Some(fv) = fn_ref_var {
            self.callback_call_ref(fv, vec![acc_arg, elem_arg], &fn_ret_type)
        } else {
            self.callback_call(
                fn_d_nr,
                vec![acc_arg, elem_arg],
                vec![acc_type.clone(), elem_arg_tp],
            )
        };
        if boxed_tuple.is_none() && !fn_ret_type.is_same(&acc_type) {
            self.convert(&mut fold_call, &fn_ret_type, &acc_type);
        }
        // loft#951 — a TEXT accumulator cannot take the bare `acc = f(acc, x)`.  A callee
        // answering text writes into ONE caller-allocated buffer and CLEARS it on entry,
        // so binding `acc` straight to that buffer means the next turn erases the fold so
        // far: the interpreter answered the LAST element and `--native` did not compile
        // (`var__reduce_acc_1 does not live long enough`).
        //
        // The cure already exists and is what the hand-written loop has always compiled
        // to.  `assign_text` sees that a right-hand side READS the variable being assigned
        // and routes it through a second, caller-owned work buffer, so the buffer the
        // callee clears is never the one the live accumulator holds.  This is that same
        // sequence — spelled out rather than called, because `assign_text` draws from the
        // shared `__work_N` sequence and this site is pass-2-only (see `acc_var` above).
        //
        // A VECTOR accumulator needs none of it: its assignment target is exactly what
        // H7's `self_feeding_call` looks for, so `rotate_loop_retbufs` already gives the
        // site a partner buffer and ping-pongs the pair.
        // A KEYED accumulator (`sorted`/`hash`/`index`/`radix`/`trie`) owns one dedicated
        // store for its whole life: `Set(acc, call)` would enter `ReArm::OpaqueCallRef`
        // and overwrite the slot with the sentinel before the call runs, whereas the hand-written
        // loop lowers `acc = f(acc, x)` to `OpReplaceKeyed(f(acc, x), acc, kt)` (`src == dest`
        // is a no-op when `f` returns `acc`, and `CallRef`'s scope lift frees a fresh store).
        let fold_step = if matches!(acc_type.base(), Type::Text(_)) {
            let work = self.vars.work_text_p2(&mut self.lexer);
            Value::Insert(vec![
                self.cl("OpClearText", &[Value::Var(work)]),
                self.cl("OpAppendText", &[Value::Var(work), fold_call]),
                v_set(acc_var, Value::Var(work)),
            ])
        } else if let Some(kt) = self.keyed_known_type(&acc_type) {
            self.cl(
                "OpReplaceKeyed",
                &[fold_call, Value::Var(acc_var), Value::Int(i32::from(kt))],
            )
        } else {
            v_set(acc_var, fold_call)
        };

        // `@FR-I-Resume` — the fold may write the collection it walks: keep the key given.
        let mut keep = self.walk_keep_reads(walk_keep, step_var, &mut for_next, &[&fold_step]);
        if step_var != for_var {
            keep.push(v_set(for_var, Value::Var(step_var)));
        }
        let loop_body = vec![for_next, break_if_null, Value::Insert(keep), fold_step];

        // `@FR-I-Reduce`, `@FR-B-Copy` — seed `acc_var` in a store of its own so an
        // empty source or an in-place mutating fold never aliases or mutates the caller's `init`.
        // For a vector accumulator, `vdb` mints the backing store and immediately clears to
        // `null` (`skip_free`), handing sole ownership to `acc_var` (`Deps::none()`): iteration 1
        // frees it via `ReArm` when replaced, and an empty source hands it out to the caller.
        let mut ops = if let Some((td, ref dst_elems)) = boxed_tuple {
            let db_tp = i32::from(self.data.def(td).known_type());
            let mut init_ops = vec![
                v_set(acc_var, Value::Null),
                self.cl("OpDatabase", &[Value::Var(acc_var), Value::Int(db_tp)]),
            ];
            init_ops.extend(self.emit_tuple_set_ops(&Value::Var(acc_var), 0, dst_elems, init_code));
            init_ops
        } else if let Type::Vector(elm_tp, _) = acc_type.base() {
            let vec_def = self.data.vector_def(&mut self.lexer, elm_tp);
            let vdb = self.vars.work_vec_db(
                &Type::Reference(vec_def, crate::data::Deps::none()),
                &mut self.lexer,
            );
            self.vars.set_skip_free(vdb);
            self.vars.mark_inline_ref(vdb);
            let db_tp = i32::from(self.data.def(vec_def).known_type());
            let vec_kt = i32::from(self.database.vector(
                if matches!(elm_tp.base(), Type::Vector(_, _)) {
                    u16::MAX
                } else {
                    let ed = self.data.type_def_nr(elm_tp);
                    if ed == u32::MAX {
                        u16::MAX
                    } else {
                        self.data.def(ed).known_type()
                    }
                },
            ));
            // `@FR-H-Alloc` — the mint reads the handle it fills (a null one is given a store), so it is
            // null first: a generic's instance has no preamble that would make it so.
            let mut init_ops = vec![
                v_set(vdb, self.cl("OpNullRefSentinel", &[])),
                self.cl("OpDatabase", &[Value::Var(vdb), Value::Int(db_tp)]),
                v_set(
                    acc_var,
                    self.cl(
                        "OpGetField",
                        &[Value::Var(vdb), Value::Int(0), Value::Int(vec_kt)],
                    ),
                ),
                self.cl(
                    "OpSetInt4",
                    &[Value::Var(vdb), Value::Int(0), Value::Int(0)],
                ),
                v_set(vdb, self.cl("OpNullRefSentinel", &[])),
            ];
            if !matches!(init_code.unspan(), Value::Insert(ls) if ls.len() <= 1) {
                let rec_tp = Value::Int(self.append_elem_tp(elm_tp));
                let op = if matches!(acc_type, Type::Optional(_)) {
                    "OpReplaceVector"
                } else {
                    "OpAppendVector"
                };
                init_ops.push(self.cl(op, &[Value::Var(acc_var), init_code, rec_tp]));
            }
            init_ops
        } else if crate::parser::vectors::is_keyed(acc_type.base()) {
            let mut init_ops = vec![v_set(acc_var, Value::Null)];
            if !matches!(init_code.unspan(), Value::Insert(ls) if ls.len() <= 1)
                && let Some(kt) = self.keyed_known_type(&acc_type)
            {
                init_ops.push(self.cl(
                    "OpReplaceKeyed",
                    &[init_code, Value::Var(acc_var), Value::Int(i32::from(kt))],
                ));
            }
            init_ops
        } else if let Type::Reference(rec_d, _) | Type::Enum(rec_d, true, _) = acc_type.base() {
            let db_tp = i32::from(self.data.def(*rec_d).known_type());
            if matches!(acc_type, Type::Optional(_)) {
                let init_tmp = self.create_unique("reduce_init", &acc_type);
                self.vars.defined(init_tmp);
                if !self.call_gives_away_its_store(&init_code) {
                    self.vars.set_skip_free(init_tmp);
                }
                let copy_tp = db_tp | i32::from(crate::keys::COPY_FRESH_DEST);
                let is_null = self.cl("OpRefIsNull", &[Value::Var(init_tmp)]);
                let copy_branch = v_block(
                    vec![
                        self.cl("OpDatabase", &[Value::Var(acc_var), Value::Int(db_tp)]),
                        self.cl(
                            "OpCopyRecord",
                            &[
                                Value::Var(init_tmp),
                                Value::Var(acc_var),
                                Value::Int(copy_tp),
                            ],
                        ),
                    ],
                    Type::Void,
                    "reduce init copy",
                );
                vec![
                    v_set(acc_var, Value::Null),
                    v_set(init_tmp, init_code),
                    v_if(is_null, Value::Null, copy_branch),
                ]
            } else {
                #[cfg(not(feature = "wasm"))]
                let free_source_bit: i32 = if matches!(init_code.unspan(), Value::Call(_, _))
                    && self.call_gives_away_its_store(&init_code)
                {
                    i32::from(crate::keys::COPY_FREE_SOURCE)
                } else {
                    0
                };
                #[cfg(feature = "wasm")]
                let free_source_bit: i32 = 0;
                let copy_tp = db_tp | free_source_bit | i32::from(crate::keys::COPY_FRESH_DEST);
                vec![
                    v_set(acc_var, Value::Null),
                    self.cl("OpDatabase", &[Value::Var(acc_var), Value::Int(db_tp)]),
                    self.cl(
                        "OpCopyRecord",
                        &[init_code, Value::Var(acc_var), Value::Int(copy_tp)],
                    ),
                ]
            }
        } else {
            vec![v_set(acc_var, init_code)]
        };
        if let Some(fv) = fn_ref_var {
            ops.push(v_set(fv, list[2].clone()));
        }
        ops.extend([
            source_fill,
            create_iter_code,
            v_loop(loop_body, "reduce loop"),
        ]);
        if let Some(s) = snapshot {
            ops.extend(self.release_scratch(s));
        }
        ops.push(Value::Var(acc_var));
        if let Some((_, dst_elems)) = boxed_tuple
            && let Some(store_tp) = acc_store_tp
        {
            let reduce_block = v_block(ops, store_tp, "reduce");
            *val = self.unbox_tuple_from_dbref_p2(reduce_block, &dst_elems, true);
            return Type::Tuple(Self::unboxed_member_types(val, &dst_elems));
        }
        *val = v_block(ops, acc_type.clone(), "reduce");
        acc_type
    }

    pub(crate) fn parse_parameters(&mut self) -> (Vec<Type>, Vec<Value>) {
        let around = self.stands_in(IN_CALL);
        let read = self.parse_parameters_inner();
        self.stands_again(around);
        read
    }

    fn parse_parameters_inner(&mut self) -> (Vec<Type>, Vec<Value>) {
        let mut list = vec![];
        let mut types = vec![];
        if self.lexer.has_token(")") {
            return (types, list);
        }
        loop {
            let mut p = Value::Null;
            types.push(self.expression(&mut p));
            list.push(p);
            if !self.lexer.has_token(",") {
                break;
            }
        }
        self.lexer.token(")");
        (types, list)
    }
}
