// Copyright (c) 2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! The DROP a value's type runs: its scope-end hook, and the release a reassignment owes for the
//! value it displaces — a vector rebuilt or rebound, a promoted return buffer refilled, a record
//! rebuilt in place.

use super::backings::{literal_backing_of, outer_collection_backing, producer_of};
use super::capture_adoption::owning_record_locals;
use super::capture_builds::{adoption_build_is_conditional, unless_slot_holds};
use super::{Scopes, call};
use crate::data::{Block, Data, Type, Value, v_if, v_set};
use crate::fxhash::FxHashSet as HashSet;
use crate::variables::Function;

/// `@FR-H-Drop` — backing `b` of vector local `v` emptied by its own name, where it has a store: a
/// call buffer is the vector, a literal's backing holds it in its one field.
pub(super) fn emptied_backing(function: &Function, v: u16, b: u16, data: &Data) -> Value {
    let place = match function.tp(v).base() {
        Type::Vector(elem, _) if !matches!(function.tp(b).base(), Type::Vector(_, _)) => {
            let vec_def = data.collection_def_nr(elem);
            debug_assert_ne!(vec_def, u32::MAX, "a backed vector has a store type");
            let row = data.def(vec_def).known_type();
            Value::Call(
                data.def_nr("OpGetField"),
                vec![Value::Var(b), Value::Int(0), Value::Int(i32::from(row))],
            )
        }
        _ => Value::Var(b),
    };
    v_if(
        Value::Call(data.def_nr("OpConvBoolFromRef"), vec![Value::Var(b)]),
        Value::Call(data.def_nr("OpClearVector"), vec![place]),
        Value::Null,
    )
}

