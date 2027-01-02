// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-H-Drop` with `@FR-O-Buffer` — does the function's own return buffer hold a value where a
//! drop hook runs on it (loft#2976)?
//!
//! A caller hands its buffer empty: null, or the store of an earlier answer, cleared.  Nothing is
//! in it until this frame builds a record there or a call it hands it to answers it, so a hook run
//! on it before that is a hook on a value nobody made.  What the buffer may hold is followed per
//! path ([`super::State::entry_buffer`]); the finding is `hook-unbuilt`.
//! `LOFT_RECORDS_NO_UNBUILT_HOOK=1` turns it off.
//!
//! And the other side of a buffer, in the caller: the elements a call delivered in one are owed
//! their hooks ([`super::State::owed`]) until a hook runs on that store, and emptying it before
//! loses them.  The finding is `hook-lost`; `LOFT_RECORDS_NO_OWED_HOOK=1` turns it off.
//! The same where a closure's record takes a value over by a place in it (loft#3007), which
//! `LOFT_RECORDS_NO_PLACE_TAKEN=1` turns off, and where a `par` loop's row is only read
//! ([`Run::par_rows_unhooked`], loft#3053).

use super::{LIVE, Pt, Pts, Run, State, Summary};
use crate::data::{Type, Value};
use std::collections::BTreeSet;

/// One way the return buffer may stand on a path reaching here with no value of this frame's in
/// it.  A path on which it is built, or that is not followed, adds none.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) enum Unbuilt {
    /// Nothing was put in it since the caller handed it over.
    Nothing,
    /// It was handed to a call that may have answered another store, and the answer is this
    /// variable: it holds a value exactly where the variable names it.  `u16::MAX` until the
    /// answer is bound.
    UnlessAnswer(u16),
}

