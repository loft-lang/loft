// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! @C130 / @F126 — a store's failure arm: `place = v else { B }` (`@FR-H-Write-Else`).
//!
//! A write that does not take is a no-op that continues (`@FR-H-WriteNull`,
//! `@FR-H-WriteOOB`): an index out of range, an absent key, a null view anywhere on the
//! place's path — every one of them leaves the setter a target whose `rec` is 0, and the
//! setter's `rec == 0` test skips the write (`default/01_code.loft`, the `OpSet…` bodies; a
//! record copy drops a null place the same way).  A narrow slot the value does not fit takes
//! its default instead (`@FR-E-Uncomp-NN`), and a locked store discards the write
//! (`@FR-H-WriteLocked`).  The arm is the author's way to say what happens then, with the
//! place spelled once.
//!
//! The lowering, shared by both backends because it is IR:
//!
//! ```text
//! place = v else { B }   ⟹   …the statement's own leading temps…
//!                             __wt = <the place's target>;
//!                             if !__wt || get_store_lock(__wt) { __wt = <reported null> }
//!                             [__fv = <the value>]               (a narrow store only)
//!                             OpSet…(__wt, …, v');               (each write's TARGET → __wt)
//!                             if !__wt [|| __fv does not fit] { B }
//! ```
//!
//! `!__wt` is `OpNot(OpConvBoolFromRef(__wt))` — `rec == 0`, exactly the setters' own test,
//! so the arm runs if and only if the write was skipped.  Only the target ARGUMENT of each
//! write reads the temp: a compound store's read of the same place keeps its own expression,
//! which the parser has already bound to a `__place_N` temp whenever it could do more than
//! fetch (`w[bump()] += 1` runs `bump` once with or without the arm).  A local, a tuple
//! element and every other write that names no store always land; their arm runs only for a
//! value a narrow slot cannot hold.  A statement with no trailing `else` never reaches this
//! file and emits what it always emitted.

use crate::data::{Type, Value};
use crate::diagnostics::{Level, diagnostic_format};
use crate::parser::{Parser, v_if, v_set};

impl Parser {
    /// `@FR-N-Default` × `@FR-H-Write-Else`: a place discharged by a record the program builds
    /// (`k[5]?`, `k[5] ?? Mark {}`) always names a record, so the write always lands — in the
    /// fallback when the element is absent — and the arm can never run: said, once.  A compound
    /// store reads the place first, so its target is the `__place_N` temp the parser bound the
    /// place to among the statement's steps.
    fn warn_else_never_runs(
        &mut self,
        at: &crate::lexer::Position,
        target: &Value,
        steps: &[Value],
    ) {
        let lands = discharge_always_lands(target)
            || matches!(target.unspan(), Value::Var(p) if steps.iter().any(|s| {
                matches!(s.unspan(), Value::Set(q, rhs) if q == p && discharge_always_lands(rhs))
            }));
        if !self.first_pass && lands {
            crate::diagnostic_at!(
                self.lexer,
                at,
                Level::Warning,
                code = "else-never-runs",
                "this `else` never runs: the place is discharged with a record (`?` or `?? \
                 Type {{ … }}`), so the write always lands — in that record when the element \
                 is absent; drop the discharge to run the arm when the element is absent"
            );
            self.lexer.fix_last(crate::diagnostics::Fix {
                kind: crate::diagnostics::FixKind::Conditional,
                title: "drop the `?` / `?? Type { … }` from the place".to_string(),
                condition: Some(
                    "if the arm should run when the element is absent; otherwise drop the `else`"
                        .to_string(),
                ),
                edit: None,
                concept: "a store's failure arm",
                concept_ref: "@F126",
            });
        }
    }

    /// Every write a statement's steps make to `target` goes through `wt`, the place bound once.
    fn write_through(
        &self,
        target: &Value,
        wt: u16,
        writes: &[(usize, usize)],
        steps: &mut [Value],
    ) {
        for &(at, arg) in writes {
            if let Some(args) = step_call_args(&mut steps[at]) {
                args[arg] = Value::Var(wt);
            }
        }
        for step in steps {
            self.each_push(step, false, &mut |args| {
                if args[0].unspan() == target {
                    args[0] = Value::Var(wt);
                }
            });
        }
    }

