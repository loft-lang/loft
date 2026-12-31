// Copyright (c) 2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-L-CapKeep`: the closure records and fn-ref locals whose store must outlive the pass or
//! the binding that built it, and the statements that keep or release it at a build, a rebind and
//! the end of a loop pass.

use super::backings::{call_buffer_of, is_backing_name, literal_backing_of};
use super::drops::drop_hook;
use super::phase::var_mentions_in;
use super::{Scopes, call};
use crate::data::{Block, Data, DefType, Type, Value, v_if, v_set};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::variables::Function;

impl Scopes<'_> {
    /// The holders a store-identity test may read at this point: those with a DOMINATING
    /// bind (`fnref_bound`), so none is read out of a slot nothing has written (SLOTS.md § the
    /// reserve does not initialise).  A record is pre-initialised at the function's head.
    ///
    /// None in a frame whose binds all move ([`ClosureKeep::one_name`]): no other name can hold
    /// the store, so nothing is asked.
    pub(super) fn closure_keep_live(&self, except: &[u16]) -> Vec<u16> {
        if self.closure_keep.one_name {
            return Vec::new();
        }
        self.closure_keep
            .holders
            .iter()
            .copied()
            .filter(|h| !except.contains(h) && self.fnref_bound.iter().any(|b| b.contains(h)))
            .collect()
    }

    /// The caller's fn-refs behind the frame's `&fn(…)` parameters, copied into temps the
    /// store-identity tests can read: `(before, temps, after)`.  The copies own nothing, so
    /// `after` nulls them before any sweep of the temps could release the caller's record.
    pub(super) fn closure_keep_links(
        &mut self,
        function: &mut Function,
    ) -> (Vec<Value>, Vec<u16>, Vec<Value>) {
        let mut pre = Vec::new();
        let mut temps = Vec::new();
        let mut post = Vec::new();
        for p in self.closure_keep.links.clone() {
            let Type::RefVar(inner) = function.tp(p).base().clone() else {
                continue;
            };
            self.lift_counter += 1;
            let tmp = function.add_temp_var(&format!("__fklink_{}", self.lift_counter), &inner);
            self.var_scope.insert(tmp, self.scope);
            pre.push(v_set(tmp, Value::Var(p)));
            post.push(v_set(tmp, Value::Null));
            temps.push(tmp);
        }
        (pre, temps, post)
    }

    /// `v_if` chain: `then` when `closure` names a store none of `holders` and none of
    /// `records` names, `shared` otherwise.
    pub(super) fn closure_keep_unless_shared(
        closure: &Value,
        holders: &[u16],
        records: &[u16],
        then: Value,
        shared: &Value,
        data: &Data,
    ) -> Value {
        let distinct = data.def_nr("OpDistinctStore");
        let fn_closure = data.def_nr("OpFnRefClosure");
        let mut out = then;
        let others = holders
            .iter()
            .map(|&h| Value::Call(fn_closure, vec![Value::Var(h)]))
            .chain(records.iter().map(|&r| Value::Var(r)));
        for other in others.collect::<Vec<_>>().into_iter().rev() {
            out = v_if(
                Value::Call(distinct, vec![closure.clone(), other]),
                out,
                shared.clone(),
            );
        }
        out
    }

    /// `@FR-L-CapKeep` at a BUILD in a loop: the statements that hand the record the build is
    /// about to rebuild to the fn-ref that still names it.
    ///
    /// A record is rebuilt in place on every pass, which is right while nothing but the build's
    /// own target names it.  Where another fn-ref of the frame still holds it (a pass that was
    /// kept), the record local lets go of it instead — the record is that holder's from here on
    /// — and the build mints a new one.  So do the literal backings the record's captures
    /// reach: the kept record still reads them, and the next pass's literal would refill them.
    #[expect(
        clippy::too_many_lines,
        reason = "detaches loop-rebuilt closure records across live fn-ref holders, backings, and captured fn slots in one pass"
    )]
    pub(super) fn closure_keep_detach(
        &self,
        stmt: &Value,
        function: &Function,
        data: &Data,
        links: &[u16],
    ) -> Vec<Value> {
        let k = &self.closure_keep;
        // A build whose record moves on finds its local empty and mints a store of its own.
        if !k.gated || k.one_name || self.loops.is_empty() {
            return Vec::new();
        }
        // Asked at the statement that BINDS the build (`f = fn() {…}`): the build block opens
        // with the release of what the previous record adopted, which must already see the
        // record handed over.  Its own target is rebound by the statement, so the record it
        // names is not being kept.  A build not bound directly (an argument, `keep(fn() {…})`)
        // is asked at its `OpDatabase` statement instead.
        let database = data.def_nr("OpDatabase");
        let is_build = |op: &Value| {
            matches!(op.unspan(), Value::Call(d, args) if *d == database
                && matches!(args.first().map(Value::unspan), Some(Value::Var(r)) if k.records.contains(r)))
        };
        let (target, built): (Option<u16>, Vec<u16>) = match stmt.unspan() {
            Value::Set(t, rhs) => {
                let Value::Block(b) = rhs.unspan() else {
                    return Vec::new();
                };
                if b.name != "fn_ref_with_closure" {
                    return Vec::new();
                }
                let built = b
                    .operators
                    .iter()
                    .filter(|op| is_build(op))
                    .filter_map(|op| match op.unspan() {
                        Value::Call(_, args) => match args.first().map(Value::unspan) {
                            Some(Value::Var(r)) => Some(*r),
                            _ => None,
                        },
                        _ => None,
                    })
                    .collect();
                (Some(*self.var_mapping.get(t).unwrap_or(t)), built)
            }
            Value::Call(_, args) if is_build(stmt) && self.keep_build_target.is_none() => {
                match args.first().map(Value::unspan) {
                    Some(Value::Var(r)) => (None, vec![*r]),
                    _ => return Vec::new(),
                }
            }
            _ => return Vec::new(),
        };
        if built.is_empty() {
            return Vec::new();
        }
        let backings: Vec<(u16, Value, u16)> = k
            .captures
            .iter()
            .filter_map(|(rec, off, x)| {
                let b = *self.capture_build_backing.backing.get(x)?;
                is_backing_name(function, b).then(|| (*rec, off.clone(), b))
            })
            .collect();
        let except: Vec<u16> = target.into_iter().collect();
        let mut holders = self.closure_keep_live(&except);
        holders.extend_from_slice(links);
        if holders.is_empty()
            && self.closure_keep.links.is_empty()
            && k.captured_fn_slots.is_empty()
        {
            return Vec::new();
        }
        let sentinel = || Value::Call(data.def_nr("OpNullRefSentinel"), Vec::new());
        let mut out = Vec::new();
        for r in built {
            let mut detach: Vec<Value> = Vec::new();
            for (_, off, b) in backings.iter().filter(|(rec, _, _)| *rec == r) {
                let captured =
                    Value::Call(data.def_nr("OpGetDbRef"), vec![Value::Var(r), off.clone()]);
                detach.push(v_if(
                    Value::Call(
                        data.def_nr("OpDistinctStore"),
                        vec![Value::Var(*b), captured],
                    ),
                    Value::Null,
                    v_set(*b, sentinel()),
                ));
            }
            detach.push(v_set(r, sentinel()));
            let detach = Value::Insert(detach);
            // A holder naming the record is the whole condition; nobody naming it keeps it.
            let mut body = Value::Null;
            for (big, off) in k.captured_fn_slots.iter().filter(|(rec, _)| *rec != r) {
                let slot = Value::Call(
                    data.def_nr("OpGetDbRef"),
                    vec![Value::Var(*big), off.clone()],
                );
                let check = v_if(
                    Value::Call(data.def_nr("OpDistinctStore"), vec![Value::Var(r), slot]),
                    body,
                    detach.clone(),
                );
                body = v_if(
                    Value::Call(data.def_nr("OpConvBoolFromRef"), vec![Value::Var(*big)]),
                    check,
                    Value::Null,
                );
            }
            let unless = Self::closure_keep_unless_shared(
                &Value::Var(r),
                &holders,
                &[],
                body,
                &detach,
                data,
            );
            out.push(v_if(
                Value::Call(data.def_nr("OpConvBoolFromRef"), vec![Value::Var(r)]),
                unless,
                Value::Null,
            ));
        }
        out
    }

    /// `@FR-L-CapKeep` at the END OF A PASS: the statements that release what a loop body's
    /// fn-ref holds where no other name kept it.
    ///
    /// A fn-ref every mention of which lies in this block is dead at its `}`, so the closure it
    /// holds is released there, hooks included, exactly as a record local of the block would
    /// be — unless another name of the frame still holds the same store, which then owns it.
    /// A record this block built for such a fn-ref is released first, through its own cascade,
    /// and the fn-ref nulled so it does not release the store a second time.  The block's end
    /// is not reached by a `break` or a `continue`: those passes release at the next rebuild or
    /// at the function's end, once either way.
    #[expect(
        clippy::too_many_lines,
        reason = "one pass over the statements, each closure-keep case an arm of it; to be split at the release file-split row"
    )]
    pub(super) fn closure_keep_pass_end(
        &mut self,
        bl: &Block,
        function: &mut Function,
        data: &Data,
    ) -> Vec<Value> {
        if !self.closure_keep.gated || self.loops.is_empty() || bl.result != Type::Void {
            return Vec::new();
        }
        let mut here: HashMap<u16, usize> = HashMap::default();
        for op in &bl.operators {
            for (v, n) in var_mentions_in(op) {
                *here.entry(v).or_insert(0) += n;
            }
        }
        let dead: Vec<u16> = self
            .closure_keep
            .owning
            .iter()
            .copied()
            .filter(|t| {
                here.get(t)
                    .is_some_and(|&n| n > 0 && Some(&n) == self.mentions.get(t))
                    && self.var_scope.contains_key(t)
                    && !function.is_captured(*t)
                    && !function.is_skip_free(*t)
            })
            .collect();
        // A record built INLINE (`run(fn() {…})`) has no fn-ref of its own: its only name is
        // the value the build hands to the expression around it, so it is dead at the end of
        // the block its build lies in.  (Its local is also named by the function's head
        // pre-init, so the mention count cannot say this.)
        let database = data.def_nr("OpDatabase");
        let mut built_here: HashSet<u16> = HashSet::default();
        for op in &bl.operators {
            op.walk(&mut |n| {
                if let Value::Call(d, args) = n.unspan()
                    && *d == database
                    && let Some(Value::Var(r)) = args.first().map(Value::unspan)
                {
                    built_here.insert(*r);
                }
            });
        }
        // …unless a capture it reads is reassigned after the build (`s = build(|i| s.a + i)`):
        // `(O-Latest)` hands that store back to the frame's release
        // (`reassigned_after_build`), and releasing the record here would release it twice.
        // A build's own snapshot is the frame's as well (`record_adopts_capture`): the record
        // borrows it, so a frame that lets go of it here leaves its store to nobody.
        let reassigned = &self.capture_build_backing.reassigned_after_build;
        let inline: Vec<u16> = self
            .closure_keep
            .records
            .iter()
            .copied()
            .filter(|r| {
                !self.closure_keep.targets.contains_key(r)
                    && built_here.contains(r)
                    && !self.closure_keep.captures.iter().any(|(rec, _, x)| {
                        rec == r
                            && (reassigned.contains(x)
                                || super::capture_builds::is_build_snapshot(function, *x))
                    })
            })
            .collect();
        if dead.is_empty() && inline.is_empty() {
            return Vec::new();
        }
        let (link_pre, links, link_post) = self.closure_keep_links(function);
        let in_scope = self.variables(0);
        let mut out = link_pre;
        // `@FR-H-Drop` — each release with where its fn-ref was declared: the last declared goes
        // first, as at every scope's end.  An inline closure was made after them all.
        let mut releases: Vec<(usize, Value)> = Vec::new();
        let sentinel = || Value::Call(data.def_nr("OpNullRefSentinel"), Vec::new());
        // A record that moved to its fn-ref is released through it, below.
        let records = if self.closure_keep.one_name {
            Vec::new()
        } else {
            self.closure_keep.records.clone()
        };
        for r in records {
            let built_for: Vec<u16> = self
                .closure_keep
                .targets
                .get(&r)
                .map(|ts| ts.iter().copied().filter(|t| dead.contains(t)).collect())
                .unwrap_or_default();
            if built_for.is_empty() && !inline.contains(&r) {
                continue;
            }
            let mut others = self.closure_keep_live(&built_for);
            others.extend(links.iter().copied());
            let mut release = Vec::new();
            // `@FR-L-CapOwn` — this record stays, and the frame outlives it: what the frame
            // still holds is the frame's to release, or leaves with a record of a later pass.
            // So the record lets go of it before its cascade runs.
            let outer = self.captures_the_frame_holds(r, bl, &here, data);
            for off in &outer {
                release.push(Value::Call(
                    data.def_nr("OpSetDbRef"),
                    vec![Value::Var(r), off.clone(), sentinel()],
                ));
            }
            // `@FR-H-FreeTwice` — the record's cascade below releases the store each capture
            // slot holds; a frame BACKING that still names that store (`__vdb_N` of a loop-body
            // `w = [...]`) lets go of it first, or the frame's own release of the backing frees
            // it again (the pass nobody kept, then `__vdb_1` at the end).
            if crate::keys::pass_end_backing_detach() {
                for (rec, off, x) in &self.closure_keep.captures {
                    if *rec != r || outer.contains(off) {
                        continue;
                    }
                    let Some(&b) = self.capture_build_backing.backing.get(x) else {
                        continue;
                    };
                    if !is_backing_name(function, b) {
                        continue;
                    }
                    let captured =
                        Value::Call(data.def_nr("OpGetDbRef"), vec![Value::Var(r), off.clone()]);
                    release.push(v_if(
                        Value::Call(
                            data.def_nr("OpDistinctStore"),
                            vec![Value::Var(b), captured],
                        ),
                        Value::Null,
                        v_set(b, sentinel()),
                    ));
                }
            }
            // `@FR-L-CapKeep`, loft#2131 — a capture the record adopted through its OWNER slot
            // goes back to the frame's holder where the local still names that store: the local
            // is read after this pass, so the cascade below must not take the store along.  The
            // same hand-back a rebuild makes (`owner_slot_give_back`), at this record's other
            // release.
            if crate::keys::pass_end_owner_give_back() {
                for (rec, _, x) in &self.closure_keep.captures {
                    if *rec == r
                        && let Some(give_back) = self.owner_slot_give_back(function, data, r, *x)
                    {
                        release.push(give_back);
                    }
                }
            }
            if let Some(hook) = drop_hook(function, r, data) {
                release.push(hook);
            }
            release.push(call("OpFreeRef", r, data));
            release.push(v_set(r, sentinel()));
            for &t in &built_for {
                release.push(v_set(t, Value::Null));
            }
            // A closure a call answered ended with this record, so its name holds nothing now:
            // the frame's own release of it runs where the record was not built.
            for (rec, off, x) in &self.closure_keep.captured_fns {
                let x = *self.var_mapping.get(x).unwrap_or(x);
                if *rec == r
                    && !outer.contains(off)
                    && here.contains_key(&x)
                    && in_scope.contains(&x)
                {
                    release.push(v_set(x, Value::Null));
                }
            }
            let at = built_for.iter().map(|&t| self.declared_at(t)).max();
            let release = v_if(
                Value::Call(data.def_nr("OpConvBoolFromRef"), vec![Value::Var(r)]),
                Self::closure_keep_unless_shared(
                    &Value::Var(r),
                    &others,
                    &[],
                    Value::Insert(release),
                    &Value::Null,
                    data,
                ),
                Value::Null,
            );
            releases.push((at.unwrap_or(usize::MAX), release));
        }
        for &t in &dead {
            let at = self.declared_at(t);
            for down in self.closure_keep_stand_down(t, function, data) {
                releases.push((at, down));
            }
            if data.any_closure_drop() {
                releases.push((at, call("OpDropFnRef", t, data)));
            }
            releases.push((at, call("OpFreeRef", t, data)));
            releases.push((at, v_set(t, Value::Null)));
            // It holds nothing from here, so its views name nothing either: one left on a record
            // this pass released, or that another name releases later, would be read as a live
            // taker by the next hand-over (`closure_keep_handover`).
            if crate::keys::pass_end_view_reset() {
                let mut views: Vec<u16> = self
                    .closure_keep
                    .kept
                    .iter()
                    .filter_map(|((v, _), h)| (*v == t).then_some(*h))
                    .collect();
                views.sort_unstable();
                releases.extend(views.into_iter().map(|h| (at, v_set(h, Value::Null))));
            }
        }
        releases.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
        out.extend(releases.into_iter().map(|(_, release)| release));
        // The second reset of these names: see `made_over_dead`.
        for t in made_over_dead(&dead, bl, data) {
            out.push(v_set(t, Value::Null));
        }
        out.extend(link_post);
        out
    }

    /// Where local `v` stands among the frame's locals, in declaration order.
    fn declared_at(&self, v: u16) -> usize {
        self.var_order.iter().rposition(|x| *x == v).unwrap_or(0)
    }

    /// loft#2961, `@FR-L-CapOwn` — what goes ahead of `frees`, the releases at the end of a loop
    /// pass, a `continue` or a `break`: a closure in a struct they release lets go of the captures
    /// that outlive the pass (`CaptureBuilds::pass_hosts`), and the frame has them to release.
    pub(super) fn let_go_at_pass_end(&self, frees: &[Value], data: &Data) -> Vec<Value> {
        let mut out = Vec::new();
        let sentinel = || Value::Call(data.def_nr("OpNullRefSentinel"), Vec::new());
        let mut hosts: Vec<_> = self.capture_build_backing.pass_hosts.iter().collect();
        hosts.sort_by_key(|(h, _)| **h);
        for (h, slots) in hosts {
            if !crate::keys::pass_end_capture_let_go() {
                break;
            }
            let h = self.var_mapping.get(h).unwrap_or(h);
            if !frees
                .iter()
                .any(|f| super::insert_free::scope_free_op_var(f, data) == Some(*h))
            {
                continue;
            }
            let mut release = Vec::new();
            for (at, (w, off)) in slots.iter().enumerate() {
                release.push(Value::Call(
                    data.def_nr("OpSetDbRef"),
                    vec![Value::Var(*w), off.clone(), sentinel()],
                ));
                if slots.get(at + 1).is_none_or(|(next, _)| next != w) {
                    release.push(v_set(*w, sentinel()));
                    out.push(v_if(
                        Value::Call(data.def_nr("OpConvBoolFromRef"), vec![Value::Var(*w)]),
                        Value::Insert(std::mem::take(&mut release)),
                        Value::Null,
                    ));
                }
            }
        }
        out
    }

    /// The slots of closure record `r`, which ends with the block `bl`, whose store the frame
    /// still holds at that end: the record lets go of those.
    ///
    /// That is every capture the block does not bind.  A closure built in the block has a record
    /// local of its own in the frame, which lets go of it where a rebind displaces it; one a call
    /// answered (`f = made(i)`) has none, and ends with the record that captured it.  Any other
    /// capture bound there is the frame's where its local outlives the block and is not bound
    /// again after the build: bound again, it left its store to the record; living in the block
    /// alone, it is released with the pass.
    fn captures_the_frame_holds(
        &self,
        r: u16,
        bl: &Block,
        here: &HashMap<u16, usize>,
        data: &Data,
    ) -> Vec<Value> {
        if !crate::keys::pass_end_capture_let_go() {
            return Vec::new();
        }
        let database = data.def_nr("OpDatabase");
        let (mut at, mut built) = (0usize, 0usize);
        let mut bound: HashMap<u16, usize> = HashMap::default();
        for op in &bl.operators {
            op.walk(&mut |n| {
                at += 1;
                match n.unspan() {
                    Value::Set(v, _) => {
                        bound.insert(*v, at);
                    }
                    Value::Call(d, args)
                        if *d == database
                            && matches!(args.first().map(Value::unspan), Some(Value::Var(x)) if *x == r) =>
                    {
                        built = at;
                    }
                    _ => {}
                }
            });
        }
        let k = &self.closure_keep;
        let mapped = |x: &u16| *self.var_mapping.get(x).unwrap_or(x);
        let bound_at = |x: &u16| bound.get(&mapped(x)).or_else(|| bound.get(x)).copied();
        let lives_here = |x: &u16| here.get(&mapped(x)) == self.mentions.get(&mapped(x));
        let captures = k
            .captures
            .iter()
            .filter(|(_, _, x)| bound_at(x).is_none_or(|b| b < built && !lives_here(x)));
        let has_a_record = |x: &u16| {
            k.targets
                .values()
                .any(|ts| ts.contains(x) || ts.contains(&mapped(x)))
        };
        let closures = k
            .captured_fns
            .iter()
            .filter(|(_, _, x)| bound_at(x).is_none() || (lives_here(x) && has_a_record(x)));
        captures
            .chain(closures)
            .filter(|(rec, _, _)| *rec == r)
            .map(|(_, off, _)| off.clone())
            .collect()
    }

    /// `@FR-L-CapKeep` at the scope-end release of the fn-ref `v`: null its closure half where
    /// a closure record or another live fn-ref names the same store, so the release that
    /// follows finds nothing and that name releases the store instead.  Each stand-down nulls,
    /// so of several names released in one sweep exactly the last releases.
    pub(super) fn closure_keep_stand_down(
        &mut self,
        v: u16,
        function: &mut Function,
        data: &Data,
    ) -> Vec<Value> {
        // The caller's fn-refs behind the `&fn(…)` parameters are names too: a closure written
        // out through one is the caller's, which a sweep that asked only the frame's own names
        // would release under the caller.
        let (link_pre, links, link_post) = self.closure_keep_links(function);
        let mut out = link_pre;
        out.extend(
            self.closure_keep_live(&[v])
                .into_iter()
                .chain(links)
                .map(|y| {
                    Value::Call(
                        data.def_nr("OpFnRefDetachShared"),
                        vec![Value::Var(v), Value::Var(y)],
                    )
                }),
        );
        let closure = Value::Call(data.def_nr("OpFnRefClosure"), vec![Value::Var(v)]);
        // A pass-confined record is a name released after this one too: the frame frees its
        // local at the frame's end, so a fn-ref still holding it lets go (`@FR-H-FreeTwice`).
        let confined: &[u16] = if crate::keys::confined_record_stand_down() {
            &self.closure_keep.confined_records
        } else {
            &[]
        };
        let records: &[u16] = if self.closure_keep.one_name {
            &[]
        } else {
            &self.closure_keep.records
        };
        for &r in records.iter().chain(confined) {
            out.push(v_if(
                Value::Call(
                    data.def_nr("OpDistinctStore"),
                    vec![closure.clone(), Value::Var(r)],
                ),
                Value::Null,
                v_set(v, Value::Null),
            ));
        }
        out.extend(link_post);
        out
    }

    /// `@FR-L-CapKeep` at the re-mint of a BACKING a record captures, a literal's or a call's: the
    /// statements that let the frame's backing go where the record reading it was kept.
    ///
    /// The literal runs ahead of the build in the pass, so by the build the backing would
    /// already hold the new pass's elements.  Where a fn-ref other than the build's own target
    /// still names the record whose capture is this backing, that record is kept, and the
    /// backing is its from here on: the literal mints a fresh store.
    pub(super) fn closure_keep_backing(
        &self,
        stmt: &Value,
        function: &Function,
        data: &Data,
        links: &[u16],
    ) -> Vec<Value> {
        let k = &self.closure_keep;
        // A build whose record moves on finds its local empty and mints a store of its own.
        if !k.gated || k.one_name || self.loops.is_empty() {
            return Vec::new();
        }
        // A literal mints its backing again, and a call fills its buffer again.
        let minted = match stmt.unspan() {
            Value::Call(d, args) if *d == data.def_nr("OpDatabase") => {
                match args.first().map(Value::unspan) {
                    Some(Value::Var(b)) if function.label(*b).starts_with("__vdb_") => Some(*b),
                    _ => None,
                }
            }
            Value::Set(_, rhs) => call_buffer_of(rhs, function),
            _ => None,
        };
        let Some(b) = minted else {
            return Vec::new();
        };
        let sentinel = || Value::Call(data.def_nr("OpNullRefSentinel"), Vec::new());
        let distinct = data.def_nr("OpDistinctStore");
        let mut out = Vec::new();
        for (r, off, x) in &k.captures {
            if self.capture_build_backing.backing.get(x) != Some(&b) {
                continue;
            }
            let except = k.targets.get(r).cloned().unwrap_or_default();
            let mut holders = self.closure_keep_live(&except);
            holders.extend_from_slice(links);
            if holders.is_empty() && k.links.is_empty() {
                continue;
            }
            let captured =
                Value::Call(data.def_nr("OpGetDbRef"), vec![Value::Var(*r), off.clone()]);
            let kept = Self::closure_keep_unless_shared(
                &Value::Var(*r),
                &holders,
                &[],
                Value::Null,
                &v_set(b, sentinel()),
                data,
            );
            out.push(v_if(
                Value::Call(data.def_nr("OpConvBoolFromRef"), vec![Value::Var(*r)]),
                v_if(
                    Value::Call(distinct, vec![Value::Var(b), captured]),
                    Value::Null,
                    kept,
                ),
                Value::Null,
            ));
        }
        out
    }

    /// The slot through which a record of `r`'s build site OWNS capture `x`'s store, as
    /// `(owned, view)`: the owner slot `__own_x` where the local has an owner witness, else the
    /// capture slot itself where the closure type adopts it (a `dbref`, not a borrowed share);
    /// `None` for a capture the record only borrows.
    fn owned_capture(
        &self,
        function: &Function,
        data: &Data,
        r: u16,
        view: &Value,
        x: u16,
    ) -> Option<(Value, Value)> {
        if let Some((own, _)) = self.owner_slot_handoff(function, data, r, x) {
            return Some((Value::Int(i32::from(own)), view.clone()));
        }
        let Type::Reference(record, _) = function.tp(r).base() else {
            return None;
        };
        let x = *self.var_mapping.get(&x).unwrap_or(&x);
        let a = super::capture_builds::local_slot(data, function, *record, x, "");
        if a == usize::MAX {
            return None;
        }
        match data.attr_type(*record, a).base() {
            Type::Reference(_, deps) if !deps.is_empty() && !deps.is_borrowed_share() => {
                Some((view.clone(), view.clone()))
            }
            _ => None,
        }
    }

    /// The typed view `__kept_N` of the record of `r`'s build site the fn-ref `v` holds, minted
    /// on first use: a never-freed temp null-initialised at the function's head (`lift_vars`),
    /// so every test that reads it has a dominating bind.
    fn kept_handle(&mut self, v: u16, r: u16, function: &mut Function) -> u16 {
        if let Some(&h) = self.closure_keep.kept.get(&(v, r)) {
            return h;
        }
        let tp = function.tp(r).base().without_deps();
        self.lift_counter += 1;
        let h = function.add_temp_var(&format!("__kept_{}", self.lift_counter), &tp);
        function.set_skip_free(h);
        self.var_scope.insert(h, 1);
        self.var_order.push(h);
        self.lift_vars.push(h);
        self.closure_keep.kept.insert((v, r), h);
        h
    }

    /// `@FR-L-CapKeep` — around the release of the value `disp` a rebind of the fn-ref `v`
    /// displaced: `(handover, track)`.
    ///
    /// A record a fn-ref keeps from an earlier pass (`first = f`) owns the store its build
    /// adopted through its OWNER slot; a later build over the same store (the local not rebound
    /// in between) only borrows it.  When the fn-ref moves on to that newer record (`first = f`
    /// on a later pass), the older record is not the LAST name of the store, so ahead of
    /// its release (`handover`) it hands the store to the newer one instead of taking it along
    /// in its cascade.  Decided by store identity: the displaced value is the record the
    /// fn-ref held of `r`'s build site (its typed view `__kept_N`), the new value is `r`'s
    /// current record, which owns nothing in that slot and views the very store the displaced
    /// one owns.  After the release (`track`) the view names what `v` holds now.
    #[expect(
        clippy::too_many_lines,
        reason = "one hand-over per displaced capture: the owner slot, each live taker's test, the release"
    )]
    fn closure_keep_handover(
        &mut self,
        v: u16,
        disp: u16,
        function: &mut Function,
        data: &Data,
    ) -> (Vec<Value>, Vec<Value>) {
        let (mut handover, mut track) = (Vec::new(), Vec::new());
        if self.closure_keep.one_name || !crate::keys::kept_record_handover() {
            return (handover, track);
        }
        let mut records: Vec<u16> = self
            .closure_keep
            .captures
            .iter()
            .filter(|(rec, view, x)| {
                // Only a site built in a loop has two records in one frame: for any other the
                // displaced record and every taker are one record, and the hand-over is dead
                // code — code that grew with the frame's fn-refs times their rebinds.
                (self.closure_keep.loop_built.contains(rec)
                    || crate::env_once!(std::env::var_os("LOFT_NO_LOOP_ONLY_HANDOVER").is_some()))
                    && self.closure_keep.kept_elsewhere(*rec)
                    && self.closure_keep.may_hold(v, *rec)
                    && self.owned_capture(function, data, *rec, view, *x).is_some()
            })
            .map(|(rec, _, _)| *rec)
            .collect();
        records.sort_unstable();
        records.dedup();
        let distinct = |a: Value, b: Value| Value::Call(data.def_nr("OpDistinctStore"), vec![a, b]);
        let closure_of = |x: u16| Value::Call(data.def_nr("OpFnRefClosure"), vec![Value::Var(x)]);
        let get =
            |r: u16, off: Value| Value::Call(data.def_nr("OpGetDbRef"), vec![Value::Var(r), off]);
        let live = |x: u16| {
            v_if(
                Value::Call(data.def_nr("OpRefIsNull"), vec![Value::Var(x)]),
                Value::Boolean(false),
                Value::Call(data.def_nr("OpConvBoolFromRef"), vec![Value::Var(x)]),
            )
        };
        let mut holders: Vec<u16> = self.closure_keep.owning.iter().copied().collect();
        holders.sort_unstable();
        for r in records {
            let h = self.kept_handle(v, r, function);
            // The live records of r's site that may take the store over: r's current record,
            // then the one each other fn-ref holds — the store goes to the first of them that
            // views it with an empty owner slot, so it stays with a LIVE name.
            let mut takers: Vec<u16> = vec![r];
            for &t in &holders {
                if t != v && self.closure_keep.may_hold(t, r) {
                    let ht = self.kept_handle(t, r, function);
                    takers.push(ht);
                }
            }
            let mut moves = Vec::new();
            let captures: Vec<(Value, Value)> = self
                .closure_keep
                .captures
                .iter()
                .filter(|(rec, _, _)| *rec == r)
                .filter_map(|(_, view, x)| self.owned_capture(function, data, r, view, *x))
                .collect();
            for (own, view) in captures {
                let let_go = || {
                    Value::Call(
                        data.def_nr("OpSetDbRef"),
                        vec![
                            Value::Var(h),
                            own.clone(),
                            Value::Call(data.def_nr("OpNullRefSentinel"), Vec::new()),
                        ],
                    )
                };
                for &t in &takers {
                    // Asked in turn, each while the displaced record still owns the slot: a
                    // live taker viewing that store takes it where its own slot is empty, or
                    // leaves it where that slot already owns this very store (a capture slot
                    // that is its own owner); either way the displaced record lets go, so the
                    // takers after it find nothing to take.  A taker owning another store, or
                    // not viewing this one, passes.  One test per taker: the code grows with
                    // the frame's fn-refs, never with their combinations.
                    let take = Value::Insert(vec![
                        Value::Call(
                            data.def_nr("OpSetDbRef"),
                            vec![Value::Var(t), own.clone(), get(h, own.clone())],
                        ),
                        let_go(),
                    ]);
                    let decide = v_if(
                        Value::Call(data.def_nr("OpRefIsNull"), vec![get(h, own.clone())]),
                        Value::Null,
                        v_if(
                            distinct(get(t, view.clone()), get(h, own.clone())),
                            Value::Null,
                            v_if(
                                Value::Call(data.def_nr("OpRefIsNull"), vec![get(t, own.clone())]),
                                take,
                                v_if(
                                    distinct(get(t, own.clone()), get(h, own.clone())),
                                    Value::Null,
                                    let_go(),
                                ),
                            ),
                        ),
                    );
                    // Not the displaced record itself (another fn-ref may name it too).
                    moves.push(v_if(
                        live(t),
                        v_if(distinct(Value::Var(t), Value::Var(h)), decide, Value::Null),
                        Value::Null,
                    ));
                }
            }
            if !moves.is_empty() {
                // Only where the displaced value is the record v held of r's site, and no
                // other name of the frame still holds it (it is about to be released).
                handover.push(v_if(
                    live(h),
                    v_if(
                        distinct(closure_of(disp), Value::Var(h)),
                        Value::Null,
                        Value::Insert(moves),
                    ),
                    Value::Null,
                ));
            }
            // The view names r's record wherever v holds it now, and nothing elsewhere.
            track.push(v_if(
                live(r),
                v_if(
                    distinct(closure_of(v), Value::Var(r)),
                    v_set(h, Value::Null),
                    v_set(h, Value::Var(r)),
                ),
                v_set(h, Value::Null),
            ));
        }
        (handover, track)
    }

    /// `@FR-L-CapKeep` at a REBIND of an owning fn-ref local: `(before, after)` the statement.
    /// The displaced value is copied aside before, and released after only where
    /// no other name of the frame — the local's new value, another holder, a closure record —
    /// holds the same store.  Released, it runs the record's cascade (`OpDropFnRef`) and frees
    /// the store; the copy is then nulled so the sweep of the temp releases nothing.
    pub(super) fn closure_keep_rebind(
        &mut self,
        stmt: &Value,
        function: &mut Function,
        data: &Data,
    ) -> Option<(Vec<Value>, Vec<Value>)> {
        if !self.closure_keep.gated {
            return None;
        }
        let Value::Set(ov, _) = stmt.unspan() else {
            return None;
        };
        let v = *self.var_mapping.get(ov).unwrap_or(ov);
        if !self.closure_keep.owning.contains(&v)
            || !self.var_scope.contains_key(&v)
            || !self.fnref_bound.iter().any(|b| b.contains(&v))
            || function.is_captured(v)
            || function.is_skip_free(v)
        {
            return None;
        }
        let Value::Set(_, rhs) = stmt.unspan() else {
            return None;
        };
        if Self::rhs_moves(rhs, v, data) {
            return None;
        }
        let fresh = Self::rhs_is_another_closure(rhs, v, function, data);
        let except: &[u16] = if fresh { &[v] } else { &[] };
        let mut holders = self.closure_keep_live(except);
        let records = if self.closure_keep.one_name {
            Vec::new()
        } else {
            self.closure_keep.records.clone()
        };
        let (link_pre, links, link_post) = self.closure_keep_links(function);
        holders.extend(links);
        let tp = function.tp(v).clone();
        self.lift_counter += 1;
        let tmp = function.add_temp_var(&format!("__fkeep_{}", self.lift_counter), &tp);
        self.var_scope.insert(tmp, self.scope);
        let pre = vec![v_set(tmp, Value::Var(v))];
        let mut release = Vec::new();
        if data.any_closure_drop() {
            release.push(call("OpDropFnRef", tmp, data));
        }
        release.push(call("OpFreeRef", tmp, data));
        let closure = Value::Call(data.def_nr("OpFnRefClosure"), vec![Value::Var(tmp)]);
        let (handover, track) = self.closure_keep_handover(v, tmp, function, data);
        let mut post = handover;
        post.extend(link_pre);
        post.push(Self::closure_keep_unless_shared(
            &closure,
            &holders,
            &records,
            Value::Insert(release),
            &Value::Null,
            data,
        ));
        post.extend(link_post);
        post.push(v_set(tmp, Value::Null));
        post.extend(track);
        // The move: `v` owns the closure from here on, and the name it came from holds nothing.
        if self.closure_keep.one_name
            && let Value::Var(from) = rhs.unspan()
        {
            let from = *self.var_mapping.get(from).unwrap_or(from);
            post.push(v_set(from, Value::Null));
        }
        Some((pre, post))
    }

    /// @PLN239 P5 S5, `@FR-L-CapKeep` — after a build `f = fn() {…}` in a frame whose closures have
    /// one name: the record local lets go of the record, which is `f`'s from here on, and the
    /// backing of a literal the record captured lets go of its store, which is the record's.  The
    /// next run of the build mints both anew.
    pub(super) fn closure_keep_moved_build(
        &self,
        stmt: &Value,
        function: &Function,
        data: &Data,
    ) -> Vec<Value> {
        let k = &self.closure_keep;
        if !k.one_name && k.given.is_empty() {
            return Vec::new();
        }
        let Some((_, build)) = closure_build(stmt) else {
            return Vec::new();
        };
        let database = data.def_nr("OpDatabase");
        let mut out = Vec::new();
        for r in build
            .operators
            .iter()
            .filter_map(|op| built_by(op, database))
        {
            let backings = match k.given.get(&r) {
                Some(backings) => backings.as_slice(),
                None if k.one_name => k.moved_backings.get(&r).map_or(&[][..], Vec::as_slice),
                None => continue,
            };
            for v in std::iter::once(&r).chain(backings) {
                let nothing = if matches!(function.tp(*v).base(), Type::Function(..)) {
                    Value::Null
                } else {
                    Value::Call(data.def_nr("OpNullRefSentinel"), Vec::new())
                };
                let v = *self.var_mapping.get(v).unwrap_or(v);
                out.push(v_set(v, nothing));
            }
        }
        out
    }

    /// `@FR-L-CapOwn`, `@FR-F-Ret` — is the value `rhs` gives fn-ref `v` a closure the displaced
    /// value cannot be?  A function constant or null holds no closure, and a call's answer is
    /// a value of its own (`(F-Ret)`) unless the callee is handed something that holds a closure:
    /// `v` itself, or an argument whose type can carry a fn-ref (a field, an element, a tuple
    /// member).  Then the displaced value is released without asking whether the answer is
    /// it.  Any other right-hand side may be the displaced closure (a build rebuilding its
    /// record in place, a field read, a callee handed `v`) and answers no.
    /// Is `rhs` a call to a MOVED variant handed `v` at a moved parameter (`variants`)?  The
    /// callee then owns the closure `v` held: it frees it on the exits that do not answer it and
    /// hands it up on the exits that do, so the rebind displaces nothing.
    fn rhs_moves(rhs: &Value, v: u16, data: &Data) -> bool {
        let Value::Call(f, args) = rhs.unspan() else {
            return false;
        };
        let mask = data.def(*f).moved_params();
        mask != 0
            && args.iter().enumerate().any(|(i, a)| {
                i < 64 && mask & (1u64 << i) != 0 && matches!(a.unspan(), Value::Var(x) if *x == v)
            })
    }

    fn rhs_is_another_closure(rhs: &Value, v: u16, function: &Function, data: &Data) -> bool {
        if crate::env_once!(std::env::var_os("LOFT_NO_FRESH_FNREF_REBIND").is_some()) {
            return false;
        }
        match rhs.unspan() {
            Value::Null | Value::Int(_) => true,
            Value::Call(f, args) => {
                let def = data.def(*f);
                matches!(def.def_type, crate::data::DefType::Function)
                    && !def.is_operator()
                    && !Value::Insert(args.clone()).reads_var(v)
                    && !args
                        .iter()
                        .any(|a| value_may_carry_fnref(a, function, data))
            }
            _ => false,
        }
    }

    /// The assignments of null, right after `stmt`, to the names whose closure it gave to its target
    /// and that nothing names again (`ClosureKeep::spent`).
    pub(super) fn spent_givers(&self, stmt: &Value) -> Vec<Value> {
        let Value::Set(h, rhs) = stmt.unspan() else {
            return Vec::new();
        };
        if self.closure_keep.spent.is_empty() || !self.closure_keep.owning.contains(h) {
            return Vec::new();
        }
        let mut spent: Vec<u16> = var_mentions_in(rhs)
            .into_keys()
            .filter(|x| self.closure_keep.spent.contains(x))
            .map(|x| *self.var_mapping.get(&x).unwrap_or(&x))
            .collect();
        spent.sort_unstable();
        spent.into_iter().map(|x| v_set(x, Value::Null)).collect()
    }

    /// `@FR-L-CapOwn` at a REBIND of a fn-ref local that holds a CALL's closure: `(before,
    /// after)` the statement, or `None` where it is not such a rebind (loft#1609).
    ///
    /// A closure record that left its frame is released by the fn-ref holding it, and once the
    /// local names the new value nothing names the old one.  Before the statement the old
    /// value is copied into a displaced temp; after it, the temp gives up a closure it shares
    /// with the new value (`OpFnRefDetachShared` — `f = keep(f)` hands the same record back),
    /// runs the record's cascade and frees its store, and is set to null so the scope-end
    /// sweep of the temp releases nothing.  Declined where another local shares the fn-ref
    /// (`g = f`: releasing it here would leave `g` a freed closure).
    ///
    /// What decides is the DISPLACED value, never the new one: `f = mk(); f = plain` and
    /// `f = mk(); f = |…| 0` displace a call's closure exactly as `f = mk(); f = mk()` does,
    /// and asking whether the right-hand side was a call left those records and their captures
    /// unreleased (loft#2155).  The old value may instead be a record this FRAME built (an
    /// earlier statement, a loop's earlier pass), which releases through itself; so the
    /// release is guarded by store identity against each of the frame's records, and runs
    /// only for a displaced closure that is none of them.
    pub(super) fn fnref_call_rebind(
        &mut self,
        stmt: &Value,
        function: &mut Function,
        data: &Data,
    ) -> Option<(Vec<Value>, Vec<Value>)> {
        let Value::Set(ov, rhs) = stmt.unspan() else {
            return None;
        };
        let v = *self.var_mapping.get(ov).unwrap_or(ov);
        if Self::rhs_moves(rhs, *ov, data) || Self::rhs_moves(rhs, v, data) {
            return None;
        }
        if self.closure_keep.given_on.contains(ov) || self.closure_keep.given_on.contains(&v) {
            return None;
        }
        if !matches!(function.tp(v).base(), Type::Function(..))
            || !self.fnref_bound.iter().any(|b| b.contains(&v))
            || !self.var_scope.contains_key(&v)
            || function.is_argument(v)
            || function.is_captured(v)
            || function.is_compiler_generated(v)
            || function.is_skip_free(v)
        {
            return None;
        }
        let count = function.count();
        // Any frame local in its deps other than a closure record is a value this release
        // cannot reason about, as before.
        if function
            .tp(v)
            .depend()
            .iter()
            .any(|&r| r < count && !super::capture_builds::is_record_local(function, r))
        {
            return None;
        }
        // Guarded against EVERY closure record of the frame, not the ones the deps name: a
        // fn-ref's dep names only the last record assigned to it, so `r = |…| a; r = |…| b`
        // displaces a record its type does not name; that record is released at its own
        // scope end, so releasing it here too would free it twice, captures included.
        let frame_records: Vec<u16> = (0..count)
            .filter(|&r| super::capture_builds::is_record_local(function, r))
            .filter(|&r| !self.closure_keep.record_moved(r))
            .collect();
        if (0..count).any(|u| {
            u != v
                && matches!(function.tp(u).base(), Type::Function(..))
                && function.tp(u).depend().contains(&v)
        }) {
            return None;
        }
        let tp = function.tp(v).clone();
        self.lift_counter += 1;
        let tmp = function.add_temp_var(&format!("__fdisp_{}", self.lift_counter), &tp);
        self.var_scope.insert(tmp, self.scope);
        let pre = vec![v_set(tmp, Value::Var(v))];
        let Value::Set(_, rhs) = stmt.unspan() else {
            return None;
        };
        let mut post = if Self::rhs_is_another_closure(rhs, v, function, data) {
            Vec::new()
        } else {
            vec![Value::Call(
                data.def_nr("OpFnRefDetachShared"),
                vec![Value::Var(tmp), Value::Var(v)],
            )]
        };
        let mut release = Vec::new();
        if data.any_closure_drop() {
            release.push(call("OpDropFnRef", tmp, data));
        }
        release.push(call("OpFreeRef", tmp, data));
        if frame_records.is_empty() {
            post.extend(release);
        } else {
            let closure = Value::Call(data.def_nr("OpFnRefClosure"), vec![Value::Var(tmp)]);
            post.push(Self::closure_keep_unless_shared(
                &closure,
                &[],
                &frame_records,
                Value::Insert(release),
                &Value::Null,
                data,
            ));
        }
        post.push(v_set(tmp, Value::Null));
        Some((pre, post))
    }
}

