// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! `if` as an expression: parsing one with an expected type, the warning for a condition that is
//! always the same, and the direct null tests a branch reads.

use super::control::{
    ends_in_halt, guard_cannot_fall_through, is_block_divergent, yields_only_null,
};
use super::{Level, Parser, Type, Value, diagnostic_format, merge_dependencies, v_block, v_if};
use crate::variables::VarName;

impl Parser {
    /// Find `Set(x, fault_op)` statements whose null a FOLLOWING null-check owns, and swap
    /// the fault op to its silent `*Nullable` peer.
    ///
    /// This is `(E-Report)`'s guarded half: *"a GUARDED site (the operand of `??` / a
    /// following null-check) emits the silent `*Nullable` op and reports NOTHING (the guard
    /// owns the null)"*.  The swap suppresses both the log entry and the development-mode
    /// halt, because the Nullable peers never call `s.raise`.
    ///
    /// The check need not be the very next statement — it needs only to come before anything
    /// else touches the variable.  That is the soundness condition, and it is what the scan
    /// below encodes: skip siblings that neither read nor write `x`, then require the first
    /// one that DOES mention it to be an `if` testing it.  A statement that reads `x` first
    /// has already consumed the null, so a check after it does not own it; a statement that
    /// REASSIGNS `x` means the check tests a different value, and `reads_var` counts a write
    /// target too, so both stop the scan at the same place.
    ///
    /// ⚠ Deliberately an UNDER-approximation.  Widening the notion of "guarded" SUPPRESSES a
    /// diagnostic, so a wrong answer here goes silent, while a missed one is merely noisy —
    /// the two failure directions are not equally bad and the predicate leans to the loud one.
    pub(crate) fn rewrite_defended_fault_sites(&self, ops: &mut [Value]) {
        // Two-pass to avoid borrow conflicts.  First pass: collect
        // the indices of statements that need rewriting.  Second
        // pass: apply rewrites.
        let mut to_rewrite: Vec<usize> = Vec::new();
        for i in 0..ops.len() {
            let Value::Set(var, _) = ops[i].unspan() else {
                continue;
            };
            let var = *var;
            // Skip siblings that do not mention the variable at all.
            let mut j = i + 1;
            while j < ops.len()
                && (matches!(ops[j].unspan(), Value::Line(_)) || !ops[j].reads_var(var))
            {
                j += 1;
            }
            if j >= ops.len() {
                continue;
            }
            // The first sibling that mentions it must be an `if` TESTING it — or a `match`,
            // which reaches the value through ONE copy and so needs following.
            if self.first_read_is_a_test(&ops[j], var) {
                to_rewrite.push(i);
            }
        }
        for i in to_rewrite {
            if let Value::Set(_, source) = ops[i].unspan_mut() {
                Self::silence_guarded(source, &self.data);
            }
        }
        // The spelling with no binding at all — `v[i] == null` — is silenced where the
        // comparison is built ([`Self::rewrite_direct_null_test`]).
    }

    /// Is the first read of `var` that `node` evaluates the test of an `if` — the statement's
    /// own, or that of a value-`if` it is made of (`r = if x == null { 0 } else { x.n }`) — or
    /// a null test whose answer is the value (`absent = x == null`)?
    ///
    /// A later `x ?? d` is none: `(E-Report)` guards the OPERAND of `??`, and a read bound to a
    /// name before it is no operand, so it reports.
    fn first_read_is_a_test(&self, node: &Value, var: u16) -> bool {
        if self.is_null_test_of(node, var) {
            return true;
        }
        let first = |items: &[Value]| {
            items
                .iter()
                .find(|n| n.reads_var(var))
                .is_some_and(|n| self.first_read_is_a_test(n, var))
        };
        match node.unspan() {
            // (`x ?? d` answers `x` itself where its test holds, and guards no read before it.)
            Value::If(_, then, _) if matches!(then.unspan(), Value::Var(v) if *v == var) => false,
            Value::If(test, _, _) => self.tests_presence(test, var),
            Value::Set(v, value) => *v != var && self.first_read_is_a_test(value, var),
            Value::Return(value) | Value::Drop(value) => self.first_read_is_a_test(value, var),
            Value::Call(_, args) | Value::Insert(args) => first(args),
            Value::Block(bl) | Value::Loop(bl) => {
                self.block_null_tests_a_copy(&bl.operators, var) || first(&bl.operators)
            }
            _ => false,
        }
    }

    /// Does a condition ask, where it first reads `var`, whether `var` is there: a null test
    /// (`x == null`) or its truth (`x`, `!x`)?  Through `!`, `&&` and `||`.  Any other read hands
    /// the null on (`x == 3`, `f(x)`), so the read before it still owes its report.
    fn tests_presence(&self, test: &Value, var: u16) -> bool {
        if self.is_null_test_of(test, var) {
            return true;
        }
        match test.unspan() {
            // A tuple's truth, before its members are asked.
            Value::Var(v) => *v == var && matches!(self.vars.tp(var).base(), Type::Tuple(_)),
            Value::If(a, b, c) => [a, b, c]
                .into_iter()
                .find(|n| n.reads_var(var))
                .is_some_and(|n| self.tests_presence(n, var)),
            Value::Call(d, args) if args.len() == 1 => {
                let name = self.data.def(*d).name();
                name == "OpNot" && self.tests_presence(&args[0], var)
                    || name.starts_with("OpConvBoolFrom")
                        && matches!(args[0].unspan(),
                            Value::Var(v) | Value::TupleGet(v, _) if *v == var)
            }
            _ => false,
        }
    }