    /// The `else { B }` after an assignment statement `n` (the lexer is ON `else`): parse the
    /// arm and rewrite `n` into the lowering above.  A statement that is no store is refused,
    /// naming the cure; the arm is still parsed so the block reads on.
    pub(crate) fn parse_store_else(&mut self, n: &mut Value, advice_from: usize) {
        let at = *self.lexer.pos();
        let ahead = std::mem::take(&mut self.steps_before);
        self.lexer.token("else");
        let mut arm = Value::Null;
        // The arm is a branch that may not run, bracketed like an `if` with no `else`: a
        // write inside it cannot make a write before the store dead.
        let write_state = self.vars.save_and_clear_write_state();
        self.vars.clear_write_state();
        self.parse_block("else", &mut arm, &Type::Void);
        self.vars.restore_write_state(&write_state);
        // An `Insert` splices its steps into the statement, so a nested one (a compound store's
        // once-evaluated `__place` binding in front of an append's own steps, loft#2571) is
        // the same statement: its steps are read at this level.
        let mut steps = Vec::new();
        // The steps that make the value first (`Parser::value_before_place`) are no store.
        let before = ahead.map_or_else(Vec::new, |(count, name)| steps_ahead(n, count, name));
        flatten_inserts(std::mem::replace(n, Value::Null), &mut steps);
        let Some(shape) = self
            .local_list_shape(&mut steps)
            .or_else(|| self.store_shape(&steps))
        else {
            // `@C213` — this is also what a loop followed by `else` meets: a `for` or a `while`
            // writes no place, so it has no `else` arm.
            if !self.first_pass {
                crate::diagnostic_at!(
                    self.lexer,
                    &at,
                    Level::Error,
                    "`else` after a statement belongs to a store — `place = value else {{ … }}` \
                     runs when the write did not take; this statement writes no place"
                );
            }
            *n = Value::Insert(steps);
            return;
        };
        // Every binding goes in front of the step that needs it, by ORIGINAL index; applied
        // back to front, so no insertion moves another's index.  At one index the target's
        // group precedes the value's, which keeps the store's target-before-value order.
        let mut inserts: Vec<(usize, u8, Vec<Value>)> = Vec::new();
        let mut absent: Option<Value> = None;
        if let Some((target, writes)) = shape.target {
            self.warn_else_never_runs(&at, &target, &steps);
            if !self.first_pass {
                self.silence_target(&target, &mut steps);
            }
            // The place, bound once: a view of what it names, never freed by this frame.
            let tp = self.store_target_type(&target);
            let wt = self.create_unique("store_target", &tp);
            self.vars.defined(wt);
            self.vars.set_skip_free(wt);
            if let Some(src) = store_borrow_source(&target) {
                let viewed = self.vars.tp(wt).clone().depending(src);
                self.vars.set_type(wt, viewed);
            }
            self.write_through(&target, wt, &writes, &mut steps);
            // `@FR-H-WriteLocked` under an arm: a locked store is a write that does not take,
            // in both run modes.  An absent or locked target becomes the REPORTED null
            // (`OpNullReported`, @FR-E-Report): the setter skips through its own `rec == 0` test
            // — the value is still evaluated once — and says nothing, because the arm is the
            // report; the one `!temp` below is the whole answer.
            let locked = self.cl("n_get_store_lock", &[Value::Var(wt)]);
            let present = self.cl("OpConvBoolFromRef", &[Value::Var(wt)]);
            let missing = self.cl("OpNot", &[present]);
            let take_over = v_if(missing, Value::Boolean(true), locked);
            let null = self.cl("OpNullReported", &[]);
            // A record VARIABLE is bound through the projection a view is spelled as
            // (`@FR-R-CopyView`'s `OpGetField(a, 0)`): a plain `Set` from it is a COPY
            // (`@FR-B-Copy`), and the write would land in the copy.
            let bound = match (target.unspan(), tp.base()) {
                (Value::Var(_), Type::Reference(d, _) | Type::Enum(d, true, _)) => {
                    let kt = i32::from(self.data.def(*d).known_type());
                    let get_field = self.data.def_nr("OpGetField");
                    Value::Call(get_field, vec![target, Value::Int(0), Value::Int(kt)])
                }
                _ => target,
            };
            inserts.push((
                shape.first,
                0,
                vec![
                    v_set(wt, bound),
                    v_if(take_over, v_set(wt, null), Value::Null),
                ],
            ));
            let present = self.cl("OpConvBoolFromRef", &[Value::Var(wt)]);
            absent = Some(self.cl("OpNot", &[present]));
        }
        let mut misfit: Option<Value> = None;
        if let Some((at, lo, hi)) = shape.narrow {
            // `@FR-E-Uncomp-NN` — the value that did not fit took the slot's default; the
            // checked value, bound once, says so.  A full-width `integer?` like fit.rs's temp,
            // so the slot's own top code (`@FR-N-Reserve`) is never mistaken for a misfit.
            let (fv, cond) = self.misfit_test(lo, hi);
            // `@FR-E-Report`: a store with an `else` reports nothing — the arm owns the
            // failure.  The range check is handed the null for a value that does not fit, so
            // it answers the slot's default by its silent null branch: the slot holds what it
            // holds with no arm, and the one `range_defaulted` line is not written.
            let null_int = self.cl("OpConvIntFromNull", &[]);
            let checked = v_if(cond.clone(), null_int, Value::Var(fv));
            if let Some(inner) = take_range_default_operand(&mut steps[at], &checked) {
                inserts.push((at, 1, vec![v_set(fv, inner)]));
                misfit = Some(cond);
            }
        }
        inserts.sort_by_key(|&(at, order, _)| std::cmp::Reverse((at, order)));
        for (at, _, group) in inserts {
            for v in group.into_iter().rev() {
                steps.insert(at, v);
            }
        }
        steps.splice(0..0, before);
        let misfit = match self.comprehension_misfits(&mut steps, advice_from) {
            Some(m) => Some(misfit.map_or(m.clone(), |o| v_if(o, Value::Boolean(true), m))),
            None => misfit,
        };
        let failed = match (absent, misfit) {
            (Some(a), Some(m)) => Some(v_if(a, Value::Boolean(true), m)),
            (a, m) => a.or(m),
        };
        if let Some(cond) = failed {
            steps.push(v_if(cond, arm, Value::Null));
        }
        *n = Value::Insert(steps);
    }
}

