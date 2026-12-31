// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! What a condition proves and where it holds: the null facts an `if` condition, a match guard
//! or a `for` range establishes (`@FR-N-Guard`), the sign, variant and divisor proofs the domain
//! checks read (`@FR-N-Domain`), and the fact stacks they are pushed to and taken back from.
//! A part of control flow split out of `control.rs`; the others are listed there.

use super::{Parser, Value};
use crate::variables::VarName;

/// What ended a proof about `v`: a write to its place, or `v = &E`, which only points it elsewhere.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct ProofWrite {
    v: u16,
    place: bool,
}

/// Where the parser's fact stacks stood before a condition's facts were assumed
/// ([`Parser::assume_condition`]); [`Parser::forget_facts`] truncates them back to it.
#[must_use]
#[derive(Clone, Copy)]
pub(crate) struct FactMark([usize; 8]);

/// The fact stacks of one function, held aside while a lambda's body is parsed.
#[derive(Clone)]
pub(crate) struct Facts {
    present: Vec<u16>,
    projections: Vec<Value>,
    divisors: Vec<u16>,
    signs: Vec<(u16, super::Sign)>,
    variants: Vec<(Value, Vec<i32>)>,
    indices: Vec<(u16, crate::variables::VecKey)>,
    null_side: Vec<u16>,
    counters: Vec<(u16, (i64, i64))>,
}

/// `@FR-N-Guard` × `@FR-L-CapScalar` — what a lambda's body knows of its captures.  A capture is
/// the value at the closure's build, so a proof that holds there holds for it, and a guard in the
/// body proves it as it proves a local, for as long as nothing the body does can write it.
#[derive(Default)]
pub(crate) struct CaptureProofs {
    /// The names the enclosing body had proven present where the lambda is written.
    pub(crate) present: Vec<String>,
    /// The captures that are a `&` parameter's place, which code outside the closure writes.
    pub(crate) links: Vec<String>,
    /// Each capture read so far on pass 2, as the read of its record field; the key its proofs
    /// are kept under is [`capture_key`] of its place here.
    pub(crate) reads: Vec<(Value, String)>,
    /// The captures declared with a `?` that a proof read without it, as those reads.
    pub(crate) proven: Vec<Value>,
}

impl CaptureProofs {
    /// Was `name` proven present where the lambda is written, and is it no `&` parameter's place?
    pub(crate) fn holds_at_build(&self, name: &str) -> bool {
        self.present.iter().any(|n| n == name) && !self.links.iter().any(|n| n == name)
    }
}

/// The number the proofs of capture read `nr` are kept under: counted down from the top, where
/// no variable of a function is numbered, `u16::MAX` itself being the mark of an ended proof.
fn capture_key(nr: usize) -> u16 {
    u16::MAX - 1 - u16::try_from(nr).unwrap_or(u16::MAX - 1)
}

impl Parser {
    /// The PROJECTION a condition proves non-null, and on which side — the expression twin of
    /// [`Self::narrowing_from_condition`], which answers for a NAME.
    ///
    /// `if !db.map[k] { … } else { … }` proves `db.map[k]` non-null in the ELSE arm, and there
    /// is no variable to record it against.  That shape is why `(N-Prop)` could not land:
    /// `@FR-Col-Lookup` makes the lookup `τ?`, `(N-Prop)` makes `.val` on it `τ?`, and the
    /// guard cleared nothing because it cleared names.  Measured over the whole suite, it was
    /// the ONLY shape that broke — the `?`, `??` and `if x != null` cures were all already
    /// clean, so this is the last one.
    ///
    /// Deliberately narrow: the operand must be a CALL (a lookup or a field read), never a
    /// bare `Var` — a name is [`Self::narrowing_from_condition`]'s to answer, and answering it
    /// here as well would put one fact in two lists with two lifetimes.
    pub(crate) fn projection_narrowing_from_condition(
        &self,
        test: &Value,
    ) -> Option<(Value, bool)> {
        let Value::Call(op, args) = test.unspan() else {
            return None;
        };
        let name = self.data.def(*op).name();
        let is_projection = |v: &Value| matches!(v.unspan(), Value::Call(_, _));
        // `if !<proj>` — the negated truthy test, so the projection is non-null on the ELSE
        // side.  This is the corpus idiom (`if !db.map[k] { -1 } else { db.map[k].val }`).
        if name == "OpNot"
            && args.len() == 1
            && let Value::Call(inner_op, inner_args) = args[0].unspan()
            && self
                .data
                .def(*inner_op)
                .name()
                .starts_with("OpConvBoolFrom")
            && inner_args.len() == 1
            && is_projection(&inner_args[0])
        {
            return Some((inner_args[0].unspan().clone(), false));
        }
        // `if <proj>` — the plain truthy test, non-null on the THEN side.
        if name.starts_with("OpConvBoolFrom") && args.len() == 1 && is_projection(&args[0]) {
            return Some((args[0].unspan().clone(), true));
        }
        // A heap projection tests through its own op, like the name case one door over.
        if name == "OpNot"
            && args.len() == 1
            && let Value::Call(inner_op, inner_args) = args[0].unspan()
            && matches!(
                self.data.def(*inner_op).name(),
                "OpRefIsNull" | "OpVectorIsNull"
            )
            && inner_args.len() == 1
            && is_projection(&inner_args[0])
        {
            return Some((inner_args[0].unspan().clone(), true));
        }
        if matches!(name, "OpRefIsNull" | "OpVectorIsNull")
            && args.len() == 1
            && is_projection(&args[0])
        {
            return Some((args[0].unspan().clone(), false));
        }
        None
    }

