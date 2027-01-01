// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! `parallel { … }` and its soundness floor: each arm runs in an isolated worker, so an arm may
//! read an enclosing local but not write it or capture a parameter, and the capture walk
//! refuses the rest at compile time.  A part of control flow split out of `control.rs`; the
//! others are listed there.

use super::control::{ParViolation, is_mutating_op};
use super::{DefType, Level, Parser, Type, Value, diagnostic_format};

impl Parser {
    /// `@FR-C-Det`, `@FR-Disp-Select` — the definition that `name(element, …)` of a `par` clause
    /// reaches: where the name has several forms, the one the same call takes in the sequential
    /// loop.  `u32::MAX` for a name that is unknown here; `None` where no form or more than one
    /// takes the arguments, which is told, and on the first pass where a form is still to come.
    pub(crate) fn par_worker_def(&mut self, name: &str, types: &[Type]) -> Option<u32> {
        use super::dispatch::Selection;
        let own = self.called_def(u16::MAX, name);
        if !self.data.has_overload_set(name) {
            if self.first_pass && own != u32::MAX && self.file_has_pending_fn(name) {
                return None;
            }
            return Some(if own == u32::MAX {
                self.data.def_nr(name)
            } else {
                self.par_worker_beside(name, types).unwrap_or(own)
            });
        }
        if self.first_pass && self.file_has_pending_fn(name) {
            return None;
        }
        let mut given: Vec<Type> = types.iter().map(|t| self.unboxed_tuple(t)).collect();
        let mut sel = self.select_overload(u16::MAX, name, &self.data.routed_types(&given));
        // A worker of the dense element takes a nullable one too: it is given the value in it.
        if matches!(sel, Selection::NoneApplicable)
            && let Some(Type::Optional(dense)) = self.data.held_types(&given).first()
        {
            given[0] = (**dense).clone();
            sel = self.select_overload(u16::MAX, name, &self.data.routed_types(&given));
        }
        let routed = self.data.routed_types(&given);
        match sel {
            Selection::One(d) => Some(
                self.dynamic_dispatcher(u16::MAX, name, &routed, Some(d))
                    .unwrap_or(d),
            ),
            Selection::NotDecidable => Some(own),
            Selection::NoneApplicable | Selection::Ambiguous(_) => {
                if matches!(sel, Selection::NoneApplicable) {
                    let held = self.data.held_types(&given);
                    if let Some(d) = self.dynamic_dispatcher(u16::MAX, name, &held, None) {
                        return Some(d);
                    }
                    let beside = self.par_worker_beside(name, &given);
                    if beside.is_some() || own != u32::MAX {
                        return Some(beside.unwrap_or(own));
                    }
                }
                if !std::mem::take(&mut self.reported_dynamic_refusal) && !self.first_pass {
                    self.report_selection(name, &routed, &sel, None);
                }
                None
            }
        }
    }

    /// The program's method `name` of the element's type, which is no member of a set: it stands
    /// beside a free function of that name (`@FR-F-Recv`).
    fn par_worker_beside(&self, name: &str, types: &[Type]) -> Option<u32> {
        let d = self.data.select_fn(u16::MAX, name, types);
        (d != u32::MAX
            && self.data.def(d).source != crate::data::STD_SOURCE
            && matches!(self.data.def_type(d), DefType::Function | DefType::Generic))
        .then_some(d)
    }

    /// A tuple element as the tuple it stands for: a list holds it as its record (`@FR-T-Record`).
    fn unboxed_tuple(&self, tp: &Type) -> Type {
        match tp.base() {
            Type::Reference(d, _) => self.data.boxed_tuple(*d).unwrap_or_else(|| tp.clone()),
            _ => tp.clone(),
        }
    }