/// What `parse_store_else` needs of a store statement's steps.
struct StoreShape {
    /// The place's target and every write through it, as `(step, argument)` — `None` for a
    /// write that names no store (a local, a tuple element), which always lands.
    target: Option<(Value, Vec<(usize, usize)>)>,
    /// The first step that writes the target.
    first: usize,
    /// The step holding a narrow slot's range check, with the slot's bounds.
    narrow: Option<(usize, i64, i64)>,
}

impl Parser {
    /// A local given a whole new list by a comprehension always takes it, so its arm runs only for
    /// a number the element cannot hold.  `None` for any other statement: a list the statement
    /// does not make itself (`OpDatabase`) is a place `store_shape` reads, and one whose numbers
    /// all fit is refused as a list written out is.
    fn local_list_shape(&mut self, steps: &mut [Value]) -> Option<StoreShape> {
        let mut made: Vec<u16> = Vec::new();
        for s in steps.iter() {
            match s.unspan() {
                Value::Call(op, args) if self.data.def(*op).name() == "OpDatabase" => {
                    made.extend(store_borrow_source(&args[0]));
                }
                Value::Set(v, val)
                    if store_borrow_source(val).is_some_and(|b| made.contains(&b)) =>
                {
                    made.push(*v);
                }
                _ => {}
            }
        }
        let (mut into_made, mut guarded) = (false, false);
        for s in steps.iter_mut() {
            self.each_push(s, false, &mut |args| {
                into_made |= matches!(args[0].unspan(), Value::Var(v) if made.contains(v));
            });
            each_item_guard(s, self, &mut |_, _| guarded = true);
        }
        (into_made && guarded).then_some(StoreShape {
            target: None,
            first: 0,
            narrow: None,
        })
    }