impl Run<'_> {
    /// The return buffer's variable, where its type runs a hook at its release.
    pub(super) fn hooked_buffer(&self) -> Option<u16> {
        if !self.data.any_drop_hook()
            || !super::lease_on()
            || crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_UNBUILT_HOOK").is_some())
        {
            return None;
        }
        let def = self.data.def(self.d_nr);
        let def_body = self.data.body(self.d_nr);
        let a = def.hidden_return_buffer_attr()?;
        let v = def_body.variables.var(def.attributes[a].var_name());
        // A cleared collection holds no element, so its cascade runs no hook.
        (v != u16::MAX
            && matches!(
                def_body.variables.tp(v).base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            )
            && self.data.release_cascade_nr(def_body.variables.tp(v)) != u32::MAX)
            .then_some(v)
    }

    fn names_buffer(&self, st: &State, arg: Option<&Value>) -> bool {
        let Some(buf) = self.buffer else {
            return false;
        };
        matches!(arg.map(Value::unspan), Some(Value::Var(x))
            if Self::pts(st, *x).contains(&Pt::Param(buf)))
    }

    /// An op that writes a record into the buffer builds it.
    pub(super) fn buffer_written(&self, d: u32, args: &[Value], st: &mut State) {
        if st.entry_buffer.is_empty() {
            return;
        }
        let name = self.data.def(d).name();
        let into = if d == self.ops.copy_record {
            args.get(1)
        } else if d == self.ops.database || name.starts_with("OpSet") {
            args.first()
        } else {
            None
        };
        if self.names_buffer(st, into) {
            st.entry_buffer.clear();
        }
    }

    /// A call the buffer is handed to: built where the callee answers it, on some paths only
    /// where it may answer another store, and as it was where it never answers it.
    pub(super) fn buffer_handed(&self, summary: Summary, args: &[Value], st: &mut State) {
        if st.entry_buffer.is_empty() {
            return;
        }
        let Some(i) = (0..args.len()).find(|&i| self.names_buffer(st, args.get(i))) else {
            return;
        };
        match summary {
            Summary::Fresh => {}
            Summary::Join(j) if usize::from(j) == i => {
                st.entry_buffer = [Unbuilt::UnlessAnswer(u16::MAX)].into();
            }
            _ => st.entry_buffer.clear(),
        }
    }

    /// `x` is bound: to the answer of the call the buffer was just handed to, or to a value that
    /// ends what an earlier answer in `x` said.
    pub(super) fn buffer_answer_bound(st: &mut State, x: u16) {
        if st.entry_buffer.is_empty() {
            return;
        }
        st.entry_buffer.remove(&Unbuilt::UnlessAnswer(x));
        if st.entry_buffer.remove(&Unbuilt::UnlessAnswer(u16::MAX)) {
            st.entry_buffer.insert(Unbuilt::UnlessAnswer(x));
        }
    }

    /// What a drop hook on `v` says of the return buffer: it runs on an answer that was built
    /// ([`Self::hook_on_unbuilt`]), and a vector's elements there are released by it.
    pub(super) fn hook_on_buffer(&mut self, d: u32, v: u16, unless: &[u16], st: &mut State) {
        self.hook_on_unbuilt(d, v, unless, st);
        if self
            .vector_buffer
            .is_some_and(|b| Self::pts(st, v).contains(&Pt::Param(b)))
        {
            st.held = None;
        }
    }

    /// A drop hook on `v`, run only where `v` is none of the stores `unless` names.
    fn hook_on_unbuilt(&mut self, d: u32, v: u16, unless: &[u16], st: &State) {
        let Some(buf) = self.buffer else {
            return;
        };
        if !Self::pts(st, v).contains(&Pt::Param(buf)) {
            return;
        }
        let only_buffer: BTreeSet<Pt> = [Pt::Param(buf)].into();
        let spared = unless.iter().any(|w| Self::pts(st, *w) == only_buffer);
        let faulty = st.entry_buffer.iter().any(|u| match u {
            Unbuilt::Nothing => !spared,
            Unbuilt::UnlessAnswer(r) => unless.contains(r),
        });
        if !faulty {
            return;
        }
        let name = self.var_name(v);
        self.find(
            "hook-unbuilt",
            u32::MAX,
            format!(
                "{} runs its drop hook on `{name}`, the caller's return buffer, on a path where \
                 no value was built in it",
                self.data.def(d).name()
            ),
        );
    }
    /// Is `node` a release's hook as the scope pass writes it, `if <b is live> <hook b>`?
    pub(super) fn is_guarded_hook(&self, node: &Value) -> bool {
        let Value::If(cond, hook, other) = node.unspan() else {
            return false;
        };
        matches!((cond.unspan(), hook.unspan(), other.unspan()),
            (Value::Call(test, on), Value::Call(run, of), Value::Null)
                if self.data.def(*test).name() == "OpConvBoolFromRef"
                    && self.data.is_drop_function(*run)
                    && Self::first_var(on, 0).is_some()
                    && Self::first_var(on, 0) == Self::first_var(of, 0))
    }

    /// `@FR-H-Drop` (loft#3053) — a `par` loop's row that owns its value is released at the end of
    /// its round, or hands the release on.  One the body only reads, on every path, loses its hook:
    /// the queue frees the row's store bare.  `LOFT_RECORDS_NO_PAR_ROW_OWED=1` turns it off.
    pub(super) fn par_rows_unhooked(&mut self, body: &Value) {
        if !self.elements_owed_on()
            || crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_PAR_ROW_OWED").is_some())
        {
            return;
        }
        let function = &self.data.body(self.d_nr).variables;
        let rows = crate::scopes::droppable_par_rows(body, function, self.data);
        if rows.is_empty() {
            return;
        }
        let mut released = BTreeSet::new();
        self.released_or_handed_on(body, &mut released);
        for v in rows {
            if released.contains(&v) {
                continue;
            }
            let name = self.var_name(v);
            self.find(
                "hook-lost",
                u32::MAX,
                format!(
                    "`{name}`, a row of a `par` loop, is only read: its drop hook never runs, for \
                     the loop's end frees the row and runs none"
                ),
            );
        }
    }

    /// The locals whose hook `n` runs, or whose value it hands on: a copy, an append, a store into a
    /// slot, or the local itself as a value (a bind, an answer).  A local handed to any other call
    /// is read there and stays its holder's.
    fn released_or_handed_on(&self, n: &Value, out: &mut BTreeSet<u16>) {
        match n.unspan() {
            Value::Var(v) => {
                out.insert(*v);
            }
            Value::Call(d, args) => {
                let moves = match self.data.def(*d).name() {
                    "OpCopyRecord" | "OpCoroutineAdopt" => Some(0),
                    "OpAppendVector" | "OpAdoptVector" | "OpSetChildRec" => Some(1),
                    "OpSetDbRef" => Some(2),
                    _ => self.data.is_drop_function(*d).then_some(0),
                };
                for (i, a) in args.iter().enumerate() {
                    if moves == Some(i) || !matches!(a.unspan(), Value::Var(_)) {
                        self.released_or_handed_on(a, out);
                    }
                }
            }
            other => other.for_each_child(&mut |c| self.released_or_handed_on(c, out)),
        }
    }

    fn elements_owed_on(&self) -> bool {
        self.data.any_drop_hook()
            && super::lease_on()
            && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_OWED_HOOK").is_some())
    }

    /// `@FR-H-Drop` — the clear a scope end puts behind a vector's hooks finds nothing owed: a
    /// hook run on another buffer than the one the elements are in is lost here (loft#2977), and so
    /// is a literal's, emptied behind the hook of another literal's backing (loft#2982).  A
    /// clear the program wrote runs no hook by rule (`@FR-H-Drop-Not`), and stands behind none.
    pub(super) fn emptied_at_scope_end(&mut self, d: u32, args: &[Value], st: &State) {
        if !std::mem::take(&mut self.after_hook)
            || !self.elements_owed_on()
            || self.data.def(d).name() != "OpClearVector"
        {
            return;
        }
        let Some(v) = Self::first_var(args, 0) else {
            return;
        };
        if Self::stores_of(&Self::pts(st, v))
            .iter()
            .any(|k| st.owed.contains(k) || Self::holds_unhooked(st, *k))
        {
            let name = self.var_name(v);
            self.find(
                "hook-lost",
                u32::MAX,
                format!(
                    "`{name}` is emptied at its scope's end behind a hook that ran on another \
                     buffer: its elements' drop hooks never run"
                ),
            );
        }
    }

    /// Call `d` answers `answer`: a vector of droppables in the return buffer it was handed is
    /// owed its elements' hooks from here on.  A buffer handed over while an earlier answer is
    /// still owed them loses those hooks, because the callee empties it and emptying runs none.
    pub(super) fn buffer_refilled(&mut self, d: u32, args: &[Value], answer: &Pts, st: &mut State) {
        if !self.elements_owed_on() {
            return;
        }
        let def = self.data.def(d);
        let Some(a) = def.hidden_return_buffer_attr() else {
            return;
        };
        let tp = def.attributes[a].typedef.clone();
        if !matches!(tp.base(), Type::Vector(_, _)) || self.data.release_cascade_nr(&tp) == u32::MAX
        {
            return;
        }
        let Some(b) = Self::first_var(args, a) else {
            return;
        };
        for k in Self::stores_of(&Self::pts(st, b)) {
            if !answer.contains(&Pt::Store(k)) || st.owed.insert(k) {
                continue;
            }
            let name = self.var_name(b);
            self.find(
                "hook-lost",
                u32::MAX,
                format!(
                    "{} is handed `{name}` while it holds elements of an earlier answer, and \
                     empties it: their drop hooks never run",
                    self.data.def(d).name()
                ),
            );
        }
    }

    /// `@FR-L-CapOne` — `OpSetDbRef(record, off, q)` into a slot the record's cascade frees: the
    /// record takes over the store `q` names, and runs the hooks of `q`'s type.  Where the
    /// store was made for a value `q` is a place in, the hooks outside `q` never run (loft#3007),
    /// and where another slot of the build took the same store, the cascade frees it twice.
    pub(super) fn place_taken(&mut self, args: &[Value], held: &Pts) {
        if crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_PLACE_TAKEN").is_some()) {
            return;
        }
        let function = &self.data.body(self.d_nr).variables;
        let held: Vec<Pt> = held.iter().copied().collect();
        let (Some(w), Some(q), &[Pt::Store(k)]) = (
            Self::first_var(args, 0),
            Self::first_var(args, 2),
            held.as_slice(),
        ) else {
            return;
        };
        let (Some(at), Type::Reference(place, _)) =
            (Self::const_offset(args.get(1)), function.tp(q).base())
        else {
            return;
        };
        let Type::Reference(record, _) = function.tp(w).base() else {
            return;
        };
        if !self.is_closure_record(w) {
            return;
        }
        let frees = self.type_cascade_frees(*record).contains(&at);
        // `@FR-L-CapFields` — each closure field of a struct has its own record, which ends when
        // the field takes another closure: a store it releases is held by no other field.
        if let Some(&(h, field)) = self.hosted_in.get(&w) {
            let shared = self
                .fields_took
                .iter()
                .any(|&(o, f, s, ends)| o == h && f != field && s == k && (ends || frees));
            self.fields_took.push((h, field, k, frees));
            if shared {
                let detail = format!(
                    "the closures in two fields of `{}` hold one store, and the closure in one \
                     releases it while the other may still read it",
                    self.var_name(h)
                );
                // The struct may leave with both: the read is then the caller's.
                self.caller_contract_found.insert(super::Finding {
                    kind: "use-after-end",
                    site: k.site,
                    detail: detail.clone(),
                });
                self.find("use-after-end", k.site, detail);
            }
        }
        if !frees {
            return;
        }
        // One build writes its slots in order, each once.
        if self.taken.0 != w || self.taken.1.last().is_some_and(|&(o, _)| o >= at) {
            self.taken = (w, Vec::new());
        }
        let twice = self.taken.1.iter().find(|(_, t)| *t == k).copied();
        self.taken.1.push((at, k));
        if let Some((first, _)) = twice {
            let record = self.var_name(w);
            let detail = format!(
                "the record `{record}` takes one store over in two of its capture slots \
                 (offsets {first} and {at}), and releases it through each"
            );
            // The release may be the caller's, where the closure leaves: no graph of this
            // function follows it.
            self.caller_contract_found.insert(super::Finding {
                kind: "double-end",
                site: k.site,
                detail: detail.clone(),
            });
            self.find("double-end", k.site, detail);
        }
        if !self.data.any_drop_hook() {
            return;
        }
        let made: BTreeSet<u32> = self
            .sites
            .get(k.site as usize)
            .into_iter()
            .flat_map(|s| &s.holders)
            // @FR-O-Proxy asks oracle — which holder is the value and not a place in it.
            .filter(|&&h| h < function.count() && function.tp(h).depend().is_empty())
            .filter_map(|&h| match function.tp(h).base() {
                Type::Reference(d, _) => Some(*d),
                _ => None,
            })
            .collect();
        let [value] = made.iter().copied().collect::<Vec<_>>()[..] else {
            return;
        };
        if self.has_hook_outside(value, *place) {
            let (record, name) = (self.var_name(w), self.var_name(q));
            self.find(
                "hook-lost",
                k.site,
                format!(
                    "the record `{record}` releases a value through its capture `{name}`, a place \
                     in it: the drop hooks outside `{name}` never run"
                ),
            );
        }
    }

    /// Does a value of type `d` have a drop hook that releasing the `place` in it does not run?
    fn has_hook_outside(&self, mut d: u32, place: u32) -> bool {
        let mut seen = BTreeSet::new();
        while d != place && seen.insert(d) {
            if self.data.drop_hook_nr(d) != u32::MAX {
                return true;
            }
            let hooked: Vec<&Type> = self
                .data
                .def(d)
                .attributes()
                .iter()
                .map(|a| &a.typedef)
                .filter(|t| self.data.type_owns_droppable_anywhere(t))
                .collect();
            match hooked.as_slice() {
                [] => return false,
                [one] if let Type::Reference(inner, _) = one.base() => d = *inner,
                _ => return true,
            }
        }
        false
    }

    /// Is store `k` live with a value no hook has run on and nothing took?
    fn holds_unhooked(st: &State, k: super::SKey) -> bool {
        st.stores.get(&k).is_some_and(|i| i.has(LIVE))
            && !st.dropped.contains(&k)
            && !st.placeholders.contains(&k)
            && !st.dropped_unless.iter().any(|(h, _)| *h == k)
    }

    /// `@FR-H-Drop` — `x`'s record store is emptied or minted anew for its next value while it
    /// holds one no hook has run on and nothing took: that value's hook never runs (loft#2985).  A
    /// record placed inside a host's store is the host's to release.
    pub(super) fn record_emptied(&mut self, d: u32, args: &[Value], st: &State) {
        if d != self.ops.database && self.data.def(d).name() != "OpClear"
            || !self.elements_owed_on()
        {
            return;
        }
        let Some(x) = Self::first_var(args, 0) else {
            return;
        };
        let tp = self.data.body(self.d_nr).variables.tp(x);
        // What a closure's record releases is its captures' question (`@FR-L-CapOwn`).
        let record = match tp.base() {
            Type::Reference(t, _) | Type::Enum(t, true, _) => *t,
            _ => return,
        };
        if self.data.release_cascade_nr(tp) == u32::MAX
            || self.data.def(record).label().starts_with("__closure_")
            || st.placed.iter().any(|(r, _)| *r == x)
        {
            return;
        }
        let owed = Self::stores_of(&Self::pts(st, x))
            .into_iter()
            .any(|k| Self::holds_unhooked(st, k));
        if owed {
            let name = self.var_name(x);
            self.find(
                "hook-lost",
                u32::MAX,
                format!(
                    "`{name}` is emptied for its next value while it holds one whose drop hook has \
                     not run: it never runs"
                ),
            );
        }
    }

    /// `@FR-H-Drop` — a whole record written over the one a `&` variable names
    /// (`OpCopyRecord(v, q)`) replaces a value its owner still held: the old one is copied out
    /// first (`OpCopyRecord(q, __disp_N)`), for its hook, or the hook never runs (loft#3004).  A
    /// variable that names nothing has nothing to set aside, so one path that does is enough.
    /// `LOFT_RECORDS_NO_WRITTEN_OVER=1` turns it off.
    pub(super) fn written_over(&mut self, d: u32, args: &[Value], st: &mut State) {
        if !self.elements_owed_on() || self.data.is_drop_function(self.d_nr) {
            return;
        }
        let vars = &self.data.body(self.d_nr).variables;
        let link = |a: Option<&Value>| match a.map(Value::unspan) {
            Some(Value::Var(q)) if matches!(vars.tp(*q).base(), Type::RefVar(_)) => Some(*q),
            _ => None,
        };
        if (d == self.ops.copy_record || self.data.is_drop_function(d))
            && let Some(q) = link(args.first())
        {
            st.set_aside.insert(q);
        }
        if d != self.ops.copy_record {
            return;
        }
        let Some(q) = link(args.get(1)) else {
            return;
        };
        let nothing_there = st.installed.remove(&q);
        if st.set_aside.remove(&q)
            || nothing_there
            || link(args.first()) == Some(q)
            || crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_WRITTEN_OVER").is_some())
        {
            return;
        }
        let Type::RefVar(inner) = vars.tp(q).base() else {
            return;
        };
        if matches!(inner.base(), Type::Reference(_, _) | Type::Enum(_, true, _))
            && self.data.release_cascade_nr(inner) != u32::MAX
        {
            let name = self.var_name(q);
            self.find(
                "hook-lost",
                u32::MAX,
                format!(
                    "a value is written over the one `{name}` names, which was not set aside: \
                     the drop hook of the one it replaces never runs"
                ),
            );
        }
    }

    /// The return buffer's variable, where it is a vector whose elements run a hook.
    pub(super) fn hooked_vector_buffer(&self) -> Option<u16> {
        if !self.elements_owed_on() {
            return None;
        }
        let def = self.data.def(self.d_nr);
        let def_body = self.data.body(self.d_nr);
        let a = def.hidden_return_buffer_attr()?;
        let v = def_body.variables.var(def.attributes[a].var_name());
        (v != u16::MAX
            && matches!(def_body.variables.tp(v).base(), Type::Vector(_, _))
            && self.data.release_cascade_nr(def_body.variables.tp(v)) != u32::MAX)
            .then_some(v)
    }

    fn names_vector_buffer(&self, st: &State, arg: Option<&Value>) -> bool {
        let Some(buf) = self.vector_buffer else {
            return false;
        };
        matches!(arg.map(Value::unspan), Some(Value::Var(x))
            if Self::pts(st, *x).contains(&Pt::Param(buf)))
    }

    /// The operator `d` puts droppables in the function's own vector buffer, or takes them out.
    pub(super) fn buffer_held(&self, d: u32, args: &[Value], st: &mut State) {
        if self.vector_buffer.is_none() {
            return;
        }
        let into = self.names_vector_buffer(st, args.first());
        match self.data.def(d).name() {
            "OpFinishRecord" | "OpAdoptVector" | "OpReplaceVector" if into => {
                st.held = self.vector_buffer
            }
            // An append takes the source's elements along (`@FR-H-Move`).
            "OpAppendVector" if into => st.held = self.vector_buffer,
            "OpAppendVector" if self.names_vector_buffer(st, args.get(1)) => st.held = None,
            "OpClearVector" if into => st.held = None,
            _ => {}
        }
    }

    /// `@FR-H-Drop` at a `return` — `op`, with `next` behind it, empties the function's own buffer
    /// and copies the answer in (`clear; append`, or a replace) while elements this frame put
    /// there are still in it: no hook runs on them again (loft#2978).  The author's own `clear()`
    /// (`@FR-H-Drop-Not`) runs no hook by rule.
    pub(super) fn delivered_over(&mut self, op: &Value, next: Option<&Value>, st: &State) {
        if st.held.is_none() {
            return;
        }
        // A clear with a place in the source is the author's.
        let Value::Call(d, args) = op else {
            return;
        };
        let answer = match self.data.def(*d).name() {
            "OpReplaceVector" => args.get(1),
            "OpClearVector" => match next.map(Value::unspan) {
                Some(Value::Call(copy, from))
                    if matches!(
                        self.data.def(*copy).name(),
                        "OpAppendVector" | "OpAdoptVector"
                    ) && self.names_vector_buffer(st, from.first()) =>
                {
                    from.get(1)
                }
                _ => None,
            },
            _ => None,
        };
        // Copied over itself, the buffer keeps what it holds.
        if answer.is_none()
            || !self.names_vector_buffer(st, args.first())
            || self.names_vector_buffer(st, answer)
        {
            return;
        }
        self.find(
            "hook-lost",
            u32::MAX,
            "the return buffer is emptied for another answer while it holds elements this \
             function put there: their drop hooks never run"
                .to_string(),
        );
    }

    /// `@FR-F-Ret`, `@FR-O-Buffer` — `op` empties a vector and `next` appends to it what is built
    /// from it: the build reads it empty (loft#2981).  A local that stands in the return buffer is
    /// read as it stands, so the answer is built ahead of the clear.  The author's own `clear()`
    /// is a statement of its own, with a line mark behind it.
    /// `LOFT_RECORDS_NO_READ_EMPTIED=1` reports none.
    pub(super) fn read_emptied(&mut self, op: &Value, next: Option<&Value>, st: &State) {
        let Value::Call(d, args) = op.unspan() else {
            return;
        };
        let Some(Value::Call(copy, from)) = next.map(Value::unspan) else {
            return;
        };
        if self.data.def(*d).name() != "OpClearVector"
            || self.data.def(*copy).name() != "OpAppendVector"
            || crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_READ_EMPTIED").is_some())
        {
            return;
        }
        let Some(target) = Self::first_var(args, 0) else {
            return;
        };
        let Some(build) = from.get(1) else {
            return;
        };
        // A bare name is copied whole, which `delivered_over` asks about.
        if Self::first_var(from, 0) != Some(target) || matches!(build.unspan(), Value::Var(_)) {
            return;
        }
        let into = Self::pts(st, target);
        let reads = build.any_node(&mut |n| {
            matches!(n, Value::Var(x) if st.vars.get(x).is_some_and(|pts| {
                pts.intersection(&into)
                    .any(|p| !matches!(p, Pt::Null | Pt::Unknown))
            }))
        });
        if reads {
            let name = self.var_name(target);
            self.find(
                "read-emptied",
                u32::MAX,
                format!("`{name}` is emptied for an answer whose build reads it: it is read empty"),
            );
        }
    }

    /// `@FR-L-CapWrite`, `@FR-L-CapOwn` — `d` writes a number at `off` of a closure's record, where
    /// the record keeps the pointer to a captured store that its cascade frees: the release finds
    /// no store there, and the one it was made for is left behind (loft#3328).
    /// `LOFT_RECORDS_NO_POINTER_OVERWRITTEN=1` reports none.
    pub(super) fn pointer_overwritten(&mut self, d: u32, args: &[Value]) {
        let name = self.data.def(d).name();
        if !name.starts_with("OpSet") || name == "OpSetDbRef" {
            return;
        }
        let (Some(Value::Var(w)), Some(off)) = (
            args.first().map(Value::unspan),
            Self::const_offset(args.get(1)),
        ) else {
            return;
        };
        let Type::Reference(record, _) = self.data.body(self.d_nr).variables.tp(*w).base() else {
            return;
        };
        if !self.data.def(*record).label().starts_with("__closure_")
            || !self.type_cascade_frees(*record).contains(&off)
            || crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_POINTER_OVERWRITTEN").is_some())
        {
            return;
        }
        let detail = format!(
            "a number is written over the pointer `{}` keeps to a captured store: the release of \
             the closure no longer finds that store",
            self.var_name(*w)
        );
        self.find("leak", u32::MAX, detail);
    }

    /// `@FR-O-Buffer` — call `d` fills the vector buffer it is handed.  Handed null it has none to
    /// fill, and answers an empty vector whatever it built (loft#2977).
    /// `LOFT_RECORDS_NO_NULL_BUFFER=1` reports none.
    pub(super) fn handed_no_buffer(&mut self, d: u32, args: &[Value], st: &State) {
        let def = self.data.def(d);
        let Some(a) = def.hidden_return_buffer_attr() else {
            return;
        };
        if !matches!(def.attributes[a].typedef.base(), Type::Vector(_, _))
            || crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_NULL_BUFFER").is_some())
        {
            return;
        }
        let Some(b) = Self::first_var(args, a) else {
            return;
        };
        // A buffer of this frame's: the function's own is the caller's to hand over.
        if !st.vars.get(&b).is_some_and(|p| {
            p.contains(&Pt::Null) && p.iter().all(|q| matches!(q, Pt::Null | Pt::Store(_)))
        }) {
            return;
        }
        let name = self.var_name(b);
        self.find(
            "null-buffer",
            u32::MAX,
            format!(
                "{} is handed `{name}`, which may be null here: it then has no buffer to fill, and \
                 answers an empty vector",
                self.data.def(d).name()
            ),
        );
    }
}

/// [`State::held`] on a side of a join, where the buffer was not found null on it: a null buffer
/// holds nothing.
pub(super) fn held_on(st: &State) -> Option<u16> {
    st.held
        .filter(|b| st.vars.get(b).is_some_and(|p| p.contains(&Pt::Param(*b))))
}