    /// Parse `parallel { arm1; arm2; ... }`.
    /// Each semicolon-separated expression in the block becomes one concurrent arm.
    // @F33 — par(...) parallel for-loop
    pub(crate) fn parse_parallel(&mut self, code: &mut Value) {
        self.lexer.token("{");
        // INVARIANT (load-bearing — the capture check below depends on it).
        // Snapshot which vars are already DEFINED at the block's opening brace.
        // The two-pass parser pre-populates the whole function's var table in
        // pass 1, so var-nr ordering CANNOT separate an enclosing var from an
        // arm-local one.  The signal that does is: **in this (non-first) pass,
        // `is_defined` is set in source order**, so a var defined *before* the
        // block reads defined here (enclosing) and one first defined *inside* an
        // arm reads undefined (arm-local).  Params read defined (`become_argument`)
        // ⇒ enclosing.  Two known exceptions read defined-at-entry despite being
        // arm-local — for-loop vars (handled by the `was_loop_var` exclusion) and
        // compiler temps (the `_`/`#` name exclusion); both live in `is_user_var`.
        // If a future change sets `is_defined` out of this source order, the
        // monotonicity `debug_assert!` in `note_mutation`/`note_param` and the
        // `loft-suite/attic/scripts/171-parallel-armlocal-ok.loft` arm-local-compiles guard
        // are the alarms.
        let enclosing: Vec<bool> = (0..self.vars.count())
            .map(|v| self.vars.is_defined(v))
            .collect();
        let mut arms = Vec::new();
        while !self.lexer.peek_token("}") {
            let mut arm = Value::Null;
            let answers = self.expression(&mut arm);
            if arm != Value::Null {
                // An arm is a statement: what it answers, nothing reads.
                self.held_discard(&mut arm, &answers);
                arms.push(arm);
            }
            self.lexer.has_token(";");
        }
        self.lexer.token("}");
        if !self.first_pass {
            if arms.is_empty() {
                diagnostic!(
                    self.lexer,
                    Level::Warning,
                    code = "empty-parallel-block",
                    "Empty parallel block"
                );
                self.lexer.fix_last(crate::diagnostics::Fix {
                    kind: crate::diagnostics::FixKind::Mechanical,
                    title: "delete the empty `parallel` block".to_string(),
                    condition: None,
                    edit: None,
                    concept: "par",
                    concept_ref: "@F33",
                });
            }
            self.reject_unsound_parallel_captures(&arms, &enclosing);
            self.reject_leaving_an_arm(&arms);
        }
        *code = Value::Parallel(arms);
    }

    /// `@FR-C-Arms` — the block ends when every arm has ended, so an arm leaves neither the
    /// function nor a loop around the block: a `return` in it, and a `break` or `continue` of
    /// such a loop, is refused.
    fn reject_leaving_an_arm(&mut self, arms: &[Value]) {
        fn walk(
            n: &Value,
            loops: u16,
            at: &mut crate::lexer::Position,
            out: &mut Vec<(&'static str, &'static str, crate::lexer::Position)>,
        ) {
            match n {
                Value::Span(b) => {
                    let around = std::mem::replace(at, b.0);
                    walk(&b.1, loops, at, out);
                    *at = around;
                    return;
                }
                // (The statements after it stand on this line.)
                Value::Line(l) => at.line = *l,
                Value::Return(_) => out.push(("return", "the function", *at)),
                Value::Break(l) if *l >= loops => out.push(("break", "a loop", *at)),
                Value::Continue(l) if *l >= loops => out.push(("continue", "a loop", *at)),
                // An inner block refuses its own arms.
                Value::Parallel(_) => return,
                _ => {}
            }
            let loops = loops + u16::from(matches!(n, Value::Loop(_)));
            n.for_each_child(&mut |c| walk(c, loops, at, out));
        }
        let mut found = Vec::new();
        for arm in arms {
            let mut at = *self.lexer.pos();
            at.pos = 1;
            walk(arm, 0, &mut at, &mut found);
        }
        for (word, what, at) in found {
            diagnostic_at!(
                self.lexer,
                &at,
                Level::Error,
                "`{word}` leaves {what} around this `parallel` block from inside one of its arms — \
                 the block waits for every arm, so an arm ends by reaching its own end: put what \
                 the arm skips in the `else` of an `if`, or `{word}` after the block"
            );
        }
    }