    /// The shape of the store `steps` spell, or `None` when they write no place.  A store
    /// lowers to its own temps (`__lift_N`, `__place_N`), then its WRITES — a setter
    /// (`OpSet…(target, …)`) per field, or a record copy (`OpCopyRecord(source, target, tp)`)
    /// — all through one target, then its frees.  A statement ending in a local `Set` or a
    /// `TuplePut` is a store with no target.  Anything else — a call, an expression, writes
    /// through two different targets — is no single place, and the arm is refused rather
    /// than guessed at.
    fn store_shape(&self, steps: &[Value]) -> Option<StoreShape> {
        let mut target: Option<Value> = None;
        let mut writes = Vec::new();
        // An APPEND (`xs += [v]`, `hs += [E { … }]`) is a store too (`@FR-H-Write-Else`): its
        // target is the collection it claims in, argument 0 of the claim, the push or the
        // filing.  The
        // field writes into the claimed element (`_elm = OpNewRecord(…)`, then `OpSet…(_elm, …)`)
        // follow from the claim — redirected to a null collection it answers a null element,
        // whose writes skip (`@FR-H-WriteNull`) — so they are not a second target.
        let mut elements: Vec<u16> = Vec::new();
        let mut first = steps.len();
        for (at, s) in steps.iter().enumerate() {
            // A comprehension given to the place itself pushes each item into it.
            let mut one_place = true;
            self.each_push(&mut s.clone(), false, &mut |args| {
                let t = args[0].unspan();
                one_place &= target.as_ref().is_none_or(|x| x == t);
                target.get_or_insert_with(|| t.clone());
                first = first.min(at);
            });
            if !one_place {
                return None;
            }
            let (op, args) = match s.unspan() {
                Value::Call(op, args) => (*op, args),
                Value::Set(v, val) => match val.unspan() {
                    Value::Call(op, args) if self.is_append_op(*op) => {
                        elements.push(*v);
                        (*op, args)
                    }
                    _ => continue,
                },
                _ => continue,
            };
            let arg = if self.is_append_op(op) {
                0
            } else if let Some(arg) = self.write_target_arg(op) {
                if matches!(args.get(arg).map(Value::unspan), Some(Value::Var(v)) if elements.contains(v))
                {
                    continue;
                }
                arg
            } else {
                continue;
            };
            let t = args.get(arg)?.unspan().clone();
            // The value of a store that reads its own place is staged in a temp of its own
            // (`@FR-H-CopySelf`), which is no second place.
            if matches!(t, Value::Var(v) if self.vars.name(v).starts_with("__p154_rhs")) {
                continue;
            }
            if target.as_ref().is_some_and(|x| *x != t) {
                return None;
            }
            target = Some(t);
            first = first.min(at);
            writes.push((at, arg));
        }
        let narrow = steps
            .iter()
            .enumerate()
            .find_map(|(at, s)| find_range_default(s).map(|(lo, hi)| (at, lo, hi)));
        if let Some(t) = target {
            return Some(StoreShape {
                target: Some((t, writes)),
                first,
                narrow,
            });
        }
        let last = steps
            .iter()
            .rposition(|s| !matches!(s.unspan(), Value::Line(_)))?;
        match steps[last].unspan() {
            Value::Set(..) | Value::TuplePut(..) => Some(StoreShape {
                target: None,
                first,
                narrow,
            }),
            _ => None,
        }
    }