    /// Does this block copy `var` into a temp and then NULL-TEST that temp?
    ///
    /// `match x { null => … }` has no `Value::Match` in the IR: it lowers to a nested block
    /// whose first act is `_match_subj_N = x`, after which the arms test the TEMP. So the
    /// guard names a copy and the adjacency scan above, which looks for an `if` testing the
    /// variable itself, saw a `Block` and gave up — leaving a defended site reporting
    /// (`D-op-5`, the half the no-binding fix did not reach).
    ///
    /// Exactly ONE copy is followed, and only from the block's own first statement, so this
    /// stays adjacency rather than becoming dataflow.
    ///
    /// ⚠ The arm has to be a NULL test, not merely a test. `match x { 5 => … }` lowers to
    /// the same copy followed by `OpEqInt(subj, 5)` — the null flows into that comparison as
    /// an ordinary operand and on into the program, so that site still owes its report.
    fn block_null_tests_a_copy(&self, ops: &[Value], var: u16) -> bool {
        let Some(Value::Set(tmp, source)) = ops.first().map(Value::unspan) else {
            return false;
        };
        if !matches!(source.unspan(), Value::Var(v) if *v == var) {
            return false;
        }
        let tmp = *tmp;
        ops.iter().skip(1).any(
            |op| matches!(op.unspan(), Value::If(test, _, _) if self.is_null_test_of(test, tmp)),
        )
    }

    /// Is `test` a null check on `var` — in either spelling the IR uses?
    ///
    /// `x == null` reaches the IR as an equality against the null literal, and a `match`'s
    /// `null` arm as `OpNot(OpConvBoolFrom*(x))`. The second reads like a truthiness test and
    /// is not one: `op_conv_bool_from_long` is `val != i64::MIN`, so it asks precisely
    /// "is this not the null sentinel" and its negation is precisely "is this null".
    fn is_null_test_of(&self, test: &Value, var: u16) -> bool {
        // (A character is compared as its code point.)
        let is_var = |v: &Value| match v.unspan() {
            Value::Var(x) => *x == var,
            Value::Call(d, a) => {
                self.data.def(*d).name() == "OpConvIntFromCharacter"
                    && matches!(a[0].unspan(), Value::Var(x) if *x == var)
            }
            _ => false,
        };
        let (d, args) = match test.unspan() {
            Value::Call(d, args) => (*d, args),
            // A generic's test, made concrete per instance.
            Value::Block(bl) => {
                return [
                    Self::TV_NULLTEST_EQ,
                    Self::TV_NULLTEST_NE,
                    Self::TV_NULLCHECK,
                ]
                .contains(&bl.name)
                    && bl.operators.first().is_some_and(is_var);
            }
            // The test of an enum with fields: the handle, then the slot's first word.
            Value::If(handle, _, _) => {
                return matches!(handle.unspan(), Value::Call(d, a)
                    if self.data.def(*d).name() == "OpRefIsNull" && a.first().is_some_and(is_var));
            }
            _ => return false,
        };
        // `OpNot(OpConvBoolFrom*(var))`, or a reference's own test.
        if let [only] = args.as_slice() {
            return match only.unspan() {
                Value::Call(_, inner) if inner.len() == 1 => is_var(&inner[0]),
                _ => {
                    matches!(self.data.def(d).name(), "OpRefIsNull" | "OpVectorIsNull")
                        && is_var(only)
                }
            };
        }
        // `var == null` / `null == var`, in either order.
        args.len() == 2
            && args.iter().any(is_var)
            && args.iter().any(|a| {
                matches!(a.unspan(), Value::Call(n, inner) if inner.is_empty() && {
                    let name = self.data.def(*n).name();
                    name.starts_with("OpConv") && name.ends_with("FromNull")
                })
            })
    }

    /// Swap a fault-prone expression compared DIRECTLY against `null` to its silent
    /// Nullable peer, and answer whether one was found.
    ///
    /// `(E-Report)` gives the null to whatever guards it, and a test of the form
    /// `<expr> == null` guards `<expr>` completely: the null it produces is consumed by
    /// this comparison and nothing else can observe it. So the site owes no report.
    ///
    /// ⚠ Narrow deliberately, because widening "guarded" SUPPRESSES a diagnostic — an
    /// over-approximation goes quiet on real faults, while an under-approximation is only
    /// noisy. The test must be an equality against the null LITERAL (`OpConv*FromNull`,
    /// which is how a written `null` reaches the IR), so `if v[i] > 3` — which lowers to
    /// `OpLtInt(3, …)` with no such operand — cannot match it and still reports, as does a
    /// null that escapes to any other reader before its check.
    pub(crate) fn rewrite_direct_null_test(test: &mut Value, data: &crate::data::Data) -> bool {
        // `a || b` and `a && b` SHORT-CIRCUIT, so they reach the IR as a nested `if`
        // (`if a true else b`) rather than as a call — descend all three limbs, or a null
        // test in the second operand of an `||` is never seen.
        if let Value::If(cond, then, els) = test.unspan_mut() {
            let mut found = Self::rewrite_direct_null_test(cond, data);
            found |= Self::rewrite_direct_null_test(then, data);
            found |= Self::rewrite_direct_null_test(els, data);
            return found;
        }
        let Value::Call(def_nr, args) = test.unspan_mut() else {
            return false;
        };
        let name = data.def(*def_nr).original_name();
        // A condition is a tree, and the null test can sit anywhere in it —
        // `if v[i] == null || …` puts an `OpOr` on top.  Descend to FIND the comparison,
        // but rewrite only its DIRECT operand below, so a site whose null is consumed by
        // something else on the way (`f(v[i]) == null`, where `f` sees it) is not touched.
        if !(name.starts_with("Eq") || name.starts_with("Ne")) || args.len() != 2 {
            let mut found = false;
            for arg in args.iter_mut() {
                found |= Self::rewrite_direct_null_test(arg, data);
            }
            return found;
        }
        // A written `null` reaches the IR as a nullary `OpConv<Type>FromNull`, one per
        // scalar type — matched as the family so a new type joins without a list to update.
        let is_null_literal = |v: &Value| {
            matches!(v.unspan(), Value::Call(d, a) if a.is_empty() && {
                let n = data.def(*d).original_name();
                n.starts_with("Conv") && n.ends_with("FromNull")
            })
        };
        let guarded = if is_null_literal(&args[1]) {
            0
        } else if is_null_literal(&args[0]) {
            1
        } else {
            // An equality that is not against `null` guards nothing, but a null test may
            // still sit deeper inside its operands.
            let mut found = false;
            for arg in args.iter_mut() {
                found |= Self::rewrite_direct_null_test(arg, data);
            }
            return found;
        };
        Self::silence_guarded(&mut args[guarded], data);
        true
    }