impl Scopes<'_> {
    /// The hook a release through witness `w` runs for witnessed local `v`: the type's cascade
    /// over the record `w` names, unless that record's release is not this frame's — a copy off
    /// a parameter, recorded on `v`'s `__hoff_` flag.  One home for the four places a witness
    /// hooks (a mint's release of what it replaces, a release where the local stops owning, an
    /// in-place rebuild, scope exit), because a copy the witness names reaches every one of them.
    pub(super) fn witness_hook(
        &self,
        function: &Function,
        data: &Data,
        v: u16,
        w: u16,
    ) -> Option<Value> {
        let hook = drop_hook(function, w, data)?;
        Some(match self.handed_off.get(&v) {
            Some(&flag) => v_if(Value::Var(flag), Value::Null, hook),
            None => hook,
        })
    }

    /// The type's scope-end hook for `v`, unless a MOVE-copy already released `v`'s
    /// store — see [`collect_drop_transferred`].  `@FR-H-Drop`: the owner's scope-end
    /// clause.  One home for the rule, because
    /// both emission sites (the buffer-adoption leg and the ordinary one) must agree:
    /// a drop that runs on a released store is a use-after-free either way.
    pub(super) fn scope_end_drop(&self, function: &Function, v: u16, data: &Data) -> Option<Value> {
        // Two facts stop a release, and both are read.  `drop_transferred` holds the
        // hand-offs made on EVERY path, so a variable in it releases nothing.  A variable a copy
        // in a branch arm stops (`@FR-H-Spent`: its source, or its destination when the copy is off
        // a parameter) keeps its release and guards it on the flag that records whether that
        // copy ran — the copy never enters the static set, so a later unconditional hand-off of
        // the same variable still reaches it here.
        if self.drop_transferred.contains(&v) || self.is_unbuilt_call_buffer(function, v) {
            return None;
        }
        let handed = self.handed_off.get(&v).copied();
        let guard = |d: Option<Value>| match handed {
            Some(flag) => d.map(|d| v_if(Value::Var(flag), Value::Null, d)),
            None => d,
        };
        guard(drop_hook(function, v, data))
    }

    /// `@FR-H-Drop`, `@FR-O-Buffer` (loft#2976) — is `v` a call's buffer the compiler made and
    /// promoted onto this function's own?  Its one value is the call's answer, which the return
    /// hands up; what the callee built and did not answer, the callee released.  So at an exit
    /// that hands up another store the buffer holds what the CALLER put there, a store cleared
    /// for the next answer and no value, and this frame has no hook to run on it.
    /// `LOFT_NO_UNBUILT_BUFFER_HOOK=1` runs it.
    fn is_unbuilt_call_buffer(&self, function: &Function, v: u16) -> bool {
        self.entry_witness.is_some_and(|(buf, _)| buf == v)
            && function.label(v).starts_with("__ref_")
            && matches!(
                function.tp(v).base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            )
            && !crate::env_once!(std::env::var_os("LOFT_NO_UNBUILT_BUFFER_HOOK").is_some())
    }

    /// `@FR-H-Drop`, loft#3053 — `v` is bound to `value`: where that is a `par` loop's row whose
    /// round runs its hook ([`Function::is_par_row`]), the loop runs those of the rows it did not
    /// reach.
    pub(super) fn par_row_bound(
        &mut self,
        v: u16,
        value: &Value,
        function: &Function,
        data: &Data,
    ) {
        let row = data.def_nr("n_parallel_buf_get_ref");
        if !function.is_par_row(v) {
            return;
        }
        let Some(&len) = function.tp(v).depend().first() else {
            return;
        };
        let len = *self.var_mapping.get(&len).unwrap_or(&len);
        let mut index = None;
        value.walk(&mut |n| {
            if let Value::Call(d, args) = n
                && *d == row
                && let Some(Value::Var(i)) = args.first().map(Value::unspan)
            {
                index = Some(*i);
            }
        });
        let Some(index) = index.filter(|_| self.par_rows.contains_key(&len)) else {
            return;
        };
        let mut read = value.clone();
        let to = *self.var_mapping.get(&index).unwrap_or(&index);
        if to != index {
            crate::parser::collections::replace_var_in_ir(&mut read, index, &Value::Var(to));
        }
        let cascade = data.release_cascade_nr(function.tp(v));
        let hook = v_if(
            Value::Call(data.def_nr("OpConvBoolFromRef"), vec![read.clone()]),
            Value::Call(cascade, vec![read]),
            Value::Null,
        );
        self.par_unreached.insert(len, (to, hook));
    }

    /// The hooks of the rows the `par` loop with its row count in `len` did not reach, in their
    /// order: the workers made them, and no round releases them.
    pub(super) fn par_unreached_hooks(&self, len: u16, data: &Data) -> Option<Value> {
        let (index, hook) = self.par_unreached.get(&len)?;
        let i = || Value::Var(*index);
        let next = Value::Call(data.def_nr("OpAddInt"), vec![i(), Value::Int(1)]);
        let past = Value::Call(data.def_nr("OpLeInt"), vec![Value::Var(len), i()]);
        Some(crate::data::v_loop(
            vec![
                v_set(*index, next),
                v_if(past, Value::Break(0), Value::Null),
                hook.clone(),
            ],
            "par rows not reached",
        ))
    }

    /// The scope-end hook for `v` at THIS exit, or `None` where the exit has already placed it.
    ///
    /// One home for the two ways a hook can already be accounted for at a sweep: the per-arm
    /// rewrite of a join-return (`@FR-H-Spent`) put it inside the arms of a join, where the arm is the
    /// path; and the ordinary case, where [`Self::scope_end_drop`] answers with whatever skip
    /// this exit's own copy earned. Kept together because every one of the four release legs
    /// in [`Self::get_free_vars`] must ask the same question — a leg that asked only the
    /// second would run a hook the arms already ran.
    pub(super) fn scope_end_hook(
        &self,
        function: &Function,
        v: u16,
        data: &Data,
        arm_dropped: &HashSet<u16>,
    ) -> Option<Value> {
        if arm_dropped.contains(&v) {
            return None;
        }
        self.scope_end_drop(function, v, data)
    }

    /// `@FR-H-FreeTwice` — wraps a release of `v` so it runs only where `v` names the store of
    /// none of the temporaries it views (`Scopes::lift_viewers`), each of which releases its
    /// own.  One home for every release leg of the sweep: a guard can only REFUSE a release,
    /// and each store it refuses is one the viewed temporary releases.
    pub(super) fn lift_viewer_guard(&self, v: u16, data: &Data) -> impl Fn(Value) -> Value {
        let distinct = data.def_nr("OpDistinctStore");
        let viewed: Vec<u16> = self
            .lift_viewers
            .get(&v)
            .into_iter()
            .flatten()
            .copied()
            .filter(|&l| l != v)
            .collect();
        move |inner: Value| {
            viewed.iter().fold(inner, |inner, &l| {
                v_if(
                    Value::Call(distinct, vec![Value::Var(v), Value::Var(l)]),
                    inner,
                    Value::Null,
                )
            })
        }
    }

    /// [`Self::displaced_drop`] for a statement-level `OpDatabase(v, tp)` that REBUILDS a
    /// local's record in place.  A construction of a local not yet in scope displaces
    /// nothing; one of a local already in scope is asked the owner question — a first
    /// build after the declaration's null placeholder owns nothing yet, and the snapshot
    /// is null-safe, so a first loop iteration releases nothing either.
    /// `@FR-H-Drop`, the reassignment clause, for a VECTOR local: the literal backings a rebind
    /// of `v` displaces, each released through its hook and freed, and set to the sentinel so no
    /// later sweep reaches it again — or nothing, where the statement is not such a rebind.
    ///
    /// Every spelling of a vector rebind (a literal, a call, a copy, `[]`) points `v` at a
    /// backing of its own and leaves the one it held to its scope-end sweep.  The candidates are
    /// every literal backing `v` is bound to anywhere ([`vector_literal_backings`]) except the
    /// new one: the one it holds now is live, and any other is already the sentinel, which the
    /// guard skips.  A candidate handed off on every path releases nothing here, as at its
    /// scope end ([`Self::scope_end_drop`]).  The caller places the result at the statement's
    /// END — after the new value is built, and before anything after the statement runs.
    pub(super) fn vector_rebind_release(
        &self,
        stmt: &Value,
        function: &Function,
        data: &Data,
    ) -> Vec<Value> {
        let Value::Set(ov, rhs) = stmt.unspan() else {
            return Vec::new();
        };
        let v = *self.var_mapping.get(ov).unwrap_or(ov);
        // A null ahead of a sunk bind only declares the local (`sink_vec_bind_into_arms`).
        let declares = crate::keys::sunk_rebind_release()
            && **rhs == Value::Null
            && !function.tp(v).is_optional();
        if !self.var_scope.contains_key(&v)
            || declares
            || !matches!(function.tp(v).base(), Type::Vector(_, _))
            || function.is_argument(v)
            || function.is_captured(v)
            || function.is_compiler_generated(v)
        {
            return Vec::new();
        }
        let Some(candidates) = self.vector_backings.get(ov) else {
            return Vec::new();
        };
        let new_backing = literal_backing_of(rhs, function, data);
        let mut out = Vec::new();
        // `@FR-O-Owner` — a literal rebind of a producer-owned local displaces whatever one of
        // its call buffers held too; each releases through itself (`producer_owned_rebind`).
        if new_backing.is_some()
            && let Some(bufs) = self.producer_owned.get(ov)
            && let Type::Vector(elem, _) = function.tp(v).base()
        {
            let nr = data.drop_cascade_nr(data.collection_def_nr(elem));
            for &b in bufs {
                let b = *self.var_mapping.get(&b).unwrap_or(&b);
                if !self.var_scope.contains_key(&b) {
                    continue;
                }
                out.extend(self.release_and_empty(b, nr, data));
            }
        }
        // The old elements are in the snapshot a self-reading literal took of them (loft#2993).
        let taken = new_backing.and_then(|b| self.snapshot_backings.get(&b));
        for &b in candidates.iter().chain(taken.into_iter().flatten()) {
            if Some(b) == new_backing || !self.var_scope.contains_key(&b) {
                continue;
            }
            let Some(release) = self.scope_end_drop(function, b, data) else {
                continue;
            };
            out.push(release);
            out.push(call("OpFreeRef", b, data));
            out.push(v_set(
                b,
                Value::Call(data.def_nr("OpNullRefSentinel"), Vec::new()),
            ));
        }
        out
    }

    /// `bl` with the copy a block or an arm ends in (`v = { w }`, `v = if c { f() } else { w }`)
    /// as statements of a list, or `None` where it has none.  The parser sinks such a bind as one
    /// `Insert`; it displaces what `v` held as `v = w` does (`@FR-H-Drop`), and the releases of a
    /// rebind are placed around statements.  An arm that is that `Insert` itself (a `match` arm
    /// without braces) brings no list, and gets one.
    pub(super) fn with_sunk_rebinds(
        &self,
        bl: &Block,
        function: &Function,
        data: &Data,
    ) -> Option<Block> {
        if *bl.result.base() != Type::Void
            || !bl.operators.iter().any(|op| {
                self.sunk_rebind(op, function, data) || self.arm_sunk_rebind(op, function, data)
            })
            || !crate::keys::sunk_rebind_release()
        {
            return None;
        }
        let mut out = bl.clone();
        out.operators = Vec::new();
        for op in &bl.operators {
            match op.unspan() {
                Value::Insert(ops) if self.sunk_rebind(op, function, data) => {
                    out.operators.extend(ops.iter().cloned());
                }
                _ => {
                    let mut op = op.clone();
                    self.list_sunk_arms(&mut op, function, data);
                    out.operators.push(op);
                }
            }
        }
        Some(out)
    }

    /// Is `op` a sunk bind of a list whose elements have a hook?
    fn sunk_rebind(&self, op: &Value, function: &Function, data: &Data) -> bool {
        let Value::Insert(ops) = op.unspan() else {
            return false;
        };
        ops.iter().any(|o| {
            let Value::Set(ov, rhs) = o.unspan() else {
                return false;
            };
            let v = *self.var_mapping.get(ov).unwrap_or(ov);
            let Type::Vector(elem, _) = function.tp(v).base() else {
                return false;
            };
            self.var_scope.contains_key(&v)
                && literal_backing_of(rhs, function, data).is_some()
                && data.drop_cascade_nr(data.collection_def_nr(elem)) != u32::MAX
        })
    }

    /// Is an arm of the choice `op` itself a sunk bind?
    fn arm_sunk_rebind(&self, op: &Value, function: &Function, data: &Data) -> bool {
        let Value::If(_, t, f) = op.unspan() else {
            return false;
        };
        [t, f].into_iter().any(|arm| {
            self.sunk_rebind(arm, function, data) || self.arm_sunk_rebind(arm, function, data)
        })
    }

    /// Gives each arm of the choice `op` that is a sunk bind itself a list to stand in.
    fn list_sunk_arms(&self, op: &mut Value, function: &Function, data: &Data) {
        match op {
            Value::Span(b) => self.list_sunk_arms(&mut b.1, function, data),
            Value::If(_, t, f) => {
                for arm in [&mut **t, &mut **f] {
                    if self.sunk_rebind(arm, function, data) {
                        let bound = std::mem::replace(arm, Value::Null);
                        *arm = crate::data::v_block(vec![bound], Type::Void, "branch bind");
                    } else {
                        self.list_sunk_arms(arm, function, data);
                    }
                }
            }
            _ => {}
        }
    }

    /// `@FR-H-Drop`, the reassignment clause, for a vector local that may hold a CALL's result:
    /// `(before, after)` the rebinding statement, or `None` where it is not such a rebind.
    ///
    /// A call-delivered vector is released through the local that names it (`drop_hook`'s
    /// delivered binding), so once the local names the new value nothing names the old one.
    /// Before the statement, a local whose value lives in one of its call buffers (store
    /// identity) is aliased into a displaced temp.  Where the statement's own call is handed that
    /// same buffer, the buffer is detached and given a fresh store, so the callee fills that
    /// one rather than clearing the elements still owed their release.  After the new value, the temp's elements are
    /// released, every buffer sharing its store is set to the sentinel (the sweep would free it
    /// again), and the store is freed.
    pub(super) fn vector_call_rebind(
        &mut self,
        stmt: &Value,
        function: &mut Function,
        data: &Data,
    ) -> Option<(Vec<Value>, Vec<Value>)> {
        let Value::Set(ov, rhs) = stmt.unspan() else {
            return None;
        };
        let v = *self.var_mapping.get(ov).unwrap_or(ov);
        if let Some(bufs) = self.producer_owned.get(ov).cloned() {
            return self.producer_owned_rebind(v, rhs, &bufs, function, data);
        }
        let Type::Vector(elem, _) = function.tp(v).base().clone() else {
            return None;
        };
        let nr = data.drop_cascade_nr(data.collection_def_nr(&elem));
        if nr == u32::MAX || function.is_captured(v) || function.is_compiler_generated(v) {
            return None;
        }
        if function.is_argument(v) || !self.var_scope.contains_key(&v) {
            return None;
        }
        // The census names the buffers `v` is bound through; the value can live in any buffer of
        // its type, because a call that reads its own destination rotates two buffers
        // (`OpPutRef`) to keep them apart.  Every one of them is asked, since a buffer left
        // naming the store released here would hand that store to the next call.
        if self.vector_call_buffers.get(ov).is_none_or(Vec::is_empty) {
            return None;
        }
        let want = function.tp(v).base().without_deps();
        let buffers: Vec<u16> = (0..function.count())
            .filter(|&b| {
                function.label(b).starts_with("__ref_")
                    && self.var_scope.contains_key(&b)
                    && function.tp(b).base().without_deps() == want
            })
            .collect();
        if buffers.is_empty() {
            return None;
        }
        let incoming = producer_of(rhs, function);
        let tp = function.tp(v).base().without_deps();
        self.lift_counter += 1;
        let tmp = function.add_temp_var(&format!("__vdisp_{}", self.lift_counter), &tp);
        self.var_scope.insert(tmp, self.scope);
        self.var_order.push(tmp);
        let sentinel = || Value::Call(data.def_nr("OpNullRefSentinel"), Vec::new());
        let distinct = |a: u16, b: u16| {
            Value::Call(
                data.def_nr("OpDistinctStore"),
                vec![Value::Var(a), Value::Var(b)],
            )
        };
        let mut pre = vec![v_set(tmp, sentinel())];
        for &b in &buffers {
            let mut take = vec![v_set(
                tmp,
                Value::Call(data.def_nr("OpRefAlias"), vec![Value::Var(v)]),
            )];
            take.extend(self.moved_out(b, tmp, data));
            if Some(b) == incoming {
                // Detached, then given a store of its own: a callee that fills the buffer it
                // was handed (a returned local built in place) owes the caller nothing for a
                // sentinel, so the call would answer an empty vector (`@FR-O-Buffer`).
                take.push(v_set(b, sentinel()));
                take.push(v_set(b, Value::Null));
            }
            pre.push(v_if(distinct(v, b), Value::Null, Value::Insert(take)));
        }
        let live = Value::Call(data.def_nr("OpConvBoolFromRef"), vec![Value::Var(tmp)]);
        let mut post = Vec::new();
        // A detached buffer is handed back the store its callee minted instead, so the next
        // rebind finds the local's value in it and the sweep frees it.
        if let Some(b) = incoming {
            post.push(v_if(
                Value::Call(data.def_nr("OpRefIsNull"), vec![Value::Var(b)]),
                v_set(
                    b,
                    Value::Call(data.def_nr("OpRefAlias"), vec![Value::Var(v)]),
                ),
                Value::Null,
            ));
        }
        post.push(v_if(
            live,
            Value::Call(nr, vec![Value::Var(tmp)]),
            Value::Null,
        ));
        for &b in &buffers {
            // Detached and given a store of its own, for the callee the next pass hands it to
            // (`@FR-O-Buffer`), as the incoming buffer is above.
            let mut detach = vec![v_set(b, sentinel())];
            if !crate::keys::rebind_frees_buffers() {
                detach.push(v_set(b, Value::Null));
            }
            post.push(v_if(distinct(b, tmp), Value::Null, Value::Insert(detach)));
        }
        post.push(call("OpFreeRef", tmp, data));
        post.push(v_set(tmp, sentinel()));
        Some((pre, post))
    }

    /// `op` on the paths that did not move the elements of `b` to another owner.
    fn unless_moved(&self, b: u16, op: Value) -> Value {
        match self.moved_flag(b) {
            Some(flag) => v_if(Value::Var(flag), Value::Null, op),
            None => op,
        }
    }

    /// The hand-off flag of buffer `b`, set where a whole-value copy moved its elements out.
    fn moved_flag(&self, b: u16) -> Option<u16> {
        if crate::keys::no_moved_buffer() {
            return None;
        }
        self.handed_off.get(&b).copied()
    }

    /// Buffer `b`, taken aside into `tmp` ahead of a rebind: where its elements moved to another
    /// owner, `tmp` is emptied, so releasing it runs no hook for them (`@FR-H-Move`).
    fn moved_out(&self, b: u16, tmp: u16, data: &Data) -> Option<Value> {
        let flag = self.moved_flag(b)?;
        let live = Value::Call(data.def_nr("OpConvBoolFromRef"), vec![Value::Var(tmp)]);
        Some(v_if(
            Value::Var(flag),
            v_if(live, call("OpClearVector", tmp, data), Value::Null),
            Value::Null,
        ))
    }

    /// `@FR-H-Drop` with `@FR-O-Buffer`: the elements of call buffer `b` released through
    /// `cascade` and the buffer emptied, its store kept.  The next pass of a loop hands that
    /// store to a callee again; freed and set to the sentinel, a callee that fills its buffer in
    /// place answered an empty vector there.  Emptying runs no hook, so a buffer already empty
    /// releases nothing.  Elements a whole-value copy moved out are the new owner's to release
    /// (`@FR-H-Move`): the buffer is emptied and runs no hook for them.
    fn release_and_empty(&self, b: u16, cascade: u32, data: &Data) -> Vec<Value> {
        let live = Value::Call(data.def_nr("OpConvBoolFromRef"), vec![Value::Var(b)]);
        let run = Value::Call(cascade, vec![Value::Var(b)]);
        if crate::keys::rebind_frees_buffers() {
            let sentinel = Value::Call(data.def_nr("OpNullRefSentinel"), Vec::new());
            return vec![
                v_if(live, run, Value::Null),
                call("OpFreeRef", b, data),
                v_set(b, sentinel),
            ];
        }
        vec![v_if(
            live,
            Value::Insert(vec![
                self.unless_moved(b, run),
                call("OpClearVector", b, data),
            ]),
            Value::Null,
        )]
    }

    /// `@FR-H-Drop`, the reassignment clause, for a local whose producers own its values
    /// ([`super::backings::producer_owned_vectors`]): `v = f(…, b)` with `b` one of its call
    /// buffers.  `@FR-O-Owner` holds by construction: one producer names the value, every other
    /// is empty, so the release is by NAME and asks nothing at run time.
    ///
    /// Before the call `b` is taken aside and given a store of its own: it holds the value
    /// displaced here when this site bound it last, and no element otherwise.  The fresh store
    /// keeps the value `f` reads apart from the one it clears, and is the live buffer a callee
    /// that fills its buffer in place needs: handed the sentinel, that callee answers an empty
    /// vector (`@FR-O-Buffer`).  After the
    /// call `b` is pointed at the new value (its record, which the binding names — on the
    /// interpreter a filled buffer can still name the empty record it held) by a raw slot write, then the taken
    /// value is released and freed, and every other buffer of `v` released and emptied
    /// ([`release_and_empty`]).  The literal backings are released by [`Self::vector_rebind_release`].
    /// A first bind displaces nothing; it only points `b` at the value.
    fn producer_owned_rebind(
        &mut self,
        v: u16,
        rhs: &Value,
        bufs: &[u16],
        function: &mut Function,
        data: &Data,
    ) -> Option<(Vec<Value>, Vec<Value>)> {
        let b = producer_of(rhs, function)?;
        let b = *self.var_mapping.get(&b).unwrap_or(&b);
        let Type::Vector(elem, _) = function.tp(v).base().clone() else {
            return None;
        };
        let nr = data.drop_cascade_nr(data.collection_def_nr(&elem));
        // A RAW slot write (`OpPutRef`), never a `Set`: an assignment to an owning reference
        // releases the store the variable held first, on the interpreter, and that store is
        // the value being pointed at.
        let put = |dst: u16, src: u16| {
            Value::Call(
                data.def_nr("OpPutRef"),
                vec![Value::Var(dst), Value::Var(src)],
            )
        };
        let sentinel = || Value::Call(data.def_nr("OpNullRefSentinel"), Vec::new());
        if !self.var_scope.contains_key(&v) {
            return Some((Vec::new(), vec![put(b, v)]));
        }
        let tp = function.tp(v).base().without_deps();
        self.lift_counter += 1;
        let tmp = function.add_temp_var(&format!("__vdisp_{}", self.lift_counter), &tp);
        self.var_scope.insert(tmp, self.scope);
        self.var_order.push(tmp);
        let mut pre = vec![v_set(tmp, sentinel()), put(tmp, b)];
        pre.extend(self.moved_out(b, tmp, data));
        pre.extend([v_set(b, sentinel()), v_set(b, Value::Null)]);
        let mut post = vec![put(b, v)];
        post.extend([
            v_if(
                Value::Call(data.def_nr("OpConvBoolFromRef"), vec![Value::Var(tmp)]),
                Value::Call(nr, vec![Value::Var(tmp)]),
                Value::Null,
            ),
            call("OpFreeRef", tmp, data),
            v_set(tmp, sentinel()),
        ]);
        for &o in bufs {
            let o = *self.var_mapping.get(&o).unwrap_or(&o);
            if o != b && self.var_scope.contains_key(&o) {
                post.extend(self.release_and_empty(o, nr, data));
            }
        }
        Some((pre, post))
    }

    /// The outer backings to release where vector local `v`'s own scope ends
    /// ([`outer_collection_backing`]): the one its latest bind on this path filled.  Where the
    /// paths reaching here bound it through different ones, every literal backing, and every call
    /// buffer of a local whose producers own its values: a rebind releases the ones it leaves,
    /// so one of them holds the elements and each is released by name (`@FR-O-Owner`).
    pub(super) fn collection_backings_at_end(
        &self,
        function: &Function,
        v: u16,
        exited: &std::collections::HashSet<u16>,
    ) -> Vec<u16> {
        let latest = self.bind_backing.get(&v).copied();
        let ov = self.split_binds.get(&v).map_or(v, |&(ov, _)| ov);
        if latest.is_none() && crate::keys::call_bind_backing() {
            let literals = self.vector_backings.get(&ov).into_iter().flatten();
            let every: Vec<u16> = (self.producer_owned.get(&ov).into_iter().flatten())
                .chain(literals)
                .map(|b| *self.var_mapping.get(b).unwrap_or(b))
                .filter(|b| self.var_scope.contains_key(b))
                .filter_map(|b| outer_collection_backing(function, v, exited, Some(b)))
                .collect();
            if !every.is_empty() {
                return every;
            }
        }
        outer_collection_backing(function, v, exited, latest)
            .into_iter()
            .collect()
    }

    /// `@FR-H-Drop`, `@FR-L-CapOwn` (loft#3055) — vector local `v`, which a closure built on a
    /// path captures, at its own scope's end: the elements each of its outer backings holds are
    /// released and the backing emptied, unless a record holds its store.  Left to the function's end
    /// the release would read `v` after its scope, on a run that never wrote it as well, and a
    /// loop would lose the elements of every pass but the last.
    pub(super) fn unbuilt_capture_release(
        &self,
        function: &Function,
        data: &Data,
        v: u16,
        exited: &std::collections::HashSet<u16>,
    ) -> Vec<Value> {
        if !matches!(function.tp(v).base(), Type::Vector(_, _))
            || !adoption_build_is_conditional(function, &self.capture_build_backing, v)
        {
            return Vec::new();
        }
        let slots: Vec<(u16, i32)> =
            owning_record_locals(data, function, self.d_nr, &self.capture_build_backing, v)
                .into_iter()
                .filter_map(|r| Some((r, self.capture_release_slot(function, data, r, v)?)))
                .collect();
        if slots.is_empty() {
            return Vec::new();
        }
        self.collection_backings_at_end(function, v, exited)
            .into_iter()
            .filter_map(|b| {
                let hook = self.scope_end_drop(function, b, data)?;
                let release = Value::Insert(vec![hook, emptied_backing(function, v, b, data)]);
                Some(unless_slot_holds(b, &slots, release, data))
            })
            .collect()
    }

    /// `@FR-L-CapOwn` for a collection captured by a record built in a LOOP: the statements
    /// that detach the frame's backing from the store the record just adopted (loft#1610).
    ///
    /// A loop-body vector's backing (`__vdb_N`) is minted once at the function's head and
    /// refilled on every pass.  When a closure record adopts the capture, ownership of that
    /// store moves to the record; detaching `__vdb_N` to the null sentinel ensures the next
    /// iteration's literal mints a fresh store rather than clearing the adopted one, and
    /// makes the frame's exit release of `__vdb_N` a no-op.  A pass-confined record that
    /// borrows (`CaptureBuilds::pass_confined`) leaves the store with the frame and is
    /// excluded by [`owning_record_locals`].
    pub(super) fn adopted_backing_detach(
        &self,
        stmt: &Value,
        function: &Function,
        data: &Data,
    ) -> Vec<Value> {
        // Where the record moves to its fn-ref the backing lets go with it
        // (`closure_keep_moved_build`), on the paths that build and no other.
        if self.closure_keep.one_name {
            return Vec::new();
        }
        let set_dbref = data.def_nr("OpSetDbRef");
        let builds = &self.capture_build_backing;
        let mut out = Vec::new();
        stmt.walk(&mut |n| {
            let Value::Call(d, args) = n.unspan() else {
                return;
            };
            if *d != set_dbref {
                return;
            }
            let (Some(Value::Var(rec)), Some(off), Some(Value::Var(x))) = (
                args.first().map(Value::unspan),
                args.get(1),
                args.get(2).map(Value::unspan),
            ) else {
                return;
            };
            // Only a record with a drop cascade releases what it adopted when its rebuild
            // displaces it (`displaced_drop`'s snapshot: the hook, then the store).  A record
            // with nothing to drop is rebuilt in place and frees nothing, so there the frame's
            // holder stays the store's release — detached, the store would leak.
            if !rebuild_releases_displaced(function, data, *rec)
                || !builds.rebuilt_in_loop.contains(x)
                // One built once is over: no later pass refills the backing under it, and the
                // frame's release of the backing stands down for it (loft#3079).
                || (crate::keys::backing_per_record()
                    && !builds.records_built_in_loop.contains(rec))
            {
                return;
            }
            // A record that lets go of its captures where its pass ends (`let_go_at_pass_end`)
            // leaves them to the frame's holder, which keeps naming them.
            if crate::keys::pass_end_capture_let_go()
                && builds
                    .pass_hosts
                    .values()
                    .any(|slots| slots.iter().any(|(w, _)| w == rec))
            {
                return;
            }
            // A collection capture: a view over the literal's backing, which is the store.
            // A struct capture: the pooled buffer a call delivered it through, which the next
            // pass's call clears and refills.
            let holders: Vec<u16> = match builds.backing.get(x) {
                Some(&b) => {
                    if function.label(b).starts_with("__vdb_")
                        && owning_record_locals(data, function, self.d_nr, builds, b).contains(rec)
                    {
                        vec![b]
                    } else {
                        Vec::new()
                    }
                }
                None => {
                    if owning_record_locals(data, function, self.d_nr, builds, *x).contains(rec) {
                        self.witness_buffer.get(x).cloned().unwrap_or_default()
                    } else {
                        Vec::new()
                    }
                }
            };
            // The holder lets go only while it still names the store the record adopted, read
            // back out of the record's own capture field.  The detach runs after the WHOLE
            // statement, and a build inside the statement that rebinds the capture
            // (`v = build_v(|i| v[0] + i)`) leaves the holder naming the NEW value by then.
            for b in holders {
                let adopted = Value::Call(
                    data.def_nr("OpGetDbRef"),
                    vec![Value::Var(*rec), off.clone()],
                );
                let distinct =
                    Value::Call(data.def_nr("OpDistinctStore"), vec![Value::Var(b), adopted]);
                let sentinel = Value::Call(data.def_nr("OpNullRefSentinel"), Vec::new());
                let detach = v_if(distinct, Value::Null, v_set(b, sentinel));
                if !out.contains(&detach) {
                    out.push(detach);
                }
            }
        });
        out
    }

    /// `@FR-H-Drop`, the reassignment clause, for a vector local promoted onto the RETURN
    /// BUFFER: `(before, after, waits)` a statement that refills it, or `None`.
    ///
    /// The promoted local IS the caller's buffer, so every rebind refills that one store in
    /// place — a call copies into it or is handed it, a literal or `[]` clears it
    /// (`OpClearVector`) and appends — and the old elements go with no hook (`@FR-H-Drop-Not`).
    /// They are copied into a fresh vector before the statement (`OpAppendVector` takes their
    /// heap along) and released from the copy after the new value, which `waits` for the
    /// statement's end when the statement is a clear that its literal fills after.  The FIRST
    /// statement to reach the buffer is its initial fill and displaces nothing: the buffer a
    /// caller hands in is emptied at entry and may still hold what the caller already released.
    pub(super) fn promoted_vector_refill(
        &mut self,
        stmt: &Value,
        function: &mut Function,
        data: &Data,
    ) -> Option<(Vec<Value>, Vec<Value>, bool)> {
        // A `&vector` written whole is refilled in the store it names the same way
        // (`@FR-B-Ref-Write`, loft#3004); what it names is live at every write.
        let link = self
            .link_write(stmt, function, data)
            .filter(|&q| matches!(function.tp(q).peel_link().base(), Type::Vector(..)));
        let (v, waits) = match stmt.unspan() {
            _ if let Some(q) = link => (q, true),
            Value::Set(v, _) => (*self.var_mapping.get(v).unwrap_or(v), false),
            Value::Call(d, args) if *d == data.def_nr("OpClearVector") => {
                let Some(Value::Var(v)) = args.first().map(Value::unspan) else {
                    return None;
                };
                (*v, true)
            }
            _ => return None,
        };
        let held = if link.is_some() {
            function.tp(v).peel_link().base().clone()
        } else {
            function.tp(v).base().clone()
        };
        let Type::Vector(elem, _) = held.base() else {
            return None;
        };
        if link.is_none()
            && (!function.is_argument(v) || !self.is_promoted_ret_buffer(function, data, v))
        {
            return None;
        }
        let nr = data.drop_cascade_nr(data.collection_def_nr(elem));
        if nr == u32::MAX || (link.is_none() && self.promoted_filled.insert(v)) {
            return None;
        }
        // The row of the vector's own element, a nested vector's handle included.
        let elem_kt = self
            .database
            .content(data.def(data.collection_def_nr(elem)).known_type());
        let tp = held.without_deps();
        self.lift_counter += 1;
        let tmp = function.add_temp_var(&format!("__vsnap_{}", self.lift_counter), &tp);
        self.var_scope.insert(tmp, self.scope);
        self.var_order.push(tmp);
        let live = |x: u16| Value::Call(data.def_nr("OpConvBoolFromRef"), vec![Value::Var(x)]);
        let pre = vec![
            v_set(tmp, Value::Null),
            v_if(
                live(v),
                Value::Call(
                    data.def_nr("OpAppendVector"),
                    vec![
                        Value::Var(tmp),
                        Value::Var(v),
                        Value::Int(i32::from(elem_kt)),
                    ],
                ),
                Value::Null,
            ),
        ];
        let post = vec![
            v_if(
                live(tmp),
                Value::Call(nr, vec![Value::Var(tmp)]),
                Value::Null,
            ),
            call("OpFreeRef", tmp, data),
            v_set(
                tmp,
                Value::Call(data.def_nr("OpNullRefSentinel"), Vec::new()),
            ),
        ];
        Some((pre, post, waits))
    }

    pub(super) fn in_place_rebuild(
        &mut self,
        stmt: &Value,
        function: &mut Function,
        data: &Data,
    ) -> Option<(Vec<Value>, Vec<Value>)> {
        // A literal into a local promoted onto the return buffer rebuilds behind a guard — a
        // record the buffer already holds is written in place, an absent one is minted
        // (`parse_object`, @PLN157 § V-d) — and both replace what the local held.
        let stmt = match stmt.unspan() {
            Value::If(_, kept, rebuilt) if matches!(kept.unspan(), Value::Null) => rebuilt,
            _ => stmt,
        };
        let Value::Call(d, args) = stmt.unspan() else {
            return None;
        };
        if *d != data.def_nr("OpDatabase") {
            return None;
        }
        let Some(Value::Var(ov)) = args.first().map(Value::unspan) else {
            return None;
        };
        let v = *self.var_mapping.get(ov).unwrap_or(ov);
        if !self.var_scope.contains_key(&v) || self.prefix_released.contains(&v) {
            return None;
        }
        // The record of the last run moved to its fn-ref (`@FR-L-CapKeep`): this build displaces
        // nothing.
        if self.closure_keep.record_moved(v) {
            return None;
        }
        // A construction OWNS what it builds, on every iteration.
        let mut ops = self.displaced_drop(v, true, function, data);
        if self.var_scope.get(&v) == Some(&self.scope) {
            self.drop_transferred.remove(&v);
        }
        // …and what it built is the latest assignment's record, so the next reassignment
        // displaces a record this frame owns (@FR-O-Latest).  A plain local records this at
        // its first `Set`; a local promoted onto the return buffer is first built by this
        // guarded statement instead, and without the record `s = S {…}; s = S {…}` released
        // nothing for the record it displaced.  Recorded AFTER the snapshot above, which is
        // what keeps the caller's offered record at entry untouched.
        if matches!(
            function.tp(v).base(),
            Type::Reference(_, _) | Type::Enum(_, true, _)
        ) {
            self.owned_refs.insert(v, self.loops.len());
        }
        // What the rebuilt store holds from here on is its own to release again, whatever an
        // earlier copy moved out of it — `@FR-O-Latest` for a store rebuilt in place, which is
        // no `Set` for `scan_set` to retire.  After the snapshot, which read the flag.
        if let Some(&flag) = self.handed_off.get(&v) {
            let reset = v_set(flag, Value::Boolean(false));
            ops = Some(match ops {
                Some((pre, mut post)) => {
                    post.push(reset);
                    (pre, post)
                }
                None => (Vec::new(), vec![reset]),
            });
        }
        ops
    }

    /// `@FR-H-Drop` over `@FR-L-CapWrite` — the release a write of a CELL's `S?` owes the record
    /// it displaces, to run just before the write.  A captured local is a local: a new value for
    /// it releases the old one, whichever side of the closure writes it.  The cascade asks the
    /// tag itself, so a cell holding nothing releases nothing.  A write opens with the clear of
    /// the slot, or copies a slot built elsewhere over it; a copy whose source is not yet a
    /// variable is left alone, since its value is made after this would run.
    ///
    /// A captured record that is no cell keeps `(H-Drop-Not)`'s silence for now: its frame and
    /// its closure disagree about who releases it once the closure rebinds it.
    /// `LOFT_NO_CELL_DISPLACE=1` releases nothing here.
    pub(super) fn displaced_capture(
        &self,
        write: &Value,
        function: &Function,
        data: &Data,
    ) -> Option<Value> {
        let Value::Call(d_nr, args) = write.unspan() else {
            return None;
        };
        let slot = match (data.def(*d_nr).name(), args.as_slice()) {
            ("OpClearKeyed", [slot, _]) => slot,
            ("OpCopyRecord", [src, slot, _]) if matches!(src.unspan(), Value::Var(_)) => slot,
            _ => return None,
        };
        let Value::Call(get, at) = slot.unspan() else {
            return None;
        };
        let [cell, off, _] = at.as_slice() else {
            return None;
        };
        if data.def(*get).name() != "OpGetField" || *off.unspan() != Value::Int(0) {
            return None;
        }
        let cell = self.captured_record(cell, function, data)?;
        let value = data.def(cell).attributes().first()?;
        if !data.def(cell).name().starts_with("__cell_")
            || !data.is_nullable_wrapper(&value.typedef)
        {
            return None;
        }
        let release = data.drop_cascade_nr(value.typedef.base().heap_def_nr()?);
        if release == u32::MAX
            || crate::env_once!(std::env::var_os("LOFT_NO_CELL_DISPLACE").is_some())
        {
            return None;
        }
        Some(v_if(
            Value::Call(data.def_nr("OpConvBoolFromRef"), vec![slot.clone()]),
            Value::Call(release, vec![slot.clone()]),
            Value::Null,
        ))
    }

    /// The record type a variable holds, or the one a captured variable does, read through the
    /// closure record's own slot for it.
    fn captured_record(&self, place: &Value, function: &Function, data: &Data) -> Option<u32> {
        match place.unspan() {
            Value::Var(v) => function.tp(*v).base().heap_def_nr(),
            Value::Call(_, args) => {
                crate::use_analysis::captured_place(data, place)?;
                let [Value::Var(c), Value::Int(slot)] = [args[0].unspan(), args[1].unspan()] else {
                    return None;
                };
                if function.label(*c) != "__closure" {
                    return None;
                }
                let record = function.tp(*c).base().heap_def_nr()?;
                let kt = data.def(record).known_type();
                (0..data.attributes(record))
                    .find(|&a| {
                        i32::from(self.database.position(kt, &data.attr_name(record, a))) == *slot
                    })
                    .and_then(|a| data.attr_type(record, a).base().heap_def_nr())
            }
            _ => None,
        }
    }

    /// The IR that releases, through its type's hook, the record `v` is about to stop
    /// holding — `(before, after)` the displacing statement — or `None` where `v` owns no
    /// droppable record.  `@FR-H-Drop`: the reassignment clause.
    ///
    /// `OpDrop` runs *"when the value's OWNER dies"* (INTERFACES.md), and a reassignment is
    /// that death for the record it displaces: its store is freed (a displaced free) or
    /// rebuilt in place, and either way the resource it held is gone with no hook run.  A
    /// file opened into a local that is later reassigned was otherwise never closed.
    ///
    /// The release is taken on a SNAPSHOT: a fresh temp is deep-copied from `v` before the
    /// statement (null-safe — nothing is copied from an absent local), and the hook runs on
    /// the temp after it.  The copy is what makes the order free of hazards: an in-place
    /// rebuild (`s = S {…}` lowers to `OpDatabase(s, tp)` on the existing store) overwrites
    /// the old bytes before anything after the statement could read them, and a right-hand
    /// side that reads `v` must still see the resource live.  It is a copy of a record with
    /// a droppable member — a handle, not data — so its cost is where drops are.
    ///
    /// The owner predicate is the transition free's: `v` is in scope, its record is OWNED
    /// (the dep-empty proxy, `@FR-O-Override`'s never-free, the oracle's latest-assignment
    /// fact), its drop was not handed off on every path (`drop_transferred`; a hand-off made on
    /// some paths only is read off its flag when the snapshot is taken), it is no witnessed
    /// mixed-ownership local, no argument and no capture.  A view's record is somebody
    /// else's resource and is never released here — which is why, inside a LOOP, the
    /// latest-assignment fact from outside the loop is trusted only when THIS assignment
    /// owns too (`rhs_owned`): on the second iteration the displaced record is the one this
    /// statement built, and a view assigned here would otherwise be copied and released as
    /// if it were owned.
    ///
    /// @C111 — a rebind releases the record it displaces; a drop cascade runs at a container's
    /// death, not at an element's removal.
    pub(super) fn displaced_drop(
        &mut self,
        v: u16,
        rhs_owned: bool,
        function: &mut Function,
        data: &Data,
    ) -> Option<(Vec<Value>, Vec<Value>)> {
        let owned_here = match self.owned_refs.get(&v) {
            Some(depth) => *depth == self.loops.len() || rhs_owned,
            None => false,
        };
        // @FR-O-Proxy asks free — the hook is a release, and it follows only where the empty
        // dep list says `v` OWNS the record; the proxy carries its @FR-O-Override veto as one
        // question, so this reads the pair negated rather than two separate escape clauses.
        // D-heap-7 — the local `classify_ret_promotion` renamed onto the return buffer is an
        // argument by slot only: this frame minted what it holds, and its assignments displace
        // a record exactly as a plain local's do (`a = mk(1); a = mk(5); return a` never
        // released the first).
        if !owned_here
            || (function.is_argument(v) && !self.is_promoted_ret_buffer(function, data, v))
            || function.is_captured(v)
            || !function.proxy_says_owned(v)
            || self.drop_transferred.contains(&v)
            || self.owner_witness.contains_key(&v)
        {
            return None;
        }
        let d = function.tp(v).base().heap_def_nr()?;
        if data.drop_cascade_nr(d) == u32::MAX {
            return None;
        }
        if !rebuild_releases_displaced(function, data, v) {
            return None;
        }
        let tp = function.tp(v).base().without_deps();
        Some(self.snapshot_release(v, d, &tp, function, data))
    }

    /// The `&` variable `stmt` writes WHOLE (`@FR-B-Ref-Write`), or `None`: a clear a refill
    /// follows, a record copied over the one it names, or a nullable bind.  A statement the parser
    /// built of several parts is asked part by part; an arm or a loop body is a statement list of
    /// its own.
    fn link_write(&self, stmt: &Value, function: &Function, data: &Data) -> Option<u16> {
        if !crate::keys::link_displace() {
            return None;
        }
        let linked = |v: &Value| match v.unspan() {
            Value::Var(q) if is_droppable_link(*q, function, data) => Some(*q),
            _ => None,
        };
        match stmt.unspan() {
            Value::Insert(ops) => ops
                .iter()
                .find_map(|op| self.link_write(op, function, data)),
            Value::Call(d, args) => match (data.def(*d).name(), args.as_slice()) {
                ("OpClearVector", [q]) | ("OpCopyRecord", [_, q, _]) => linked(q),
                _ => None,
            },
            // The link's own bind (`q = &v`) names a place; it writes nothing.
            Value::Set(q, rhs)
                if is_droppable_link(*q, function, data)
                    && (function.is_argument(*q) || self.var_scope.contains_key(q))
                    && match rhs.unspan() {
                        Value::Call(d, _) => {
                            data.def(*d).name() == "OpNullRefSentinel"
                                || !data.def(*d).name().starts_with("Op")
                        }
                        Value::Block(_) | Value::Insert(_) | Value::If(..) => true,
                        _ => false,
                    } =>
            {
                Some(*q)
            }
            _ => None,
        }
    }

    /// `(before, after)` a statement that writes a whole RECORD through a `&` variable.
    pub(super) fn link_displaced(
        &mut self,
        stmt: &Value,
        function: &mut Function,
        data: &Data,
    ) -> Option<(Vec<Value>, Vec<Value>)> {
        let q = self.link_write(stmt, function, data)?;
        if let Some((w, post)) = self.link_snapshot.take()
            && w == q
        {
            return Some((Vec::new(), post));
        }
        let tp = function.tp(q).peel_link().base().without_deps();
        if matches!(tp.base(), Type::Vector(..)) {
            return None;
        }
        let d = tp.heap_def_nr()?;
        Some(self.snapshot_release(q, d, &tp, function, data))
    }

    /// The snapshot a whole write takes of a `&τ?` place, when `stmt` is the install of an empty
    /// record there and `next` is that write (`param_install`): taken before the install, it holds
    /// nothing where the place was absent.  The write's release is kept for [`Self::link_displaced`].
    pub(super) fn link_install_snapshot(
        &mut self,
        stmt: &Value,
        next: Option<&Value>,
        function: &mut Function,
        data: &Data,
    ) -> Vec<Value> {
        let installs = matches!(stmt.unspan(), Value::If(_, then, _)
            if then.any_node(&mut |n| matches!(n, Value::Block(b)
                if b.name == crate::parser::Parser::PARAM_INSTALL)));
        if !installs {
            return Vec::new();
        }
        let Some((pre, post)) = next.and_then(|n| self.link_displaced(n, function, data)) else {
            return Vec::new();
        };
        if let Some(q) = next.and_then(|n| self.link_write(n, function, data)) {
            self.link_snapshot = Some((q, post));
        }
        pre
    }

    /// The snapshot of the record `v` names, of type `d`, and its release after the statement.
    fn snapshot_release(
        &mut self,
        v: u16,
        d: u32,
        tp: &Type,
        function: &mut Function,
        data: &Data,
    ) -> (Vec<Value>, Vec<Value>) {
        let kt = data.def(d).known_type();
        self.lift_counter += 1;
        let name = format!("__disp_{}", self.lift_counter);
        let disp = function.add_temp_var(&name, tp);
        function.mark_inline_ref(disp);
        // A CLOSURE record's snapshot is homed at the FUNCTION body (1), its null-init hoisted
        // there (`lift_vars`), as `__blk_N` is: the record is rebuilt inside its lambda's
        // `fn_ref_with_closure` block, whose value is the `FnRef` it ends in, and the sweep's
        // second visit (a no-op on the sentinel) made at that block's end stood after the value
        // (loft#1606: `()` on native, a garbage fn-ref on the interpreter).  Every other snapshot
        // keeps its statement's scope: homed at the function, a generator's would become a heap
        // temp its TAIL releases when a `match` drains it.
        let closure_record = function.label(v).starts_with("___clos_");
        self.var_scope
            .insert(disp, if closure_record { 1 } else { self.scope });
        self.var_order.push(disp);
        if closure_record {
            self.lift_vars.push(disp);
        }
        let live = Value::Call(data.def_nr("OpConvBoolFromRef"), vec![Value::Var(v)]);
        let snapshot = Value::Insert(vec![
            Value::Call(
                data.def_nr("OpDatabase"),
                vec![Value::Var(disp), Value::Int(i32::from(kt))],
            ),
            Value::Call(
                data.def_nr("OpCopyRecord"),
                vec![Value::Var(v), Value::Var(disp), Value::Int(i32::from(kt))],
            ),
        ]);
        // A source whose per-path copy ran has handed this record's resource to that copy
        // (`@FR-H-Spent`): no snapshot on that path, so the release after the statement finds
        // nothing.  The flag is read HERE, before the statement, because the same statement
        // resets it to `false` before that release runs.
        let take = v_if(live, snapshot, Value::Null);
        let take = match self.handed_off.get(&v) {
            Some(&flag) => v_if(Value::Var(flag), Value::Null, take),
            None => take,
        };
        let pre = vec![v_set(disp, Value::Null), take];
        let mut post = Vec::new();
        if let Some(hook) = drop_hook(function, disp, data) {
            post.push(hook);
        }
        post.push(call("OpFreeRef", disp, data));
        // Back to the TRUE sentinel: the sweep visits the temp again at scope end, and a
        // freed reference that still reads `rec != 0` would run the hook a second time on
        // whatever the allocator has since put in that slot.  On the sentinel both the
        // hook's liveness test and the sweep's free are no-ops.
        post.push(v_set(
            disp,
            Value::Call(data.def_nr("OpNullRefSentinel"), Vec::new()),
        ));
        (pre, post)
    }
}