    /// A temp for a value checked against a slot's bounds, and the test that it does not fit.
    fn misfit_test(&mut self, lo: i64, hi: i64) -> (u16, Value) {
        let fv = self.create_unique("store_value", &crate::parser::fit::fit_var_type());
        self.vars.defined(fv);
        let below = self.cl("OpLtInt", &[Value::Var(fv), Value::Long(lo)]);
        let above = self.cl("OpLtInt", &[Value::Long(hi), Value::Var(fv)]);
        let present = self.cl("OpConvBoolFromInt", &[Value::Var(fv)]);
        let null = self.cl("OpNot", &[present]);
        let out = v_if(below, Value::Boolean(true), above);
        (fv, v_if(null, Value::Boolean(true), out))
    }

    /// Calls `f` on the arguments of every push a comprehension of `step` makes straight into the
    /// place.  A comprehension that fills a list of its own first (`_vec_N`) writes no place, and
    /// what a body does is no write of the statement.
    fn each_push(&self, step: &mut Value, inside: bool, f: &mut impl FnMut(&mut Vec<Value>)) {
        match step.unspan_mut() {
            Value::Loop(lp) if !inside && lp.name == "For comprehension" => {
                for s in &mut lp.operators {
                    self.each_push(s, true, f);
                }
            }
            Value::Call(op, args) if inside && self.is_append_op(*op) => f(args),
            Value::Set(_, val) if inside => {
                if let Value::Call(op, args) = val.unspan_mut()
                    && self.is_append_op(*op)
                {
                    f(args);
                }
            }
            _ => {}
        }
    }

    /// `@FR-H-Write-Else` — the numbers a comprehension of the statement gives may not fit the
    /// element: a flag says whether one did not, and the range check is handed the null for it, so
    /// the default is stored and nothing is logged (`@FR-E-Report`).  The arm answers for the
    /// misfits, so the advice of this statement's comprehensions, read since `advice_from`, goes.
    fn comprehension_misfits(
        &mut self,
        steps: &mut Vec<Value>,
        advice_from: usize,
    ) -> Option<Value> {
        let mut found = false;
        for step in steps.iter_mut() {
            each_item_guard(step, self, &mut |_, _| found = true);
        }
        if !found {
            return None;
        }
        self.range_advice.truncate(advice_from);
        let flag = self.create_unique("misfit", &Type::Boolean);
        self.vars.defined(flag);
        for step in steps.iter_mut() {
            each_item_guard(step, self, &mut |parser, guard| {
                let Value::Call(_, args) = guard.unspan_mut() else {
                    return;
                };
                let (Value::Long(lo), Value::Long(hi)) = (&args[1], &args[2]) else {
                    return;
                };
                let (fv, cond) = parser.misfit_test(*lo, *hi);
                let null_int = parser.cl("OpConvIntFromNull", &[]);
                let checked = v_if(cond.clone(), null_int, Value::Var(fv));
                let given = std::mem::replace(&mut args[0], checked);
                let checked = std::mem::replace(guard, Value::Null);
                *guard = crate::parser::v_block(
                    vec![
                        v_set(fv, given),
                        v_if(cond, v_set(flag, Value::Boolean(true)), Value::Null),
                        checked,
                    ],
                    crate::data::I64.clone(),
                    "store fits",
                );
            });
        }
        steps.insert(0, v_set(flag, Value::Boolean(false)));
        Some(Value::Var(flag))
    }

    /// Is operator `op` an APPEND's step — a claim in, a push onto or a filing into the
    /// collection its argument 0 names (`@FR-H-Write-Else`)?  Every one of them lands nowhere through a
    /// null collection (`@FR-H-WriteNull`): a push and a vector append test it, a claim answers
    /// the null element and a filing of it files nothing (`Stores::record_new`, `record_finish`,
    /// `keyed_entry*`).  Any op not named here is not an append, and a statement made of it is
    /// judged as before.
    fn is_append_op(&self, op: u32) -> bool {
        let name = self.data.def(op).name.as_str();
        name.starts_with("OpPush")
            || matches!(
                name,
                "OpNewRecord"
                    | "OpFinishRecord"
                    | "OpAppendVector"
                    | "OpAppendCopy"
                    | "n_keyed_entry_ints"
                    | "n_keyed_entry_text"
            )
    }