/// `@FR-L-CapKeep` — the closure records and the fn-ref locals of one frame whose
/// releases are decided by STORE IDENTITY at run time.
///
/// `@FR-L-CapScalar` makes every build of a closure its own value, and `@FR-L-CapOwn` frees each
/// record once.  A record built in a loop is rebuilt in place on the next pass, which is right
/// while nothing else names it, and a fn-ref local kept from an earlier pass (`if i == 0 { g =
/// f }`) is such a name.  Which pass was kept is a per-run fact, so where more than one name can
/// reach one record the frame asks, at the moment it would let a record go, whether any other
/// of its names still holds that store:
/// - a build that would rebuild a record another fn-ref still names builds a new one instead
///   (`Scopes::closure_keep_detach`);
/// - a rebind of a fn-ref releases the record it displaced only where no other name holds it
///   (`Scopes::closure_keep_rebind`);
/// - the scope-end sweep releases a record, or a fn-ref's closure, only where no name released
///   after it holds the same store (`Scopes::closure_keep_stand_down`).
///
/// One fn-ref bound to builds of two or more records (each arm of a branch binding `h`) is the
/// same question without a loop: its dep list names only the last record, so which one it holds
/// is known only by identity (loft#2272).
///
/// `holders` are the frame's own fn-ref locals, `records` its `___clos_N` locals not confined
/// to one pass.  `owning` are the holders every assignment of which yields a closure this
/// frame owns (a build, another holder, a call's result): only a displaced value of those is
/// ever released at a rebind, so a fn-ref that may view a caller's closure never is.
/// `LOFT_NO_CLOSURE_KEEP=1` leaves every frame ungated — the bisect step for a wrong value, a
/// leak or a double release out of a closure kept from one loop pass.
#[derive(Default)]
pub(crate) struct ClosureKeep {
    pub(super) gated: bool,
    /// @PLN239 P5 S5 — every bind of one holder to another moves the closure, so each closure has
    /// one name at every point and every release is a plain one ([`binds_all_move`]).
    pub(super) one_name: bool,
    /// In such a frame, the literal backings each record's build captures: their stores move to
    /// the record with the build ([`builds_all_move`]).
    moved_backings: HashMap<u16, Vec<u16>>,
    /// `@FR-G-Call` — the records whose closure a generator's frame takes, each with the
    /// literal backings its build captures ([`given_builds`]): they leave their locals at the
    /// build, whatever the rest of the frame does.
    given: HashMap<u16, Vec<u16>>,
    pub(super) records: Vec<u16>,
    /// Gated because a fn-ref bound to a record build is re-bound to a lambda that captures
    /// nothing: the frame's records are then released even where the return may hold one,
    /// behind their stand-down against the returned fn-ref (`get_free_vars`).
    pub(super) plain_rebound: bool,
    /// The `___clos_N` locals confined to one pass: the frame frees each at its end, so a
    /// fn-ref holding one's record stands down against it (`closure_keep_stand_down`).
    confined_records: Vec<u16>,
    pub(super) holders: Vec<u16>,
    pub(super) owning: HashSet<u16>,
    /// In a frame whose text tells every closure's owner, the names that release nothing
    /// (`settled_closures`).
    pub(super) borrowers: HashSet<u16>,
    /// The holders outside `owning` whose closure one in it takes over ([`given_on`]).
    pub(super) given_on: HashSet<u16>,
    /// Those of `given_on` that nothing names after the assignment they give in.
    pub(super) spent: HashSet<u16>,
    /// Every capture a build writes: `(record, offset, captured local)`.
    captures: Vec<(u16, Value, u16)>,
    /// Every fn-ref closure half a build writes: `(record, offset)`.
    captured_fn_slots: Vec<(u16, Value)>,
    /// The same slots with the fn local each captures: `(record, slot, local)`.
    captured_fns: Vec<(u16, Value, u16)>,
    /// The fn-ref locals each record's build is bound to directly (`f = fn() {…}`).
    targets: HashMap<u16, Vec<u16>>,
    /// The `&fn(…)` parameters: a record written through one is the CALLER's name for it.
    pub(super) links: Vec<u16>,
    /// Per `(fn-ref local, record local)`, a typed VIEW of the record of that build site the
    /// fn-ref holds, set at each of its rebinds: the fn-ref's own closure half carries no type,
    /// so its next rebind reads the record it displaces through this (`closure_keep_handover`).
    /// A record is not released while a name holds it, so the view never outlives it.
    pub(super) kept: HashMap<(u16, u16), u16>,
    /// The `___clos_N` locals whose build lies inside a loop: only such a site builds twice in
    /// one frame, so only its records can coexist and need a hand-over (`closure_keep_handover`).
    pub(super) loop_built: HashSet<u16>,
    /// The records each holder can name, read off its binds ([`records_held`]); a holder left
    /// out may name any.
    held: HashMap<u16, HashSet<u16>>,
    /// `@PLN239` P1c — each build's class ([`closure_classes`]), read off the body before the
    /// scope pass: a release that only one holder can reach takes the plain path.
    pub(super) classes: Vec<(u16, ClosureClass)>,
}