/// Is `q` a `&` variable whose value owns a droppable the language releases?
pub(crate) fn is_droppable_link(q: u16, function: &Function, data: &Data) -> bool {
    if !matches!(function.tp(q).base(), Type::RefVar(_)) {
        return false;
    }
    match function.tp(q).peel_link().base() {
        Type::Vector(elem, _) => data.drop_cascade_nr(data.collection_def_nr(elem)) != u32::MAX,
        tp @ (Type::Reference(..) | Type::Enum(_, true, _)) => tp
            .heap_def_nr()
            .is_some_and(|d| data.drop_cascade_nr(d) != u32::MAX),
        _ => false,
    }
}

/// Scope-end hook declared by `v`'s type, emitted as a call on `v`.
///
/// > **A drop runs exactly where the value's own `OpFree*` runs — the same binding, the
/// > same scope exit, the same early-exit paths — and never anywhere else.**
///
/// That is the whole design, and phrasing it that way is what makes it small: loft already
/// COMPUTES the fact.  The ownership model decides per binding whether this scope owns the
/// value and whether it dies here, which is what puts an `OpFreeRef` in this list; a
/// returned or borrowed value is already excluded, and the early-`return`, `break` and
/// return-out-of-a-loop paths are already handled here.  So the drop DERIVES from the borrow model
/// rather than sitting beside it: there is one answer to "when does this run", not two that
/// can drift.
///
/// Scope is honest and narrow: a **binding this scope owns**.  A droppable that is a FIELD
/// of another record is released by that record's cascade, which is not this list, so it
/// does not fire — a hook that ran from two different mechanisms would be the drift this
/// design exists to avoid.
///
/// **The free is null-tolerant and a drop is not**, which is the one place "where the free
/// runs" needed sharpening.  `OpFreeRef` on a slot that was never written is a no-op — it
/// checks `rec == 0` and returns — so the emitter has never had to know whether a binding
/// actually holds anything.  A drop is a USER call, and running it on an unwritten slot
/// runs the author's rollback against a record that does not exist:
///
/// ```loft
/// if n > 0 { t = Tx { … } }     // the else path never writes `t`
/// ```
///
/// printed `[drop null]` before the guard.  So the call is wrapped in the same liveness
/// test the free performs internally (`OpConvBoolFromRef` IS `rec != 0`), which makes the
/// rule *where the free runs, on a value that exists*.  The same guard settles the aliasing
/// case for free: a caller-side `__ref_N` return buffer that the callee did not adopt is
/// null here and correctly does not fire, while one that WAS adopted never reaches this
/// branch at all (it takes the `OpFreeRefIfDistinct` pairing above).
pub(super) fn drop_hook(function: &Function, v: u16, data: &Data) -> Option<Value> {
    // @PLN139 — the CASCADE, not the bare hook: for a type that owns droppable members it
    // is the synthesized function that runs the type's own hook and then releases what it
    // owns, and for every other type it IS the bare hook (`Data::drop_cascade_nr`), so a
    // program with no containers is unchanged.
    let nr = match function.tp(v).base() {
        // A record, a struct-enum binding and a COLLECTION each run their own cascade
        // (`Data::release_cascade_nr`).  `@FR-H-Drop` / D-heap-13: a collection a call answers
        // is backed by the callee's return buffer, typed as the bare collection, and
        // `@FR-H-Move` makes `d = mkv()` a move, so its elements are owed a release at the
        // owner's scope end (`Stores::clear_vector_release` carries why the cascade is the
        // collection's own, not the wrapper record's).
        tp @ (Type::Reference(..) | Type::Enum(_, true, _) | Type::Vector(..)) => {
            data.release_cascade_nr(tp)
        }
        // loft#1601, @FR-G-Hold — a keyed collection whose records hold a generator releases
        // their frames through its type's walk; its records run no hook (`@FR-H-Drop-Not`).
        keyed if data.keyed_holds_generator(keyed) => data.def_nr(&data.keyed_frames_name(keyed)),
        _ => return None,
    };
    if nr == u32::MAX {
        return None;
    }
    // D-heap-13 — the cascade runs over the BINDING the buffer delivered to, where there is
    // one.  `@FR-H-Drop` names the owner, and for a collection a call answers that is the
    // author's local: `@FR-H-Move` places the fresh result where it is produced.  It also has
    // to be the local for the release to happen at all on the INTERPRETER, and that is
    // measured: `OpDatabase`'s reuse arm claims a FRESH record in the cleared store there
    // while native re-establishes record 1, so after the callee fills it the caller's buffer
    // variable still names the record it held before the call — empty — and the binding names
    // the delivered one.  On native the two are one address, so the subject changes nothing.
    let subject = match function.tp(v).base() {
        // The collection arm releases through the BINDING and only where there is one: a
        // buffer nobody bound handed its value somewhere that releases it (a field, an
        // argument), and cascading over the buffer as well releases twice — measured on
        // `b.v = mkv()`, which doubles on `--native` where the field's place IS the buffer.
        Type::Vector(_, _) if function.is_self_dropping_buffer(v) || function.is_par_row(v) => v,
        // The holder a function value's answer is lifted into, for an element read out of it: no
        // buffer names that store, so the holder is its owner (loft#2984).
        // @FR-O-Proxy asks free — the hook is that owner's release.
        Type::Vector(_, _)
            if crate::keys::binds_in_arms()
                && function.label(v).starts_with("__lift_")
                && function.proxy_says_owned(v) =>
        {
            v
        }
        // A local a closure captured, bound to a function value's answer: no buffer names that
        // store either, so where the frame releases it (the closure ends with its pass and only
        // borrowed) the hooks are the frame's.
        // @FR-O-Proxy asks free — the hook is that owner's release.
        Type::Vector(_, _)
            if function.is_captured(v)
                && !function.is_argument(v)
                && !function.is_compiler_generated(v)
                && function.proxy_says_owned(v) =>
        {
            v
        }
        Type::Vector(_, _) => delivered_binding(function, v)?,
        _ => v,
    };
    let live = Value::Call(data.def_nr("OpConvBoolFromRef"), vec![Value::Var(subject)]);
    Some(Value::If(
        Box::new(live),
        Box::new(Value::Call(nr, vec![Value::Var(subject)])),
        Box::new(Value::Null),
    ))
}