    /// @PLN25 DN3 flow-narrowing — read a non-null proof out of a parsed `if` condition.
    /// Returns `(var, non_null_in_then)`: `v != null` / `if v` (truthy) narrow `v` in the
    /// THEN branch (`true`); `v == null` narrows `v` in the ELSE branch (`false`). The null
    /// side of a comparison is any `OpConv*FromNull()` (the parser's typed-null lowering).
    /// `@FR-N-Guard` — the condition an `assert` statement proves on its fall-through, in either
    /// lowering [`Parser::parse_call_diagnostic`] gives it: a call to `n_assert`, or the
    /// `"assert"` block that tests the condition before building a message.  `None` for any
    /// other statement.
    pub(super) fn assert_condition<'v>(&self, n: &'v Value) -> Option<&'v Value> {
        match n.unspan() {
            Value::Call(d, args) if *d == self.data.def_nr("n_assert") => args.first(),
            Value::Block(bl) if bl.name == "assert" => match bl.operators.as_slice() {
                [only] => match only.unspan() {
                    Value::If(test, _, _) => Some(test),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        }
    }

    /// `@FR-N-Guard` — every null fact a condition proves, [`Self::narrowing_from_condition`]'s
    /// facts read through `&&` and `||`.  `a && b` lowers to `if a { b } else { false }`: where
    /// it is TRUE both operands are, so it proves what each proves true
    /// (`len(c) >= cap && t != null`).  `a || b` is `if a { true } else { b }`: where it is
    /// FALSE both are, so it proves what each proves false (`t == null || u == null` guarding
    /// a return).
    pub(crate) fn narrowings_from_condition(&self, test: &Value) -> Vec<(u16, bool)> {
        let Value::If(a, b, c) = test.unspan() else {
            return self.narrowing_from_condition(test).into_iter().collect();
        };
        let (sides, polarity) = if matches!(c.unspan(), Value::Boolean(false)) {
            ([a.as_ref(), b.as_ref()], true)
        } else if matches!(b.unspan(), Value::Boolean(true)) {
            ([a.as_ref(), c.as_ref()], false)
        } else {
            return Vec::new();
        };
        sides
            .into_iter()
            .flat_map(|side| self.narrowings_from_condition(side))
            .filter(|&(_, p)| p == polarity)
            .collect()
    }

    /// `@FR-N-Guard` — the null fact a condition proves: `Some((v, p))` says that where the
    /// test evaluates to `p`, the variable `v` is present.  The fallback is `None`, because a
    /// shape not named here (a compound condition, a comparison with anything but the null
    /// literal) proves nothing, and the callers then narrow nothing.
    pub(crate) fn narrowing_from_condition(&self, test: &Value) -> Option<(u16, bool)> {
        // `if v` BEFORE the boolean conversion is materialised — the same truthy test as the
        // `OpConvBoolFrom*` arm below, just earlier in the pipeline.  PASS 1 leaves the
        // condition as a bare `Var`; only pass 2 wraps it, so reading `Call` alone made the
        // two passes disagree about whether the guard narrows, and the parser keeps the FIRST
        // answer for an inferred local.  `if hit { hit.val }` then typed `integer?` from pass
        // 1 and `integer` from pass 2, and the `integer?` won — a rule reporting the very code
        // its own diagnostic asks for.  Recognising the pre-conversion shape is what makes the
        // proof pass-independent; a boolean var narrows to itself, so the extra arm costs
        // nothing where the condition was never nullable.
        if let Some(v) = self.proof_subject(test) {
            return Some((v, true));
        }
        // A HEAP value tests against `null` through a dedicated op rather than a comparison
        // with a null literal, so the scalar arm below never sees one: `s == null` on a
        // struct or a vector is `OpRefIsNull(s)` / `OpVectorIsNull(s)`, and on a struct-enum
        // that test with a second question behind it, which is not a call at all.  The bare
        // test is the `== null` question, which proves the var non-null on the ELSE side.
        if let Some(v) = self.heap_null_test(test) {
            return Some((v, false));
        }
        // `a && b` / `a || b` prove one fact per operand ([`Self::narrowings_from_condition`]);
        // a caller that takes a single fact gets the first.
        if matches!(test.unspan(), Value::If(..)) {
            return self.narrowings_from_condition(test).into_iter().next();
        }
        // `@FR-N-Guard` — the null test has a SECOND spelling: on a TYPE VARIABLE (`T?`,
        // `C.Item?`) the test is not an op yet but a deferred marker the monomorph lowers once
        // `T` is concrete — `v == null` / `v != null` is `TV_NULLTEST_EQ` / `_NE` and a truthy
        // `if v` is the coalesce's `TV_NULLCHECK`, each holding the operand.  Reading only the op
        // spelling, every guard in a generic body proved nothing, and the store the guard
        // protects warned that a `T?` "becomes null" in the `T` slot — on exactly the code the
        // warning asks for.
        if let Value::Block(bl) = test.unspan()
            && let [operand] = bl.operators.as_slice()
            && let Value::Var(v) = operand.unspan()
        {
            return match bl.name {
                Self::TV_NULLTEST_NE | Self::TV_NULLCHECK => Some((*v, true)),
                Self::TV_NULLTEST_EQ => Some((*v, false)),
                _ => None,
            };
        }
        let Value::Call(op, args) = test.unspan() else {
            return None;
        };
        let name = self.data.def(*op).name();
        let is_null_conv = |a: &Value| {
            matches!(a.unspan(), Value::Call(c, ca)
                if ca.is_empty() && self.data.def(*c).name().ends_with("FromNull"))
        };
        // `v == null` / `v != null` (Var on either side of the null literal).
        if (name.starts_with("OpEq") || name.starts_with("OpNe")) && args.len() == 2 {
            let pair = match (args[0].unspan(), args[1].unspan()) {
                (subject, other) | (other, subject) if is_null_conv(other) => {
                    self.proof_subject(subject)
                }
                _ => None,
            };
            if let Some(v) = pair {
                return Some((v, name.starts_with("OpNe")));
            }
        }
        // A NEGATED test proves what its operand proves, on the other side: "the test is `p`
        // proves `v` present" is the same statement as "the negation is `!p` proves it".  So
        // one arm reads every negation — `s != null` on a heap value (its null test under
        // `OpNot`), `if !v` (#585, the guard clause `if !v { return }`: the fall-through is
        // where `v` is truthy), and the plain enum's `c != null`, which lowers to the DOUBLE
        // negation `OpNot(OpNot(OpConvBoolFromEnum(c)))` and which a reader of only the
        // single-negation shapes left un-narrowed (X18, `@FR-N-Guard`).
        if name == "OpNot"
            && args.len() == 1
            && let Some((v, polarity)) = self.narrowing_from_condition(&args[0])
        {
            return Some((v, !polarity));
        }
        // `@C183` — a head-node local's null test is its field's tag test
        // (`OpEqInt(OpConvIntFromEnum(OpGetEnum(<f of v>, 0)), 0)`): a proof about the NAME, as
        // the frame-slot local's `v == null` is, so it lasts as long (`LOFT_HEAD_CELL_READS_SLOT`
        // leaves it unread).
        if name == "OpEqInt"
            && args.len() == 2
            && matches!(args[1].unspan(), Value::Int(0))
            && let Value::Call(c, ca) = args[0].unspan()
            && self.data.def(*c).name() == "OpConvIntFromEnum"
            && let Some(Value::Call(g, ga)) = ca.first().map(Value::unspan)
            && self.data.def(*g).name() == "OpGetEnum"
            && matches!(ga.get(1).map(Value::unspan), Some(Value::Int(0)))
            && let Some(v) = ga.first().and_then(|slot| self.head_cell_slot_var(slot))
        {
            return Some((v, false));
        }
        // The same where the field is a LINK WORD (`@C182`): its null test is
        // `OpRefIsNull(OpRefFromChildRec(<f of v>))`.
        if name == "OpRefIsNull"
            && args.len() == 1
            && let Some(v) = self.head_cell_slot_var(&args[0])
        {
            return Some((v, false));
        }
        // `if v` (truthy) — a bare nullable read converted to boolean → non-null in THEN.
        if name.starts_with("OpConvBoolFrom")
            && args.len() == 1
            && let Some(v) = self.proof_subject(&args[0])
        {
            return Some((v, true));
        }
        None
    }

    /// `@FR-N-Guard` — assume what `test` proves on its `side` (true: where it holds, false:
    /// where it fails) for the code parsed next: a name proven present, a projection, a divisor
    /// proven non-zero, a sign, a variant (where it holds only — the other side knows only
    /// which variant it is NOT) and an index proven in bounds.  The mark it answers is what
    /// [`Self::forget_facts`] takes back, at the end of the code that runs on that side.
    pub(crate) fn assume_condition(&mut self, test: &Value, side: bool) -> FactMark {
        let mark = self.fact_mark();
        for (part, part_side) in self.proved_parts(test, side) {
            if let Some((e, s)) = self.projection_narrowing_from_condition(part)
                && s == part_side
            {
                self.narrowed_non_null_exprs.push(e);
            }
        }
        self.assume_rest(test, side);
        mark
    }

    /// `@FR-N-Guard` — every fact `test` proves on its `side` that a write ends, assumed until
    /// the block that is open now ends: what a guard clause and an `assert` prove for the
    /// statements behind them.  A projection is not among them: its proof holds for one
    /// statement.
    pub(crate) fn assume_rest(&mut self, test: &Value, side: bool) {
        for (v, s) in self.narrowings_from_condition(test) {
            if s == side && !self.narrowed_non_null.contains(&v) {
                self.narrowed_non_null.push(v);
            }
        }
        let caps = std::collections::HashMap::new();
        for (part, side) in self.proved_parts(test, side) {
            // A single-name test's other side: the name is null there (`if x == null { … }`).
            if !matches!(part.unspan(), Value::If(..))
                && let Some((v, s)) = self.narrowing_from_condition(part)
                && s != side
                && !self.narrowed_null.contains(&v)
            {
                self.narrowed_null.push(v);
            }
            if let Some((v, s)) = self.divisor_proof_from_condition(part)
                && s == side
                && !self.divisor_nonzero.contains(&v)
            {
                self.divisor_nonzero.push(v);
            }
            if let Some((v, sg, s)) = self.math_sign_proof_from_condition(part)
                && s == side
                && !self.math_sign_proven.iter().any(|(slot, _)| *slot == v)
            {
                self.math_sign_proven.push((v, sg));
            }
            if let Some((subj, discs, s)) = self.variant_proof_from_condition(part)
                && s == side
            {
                self.prove_variant(subj, discs);
            }
            let pairs = if side {
                crate::parser::operators::collect_guard_pairs(part, &self.data, &caps)
            } else {
                crate::parser::operators::collect_guard_pairs_negated(part, &self.data, &caps)
            };
            for pair in pairs {
                if !self.index_bounded.contains(&pair) {
                    self.index_bounded.push(pair);
                }
            }
        }
        self.end_proofs_written_in(test);
    }

    /// `@FR-N-Guard` — the filter of a loop holds wherever its body runs, so the body is read with
    /// what it proves, as the then branch of an `if` is.  A destructuring header's binds stand in
    /// front of the test ([`Self::destructure_into_filter`]).
    pub(crate) fn assume_filter(&mut self, if_step: &Value) -> FactMark {
        let test = match if_step.unspan() {
            Value::Insert(ops) => ops.last().unwrap_or(if_step),
            _ => if_step,
        };
        if *test == Value::Null {
            return self.fact_mark();
        }
        self.assume_condition(test, true)
    }

    /// `@FR-N-Guard` — the tests that all have a known answer where `test` answers `side`, each
    /// with that answer.  `a && b` (`if a { b } else { false }`) holds only where both do,
    /// `a || b` (`if a { true } else { b }`) fails only where both do, and `!t` turns the side.
    /// Any other test, and the other side of these two, is one part: which of its operands
    /// decided is not known.
    fn proved_parts<'a>(&self, test: &'a Value, side: bool) -> Vec<(&'a Value, bool)> {
        match test.unspan() {
            Value::If(a, b, c) if side && matches!(c.unspan(), Value::Boolean(false)) => {
                let mut parts = self.proved_parts(a, side);
                parts.extend(self.proved_parts(b, side));
                return parts;
            }
            Value::If(a, b, c) if !side && matches!(b.unspan(), Value::Boolean(true)) => {
                let mut parts = self.proved_parts(a, side);
                parts.extend(self.proved_parts(c, side));
                return parts;
            }
            Value::Call(op, args) if args.len() == 1 && self.data.def(*op).name() == "OpNot" => {
                let parts = self.proved_parts(&args[0], !side);
                if parts.len() > 1 {
                    return parts;
                }
            }
            _ => {}
        }
        vec![(test, side)]
    }

    /// A match arm's guard holds wherever its body runs (`@FR-P-Guard`: a false guard fails
    /// the arm), so the body reads with what the guard proves, as the right operand of `&&`
    /// does (`@FR-N-Guard`).  No guard assumes nothing.
    pub(crate) fn assume_guard(&mut self, guard: Option<&Value>) -> FactMark {
        match guard {
            Some(g) => self.assume_condition(g, true),
            None => self.fact_mark(),
        }
    }

    /// `@FR-N-Guard` — what a `for` over a range proves in its body.  `for k in lo..n`, `lo` a
    /// constant, runs the body only where `lo <= k < n`: with `lo >= 0` the end `n` is at least
    /// 1, and with `lo >= 1` the counter `k` is too — `lo..=n` included — so each is a divisor
    /// proven non-zero (`@FR-N-Div`).  The proof ends where the body writes the end, as a
    /// guard's does.  `bounds` is the range's start and exclusive end as the range recorded
    /// them (`last_range_from`, `last_range_till`); an inclusive computed end records none.
    pub(crate) fn assume_range(
        &mut self,
        bounds: &(Option<Value>, Option<Value>),
        counter: u16,
    ) -> FactMark {
        let mark = self.fact_mark();
        let Some(lo) = bounds.0.as_ref().and_then(|f| self.const_int(f)) else {
            return mark;
        };
        if lo >= 0
            && let Some(Value::Var(n)) = bounds.1.as_ref().map(Value::unspan)
            && !self.divisor_nonzero.contains(n)
        {
            self.divisor_nonzero.push(*n);
        }
        if lo >= 1 && counter != u16::MAX && !self.divisor_nonzero.contains(&counter) {
            self.divisor_nonzero.push(counter);
        }
        self.assume_counter(bounds, counter);
        mark
    }

    /// `@FR-N-Guard` × `@FR-N-Arith` — between two constant ends the loop's variable lies in
    /// the range: `for i in 0..10` gives a `u8` an `i` that fits.  The proof ends where the
    /// body writes the variable (`i += 300`), as every proof does.
    pub(crate) fn assume_counter(&mut self, bounds: &(Option<Value>, Option<Value>), v: u16) {
        let Some((lo, end)) = bounds
            .0
            .as_ref()
            .and_then(|f| self.const_int(f))
            .zip(bounds.1.as_ref().and_then(|t| self.const_int(t)))
        else {
            return;
        };
        if lo < end
            && v != u16::MAX
            && matches!(self.vars.tp(v).base(), crate::data::Type::Integer(_))
        {
            self.counter_ranges.push((v, (lo, end - 1)));
        }
    }

    /// Where every fact stack stands now.
    pub(crate) fn fact_mark(&self) -> FactMark {
        FactMark([
            self.narrowed_non_null.len(),
            self.narrowed_non_null_exprs.len(),
            self.divisor_nonzero.len(),
            self.math_sign_proven.len(),
            self.variant_proven.len(),
            self.index_bounded.len(),
            self.narrowed_null.len(),
            self.counter_ranges.len(),
        ])
    }

    /// Every fact stack, emptied, for a body parsed inside another (a lambda): the names it
    /// proves are the enclosing function's, numbered apart from the body's own.
    /// [`Self::restore_facts`] puts them back.
    pub(crate) fn take_facts(&mut self) -> Facts {
        Facts {
            present: std::mem::take(&mut self.narrowed_non_null),
            projections: std::mem::take(&mut self.narrowed_non_null_exprs),
            divisors: std::mem::take(&mut self.divisor_nonzero),
            signs: std::mem::take(&mut self.math_sign_proven),
            variants: std::mem::take(&mut self.variant_proven),
            indices: std::mem::take(&mut self.index_bounded),
            null_side: std::mem::take(&mut self.narrowed_null),
            counters: std::mem::take(&mut self.counter_ranges),
        }
    }

    /// The facts a lambda's body starts with: none of the enclosing function's, whose names are
    /// numbered apart, but for the names proven present there, which its captures read
    /// ([`CaptureProofs`]).  The enclosing ones are answered, for [`Self::leave_lambda_facts`].
    pub(crate) fn enter_lambda_facts(&mut self) -> (Facts, CaptureProofs) {
        let outer = std::mem::take(&mut self.capture_proofs);
        for &v in &self.narrowed_non_null {
            if self.vars.exists(v) {
                // The variable its name reaches where the lambda is written: a proof about one a
                // later binding of the name hides says nothing of what the capture holds.
                let name = self.vars.name(v).to_string();
                if self.vars.var(VarName::written(&name)) == v {
                    self.capture_proofs.present.push(name);
                }
            } else if let Some((_, name)) = usize::from(u16::MAX - 1)
                .checked_sub(usize::from(v))
                .and_then(|nr| outer.reads.get(nr))
            {
                self.capture_proofs.present.push(name.clone());
            }
        }
        // A name proven for the enclosing lambda is proven for the one written in it, unless
        // that lambda has a variable of its own by the name, or writes the capture.  Pass 1
        // knows the writes so far: they ended the placeholder's proof, read above.
        for name in &outer.present {
            let own = self.vars.var(VarName::written(name));
            let captured =
                own == u16::MAX || (!self.first_pass && self.vars.is_capture_placeholder(own));
            if captured && !self.writes_capture(name) {
                self.capture_proofs.present.push(name.clone());
            }
        }
        self.capture_proofs.links.clone_from(&outer.links);
        (self.take_facts(), outer)
    }

    /// Back to the enclosing body's facts, after [`Self::enter_lambda_facts`].
    pub(crate) fn leave_lambda_facts(&mut self, (facts, captures): (Facts, CaptureProofs)) {
        self.restore_facts(facts);
        self.capture_proofs = captures;
    }

    /// Pass 1, at the end of lambda `d`: the captures it writes, itself or through a lambda
    /// nested in it, are written for the lambda `outer` it is built in too, which relays them.
    pub(crate) fn note_relayed_capture_writes(&mut self, outer: u32, d: u32) {
        if !self.first_pass || outer == u32::MAX {
            return;
        }
        let mut names = self.data.def(d).mutated_captures().to_vec();
        names.extend(
            self.relayed_capture_writes
                .get(&d)
                .into_iter()
                .flatten()
                .cloned(),
        );
        if !names.is_empty() {
            self.relayed_capture_writes
                .entry(outer)
                .or_default()
                .extend(names);
        }
    }

    /// Does the lambda being parsed, or one nested in it, write its capture `name`?  Pass 2,
    /// where the writes are known.
    fn writes_capture(&self, name: &str) -> bool {
        if self.context == u32::MAX {
            return false;
        }
        self.relayed_capture_writes
            .get(&self.context)
            .is_some_and(|w| w.contains(name))
            || self
                .data
                .def(self.context)
                .mutated_captures()
                .iter()
                .any(|n| *n == name)
    }

    /// Is capture `name`, read as `read` out of field `fnr` of the closure record `rec`, proven
    /// present — at the build, or by a guard the read stands under?  Never for a capture that can
    /// be written after the proof: one held as a cell or a link, or that this body or a lambda
    /// nested in it writes.  Pass 2, where the writes are known.
    pub(crate) fn capture_proven(
        &mut self,
        name: &str,
        rec: u32,
        fnr: usize,
        read: &Value,
    ) -> bool {
        let attr = self.data.attr_name(rec, fnr);
        if self.capture_proofs.links.iter().any(|n| n == name)
            || self.writes_capture(name)
            || self.writes_capture(&attr)
            || super::vectors::boxed_cell_def(&self.data.attr_type(rec, fnr), &self.data).is_some()
        {
            return false;
        }
        if self.capture_proofs.holds_at_build(name) {
            return true;
        }
        let Some(key) = self.proof_subject(read) else {
            self.capture_proofs
                .reads
                .push((read.clone(), name.to_string()));
            return false;
        };
        self.narrowed_non_null.contains(&key)
    }

    /// `@FR-N-Guard` — did a guard prove this capture present, so that it reads without the `?`
    /// it was declared with?
    pub(super) fn proven_capture(&self, n: &Value) -> bool {
        self.capture_proofs
            .proven
            .iter()
            .any(|r| crate::data::same_read_place(&self.data, r, n))
    }

    /// The number the proofs about `n` are kept under: a variable's own, or the key of a capture
    /// this body has read ([`Self::capture_proven`]).  `None` for any other expression, whose
    /// writes are not followed, so nothing is proven about it by name.
    fn proof_subject(&self, n: &Value) -> Option<u16> {
        match n.unspan() {
            Value::Var(v) => Some(*v),
            read @ Value::Call(..) => self
                .capture_proofs
                .reads
                .iter()
                .position(|(r, _)| crate::data::same_read_place(&self.data, r, read))
                .map(capture_key),
            _ => None,
        }
    }

    /// The enclosing function's facts, back after the body [`Self::take_facts`] emptied them for.
    pub(crate) fn restore_facts(&mut self, f: Facts) {
        self.narrowed_non_null = f.present;
        self.narrowed_non_null_exprs = f.projections;
        self.divisor_nonzero = f.divisors;
        self.math_sign_proven = f.signs;
        self.variant_proven = f.variants;
        self.index_bounded = f.indices;
        self.narrowed_null = f.null_side;
        self.counter_ranges = f.counters;
    }

    /// A copy of every fact stack, for code that runs before what was parsed since: an update's
    /// `..base` ([`Self::parse_as_at`]), and a literal parsed again after a revert.
    pub(crate) fn facts_snapshot(&self) -> Facts {
        Facts {
            present: self.narrowed_non_null.clone(),
            projections: self.narrowed_non_null_exprs.clone(),
            divisors: self.divisor_nonzero.clone(),
            signs: self.math_sign_proven.clone(),
            variants: self.variant_proven.clone(),
            indices: self.index_bounded.clone(),
            null_side: self.narrowed_null.clone(),
            counters: self.counter_ranges.clone(),
        }
    }

    /// `@FR-N-Guard` × `(E-Record)` — parse code that RUNS where `at` was taken, though it is
    /// written later: an update's `..base` is reduced before its field values.  It reads the
    /// facts as they stood there, and the writes it makes end the live proofs after it.  The
    /// field values were parsed before it, so pass 1 records those writes under `key`, the
    /// literal, for pass 2 to apply where the literal opens ([`Self::apply_writes_ahead`]).
    pub(crate) fn parse_as_at<R>(
        &mut self,
        at: &Facts,
        key: (u32, u32, u32),
        parse: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let live = self.take_facts();
        self.restore_facts(at.clone());
        let outer_log = self.proof_write_log.replace(Vec::new());
        let r = parse(self);
        let written = std::mem::replace(&mut self.proof_write_log, outer_log).unwrap_or_default();
        self.restore_facts(live);
        if self.first_pass {
            self.writes_ahead.insert(key, written.clone());
        }
        for w in written {
            self.end_proofs_again(w);
        }
        r
    }

    /// Take back every fact assumed since `mark`.
    pub(crate) fn forget_facts(&mut self, mark: FactMark) {
        let FactMark(
            [
                present,
                projections,
                divisors,
                signs,
                variants,
                indices,
                nulls,
                counters,
            ],
        ) = mark;
        self.narrowed_non_null.truncate(present);
        self.narrowed_non_null_exprs.truncate(projections);
        self.divisor_nonzero.truncate(divisors);
        self.math_sign_proven.truncate(signs);
        self.variant_proven.truncate(variants);
        self.index_bounded.truncate(indices);
        self.narrowed_null.truncate(nulls);
        self.counter_ranges.truncate(counters);
    }

    /// `@FR-N-Guard` — a write to `v` ends every proof about it: present, a divisor not zero,
    /// a sign, a variant, an index in bounds of `v` or with `v` as the index.  The writes are
    /// an assignment, a hand-off to a `&` parameter (the callee may store anything there) and
    /// a test that writes its own subject ([`Self::end_proofs_written_in`]).
    ///
    /// A proof is put out IN PLACE, never removed: a branch's end cuts the stacks back by
    /// LENGTH ([`Self::forget_facts`]), so a removal below a branch's mark would let a proof
    /// made inside the branch outlive it.
    ///
    /// Pass 1 also records the write against every loop open in this function, which pass 2
    /// reads at the loop's head ([`Self::loop_writes_begin`]).
    pub(crate) fn end_proofs_of(&mut self, v: u16) {
        // `@FR-N-Guard` — the proof ends at a write to the place, by whichever name: a link
        // bound to it, the name a link names, a second `&` parameter that may be handed it.
        let names = if crate::env_once!(std::env::var_os("LOFT_NO_PLACE_PROOF_END").is_some()) {
            Vec::new()
        } else {
            self.vars.same_place_names(v)
        };
        self.end_proofs_by(ProofWrite { v, place: true }, &names);
    }

    /// `@FR-N-Guard`, `@FR-B-Ref-Lvalue` — `v = &E` points `v` elsewhere and writes no place: the
    /// proofs of `v` and of the links made through it end, those of another link into the same
    /// container stand (`a = &l[i]!; b = &k[i]!`, and `a` is still present).
    pub(crate) fn end_proofs_of_pointed(&mut self, v: u16) {
        let names = self.vars.links_through(v);
        self.end_proofs_by(ProofWrite { v, place: false }, &names);
    }

    /// [`Self::end_proofs_of`] or [`Self::end_proofs_of_pointed`], as `w` was made.
    fn end_proofs_again(&mut self, w: ProofWrite) {
        if w.place {
            self.end_proofs_of(w.v);
        } else {
            self.end_proofs_of_pointed(w.v);
        }
    }

    fn end_proofs_by(&mut self, w: ProofWrite, others: &[u16]) {
        for &other in others {
            self.end_proofs_by_name(other);
        }
        self.end_proofs_by_name(w.v);
        if let Some(log) = &mut self.proof_write_log {
            log.push(w);
        }
        if self.first_pass {
            let ctx = self.context;
            for ((c, ..), written) in &mut self.loop_writes_open {
                if *c == ctx && !written.contains(&w) {
                    written.push(w);
                }
            }
        }
    }

    /// The proofs recorded under the one name `v`, put out ([`Self::end_proofs_of`] asks it
    /// for every name of the written place).
    fn end_proofs_by_name(&mut self, v: u16) {
        const GONE: u16 = u16::MAX;
        for x in &mut self.narrowed_non_null {
            if *x == v {
                *x = GONE;
            }
        }
        for x in &mut self.divisor_nonzero {
            if *x == v {
                *x = GONE;
            }
        }
        for x in &mut self.narrowed_null {
            if *x == v {
                *x = GONE;
            }
        }
        for (counter, _) in &mut self.counter_ranges {
            if *counter == v {
                *counter = GONE;
            }
        }
        for (slot, _) in &mut self.math_sign_proven {
            if *slot == v {
                *slot = GONE;
            }
        }
        for (subj, _) in &mut self.variant_proven {
            if super::expressions::ir_mentions_var(subj, v) {
                *subj = Value::Null;
            }
        }
        for (iv, vk) in &mut self.index_bounded {
            let base = match vk {
                crate::variables::VecKey::Var(b)
                | crate::variables::VecKey::Field(b, ..)
                | crate::variables::VecKey::OpenField(b, ..) => *b,
            };
            if *iv == v || base == v {
                *iv = GONE;
            }
        }
    }

    /// `@FR-N-Guard` — a test that writes a name it tests (`v != null && clear(&v)`) proves
    /// nothing about it on either side: the write ran after the test.  Called once the test's
    /// facts are assumed; a write is a `Set` or a hand-off to a `&` parameter, which convert
    /// lowers to `OpCreateStack(v)` (or passes a `&` parameter on as it is).
    pub(crate) fn end_proofs_written_in(&mut self, test: &Value) {
        let mut written = Vec::new();
        test.any_node(&mut |n| {
            match n {
                Value::Set(v, _) => written.push(*v),
                Value::Call(d, args) => {
                    let def = self.data.def(*d);
                    let create = def.name() == "OpCreateStack";
                    for (k, a) in args.iter().enumerate() {
                        let handed = create
                            || def.attributes().get(k).is_some_and(|at| {
                                matches!(at.typedef.base(), crate::data::Type::RefVar(_))
                            });
                        if handed && let Value::Var(v) = a.unspan() {
                            written.push(*v);
                        }
                    }
                }
                _ => {}
            }
            false
        });
        for v in written {
            self.end_proofs_of(v);
        }
    }

    /// `@FR-N-Guard` — a loop body runs again after its end, so a write anywhere in it comes
    /// before the next turn's reads: a proof made before the loop ends at its head for every
    /// name the body writes.  Pass 1 records the names, keyed by the loop's keyword; pass 2
    /// ends their proofs here, before a `while` condition and before a `for` body.  A proof the
    /// loop's own condition makes is assumed after this, so `while cur != null { … cur =
    /// cur.next }` still reads `cur` present before the advance.
    pub(crate) fn loop_writes_begin(&mut self, at: &crate::lexer::Position) -> (u32, u32, u32) {
        let key = (self.context, at.line, at.pos);
        if self.first_pass {
            self.loop_writes_open.push((key, Vec::new()));
        } else {
            self.apply_writes_ahead(key);
        }
        key
    }

    /// Pass 2 — end the proofs of what the construct at `key` writes later in the text but
    /// runs earlier (`writes_ahead`, recorded on pass 1).
    pub(crate) fn apply_writes_ahead(&mut self, key: (u32, u32, u32)) {
        if let Some(written) = self.writes_ahead.get(&key).cloned() {
            for w in written {
                self.end_proofs_again(w);
            }
        }
    }

    /// The end of the loop [`Self::loop_writes_begin`] opened: pass 1 keeps what its body wrote.
    pub(crate) fn loop_writes_end(&mut self, key: (u32, u32, u32)) {
        if self.first_pass
            && self.loop_writes_open.last().is_some_and(|(k, _)| *k == key)
            && let Some((k, written)) = self.loop_writes_open.pop()
        {
            self.writes_ahead.insert(k, written);
        }
    }

    /// The variable a HEAP null test names, when `test` is one.
    ///
    /// A struct or a vector answers "is this absent?" through its own opcode — `OpRefIsNull`,
    /// `OpVectorIsNull` — where a scalar compares against a `…FromNull` literal.  Callers that
    /// read a null proof out of a condition need both spellings; this is the heap one, and it
    /// answers only for a plain variable, which is the only place a proof can be recorded.
    ///
    /// A NULLABLE STRUCT held inline — a `vector<P?>` element, a `for` variable over one — is
    /// the synthetic `__nullable<P>` enum (`Data::is_nullable_wrapper`), whose null test is its
    /// discriminant: `OpEqInt(OpConvIntFromEnum(OpGetEnum(v, 0)), 0)`, the `== null` lowering
    /// `coalesce_not_null` mirrors.  Unrecognised, `if e != null { s += e.a }` over such an
    /// element proved nothing and `e.a` stayed `integer?`.  Only a wrapper qualifies: an
    /// ordinary enum's discriminant test says nothing about null.
    ///
    /// A STRUCT-ENUM in a handle asks twice — `if OpRefIsNull(v) true else <its first word is
    /// 0>` (`null_test`'s handle arms) — because a present value has a variant there and an
    /// absent slot has none.  Whatever the else arm asks, the whole test is true wherever the
    /// handle is null, so it names the same variable: unrecognised, `if e != null { f(e) }`
    /// on an `E?` proved nothing and `f(e)` was reported as a nullable stored into a
    /// non-null parameter, where the struct twin was not.
    fn heap_null_test(&self, test: &Value) -> Option<u16> {
        if let Value::If(handle, then, _) = test.unspan()
            && matches!(then.unspan(), Value::Boolean(true))
        {
            return self.heap_null_test(handle);
        }
        let Value::Call(op, args) = test.unspan() else {
            return None;
        };
        if self.data.def(*op).name() == "OpEqInt"
            && let [lhs, Value::Int(0)] = args.as_slice()
            && let Value::Call(conv, conv_args) = lhs.unspan()
            && self.data.def(*conv).name() == "OpConvIntFromEnum"
            && let [get] = conv_args.as_slice()
            && let Value::Call(get_op, get_args) = get.unspan()
            && self.data.def(*get_op).name() == "OpGetEnum"
            && let [subject, Value::Int(0)] = get_args.as_slice()
            && let Value::Var(v) = subject.unspan()
            && self.data.is_nullable_wrapper(self.vars.tp(*v))
        {
            return Some(*v);
        }
        if args.len() != 1 || !matches!(self.data.def(*op).name(), "OpRefIsNull" | "OpVectorIsNull")
        {
            return None;
        }
        self.proof_subject(&args[0])
    }

    /// `@FR-N-Domain`'s guard licence, MATH family — read a SIGN proof for a variable out of
    /// a parsed `if` condition, with the branch it holds in.
    ///
    /// Only `<` and `<=` exist as ops; every spelling lowers into one of four shapes, and each
    /// proves a sign on exactly one side:
    ///
    /// | written | lowered | proves | branch |
    /// |---|---|---|---|
    /// | `x > 0`  | `OpLt(0, x)` | `Pos`    | THEN |
    /// | `x >= 0` | `OpLe(0, x)` | `NonNeg` | THEN |
    /// | `x < 0`  | `OpLt(x, 0)` | `NonNeg` | ELSE |
    /// | `x <= 0` | `OpLe(x, 0)` | `Pos`    | ELSE |
    ///
    /// ⚠ **NOT the truthy spellings**, for the reason `divisor_proof_from_condition` records
    /// from measurement: `if x { … }` proves nothing about a sign, an arm for the divisor twin
    /// was written and reverted the same hour, and eliding on it answered a silent null through
    /// a non-null slot.  A comparison against a zero LITERAL is the whole admissible set.
    pub(super) fn math_sign_proof_from_condition(
        &self,
        test: &Value,
    ) -> Option<(u16, super::Sign, bool)> {
        let Value::Call(op, args) = test.unspan() else {
            return None;
        };
        let name = self.data.def(*op).name();
        let strict = if name.starts_with("OpLt") {
            true
        } else if name.starts_with("OpLe") {
            false
        } else {
            return None;
        };
        if args.len() != 2 {
            return None;
        }
        let is_zero = |a: &Value| match a.unspan() {
            Value::Int(0) | Value::Long(0) => true,
            Value::Float(f) => *f == 0.0,
            Value::Single(f) => *f == 0.0,
            _ => false,
        };
        match (args[0].unspan(), args[1].unspan()) {
            // `0 < x` / `0 <= x` — the proof holds in the THEN branch.
            (zero, Value::Var(v)) if is_zero(zero) => Some((
                *v,
                if strict {
                    super::Sign::Pos
                } else {
                    super::Sign::NonNeg
                },
                true,
            )),
            // `x < 0` / `x <= 0` — the proof is the NEGATION, so it holds in the ELSE branch.
            (Value::Var(v), zero) if is_zero(zero) => Some((
                *v,
                if strict {
                    super::Sign::NonNeg
                } else {
                    super::Sign::Pos
                },
                false,
            )),
            _ => None,
        }
    }

    /// The `(subject, discriminants, polarity)` an `is` / `is not` test proves: `polarity = true`
    /// when `test` holds where `subject` is one of `discriminants`, `polarity = false` under `OpNot`
    /// (`is not` / `!(… is …)`), where `subject` is one of `discriminants` on the FALSE side.
    /// `@FR-N-Guard` — record that `subj` holds one of the variants `discs`.  Null is none of
    /// them, so a name `v: τ?` is proven present too and reads as `τ`, as after `v != null`:
    /// `if c is Neg { c.e }` reads the field of the record `c` names, a place.
    pub(super) fn prove_variant(&mut self, subj: Value, discs: Vec<i32>) {
        if let Value::Var(v) = subj.unspan()
            && !discs.is_empty()
            && !discs.contains(&0)
            && !self.narrowed_non_null.contains(v)
        {
            self.narrowed_non_null.push(*v);
        }
        self.variant_proven.push((subj, discs));
    }

    pub(super) fn variant_proof_from_condition(
        &self,
        test: &Value,
    ) -> Option<(Value, Vec<i32>, bool)> {
        match test.unspan() {
            Value::Insert(ops) => ops
                .last()
                .and_then(|t| self.variant_proof_from_condition(t)),
            Value::If(a, then_v, b) if matches!(then_v.unspan(), Value::Boolean(true)) => {
                let (s1, mut d1, true) = self.variant_proof_from_condition(a)? else {
                    return None;
                };
                let (s2, d2, true) = self.variant_proof_from_condition(b)? else {
                    return None;
                };
                // The later test of an alternation asks the place again silently (`@FR-E-Report`).
                if !crate::data::same_read_place(&self.data, &s1, &s2) {
                    return None;
                }
                for d in d2 {
                    if !d1.contains(&d) {
                        d1.push(d);
                    }
                }
                Some((s1, d1, true))
            }
            Value::Call(op, args) => {
                let op_name = self.data.def(*op).name();
                if op_name == "OpNot" && args.len() == 1 {
                    let (s, d, pol) = self.variant_proof_from_condition(&args[0])?;
                    return Some((s, d, !pol));
                }
                if op_name != "OpEqInt" || args.len() != 2 {
                    return None;
                }
                let Value::Int(disc) = args[1].unspan() else {
                    return None;
                };
                let Value::Call(conv, conv_args) = args[0].unspan() else {
                    return None;
                };
                if self.data.def(*conv).name() != "OpConvIntFromEnum" {
                    return None;
                }
                let first = conv_args.first()?;
                if let Value::Call(get, get_args) = first.unspan()
                    && self.data.def(*get).name() == "OpGetEnum"
                {
                    get_args
                        .first()
                        .map(|s| (s.unspan().clone(), vec![*disc], true))
                } else {
                    Some((first.unspan().clone(), vec![*disc], true))
                }
            }
            _ => None,
        }
    }

    pub(super) fn divisor_proof_from_condition(&self, test: &Value) -> Option<(u16, bool)> {
        let Value::Call(op, args) = test.unspan() else {
            return None;
        };
        let name = self.data.def(*op).name();
        // ⚠ NOT the truthy spellings.  `if d { … }` / `if !d { … }` prove a NULLABLE value
        // present — which is why `narrowing_from_condition` reads them one door over — and they
        // prove NOTHING about an integer being non-zero here: measured, `if 0 { … }` takes the
        // THEN branch and `!0` is `false`, exactly as `!3` is.  An arm for them was written and
        // reverted the same hour: it elided the `?` on `if !d { return -1; } … a / d`, where the
        // guard never fires, so `f(10, 0)` answered a silent null through a non-null slot.  A
        // widening that removes a diagnostic has to be measured on the cell the diagnostic was
        // ABOUT, not only on the cells it was annoying in.
        let then_branch = if name.starts_with("OpNe") {
            true
        } else if name.starts_with("OpEq") {
            false
        } else {
            return None;
        };
        if args.len() != 2 {
            return None;
        }
        let is_zero = |a: &Value| matches!(a.unspan(), Value::Int(0) | Value::Long(0));
        match (args[0].unspan(), args[1].unspan()) {
            (Value::Var(v), other) | (other, Value::Var(v)) if is_zero(other) => {
                Some((*v, then_branch))
            }
            _ => None,
        }
    }
}