/// The names of `dead` that the pass `bl` gives a closure a call made over the closure of another of
/// them, by number: `b` of `b = wrap(f)`.
///
/// `b` is released ahead of `f` (`@FR-H-Drop`).  Where a name from outside the loop keeps `b`'s
/// closure, that one is not released, and it takes `f`'s over (`@FR-L-CapOwn`): the release of `f`
/// reads so through the name `b`, which therefore names its closure until all of them had their turn.
/// The pass resets it twice, and `capture_takeover` moves the first reset to where `b`'s closure is
/// freed.  `LOFT_NO_WRAPPER_NAMED_TO_END=1` resets it once.
fn made_over_dead(dead: &[u16], bl: &Block, data: &Data) -> Vec<u16> {
    let mut out: Vec<u16> = Vec::new();
    if dead.len() < 2 || crate::env_once!(crate::keys::env_set("LOFT_NO_WRAPPER_NAMED_TO_END")) {
        return out;
    }
    let over_another = |b: u16, call: &Value| {
        let Value::Call(g, args) = call else {
            return false;
        };
        matches!(data.def(*g).returned().base(), Type::Function(..))
            && crate::capture_takeover::captured_params(data, *g)
                .into_iter()
                .any(|p| {
                    matches!(args.get(p).map(Value::unspan), Some(Value::Var(f))
                        if *f != b && dead.contains(f))
                })
    };
    for op in &bl.operators {
        op.walk(&mut |n| {
            if let Value::Set(b, value) = n
                && dead.contains(b)
                && !out.contains(b)
                && value.any_node(&mut |c| over_another(*b, c))
            {
                out.push(*b);
            }
        });
    }
    out.sort_unstable();
    out
}