/// The variable whose scope-end hook `op` is — the guard [`drop_hook`] emits,
/// `if OpConvBoolFromRef(w) <cascade>(w) else null`, whatever the cascade: the type's bare
/// `OpDrop` when no member is droppable, its `OpDropAll` otherwise (`Data::is_drop_function`).
pub(super) fn scope_hook_var(op: &Value, data: &Data) -> Option<u16> {
    let Value::If(cond, then, other) = op.unspan() else {
        return None;
    };
    let (Value::Call(live, largs), Value::Call(hook, hargs), Value::Null) =
        (cond.unspan(), then.unspan(), other.unspan())
    else {
        return None;
    };
    let (Some(Value::Var(w)), Some(Value::Var(x))) = (
        largs.first().map(Value::unspan),
        hargs.first().map(Value::unspan),
    ) else {
        return None;
    };
    // `LOFT_NO_OWN_HOOK_GUARD=1` reads only the `OpDropAll` cascade, as before.
    let cascade_only = crate::env_once!(std::env::var_os("LOFT_NO_OWN_HOOK_GUARD").is_some());
    let hook_ok = if cascade_only {
        data.def(*hook).name().ends_with("_OpDropAll")
    } else {
        data.is_drop_function(*hook)
    };
    (data.def(*live).name() == "OpConvBoolFromRef" && w == x && hook_ok).then_some(*w)
}