    /// Which argument of operator `op` is the place it writes, when it is a store's write.
    fn write_target_arg(&self, op: u32) -> Option<usize> {
        let name = self.data.def(op).name.as_str();
        if name == "OpCopyRecord" {
            Some(1)
        } else if name.starts_with("OpSet")
            && !matches!(name, "OpSetStackRef" | "OpSetStackFnRef" | "OpSetKeyed")
        {
            Some(0)
        } else {
            None
        }
    }

    /// The temp's type: what the target expression answers.
    fn store_target_type(&self, target: &Value) -> Type {
        match target.unspan() {
            // A `&` parameter's place is the list it is linked to.
            Value::Var(v) => match self.vars.tp(*v).base() {
                Type::RefVar(inner) if crate::parser::vectors::is_collection(inner) => {
                    (**inner).clone()
                }
                _ => self.vars.tp(*v).clone(),
            },
            Value::Call(op, _) => self.data.def(*op).returned.clone(),
            // A place reached through a discharge (`k[5]?.f`, `k[5] ?? d`) is the block that
            // answers the element or the fallback (loft#2570).
            Value::Block(bl) => bl.result.clone(),
            _ => Type::Reference(u32::MAX, crate::data::Deps::default()),
        }
    }
}

/// Take the steps that make the value `name` first off the statement `n`: `count` steps in front of
/// its store, with whatever a place evaluated once puts ahead of those.  None are taken where the
/// statement is another one.
fn steps_ahead(n: &mut Value, count: usize, name: u16) -> Vec<Value> {
    let Value::Insert(all) = n else {
        return Vec::new();
    };
    let Some(last) = all.len().checked_sub(1) else {
        return Vec::new();
    };
    let mut binds = false;
    if last == count {
        all[count - 1].walk(&mut |v| binds |= matches!(v, Value::Set(x, _) if *x == name));
    }
    if binds {
        return all.drain(..count).collect();
    }
    let inner = steps_ahead(&mut all[last], count, name);
    if inner.is_empty() {
        return inner;
    }
    let mut taken: Vec<Value> = all.drain(..last).collect();
    taken.extend(inner);
    taken
}

/// The steps of a statement, every nested `Insert` spliced in where it stands.
fn flatten_inserts(v: Value, out: &mut Vec<Value>) {
    match v {
        Value::Insert(list) => {
            for s in list {
                flatten_inserts(s, out);
            }
        }
        other => out.push(other),
    }
}

/// Is `target` a null discharge (`e?`, `e ?? d`: the parser's `ncc` block, whose tail is
/// `if present { e } else { fallback }`) whose fallback BUILDS a record (an `Object` block)?
/// Such a place never answers null, so a write through it always takes.  Any other fallback
/// — a variable, a call, another element — may itself be null, and answers no.
fn discharge_always_lands(target: &Value) -> bool {
    let Value::Block(bl) = target.unspan() else {
        return false;
    };
    if bl.name != "ncc" {
        return false;
    }
    matches!(bl.operators.last().map(Value::unspan),
        Some(Value::If(_, _, fallback)) if matches!(fallback.unspan(), Value::Block(fb) if fb.name == "Object"))
}

/// The frame variable the target's path starts from: what the bound view borrows.  A path
/// that starts at no variable (a call's result) has no source, and the temp then borrows
/// nothing — it is never freed either way (`set_skip_free`).
fn store_borrow_source(target: &Value) -> Option<u16> {
    match target.unspan() {
        Value::Var(v) => Some(*v),
        Value::Call(_, args) => args.first().and_then(store_borrow_source),
        _ => None,
    }
}

/// Is `v` the range check of a narrow store?  Only `OpRangeDefault` takes two literal bounds after
/// its operand, so the shape names it.
fn is_range_default(v: &Value) -> bool {
    matches!(v.unspan(), Value::Call(_, args)
        if matches!(args.as_slice(), [_, Value::Long(_), Value::Long(_), _]))
}