impl ClosureKeep {
    /// Does record local `r` hold nothing after each of its builds, the closure having moved to
    /// the name it was built for ([`Scopes::closure_keep_moved_build`])?
    pub(super) fn record_moved(&self, r: u16) -> bool {
        self.given.contains_key(&r) || (self.one_name && self.records.contains(&r))
    }

    /// Whether a fn-ref OTHER than the record `r`'s build target may hold it (`first = f`), so
    /// that two runs of the build coexist.  A record only ever bound to its own target is
    /// displaced and released by the next build.
    pub(crate) fn kept_elsewhere(&self, r: u16) -> bool {
        let own = self.targets.get(&r);
        self.holders
            .iter()
            .any(|h| own.is_none_or(|ts| !ts.contains(h)))
    }

    /// Can the fn-ref `h` name a record of `r`'s build site?
    fn may_hold(&self, h: u16, r: u16) -> bool {
        self.held.get(&h).is_none_or(|rs| rs.contains(&r))
    }

    /// The locals captured by a record a fn-ref can keep from one run of its build to the next
    /// (a gated frame): such records COEXIST, so each must borrow its capture and one owner
    /// slot carry the store (`owner_witness_locals`).
    /// Only a build in a loop runs twice: records of builds outside one have a local each, and
    /// which of them leaves is asked of the record (`capture_adoption::group_leaver_is_per_run`).
    pub(crate) fn kept_captures(&self) -> Vec<u16> {
        if !self.gated || self.one_name {
            return Vec::new();
        }
        let mut out: Vec<u16> = self
            .captures
            .iter()
            .filter(|(r, _, _)| self.kept_elsewhere(*r))
            .filter(|(r, _, _)| self.loop_built.contains(r) || crate::keys::captor_leaver_off())
            .map(|(_, _, x)| *x)
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Whether the frame decides at run time if the record `r` was delivered through a
    /// `&fn(…)` parameter, instead of taking every link write as a delivery.
    pub(crate) fn decides_link(&self, r: u16) -> bool {
        self.gated && !self.links.is_empty() && self.records.contains(&r)
    }
}

/// The closure records each holder of `keep` can name: those its binds build, and those of the
/// holders it is bound from.  A holder given anything else (a call's answer, a value read from a
/// container), handed out by reference, or captured, where a closure's body may bind it, is left
/// out: it may name any.  A holder that cannot name a build's record needs no hand-over of it
/// ([`Scopes::closure_keep_handover`]).
fn records_held(
    keep: &ClosureKeep,
    data: &Data,
    function: &Function,
    code: &Value,
) -> HashMap<u16, HashSet<u16>> {
    let mut held: HashMap<u16, HashSet<u16>> = HashMap::default();
    if crate::env_once!(std::env::var_os("LOFT_NO_HELD_RECORDS").is_some()) {
        return held;
    }
    let (database, create_stack) = (data.def_nr("OpDatabase"), data.def_nr("OpCreateStack"));
    let mut any: HashSet<u16> = keep
        .holders
        .iter()
        .copied()
        .filter(|&h| function.is_captured(h))
        .collect();
    let mut from: Vec<(u16, u16)> = Vec::new();
    code.walk(&mut |n| match n.unspan() {
        Value::Call(d, args) if *d == create_stack => {
            if let Some(Value::Var(x)) = args.first().map(Value::unspan) {
                any.insert(*x);
            }
        }
        Value::Set(h, rhs) if keep.holders.contains(h) => {
            let mut tails = Vec::new();
            branch_results(rhs, &mut tails);
            for t in tails {
                match t.unspan() {
                    Value::Null | Value::Int(_) => {}
                    Value::Var(x) if keep.holders.contains(x) => from.push((*h, *x)),
                    Value::Block(b) if b.name == "fn_ref_with_closure" => {
                        let built: Vec<u16> = b
                            .operators
                            .iter()
                            .filter_map(|op| built_by(op, database))
                            .collect();
                        if built.is_empty() {
                            any.insert(*h);
                        }
                        held.entry(*h).or_default().extend(built);
                    }
                    _ => {
                        any.insert(*h);
                    }
                }
            }
        }
        _ => {}
    });
    let mut changed = true;
    while changed {
        changed = false;
        for &(h, x) in &from {
            if any.contains(&x) {
                changed |= any.insert(h);
            }
            let given = held.get(&x).cloned().unwrap_or_default();
            let mine = held.entry(h).or_default();
            let before = mine.len();
            mine.extend(given);
            changed |= mine.len() != before;
        }
    }
    for &h in &keep.holders {
        held.entry(h).or_default();
    }
    held.retain(|h, _| !any.contains(h));
    held
}

/// `LOFT_NO_BRANCH_JOIN_SHARE=1` reads a fn-ref local set from a value branch as holding a
/// record of its own, as before loft#2923: the branch's arms are not read for another holder.
fn branch_join_share() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_NO_BRANCH_JOIN_SHARE").is_some())
}

/// The results a value branch can yield: each arm of an `If`, and the LAST operator of a
/// value `Block` or an `Insert`, seen through a `Span` — the wrappers
/// `Scopes::arm_tails_need_binding` reads through.  Anything else is its own result, so a
/// shape this does not open is read whole, and the caller's fallback (`foreign`) answers it.
pub(super) fn branch_results<'v>(node: &'v Value, out: &mut Vec<&'v Value>) {
    match node.unspan() {
        Value::If(_, t, f) => {
            branch_results(t, out);
            branch_results(f, out);
        }
        Value::Block(bl) if bl.name != "fn_ref_with_closure" && !bl.operators.is_empty() => {
            branch_results(&bl.operators[bl.operators.len() - 1], out);
        }
        Value::Insert(ops) if !ops.is_empty() => branch_results(&ops[ops.len() - 1], out),
        _ => out.push(node),
    }
}

#[expect(clippy::too_many_lines, reason = "inherited")]
pub(crate) fn closure_keep_set(data: &Data, function: &Function, code: &Value) -> ClosureKeep {
    if crate::env_once!(std::env::var_os("LOFT_NO_CLOSURE_KEEP").is_some()) {
        return ClosureKeep::default();
    }
    if let Some(known) = super::settled_closures::settled(data, function, code) {
        let mut holders: Vec<u16> = known.owners.union(&known.borrowers).copied().collect();
        holders.sort_unstable();
        return ClosureKeep {
            gated: true,
            one_name: true,
            classes: closure_classes(data, function, code),
            holders,
            owning: known.owners,
            borrowers: known.borrowers,
            records: known.records,
            moved_backings: known.backings,
            ..ClosureKeep::default()
        };
    }
    let confined = pass_confined_records(data, function, code);
    let mut out = ClosureKeep {
        classes: closure_classes(data, function, code),
        given: super::called_closures::given_builds(data, function, code),
        ..ClosureKeep::default()
    };
    for (r, backings) in super::wrapped_builds::moved(data, function, code) {
        out.given.entry(r).or_insert(backings);
    }
    // What the record captured stays with the frame, so no backing goes along.
    for (record, _) in super::mixed_names::frame_builds(data, function, code) {
        out.given.entry(record).or_default();
    }
    // `LOFT_TRACE_CLOSURE_CLASS=1` names each build's class as the scope pass reads it, to set
    // beside `loft introspect --show-ownership`'s reading after it: the two must agree.
    if crate::env_once!(std::env::var_os("LOFT_TRACE_CLOSURE_CLASS").is_some()) {
        for (rec, class) in &out.classes {
            crate::loft_eprintln!(
                "[class-pre] {} {} {class:?}",
                function.name,
                function.name(*rec)
            );
        }
    }
    let mut mirrored = false;
    let folded = super::settled_closures::folded_names(function, code);
    for v in 0..function.count() {
        if folded.contains(&v) {
            continue;
        }
        if function.is_argument(v) {
            if let Type::RefVar(inner) = function.tp(v).base()
                && matches!(inner.base(), Type::Function(..))
            {
                out.links.push(v);
            }
            continue;
        }
        match function.tp(v).base() {
            // A tuple member's mirror is one of the frame's names for its record
            // (`tuple_fn_mirror`), whose release store identity decides.
            Type::Function(..) if super::tuple_fn_mirror::is_mirror(function, v) => {
                out.holders.push(v);
                mirrored = true;
            }
            // A displaced closure that waits for a generator's handle is a name like any other.
            Type::Function(..)
                if !function.is_compiler_generated(v)
                    || super::called_closures::waits(function, v) =>
            {
                out.holders.push(v);
            }
            Type::Reference(r, _) if function.label(v).starts_with("___clos_") => {
                if confined.contains(r) {
                    out.confined_records.push(v);
                } else {
                    out.records.push(v);
                }
            }
            _ => {}
        }
    }
    let database = data.def_nr("OpDatabase");
    let mut built_in_loop = false;
    let mut shared = mirrored;
    let mut foreign: HashSet<u16> = HashSet::default();
    // The three `&mut` out-params are one answer taken in one pass; bundling them into a
    // struct would name a type that exists only to satisfy the count.  Same reading as the
    // other 27 sites that carry this allow.
    #[allow(clippy::too_many_arguments)]
    fn walk(
        node: &Value,
        in_loop: bool,
        keep: &ClosureKeep,
        data: &Data,
        database: u32,
        built_in_loop: &mut bool,
        shared: &mut bool,
        foreign: &mut HashSet<u16>,
        loop_built: &mut HashSet<u16>,
    ) {
        let inner = in_loop || matches!(node.unspan(), Value::Loop(_));
        match node.unspan() {
            Value::Call(d, args)
                if in_loop
                    && *d == database
                    && matches!(args.first().map(Value::unspan), Some(Value::Var(r)) if keep.records.contains(r)) =>
            {
                *built_in_loop = true;
                if let Some(Value::Var(r)) = args.first().map(Value::unspan) {
                    loop_built.insert(*r);
                }
            }
            Value::Set(p, rhs)
                if keep.links.contains(p)
                    && matches!(rhs.unspan(), Value::Var(x) if keep.holders.contains(x)) =>
            {
                *shared = true;
            }
            Value::Set(h, rhs) if keep.holders.contains(h) => match rhs.unspan() {
                Value::Var(x) if keep.holders.contains(x) => *shared = true,
                // A holder set from a call that is handed a fn-ref may hold the record that
                // fn-ref names: another holder (`g = pass(f)`), or a record built in the
                // argument itself (`g = pass(fn(x) {…})`) — the two spellings of one
                // sharing, whose release is then decided by store identity (`@FR-L-CapKeep`).
                Value::Call(d, args) if !data.def(*d).name().starts_with("Op") => {
                    if args.iter().any(|a| lends_closure(a, keep, data)) {
                        *shared = true;
                    }
                }
                Value::CallRef(_, args)
                    if crate::keys::given_answer_refusal_off()
                        && !crate::keys::hand_back_name_off()
                        && args.iter().any(|a| lends_closure(a, keep, data)) =>
                {
                    *shared = true;
                }
                Value::Block(b) if b.name == "fn_ref_with_closure" => {}
                Value::Null | Value::Int(_) => {}
                // A value branch is the same sharing as `h = x` on every path that yields
                // another holder (`pick = if c { fwd } else { inner }`, loft#2923): read each
                // arm's result as the plain right-hand side is read (`@FR-L-CapKeep`: a copy
                // in another local is one more name, released once by the last).
                Value::If(..) | Value::Block(_) | Value::Insert(_) if branch_join_share() => {
                    let mut tails = Vec::new();
                    branch_results(rhs, &mut tails);
                    for t in tails {
                        match t.unspan() {
                            Value::Var(x) if keep.holders.contains(x) => *shared = true,
                            Value::Block(b) if b.name == "fn_ref_with_closure" => {}
                            Value::Null | Value::Int(_) => {}
                            // An arm that is a call handed a closure hands that one back.
                            Value::Call(..) if lends_closure(t, keep, data) => *shared = true,
                            _ => {
                                foreign.insert(*h);
                            }
                        }
                    }
                }
                _ => {
                    foreign.insert(*h);
                }
            },
            _ => {}
        }
        node.unspan().for_each_child(&mut |ch| {
            walk(
                ch,
                inner,
                keep,
                data,
                database,
                built_in_loop,
                shared,
                foreign,
                loop_built,
            );
        });
    }
    let mut loop_built: HashSet<u16> = HashSet::default();
    walk(
        code,
        false,
        &out,
        data,
        database,
        &mut built_in_loop,
        &mut shared,
        &mut foreign,
        &mut loop_built,
    );
    out.loop_built = loop_built;
    let loop_or_shared =
        (built_in_loop && !out.records.is_empty()) || (shared && !out.holders.is_empty());
    // A fn-ref bound to two records needs two: the walk below is skipped for every other frame.
    // A holder ever re-bound to a lambda that captures nothing (`h = <fn number>`).
    let mut plain_holder = false;
    if crate::keys::plain_rebind_keep() {
        code.walk(&mut |n| {
            if let Value::Set(x, rhs) = n.unspan()
                && out.holders.contains(x)
                && matches!(rhs.unspan(), Value::Int(_))
            {
                plain_holder = true;
            }
        });
    }
    // `f = fn() { k }; if c { f = made(2) }`: one name for a closure of the frame's own and for one
    // that a call answers.  The type of `f` says the frame owns what it holds, so `f` releases it on
    // every path; the frame's record has to be `f`'s from the build on.  Taken only where the text
    // proves that ([`binds_all_move`], [`builds_all_move`]): no store test is added for it.
    let call_rebound = out.records.len() == 1 && call_rebinds_a_build(&out, data, function, code);
    if !loop_or_shared && out.records.len() < 2 && !plain_holder && !call_rebound {
        // Nothing to keep; the classes still hold (@PLN239 P1c).
        return ClosureKeep {
            classes: std::mem::take(&mut out.classes),
            given: std::mem::take(&mut out.given),
            ..ClosureKeep::default()
        };
    }
    let mut targets: HashMap<u16, Vec<u16>> = HashMap::default();
    code.walk(&mut |n| {
        if let Value::Set(h, rhs) = n.unspan()
            && let Value::Block(b) = rhs.unspan()
            && b.name == "fn_ref_with_closure"
        {
            for op in &b.operators {
                if let Value::Call(d, args) = op.unspan()
                    && *d == database
                    && let Some(Value::Var(r)) = args.first().map(Value::unspan)
                    && out.records.contains(r)
                {
                    targets.entry(*r).or_default().push(*h);
                }
            }
        }
    });
    out.targets = targets;
    // loft#2272 — one fn-ref local bound to builds of TWO OR MORE records (each arm of a
    // branch, or a build and a conditional rebind): its dep list names only the last, so the
    // record it really holds is known only by store identity.
    let mut bound_to: HashMap<u16, HashSet<u16>> = HashMap::default();
    for (r, hs) in &out.targets {
        for h in hs {
            bound_to.entry(*h).or_default().insert(*r);
        }
    }
    let multi_bound = bound_to.values().any(|rs| rs.len() > 1);
    // …or bound to one record build and also re-bound to a lambda that captures nothing
    // (`h = <fn number>`): which of the two it holds at the end is a run-time fact as well.
    let plain_rebound = plain_holder
        && bound_to.keys().any(|h| {
            let mut plain = false;
            code.walk(&mut |n| {
                if let Value::Set(x, rhs) = n.unspan()
                    && x == h
                    && matches!(rhs.unspan(), Value::Int(_))
                {
                    plain = true;
                }
            });
            plain
        });
    out.gated = loop_or_shared || multi_bound || plain_rebound;
    out.plain_rebound = plain_rebound;
    if !out.gated && !call_rebound {
        // Nothing to keep; the classes still hold (@PLN239 P1c).
        return ClosureKeep {
            classes: std::mem::take(&mut out.classes),
            given: std::mem::take(&mut out.given),
            ..ClosureKeep::default()
        };
    }
    let set_dbref = data.def_nr("OpSetDbRef");
    let fn_closure = data.def_nr("OpFnRefClosure");
    let mut captures = Vec::new();
    // loft#2961 — a record in a struct that stays borrows, and ends with the struct: no name keeps
    // it, and its slot may not be read past the struct's end.
    let hosted = if crate::keys::frame_host_borrows() {
        super::capture_adoption::handed_host_records(data, function, code)
    } else {
        HashSet::default()
    };
    let is_hosted =
        |r: u16| matches!(function.tp(r).base(), Type::Reference(rec, _) if hosted.contains(rec));
    let mut captured_fn_slots = Vec::new();
    let mut captured_fns = Vec::new();
    code.walk(&mut |n| {
        if let Value::Call(d, args) = n.unspan()
            && *d == set_dbref
            && let (Some(Value::Var(r)), Some(off), Some(third)) = (
                args.first().map(Value::unspan),
                args.get(1),
                args.get(2).map(Value::unspan),
            )
            && out.records.contains(r)
            && !is_hosted(*r)
        {
            match third {
                Value::Var(x) => captures.push((*r, off.clone(), *x)),
                Value::Call(c, of) if *c == fn_closure => {
                    if let Some(Value::Var(x)) = of.first().map(Value::unspan) {
                        captured_fns.push((*r, off.clone(), *x));
                    }
                    if !crate::env_once!(crate::keys::env_set(
                        "LOFT_NO_REBOUND_CAPTURED_FN_STAND_DOWN"
                    )) {
                        captured_fn_slots.push((*r, off.clone()));
                    }
                }
                _ => {}
            }
        }
    });
    out.captures = captures;
    out.captured_fn_slots = captured_fn_slots;
    out.captured_fns = captured_fns;
    // A mirror re-reads the tuple it stands for, so its bind is foreign by spelling; it owns
    // what the tuple holds unless the tuple is a parameter's shadow, whose mirror depends on the
    // parameter and only views the caller's record (`tuple_fn_mirror`).
    foreign.retain(|h| {
        !super::tuple_fn_mirror::is_mirror(function, *h) || !function.tp(*h).depend().is_empty()
    });
    out.owning = out
        .holders
        .iter()
        .copied()
        .filter(|h| !foreign.contains(h))
        .collect();
    (out.given_on, out.spent) = given_on(&out, code);
    out.held = records_held(&out, data, function, code);
    if !mirrored
        && binds_all_move(&out, data, function, code)
        && let Some(backings) = builds_all_move(&out, data, function, code, !out.gated)
    {
        out.one_name = true;
        out.moved_backings = backings;
    }
    if !out.gated {
        if !out.one_name {
            return ClosureKeep {
                classes: std::mem::take(&mut out.classes),
                given: std::mem::take(&mut out.given),
                ..ClosureKeep::default()
            };
        }
        out.gated = true;
    }
    if crate::env_once!(std::env::var_os("LOFT_TRACE_CLOSURE_KEEP").is_some()) {
        eprintln!(
            "[closure-keep] {}: one-name {} records {:?} holders {:?} owning {:?}",
            function.name,
            out.one_name,
            out.records
                .iter()
                .map(|&v| function.name(v).to_string())
                .collect::<Vec<_>>(),
            out.holders
                .iter()
                .map(|&v| function.name(v).to_string())
                .collect::<Vec<_>>(),
            out.owning
                .iter()
                .map(|&v| function.name(v).to_string())
                .collect::<Vec<_>>(),
        );
    }
    out
}