    /// @PLN25 DN3 fault-op — read a non-zero divisor proof out of a parsed `if` condition.
    /// Returns the var slot proven non-zero in the THEN branch by `if v != 0` (`v` on either
    /// side of a `0` literal). Only `!= 0` narrows (the else of `if v == 0` is a later slice).
    /// @PLN25 DN3 fault-op — read a "divisor `v` is non-zero" proof from an `if` condition, with
    /// the branch it holds in: `v != 0` proves it in the THEN branch (`Some((v, true))`); `v == 0`
    /// proves it in the ELSE branch (`Some((v, false))`) — the common `if b == 0 { … } else { a / b }`
    /// safe-division idiom. Mirrors `narrowing_from_condition`'s then/else convention.
    /// `@FR-E-Truthy-1` — a truthiness position whose subject cannot be absent is CONSTANT.
    ///
    /// `LOFT.md` § Conversions states the language's rule — *"`false` and null are falsy;
    /// an `integer` holding its null, `i64::MIN`, is falsy; every other value is truthy"* — and the formal `(E-Truthy)`
    /// records only the `null` half.  The behaviour is documented and is NOT changing here: the
    /// silence at the call site was the defect, because the shape reads to a programmer as a
    /// test.  What is constant is a HEAP value that cannot be absent: `if v` on a non-optional
    /// `vector` or `text` always runs its THEN branch.
    ///
    /// `warning` rather than `advice` by the diagnostic tiers' split — ignoring it can produce a wrong
    /// RESULT, and did: `if !d { return -1; } … a / d` divides by zero because that guard never
    /// fires, which is what reverted the divisor family's truthy arm within the hour of its
    /// being written.
    ///
    /// Quiet on a NULLABLE subject, which is the cell that keeps this honest: `if x` on an
    /// `integer?` is a genuine presence test (measured — an absent one takes the ELSE branch),
    /// and is exactly what `(E-Truthy)` licenses.  Read through `Type::peel_optional`, the
    /// `@FR-N-Shape` home, because a bare `matches!(tp, Type::Optional(_))` is what
    /// `ir_walker_audit.py optional` counts as an OPAQUE site.
    fn warn_constant_condition(
        &mut self,
        tp: &Type,
        code: &Value,
        at: &crate::lexer::Position,
        kw: &str,
    ) {
        // Pass 1 parses every body a second time, so an unguarded report lands twice — measured
        // exactly 2x on every cell before this line existed.
        if self.first_pass || !crate::keys::constant_condition_enabled() {
            return;
        }
        // Two spellings of a vector VALUE reach here typed as something else, and are the same
        // constant (loft#1919, loft#1922): a vector slice, typed as the iterator it is lowered
        // from until `convert_condition` materialises it (`(Slice-Value)`: a FRESH vector),
        // and an untyped `[]`, whose element type is unknown.
        let slice_tp;
        let tp = if Self::is_untyped_empty_literal(code, tp) {
            slice_tp = Type::Vector(Box::new(Type::Unknown(0)), crate::data::Deps::none());
            &slice_tp
        } else if let Type::Iterator(elm, ..) = tp.base()
            && Self::slice_shaped(code)
        {
            slice_tp = Type::Vector(elm.clone(), crate::data::Deps::none());
            &slice_tp
        } else {
            tp
        };
        let (base, nullable) = tp.peel_optional();
        if nullable {
            return;
        }
        // An ALLOW-list of concrete types, not a deny-list of the ones to skip.  The gate is
        // deliberately this way round: a type missing from it costs the LINT, never a false
        // report — the same trade `src/opt/hoist.rs` makes, and the opposite of the
        // drifted mutation deny-lists once made.  Measured why: a deny-list
        // fired on `if got != want` inside the stdlib's own generics, where a comparison on a
        // BOUND type variable types as `AssertValue` rather than `boolean` at parse time — 32
        // false reports on an empty program, and a user generic is the same shape.  A type
        // variable is a `Reference` to its def, so there is no variant to exclude by name.
        // HEAP kinds only, and the exclusion is measured rather than cautious.  A SCALAR's
        // absent value is IN-BAND and reachable from a non-optional declaration — `LOFT.md`
        // § Conversions: *"an `integer` holding its null, `i64::MIN`, is falsy"* — so `if d` on a plain `integer` is a
        // genuine two-state test, not a constant: measured on both backends, an `integer`
        // holding `i64::MIN` takes the ELSE branch.  A heap value has no such in-band value;
        // it is falsy exactly when it is null (`heap-value-as-a-condition.loft`), and a
        // NON-optional one cannot be, so the condition really is constant.
        //
        // The scalar case is not un-linted, it is someone else's: `!x` on a scalar whose
        // declaration gave the sentinel up is `redundant-null-negation`, which reads
        // `IntegerSpec::non_null_reads_null` — the same question asked where the answer is
        // known.  Adding a type list here that re-answered it would be a second decoder.
        //
        // `text` is not on the list: its absence is in band too (`Type::non_null_slot_reads_null`
        // answers yes), so a `text` local, field or argument that `(N-Store)` let a null into
        // takes the ELSE branch of `if t`, and calling that condition constant was false.
        if !matches!(
            base,
            Type::Vector(_, _) | Type::Hash(_, _, _) | Type::Sorted(_, _, _) | Type::Index(_, _, _)
        ) {
            return;
        }
        let shown = match base {
            Type::Vector(elm, _) if elm.is_unknown() => "vector".to_string(),
            _ => base.source_name(&self.data),
        };
        diagnostic_at!(
            self.lexer,
            at,
            Level::Warning,
            code = "constant-condition",
            "a non-null `{shown}` is always true in a `{kw}` condition — a heap value is falsy \
             only when absent, and this one cannot be"
        );
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: "compare explicitly — `if d != 0`, `if len(v) > 0`, `if s != \"\"`".to_string(),
            condition: Some(
                "a value of this type has no `false` state, so the branch it guards always runs"
                    .to_string(),
            ),
            edit: None,
            concept: "truthiness",
            concept_ref: "@F12",
        });
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: "for a PRESENCE test the value must be nullable (`d: integer?`)".to_string(),
            condition: Some(
                "`(E-Truthy)` reads an absent value as false, which is the two-state test this \
                 spelling looks like"
                    .to_string(),
            ),
            edit: None,
            concept: "truthiness",
            concept_ref: "@F12",
        });
    }

    pub(crate) fn parse_if(&mut self, code: &mut Value) -> Type {
        // `@FR-F-Block` — take statement position from the caller and CLEAR it, so a value-`if`
        // nested inside a statement one (`if c { v = if d { 1 } else { 2 } }`) does not
        // inherit it.  Held across the arms in `arms_of_statement_construct`, which is what
        // the arm-agreement gate reads, and restored at exit so a sibling construct in the
        // same statement is unaffected.  Cleared HERE and not in `parse_if_expecting`,
        // because an `else if` CHAIN recurses through that one and its arms belong to the
        // same statement construct.
        let is_stmt = std::mem::replace(&mut self.stmt_if_pending, false);
        let outer_arms = std::mem::replace(&mut self.arms_of_statement_construct, is_stmt);
        let outer_direct = std::mem::replace(&mut self.in_direct_stmt_if, is_stmt);
        // `@FR-E-Uncomp-Seen` — open the fused-fit window.  This is the one site that knows
        // STATEMENT position, which is what the adjacency rule is about: only an `if` that
        // IS the next statement stands where the preceding store's fit status is still
        // reachable.  `parse_if_expecting` closes it the moment the condition is complete,
        // so a `!place` in the BODY reads the slot exactly as it always did.
        self.fit_in_condition = is_stmt && self.fit_armed.is_some();
        let r = self.parse_if_expecting(code, &Type::Unknown(0));
        self.fit_in_condition = false;
        self.in_direct_stmt_if = outer_direct;
        self.arms_of_statement_construct = outer_arms;
        r
    }

    /// [`parse_if`](Self::parse_if) with the type its THEN arm is expected to answer in:
    /// `Unknown` for an `if` that names its own type — every one an author opens — and the
    /// enclosing then arm's type for an `else if` CHAIN, whose arms are else arms and convert
    /// at their tails exactly as a plain `else` block does (@FR-N-Decl).
    #[expect(
        clippy::too_many_lines,
        reason = "the condition's facts, both arms and their join are read in source order over one set of narrowed names"
    )]
    fn parse_if_expecting(&mut self, code: &mut Value, expected: &Type) -> Type {
        let is_direct_stmt_if = std::mem::replace(&mut self.in_direct_stmt_if, false);
        let mut test = Value::Null;
        // loft#986 — the `{` after this condition opens a BLOCK; an empty `{ }` must not
        // read as a struct literal here.
        let outer_head = self.in_control_head;
        self.in_control_head = true;
        let cond_at = self.lexer.peek().position;
        // `@FR-F-Target-Pos` — a condition is no destination: a literal in it is text, never a
        // value the enclosing return position builds (`if t != "" {…}` in a `-> SqlText` body).
        let outer_expected = std::mem::replace(&mut self.expected, Type::Unknown(0));
        let tp = self.expression(&mut test);
        self.expected = outer_expected;
        let cond_fact = std::mem::take(&mut self.operand_fact);
        self.check_subject(&cond_fact, "branching on it"); // @PLN187
        self.in_control_head = outer_head;
        self.warn_constant_condition(&tp, &test, &cond_at, "if");
        // @PLN152 step 5 — the condition is complete, so the fused-fit window closes here:
        // the arms below, and an `else if` chain's own conditions, are past the pair.
        self.fit_in_condition = false;
        self.convert_condition_at(&mut test, &tp, Some(&cond_at));
        let neg_captures = std::mem::take(&mut self.is_neg_captures);
        let mut neg_bindings = std::mem::take(&mut self.is_neg_capture_bindings);
        let neg_pos = self.is_neg_capture_pos.take();
        // `@FR-N-Guard`: the THEN branch reads with what the condition proves where it holds.
        let then_facts = self.assume_condition(&test, true);
        let captures = self.take_is_captures();
        let mut true_code = Value::Null;
        let write_state = self.vars.save_and_clear_write_state();
        self.vars.clear_write_state();
        // The binds that reach the arms, and what each arm leaves (`Parser::link_binds`).
        let links = self.link_binds.clone();
        let mut true_type = self.parse_block("if", &mut true_code, expected);
        let true_links = self.links_left.take();
        // loft#2407, `@FR-Col-Cons` — an untyped `[]` (`Insert([Null])`, typed by an expectation
        // there is none of) takes its element from the other arm: read as unknown, as a `null`
        // arm is, so the `else` is read for its own type and the `[]` built as that vector.
        let true_is_empty_literal = self.block_tail_empty_literal;
        let true_fact = std::mem::take(&mut self.operand_fact); // @PLN187
        let mut false_fact = crate::data::AliasFact::Empty;
        let true_is_null_literal = self.block_tail_null_literal;
        // The then arm IS a null: the literal, or a value typed `null` (a constant).  On pass 1
        // the code cannot say so — see `first_pass_null_arm`.
        let true_is_null = true_is_null_literal || matches!(true_type.base(), Type::Null);
        self.place_is_captures(captures, &mut true_code);
        // …and the ELSE branch with what it proves where it fails (`if v == null { … } else {
        // v.f }`, `if b == 0 { … } else { a / b }`, `if i >= len(v) { … } else { v[i] }`).
        self.forget_facts(then_facts);
        let else_facts = self.assume_condition(&test, false);
        let mut false_type = Type::Void;
        // Read before the else arm is parsed, as the then arm's is (`peek_literal_null_block`).
        let mut false_is_null_literal = false;
        let mut false_code = Value::Null;
        // What an `else if` CHAIN borrows, when its type is not adopted as `false_type`.
        let mut chain_borrow: Option<Type> = None;
        // @PLN25 DN1: whether there is a REAL user `else`. An if-WITHOUT-else in value position is
        // already an error and synthesises a `null` else for recovery; the DN1 widening below must
        // NOT treat that synthesised null as a nullable branch (it would add a spurious `τ?`).
        let had_else = self.lexer.has_token("else");
        // `(Slice-Value)` — a THEN arm whose value is a vector slice is the fresh vector, owed
        // at every value position (`Parser::slice_shaped` already walks `if` arms).  Left the
        // iterator it is lowered from, it typed the whole `if` as an iterator and the else arm's
        // vector was refused as a generator body's discarded tail.  Only where an
        // else follows: an `if` without one has no value.
        if had_else {
            true_type = self.slice_arm_as_vector(&mut true_code, true_type);
        }
        // Where the else arm starts: a tuple arm pair that does not join is reported there.
        let else_pos = *self.lexer.pos();
        if had_else {
            let mut neg_aliases: Vec<(String, Option<u16>)> = Vec::new();
            for (name, v_nr) in &neg_captures {
                let old = self.name_capture(name, *v_nr);
                neg_aliases.push((name.clone(), old));
            }
            self.set_link_binds(links);
            self.vars.restore_write_state(&write_state);
            self.vars.clear_write_state();
            // A bare-`null` THEN arm has no type of its own — it adopts the sibling's,
            // whatever the sibling turns out to be.  Marked BEFORE the sibling is
            // parsed, because parsing it is what makes that type available.
            // loft#1682 — a then arm answering a tuple WITH a `null` member has no type of
            // its own either: the member is the sibling's to name, and the two join
            // element-wise once the sibling is parsed (`join_tuple_arms`).
            let then_tuple_nulls: Option<Type> = if self.tuple_join_open(&true_type) {
                Some(true_type.clone())
            } else {
                None
            };
            // `@FR-C-Never` — a then arm that ends in a halt answers nothing: it takes the
            // sibling's type, as a `null` arm does, and the value behind its halt below.
            if matches!(true_type.base(), Type::Void) && ends_in_halt(&self.data, &true_code) {
                true_type = Type::Never;
            }
            // A then arm that never finishes by a construct of its own — a `match` whose every
            // arm leaves — keeps that construct: it is the arm's code, not a `null` to retype.
            let then_never = matches!(true_type.base(), Type::Never);
            if matches!(true_type, Type::Null | Type::Never)
                || then_tuple_nulls.is_some()
                || true_is_empty_literal
            {
                true_type = Type::Unknown(0);
            }
            if self.lexer.has_token("if") {
                // An `else if` CHAIN is a sibling like any other.  Its
                // result type used to be discarded here, so `if a { null } else if b
                // { null } else { [n] }` left the whole chain typed by its untyped
                // first arm and answered `null` for EVERY input — the value arm was
                // unreachable, on both backends and on released 2026.8.0.  A THEN arm
                // that already names the merged type keeps `false_type` at `Void`
                // exactly as before; nothing downstream reads the chain's type there.
                // @FR-N-Decl — the chain's arms are ELSE arms, and an else arm answers in
                // the then arm's type or is refused, at its own tail, through the same
                // `parse_block` conversion the plain `else` block below takes.  The chain
                // used to be parsed expecting nothing, so its value was never held to the
                // type this expression reports: `if a { 1 } else if b { 2.5 } else { 3 }`
                // into an `integer` read the float's bits as a number, and `if a { p } else
                // if b { p + q } else { q }` put 260 into a `u8` — a local, an argument and
                // a return alike, both backends.  A statement `if` (a `Void`
                // then arm) expects nothing of its chain, as before; a then arm that names
                // no type yet (`null`, a return) adopts the chain's, as before.
                let chain_expected = if matches!(true_type, Type::Void) {
                    Type::Unknown(0)
                } else {
                    self.sibling_arm_expectation(&true_type)
                };
                let mut chain_type = self.parse_if_expecting(&mut false_code, &chain_expected);
                let chain_links = std::mem::take(&mut self.link_binds);
                self.join_link_binds(true_links.unwrap_or_default(), Some(chain_links));
                // The same rule for an `else if` chain: its value is the nested `if`.
                if self.mixed_null_spellings(&true_type, &chain_type, false) {
                    self.read_arm_through_tag(&mut true_code, &mut true_type);
                } else if self.mixed_null_spellings(&chain_type, &true_type, true_is_null) {
                    self.read_arm_through_tag(&mut false_code, &mut chain_type);
                }
                if let Some(fit) = self.arm_fits_named_width(&true_type, &false_code, &chain_type) {
                    chain_type = fit;
                }
                false_fact = std::mem::take(&mut self.operand_fact);
                if true_type == Type::Unknown(0) {
                    false_type = chain_type;
                } else {
                    // @FR-C-Var — a chain whose arms are OTHER variants of the then arm's
                    // enum joins to that enum, exactly as the plain else below does; the
                    // inner `if` has already joined its own two arms, so the chain arrives
                    // as the enum or as one sibling variant.
                    let variant_enum = self.variant_parent_enum(&true_type);
                    if let Some(enum_tp) = &variant_enum
                        && self.joins_to_enum(enum_tp, &true_type, &chain_type)
                    {
                        true_type = enum_tp.clone();
                    }
                    // @FR-I-Widen — a chain that joined WIDER than the then arm widens the then
                    // arm to it: `if a { 1 } else if b { 2.5 } else { 3 }` is float.
                    if let Some(joined) = Self::numeric_join(&true_type, &chain_type) {
                        let from = true_type.clone();
                        self.convert_arm_tail(&mut true_code, &from, &joined);
                        true_type = joined;
                    }
                    if let Some(joined) =
                        self.join_wider_record(&true_type, &mut false_code, &mut chain_type)
                    {
                        true_type = self.reconvert_arm(&mut true_code, &mut true_type, &joined);
                    }
                    // loft#978 — the chain's TYPE deliberately stays out of `false_type`
                    // (above), but what it BORROWS is still a value this if-expression can
                    // deliver, so it has to reach the join below.  Without it an
                    // `else if` arm yielding a container view was erased by a plain
                    // `if` arm yielding a fresh record, and the local read as owned.
                    chain_borrow = Some(chain_type);
                }
            } else {
                // @FR-C-Var — an `else` arm is checked against the ENUM, not against its
                // SIBLING.  `types.md (C-Var)` licenses `Reference(S) ⤳ Enum(E)` for
                // `S ∈ variants(E)` and licenses nothing between two variants, so handing
                // the then-arm's type down asked a question the rules do not answer:
                // `if c { E::A { … } } else { E::B { … } }` was refused *"expected A, got B
                // on else"* while `match` — which lowers to this very node — accepted the
                // identical join.  `match` gets this right by expecting
                // `Unknown` per arm; an `if` cannot, because its else arm needs the
                // sibling's type for `null` / `[]` / a bare variant name.  The enum is the
                // type that serves both: it is what the arms actually join to, and it still
                // carries the context those spellings need.
                let variant_enum = self.variant_parent_enum(&true_type);
                false_type = self.parse_block(
                    "else",
                    &mut false_code,
                    &self.sibling_arm_expectation(&true_type),
                );
                let false_links = self.links_left.take();
                self.join_link_binds(true_links.unwrap_or_default(), false_links);
                false_fact = std::mem::take(&mut self.operand_fact);
                false_is_null_literal = self.block_tail_null_literal;
                // `@FR-L-Null-Which` — a tagged `__nullable<S>` arm joined with a bare `null` leaves
                // its slot HERE: the join is a value, and a value of `S?` outside a slot is the
                // pointer, `nullref` for absence.  Left in the slot's spelling, the `null` arm
                // answered the pointer sentinel into a join typed as the slot, and the consumer
                // projected the payload past a tag it never tested: `if k == 0 { h.a } else {
                // null }` with `h.a` absent answered a default record (`n == 0`), on every backend.
                // Two slot arms keep the slot's spelling and are read once at the consumer.
                if self.mixed_null_spellings(&true_type, &false_type, false_is_null_literal) {
                    self.read_arm_through_tag(&mut true_code, &mut true_type);
                } else if self.mixed_null_spellings(&false_type, &true_type, true_is_null) {
                    self.read_arm_through_tag(&mut false_code, &mut false_type);
                }
                // loft#2545 — an empty literal `[]` beside a then arm of no type yet (on pass 1 a
                // forward callee) names no type either: it answers `Unknown`, as the same `[]`
                // does as a THEN arm (`true_is_empty_literal`).  Parsed against `Unknown` it came
                // back `void`, the `if` adopted it, and `m = if … { mk(t) } else { [] }` bound
                // `m` as void on pass 1 — then refused its vector on pass 2.
                if self.block_tail_empty_literal
                    && true_type == Type::Unknown(0)
                    && false_type == Type::Void
                {
                    false_type = Type::Unknown(0);
                }
                // loft#2066 — a NAMED-width sibling expects nothing of this arm
                // (`arm_expectation`), so a bare `null` here takes the sibling's typed null, as
                // it did when the sibling was its expectation: native reads an untyped one as 0.
                // A nullable sibling is expected as `integer?` already, so it needs nothing here.
                let named_width = !matches!(true_type, Type::Optional(_))
                    && matches!(true_type.base(), Type::Integer(sp) if sp.forced_size.is_some());
                if false_is_null_literal
                    && named_width
                    && let Value::Block(bl) = &mut false_code
                    && let Some(last) = bl.operators.last_mut()
                {
                    *last = self.null_value(&true_type);
                    bl.result = true_type.clone();
                    false_type = true_type.clone();
                }
                if let Some(fit) = self.arm_fits_named_width(&true_type, &false_code, &false_type) {
                    false_type = fit;
                } else if Self::misfits_named_width(&true_type, &false_type)
                    || (named_width
                        && matches!(false_type.base(), Type::Void)
                        && !self.arms_of_statement_construct)
                {
                    self.refuse_misfit("else", &false_type, &true_type, &else_pos);
                }
                // loft#1540 — two functions join to the parameters BOTH declare `const`: the
                // value is whichever arm ran, so the expression promises no more than either.
                if let (Some(tc), Some(fc)) =
                    (true_type.function_consts(), false_type.function_consts())
                    && tc.common(fc) != tc
                {
                    true_type = true_type.with_function_consts(tc.common(fc));
                }
                // @FR-C-Var — two DIFFERENT variants of one enum join to the ENUM, and
                // that is this expression's type.  `parse_block` accepted the sibling arm
                // and kept its own type (see its `arm_joins_to_enum` carve-out); deciding
                // the join is this site's half, because only here are both arms in hand.
                //
                // The widening is what keeps the acceptance sound.  Left at the then-arm's
                // variant, `v: A = if c { E::A { … } } else { E::B { … } }` would be
                // accepted and a slot declared as one variant would hold another, read at
                // this variant's offsets (loft#980's class).  Two arms of the SAME variant
                // widen nothing, so a variant-typed destination stays legal for them.
                if let Some(enum_tp) = &variant_enum
                    && self.joins_to_enum(enum_tp, &true_type, &false_type)
                {
                    true_type = enum_tp.clone();
                }
                // ...and when the arms really are two DIFFERENT variants, the join is the
                // ENUM, so that is this expression's type.  Keeping the then-arm's variant
                // would let `v: A = if c { E::A { … } } else { E::B { … } }` through — a
                // slot declared as one variant holding another, whose fields are read at
                // this variant's offsets (loft#980's class).  `(C-Var)` converts the enum
                // to nothing narrower, so the declaration is refused where it belongs.
                //
                // Two arms of the SAME variant keep that variant: nothing was widened, and
                // a `v: A` destination stays legal for them.
                if let Some(enum_tp) = &variant_enum
                    && self.joins_to_enum(enum_tp, &true_type, &false_type)
                {
                    true_type = enum_tp.clone();
                }
                // @FR-I-Widen — an else arm WIDER than the then arm (`block_result` kept its
                // own type) makes the join that wider type, and the then arm converts to it
                // exactly as an else arm converts to a wider then arm.
                if let Some(joined) = Self::numeric_join(&true_type, &false_type) {
                    let from = true_type.clone();
                    self.convert_arm_tail(&mut true_code, &from, &joined);
                    true_type = joined;
                }
                // `@FR-T-Record` (loft#3486) — an else arm with a `null` in its tuple beside a call's
                // record: the join is the record with room for both, and both arms are built into it.
                if let Some(joined) =
                    self.join_wider_record(&true_type, &mut false_code, &mut false_type)
                {
                    true_type = self.reconvert_arm(&mut true_code, &mut true_type, &joined);
                }
            }
            if true_type == Type::Unknown(0)
                && true_is_null
                && then_tuple_nulls.is_none()
                && matches!(false_type, Type::Never)
            {
                // `@FR-C-Never` — an else that never finishes gives the then arm's
                // `null` nothing to adopt: the join is `null` (`merge_dependencies` defers to
                // it), and the `null` keeps its own type for the conversion that types it.
                // Adopting the else's `never` typed the whole `if` as never finishing, so no
                // conversion reached the null and the arm pushed nothing.
                true_type = Type::Null;
            } else if true_type == Type::Unknown(0) {
                if let Some(orig) = &then_tuple_nulls {
                    // loft#1682 — both tails take the element-wise join.  A pair that does not
                    // join is REFUSED here, as the plain else arm is: the tail conversion below
                    // only answers whether it converted and reports nothing, so leaving it to
                    // that read `(Tri {…}, 2)` at `(Circle, integer)`'s offsets in silence.  The
                    // sibling's type is kept for recovery.
                    let joined = if let Some(j) =
                        self.join_record_beside_open(orig, &mut false_code, &mut false_type)
                    {
                        j
                    } else if let Some(j) = self.join_tuple_arms(orig, &false_type) {
                        j
                    } else {
                        if !self.first_pass
                            && !matches!(
                                false_type.base(),
                                Type::Void | Type::Never | Type::Null | Type::Unknown(_)
                            )
                        {
                            let want = orig.source_name(&self.data);
                            let have = false_type.source_name(&self.data);
                            diagnostic_at!(
                                self.lexer,
                                &else_pos,
                                Level::Error,
                                "expected {want}, got {have} on else"
                            );
                        }
                        false_type.clone()
                    };
                    let first = self.convert_arm_tail(&mut true_code, orig, &joined);
                    if Self::record_tuple_def(&self.data, &joined).is_none() {
                        let false_orig = false_type.clone();
                        self.convert_arm_tail(&mut false_code, &false_orig, &joined);
                    }
                    false_type = joined.joined_deps(&self.arm_join_type(&true_code, &first));
                } else if let Value::Block(bl) = &mut true_code
                    // The empty arm a capture list took the place of (`never`) holds nothing
                    // to give the sibling's type.
                    && !bl.operators.is_empty()
                {
                    let p = bl.operators.len() - 1;
                    // A then arm of no type yet is a `null`, or on pass 1 an expression pass 1
                    // cannot type (`first_pass_null_arm`): only the null takes the sibling's null.
                    if then_never
                        || bl
                            .operators
                            .last()
                            .is_some_and(|o| ends_in_halt(&self.data, o))
                    {
                        // `@FR-C-Never` — the halt stays, the sibling's null goes behind it.
                        bl.operators.push(self.null_value(&false_type));
                    } else if true_is_empty_literal
                        && matches!(false_type.base(), Type::Vector(_, _))
                    {
                        bl.operators[p] = self.empty_vector_value(&false_type);
                    } else if !is_block_divergent(&bl.operators)
                        && (true_is_null || !self.first_pass)
                    {
                        // loft#936 — `null_value`, not `null`: the arm's null travels
                        // to the merge on the eval stack, so a COLLECTION arm needs the
                        // DbRef sentinel.  `null`'s catch-all answers a bare
                        // `Value::Null`, which pushes nothing, and the join then read an
                        // uninitialised 12-byte slot as a live reference.
                        let typed = self.null_value(&false_type);
                        if !matches!(bl.operators[p].unspan(), Value::Null)
                            && yields_only_null(&self.data, &bl.operators[p])
                        {
                            // An arm of no type that is no `null` literal — a nested `match`
                            // whose paths answer null or return — keeps its code.
                            bl.operators.push(typed);
                        } else {
                            bl.operators[p] = typed;
                        }
                    }
                    bl.result = false_type.clone();
                }
                true_type = false_type.clone();
            }
            if !neg_bindings.is_empty() {
                if let Value::Block(bl) = &mut false_code {
                    neg_bindings.append(&mut bl.operators);
                    bl.operators = neg_bindings;
                } else {
                    neg_bindings.push(false_code);
                    false_code = v_block(neg_bindings, false_type.clone(), "else_is_not");
                }
            }
            for (name, old) in neg_aliases.into_iter().rev() {
                if let Some(old_nr) = old {
                    self.vars.set_name(VarName::written(&name), old_nr);
                } else {
                    self.vars.remove_name(VarName::written(&name));
                }
            }
        } else {
            self.vars.restore_write_state(&write_state);
            if !neg_captures.is_empty() {
                let diverges = matches!(&true_code, Value::Block(bl)
                    if guard_cannot_fall_through(&self.data, &bl.operators))
                    || matches!(true_type.base(), Type::Never);
                if is_direct_stmt_if && diverges {
                    self.pending_guard_captures = Some((neg_captures, neg_bindings));
                } else if !self.first_pass {
                    let names: Vec<&str> = neg_captures.iter().map(|(n, _)| n.as_str()).collect();
                    let msg = crate::diagnostics::diagnostic_format(
                        Level::Error,
                        format_args!(
                            "field capture `{{ {} }}` on `is not` requires an `else` branch or a \
                             diverging body (`return`, `break`, `continue`, or `panic`)",
                            names.join(", ")
                        ),
                    );
                    if let Some(p) = neg_pos {
                        self.lexer.pos_diagnostic(Level::Error, &p, &msg);
                    } else {
                        diagnostic!(self.lexer, Level::Error, "{msg}");
                    }
                }
            }
            if !matches!(true_type, Type::Void | Type::Never) {
                if !self.first_pass {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "If-expression produces a value but has no else clause; add an else branch or make the body a statement"
                    );
                }
                false_code = v_block(vec![self.null_value(&true_type)], true_type.clone(), "else");
            }
        }
        self.vars.restore_write_state(&write_state);
        // Both branches parsed: the proof holds only inside the if/else, not after it.
        self.forget_facts(else_facts);
        // @PLN25 DN1: a branch that yields a bare `null` makes the if-expression NULLABLE — its
        // result widens to `Optional(τ)` where τ is the non-null SCALAR sibling's type. The bare
        // null is otherwise coerced to the sibling's typed-null sentinel and the if types as a
        // plain `τ`, hiding the nullability; widening here lets the existing DN3 `(N-Store)` force
        // the caller to declare `τ?` or discharge. Only fires when exactly one branch yields null
        // and the other is a non-null scalar (heap types stay nullable; both-null stays as-is).
        let mut result_tp = merge_dependencies(&true_type, &false_type);
        // `@FR-I-Join` — the two arms' integer ranges join to their union.
        if let Some(union) = self.integer_arm_union(&true_type, &false_type) {
            // An arm held in 32 bits cannot carry a union past i32 (`arm_held_below`).
            if self.arm_held_below(&true_type, &union) {
                let from = true_type.clone();
                self.convert_arm_tail(&mut true_code, &from, &union);
                true_type = union.clone();
            }
            if self.arm_held_below(&false_type, &union) {
                let from = false_type.clone();
                self.convert_arm_tail(&mut false_code, &from, &union);
                false_type = union.clone();
            }
            result_tp = union;
        }
        // ...and so does an `else if` CHAIN, which is an arm too: its arms are
        // parsed expecting the full `integer` (`arm_expectation`), so its range has to reach
        // the join, or a declared destination checks only the then arm's.
        if let Some(chain) = &chain_borrow
            && let Some(union) = self.integer_arm_union(&result_tp, chain)
        {
            // The chain's own arms widened inside it; the then arm widens here.
            if self.arm_held_below(&true_type, &union) {
                let from = true_type.clone();
                self.convert_arm_tail(&mut true_code, &from, &union);
                true_type = union.clone();
            }
            result_tp = union;
        }
        if let Some(chain) = &chain_borrow {
            result_tp = result_tp.joined_deps(chain);
        }
        // `@FR-N-Join`: the join is OPTIONAL iff SOME arm is.  `merge_dependencies`
        // takes the THEN arm's shape and merges only the deps, so a nullable arm on the other
        // side was joined away: `x: integer = if c { 1 } else { maybe(k) }` typed the join
        // `integer`, the destination's `(N-Store)` teeth had nothing to bite, and a declared
        // non-null slot held null with no diagnostic on either backend — including `u8`, where
        // `(N-Store)` is a hard ERROR precisely because the null collides with a real value.
        //
        // The `null` LITERAL in the same position was always caught, by the DN1 walkers just
        // below: they match the `OpConv*FromNull` node the literal lowers to.  A nullable-TYPED
        // value produces no null-shaped node at all, so nothing asked about it — one notion, two
        // spellings, one of them looked for.  This asks the TYPE, which is the spelling-free
        // form of the same question, and it runs BEFORE the DN1 block so neither double-wraps.
        //
        // Widening here rather than at the arm keeps `(N-Decl)` / `(N-Store)` as the things that
        // REPORT: the destination compares its declaration against an honest join and speaks for
        // itself, so every store site — a declared local, a field, a return — is covered by the
        // teeth it already had, and a `τ?` destination stays legal and silent.
        //
        // An `else if` CHAIN counts as an arm here, because it IS one, and
        // its type reaches this point in `chain_borrow` rather than in `false_type` (the chain
        // deliberately keeps its SHAPE out of the join; only what it borrows was being read).
        // Left out, `if a { 1 } else if b { 2 } else { maybe(k) }` and every `match` with more
        // than two arms stayed silent, since a `match` lowers to exactly this nesting.
        if had_else
            && crate::keys::pln25_dn1_enabled()
            && !matches!(result_tp, Type::Optional(_))
            && (matches!(true_type, Type::Optional(_))
                || matches!(false_type, Type::Optional(_))
                || chain_borrow
                    .as_ref()
                    .is_some_and(|c| matches!(c, Type::Optional(_))))
        {
            result_tp = Type::optional(result_tp);
        }
        if had_else && crate::keys::pln25_dn1_enabled() && !matches!(result_tp, Type::Optional(_)) {
            let t_null = self.branch_yields_null(&true_code)
                || Self::first_pass_null_arm(self.first_pass, true_is_null);
            let f_null = self.branch_yields_null(&false_code)
                || Self::first_pass_null_arm(self.first_pass, false_is_null_literal);
            if t_null != f_null {
                let other = if t_null { &false_type } else { &true_type };
                if Self::is_non_null_scalar(other) {
                    result_tp = Type::optional(other.clone());
                }
            }
            // A struct, collection or enum sibling: the arm written `{ null }`, read from the
            // source before the arm was parsed (`peek_literal_null_block`).
            let (t_lit, f_lit) = (true_is_null_literal, false_is_null_literal);
            if !matches!(result_tp, Type::Optional(_)) && t_lit != f_lit {
                let other = if t_lit { &false_type } else { &true_type };
                if !Self::is_non_null_scalar(other) && Self::null_arm_widens(other) {
                    result_tp = Type::optional(other.clone());
                }
            }
        }
        *code = v_if(test, true_code, false_code);
        // @PLN187 — an `if` that yields a value carries what its branches yield.
        if had_else && !matches!(result_tp.base(), Type::Void | Type::Never) {
            self.settle_join(&[true_fact, false_fact]);
        } else if self.abstract_on() {
            self.produced = Some(crate::data::AliasFact::Plain);
        }
        self.operand_fact = self.produced.clone().unwrap_or_default();
        // loft#1019 — an arm that OWNS what it yields needs a home in this frame when
        // the merged type is a view (`Parser::own_joined_call_arms`).
        self.own_joined_call_arms(code, &mut result_tp);
        result_tp
    }
}