/// `@FR-H-Drop` / D-heap-13 — the local a return BUFFER delivered its collection to: the one
/// whose type borrows `buffer` and is a collection itself.  `@FR-H-Move` places a fresh call
/// result where it is produced, so that local is the owner whose scope end the hook belongs to.
///
/// `None` unless there is exactly one.  Two bindings naming one buffer cannot both be the
/// owner `@FR-H-Drop` asks for, and releasing through a guess would double a drop — which
/// `@FR-H-Drop` rules out more firmly than it rules out losing one — so the ambiguous case
/// keeps the buffer as the subject and behaves as it did before.
pub(super) fn delivered_binding(function: &Function, buffer: u16) -> Option<u16> {
    // A hidden RETURN buffer only (`__ref_N`).  A local's own `__vdb_N` backing already
    // releases through itself, and redirecting THAT onto a binding that borrows it releases
    // twice — measured on `d = mkv(); e = d`, the shape D-heap-13 warns is not a control.
    if !function.label(buffer).starts_with("__ref") {
        return None;
    }
    let mut found = None;
    for x in 0..function.count() {
        if x == buffer
            || !matches!(function.tp(x).base(), Type::Vector(_, _))
            || !function.tp(x).depend().contains(&buffer)
        {
            continue;
        }
        if found.is_some() {
            return None;
        }
        found = Some(x);
    }
    found
}