/// `@FR-H-FreeTwice` — the holders outside `owning` that give their closure to one in it which outlives
/// the pass: `for … { f = h(i); a = if c { f } else { … } }` with `a` declared before the loop.  The
/// name that lives on releases each closure at its next assignment, so the one that gave it must not
/// release it at its own.  Where the taker's every mention lies in the pass, the taker is the one that
/// stands aside at the end of it, and the giver keeps its release.
///
/// Beside them the SPENT ones: a giver that nothing names but the assignment it gives in, as the name
/// an arm's own closure has.  It holds nothing after that assignment
/// ([`Scopes::spent_givers`]), so the taker has no other name to stand aside for.
/// `LOFT_NO_GIVEN_ON_DECLINE=1` finds none of either.
fn given_on(keep: &ClosureKeep, code: &Value) -> (HashSet<u16>, HashSet<u16>) {
    struct Givers<'a> {
        keep: &'a ClosureKeep,
        all: HashMap<u16, usize>,
        given: HashSet<u16>,
        /// The mentions of each giver in the assignments it gives in, and in those of null.
        in_place: HashMap<u16, usize>,
    }
    fn walk(node: &Value, pass: Option<&HashMap<u16, usize>>, g: &mut Givers) {
        let own = match node.unspan() {
            Value::Loop(_) => Some(var_mentions_in(node)),
            _ => None,
        };
        let pass = own.as_ref().or(pass);
        match node.unspan() {
            Value::Set(x, rhs) if matches!(rhs.unspan(), Value::Null) => {
                *g.in_place.entry(*x).or_insert(0) += 1;
            }
            Value::Set(h, rhs)
                if g.keep.owning.contains(h) && pass.is_none_or(|p| p.get(h) != g.all.get(h)) =>
            {
                let mut tails = Vec::new();
                branch_results(rhs, &mut tails);
                let named = var_mentions_in(rhs);
                for t in tails {
                    if let Value::Var(x) = t.unspan()
                        && x != h
                        && g.keep.holders.contains(x)
                        && !g.keep.owning.contains(x)
                    {
                        g.given.insert(*x);
                    }
                }
                for (x, n) in named {
                    *g.in_place.entry(x).or_insert(0) += n;
                }
                return;
            }
            _ => {}
        }
        node.unspan().for_each_child(&mut |c| walk(c, pass, g));
    }
    let mut g = Givers {
        keep,
        all: var_mentions_in(code),
        given: HashSet::default(),
        in_place: HashMap::default(),
    };
    if !crate::env_once!(std::env::var_os("LOFT_NO_GIVEN_ON_DECLINE").is_some()) {
        walk(code, None, &mut g);
    }
    let spent = g
        .given
        .iter()
        .copied()
        .filter(|x| g.in_place.get(x) == g.all.get(x))
        .collect();
    (g.given, spent)
}

/// `@FR-L-CapOwn`, `@FR-H-FreeTwice` — is a holder given both a closure built in the frame and one
/// that a call answers for its caller?
fn call_rebinds_a_build(
    keep: &ClosureKeep,
    data: &Data,
    function: &Function,
    code: &Value,
) -> bool {
    let mut built: HashSet<u16> = HashSet::default();
    let mut answered: HashSet<u16> = HashSet::default();
    code.walk(&mut |n| {
        if let Some((h, build)) = closure_build(n) {
            if record_built(build, data).is_none_or(|r| !keep.given.contains_key(&r)) {
                built.insert(h);
            }
        } else if let Value::Set(h, rhs) = n.unspan()
            && keep.holders.contains(h)
            && matches!(rhs.unspan(), Value::Call(..))
            && Scopes::rhs_is_another_closure(rhs, *h, function, data)
        {
            answered.insert(*h);
        }
    });
    answered
        .iter()
        .any(|h| built.contains(h) && super::mixed_names::releases_its_closure(function, *h))
}

/// @PLN239 P5 S5, `@FR-L-CapKeep` — does every bind `f = g` in the frame leave `g` unread, so that
/// the bind is a move and no two names ever hold one closure?
///
/// Taken only where the whole frame is decided: it has no `&fn(…)` parameter, and each holder is an
/// uncaptured local set from null, a plain function, a call that is handed no closure (its answer
/// is a value of its own), a closure built there ([`builds_all_move`]), or another holder.  Beside
/// those binds a holder is called, returned or lent to a function that only calls it, nothing else.  Any other mention answers no, which
/// leaves the frame to the store tests it has today.  `LOFT_NO_KEEP_MOVE=1` always answers no.
fn binds_all_move(keep: &ClosureKeep, data: &Data, function: &Function, code: &Value) -> bool {
    if crate::env_once!(std::env::var_os("LOFT_NO_KEEP_MOVE").is_some())
        || !keep.confined_records.is_empty()
        || !keep.links.is_empty()
        || keep
            .holders
            .iter()
            .any(|h| !keep.owning.contains(h) || function.is_captured(*h))
    {
        return false;
    }
    let holder = |n: &Value| match n.unspan() {
        Value::Var(x) if keep.holders.contains(x) => Some(*x),
        _ => None,
    };
    let mut known = true;
    // Every read of a holder as a value, and those that are a bind or a return.
    let (mut reads, mut placed) = (0usize, 0usize);
    let mut sources: Vec<u16> = Vec::new();
    let mut lent: Option<ConfinementWalk> = None;
    code.walk(&mut |n| {
        if holder(n).is_some() {
            reads += 1;
        }
        match n.unspan() {
            Value::Set(h, rhs) if keep.holders.contains(h) => match rhs.unspan() {
                Value::Var(g) if g != h && keep.holders.contains(g) => {
                    placed += 1;
                    sources.push(*g);
                }
                _ => {
                    known &= closure_build(n).is_some()
                        || Scopes::rhs_is_another_closure(rhs, *h, function, data);
                }
            },
            Value::Return(v) if holder(v).is_some() => placed += 1,
            // A callee that does nothing with the closure but call it is lent it.
            Value::Call(d, args) if args.iter().any(|a| holder(a).is_some()) => {
                let walk = lent.get_or_insert_with(|| confinement_walk(data, function));
                placed += args
                    .iter()
                    .enumerate()
                    .filter(|(i, a)| holder(a).is_some() && walk.only_called(data, *d, *i))
                    .count();
            }
            _ => {}
        }
    });
    if let Value::Block(b) = code.unspan()
        && b.operators.last().is_some_and(|l| holder(l).is_some())
    {
        placed += 1;
    }
    sources.sort_unstable();
    sources.dedup();
    known && reads == placed && sources.iter().all(|&g| {
            let bind = |m: &Value| {
                matches!(m.unspan(), Value::Set(_, v) if matches!(v.unspan(), Value::Var(x) if *x == g))
            };
            dead_after_each(code, &[g], &bind)
        })
}

/// The statement `f = fn() {…}` that builds a closure record: `f` and the build's block.
pub(super) fn closure_build(stmt: &Value) -> Option<(u16, &Block)> {
    match stmt.unspan() {
        Value::Set(h, rhs) => match rhs.unspan() {
            Value::Block(b) if b.name == "fn_ref_with_closure" => Some((*h, b)),
            _ => None,
        },
        _ => None,
    }
}

/// The record local that the closure `build` makes is minted in.
pub(super) fn record_built(build: &Block, data: &Data) -> Option<u16> {
    let database = data.def_nr("OpDatabase");
    build.operators.iter().find_map(|op| built_by(op, database))
}

/// The record local `op` mints a store for, where `op` is that statement of a build.
fn built_by(op: &Value, database: u32) -> Option<u16> {
    match op.unspan() {
        Value::Call(d, args) if *d == database => match args.first().map(Value::unspan) {
            Some(Value::Var(r)) => Some(*r),
            _ => None,
        },
        _ => None,
    }
}

/// @PLN239 P5 S5, `@FR-L-CapKeep` — does every closure record the frame builds leave its local for
/// the fn-ref the build is bound to, taking what it captured along?  The answer is the literal
/// backings that move with each record.
///
/// Taken only where each record has one build, a statement `f = fn() {…}` of a holder `f`, and
/// each capture is a scalar or text the record copies, or a local `x = […]` that nothing else
/// captures or reads after the build: the record then owns the literal's store, on the paths that
/// reach the build and on no other.  A struct built in its local (`d = D { … }`) moves the same
/// way.  Any other capture (a closure, a local still read) answers no: its store has a second
/// name, which needs the copy.  A closure that answers a generator moves with what its frame reads:
/// `called_closures` keeps it until the handle ends, and with that pass off the build answers no.
fn builds_all_move(
    keep: &ClosureKeep,
    data: &Data,
    function: &Function,
    code: &Value,
    borrowed_params: bool,
) -> Option<HashMap<u16, Vec<u16>>> {
    if keep.records.is_empty() {
        return Some(HashMap::default());
    }
    let answers_generator = |h: &u16| matches!(function.tp(*h).base(), Type::Function(_, ret, ..) if data.type_holds_generator(ret));
    if super::called_closures::off() && keep.holders.iter().any(answers_generator) {
        return None;
    }
    let database = data.def_nr("OpDatabase");
    // The builds that are statements of a list, where the hand-over can follow them.
    let mut builds: Vec<(u16, &Block)> = Vec::new();
    let mut minted = 0usize;
    code.walk(&mut |n| {
        minted += usize::from(built_by(n, database).is_some_and(|r| keep.records.contains(&r)));
        if let Value::Block(b) | Value::Loop(b) = n.unspan() {
            for (h, build) in b.operators.iter().filter_map(closure_build) {
                let mut made = build.operators.iter().filter_map(|o| built_by(o, database));
                if let (true, Some(r), None) = (keep.holders.contains(&h), made.next(), made.next())
                {
                    builds.push((r, build));
                }
            }
        }
    });
    let mut built: Vec<u16> = builds.iter().map(|(r, _)| *r).collect();
    built.sort_unstable();
    built.dedup();
    if minted != builds.len() || built.len() != builds.len() {
        return None;
    }
    let mut moved: HashMap<u16, Vec<u16>> = HashMap::default();
    let mut captured: HashSet<u16> = HashSet::default();
    for (r, build) in builds {
        for (x, backing) in build_moves(
            r,
            build,
            data,
            function,
            code,
            &|x| borrowed_params && function.is_argument(x),
            false,
        )? {
            if !captured.insert(x) {
                return None;
            }
            moved.entry(r).or_default().push(backing);
        }
    }
    Some(moved)
}

/// The literals the build of record `r` captures, each with its backing, where every capture is
/// one nothing reads after the build; `None` where one is not.  A capture `borrowed` holds for is
/// passed over: another owns its store.
fn build_moves(
    r: u16,
    build: &Block,
    data: &Data,
    function: &Function,
    code: &Value,
    borrowed: &dyn Fn(u16) -> bool,
    closures: bool,
) -> Option<Vec<(u16, u16)>> {
    let database = data.def_nr("OpDatabase");
    let set_dbref = data.def_nr("OpSetDbRef");
    let fn_ref_closure = data.def_nr("OpFnRefClosure");
    let builds_r = |n: &Value| {
        matches!(n.unspan(), Value::Block(b) if b.name == "fn_ref_with_closure"
            && b.operators.iter().any(|o| built_by(o, database) == Some(r)))
    };
    let mut moves = Vec::new();
    for op in &build.operators {
        let Value::Call(d, args) = op.unspan() else {
            continue;
        };
        if *d != set_dbref {
            continue;
        }
        let x = match args.get(2).map(Value::unspan) {
            Some(Value::Var(x)) => x,
            Some(Value::Call(d, of)) if closures && *d == fn_ref_closure => {
                let Some(Value::Var(x)) = of.first().map(Value::unspan) else {
                    return None;
                };
                if borrowed(*x) || moves.contains(&(*x, *x)) {
                    continue;
                }
                let mut names = vec![*x];
                names.extend((0..function.count()).filter(|&v| {
                    v != *x
                        && matches!(function.tp(v).base(), Type::Function(..))
                        && function.tp(v).depend().contains(x)
                }));
                if !dead_after_each(code, &names, &builds_r) {
                    return None;
                }
                // The record owns a local's closure from the build on.  A moved parameter's it
                // owns by its slot (`variants::adopt_captured`), and that name lets go.
                if taken_twice(build, *x) {
                    moves.push((*x, *x));
                }
                continue;
            }
            _ => return None,
        };
        // A parameter's store is the caller's: the record borrows it, and moves without it.
        if borrowed(*x) {
            continue;
        }
        let backing = own_literal_backing(*x, data, function, code)?;
        if !dead_after_each(code, &with_its_views(*x, backing, function), &builds_r) {
            return None;
        }
        moves.push((*x, backing));
    }
    Some(moves)
}

/// Does `build` write the closure `x` holds to its capture and to its owner slot both
/// (`variants::adopt_captured`)?
fn taken_twice(build: &Block, x: u16) -> bool {
    let writes = |o: &&Value| {
        matches!(o.unspan(), Value::Call(_, args) if args.len() == 3
            && matches!(args[2].unspan(), Value::Call(_, of)
                if matches!(of.first().map(Value::unspan), Some(Value::Var(v)) if *v == x)))
    };
    build.operators.iter().filter(writes).count() > 1
}

/// What a generator's frame takes with a closure ([`given_by`]).
pub(super) enum Given {
    /// A call's answer or null: the closure alone, which nobody else holds.
    Alone,
    /// The record local of a lambda built there, and the backings of what it captures.
    Record(u16, Vec<u16>),
}

/// `@FR-G-Call` — can a generator's frame take the closure `value` gives a fn-ref?  Yes for a
/// call's answer and null, which nobody else holds, and for a lambda built there whose record can
/// leave its local: the record has one build, and nothing reads a capture after it.  `None` for any other value: a field,
/// an element or another name keeps the closure.
pub(super) fn given_by(
    value: &Value,
    data: &Data,
    function: &Function,
    code: &Value,
) -> Option<Given> {
    given_beside(
        value,
        data,
        function,
        code,
        &|x| function.is_argument(x),
        false,
    )
}

/// [`given_by`], for a record that leaves the captures `borrowed` holds for where they are.
/// `closures`: a closure it captured from a name nothing reads after goes with it.
pub(super) fn given_beside(
    value: &Value,
    data: &Data,
    function: &Function,
    code: &Value,
    borrowed: &dyn Fn(u16) -> bool,
    closures: bool,
) -> Option<Given> {
    let Value::Block(build) = value.unspan() else {
        // No fn-ref the callee could be handed is the one asked about, so none is named.
        return Scopes::rhs_is_another_closure(value, u16::MAX, function, data)
            .then_some(Given::Alone);
    };
    if build.name != "fn_ref_with_closure" {
        return None;
    }
    let database = data.def_nr("OpDatabase");
    let r = build.operators.iter().find_map(|o| built_by(o, database))?;
    let mut minted = 0usize;
    code.walk(&mut |n| minted += usize::from(built_by(n, database) == Some(r)));
    let moves = build_moves(r, build, data, function, code, borrowed, closures)?;
    let twice = |i: usize| moves[..i].iter().any(|(x, _)| *x == moves[i].0);
    if minted != 1 || (0..moves.len()).any(twice) {
        return None;
    }
    Some(Given::Record(
        r,
        moves.into_iter().map(|(_, b)| b).collect(),
    ))
}