/// Calls `f` on the range check of every number the comprehensions of a store's step give to their
/// list: the last expression of the body, in each arm it may take and each tuple member it has, and
/// the numbers of a comprehension that is itself the item.  A check anywhere else in a body belongs
/// to a store the body makes.
fn each_item_guard(step: &mut Value, p: &mut Parser, f: &mut impl FnMut(&mut Parser, &mut Value)) {
    match step.unspan_mut() {
        Value::Loop(lp) if lp.name == "For comprehension" => {
            for s in &mut lp.operators {
                match s.unspan_mut() {
                    Value::Set(v, item) if p.vars.name(*v).starts_with("_comp_") => {
                        item_guards(item, p, f);
                    }
                    _ => {}
                }
            }
        }
        Value::Set(_, val) => each_item_guard(val, p, f),
        Value::Block(bl) if bl.name == "Vector comprehension" => {
            for s in &mut bl.operators {
                each_item_guard(s, p, f);
            }
        }
        Value::Call(op, args) if p.data.def(*op).name() == "OpAppendVector" => {
            for a in args {
                each_item_guard(a, p, f);
            }
        }
        _ => {}
    }
}

fn item_guards(v: &mut Value, p: &mut Parser, f: &mut impl FnMut(&mut Parser, &mut Value)) {
    if is_range_default(v) {
        f(p, v);
        return;
    }
    match v.unspan_mut() {
        Value::Block(bl) if bl.name == "Vector comprehension" => each_item_guard(v, p, f),
        Value::Block(bl) => {
            if let Some(last) = bl.operators.last_mut() {
                item_guards(last, p, f);
            }
        }
        Value::If(_, then, els) => {
            item_guards(then, p, f);
            item_guards(els, p, f);
        }
        Value::Tuple(items) => {
            for i in items {
                item_guards(i, p, f);
            }
        }
        _ => {}
    }
}

/// The bounds of a narrow store's `OpRangeDefault(value, lo, hi, default)` in `n`, if any.
/// Only that operator takes two literal bounds after its operand, so the shape names it.
fn find_range_default(n: &Value) -> Option<(i64, i64)> {
    let mut found = None;
    walk(n, &mut |v| {
        if let Value::Call(_, args) = v
            && let [_, Value::Long(lo), Value::Long(hi), _] = args.as_slice()
            && found.is_none()
        {
            found = Some((*lo, *hi));
        }
    });
    found
}

fn walk(n: &Value, f: &mut impl FnMut(&Value)) {
    // What a loop checks is no one value of the statement (`comprehension_misfits`).
    if matches!(n.unspan(), Value::Loop(_)) {
        return;
    }
    f(n.unspan());
    n.for_each_child(&mut |c| walk(c, f));
}

/// Replace the operand of the statement's `OpRangeDefault` with `to`, answering the operand.
fn take_range_default_operand(n: &mut Value, to: &Value) -> Option<Value> {
    let mut taken = None;
    take_in(n, to, &mut taken);
    taken
}

fn take_in(n: &mut Value, to: &Value, taken: &mut Option<Value>) {
    if taken.is_some() || matches!(n.unspan(), Value::Loop(_)) {
        return;
    }
    if let Value::Call(_, args) = n.unspan_mut()
        && let [_, Value::Long(_), Value::Long(_), _] = args.as_slice()
    {
        *taken = Some(std::mem::replace(&mut args[0], to.clone()));
        return;
    }
    n.for_each_child_mut(&mut |c| take_in(c, to, taken));
}

/// The arguments of the call a store's step makes — a bare call (`OpSetInt(t, …)`, a push) or
/// the call a step binds (`_elm = OpNewRecord(t, …)`) — so the target's argument can
/// be redirected in either.  `None` for any other step: it holds no write to redirect.
fn step_call_args(step: &mut Value) -> Option<&mut Vec<Value>> {
    match step.unspan_mut() {
        Value::Call(_, args) => Some(args),
        Value::Set(_, val) => match val.unspan_mut() {
            Value::Call(_, args) => Some(args),
            _ => None,
        },
        _ => None,
    }
}