/// Is call buffer `b`'s value one a local of another scope names, so that the elements were
/// released where that scope ended ([`Scopes::unbuilt_capture_release`])?  The buffer's own hook
/// reads the local ([`drop_hook`]), which is written only while its scope runs.
pub(super) fn delivered_elsewhere(
    function: &Function,
    b: u16,
    exited: &std::collections::HashSet<u16>,
) -> bool {
    delivered_binding(function, b).is_some_and(|x| !exited.contains(&x))
}

/// Does rebuilding record local `v` release what the record it displaces held — the snapshot
/// of `Scopes::displaced_drop`, its cascade, then its store?  The one answer for the snapshot
/// and for the frame's holder of an adopted capture, which lets go of the store
/// (`adopted_backing_detach`) exactly when the snapshot takes it: the two disagreeing either
/// leak the store or release it twice.
///
/// A record type with no cascade releases nothing.  A CLOSURE record's rebuild releases the
/// stores its previous run adopted only where every capture has an owner witness, and that is
/// the rebuild PREFIX's to do (`@FR-L-CapRebind`).  A capture with none — a vector,
/// which may be a call buffer the frame rotates and writes again on the next pass — stays the
/// frame's.  So a closure record snapshots only when its cascade has HOOKS to run (a droppable
/// capture's walk, loft#1606).
fn rebuild_releases_displaced(function: &Function, data: &Data, v: u16) -> bool {
    let Some(d) = function.tp(v).base().heap_def_nr() else {
        return false;
    };
    data.drop_cascade_nr(d) != u32::MAX
        && (!function.label(v).starts_with("___clos_") || closure_cascade_has_hooks(data, d))
}