/// [`given_by`] for every value fn local `v` takes: the records built for it.
pub(super) fn builds_given(
    v: u16,
    data: &Data,
    function: &Function,
    code: &Value,
    closures: bool,
) -> Option<HashMap<u16, Vec<u16>>> {
    let mut values: Vec<&Value> = Vec::new();
    code.walk(&mut |n| {
        if let Value::Set(h, rhs) = n.unspan()
            && *h == v
        {
            values.push(rhs);
        }
    });
    let mut out = HashMap::default();
    for value in values {
        let borrowed = |x: u16| function.is_argument(x);
        if let Given::Record(r, backings) =
            given_beside(value, data, function, code, &borrowed, closures)?
        {
            out.insert(r, backings);
        }
    }
    Some(out)
}

/// `x`, then every local that views the store `x` and its `backing` name (`y = x[0]`), directly or
/// through another view.
fn with_its_views(x: u16, backing: u16, function: &Function) -> Vec<u16> {
    let mut names = vec![x];
    let mut at = 0;
    while at < names.len() {
        let of = names[at];
        for v in 0..function.count() {
            let deps = function.tp(v).depend();
            if v != backing
                && !names.contains(&v)
                && (deps.contains(&of) || (at == 0 && deps.contains(&backing)))
            {
                names.push(v);
            }
        }
        at += 1;
    }
    names
}

/// The local that holds the store of `x`: the backing `__vdb_N` where every value `x` takes is a
/// literal of its own in that backing and no other local views it, or `x` itself where it is a
/// struct built in place (`d = D { … }`) and takes no other value.
fn own_literal_backing(x: u16, data: &Data, function: &Function, code: &Value) -> Option<u16> {
    if matches!(function.tp(x).base(), Type::Reference(..)) {
        return struct_built_in_place(x, data, function, code).then_some(x);
    }
    let mut backing: HashSet<Option<u16>> = HashSet::default();
    let mut viewed: Vec<(u16, u16)> = Vec::new();
    code.walk(&mut |n| {
        if let Value::Set(y, rhs) = n.unspan() {
            let b = literal_backing_of(rhs, function, data);
            if *y == x {
                backing.insert(b);
            } else if let Some(b) = b {
                viewed.push((*y, b));
            }
        }
    });
    let mut all = backing.into_iter();
    let (Some(Some(b)), None) = (all.next(), all.next()) else {
        return None;
    };
    viewed.iter().all(|(_, other)| *other != b).then_some(b)
}

/// Is `x` a struct local whose one value is built in its own store: minted once, bound to nothing
/// but null, and viewed by no other local?
fn struct_built_in_place(x: u16, data: &Data, function: &Function, code: &Value) -> bool {
    let database = data.def_nr("OpDatabase");
    let (mut minted, mut other) = (0usize, function.is_argument(x));
    code.walk(&mut |n| {
        minted += usize::from(built_by(n, database) == Some(x));
        if let Value::Set(y, rhs) = n.unspan() {
            other |= *y == x && !matches!(rhs.unspan(), Value::Null);
        }
    });
    minted == 1 && !other
}

/// Is a local read by nothing after any statement `takes` names, the ones that move what it holds
/// (`f = g`, or the build that captures it)?  `names` is the local, then every view of its store.
/// Yes where one statement list holds every mention of them and sets the local before it reads
/// it, so no pass and no jump brings an old value back, and on no path from the move is one
/// mentioned before a statement binds the local anew: what is read from there on is the new value
/// ([`Moved`]).  A move in a loop inside that list may be reached again from the pass before.  A
/// move inside an expression is one where no other part of the expression mentions them,
/// whichever is evaluated first.
pub(super) fn dead_after_each(code: &Value, names: &[u16], takes: &dyn Fn(&Value) -> bool) -> bool {
    fn mentions(n: &Value, names: &[u16]) -> bool {
        let found = var_mentions_in(n);
        names.iter().any(|g| found.contains_key(g))
    }
    /// The innermost statement list that holds every mention.
    fn home<'v>(n: &'v Value, names: &[u16]) -> Option<&'v [Value]> {
        let inner = |parts: &[&'_ Value]| parts.iter().filter(|p| mentions(p, names)).count() == 1;
        match n.unspan() {
            Value::Block(b) | Value::Loop(b) => list_home(&b.operators, names),
            Value::Insert(ops) => list_home(ops, names),
            Value::If(c, t, other) if inner(&[c, t, other]) => [c, t, other]
                .into_iter()
                .find(|p| mentions(p, names))
                .and_then(|p| home(p, names)),
            Value::If(..) => None,
            Value::Set(x, _) | Value::CallRef(x, _) if names.contains(x) => None,
            other => {
                let mut with = Vec::new();
                other.for_each_child(&mut |c| {
                    if mentions(c, names) {
                        with.push(c);
                    }
                });
                match with.as_slice() {
                    [one] => home(one, names),
                    _ => None,
                }
            }
        }
    }
    fn list_home<'v>(ops: &'v [Value], names: &[u16]) -> Option<&'v [Value]> {
        let mut at = ops.iter().filter(|op| mentions(op, names));
        match (at.next(), at.next()) {
            (Some(one), None) => home(one, names),
            _ => Some(ops),
        }
    }
    /// Is the first mention of the local in `ops` a `Set` that gives it a value of its own?
    fn sets_first(ops: &[Value], names: &[u16]) -> bool {
        match ops.iter().find(|op| mentions(op, names)).map(Value::unspan) {
            Some(Value::Set(x, v)) => names.first() == Some(x) && !mentions(v, names),
            Some(Value::Insert(inner)) => sets_first(inner, names),
            _ => false,
        }
    }
    let mut flow = Moved {
        names,
        takes,
        jumped: false,
    };
    home(code, names).is_some_and(|ops| sets_first(ops, names) && flow.list(ops, false).is_some())
}

/// The walk of [`dead_after_each`]: whether the local's value has moved on, statement by
/// statement.  Each step answers whether it has after it, and `None` where a moved value is read.
struct Moved<'a> {
    names: &'a [u16],
    takes: &'a dyn Fn(&Value) -> bool,
    /// Whether a `break` or `continue` was met with the value moved on.
    jumped: bool,
}

impl Moved<'_> {
    fn mentions(&self, n: &Value) -> bool {
        let found = var_mentions_in(n);
        self.names.iter().any(|g| found.contains_key(g))
    }

    fn list(&mut self, ops: &[Value], moved: bool) -> Option<bool> {
        ops.iter().try_fold(moved, |m, op| self.step(op, m))
    }

    fn step(&mut self, n: &Value, moved: bool) -> Option<bool> {
        if (self.takes)(n) {
            return (!moved).then_some(true);
        }
        match n.unspan() {
            Value::Block(b) => self.list(&b.operators, moved),
            Value::Insert(ops) => self.list(ops, moved),
            Value::If(c, t, other) => {
                if c.any_node(&mut |m| (self.takes)(m)) {
                    return None;
                }
                let moved = self.step(c, moved)?;
                let one = self.step(t, moved)?;
                Some(self.step(other, moved)? | one)
            }
            // The second walk starts from what a pass, or a jump out of one, leaves behind.
            Value::Loop(b) => {
                let once = self.list(&b.operators, moved)? | moved | self.jumped;
                Some(self.list(&b.operators, once)? | once | self.jumped)
            }
            Value::Break(_) | Value::Continue(_) => {
                self.jumped |= moved;
                Some(moved)
            }
            // The local is bound anew.  One with views is not: a view may still name the old value.
            Value::Set(x, v) if self.names == [*x] => (!self.mentions(v)
                && !v.any_node(&mut |m| (self.takes)(m)))
            .then_some(false)
            .or_else(|| self.step_plain(n, moved)),
            _ => self.step_plain(n, moved),
        }
    }

    /// A node with no statement list of its own: read whole while the value has moved on, and a
    /// move inside it is one where a single part mentions the local.
    fn step_plain(&mut self, n: &Value, moved: bool) -> Option<bool> {
        let takes = n.any_node(&mut |m| (self.takes)(m));
        if !takes {
            return (!moved || !self.mentions(n)).then_some(moved);
        }
        if matches!(n.unspan(), Value::Set(x, _) | Value::CallRef(x, _) if self.names.contains(x)) {
            return None;
        }
        let mut parts = Vec::new();
        n.unspan().for_each_child(&mut |c| {
            if self.mentions(c) || c.any_node(&mut |m| (self.takes)(m)) {
                parts.push(c);
            }
        });
        match parts.as_slice() {
            [one] => self.step(one, moved),
            _ => None,
        }
    }
}

/// loft#1610, `@FR-L-CapOwn` — the closure record types whose every value is confined to one
/// pass of a loop.
///
/// `(L-CapOwn)` frees a captured store once, "by whichever of the two outlives the other".  A
/// record built in a loop body is rebuilt every pass, and while it ADOPTED its captures each
/// pass's record released what it adopted: a loop-body capture through a backing the next pass
/// had already refilled (the next pass's element, released early and then twice more), a
/// function-scope capture once per pass.  Where the fn-ref local that holds the record is itself
/// a loop-body local used only as a callee, the record dies with the pass, so it cannot outlive
/// anything it captured, and the frame's own release is the one that stands.
///
/// Confined: a `Set(f, …)` inside a loop whose value builds a closure (`FnRef` over a
/// `___clos_N`), where every `Set` of `f` lies in that loop and `f` is never read as a VALUE
/// anywhere; and a closure built as an ARGUMENT of a call inside a loop to a loft function
/// that only calls it, which no local holds (`LOFT_NO_ARGUMENT_CLOSURE_CONFINED=1` leaves
/// that one out); and a closure that captures a view lent to it by a vector that outlives its
/// block (`capture_binds::lending_records`, loft#2994).  A call through it is `CallRef(f, …)`, whose callee is an index and not a `Var`.
/// The operands of a release (`OpFreeRef`, `OpConvBoolFromRef`, `OpRefIsNull`, …) are not
/// escapes: this is asked of the body before the scope pass and after it, and the two readings
/// must agree.
pub(crate) fn pass_confined_records(
    data: &Data,
    function: &Function,
    code: &Value,
) -> HashSet<u32> {
    // Only a fn-ref local can be confined, and most functions hold none: answered before any of
    // the walk's sets is built, since this runs twice per function on every compile.
    if !(0..function.count()).any(|v| {
        matches!(function.tp(v).base(), Type::Function(..))
            || function.label(v).starts_with("___clos_")
    }) {
        return HashSet::default();
    }
    let mut walk = confinement_walk(data, function);
    walk.walk(code, usize::MAX);
    let mut out = walk.settle(data, function);
    out.extend(super::capture_binds::lending_records(data, function, code));
    out
}

/// `@PLN239` P1c — what releasing one closure build has to decide (`RUNTIME_LIFETIME.md` M2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClosureClass {
    /// Every holder is a local of the scope the build is in, set only there, never read as a
    /// value; or the build is an argument of a call that only calls it.  The record and its
    /// captures end with that scope.
    Confined,
    /// The record leaves on every path to one place the compiler names: the function's
    /// `return`.
    OneHolder,
    /// Anything else: which holder lets go last is decided per run until P5.
    PerRun,
}

/// One class per closure build in `code`, keyed by its record local `___clos_N` (@PLN239 P1c
/// S1).  Read off the same walk as [`pass_confined_records`], at function scope as well as in
/// a loop; a build in a position the walk does not recognise — a field of a literal, a value
/// handed on — is `PerRun`, the reading that changes nothing.
#[must_use]
#[expect(
    clippy::too_many_lines,
    reason = "one walk whose arms share its state; a split would pass that state through every part"
)]
pub fn closure_classes(data: &Data, function: &Function, code: &Value) -> Vec<(u16, ClosureClass)> {
    if !(0..function.count()).any(|v| function.label(v).starts_with("___clos_")) {
        return Vec::new();
    }
    let mut walk = confinement_walk(data, function);
    walk.walk(code, usize::MAX);
    // The body's tail value leaves the function as its `return` does: before the scope pass a
    // closure the body ends in is that tail, after it an explicit `return` — one reading.
    if let Value::Block(b) = code.unspan()
        && let Some(tail) = b.operators.last()
    {
        if let Some(rec) = ConfinementWalk::built_record(tail) {
            walk.leaving.insert(rec);
        }
        if let Some(x) = ConfinementWalk::tail_var(tail) {
            *walk.returned.entry(x).or_default() += 1;
        }
    }
    // In a loop the class IS today's per-pass verdict, flows and captures settled; at function
    // scope the same reading, with the escapes `settle` found (`read_as_value` grows there).
    let pass = walk.settle(data, function);
    let type_confined =
        |rec: u16| matches!(function.tp(rec).base(), Type::Reference(r, _) if pass.contains(r));
    // A holder set once and read ONLY by returning it — `__ret = fn…; return __ret`, the
    // scope pass's spelling of `return fn…` — hands the record to the caller alone.
    let written_once = |f: u16| walk.writes.get(&f).copied().unwrap_or(0) == 1;
    let returned_only = |f: u16| {
        written_once(f)
            && walk.reads.get(&f).copied().unwrap_or(0) > 0
            && walk.reads.get(&f) == walk.returned.get(&f)
            && walk.sets.get(&f).is_some_and(|ids| ids.len() == 1)
            && !function.is_argument(f)
    };
    let mut out: Vec<(u16, ClosureClass)> = Vec::new();
    let put = |rec: u16, class: ClosureClass, out: &mut Vec<(u16, ClosureClass)>| {
        match out.iter_mut().find(|(r, _)| *r == rec) {
            // Two builds into one record local: the weaker reading stands.
            Some((_, c)) => {
                if *c != class {
                    *c = ClosureClass::PerRun;
                }
            }
            None => out.push((rec, class)),
        }
    };
    for &(f, rec, scope) in &walk.all_builds {
        let class = if walk.leaving.contains(&rec) || returned_only(f) {
            ClosureClass::OneHolder
        } else if function.is_argument(f) {
            // A `&fn` parameter: the build lands in the CALLER's variable.
            ClosureClass::PerRun
        } else if scope != usize::MAX {
            if type_confined(rec) {
                ClosureClass::Confined
            } else {
                ClosureClass::PerRun
            }
        } else if written_once(f)
            && walk
                .sets
                .get(&f)
                .is_some_and(|ids| ids.len() == 1 && ids.contains(&scope))
            && !walk.read_as_value.contains(&f)
            // A flow `g = callee(…, f, …)` hides the read of `f` only where the scope pass
            // lifted the call into a temp: read either side as an escape, so both agree.
            && !walk.flows.iter().any(|&(g, _, _, _)| g == f)
            && walk.held_in.iter().all(|&(g, r)| {
                g != f || {
                    matches!(function.tp(r).base(), Type::Reference(t, _) if pass.contains(t))
                }
            })
        {
            ClosureClass::Confined
        } else {
            ClosureClass::PerRun
        };
        put(rec, class, &mut out);
    }
    for &(rec, callee, arg, scope) in &walk.all_argument_builds {
        let class = if walk.leaving.contains(&rec) {
            ClosureClass::OneHolder
        } else if scope != usize::MAX {
            if type_confined(rec) {
                ClosureClass::Confined
            } else {
                ClosureClass::PerRun
            }
        } else if walk.only_called(data, callee, arg) {
            ClosureClass::Confined
        } else {
            ClosureClass::PerRun
        };
        put(rec, class, &mut out);
    }
    // A record built some other way — into a field's child record (`___clos_N =
    // OpChildRec(…)`), with no `FnRef` naming it — is a build the walk does not read.
    let mut rest: Vec<u16> = walk
        .every_build
        .iter()
        .copied()
        .chain(
            walk.sets
                .keys()
                .copied()
                .filter(|&v| function.label(v).starts_with("___clos_")),
        )
        .filter(|r| !out.iter().any(|(o, _)| o == r))
        .collect();
    rest.sort_unstable();
    rest.dedup();
    for rec in rest {
        // A build in a flow (`g = callee(fn…)` in a loop) is settled by the per-pass verdict.
        let class = if walk.leaving.contains(&rec) {
            ClosureClass::OneHolder
        } else if type_confined(rec) {
            ClosureClass::Confined
        } else {
            ClosureClass::PerRun
        };
        out.push((rec, class));
    }
    out.sort_unstable_by_key(|(r, _)| *r);
    out
}

/// Which callees do nothing with a closure they are lent but call it.
pub(super) struct Lent(ConfinementWalk);

impl Lent {
    pub(super) fn new(data: &Data, function: &Function) -> Self {
        Lent(confinement_walk(data, function))
    }

    pub(super) fn only_called(&self, data: &Data, callee: u32, arg: usize) -> bool {
        self.0.only_called(data, callee, arg)
    }
}