    /// Soundness floor for `parallel {}` (plan-57 Bug 2).  An arm runs in an
    /// isolated worker — a read-only clone of the heap plus a private stack — so
    /// only *reading* an enclosing local is sound (the value is copied in).
    /// Everything else is the unbuilt/broken surface and must be a clean compile
    /// error, not a silent no-op or a crash:
    /// - **writing or mutating** an enclosing local — the write is dropped
    ///   (scalar/text) or crashes on the read-only store clone (heap);
    /// - **capturing a parameter** (read or write) — SIGSEGVs at teardown.
    ///
    /// Reads of enclosing locals (any position/type) stay legal — that is the
    /// proven-sound P245 surface that test-81 guards.  Passing a captured heap value to a
    /// function that writes through that parameter is a write too, and is refused alike
    /// (`parser::callee_writes_param`).
    fn reject_unsound_parallel_captures(&mut self, arms: &[Value], enclosing: &[bool]) {
        let mut viol: Vec<(u16, ParViolation)> = Vec::new();
        for arm in arms {
            self.collect_parallel_violations(arm, enclosing, &mut viol);
        }
        let mut reported: Vec<u16> = Vec::new();
        for (v, _) in &viol {
            if reported.contains(v) {
                continue;
            }
            reported.push(*v);
            // A var flagged as both Param and Mutation reads clearest as Param.
            let is_param = viol
                .iter()
                .any(|(v2, k)| v2 == v && *k == ParViolation::Param);
            let name = self.vars.name(*v).to_string();
            let through = viol.iter().find_map(|(v2, k)| match k {
                ParViolation::ClosureWrite(c) if v2 == v => Some(*c),
                _ => None,
            });
            if let (false, Some(c)) = (is_param, through) {
                let closure = self.vars.name(c).to_string();
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "cannot write or mutate enclosing-scope variable '{name}' inside a \
                     parallel arm — the arm runs `{closure}`, a closure that writes it; an arm \
                     runs in an isolated worker, so a parallel arm may only READ enclosing \
                     state: call the closure before or after the block"
                );
            } else if is_param {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "cannot capture function parameter '{name}' inside a parallel arm — \
                     a parallel arm runs in an isolated worker with no safe access to the \
                     parent frame; copy '{name}' into a local before the block, or pass it \
                     to a function-call arm"
                );
            } else {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "cannot write or mutate enclosing-scope variable '{name}' inside a \
                     parallel arm — an arm runs in an isolated worker, so the write does not \
                     propagate (and heap mutation crashes); a parallel arm may only READ \
                     enclosing state, not write it"
                );
            }
        }
    }

    /// Recursive walk collecting capture violations in one arm (see
    /// `reject_unsound_parallel_captures`).  Reads of enclosing non-parameter
    /// locals are sound and are never flagged.
    fn collect_parallel_violations(
        &self,
        node: &Value,
        encl: &[bool],
        out: &mut Vec<(u16, ParViolation)>,
    ) {
        match node.unspan() {
            // Direct assignment target (scalar `=`/`+=`, vector concat-reassign).
            Value::Set(v, rhs) => {
                self.note_mutation(*v, encl, out);
                self.collect_parallel_violations(rhs, encl, out);
            }
            Value::TuplePut(v, _, rhs) => {
                self.note_mutation(*v, encl, out);
                self.collect_parallel_violations(rhs, encl, out);
            }
            // In-place / element / field mutation hides the host in args[0].
            Value::Call(d, args) => {
                let name = self.data.def(*d).name();
                // A copy writes into its second operand and reads the first.
                let into = usize::from(name == "OpCopyRecord");
                if is_mutating_op(name)
                    && let Some(host) = args.get(into).and_then(Value::base_var)
                {
                    self.note_mutation(host, encl, out);
                }
                // `@FR-C-Arms` — the same write made by a CALLEE: an enclosing heap local handed
                // to a parameter the function writes through (`at(c, 1)` bumping `c.calls`).
                // The worker's store is read-only, so the interpreter panicked and C let the
                // write land, where the direct `c.calls += 1` is refused.
                if self.data.loft_defined(*d) {
                    for (k, a) in args.iter().enumerate() {
                        if let Some(host) = Value::base_var(a)
                            && (self.vars.tp(host).heap_def_nr().is_some()
                                || matches!(self.vars.tp(host).base(), Type::Vector(..))
                                || crate::data::is_keyed(self.vars.tp(host)))
                            && crate::parser::callee_writes_param(*d, &self.data, k)
                        {
                            self.note_mutation(host, encl, out);
                        }
                    }
                }
                for a in args {
                    self.collect_parallel_violations(a, encl, out);
                }
            }
            // CallRef's first field is the var holding the fn-ref — a capture if
            // it is an enclosing parameter.
            Value::CallRef(v, args) => {
                self.note_param(*v, encl, out);
                self.note_closure_writes(*v, encl, out);
                for a in args {
                    self.collect_parallel_violations(a, encl, out);
                }
            }
            // Any reference to a var: flagged only if it is a captured parameter.
            Value::Var(v) | Value::TupleGet(v, _) | Value::FnRefDnr(v) => {
                self.note_param(*v, encl, out);
                self.note_closure_writes(*v, encl, out);
            }
            Value::FnRef(_, v, _) => self.note_param(*v, encl, out),
            // Container recursion.
            Value::Insert(ls) | Value::Tuple(ls) | Value::Parallel(ls) => {
                for x in ls {
                    self.collect_parallel_violations(x, encl, out);
                }
            }
            Value::Block(b) | Value::Loop(b) => {
                for x in &b.operators {
                    self.collect_parallel_violations(x, encl, out);
                }
            }
            Value::Return(b) | Value::Drop(b) | Value::Yield(b) => {
                self.collect_parallel_violations(b, encl, out);
            }
            Value::If(c, t, e) => {
                self.collect_parallel_violations(c, encl, out);
                self.collect_parallel_violations(t, encl, out);
                self.collect_parallel_violations(e, encl, out);
            }
            Value::Iter(_, a, b, c) => {
                self.collect_parallel_violations(a, encl, out);
                self.collect_parallel_violations(b, encl, out);
                self.collect_parallel_violations(c, encl, out);
            }
            _ => {}
        }
    }

    /// True if `v` was already defined when the parallel block opened — i.e. it
    /// is an enclosing-scope variable, not one declared inside an arm.
    fn is_enclosing(v: u16, encl: &[bool]) -> bool {
        (v as usize) < encl.len() && encl[v as usize]
    }

    /// Flag a write/mutation of an enclosing **user** local.  Compiler temps
    /// (`__work`/`__vdb`) carry the codegen for reads/format-strings and are not
    /// user captures.
    fn note_mutation(&self, v: u16, encl: &[bool], out: &mut Vec<(u16, ParViolation)>) {
        if Self::is_enclosing(v, encl) && self.is_user_var(v) {
            self.assert_enclosing_invariant(v);
            out.push((v, ParViolation::Mutation));
        }
    }

    /// `@FR-C-Arms`, P17-R1 — a closure made outside the arm, called or handed on inside it,
    /// writes the enclosing locals it captures and writes (a written capture is a link): each
    /// is an enclosing write.  The lambdas are those whose closure record is the local's.
    fn note_closure_writes(&self, v: u16, encl: &[bool], out: &mut Vec<(u16, ParViolation)>) {
        if !Self::is_enclosing(v, encl) || !matches!(self.vars.tp(v).base(), Type::Function(..)) {
            return;
        }
        let Some(cv) = self.vars.closure_var_of(v) else {
            return;
        };
        let Type::Reference(rec, _) = self.vars.tp(cv).base() else {
            return;
        };
        for (d, def) in self.data.definitions.iter().enumerate() {
            if def.closure_record != *rec {
                continue;
            }
            let Ok(d) = u32::try_from(d) else { continue };
            for name in crate::scopes::closure_written_captures(&self.data, d) {
                for w in 0..self.vars.count() {
                    if self.vars.name(w) == name
                        && Self::is_enclosing(w, encl)
                        && self.is_user_var(w)
                    {
                        out.push((w, ParViolation::ClosureWrite(v)));
                    }
                }
            }
        }
    }

    /// Flag a capture of an enclosing **parameter** (read or write both fault).
    fn note_param(&self, v: u16, encl: &[bool], out: &mut Vec<(u16, ParViolation)>) {
        if Self::is_enclosing(v, encl) && self.is_user_var(v) && self.vars.is_argument(v) {
            self.assert_enclosing_invariant(v);
            out.push((v, ParViolation::Param));
        }
    }

    /// Guard the `parse_parallel` enclosing-snapshot invariant.  A var the
    /// block-entry snapshot marked enclosing (`is_defined` was true at entry) must
    /// still read defined now — `is_defined` is monotonic across the block parse.
    /// If it does not, the snapshot has desynced from the var table and the
    /// enclosing/arm-local split is unsound.  (This catches `is_defined` being
    /// *cleared* mid-parse; it cannot catch it being *set* out of source order —
    /// that failure is undetectable from `is_defined` alone, which is what the
    /// `171-parallel-armlocal-ok.loft` compile guard exists for.)
    fn assert_enclosing_invariant(&self, v: u16) {
        debug_assert!(
            self.vars.is_defined(v),
            "parallel-capture invariant broken: enclosing var '{}' lost is_defined \
             mid-parse — the block-entry snapshot no longer matches the var table \
             (see parse_parallel)",
            self.vars.name(v)
        );
    }

    /// Whether `v` is a user variable that an arm could genuinely capture —
    /// excludes the codegen artefacts that `is_defined` would otherwise misread
    /// as enclosing:
    ///   * compiler temps, named with a leading `_` (`__work`, `__vdb`,
    ///     `_match_subj`, `_elm`, `_vector`) or a `#` (`i#index`, `i#next`);
    ///   * for-loop iteration variables (`was_loop_var`) — the loop desugar
    ///     marks them defined in pass 1, but the loop's own advance of its var
    ///     must not read as an enclosing write.
    fn is_user_var(&self, v: u16) -> bool {
        !self.vars.label(v).starts_with('_')
            && !self.vars.name(v).contains('#')
            && !self.vars.was_loop_var(v)
    }
}