/// Does closure record `d`'s cascade do more than release captured stores — run a hook, walk a
/// droppable capture's elements?  Read off the cascade's body as synthesized, before the scope
/// pass prunes it.
fn closure_cascade_has_hooks(data: &Data, d: u32) -> bool {
    cascade_does_more(data, d, &[])
}

/// [`closure_cascade_has_hooks`], the release of a captured closure not counted: what that one
/// runs is its own record's to say.
pub(crate) fn closure_runs_hooks(data: &Data, d: u32) -> bool {
    cascade_does_more(data, d, &[data.def_nr("OpDropFnRef")])
}

fn cascade_does_more(data: &Data, d: u32, beside: &[u32]) -> bool {
    let cascade = data.drop_cascade_nr(d);
    if cascade == u32::MAX {
        return false;
    }
    let release_only = [
        data.def_nr("OpFreeRef"),
        data.def_nr("OpGetDbRef"),
        data.def_nr("OpConvBoolFromRef"),
        data.def_nr("OpStoreLive"),
    ];
    let mut hooks = false;
    data.body(cascade).code().walk(&mut |n| {
        if let Value::Call(op, _) = n.unspan()
            && !release_only.contains(op)
            && !beside.contains(op)
        {
            hooks = true;
        }
        if matches!(n.unspan(), Value::Loop(_)) {
            hooks = true;
        }
    });
    hooks
}