/// The records of the closures written in the frame, each with the literals that move along, where
/// every one of them moves to the name in `owners` it is given to; `None` where one does not.
pub(super) fn records_move(
    data: &Data,
    function: &Function,
    code: &Value,
    owners: &HashSet<u16>,
) -> Option<(Vec<u16>, HashMap<u16, Vec<u16>>)> {
    let keep = ClosureKeep {
        records: (0..function.count())
            .filter(|&v| super::capture_builds::is_record_local(function, v))
            .collect(),
        holders: owners.iter().copied().collect(),
        owning: owners.clone(),
        ..ClosureKeep::default()
    };
    if !pass_confined_records(data, function, code).is_empty() {
        return None;
    }
    let backings = builds_all_move(&keep, data, function, code, false)?;
    Some((keep.records, backings))
}

/// Is `rhs` a closure that nothing else names, where it is given to `v`?
pub(super) fn fresh_closure(rhs: &Value, v: u16, function: &Function, data: &Data) -> bool {
    Scopes::rhs_is_another_closure(rhs, v, function, data)
}

/// The walk [`pass_confined_records`] and [`closure_classes`] read their facts from, set up
/// for `function`.
fn confinement_walk(data: &Data, function: &Function) -> ConfinementWalk {
    let ops = |names: &[&str]| -> HashSet<u32> {
        names
            .iter()
            .map(|n| data.def_nr(n))
            .filter(|&d| d != u32::MAX)
            .collect()
    };
    ConfinementWalk {
        release_ops: ops(&[
            "OpFreeRef",
            "OpFreeRefIfDistinct",
            "OpConvBoolFromRef",
            "OpRefIsNull",
            // The `@FR-L-CapKeep` store-identity tests and a fn-ref's own release:
            // they compare or release what a local names and hand it nowhere.
            "OpDistinctStore",
            "OpFnRefDetachShared",
            "OpDropFnRef",
        ]),
        fn_closure: ops(&["OpFnRefClosure"]),
        // The `(L-CapKeep)` holders the scope pass itself binds (`__fkeep_N = f`,
        // `__fklink_N`) only compare stores: their bind is no escape, or the reading after the
        // scope pass would disagree with the one before it.
        // `__fdisp_N` too: the displaced fn-ref snapshot a rebind binds (`__fdisp_1 = h`) is
        // only compared and released.  Read as an escape AFTER the scope pass and not before it,
        // the frame kept `t`'s release while the record took it as adopted (loft#2155).
        keep_temps: (0..function.count())
            .filter(|&v| {
                let n = function.label(v);
                n.starts_with("__fkeep_")
                    || n.starts_with("__fklink_")
                    || (n.starts_with("__fdisp_") && crate::keys::fdisp_keep_temp())
            })
            .collect(),
        next_id: 0,
        reads: HashMap::default(),
        returned: HashMap::default(),
        writes: HashMap::default(),
        all_builds: Vec::new(),
        all_argument_builds: Vec::new(),
        every_build: HashSet::default(),
        builds: Vec::new(),
        sets: HashMap::default(),
        read_as_value: HashSet::default(),
        held_in: Vec::new(),
        set_ref: data.def_nr("OpSetDbRef"),
        taken: Vec::new(),
        argument_builds: Vec::new(),
        leaving: HashSet::default(),
        flows: Vec::new(),
        argument_flows: Vec::new(),
        fn_refs: (0..function.count())
            .filter(|&v| {
                !function.is_argument(v) && matches!(function.tp(v).base(), Type::Function(..))
            })
            .collect(),
        loft_fns: if crate::env_once!(
            std::env::var_os("LOFT_NO_ARGUMENT_CLOSURE_CONFINED").is_some()
        ) {
            HashSet::default()
        } else {
            // A function placed from a header answers from its header's facts
            // (`Data::closure_params_elsewhere`) where a parsed one answers from its body.
            (0..data.definitions())
                .filter(|&d| data.def(d).is_loft_defined() || data.bodied_elsewhere.contains(&d))
                .collect()
        },
    }
}

/// The local whose value field `a` of closure record type `record` captures, `u16::MAX` for none.
/// Two blocks may each declare the name (loft#3140): `taken` says which of them the build stored.
fn captured_local(
    data: &Data,
    function: &Function,
    taken: &[(u16, u16)],
    record: u32,
    a: usize,
) -> u16 {
    let name = super::capture_builds::capture_name(data, function, record, a);
    taken
        .iter()
        .find(|&&(r, c)| {
            matches!(function.tp(r).base(), Type::Reference(t, _) if *t == record)
                && super::capture_builds::goes_by(function, c, &name)
        })
        .map_or_else(|| function.var_by_own_name(&name), |&(_, c)| c)
}

/// A closure built as an ARGUMENT of a call to a loft function inside a loop: no local holds it,
/// so it is released with the statement.
struct ArgumentBuild {
    record: u16,
    callee: u32,
    arg: usize,
    loop_id: usize,
    /// The locals the call's arguments bind.
    args_set: HashSet<u16>,
}

/// loft#3079 — the closure record types built only as an argument of a call that is the last thing
/// to use them ([`ends_with_call`]): no later statement finds one alive.
pub(super) fn records_ended_by_call(
    data: &Data,
    function: &Function,
    code: &Value,
) -> HashSet<u32> {
    // Asked of every function on every compile, and most build no closure: answered before any of
    // the walk's sets is built.
    if !(0..function.count()).any(|v| function.label(v).starts_with("___clos_")) {
        return HashSet::default();
    }
    let mut walk = confinement_walk(data, function);
    walk.walk(code, usize::MAX);
    walk.argument_builds
        .iter()
        .filter_map(|build| {
            walk.called_argument(data, function, build)
                .filter(|&record| ends_with_call(data, function, &walk.taken, build, record))
        })
        .collect()
}

/// `(record, local)` for each enum with fields that a closure record of [`records_ended_by_call`]
/// captures: the record is gone with the call and has no owner slot for such a local, so the frame
/// keeps the store.  `LOFT_NO_ENUM_LENT_TO_CALL=1` lets the build take it from the local's witness.
pub(super) fn captures_lent_to_a_call(
    data: &Data,
    function: &Function,
    code: &Value,
) -> Vec<(u32, u16)> {
    if crate::env_once!(crate::keys::env_set("LOFT_NO_ENUM_LENT_TO_CALL")) {
        return Vec::new();
    }
    let ended = records_ended_by_call(data, function, code);
    if ended.is_empty() {
        return Vec::new();
    }
    let mut walk = confinement_walk(data, function);
    walk.walk(code, usize::MAX);
    // A local first given a literal has the variant itself as its type.
    let of_an_enum = |c: u16| match function.tp(c).base() {
        Type::Enum(_, has_fields, _) => *has_fields,
        Type::Reference(d, _) => data.def(*d).def_type == DefType::EnumValue,
        _ => false,
    };
    let mut out = Vec::new();
    for &(r, c) in &walk.taken {
        if let Type::Reference(record, _) = function.tp(r).base()
            && ended.contains(record)
            && of_an_enum(c)
            && !out.contains(&(*record, c))
        {
            out.push((*record, c));
        }
    }
    out
}

/// loft#3079, `@FR-L-CapOwn` — is a [`called_argument`](ConfinementWalk::called_argument) dead before
/// any capture of it takes another store?  Yes where the callee is done with it when it answers (a
/// generator calls it at each step) and no argument of the call binds a capture: the frame then
/// owns every store such a local holds, whatever the loop assigns after the call.  Not for a
/// captured function value: the frame has no release of its own where that is bound again.
/// `LOFT_NO_CALL_ENDS_ARGUMENT=1` answers no.
fn ends_with_call(
    data: &Data,
    function: &Function,
    taken: &[(u16, u16)],
    build: &ArgumentBuild,
    record: u32,
) -> bool {
    crate::keys::call_ends_argument()
        && !matches!(data.def(build.callee).returned.base(), Type::Iterator(..))
        && !(0..data.attributes(record)).any(|a| {
            let c = captured_local(data, function, taken, record, a);
            build.args_set.contains(&c)
                || (c != u16::MAX && matches!(function.tp(c).base(), Type::Function(..)))
        })
}

/// The one walk [`pass_confined_records`] reads its facts from.
struct ConfinementWalk {
    release_ops: HashSet<u32>,
    fn_closure: HashSet<u32>,
    keep_temps: HashSet<u16>,
    next_id: usize,
    /// (fn-ref local, record local, loop id) for every closure build inside a loop.
    builds: Vec<(u16, u16, usize)>,
    /// Per local: the loop ids of every `Set` of it (usize::MAX outside any loop).
    sets: HashMap<u16, HashSet<usize>>,
    /// Locals read as a VALUE somewhere that is not a release operand.
    read_as_value: HashSet<u16>,
    /// `(fn-ref, record local)`: a build that captured the fn-ref's closure.
    held_in: Vec<(u16, u16)>,
    set_ref: u32,
    /// `(record local, local)`: a build's store of a captured local, or of a fn-ref's closure.
    taken: Vec<(u16, u16)>,
    argument_builds: Vec<ArgumentBuild>,
    /// Record locals a closure build leaves the function through (`return`, `yield`).
    leaving: HashSet<u16>,
    /// `(fn-ref local, holder, callee, argument index)`: `g = callee(…, f, …)` inside a loop
    /// (loft#2514) — `f`'s record reaches `g` if the callee hands it back, so `f` is confined
    /// only where the callee calls or returns it and `g` is confined itself.
    flows: Vec<(u16, u16, u32, usize)>,
    /// `(record local, holder, callee, argument index, loop id)`: `g = callee(…, fn… , …)`, a
    /// record built in the argument and handed back to `g` the same way.
    argument_flows: Vec<(u16, u16, u32, usize, usize)>,
    /// The functions with a loft body: only a call to one of these is such an argument site.
    loft_fns: HashSet<u32>,
    /// The frame's fn-typed locals: an argument that is one of these is a flow (`flows`).
    fn_refs: HashSet<u16>,
    /// `builds`, at function scope too (`usize::MAX`): what [`closure_classes`] reads.
    all_builds: Vec<(u16, u16, usize)>,
    /// `(record local, callee, argument index, loop id)`: `argument_builds`, at function scope too.
    all_argument_builds: Vec<(u16, u32, usize, usize)>,
    /// Every record local a closure build names, wherever it stands.
    every_build: HashSet<u16>,
    /// Per local, its value reads, and how many of them are `return x` itself: a holder read
    /// only by returning it hands its record to the caller and nobody else.
    reads: HashMap<u16, usize>,
    returned: HashMap<u16, usize>,
    /// Per local, its non-null writes: a holder written twice is rebound, and which name lets
    /// go of its record is then decided per run (`RUNTIME_LIFETIME.md` M2).
    writes: HashMap<u16, usize>,
}

impl ConfinementWalk {
    /// The confined record types once every escape is known: a fn-ref held in a record that is
    /// not confined escapes with it; repeat until nothing more escapes (each round only grows
    /// `read_as_value`).
    fn settle(&mut self, data: &Data, function: &Function) -> HashSet<u32> {
        loop {
            let out = self.confined(data, function);
            let mut grew = false;
            for &(f, r) in &self.held_in {
                let holder_confined =
                    matches!(function.tp(r).base(), Type::Reference(rec, _) if out.contains(rec));
                if !holder_confined && self.read_as_value.insert(f) {
                    grew = true;
                }
            }
            if !grew {
                return out;
            }
        }
    }

    /// The local a value delivers as its tail — `x`, or the last of a block or an `Insert`.
    fn tail_var(v: &Value) -> Option<u16> {
        match v.unspan() {
            Value::Var(x) => Some(*x),
            Value::Block(bl) => bl.operators.last().and_then(Self::tail_var),
            Value::Insert(ops) => ops.last().and_then(Self::tail_var),
            _ => None,
        }
    }

    fn built_record(v: &Value) -> Option<u16> {
        match v.unspan() {
            Value::FnRef(_, rec, _) if *rec != u16::MAX => Some(*rec),
            Value::Block(bl) => bl.operators.last().and_then(Self::built_record),
            Value::Insert(ops) => ops.last().and_then(Self::built_record),
            _ => None,
        }
    }

    /// A build's store into a record, noted in `taken`.  `@FR-L-CapHeap` — one that captures
    /// fn-ref `f` (`OpSetDbRef(r, _, OpFnRefClosure(f))`) hands `f`'s record to record `r`: an
    /// escape only where `r`'s own record escapes, settled once every build is known.  Answers
    /// whether `node` is such a one, which reads `f` in no other way.
    fn takes_capture(&mut self, node: &Value) -> bool {
        let Value::Call(d, args) = node.unspan() else {
            return false;
        };
        let Some(Value::Var(r)) = args.first().map(Value::unspan) else {
            return false;
        };
        match args.get(2).map(Value::unspan) {
            Some(Value::Call(c, inner)) if self.fn_closure.contains(c) => {
                let Some(Value::Var(f)) = inner.first().map(Value::unspan) else {
                    return false;
                };
                self.held_in.push((*f, *r));
                self.taken.push((*r, *f));
                true
            }
            Some(Value::Var(c)) if *d == self.set_ref => {
                self.taken.push((*r, *c));
                false
            }
            _ => false,
        }
    }

    fn walk(&mut self, node: &Value, loop_id: usize) {
        if self.takes_capture(node) {
            return;
        }
        let mut loop_id = loop_id;
        match node.unspan() {
            Value::Set(v, rhs)
                if self.keep_temps.contains(v) && matches!(rhs.unspan(), Value::Var(_)) =>
            {
                return;
            }
            Value::Loop(_) => {
                loop_id = self.next_id;
                self.next_id += 1;
            }
            // A null write stores no record — the scope pass writes them at a head and after a
            // loop, and the reading after it must agree with the one before.
            Value::Set(_, rhs) if matches!(rhs.unspan(), Value::Null) => return,
            // `g = callee(…, f, …)` or `g = callee(…, fn…, …)` in a loop (loft#2514): the
            // argument is a flow into `g`, judged in `confined`, not a value read of `f`.
            // A `g` that holds no function takes none (`a = ask(fn…)`): an argument build.
            Value::Set(g, rhs)
                if loop_id != usize::MAX
                    && (self.fn_refs.contains(g) || !crate::keys::call_ends_argument())
                    // `LOFT_NO_RETURNED_CLOSURE_CONFINED=1` reads the argument as a value read.
                    && !crate::env_once!(
                        std::env::var_os("LOFT_NO_RETURNED_CLOSURE_CONFINED").is_some()
                    )
                    && matches!(rhs.unspan(), Value::Call(d, _) if self.loft_fns.contains(d)) =>
            {
                self.sets.entry(*g).or_default().insert(loop_id);
                *self.writes.entry(*g).or_default() += 1;
                let Value::Call(d, args) = rhs.unspan() else {
                    return;
                };
                for (i, a) in args.iter().enumerate() {
                    if let Value::Var(f) = a.unspan()
                        && self.fn_refs.contains(f)
                    {
                        self.flows.push((*f, *g, *d, i));
                        continue;
                    }
                    if let Some(rec) = Self::built_record(a) {
                        self.argument_flows.push((rec, *g, *d, i, loop_id));
                    }
                    self.walk(a, loop_id);
                }
                return;
            }
            Value::Set(v, rhs) => {
                self.sets.entry(*v).or_default().insert(loop_id);
                *self.writes.entry(*v).or_default() += 1;
                if let Some(rec) = Self::built_record(rhs) {
                    self.all_builds.push((*v, rec, loop_id));
                    if loop_id != usize::MAX {
                        self.builds.push((*v, rec, loop_id));
                    }
                }
            }
            Value::Var(v) => {
                self.read_as_value.insert(*v);
                *self.reads.entry(*v).or_default() += 1;
            }
            Value::Call(d, _) if self.release_ops.contains(d) => return,
            // A lambda written as an argument (`each(xs, fn(x) { seen[x] += 1; })`).
            Value::Call(d, args) if self.loft_fns.contains(d) => {
                for (i, a) in args.iter().enumerate() {
                    if let Some(rec) = Self::built_record(a) {
                        self.all_argument_builds.push((rec, *d, i, loop_id));
                        if loop_id != usize::MAX {
                            self.argument_builds.push(ArgumentBuild {
                                record: rec,
                                callee: *d,
                                arg: i,
                                loop_id,
                                args_set: args.iter().flat_map(super::phase::assigned_in).collect(),
                            });
                        }
                    }
                }
            }
            Value::FnRef(_, rec, _) if *rec != u16::MAX => {
                self.every_build.insert(*rec);
            }
            Value::Return(v) | Value::Yield(v) => {
                if let Some(rec) = Self::built_record(v) {
                    self.leaving.insert(rec);
                }
                if matches!(node.unspan(), Value::Return(_))
                    && let Some(x) = Self::tail_var(v)
                {
                    *self.returned.entry(x).or_default() += 1;
                }
            }
            _ => {}
        }
        node.unspan().for_each_child(&mut |c| self.walk(c, loop_id));
    }

    /// Does `callee` only CALL its parameter `arg` — never read it as a value, so it can store
    /// it nowhere and hand it to nobody?  A call through it is `CallRef`, which names the
    /// parameter by number; any `Var` of it outside a release is a value read.
    fn only_called(&self, data: &Data, callee: u32, arg: usize) -> bool {
        let mut asked = HashSet::default();
        only_called_in(
            data,
            callee,
            arg,
            &self.release_ops,
            &self.loft_fns,
            &mut asked,
        )
    }

    /// The record type of a closure built as an argument, where no fn-ref local holds it, it
    /// leaves through no `return`, and the callee only calls it.
    fn called_argument(
        &self,
        data: &Data,
        function: &Function,
        build: &ArgumentBuild,
    ) -> Option<u32> {
        if self.leaving.contains(&build.record)
            || self.builds.iter().any(|&(_, r, _)| r == build.record)
            || !self.only_called(data, build.callee, build.arg)
        {
            return None;
        }
        match function.tp(build.record).base() {
            Type::Reference(record, _) if data.def(*record).label().starts_with("__closure_") => {
                Some(*record)
            }
            _ => None,
        }
    }

    /// The record types every build of which is confined, given what is read as a value.
    fn confined(&self, data: &Data, function: &Function) -> HashSet<u32> {
        let mut out = HashSet::default();
        // A holder confined to loop `loop_id`: set only there and never read as a value.
        let holder_confined = |g: u16, loop_id: usize| {
            self.sets
                .get(&g)
                .is_some_and(|ids| ids.len() == 1 && ids.contains(&loop_id))
                && !self.read_as_value.contains(&g)
        };
        // A flow `g = callee(…, f, …)` keeps `f` confined only where the callee hands its
        // parameter back or calls it, and `g` is confined to the loop `f` is built in.
        let mut flowed_out: HashSet<u16> = HashSet::default();
        for &(f, g, callee, arg) in &self.flows {
            let f_loop = self
                .builds
                .iter()
                .find(|&&(b, _, _)| b == f)
                .map(|&(_, _, l)| l);
            let kept = f_loop.is_some_and(|l| holder_confined(g, l))
                && returns_or_calls(data, callee, arg, &self.release_ops, &self.loft_fns);
            if !kept {
                flowed_out.insert(f);
            }
        }
        for &(f, rec, loop_id) in &self.builds {
            let only_this_loop = self
                .sets
                .get(&f)
                .is_some_and(|ids| ids.len() == 1 && ids.contains(&loop_id));
            if only_this_loop
                && !self.read_as_value.contains(&f)
                && !flowed_out.contains(&f)
                && let Type::Reference(record, _) = function.tp(rec).base()
                && data.def(*record).label().starts_with("__closure_")
            {
                out.insert(*record);
            }
        }
        // …and a record built as a call's argument in a loop, bound to no fn-ref local,
        // leaving through no `return`, to a callee that only calls it: it is released with
        // its statement, every pass, and nothing can hold it past that.
        for build in &self.argument_builds {
            if let Some(record) = self.called_argument(data, function, build)
                // A capture that loop assigns is another store every pass.  A record that ends
                // with its call is gone before the assignment; what any other holds is settled by
                // identity (`rebound_captures`), not by this verdict.
                && (ends_with_call(data, function, &self.taken, build, record)
                    || !self.capture_set_in(data, function, record, build.loop_id))
            {
                out.insert(record);
            }
        }
        // …and one built in the argument of `g = callee(…, fn…, …)`: the record reaches `g`
        // and nothing else, so it dies with `g` where `g` dies every pass (loft#2514).
        for &(rec, g, callee, arg, loop_id) in &self.argument_flows {
            if !self.leaving.contains(&rec)
                && holder_confined(g, loop_id)
                && returns_or_calls(data, callee, arg, &self.release_ops, &self.loft_fns)
                && let Type::Reference(record, _) = function.tp(rec).base()
                && data.def(*record).label().starts_with("__closure_")
                && !self.capture_set_in(data, function, *record, loop_id)
            {
                out.insert(*record);
            }
        }
        out
    }

    /// Does loop `loop_id` REBIND a capture of record type `record` — a capture that holds a
    /// store and lives across the loop's passes?
    ///
    /// Only such a capture is "another store every pass", whose holder the record cannot know
    /// statically.  Two kinds are not (loft#2524): a scalar, captured by value
    /// (`@FR-L-CapScalar`), holds no store — `capture_attr_is_cascade_relevant` is the one
    /// answer to "does this slot hold a store the cascade releases"; and a local the loop BODY
    /// binds is a new binding every pass, set nowhere outside the loop, which dies with the
    /// pass as the record does.  Read as rebound, either left the record unconfined: it
    /// adopted a function-scope store captured beside it, and each pass's release freed that
    /// store under the frame.  `LOFT_LOOP_LOCAL_CAPTURE_UNCONFINES=1` reads both as rebound.
    fn capture_set_in(
        &self,
        data: &Data,
        function: &Function,
        record: u32,
        loop_id: usize,
    ) -> bool {
        let old = crate::keys::loop_local_capture_unconfines();
        (0..data.attributes(record)).any(|a| {
            if !old && !super::capture_adoption::capture_attr_is_cascade_relevant(data, record, a) {
                return false;
            }
            let c = captured_local(data, function, &self.taken, record, a);
            c != u16::MAX
                && self.sets.get(&c).is_some_and(|ids| {
                    ids.contains(&loop_id) && (old || ids.iter().any(|&i| i != loop_id))
                })
        })
    }
}

/// Does `node` read parameter `p` as a value, other than handing it to a loft function that only
/// calls ITS parameter ([`only_called_in`])?
fn escapes_in(
    node: &Value,
    p: u16,
    data: &Data,
    release: &HashSet<u32>,
    loft_fns: &HashSet<u32>,
    asked: &mut HashSet<(u32, usize)>,
) -> bool {
    match node.unspan() {
        Value::Var(v) if *v == p => return true,
        Value::Call(d, _) if release.contains(d) => return false,
        Value::Call(d, args) if loft_fns.contains(d) => {
            return args.iter().enumerate().any(|(j, a)| {
                if matches!(a.unspan(), Value::Var(v) if *v == p) {
                    !only_called_in(data, *d, j, release, loft_fns, asked)
                } else {
                    escapes_in(a, p, data, release, loft_fns, asked)
                }
            });
        }
        _ => {}
    }
    let mut any = false;
    node.unspan().for_each_child(&mut |c| {
        any = any || escapes_in(c, p, data, release, loft_fns, asked);
    });
    any
}

/// Does `callee` hand its parameter `arg` back or only call it (loft#2514): every value read of it
/// is in TAIL position — the function's answer, a `return`, an arm of an answering `if` — and
/// every other use a call through it or one [`only_called_in`] accepts.  A record handed back
/// this way reaches the caller's holder and nothing else.
fn returns_or_calls(
    data: &Data,
    callee: u32,
    arg: usize,
    release: &HashSet<u32>,
    loft_fns: &HashSet<u32>,
) -> bool {
    let Ok(p) = u16::try_from(arg) else {
        return false;
    };
    if data.bodied_elsewhere.contains(&callee) {
        return placed_fact(data, callee, p, RETURNS_OR_CALLS);
    }
    let def = data.def(callee);
    if !def.variables.is_argument(p) || !matches!(def.returned.base(), Type::Function(..)) {
        return false;
    }
    // The code with every tail read of `p` taken out: what is left must not read it.
    fn strip(node: &Value, p: u16, tail: bool) -> Value {
        match node.unspan() {
            Value::Var(v) if *v == p && tail => Value::Null,
            Value::Return(inner) => Value::Return(Box::new(strip(inner, p, true))),
            Value::If(c, t, e) => Value::If(
                Box::new(strip(c, p, false)),
                Box::new(strip(t, p, tail)),
                Box::new(strip(e, p, tail)),
            ),
            Value::Block(bl) => {
                let mut bl = bl.clone();
                let n = bl.operators.len();
                for (k, op) in bl.operators.iter_mut().enumerate() {
                    *op = strip(op, p, tail && k + 1 == n);
                }
                Value::Block(bl)
            }
            other => {
                let mut copy = other.clone();
                copy.for_each_child_mut(&mut |c| *c = strip(c, p, false));
                copy
            }
        }
    }
    let stripped = strip(&def.code, p, true);
    let mut asked = HashSet::default();
    !escapes_in(&stripped, p, data, release, loft_fns, &mut asked)
}

/// [`ConfinementWalk::only_called`]: does `callee` only CALL its parameter `arg`?  A call
/// through it is `CallRef`, which names the parameter by number; any `Var` of it outside a
/// release is a value read — except as an argument handed on to a loft function that, in turn,
/// only calls ITS parameter (`walk(n, f)` recursing as `walk(a, f)`, loft#2487's callee one
/// step further): nothing on that chain can store it either.  A pair already being asked is
/// answered yes — a cycle that stores the value nowhere stores it nowhere — and every pair the
/// chain reaches must hold for the outermost one to (`@FR-L-CapOwn`).
fn only_called_in(
    data: &Data,
    callee: u32,
    arg: usize,
    release: &HashSet<u32>,
    loft_fns: &HashSet<u32>,
    asked: &mut HashSet<(u32, usize)>,
) -> bool {
    if !asked.insert((callee, arg)) {
        return true;
    }
    let Ok(p) = u16::try_from(arg) else {
        return false;
    };
    if data.bodied_elsewhere.contains(&callee) {
        return placed_fact(data, callee, p, ONLY_CALLED);
    }
    let def = data.def(callee);
    def.variables.is_argument(p) && !escapes_in(&def.code, p, data, release, loft_fns, asked)
}

/// What decides that a function value is only called: asked by `capture_binds` of a closure's
/// holder and of the call it is written into.
pub(super) struct OnlyCalled {
    release_ops: HashSet<u32>,
    loft_fns: HashSet<u32>,
}

impl OnlyCalled {
    pub(super) fn new(data: &Data, function: &Function) -> Self {
        let walk = confinement_walk(data, function);
        OnlyCalled {
            release_ops: walk.release_ops,
            loft_fns: walk.loft_fns,
        }
    }

    /// Does `n` name `held` only to call it, or to hand it to a function that only calls it?
    pub(super) fn local(&self, data: &Data, n: &Value, held: u16) -> bool {
        let mut asked = HashSet::default();
        !escapes_in(n, held, data, &self.release_ops, &self.loft_fns, &mut asked)
    }

    /// Does loft function `callee` only call its parameter `arg`?
    pub(super) fn argument(&self, data: &Data, callee: u32, arg: usize) -> bool {
        let (release, loft) = (&self.release_ops, &self.loft_fns);
        loft.contains(&callee)
            && only_called_in(data, callee, arg, release, loft, &mut HashSet::default())
    }
}

/// Bits of [`closure_param_facts`]: the body only calls the parameter ([`only_called_in`]).
const ONLY_CALLED: u8 = 1;
/// …the body hands it back or only calls it ([`returns_or_calls`]).
const RETURNS_OR_CALLS: u8 = 2;

/// `@FR-L-CapOwn` — does `callee` only call its closure parameter `arg`, and does that call answer
/// nothing that can carry a closure?  Then what `callee` answers is not the closure it was lent, nor
/// one that closure captured.  A callee with no body here is not vouched for.
pub(super) fn only_calls_argument(data: &Data, callee: u32, arg: usize) -> bool {
    let def = data.def(callee);
    let Some(p) = def.attributes().get(arg) else {
        return false;
    };
    if matches!(def.code, Value::Null) && !data.bodied_elsewhere.contains(&callee) {
        return false;
    }
    let Type::Function(_, answer, ..) = p.typedef.base() else {
        return false;
    };
    // A function value answers no closure it was handed or holds (`Parser::check_given_answers`).
    let its_own =
        matches!(answer.base(), Type::Function(..)) && !crate::keys::given_answer_refusal_off();
    if !its_own && type_may_carry_fnref(answer, data, &mut HashSet::default()) {
        return false;
    }
    let walk = confinement_walk(data, def.variables());
    walk.loft_fns.contains(&callee) && walk.only_called(data, callee, arg)
}

/// What the header of placed function `callee` says its body does with parameter `p`: a
/// parameter it does not name escapes, the reading that keeps every run-time test.
fn placed_fact(data: &Data, callee: u32, p: u16, bit: u8) -> bool {
    data.closure_params_elsewhere
        .get(&(callee, p))
        .is_some_and(|b| b & bit != 0)
}

/// @PLN249 — what function `d`'s body does with each parameter that can carry a closure, as
/// [`ONLY_CALLED`] / [`RETURNS_OR_CALLS`] bits: the facts a caller's confinement reads of a
/// callee's body, written into its file's header so a caller placed against it reads the same.
/// A parameter with neither bit is left out.
#[must_use]
pub fn closure_param_facts(data: &Data, d: u32) -> Vec<(u16, u8)> {
    let function = &data.def(d).variables;
    let walk = confinement_walk(data, function);
    let mut out = Vec::new();
    for p in function.arguments() {
        if !type_may_carry_fnref(function.tp(p), data, &mut HashSet::default()) {
            continue;
        }
        let mut asked = HashSet::default();
        let mut bits = 0;
        if only_called_in(
            data,
            d,
            usize::from(p),
            &walk.release_ops,
            &walk.loft_fns,
            &mut asked,
        ) {
            bits |= ONLY_CALLED;
        }
        if returns_or_calls(data, d, usize::from(p), &walk.release_ops, &walk.loft_fns) {
            bits |= RETURNS_OR_CALLS;
        }
        if bits != 0 {
            out.push((p, bits));
        }
    }
    out
}

/// Does argument `a` lend a callee a closure one of the frame's holders names, or one built in the
/// argument itself: as it stands, in an arm of a branch, or through a call that may hand it back?
fn lends_closure(a: &Value, keep: &ClosureKeep, data: &Data) -> bool {
    let wide = !crate::keys::hand_back_name_off();
    match a.unspan() {
        Value::Var(x) => keep.holders.contains(x),
        Value::Block(b) if b.name == "fn_ref_with_closure" => {
            !crate::env_once!(std::env::var_os("LOFT_NO_ARGUMENT_BUILD_SHARE").is_some())
        }
        Value::If(..) | Value::Block(_) | Value::Insert(_) if wide => {
            let mut tails = Vec::new();
            branch_results(a, &mut tails);
            tails
                .iter()
                .any(|t| !std::ptr::eq(t.unspan(), a.unspan()) && lends_closure(t, keep, data))
        }
        Value::Call(d, args) if wide && !data.def(*d).is_operator() => {
            matches!(data.def(*d).returned().base(), Type::Function(..))
                && args.iter().any(|a| lends_closure(a, keep, data))
        }
        Value::CallRef(_, args) if wide && crate::keys::given_answer_refusal_off() => {
            args.iter().any(|a| lends_closure(a, keep, data))
        }
        _ => false,
    }
}

/// Can `val` hold a fn-ref somewhere inside it?  Read from its TYPE, and from the variables it
/// reads: a value of a type that cannot carry a fn-ref may still be read out of one that can,
/// which this does not care about — only the argument value itself reaches the callee.  A lambda
/// written in place is a fn-ref whose closure record is a variable, not a read of one, and a call
/// through a fn-ref names that fn-ref the same way; both carry one.
pub(crate) fn value_may_carry_fnref(val: &Value, function: &Function, data: &Data) -> bool {
    let mut may = false;
    val.walk(&mut |n| match n {
        Value::Var(x) if *x < function.count() => {
            may = may || type_may_carry_fnref(function.tp(*x), data, &mut HashSet::default());
        }
        Value::Call(f, _) => {
            may =
                may || type_may_carry_fnref(&data.def(*f).returned, data, &mut HashSet::default());
        }
        Value::FnRef(_, clos, _) => may = may || *clos != u16::MAX,
        Value::CallRef(f, _) if *f < function.count() => {
            may = may
                || match function.tp(*f).base() {
                    Type::Function(_, ret, ..) => {
                        type_may_carry_fnref(ret, data, &mut HashSet::default())
                    }
                    _ => true,
                };
        }
        _ => {}
    });
    may
}

/// Can a value of type `tp` hold a fn-ref (and so a closure record)?  Scalars and text
/// cannot; a function can; a record, an enum or a collection can where a member or element
/// type can.  A type this does not know answers yes: the caller then keeps its run-time test.
pub(super) fn type_may_carry_fnref(tp: &Type, data: &Data, seen: &mut HashSet<u32>) -> bool {
    let def_attrs = |d: u32, seen: &mut HashSet<u32>| {
        if d == u32::MAX || d as usize >= data.definitions.len() {
            return true;
        }
        if !seen.insert(d) {
            return false;
        }
        data.def(d)
            .attributes()
            .iter()
            .any(|a| type_may_carry_fnref(&a.typedef, data, seen))
    };
    match tp.base() {
        Type::Null
        | Type::Void
        | Type::Never
        | Type::Integer(_)
        | Type::Boolean
        | Type::Float
        | Type::Single
        | Type::Character
        | Type::Text(_)
        | Type::Keys => false,
        Type::Vector(e, _) => type_may_carry_fnref(e, data, seen),
        Type::Reference(d, _)
        | Type::Enum(d, _, _)
        | Type::Sorted(d, _, _)
        | Type::Index(d, _, _)
        | Type::Radix(d, _, _)
        | Type::Trie(d, _, _)
        | Type::Hash(d, _, _) => def_attrs(*d, seen),
        _ => true,
    }
}
