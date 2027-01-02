// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! Evaluating a statement: an expression's value and the stores it names, an assignment's binds
//! and the stores it displaces, the brackets that protect a call's arguments, statement sequences
//! and loops, and a call's arguments.

use super::*;

impl Run<'_> {
    /// Run `v` from `st`: the state it ends in and its value; `None` when no path falls
    /// through (a `break`, `continue` or `return`).
    pub(super) fn eval(&mut self, v: &Value, st: State) -> Option<(State, Val)> {
        let mut out = self.eval_node(v, st);
        // A span's node runs through `eval` again (`eval_node`), which applies what follows.
        if matches!(v, Value::Span(..)) {
            return out;
        }
        if let (Value::Call(_, args) | Value::CallRef(_, args) | Value::Tuple(args), Some((s, _))) =
            (v, &mut out)
        {
            self.shapes_args_done(s, args);
        }
        // A node whose value the graphs do not follow leaves their value register unknown,
        // not the value of the last node inside it (`shapes.rs`, `RESULT`).
        // A tuple member read answers the member's value; a put binds the member.
        match v {
            Value::TupleGet(t, i) => {
                let (t, i) = (*t, *i);
                return out.map(|(mut s, val)| {
                    self.shapes_value(&mut s, |run, g| {
                        vec![run.operand(g, &Value::TupleGet(t, i))]
                    });
                    (s, val)
                });
            }
            Value::TuplePut(t, i, _) => {
                let (t, i) = (*t, *i);
                return out.map(|(mut s, val)| {
                    self.shapes_tuple_put(&mut s, t, i);
                    self.shapes_value(&mut s, |_, _| vec![super::shapes::Tgt::Unknown]);
                    (s, val)
                });
            }
            _ => {}
        }
        if matches!(
            v,
            Value::CallRef(..)
                | Value::Tuple(..)
                | Value::Loop(..)
                | Value::Yield(..)
                | Value::Iter(..)
                | Value::Drop(..)
        ) {
            return out.map(|(mut s, val)| {
                self.shapes_value(&mut s, |_, _| vec![super::shapes::Tgt::Unknown]);
                (s, val)
            });
        }
        out
    }

    /// loft#2884, `@FR-L-CapOwn` — an assignment's capturing write into a fn field builds the
    /// new closure record in the field's own slot (`___clos_N = OpChildRec(…)`), over the record
    /// the field held.  That record is released by its cascade, bound first as `___oldrec_N`
    /// (`parser::closures`); a rebuild with no such bind leaves whatever the record owned —
    /// built by another call, or another lambda — with no release.
    ///
    /// And `@FR-H-FreeTwice`: the build's release of the store a slot displaces
    /// (`OpFreeRefIfDistinct(OpGetDbRef(…, off), p)`) where the capture is a PARAMETER `p` frees
    /// what that slot held on an earlier call — the caller's store then, which the caller
    /// still names (`scopes::capture_adoption` strips that release).
    fn field_write_releases_displaced(&mut self, ops: &[Value]) {
        let function = self.data.body(self.d_nr).variables();
        let (free_if, get_dbref) = (
            self.data.def_nr("OpFreeRefIfDistinct"),
            self.data.def_nr("OpGetDbRef"),
        );
        for op in ops {
            let Value::If(_, then, _) = op.unspan() else {
                continue;
            };
            let first = match then.unspan() {
                Value::Insert(xs) => xs.first().map_or(&Value::Null, Value::unspan),
                t => t,
            };
            if let Value::Call(d, args) = first
                && *d == free_if
                && let [held, fill] = args.as_slice()
                && matches!(held.unspan(), Value::Call(g, _) if *g == get_dbref)
                && let Value::Var(p) = fill.unspan()
                && function.is_argument(*p)
            {
                let name = self.var_name(*p);
                self.find(
                    "wrong-end",
                    u32::MAX,
                    format!(
                        "the fn field write that captures parameter `{name}` frees what its slot \
                         held: on the call that wrote it, that was the caller's store"
                    ),
                );
            }
        }
        let mut bound = false;
        for op in ops {
            let Value::Set(x, rhs) = op.unspan() else {
                continue;
            };
            let name = function.name(*x);
            if name.starts_with("___oldrec") {
                bound = true;
            } else if name.starts_with("___clos_")
                && matches!(rhs.unspan(), Value::Call(d, _) if self.data.def(*d).name() == "OpChildRec")
            {
                if !bound {
                    let name = self.var_name(*x);
                    self.find(
                        "leak",
                        u32::MAX,
                        format!(
                            "the fn field write that builds `{name}` replaces the closure record \
                             the field held without its release: what that record owned is \
                             never freed"
                        ),
                    );
                }
                return;
            }
        }
    }

    /// `@FR-L-CapOwn` — a closure build's release of the store its record's slot held
    /// (`OpFreeRefIfDistinct(OpGetDbRef(w, off), x)`, the rebuild prefix) reads that slot as a
    /// pointer, so the slot must hold one: a capture the record SHARES (a `Reference` with the
    /// share marker, the 12-byte `DbRef` the layout gives it).  A capture held INLINE has no
    /// store in it, and the release frees whatever its bytes spell — the struct-enum capture
    /// copied in while its local's store was released through the slot (P17-D3).
    fn release_through_inline_slot(&mut self, ops: &[Value]) {
        let function = self.data.body(self.d_nr).variables();
        let (free_if, get_dbref) = (
            self.data.def_nr("OpFreeRefIfDistinct"),
            self.data.def_nr("OpGetDbRef"),
        );
        let mut found = Vec::new();
        for op in ops {
            let Value::If(_, then, _) = op.unspan() else {
                continue;
            };
            let first = match then.unspan() {
                Value::Insert(xs) => xs.first().map_or(&Value::Null, Value::unspan),
                t => t,
            };
            let Value::Call(d, args) = first else {
                continue;
            };
            let [held, fill] = args.as_slice() else {
                continue;
            };
            if *d != free_if {
                continue;
            }
            let (Value::Call(g, slot), Value::Var(x)) = (held.unspan(), fill.unspan()) else {
                continue;
            };
            let Some(Value::Var(w)) = slot.first().map(Value::unspan) else {
                continue;
            };
            if *g != get_dbref || *w >= function.count() || *x >= function.count() {
                continue;
            }
            let crate::data::Type::Reference(rec, _) = function.tp(*w).base() else {
                continue;
            };
            let name = function.name(*x).to_string();
            let attr = crate::scopes::capture_slot(self.data, function, *rec, &name);
            if attr == usize::MAX {
                continue;
            }
            let held_as_pointer = matches!(self.data.attr_type(*rec, attr).base(), crate::data::Type::Reference(_, deps) if !deps.is_empty());
            if !held_as_pointer {
                found.push(name);
            }
        }
        for name in found {
            let detail = format!(
                "the closure build releases the store its record's slot for `{name}` held, but \
                 that slot holds `{name}` inline: it names no store"
            );
            self.inline_slot_found.insert(Finding {
                kind: "wrong-end",
                site: u32::MAX,
                detail: detail.clone(),
            });
            self.find("wrong-end", u32::MAX, detail);
        }
    }

    /// [`Self::eval`]'s one step per IR shape.
    #[expect(
        clippy::too_many_lines,
        reason = "one arm per IR shape the records follow"
    )]
    #[expect(
        clippy::many_single_char_names,
        reason = "one arm per Value variant, each binding its fields by the IR's own short names"
    )]
    fn eval_node(&mut self, v: &Value, st: State) -> Option<(State, Val)> {
        self.steps += 1;
        if self.steps > STEP_BUDGET {
            self.imprecise = true;
            return None;
        }
        if let Value::Line(n) = v {
            self.line = *n;
        }
        let ret_temp = self.answers_into.take();
        if matches!(v, Value::Span(..) | Value::Block(..) | Value::Insert(..)) {
            self.answers_into = ret_temp;
        }
        if let Value::Block(b) = v
            && b.name.starts_with("fn_ref_with_closure")
        {
            self.release_through_inline_slot(&b.operators);
        }
        match v {
            Value::Span(b) => self.eval(&b.1, st),
            Value::Block(b) if b.name == "walk switch" => {
                self.in_walk_switch += 1;
                let out = self.seq(&b.operators, st);
                self.in_walk_switch -= 1;
                out
            }
            Value::Block(b)
                if matches!(
                    b.name,
                    "fn_ref_field_reset" | "fn_ref_field_set" | crate::parser::FN_FIELD_REPLACE
                ) =>
            {
                if b.name == crate::parser::FN_FIELD_REPLACE {
                    self.field_write_releases_displaced(&b.operators);
                }
                self.in_field_reset += 1;
                let out = self.seq(&b.operators, st);
                self.in_field_reset -= 1;
                out
            }
            // @C180 (`capture_takeover`) — the release of an owner a closure may have taken over:
            // freed here, or handed to the record that outlives it; either way it leaves this
            // frame's hands.  Before a loop's re-mint the owner keeps its store or is reset to a
            // fresh one, and at a pass's end it keeps its store, emptied, or is reset where a
            // closure took it ("capture takeover clear"): nothing this frame holds changes.
            // `LOFT_RECORDS_NO_TAKEOVER=1` reads each as the ops it is.
            Value::Block(b)
                if matches!(
                    b.name,
                    "capture takeover" | "capture takeover mint" | "capture takeover clear"
                ) && !crate::env_once!(
                    std::env::var_os("LOFT_RECORDS_NO_TAKEOVER").is_some()
                ) =>
            {
                let mut s = st;
                // The release arm is the free, or the owner's drop hook then the free (a taken
                // store whose hooks the closure runs, "owner release"): the free is last, and may
                // stand with the reset of its name behind it ("release and reset").
                if b.name == "capture takeover"
                    && let Some(Value::If(_, _, release)) = b.operators.last().map(Value::unspan)
                    && let free = match release.unspan() {
                        Value::Block(r) if r.name == "owner release" => {
                            r.operators.last().map_or(&Value::Null, Value::unspan)
                        }
                        f => f,
                    }
                    && let free = match free {
                        Value::Block(r) if r.name == "release and reset" => {
                            r.operators.first().map_or(&Value::Null, Value::unspan)
                        }
                        f => f,
                    }
                    && let Value::Call(_, a) = free.unspan()
                    && let Some(Value::Var(o)) = a.first().map(Value::unspan)
                {
                    if self.takers_gone(&s, *o, &b.operators) {
                        return self.eval(release, s);
                    }
                    let v = Self::read(&s, *o);
                    Self::hand_on_var(&mut s, Some(*o), &v);
                }
                Some((s, Val::null()))
            }
            // @PLN239 P5 S4 (`capture_takeover::escape_moves`) — a static escape move: the
            // closure's owner slot takes the owner's store, then the owner lets it go with a
            // null.  The store leaves this frame's hands to the closure record, as the take-over
            // above hands it on; the ops then run as they are.
            Value::Block(b) if b.name == crate::capture_takeover::ESCAPE_MOVE => {
                let mut s = st;
                // Read as a hand-over only where the block does one: its first statement copies
                // a closure's capture slot into that closure's owner slot.  A block without it
                // is read as the ops it is, so a move that lost its hand-over is still caught.
                let names = |n: &Value, op: &str| {
                    matches!(n.unspan(), Value::Call(d, _)
                    if self.data.def(*d).name() == op)
                };
                let hands_over = b.operators.first().is_some_and(|op| {
                    matches!(op.unspan(), Value::Call(d, a)
                        if self.data.def(*d).name() == "OpSetDbRef"
                            && a.len() == 3
                            && names(&a[0], "OpFnRefClosure")
                            && names(&a[2], "OpGetDbRef"))
                });
                if hands_over && let Some(Value::Set(o, _)) = b.operators.last().map(Value::unspan)
                {
                    let v = Self::read(&s, *o);
                    Self::hand_on_var(&mut s, Some(*o), &v);
                    self.escape_moved.insert(*o);
                }
                self.seq(&b.operators, s)
            }
            // `@FR-H-RefHome` — a home gets null: its references go to null with it.
            Value::Block(b) if b.name == crate::parser::Parser::HOME_REMOVE => {
                let home = b.operators.last().and_then(|op| match op.unspan() {
                    Value::Set(v, _) => Some(Self::stores_of(&Self::pts(&st, *v))),
                    _ => None,
                });
                let out = self.seq(&b.operators, st);
                out.map(|(mut s, val)| {
                    if let Some(gone) = home {
                        self.references_cleared(&mut s, &b.operators, &gone);
                    }
                    (s, val)
                })
            }
            Value::Block(b) => {
                let outer = std::mem::replace(&mut self.block_scope, b.scope);
                let out = self.seq(&b.operators, st);
                self.block_scope = outer;
                out.map(|(mut s, val)| {
                    if b.scope != outer {
                        self.shapes_scope_ends(&mut s, b.scope);
                    }
                    (s, val)
                })
            }
            Value::Insert(ops) => self.seq(ops, st),
            Value::Loop(b) => {
                let outer = std::mem::replace(&mut self.block_scope, b.scope);
                let out = self.run_loop(&b.operators, st);
                self.block_scope = outer;
                out
            }
            Value::Var(x) => {
                let mut st = st;
                let x0 = *x;
                if let Some(ret) = ret_temp {
                    Self::read_into(&mut st, x0, ret);
                }
                self.shapes_value(&mut st, |_, g| vec![g.get_pub(x0)]);
                // A branch arm answering another tuple local for a tuple local: its members.
                if let Some(t) = self.tuple_target
                    && is_tuple_local(&self.data.body(self.d_nr).variables, x0)
                {
                    self.bind_members_of(&mut st, t, x0);
                    return Some((st, Val::null()));
                }
                let mut val = Self::read(&st, *x);
                // A tuple carries its members: handed on, copied or returned, they go with it.
                for (_, p) in Self::members(&st, *x) {
                    val.pts.extend(p.iter().copied().filter(|q| *q != Pt::Null));
                }
                Some((st, val))
            }
            Value::Set(x, val) => {
                let mut st = st;
                // A local written again names a record of its own from here.
                st.stale_records.remove(x);
                if matches!(val.unspan(), Value::CallRef(..))
                    && self.data.body(self.d_nr).variables.is_lift_temp(*x)
                {
                    self.lift_call = Some(std::ptr::from_ref(val.unspan()));
                }
                let mints_before = if st.shapes.active() {
                    st.mints.0.clone()
                } else {
                    BTreeMap::new()
                };
                // What `x` named before the bind: a stashed free of a parameter's store is
                // judged on it (`shapes_bind`).
                let alone_before = if st.shapes.active() {
                    super::shapes::param_alone(&Self::pts(&st, *x))
                } else {
                    None
                };
                st.emptied.remove(x);
                st.installed.remove(x);
                if matches!(val.unspan(), Value::Block(b) if b.name == crate::parser::Parser::PARAM_INSTALL)
                {
                    st.installed.insert(*x);
                }
                if let Value::Boolean(c) = val.unspan() {
                    st.flags.insert(*x, *c);
                    return Some((st, Val::null()));
                }
                st.flags.remove(x);
                if self.in_field_reset > 0
                    && matches!(val.unspan(), Value::Call(n, _)
                        if self.data.def(*n).name() == "OpNullRefSentinel")
                {
                    Self::give_back_field_captures(&mut st, *x);
                }
                let copied = self.copied_from(val);
                // `x = f(…, x)` answering `x`'s own store (a value operator writing its result
                // into the buffer `x` hands it): `x` still names, and must-holds, what it did.
                let kept: Vec<SKey> = if copied == Some(*x) {
                    st.stores
                        .iter()
                        .filter(|(_, i)| i.has(LIVE) && i.live.contains(x))
                        .map(|(k, _)| *k)
                        .collect()
                } else {
                    Vec::new()
                };
                let child_rec = matches!(val.unspan(), Value::Call(n, _)
                    if self.data.def(*n).name() == "OpChildRec");
                let branch_pairs = if branch_pairs_on() {
                    self.branch_tail_pairs(&st, *x, val)
                } else {
                    Vec::new()
                };
                self.refilled = None;
                self.answers_into = self.var_name(*x).starts_with("__ret_").then_some(*x);
                let assigned = self.assign(v, *x, val, st);
                self.answers_into = None;
                let (mut st, out) = assigned?;
                let refilled = self.refilled.take();
                if child_rec {
                    if let Some((h, slot, _)) = self.hosted_place(val, "OpChildRec") {
                        self.hosted_in.insert(*x, (h, slot));
                    }
                    st.nonnull.insert(*x);
                }
                // `@FR-H-RefHome` — `k = h`, or `k = id(h)` with a callee answering its argument,
                // holds the references `h` does (loft#2907).
                // A block bound whole (`m = { w = …; made(w) }`) answers its value statement
                // (`seq`), so that is what the local holds the references of.
                let bound = if super::helper_links() {
                    self.block_value(val)
                } else {
                    val.unspan()
                };
                if let Value::Call(d, args) = bound {
                    self.closures_put(&mut st, *d, args, Some(*x));
                    self.closures_deep(&mut st, *d, args, *x);
                }
                let carried_from: Vec<u16> = match bound {
                    Value::Var(src) => vec![*src],
                    // An answer that is the argument's store on some paths — the buffer a
                    // callee fills (`fn cp(h: H) -> H { k = h; k }`) among them — holds what
                    // the call copied into that argument.
                    Value::Call(c, a) => match self.summaries.get(c) {
                        Some(Summary::Arg(i) | Summary::Buf(i) | Summary::Join(i)) => {
                            self.holder_root(a.get(*i as usize)).into_iter().collect()
                        }
                        Some(Summary::BufArg(i, j)) => [i, j]
                            .into_iter()
                            .filter_map(|i| self.holder_root(a.get(*i as usize)))
                            .collect(),
                        Some(Summary::Args(m)) => (0..32u16)
                            .filter(|i| m & (1 << i) != 0)
                            .filter_map(|i| self.holder_root(a.get(i as usize)))
                            .collect(),
                        _ => Vec::new(),
                    },
                    _ => Vec::new(),
                };
                for src in carried_from {
                    if src != *x {
                        Self::carry_points(&mut st, src, *x);
                    } else if let Some(r) = refilled.as_ref().filter(|r| r.buffer == src) {
                        // `h = f(s, h)`: the answer is `h`'s own record, made anew by the call.
                        r.put_back(&mut st);
                    }
                }
                self.frame_reads(&mut st, *x, val);
                st.placed.retain(|(r, _)| r != x);
                if let Value::Call(op, a) = val.unspan()
                    && (*op == self.ops.place
                        || matches!(
                            self.data.def(*op).name(),
                            "n_hash_sorted"
                                | "n_radix_sorted"
                                | "n_spatial_range"
                                | "n_trie_prefix"
                        ))
                    && let Some(h) = Self::first_var(a, 0)
                    && h != *x
                    && !crate::env_once!(
                        std::env::var_os("LOFT_RECORDS_NO_REMINT_ENDS_PLACED").is_some()
                    )
                {
                    st.placed.insert((*x, h));
                }
                if let Value::Var(src) = val.unspan()
                    && src != x
                    && copy_alias()
                {
                    st.copies.insert(((*src).min(*x), (*src).max(*x)));
                }
                // A slot read the pair relation shows naming one store with a local is a copy
                // of that local (`pairs.rs`).
                let twin = self.pairs_bound(&mut st, *x, val);
                self.pairs_fn_ref_bound(&mut st, *x);
                Self::pairs_branch_bound(&mut st, *x, branch_pairs);
                if let Some(q) = twin
                    && copied.is_none()
                    && copy_alias()
                {
                    st.copies.insert((q.min(*x), q.max(*x)));
                }
                let copied = copied.or(twin);
                if let Some(src) = copied
                    && src != *x
                {
                    Self::copy_alts(&mut st, *x, src);
                    // …and a store `src` must-holds that `x` now names, `x` must-holds too.
                    let named = Self::pts(&st, *x);
                    for (k, info) in &mut st.stores {
                        if info.has(LIVE)
                            && info.live.contains(&src)
                            && named.contains(&Pt::Store(*k))
                        {
                            info.live.insert(*x);
                        }
                    }
                }
                for k in kept {
                    if Self::pts(&st, *x).contains(&Pt::Store(k))
                        && let Some(info) = st.stores.get_mut(&k)
                        && info.has(LIVE)
                    {
                        info.live.insert(*x);
                        for a in &mut info.alts {
                            a.insert(*x);
                        }
                    }
                }
                self.check_fn_lambda(*x, val);
                // loft#2831 — a fn-ref bound to a factory's answer borrows the stores the answer
                // names (the arguments its closure captured): its own release frees none.
                if let Value::Call(d, _) = val.unspan()
                    && matches!(
                        self.data.body(self.d_nr).variables.tp(*x).base(),
                        crate::data::Type::Function(..)
                    )
                    && !crate::capture_takeover::captured_params(self.data, *d).is_empty()
                {
                    let named = Self::stores_of(&Self::pts(&st, *x));
                    self.fn_borrowed.entry(*x).or_default().extend(named);
                }
                // A call through a function value (`lent_to`): the closure it answers is the
                // name's own, and what that closure may hold is not.
                let mut last = val.unspan();
                while let Value::Block(b) = last
                    && let Some(answer) = b.operators.last()
                {
                    last = answer.unspan();
                }
                if let Value::CallRef(g, _) = last
                    && matches!(
                        self.data.body(self.d_nr).variables.tp(*x).base(),
                        crate::data::Type::Function(..)
                    )
                {
                    let named: Vec<SKey> = Self::stores_of(&Self::pts(&st, *x))
                        .into_iter()
                        .filter(|k| !matches!(self.sites[k.site as usize].origin, Some(Origin::ValueCall(h)) if h == *g))
                        .collect();
                    self.fn_borrowed.entry(*x).or_default().extend(named);
                }
                // …and so does a name bound to that fn-ref (what a rebind displaces is kept in one).
                if let Value::Var(y) = val.unspan()
                    && self.fn_borrowed.contains_key(y)
                    && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_OLDER_BORROW").is_some())
                {
                    let named: Vec<SKey> = Self::stores_of(&Self::pts(&st, *x))
                        .into_iter()
                        .filter(|k| self.fn_borrows(*y, *k))
                        .collect();
                    self.fn_borrowed.entry(*x).or_default().extend(named);
                }
                self.shapes_bind(&mut st, v, *x, val, &mints_before, alone_before);
                if let Some((link, t, releases)) = self.link_written.take()
                    && link == *x
                {
                    self.shapes_link_write(&mut st, link, t, releases);
                }
                self.shapes_walk_bind(&mut st, *x, val);
                Self::buffer_answer_bound(&mut st, *x);
                Some((st, out))
            }
            Value::If(cond, then_v, else_v) => {
                let (s, _) = self.eval(cond, st)?;
                let arms = s.shapes.active().then(|| self.shapes_split(cond, &s));
                let pre = arms.is_some().then(|| s.clone());
                let (mut then_st, mut else_st) = self.decide(cond, s);
                // The arms the records rule out where a graph runs (`shapes_shadow`).
                let mut shadow = Vec::new();
                if let (Some([t, f]), Some(pre)) = (arms, pre) {
                    for (arm, (all, sure), body) in
                        [(&mut then_st, t, &**then_v), (&mut else_st, f, &**else_v)]
                    {
                        match arm {
                            Some(s) => s.shapes = super::shapes::cleared(all),
                            None if sure.has_graphs() => shadow.push((body, sure, pre.clone())),
                            None => {}
                        }
                    }
                }
                let guard = self.distinct_guard(cond);
                if let Some(g) = guard {
                    self.distinct_guards.push(g);
                }
                self.answers_into = ret_temp;
                let then_out = then_st.and_then(|s| self.eval(then_v, s));
                if guard.is_some() {
                    self.distinct_guards.pop();
                }
                self.answers_into = ret_temp;
                let else_out = else_st.and_then(|s| self.eval(else_v, s));
                self.answers_into = None;
                self.after_hook = self.is_guarded_hook(v);
                let mut out = join_out(then_out, else_out)?;
                if let Some(b) = self.buffer
                    && crate::live_buffer::buffer_mint_if_absent(v.unspan(), b, self.ops.database)
                {
                    out.0.entry_buffer.clear();
                }
                for (body, sh, mut pre) in shadow {
                    pre.shapes = sh;
                    let more = self.shapes_shadow(body, pre);
                    out.0.shapes = super::shapes::join(&out.0.shapes, &more);
                }
                self.normalize(&mut out.0);
                let out = self.past_walk_switch(then_v, out)?;
                Some(out)
            }
            Value::Return(val) => {
                let (mut s, mut value) = self.eval(val, st)?;
                let answered = match val.unspan() {
                    Value::Var(x) => self.fn_members_answered(&s, *x),
                    _ => Vec::new(),
                };
                if !answered.is_empty() {
                    value = Val::null();
                    for (_, is_fn, member) in &answered {
                        if *is_fn {
                            value.pts.extend(member.pts.iter().copied());
                            value.corr.extend(member.corr.iter().copied());
                        }
                        self.tuple_handed
                            .extend(Self::stores_of(&member.pts).iter().map(|k| k.site));
                    }
                }
                let named = match val.unspan() {
                    Value::Var(x) => Some(*x),
                    _ => None,
                };
                self.shapes_return(&mut s, named);
                if let Value::Var(x) = val.unspan() {
                    self.use_var(&s, *x, "the return");
                }
                self.answer_with(&s, &value.pts);
                let x = match val.unspan() {
                    Value::Var(x) => Some(*x),
                    _ => None,
                };
                if answered.is_empty() {
                    self.returned_after_drop(&s, &value, x);
                }
                for (k, is_fn, member) in &answered {
                    if *is_fn {
                        let named = self.answer_source.get(k).copied().unwrap_or(*k);
                        self.returned_after_drop(&s, member, Some(named));
                    }
                }
                self.leaving(&s, &value, x);
                for (k, _, member) in &answered {
                    Self::hand_on_var(&mut s, Some(*k), member);
                    // The local the member was written from leaves with it.
                    Self::hand_on_var(&mut s, self.answer_source.get(k).copied(), member);
                }
                Self::hand_on_var(&mut s, x, &value);
                self.exit(&mut s, "a return");
                None
            }
            Value::Break(n) => {
                match self.loops.len().checked_sub(1 + *n as usize) {
                    Some(i) => {
                        let prev = self.loops[i].0.take();
                        self.loops[i].0 = join_opt(prev, Some(st));
                    }
                    None => self.imprecise = true,
                }
                None
            }
            Value::Continue(n) => {
                match self.loops.len().checked_sub(1 + *n as usize) {
                    Some(i) => {
                        let prev = self.loops[i].1.take();
                        self.loops[i].1 = join_opt(prev, Some(st));
                    }
                    None => self.imprecise = true,
                }
                None
            }
            Value::Drop(x) => self.eval(x, st).map(|(s, _)| (s, Val::null())),
            Value::Call(d, args) => {
                self.shapes_pre_free(&st, *d, args);
                let (mut s, val) = self.call(v, *d, args, st)?;
                self.closures_written(&mut s, *d, args);
                self.closures_put(&mut s, *d, args, None);
                self.shapes_call(&mut s, v, *d, args);
                // A release after a block's value leaves the value as it was (its last statement that is not a free).
                if !self.is_void_release(v) {
                    self.shapes_answer(&mut s, v, *d, args);
                }
                Some((s, val))
            }
            Value::CallRef(g, args) => {
                let (mut s, vals) = self.args(args, st)?;
                self.shapes_call_ref(&mut s, *g);
                // @C180 — a closure a FACTORY answered names the arguments it shares (the call's
                // answer, `captured_params`): calling it reads them.
                if !self.fn_record.contains_key(g) {
                    self.use_var(&s, *g, "a closure call");
                }
                // …and one that keeps another closure behind its own (`closures_deep`) calls it.
                self.use_points(&s, *g);
                // A call through a closure reads what its record captured.
                if let Some(w) = self.fn_record.get(g).copied() {
                    let held: Vec<SKey> = Self::stores_of(&Self::held_by_called(&s, *g, w));
                    for k in held {
                        self.sites[k.site as usize]
                            .uses
                            .insert("a closure call".to_string());
                        let info = info_of(&s, k);
                        if info.has(ENDED) && !info.has(LIVE) {
                            let name = self.var_name(*g);
                            self.find(
                                "use-after-end",
                                k.site,
                                format!(
                                    "a call through `{name}` reads a capture whose store was freed"
                                ),
                            );
                        }
                    }
                }
                Self::take_handed(args, &vals, &mut s);
                // What the call took over is the callee's: the answer names it no more.
                let left: Vec<Val> = args
                    .iter()
                    .zip(&vals)
                    .map(|(a, v)| {
                        if crate::variants::by_value::is_handed(a) {
                            Val::null()
                        } else {
                            v.clone()
                        }
                    })
                    .collect();
                let mut answer = self.value_call_answer(v, *g, &left, &mut s);
                answer.pts.extend(self.lent_to(*g, args, &vals));
                Some((s, answer))
            }
            // A fn-ref holds its closure record.
            Value::FnRef(_, w, _) if *w != u16::MAX => {
                let mut st = st;
                let w0 = *w;
                self.shapes_value(&mut st, |_, g| vec![g.get_pub(w0)]);
                let val = Self::read(&st, *w);
                Some((st, val))
            }
            Value::TuplePut(t, i, x) => {
                // A put into a local tuple's member assigns that member, followed or not: the
                // member's earlier store, where it was the only name, is lost by the put.
                let local =
                    !self.params.contains(t) && *t < self.data.body(self.d_nr).variables.count();
                // A whole inner tuple put there (`t.0 = (x, 4)`) stays the local's: its members
                // are joined as a nested literal's are, not handed on.
                let nested = matches!(x.unspan(), Value::Tuple(_)) || self.tail_is_tuple(x);
                let (mut s, value) = if local && nested {
                    let (s, mut parts) = self.tuple_elems(std::slice::from_ref(&**x), st)?;
                    (s, parts.pop()?)
                } else {
                    self.eval(x, st)?
                };
                match member_key(*t, *i).filter(|k| local || s.vars.contains_key(k)) {
                    Some(k) => self.bind(&mut s, k, &value),
                    None => Self::hand_on(&mut s, &value),
                }
                Some((s, Val::null()))
            }
            Value::Tuple(xs) if std::mem::take(&mut self.member_tuple) => {
                let (s, parts) = self.tuple_elems(xs, st)?;
                let mut whole = Val::null();
                for p in parts {
                    whole.pts.extend(p.pts);
                    whole.corr.extend(p.corr);
                }
                if whole.pts.len() > 1 {
                    whole.pts.remove(&Pt::Null);
                }
                Some((s, whole))
            }
            Value::Tuple(xs) => {
                let target = self.tuple_target;
                let (mut s, vals) = if target.is_some() {
                    self.tuple_elems(xs, st)?
                } else {
                    self.args(xs, st)?
                };
                let mut whole = Val::null();
                // A branch arm's tail literal for a tuple local: its members.
                if let Some(t) = target {
                    for (i, value) in vals.iter().enumerate() {
                        if let Some(k) = u16::try_from(i).ok().and_then(|i| member_key(t, i)) {
                            self.bind(&mut s, k, value);
                        }
                    }
                    self.shapes_tuple_members(&mut s, t, xs);
                } else {
                    // `@FR-L-CapOwn` — the closure records the tuple's fn members carry go
                    // with it: a tuple in answer position answers them, so a caller binding
                    // it whole holds what it must release (`tuple_fn_mirror`).
                    // `LOFT_RECORDS_NO_TUPLE_FN_FRESH=1` answers nothing, as before.
                    let carries = !crate::env_once!(
                        std::env::var_os("LOFT_RECORDS_NO_TUPLE_FN_FRESH").is_some()
                    );
                    for (x, value) in xs.iter().zip(&vals) {
                        if carries && self.value_is_fn(x) {
                            whole.pts.extend(value.pts.iter().copied());
                            whole.corr.extend(value.corr.iter().copied());
                        }
                        self.tuple_handed
                            .extend(Self::stores_of(&value.pts).iter().map(|k| k.site));
                        Self::hand_on(&mut s, value);
                    }
                }
                Some((s, whole))
            }
            Value::TupleGet(t, i) => match member_key(*t, *i).filter(|k| st.vars.contains_key(k)) {
                Some(k) => {
                    let val = Self::read(&st, k);
                    Some((st, val))
                }
                // A heap member of a tuple PARAMETER lies in a store the caller holds, as the
                // parameter's own would: a callee that answers it borrows argument `t`
                // (`fn first(p: (R, integer)) -> R { p.0 }`).
                // A member of a nested tuple held WHOLE (`_tuphold_1 = t.0`, a tuple member's
                // move one level down: no member of its own here) names what its holder names.
                None if !self.params.contains(t)
                    && st.vars.contains_key(t)
                    && self.member_is_nested_tuple(*t, *i) =>
                {
                    let val = Self::read(&st, *t);
                    Some((st, val))
                }
                // So does a heap member of that hold: the tuple around it keeps the stores of
                // its members joined, and `m = s.0` binds each one off the hold.
                None if !self.params.contains(t)
                    && st.vars.contains_key(t)
                    && self.member_is_heap(*t, *i)
                    && self
                        .data
                        .body(self.d_nr)
                        .variables
                        .tuphold_origin
                        .contains_key(t) =>
                {
                    let val = Self::read(&st, *t);
                    Some((st, val))
                }
                None if self.params.contains(t) && self.member_is_heap(*t, *i) => Some((
                    st,
                    Val {
                        pts: [Pt::Param(*t)].into(),
                        corr: BTreeSet::new(),
                    },
                )),
                // A fn member of a tuple local held WHOLE (bound from a call's answer) names the
                // closure records the tuple names: its mirror reads them (`tuple_fn_mirror`).
                None if !self.params.contains(t)
                    && st.vars.contains_key(t)
                    && self.member_is_fn(*t, *i) =>
                {
                    let val = Self::read(&st, *t);
                    Some((st, val))
                }
                None => Some((st, Val::unknown())),
            },
            // `(G-Own)` — a yield whose type hands over gives the consumer the stores its value
            // names, and the generator forgets the temps that held them
            // (`coroutine_layout::yield_handed_temps`, the one home both code generators read).
            // A fn value hands over the closure record it holds, as `yield_handed_temps` reads
            // it: a lambda the yield writes in place forgets its record and the copies of its
            // captures, and any other fn value's record stays the generator's while the consumer
            // releases it too (loft#2909).
            Value::Yield(y)
                if matches!(self.data.def(self.d_nr).returned().base(),
                crate::data::Type::Iterator(inner, ..)
                    if crate::coroutine_layout::yield_handed_over(inner)
                        || (matches!(inner.base(), crate::data::Type::Function(..))
                            && !crate::env_once!(
                                std::env::var_os("LOFT_RECORDS_NO_FN_YIELD").is_some()
                            ))) =>
            {
                let (mut s, mut value) = self.eval(y, st)?;
                let handed = crate::coroutine_layout::yield_handed_temps(self.data, self.d_nr, y);
                if matches!(y.unspan(), Value::Call(..))
                    && matches!(self.data.def(self.d_nr).returned().base(),
                        crate::data::Type::Iterator(inner, ..)
                            if matches!(inner.base(), crate::data::Type::Function(..)))
                {
                    self.fn_yield_stores(&s, &mut value, &handed);
                }
                self.yields_params(&value);
                self.yielded_record(&mut s, y);
                Self::hand_on(&mut s, &value);
                self.shapes_forget(&mut s, &handed);
                for w in handed {
                    s.vars.remove(&w);
                    super::pairs::forget_var(&mut s, w);
                    for info in s.stores.values_mut() {
                        forget_holder(info, w);
                        info.ended.remove(&w);
                    }
                }
                self.stop_at_yield(&s);
                Some((s, Val::null()))
            }
            // A yield of a value that names no store hands the consumer a copy: the frame holds
            // what it held when it resumes.  `LOFT_RECORDS_NO_SCALAR_YIELD=1` reads it as before
            // (the function imprecise).
            Value::Yield(y) if self.scalar_yield() => {
                let (s, _) = self.eval(y, st)?;
                self.stop_at_yield(&s);
                Some((s, Val::null()))
            }
            Value::Yield(_) | Value::Iter(..) => {
                self.imprecise = true;
                Some((st, Val::unknown()))
            }
            Value::Parallel(arms) => {
                self.par_arms(arms);
                Some((st, Val::null()))
            }
            // A literal, a statement's line, a plain fn: the value register is null for a
            // null, unknown otherwise (`shapes.rs`).
            _ => {
                let mut st = st;
                let null = matches!(v, Value::Null | Value::FnRef(..));
                self.shapes_value(&mut st, |_, _| {
                    vec![if null {
                        super::shapes::Tgt::Null
                    } else {
                        super::shapes::Tgt::Unknown
                    }]
                });
                Some((st, Val::null()))
            }
        }
    }

    /// A fresh store at this assignment, the variable's own: a copy the code generator makes.
    /// The copy lands in the store the variable already names where that one is live — the
    /// runtime re-initialises it in place (`alloc_record_at`, as `OpDatabase` does) and mints
    /// only where the variable is null — so a loop's copy into one local is one store, not one
    /// per pass (loft-suite O-Borrow/2338's `looped`).  `LOFT_RECORDS_NO_COPY_IN_PLACE=1` mints
    /// every copy.
    pub(super) fn copied(&mut self, st: &mut State, node: &Value) -> Val {
        self.copied_into(st, node, true)
    }

    /// `@FR-L-CapOwn`, `@FR-H-View-Drop` — a record copy copies a fn field's closure record
    /// with the slots it holds, so the copy names the stores the closure captured as its
    /// source does, and each one's release ends them: a copy of a type holding a capturing
    /// closure is a second owner of the captures (loft#2879).  What the source's store holds
    /// for a callee's answer (`held_by_answer`) is held by the copy's store as well.
    /// `LOFT_RECORDS_NO_COPY_SHARES_CAPTURES=1` reads the copy as owning only its own store.
    /// [`Self::copied`] of a record, holding what its closures captured as its source does
    /// ([`Self::share_closure_captures`]).
    fn copied_sharing(
        &mut self,
        st: &mut State,
        node: &Value,
        tp: &crate::data::Type,
        source: &Val,
    ) -> Val {
        let copy = self.copied(st, node);
        self.share_closure_captures(st, tp, source, &copy);
        copy
    }

    /// `@FR-L-CapOwn` — the copy of a call's answer whose source is freed bare takes over what
    /// the answer's store held for the callee (`held_by_answer`): the copy's cascade ends it.
    /// `LOFT_RECORDS_NO_COPY_MOVES_HELD=1` leaves it with the source.
    fn move_held(&self, st: &mut State, val: &Value, answer: &Val, copy: &Val) {
        if !crate::use_analysis::call_return_frees_source(self.data, self.d_nr, val)
            || crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_COPY_MOVES_HELD").is_some())
        {
            return;
        }
        let into = Self::stores_of(&copy.pts);
        let mut held = Pts::new();
        for k in Self::stores_of(&answer.pts) {
            if !into.contains(&k)
                && let Some(v) = st
                    .slots
                    .get_mut(&k)
                    .and_then(|m| m.remove(&super::HELD_SLOT))
            {
                held.extend(v.pts);
            }
        }
        if held.is_empty() {
            return;
        }
        for k in into {
            let slot = st
                .slots
                .entry(k)
                .or_default()
                .entry(super::HELD_SLOT)
                .or_default();
            slot.pts.extend(held.iter().copied());
            slot.corr.clear();
        }
    }

    pub(super) fn share_closure_captures(
        &mut self,
        st: &mut State,
        tp: &crate::data::Type,
        source: &Val,
        copy: &Val,
    ) {
        if crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_COPY_SHARES_CAPTURES").is_some())
            || !self.holds_closure_field(tp, &mut Vec::new())
        {
            return;
        }
        let mut held = Val::null();
        for k in Self::stores_of(&source.pts) {
            if let Some(v) = st.slots.get(&k).and_then(|m| m.get(&super::HELD_SLOT)) {
                held.pts.extend(v.pts.iter().copied());
            }
        }
        if held.pts.is_empty() {
            return;
        }
        self.copy_shared
            .extend(Self::stores_of(&held.pts).iter().map(|k| k.site));
        for k in Self::stores_of(&copy.pts) {
            let into = st
                .slots
                .entry(k)
                .or_default()
                .entry(super::HELD_SLOT)
                .or_default();
            into.pts.extend(held.pts.iter().copied());
            into.corr.clear();
        }
    }

    /// The record `tp` names holds, at any depth of its record fields, a fn field whose
    /// closure record is known (`Data::fn_field_record`).
    fn holds_closure_field(&self, tp: &crate::data::Type, seen: &mut Vec<u32>) -> bool {
        let Some(d) = tp.heap_def_nr() else {
            return false;
        };
        if seen.contains(&d) || d >= self.data.fn_fields_settled {
            return false;
        }
        seen.push(d);
        self.data.def(d).attributes().iter().any(|a| {
            self.data.fn_field_record(a).is_some() || self.holds_closure_field(&a.typedef, seen)
        })
    }

    /// [`Self::copied`], with `in_place` false where the writers reset the variable before the
    /// copy, so it lands in a store of its own on every pass.
    pub(super) fn copied_into(&mut self, st: &mut State, node: &Value, in_place: bool) -> Val {
        self.lease_copy(st, node);
        let site = self.site(node, Origin::Copy);
        // A loop's head joins the null of the first pass with the store an earlier pass copied
        // in here: the null path mints that same store and the others re-initialise it, so the
        // copy names this site's current store, as `OpDatabase`'s loop case does.
        if in_place
            && let Value::Set(x, _) = node.unspan()
            && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_COPY_IN_PLACE").is_some())
        {
            let cur = Self::pts(st, *x);
            let here = SKey { site, older: false };
            if cur.contains(&Pt::Store(here))
                && cur.iter().all(|p| match p {
                    Pt::Null => true,
                    Pt::Store(k) => k.site == site,
                    _ => false,
                })
                && info_of(st, here).has(LIVE)
                && !info_of(st, here).has(ENDED)
            {
                return Val {
                    pts: [Pt::Store(here)].into(),
                    corr: [here].into(),
                };
            }
        }
        let k = Self::fresh(st, site);
        Val {
            pts: [Pt::Store(k)].into(),
            corr: [k].into(),
        }
    }

    /// `@FR-H-Lease`: a copy makes a second structure, and a second structure is a second drop.
    /// The program may not write a copy of a type that owns a droppable and declares no `OpCopy`
    /// (`@FR-H-Copy-Refuse`), so one the code generator makes runs the hook twice for one value —
    /// a join's copy arm where the value had to move.  The type facts only: which
    /// copies the compiler meant to be moves is its own decision, not read here.  A copy whose
    /// source's drop a hand-off flag guards is read as the move it is; a copy out of a local is
    /// judged where its source's store ends — bare, a move; under a hook, the second drop.
    /// `LOFT_RECORDS_NO_LEASE=1` turns it off (`@PLN228` P9).
    pub(super) fn lease_copy(&mut self, st: &mut State, node: &Value) {
        let Value::Set(x, val) = node.unspan() else {
            return;
        };
        if !super::lease_on() {
            return;
        }
        let data = self.data;
        let function = &data.body(self.d_nr).variables;
        let tp = function.tp(*x).clone();
        let Some(def) = tp.heap_def_nr() else {
            return;
        };
        // A type with no release function runs no hook on either structure.
        if !data.any_drop_hook()
            || !data.type_owns_droppable_anywhere(&tp)
            || data.drop_cascade_nr(def) == u32::MAX
        {
            return;
        }
        // A type that declares `OpCopy` gives a copy a lease of its own (the hook runs on it).
        let own_lease = crate::lease::copy_cascade_nr(data, def) != u32::MAX
            || crate::lease::copy_hook_nr(data, def) != u32::MAX;
        if let Value::Var(src) = val.unspan()
            && !function.is_argument(*src)
        {
            // A copy out of a local takes its stores' lease: a move while the source is freed
            // bare (a whole-value copy of a droppable, a literal built in a work reference and
            // copied into its local), two drops where a hook still runs on one of them
            // (`handed_off_drop`).  An argument's hook is its caller's, out of sight here.  A
            // copy whose source's drop a hand-off flag guards (`__hoff_<src>`, set as the copy
            // runs) is the move it stands for: the source's hook does not run.
            let moved = function.var(crate::variables::VarName::made(&format!(
                "__hoff_{}",
                function.name(*src)
            ))) != u16::MAX;
            for k in Self::stores_of(&Self::pts(st, *src)) {
                st.dropped.insert(k);
                st.owed.remove(&k);
                if !own_lease && !moved {
                    st.lease_copied.insert(k, *x);
                }
            }
            return;
        }
        // `@FR-H-Copy-Refuse`: a function hands back neither the droppable it was lent nor one it
        // captured, so what a call through a function value answers is its callee's own, and its
        // copy, whose source is freed bare, is a move.  So is the copy of a named function's answer
        // where that function hands back nothing its caller holds and the bind frees the source
        // (`h.own = may(n)`, `may` answering `D?`).
        let minted = crate::use_analysis::call_return_frees_source(data, self.d_nr, val)
            && crate::use_analysis::callee_of(data, self.d_nr, val)
                .is_some_and(|f| !crate::use_analysis::may_return_a_borrow(data, f));
        if own_lease
            || minted
            || matches!(val.unspan(), Value::CallRef(..))
            || matches!(val.unspan(), Value::Var(src)
                if function.var(crate::variables::VarName::made(&format!("__hoff_{}", function.name(*src)))) != u16::MAX)
        {
            return;
        }
        let (name, ty) = (self.var_name(*x), data.def(def).name().to_string());
        self.find(
            "copied-lease",
            u32::MAX,
            format!(
                "`{name}` is a copy the code generator makes of a `{ty}`, which owns a droppable \
                 and declares no `operator copy`: the copy and its source each run the drop hook"
            ),
        );
    }

    /// loft#2831 — a fn-ref local the variable table says holds one capturing lambda `L`
    /// (`fn_lambda_of`) has its closure released by `L`'s record cascade and is called as `L`
    /// directly, so every value bound to it must be `L`'s closure, or null.  Any other value is
    /// a store the release ends as a record of the wrong type.  A value with no closure as its
    /// tail (a call, another variable) is no `L` record, so it is a finding too.
    fn check_fn_lambda(&mut self, x: u16, val: &Value) {
        enum Held {
            Null,
            Lambda(u32),
            Other,
        }
        fn tail(v: &Value) -> Held {
            match v.unspan() {
                Value::FnRef(d, _, _) => u32::try_from(*d).map_or(Held::Other, Held::Lambda),
                Value::Null => Held::Null,
                Value::Block(bl) => bl.operators.last().map_or(Held::Other, tail),
                _ => Held::Other,
            }
        }
        let vars = &self.data.body(self.d_nr).variables;
        let Some(lambda) = vars.fn_lambda_of(x) else {
            return;
        };
        match tail(val) {
            Held::Null => return,
            Held::Lambda(l) if l == lambda => return,
            Held::Lambda(_) | Held::Other => {}
        }
        let (name, l) = (self.var_name(x), self.data.def(lambda).name().to_string());
        self.find(
            "wrong-end",
            u32::MAX,
            format!(
                "`{name}` is released and called as the closure `{l}`, the one lambda the \
                 variable table says it holds, but is bound to another value: its release ends \
                 that store as a record of the wrong type"
            ),
        );
    }

    /// `OpDistinctStore(v, w)` over two variables (a fn-ref's closure, `OpFnRefClosure(f)`, read as
    /// `f`): its THEN branch runs only where `v` and `w` name different stores.
    pub(super) fn distinct_guard(&self, cond: &Value) -> Option<(u16, u16)> {
        let Value::Call(op, args) = cond.unspan() else {
            return None;
        };
        if self.data.def(*op).name() != "OpDistinctStore" || args.len() != 2 {
            return None;
        }
        let var = |a: &Value| match a.unspan() {
            Value::Var(v) => Some(*v),
            Value::Call(c, xs) if self.data.def(*c).name() == "OpFnRefClosure" => {
                Self::first_var(xs, 0)
            }
            _ => None,
        };
        Some((var(&args[0])?, var(&args[1])?))
    }

    /// On the path being read the return temp `ret` holds what `w` does, so a hook that ran
    /// except where its store is `w`'s ran except where it is `ret`'s: `return if c { f } else
    /// { g }` releases the closures `f` does not hold on `f`'s arm, and hands out `f`'s.
    fn read_into(st: &mut State, w: u16, ret: u16) {
        st.dropped_unless = std::mem::take(&mut st.dropped_unless)
            .into_iter()
            .map(|(k, mut ws)| {
                if ws.contains(&w) && !ws.contains(&ret) {
                    ws.push(ret);
                    ws.sort_unstable();
                }
                (k, ws)
            })
            .collect();
    }

    /// `@FR-H-DropOnce`: a return that hands the caller a store this path already ran a drop hook
    /// on — the caller's release of the answer runs it again (a `return` path whose guard
    /// against dropping the answer was lost).  `LOFT_RECORDS_NO_LEASE=1` turns it off
    /// (`@PLN228` P9).
    pub(super) fn returned_after_drop(&mut self, st: &State, value: &Val, val_var: Option<u16>) {
        if !super::lease_on() {
            return;
        }
        let x = val_var.unwrap_or(u16::MAX);
        if Self::stores_of(&value.pts).iter().any(|k| {
            st.dropped_must.contains(k)
                || st
                    .dropped_unless
                    .iter()
                    .any(|(d, ws)| d == k && !ws.contains(&x))
        }) {
            self.find(
                "copied-lease",
                u32::MAX,
                "the function returns a record whose drop hook it already ran: the caller's \
                 release runs it again"
                    .to_string(),
            );
        }
    }

    /// The stores a value owns outright (correlated fresh stores): consumed by a copy or an
    /// adopt into the destination's own store.
    pub(super) fn consume(st: &mut State, value: &Val) {
        for k in &value.corr {
            if let Some(info) = st.stores.get_mut(k)
                && info.status & LIVE != 0
            {
                info.status = (info.status & !LIVE) | HANDED;
                info.live.clear();
                info.alts.clear();
            }
        }
    }

    /// A tuple local bound from anything but a literal (a call's answer): what its members
    /// named before is gone, and what they name now the records do not follow.  A member kept
    /// naming the store an earlier bind put there reads a later `OpFreeRef(t.i)` as its second
    /// end (`u = pair(i)` on the next pass, the member still naming the frame the last pass's
    /// literal bound and freed).  A literal, or a branch whose tails are literals, binds every
    /// member itself, so a member it displaces is still judged there.
    fn forget_members(&mut self, x: u16, val: &Value, st: State) -> State {
        let function = &self.data.body(self.d_nr).variables;
        if !matches!(function.tp(x).base(), crate::data::Type::Tuple(_))
            || matches!(val.unspan(), Value::Tuple(_))
            || self.tail_is_tuple(val)
            || branch_ends_in_tuples(self.data, function, val)
        {
            return st;
        }
        let unknown = Val::unknown();
        let members: Vec<u16> = (0..16)
            .filter_map(|i| member_key(x, i))
            .filter(|k| st.vars.get(k).is_some_and(|p| *p != unknown.pts))
            .collect();
        let mut st = st;
        for k in &members {
            self.bind(&mut st, *k, &unknown);
        }
        st
    }

    /// `x = val`, as the code generator lowers it: the arm `bind_lowering` decides, with its
    /// store meaning — a bind, a copy into a store of `x`'s own, a copy-or-adopt, a move —
    /// and, for a reassignment, the free of the store `x` displaces.
    pub(super) fn assign(
        &mut self,
        node: &Value,
        x: u16,
        val: &Value,
        st: State,
    ) -> Option<(State, Val)> {
        // A bind inside a branch arm is no tail of that arm.
        let target = self.tuple_target.take();
        let viewed = self.viewed_members(x, val, &st);
        let st = self.forget_members(x, val, st);
        let bound = self.assign_bound(node, x, val, st);
        self.tuple_target = target;
        let (mut s, out) = bound?;
        for (k, value) in &viewed {
            self.bind(&mut s, *k, value);
        }
        self.mirror_takes_over(&mut s, x, val);
        self.advanced_members(x, val, &mut s);
        Some((s, out))
    }

    /// Each member of tuple local `t` named as the same member of tuple local `from` is.
    fn bind_members_of(&mut self, st: &mut State, t: u16, from: u16) {
        let crate::data::Type::Tuple(ms) =
            self.data.body(self.d_nr).variables.tp(from).base().clone()
        else {
            return;
        };
        for i in 0..ms.len() {
            let Ok(i) = u16::try_from(i) else { return };
            let (Some(k), Some(f)) = (member_key(t, i), member_key(from, i)) else {
                return;
            };
            let value = if st.vars.contains_key(&f) {
                Self::read(st, f)
            } else {
                Val::unknown()
            };
            self.bind(st, k, &value);
        }
    }

    /// `@FR-L-CapOwn` — a tuple's fn member is released by its mirror (`__tfn_2_0 = t.0`), so from
    /// that bind on the mirror holds the closure record and the member only names it: held by
    /// both, a release of the mirror on some paths (`if c { out = t.0 }`) ended the record on none.
    fn mirror_takes_over(&self, st: &mut State, x: u16, val: &Value) {
        let Value::TupleGet(t, i) = val.unspan() else {
            return;
        };
        let function = &self.data.body(self.d_nr).variables;
        let Some(k) = member_key(*t, *i).filter(|_| crate::scopes::is_mirror(function, x)) else {
            return;
        };
        for info in st.stores.values_mut() {
            if info.live.remove(&k) {
                info.live.insert(x);
            }
            for a in &mut info.alts {
                if a.remove(&k) {
                    a.insert(x);
                }
            }
            if let Some(c) = info.cover.as_mut()
                && c.remove(&k)
            {
                c.insert(x);
            }
        }
    }

    /// `p = g#next` takes its tuple through a local of the block that asks for the end
    /// (`_next_val_1`): each member of `p` names what that local's member does, or null.
    fn handed_members(&mut self, x: u16, ops: &[Value], st: &mut State) {
        for op in ops {
            let Value::Set(step, _) = op.unspan() else {
                continue;
            };
            for i in 0..16 {
                if (self.member_is_heap(x, i) || self.member_is_fn(x, i))
                    && let (Some(k), Some(from)) = (member_key(x, i), member_key(*step, i))
                    && st.vars.contains_key(&from)
                {
                    let mut value = Self::read(st, from);
                    value.pts.insert(Pt::Null);
                    self.bind(st, k, &value);
                }
            }
        }
    }

    /// `@FR-G-Own`, `@FR-T-Record` — an advance that answers a tuple hands the consumer each store
    /// its members hold, fresh, or null once the cursor is exhausted: the member is released by
    /// whoever took the tuple.  `LOFT_RECORDS_NO_ADVANCE_MINT=1` reads it as no store.  What
    /// a tuple that the yield does not hand over (`yield_handed_over`: one with a closure or a keyed
    /// collection) holds stays the generator's: the member names the cursor's own (`Pt::Param`),
    /// and a release of it here is the second one.  `LOFT_RECORDS_NO_KEPT_ADVANCE=1` reads that
    /// member as no store.
    fn advanced_members(&mut self, x: u16, val: &Value, st: &mut State) {
        if let Value::Block(b) = val.unspan()
            && b.name == "next_tuple"
        {
            self.handed_members(x, &b.operators, st);
            return;
        }
        let Value::Call(d, args) = val.unspan() else {
            return;
        };
        let function = &self.data.body(self.d_nr).variables;
        let crate::data::Type::Tuple(elems) = function.tp(x).base() else {
            return;
        };
        if self.data.def(*d).name() != "OpCoroutineNext"
            || crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_ADVANCE_MINT").is_some())
        {
            return;
        }
        if let Some(g) = Self::first_var(args, 0)
            && matches!(function.tp(g).base(), crate::data::Type::Iterator(item, ..)
                if !crate::coroutine_layout::yield_handed_over(item))
        {
            if crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_KEPT_ADVANCE").is_some()) {
                return;
            }
            for i in 0..elems.len().min(16) as u16 {
                if let Some(k) = member_key(x, i)
                    .filter(|_| self.member_is_fn(x, i) || self.member_is_heap(x, i))
                {
                    let value = Val {
                        pts: [Pt::Param(g)].into(),
                        corr: BTreeSet::new(),
                    };
                    self.bind(st, k, &value);
                }
            }
            return;
        }
        // A key of its own per member, beside the advance's: the node's address and up.
        let node = std::ptr::from_ref(val.unspan()) as usize;
        for (i, tp) in (0u16..).zip(elems) {
            if let Some(k) = member_key(x, i).filter(|_| crate::data::is_dbref(tp.base())) {
                let site = self.site_at(node + 1 + usize::from(i), Origin::Call(*d));
                self.sites[site as usize].advances = Self::first_var(args, 0);
                let store = Self::fresh(st, site);
                let value = Val {
                    pts: [Pt::Store(store), Pt::Null].into(),
                    corr: [store].into(),
                };
                self.bind(st, k, &value);
            }
        }
    }

    /// `@FR-B-Copy` — a tuple local bound from another one (`__ref_1 = t`, what a destructure
    /// and a tuple pattern read) names, in each member whose type borrows from `t`, the store
    /// that member of `t` names: a read through it after `t.0` was replaced is a use after the
    /// store's end.  `LOFT_RECORDS_NO_TUPLE_VIEW=1` leaves those members unfollowed.
    fn viewed_members(&self, x: u16, val: &Value, st: &State) -> Vec<(u16, Val)> {
        let function = &self.data.body(self.d_nr).variables;
        let (Value::Var(t), crate::data::Type::Tuple(ms)) = (val.unspan(), function.tp(x).base())
        else {
            return Vec::new();
        };
        if crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_TUPLE_VIEW").is_some()) {
            return Vec::new();
        }
        (0u16..)
            .zip(ms)
            .filter(|(_, tp)| tp.depend().contains(t))
            .filter_map(|(i, _)| {
                let from = member_key(*t, i).filter(|k| st.vars.contains_key(k))?;
                Some((member_key(x, i)?, Self::read(st, from)))
            })
            .collect()
    }

    /// A tuple literal (after its block's leading statements) bound into tuple local `x`: each
    /// member holds what its element names.  The caller checked every member has a key.
    fn bind_tuple_literal(
        &mut self,
        x: u16,
        prefix: &[Value],
        xs: &[Value],
        st: State,
    ) -> Option<(State, Val)> {
        let st = if prefix.is_empty() {
            st
        } else {
            self.seq(prefix, st)?.0
        };
        let (mut s, vals) = self.tuple_elems(xs, st)?;
        let answer = self.var_label(x).starts_with("__ret_");
        for (i, value) in vals.iter().enumerate() {
            let k = member_key(x, i as u16).expect("checked by the caller");
            self.bind(&mut s, k, value);
            if answer && let Value::Var(w) = xs[i].unspan() {
                self.answer_source.insert(k, *w);
            }
        }
        self.shapes_tuple_members(&mut s, x, xs);
        self.shapes_args_done(&mut s, xs);
        Some((s, Val::null()))
    }

    /// The statements before a value block's tail, the tail, and the releases the scope pass put
    /// after a tuple literal.  A tail that is no tuple literal is the last statement; a block of
    /// no statements is its own tail.
    fn tail_literal<'v>(
        &self,
        ops: &'v [Value],
        whole: &'v Value,
    ) -> (&'v [Value], &'v Value, &'v [Value]) {
        if let Some(at) = value_statement(self.data, ops)
            && matches!(ops[at].unspan(), Value::Tuple(_))
        {
            return (&ops[..at], &ops[at], &ops[at + 1..]);
        }
        match ops.split_last() {
            Some((last, init)) => (init, last, &[]),
            None => (&[], whole, &[]),
        }
    }

    /// A tuple's null init is its members': a later pass of a loop finds none of what the pass
    /// before left in them.
    fn empty_members(&mut self, st: &mut State, arm: crate::bind_lowering::FirstArm, x: u16) {
        if !matches!(arm, crate::bind_lowering::FirstArm::TupleNull) {
            return;
        }
        let held: Vec<u16> = super::member_keys(x)
            .filter(|k| st.vars.contains_key(k))
            .collect();
        for k in held {
            self.bind(st, k, &Val::null());
        }
    }

    /// The store a collection local's null init gives it: empty until something is stored in it.
    fn null_init_store(&mut self, s: &mut State, node: &Value) -> Val {
        let val = self.copied(s, node);
        for k in Self::stores_of(&val.pts) {
            self.stands_empty(s, k);
        }
        val
    }

    /// `k` is the store a null gave a collection: a placeholder until something is put in.
    fn stands_empty(&mut self, s: &mut State, k: SKey) {
        if super::placeholder_on() {
            self.sites[k.site as usize].of_null = true;
            s.placeholders.insert(k);
        }
    }

    /// [`Self::assign`] once a tuple local's members are settled.
    fn assign_bound(
        &mut self,
        node: &Value,
        x: u16,
        val: &Value,
        st: State,
    ) -> Option<(State, Val)> {
        use crate::bind_lowering::FirstArm;
        let data = self.data;
        let function = &data.body(self.d_nr).variables;
        // A tuple literal into a tuple local: each member holds what its element names, and
        // the tuple's own release of a member (`OpFreeRef(t.i)`) ends it.
        // The literal may be the tail of a value block (a call's record unboxed into a stack
        // tuple: `{ __ref_2 = mp(k); (OpGetField(__ref_2, …), …) }`); its leading statements
        // run first, and the scope's releases after it (`OpFreeRef(__disp_1)`) once it is bound.
        let (prefix, lit, releases): (&[Value], &Value, &[Value]) = match val.unspan() {
            Value::Block(b) => self.tail_literal(&b.operators, val),
            Value::Insert(ops) => self.tail_literal(ops, val),
            _ => (&[], val, &[]),
        };
        // A value BRANCH (an `if`, or a `match`'s block ending in its `if` chain) whose tails are
        // tuple literals binds the members on each arm.
        if !matches!(lit.unspan(), Value::Tuple(_))
            && matches!(function.tp(x).base(), crate::data::Type::Tuple(_))
            && member_key(x, 15).is_some()
            && branch_ends_in_tuples(self.data, function, val)
        {
            let prev = self.tuple_target.replace(x);
            let out = self.eval(val, st);
            self.tuple_target = prev;
            return out.map(|(s, _)| (s, Val::null()));
        }
        if let Value::Tuple(xs) = lit.unspan()
            && matches!(function.tp(x).base(), crate::data::Type::Tuple(_))
            && u16::try_from(xs.len())
                .ok()
                .and_then(|n| member_key(x, n.saturating_sub(1)))
                .is_some()
        {
            let (s, bound) = self.bind_tuple_literal(x, prefix, xs, st)?;
            let s = if releases.is_empty() {
                s
            } else {
                self.seq(releases, s)?.0
            };
            return Some((s, bound));
        }
        if self
            .first_sets
            .contains(&(std::ptr::from_ref(node) as usize))
        {
            let arm = crate::bind_lowering::first_arm(data, self.d_nr, function, x, val);
            // @FR-O-Proxy asks oracle — the records' own reading; it drives no emission.
            if let FirstArm::RecordVarCopy { src, .. } = arm
                && function.uses(src) == 1
                && function.proxy_says_owned(src)
                && !function.is_argument(src)
                && !function.is_captured(src)
            {
                // The move: `x` takes `src`'s store, and `src`'s free is dropped.
                self.moved_away.insert(src);
                let value = Self::read(&st, src);
                let mut s = st;
                self.bind(&mut s, x, &value);
                return Some((s, Val::null()));
            }
            let (mut s, value) = self.eval(val, st)?;
            let bound = match arm {
                // A fn-ref holds the closure record its build names (`FnRef(_, w)` reads `w`),
                // so its first bind holds that store as a reassignment does.  One read out of a
                // record this function was handed (a cascade's `__held_fn`) is that record's
                // to release, not a store of this frame's.
                FirstArm::FnRef if value.pts.iter().any(|p| matches!(p, Pt::Store(_))) => value,
                // …and a copy of a fn PARAMETER names the closure record the caller built.
                FirstArm::FnRef if super::fn_param_copy(function, val, &value) => Val {
                    pts: value
                        .pts
                        .iter()
                        .copied()
                        .filter(|p| matches!(p, Pt::Param(_) | Pt::Null))
                        .collect(),
                    corr: BTreeSet::new(),
                },
                FirstArm::FnRef => Val::null(),
                FirstArm::Text
                | FirstArm::RefVar
                | FirstArm::RefNull
                | FirstArm::IterNull
                | FirstArm::NullableVectorNull
                | FirstArm::TupleNull => Val::null(),
                // A keyed local's null init gives it a keyed store of its own, as a vector
                // local's does (`gen_set_first_keyed_null`).
                // The code generator's own answer (`bind_lowering::vector_null_mints`,
                // `keyed_null_mints`): a lift temporary, a lazy buffer or a borrowed view gets no
                // store at its null init.
                FirstArm::VectorNull | FirstArm::KeyedNull if null_init_mints(arm, function, x) => {
                    self.null_init_store(&mut s, node)
                }
                FirstArm::VectorNull | FirstArm::KeyedNull => Val::null(),
                FirstArm::RecordCopyCall { .. }
                | FirstArm::RecordVarCopy { .. }
                | FirstArm::ElementCopy { .. }
                | FirstArm::TupleElementCopy { .. } => {
                    self.copied_sharing(&mut s, node, function.tp(x), &value)
                }
                FirstArm::CallCopy { .. } | FirstArm::NullableCallCopy { .. } => {
                    if crate::use_analysis::call_return_frees_source(data, self.d_nr, val) {
                        Self::consume(&mut s, &value);
                        self.unprotected_source_free(&mut s, val, &value);
                    }
                    let copy = self.copied(&mut s, node);
                    self.move_held(&mut s, val, &value, &copy);
                    copy
                }
                FirstArm::CallRefJoin { .. }
                | FirstArm::NullableCallJoin { .. }
                | FirstArm::CallJoin { .. }
                | FirstArm::OpaqueCallRef { .. } => self.join_bound(&mut s, arm, x, node, &value),
                FirstArm::CallAdopt | FirstArm::Plain => value,
            };
            self.bind(&mut s, x, &bound);
            self.empty_members(&mut s, arm, x);
            return Some((s, Val::null()));
        }
        self.reassign(node, x, val, st)
    }

    /// What a runtime-join bind leaves in `x`: its own copy, and beside it every store the
    /// join adopted while another variable held it ([`Self::join_adopts_held`]).
    pub(super) fn join_bound(
        &mut self,
        s: &mut State,
        arm: crate::bind_lowering::FirstArm,
        x: u16,
        node: &Value,
        value: &Val,
    ) -> Val {
        self.tuple_witness(s, arm, value);
        let held = Self::join_adopts_held(s, arm, x, value);
        let mut owned = value.clone();
        owned.corr.retain(|k| !held.contains(k));
        Self::join_leaves_witness(s, Self::join_base(arm), &mut owned);
        Self::consume(s, &owned);
        // `@FR-B-Copy` — both writers reset `x` to the null sentinel before the copy arm
        // (`gen_set_first_ref_join`, the C writer's `loft_ref_null`), so the copy is a store of
        // its own on every pass, never the earlier pass's refilled: a witness still naming that
        // one names the OLDER store ([`reset_copies_fresh`]).
        let mut bound = self.copied_into(s, node, !reset_copies_fresh());
        // Adopted on the paths where the value names them, so they stay correlated with the
        // bound value as they were with the source.
        bound
            .corr
            .extend(held.iter().copied().filter(|k| value.corr.contains(k)));
        bound.pts.extend(held.into_iter().map(Pt::Store));
        if let crate::bind_lowering::FirstArm::CallRefJoin { base, .. }
        | crate::bind_lowering::FirstArm::NullableCallJoin { base, .. }
        | crate::bind_lowering::FirstArm::CallJoin { base, .. } = arm
        {
            bound.pts.extend(Self::join_adopts_slots(s, base, value));
        }
        bound
    }

    /// The record a parameter's stored reference names (`Pt::Slot`) beside a join's witness
    /// that does not name it: `OpBindOrCopy` compares store numbers, finds the linked record
    /// outside the witness's store and ADOPTS it, so `x` names the caller's record from here
    /// on (`@FR-H-RefHome`, loft#2916: a link read handed to a joining callee, the holder `g`
    /// the witness).  A witness naming the slot itself — the link bound to a temp — copies it.
    /// A join on no one base copies everything.  `LOFT_RECORDS_NO_JOIN_ADOPT_SLOT=1` reads
    /// such a record as copied.
    pub(super) fn join_adopts_slots(s: &State, base: u16, value: &Val) -> Vec<Pt> {
        if base == u16::MAX
            || crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_JOIN_ADOPT_SLOT").is_some())
        {
            return Vec::new();
        }
        let witness = Self::pts(s, base);
        value
            .pts
            .iter()
            .copied()
            .filter(|p| matches!(p, Pt::Slot(..)) && !witness.contains(p))
            .collect()
    }

    /// The witness of a join at a first bind; `u16::MAX` for none.
    fn join_base(arm: crate::bind_lowering::FirstArm) -> u16 {
        use crate::bind_lowering::FirstArm;
        match arm {
            FirstArm::CallRefJoin { base, .. }
            | FirstArm::NullableCallJoin { base, .. }
            | FirstArm::CallJoin { base, .. } => base,
            _ => u16::MAX,
        }
    }

    /// `@FR-H-FreeAll` — a join COPIES what lies in its witness's store, and the original stays
    /// the witness's to release: it leaves `owned`, which the bind consumes.  Consumed, a local
    /// answered through a temporary of its own (`__ret_1 = if c { t } else { null }`) was
    /// released by nobody and no finding said so (loft#3500).
    /// `LOFT_RECORDS_NO_JOIN_LEAVES_WITNESS=1` consumes it.
    pub(super) fn join_leaves_witness(s: &State, base: u16, owned: &mut Val) {
        if base == u16::MAX
            || crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_JOIN_LEAVES_WITNESS").is_some())
        {
            return;
        }
        let witness = Self::pts(s, base);
        owned.corr.retain(|k| !witness.contains(&Pt::Store(*k)));
    }

    /// A runtime join copies only what lies in its witness's store and ADOPTS everything
    /// else.  A store the value names that ANOTHER variable holds (a branch arm's call that
    /// answered into the frame's own buffer) is therefore `x`'s as well from here on, not a
    /// store consumed into `x`'s copy: the two holders' frees are one store's, which is the
    /// fault to report.  Answers those stores.
    /// `LOFT_RECORDS_NO_JOIN_ADOPT_HELD=1` reads every join as a copy.
    pub(super) fn join_adopts_held(
        s: &State,
        arm: crate::bind_lowering::FirstArm,
        x: u16,
        value: &Val,
    ) -> Vec<SKey> {
        use crate::bind_lowering::FirstArm;
        let (FirstArm::CallRefJoin { base, .. }
        | FirstArm::NullableCallJoin { base, .. }
        | FirstArm::CallJoin { base, .. }) = arm
        else {
            return Vec::new();
        };
        Self::join_adopts_held_on(s, base, x, value)
    }

    /// [`Self::join_adopts_held`] for a join on `base`, at a first bind or a reassignment: the
    /// analysis's placeholder names (the displaced value a reassignment parks, `OLD_NAME`) are no
    /// other holder.
    pub(super) fn join_adopts_held_on(s: &State, base: u16, x: u16, value: &Val) -> Vec<SKey> {
        if crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_JOIN_ADOPT_HELD").is_some()) {
            return Vec::new();
        }
        let witness = if base == u16::MAX {
            Pts::new()
        } else {
            Self::pts(s, base)
        };
        Self::stores_of(&value.pts)
            .into_iter()
            .filter(|k| {
                !witness.contains(&Pt::Store(*k))
                    && s.vars.iter().any(|(&w, p)| {
                        w != x && w != base && w < OLD_NAME && p.contains(&Pt::Store(*k))
                    })
            })
            .collect()
    }

    /// A native's answer, as its DECLARATION says it — the one thing known of a function with
    /// no body, and the author's statement rather than a fact the code generator derived:
    /// `-> T[p]` answers a view of parameter `p` (`fn field(self: const JsonValue, …) ->
    /// JsonValue[self]`), so it names what that argument names and owns nothing; a heap answer
    /// of a native whose parameters hold no store at all is a store of its own (`json_parse`).  Read as unknown,
    /// a local bound from a view of a lifted native answer was freed beside the lift and no
    /// finding could say so.  `LOFT_RECORDS_NO_NATIVE_ANSWERS=1` reads every native as unknown.
    /// One row a `par` body reads (`n_parallel_buf_get_ref(idx)`): where the worker answers its
    /// element (summary `Arg(0)`), the row IS the element, a record inside the iterated vector's
    /// store, so the body owns none of it — a free of it ends the caller's vector, which the
    /// later reads and the vector's own free then meet.  A worker answering a store of its own
    /// hands it to the par buffer, which `n_parallel_buf_drop_ref` releases: the records do not
    /// follow that buffer, so such a row (and a row outside any queue) stays unknown.
    pub(super) fn par_row(&self, st: &State) -> Val {
        match st.par_open.iter().rev().find(|q| q.refs) {
            Some(q) if self.summaries.get(&q.worker) == Some(&Summary::Arg(0)) => Val {
                pts: q.input.pts.clone(),
                corr: BTreeSet::new(),
            },
            _ => Val::unknown(),
        }
    }

    pub(super) fn native_answer(
        &mut self,
        node: &Value,
        d: u32,
        vals: &[Val],
        s: &mut State,
    ) -> Val {
        if crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_NATIVE_ANSWERS").is_some()) {
            return Val::unknown();
        }
        let def = self.data.def(d);
        if matches!(
            def.name(),
            "n_hash_sorted" | "n_radix_sorted" | "n_spatial_range" | "n_trie_prefix"
        ) {
            return vals.first().map_or_else(Val::unknown, |v| Val {
                pts: v.pts.clone(),
                corr: BTreeSet::new(),
            });
        }
        let deps = def.returned().depend();
        let viewed: Vec<usize> = deps
            .iter()
            .map(|&p| usize::from(p))
            .filter(|&i| i < def.attributes.len() && !def.attributes[i].label().starts_with("__"))
            .collect();
        if viewed.is_empty() {
            // Only a PUBLIC declaration none of whose parameters holds a store: a native handed a
            // record or a collection may answer into it without saying so (the keyed runtime's
            // own helpers do), and a private one may answer a buffer the runtime keeps.
            let holds_no_store = def.pub_visible
                && def.attributes.iter().all(|a| {
                    crate::data::is_scalar(a.typedef.base())
                        || matches!(a.typedef.base(), crate::data::Type::Text(_))
                });
            if !deps.is_empty() || !holds_no_store {
                return Val::unknown();
            }
            let site = self.site(node, Origin::Call(d));
            let k = Self::fresh(s, site);
            return Val {
                pts: [Pt::Store(k)].into(),
                corr: [k].into(),
            };
        }
        let mut pts = Pts::new();
        for i in viewed {
            match vals.get(i) {
                Some(v) => pts.extend(v.pts.iter().copied()),
                None => return Val::unknown(),
            }
        }
        Val {
            pts,
            corr: BTreeSet::new(),
        }
    }

    /// A join whose witness is a TUPLE slot (`use_analysis::join_witness_members` names no
    /// member): the slot holds no store, so the comparison cannot tell a member the callee
    /// handed back from one it minted — the member is adopted beside its holder and released
    /// twice (loft#2471).
    pub(super) fn tuple_witness(
        &mut self,
        s: &State,
        arm: crate::bind_lowering::FirstArm,
        value: &Val,
    ) {
        use crate::bind_lowering::FirstArm;
        let (FirstArm::CallRefJoin { base, .. }
        | FirstArm::NullableCallJoin { base, .. }
        | FirstArm::CallJoin { base, .. }) = arm
        else {
            return;
        };
        let function = &self.data.body(self.d_nr).variables;
        if base == u16::MAX
            || !matches!(function.tp(base).base(), crate::data::Type::Tuple(_))
            || crate::use_analysis::join_witness_members(function, base)
                .is_some_and(|m| !m.is_empty())
        {
            return;
        }
        let name = self.var_name(base);
        for k in Self::stores_of(&value.pts) {
            if info_of(s, k).has(LIVE) {
                self.find(
                    "re-free",
                    k.site,
                    format!(
                        "a join's witness `{name}` is a tuple: no store to compare, so a member \
                         handed back is adopted beside its holder and released twice"
                    ),
                );
            }
        }
    }

    /// `x = val` where `x` already holds a slot: the displaced store's free, then the arm.
    /// The variable the `&` link `x` was installed on (`x = OpCreateStack(t)`), when every
    /// install of `x` names that one variable; `None` for a link to a field or an element, or
    /// one re-pointed between variables.
    pub(super) fn link_install(&self, x: u16) -> Option<u16> {
        self.link_install_from(x, &mut Vec::new())
    }

    /// `link_install`, `seen` holding the links already followed: `m = &l` of a local link
    /// `l` names `l`'s own target (`@FR-B-Ref-Write`: a whole write through `m` is a write of
    /// the place `l` names), so the chain is followed, each link once.
    fn link_install_from(&self, x: u16, seen: &mut Vec<u16>) -> Option<u16> {
        if seen.contains(&x) {
            return None;
        }
        seen.push(x);
        let data = self.data;
        // A link to a store-backed kind: a scalar or text link holds no store to release.  A
        // fn-ref is one: a capturing closure's value names its record's store, so a write
        // through `pd: &fn() = &g` lands that record in `g` (B-Ref-Intro/1454).
        // `LOFT_RECORDS_NO_FN_LINK_INSTALL=1` leaves a fn link unfollowed.
        let crate::data::Type::RefVar(inner) = data.body(self.d_nr).variables.tp(x).base() else {
            return None;
        };
        let fn_link = matches!(inner.base(), crate::data::Type::Function(..))
            && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_FN_LINK_INSTALL").is_some());
        if !(fn_link
            || matches!(
                inner.base(),
                crate::data::Type::Vector(..)
                    | crate::data::Type::Reference(..)
                    | crate::data::Type::Enum(_, true, _)
                    | crate::data::Type::Iterator(..)
            )
            || crate::data::is_keyed(inner.base()))
        {
            return None;
        }
        let mut target: Option<u16> = None;
        let mut other = false;
        let mut via: Vec<u16> = Vec::new();
        let vars = &data.body(self.d_nr).variables;
        walk_link_installs(
            &data.body(self.d_nr).code,
            x,
            data,
            vars,
            &mut target,
            &mut other,
            &mut via,
        );
        for l in via {
            match self.link_install_from(l, seen) {
                Some(t) if target.is_none_or(|p| p == t) => target = Some(t),
                _ => other = true,
            }
        }
        if other { None } else { target }
    }

    /// A whole write `x = val` THROUGH the link `x` to the variable `t` (`@FR-B-Ref-Write`):
    /// the value lands in `t`, and the code generator releases the store `t` displaced unless
    /// the new value lives in it — the slot move's write-back (`OpMoveSlotRef`) or the
    /// stash / install / `OpFreeRefIfDistinct` — where the place the link names owns its store
    /// (`Function::link_write_releases`; a by-value parameter is never linked whole,
    /// `@FR-B-Ref-Source`).  A read of `x` in `val` reads
    /// `t`.  A child read (`x = &x.next`) stays in `t`'s store when the child is present and
    /// leaves `t` null when it is absent, so the release is the absent path's alone.
    pub(super) fn link_write(
        &mut self,
        x: u16,
        t: u16,
        val: &Value,
        st: State,
    ) -> Option<(State, Val)> {
        let data = self.data;
        let function = &data.body(self.d_nr).variables;
        let crate::data::Type::RefVar(inner) = function.tp(x).base() else {
            return None;
        };
        let owned = matches!(
            crate::use_analysis::ownership_of(data, self.d_nr, val),
            crate::use_analysis::Own::Owned
        );
        // The code generator's own test (`state/codegen.rs`'s `amp_displaces`): an owned value
        // of a store-backed kind, or any record.  What a `&` parameter displaces is the
        // caller's to give up (`@FR-F-ParamRef`), which no store here records; a plain
        // parameter is not released at all, unless the cure is switched off.
        let store_kind = matches!(
            inner.base(),
            crate::data::Type::Vector(..)
                | crate::data::Type::Reference(..)
                | crate::data::Type::Enum(_, true, _)
                | crate::data::Type::Iterator(..)
        ) || crate::data::is_keyed(inner.base());
        let releases = ((store_kind && owned) || inner.heap_def_nr().is_some())
            && function.link_write_releases(x)
            && !(function.is_argument(t)
                && matches!(function.tp(t).base(), crate::data::Type::RefVar(_)));
        let mut st = st;
        let old = Self::pts(&st, t);
        st.vars.insert(x, old.clone());
        super::pairs::forget_var(&mut st, x);
        for k in Self::stores_of(&old) {
            if let Some(info) = st.stores.get_mut(&k)
                && let Some(c) = info.cover.as_mut()
            {
                c.insert(x);
            }
        }
        // The link reads its target: where a store `t` names is ended, the link may name it.
        for k in Self::stores_of(&old) {
            if let Some(info) = st.stores.get_mut(&k)
                && info.has(ENDED)
                && let Some(sn) = info.stale.as_mut()
            {
                sn.insert(x);
            }
        }
        let (mut s, value) = self.eval(val, st)?;
        let child_read = matches!(val.unspan(),
            Value::Call(d, _) if data.def(*d).name() == "OpRefFromChildRec");
        // The graphs read the same write once the bind has bound the link (`shapes_link_write`);
        // a child read's release is the absent path's alone, which they do not split.
        self.link_written = Some((x, t, releases && !child_read));
        // The link reads what its target holds, so both are bound to the written value.
        let s = if !releases {
            // `@FR-F-ParamRef` — a link to a `&` PARAMETER writes the caller's place: the value
            // is the caller's from here, as at a whole write through the parameter itself.
            // `LOFT_RECORDS_NO_LINK_PARAM_HAND_ON=1` leaves it held by the link.
            if function.is_argument(t)
                && matches!(function.tp(t).base(), crate::data::Type::RefVar(_))
                && !crate::env_once!(
                    std::env::var_os("LOFT_RECORDS_NO_LINK_PARAM_HAND_ON").is_some()
                )
            {
                Self::hand_on(&mut s, &value);
            }
            self.bind(&mut s, t, &value);
            self.bind(&mut s, x, &value);
            s
        } else if child_read {
            let mut present = s.clone();
            self.bind(&mut present, t, &value);
            self.bind(&mut present, x, &value);
            let mut absent = s;
            self.end(&mut absent, t, "the link write-back", true);
            self.bind(&mut absent, t, &Val::null());
            self.bind(&mut absent, x, &Val::null());
            join_arms(&present, &absent)
        } else {
            // Released only where the new value is not in it: the stores the value names stay.
            // What `t` names is read AFTER the value: a value minted at the site `t`'s store
            // came from (a loop's second pass) renames that store to its older generation, so
            // the names read before would take the new store for the one displaced
            // (`LOFT_RECORDS_LINK_OLD_BEFORE_VALUE=1` reads them before).
            let old = if crate::env_once!(
                std::env::var_os("LOFT_RECORDS_LINK_OLD_BEFORE_VALUE").is_some()
            ) {
                old
            } else {
                Self::pts(&s, t)
            };
            let gone: BTreeSet<SKey> = Self::stores_of(&old)
                .into_iter()
                .filter(|k| !value.pts.contains(&Pt::Store(*k)))
                .collect();
            if !old.iter().all(|p| value.pts.contains(p)) {
                self.end_only(&mut s, t, "the link write-back", true, Some(&gone));
            }
            self.bind(&mut s, t, &value);
            self.bind(&mut s, x, &value);
            s
        };
        Some((s, Val::null()))
    }

    /// The reassignments that are not `bind_lowering`'s arms: a write through a local link, the
    /// write-back of a `&` parameter, a lazy buffer's mint.  `Err` hands the state back.
    pub(super) fn reassign_special(
        &mut self,
        node: &Value,
        x: u16,
        val: &Value,
        st: State,
    ) -> Result<Option<(State, Val)>, Box<State>> {
        let data = self.data;
        let function = &data.body(self.d_nr).variables;
        let installs = matches!(val.unspan(), Value::Call(d, _)
            if matches!(data.def(*d).name(), "OpCreateStack" | "OpVarRef"));
        // `@FR-F-ParamRef` — an OWNED value written through a slot link (`OpSetSlotRef` with
        // `COPY_FREE_SOURCE`): copied into the field the cell names and its store released
        // there, or moved into the caller's variable.  Either way the frame gives it up.
        if !installs
            && data.slot_link_def(function.tp(x)).is_some()
            && matches!(
                crate::use_analysis::ownership_of(data, self.d_nr, val),
                crate::use_analysis::Own::Owned
            )
        {
            let Some((mut s, value)) = self.eval(val, st) else {
                return Ok(None);
            };
            Self::hand_on(&mut s, &value);
            return Ok(Some((s, Val::null())));
        }
        if let Some(t) = self.link_install(x)
            && !installs
        {
            return Ok(self.link_write(x, t, val, st));
        }
        // `@FR-F-ParamRef` — a whole write through a `&` PARAMETER is the write-back: the
        // value is the caller's from here (handed on), and the store it displaced is the
        // caller's to release (the generator's stash / install / `OpFreeRefIfDistinct`).
        if function.is_argument(x)
            && matches!(function.tp(x).base(), crate::data::Type::RefVar(_))
            && !matches!(val.unspan(), Value::Call(d, _)
                if matches!(data.def(*d).name(), "OpCreateStack" | "OpVarRef"))
        {
            let shown = Self::pts(&st, x);
            let Some((mut s, value)) = self.eval(val, st) else {
                return Ok(None);
            };
            // `@FR-B-Copy`, `@FR-O-Owner` — a RECORD written whole through a `&` is
            // the caller's binding from here, so it must be a store no other owner holds.  A
            // value that is ANOTHER argument's store (`out = args[1]!`, a view of `x`) leaves
            // the caller's local naming that argument's record: it aliases it, and its release
            // frees the store under its owner.  The generator copies such a place
            // (`Parser::amp_rhs_is_place`); a value still naming a parameter here is the defect.
            if matches!(function.tp(x).base(), crate::data::Type::RefVar(inner)
                    if inner.heap_def_nr().is_some()
                        || matches!(inner.base(), crate::data::Type::Iterator(..)))
                && let Some(Pt::Param(p)) = value
                    .pts
                    .iter()
                    .find(|pt| matches!(pt, Pt::Param(p) if *p != x))
                && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_AMP_PARAM_STORE").is_some())
            {
                let (name, owner) = (self.var_name(x), self.var_name(*p));
                self.find(
                    "wrong-end",
                    u32::MAX,
                    format!(
                        "`{name}` is written a store of the argument `{owner}`: the caller's \
                         local then names a record it does not own, and its release frees it"
                    ),
                );
            }
            // `@FR-L-CapOwn` — a closure this frame wrote through the same `&fn` link before
            // never reached the caller: the write displaces it, and it is this frame's again,
            // held by whatever still names it (its `___clos_N`, which the frame releases).
            // Only a store this frame made; the caller's own value (`Param`) stays the caller's.
            // `LOFT_RECORDS_NO_LINK_TAKE_BACK=1` leaves it handed on.
            if matches!(function.tp(x).base(), crate::data::Type::RefVar(inner)
                    if matches!(inner.base(), crate::data::Type::Function(..)))
                && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_LINK_TAKE_BACK").is_some())
            {
                for k in Self::stores_of(&shown) {
                    if value.pts.contains(&Pt::Store(k)) {
                        continue;
                    }
                    let holders: Vec<u16> = s
                        .vars
                        .iter()
                        .filter(|&(&w, p)| w != x && p.len() == 1 && p.contains(&Pt::Store(k)))
                        .map(|(&w, _)| w)
                        .collect();
                    if let Some(info) = s.stores.get_mut(&k)
                        && info.has(HANDED)
                        && !info.has(ENDED)
                        && !holders.is_empty()
                    {
                        info.status = (info.status & !HANDED) | LIVE;
                        info.live.extend(holders);
                    }
                }
            }
            Self::hand_on(&mut s, &value);
            // …and a read of the link from here answers what was written through it: the
            // caller's variable now holds it (`__fklink_N = out` after `out = h` names `h`'s
            // closure record).  Handed on, the store takes no live holder from this.
            // `LOFT_RECORDS_NO_LINK_READS_WRITE=1` leaves the link reading the parameter.
            // Inside a loop the link keeps reading the parameter: a write on some passes only
            // (`if i == 0 { p = f }`) joins into "the caller's value or this pass's closure",
            // and nothing here ties that choice back to the pass, so the read would split the
            // releases that guard on it both ways (L-CapKeep/1636, three findings more).
            if self.loops.is_empty()
                && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_LINK_READS_WRITE").is_some())
            {
                self.bind(&mut s, x, &value);
            }
            return Ok(Some((s, Val::null())));
        }
        // An owned vector's or a lazy buffer's later `Set(v, Null)` makes its store (`set_var`).
        if crate::bind_lowering::vector_null_mints_at(function, x, val) {
            let mut st = st;
            let site = self.site(node, Origin::Mint);
            let k = Self::fresh(&mut st, site);
            self.stands_empty(&mut st, k);
            let minted = Val {
                pts: [Pt::Store(k)].into(),
                corr: [k].into(),
            };
            self.bind(&mut st, x, &minted);
            return Ok(Some((st, Val::null())));
        }
        Err(Box::new(st))
    }

    /// Does a displaced free's witness `w` keep the store `x` displaces?  The runtime keeps it
    /// when the witness names it.  A null `x` frees nothing, so the null `x` may also hold (a
    /// loop's first pass) is no reason to free: the two are compared without it.
    pub(super) fn witness_keeps(st: &State, x: u16, w: u16) -> bool {
        let held: Pts = Self::pts(st, x)
            .into_iter()
            .filter(|p| *p != Pt::Null)
            .collect();
        let named: Pts = Self::pts(st, w)
            .into_iter()
            .filter(|p| *p != Pt::Null)
            .collect();
        if held.is_empty() {
            return false;
        }
        // …or every store `x` holds is one `w` names wherever it is live (`live`): a buffer
        // refilled in place across a loop's passes names this pass's store or the one an earlier
        // pass left, and `x` bound from it last pass names that one — the same store on every
        // path where it exists (tuple_match's `mc`).  `LOFT_RECORDS_NO_LIVE_WITNESS=1` asks for
        // the two sets to be equal.
        held == named
            || (!crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_LIVE_WITNESS").is_some())
                && held.iter().all(|p| match p {
                    Pt::Store(k) => named.contains(p) && info_of(st, *k).live.contains(&w),
                    _ => false,
                }))
    }

    pub(super) fn reassign(
        &mut self,
        node: &Value,
        x: u16,
        val: &Value,
        st: State,
    ) -> Option<(State, Val)> {
        use crate::bind_lowering::{DisplacedFree, ReArm};
        let data = self.data;
        let function = &data.body(self.d_nr).variables;
        let st = match self.reassign_special(node, x, val, st) {
            Ok(done) => return done,
            Err(st) => *st,
        };
        let rb = match self.rebinds.get(&(std::ptr::from_ref(node) as usize)) {
            Some(rb) => *rb,
            None => crate::bind_lowering::re_bind(data, self.d_nr, function, x, val),
        };
        let mut st = st;
        // A keyed local assigned null is cleared IN PLACE (`B0`): the code generator emits no
        // displaced free for it (`Codegen::generate_set_inner` returns at that arm).
        if let DisplacedFree::Pre { witness } = rb.free
            && rb.arm != ReArm::KeyedNull
        {
            let witnesses: Vec<u16> = witness.into_iter().chain(rb.entry_w).collect();
            self.shapes_displaced(&mut st, x, &witnesses);
            let keep = witness
                .into_iter()
                .chain(rb.entry_w)
                .any(|w| Self::witness_keeps(&st, x, w));
            if !keep {
                self.end(&mut st, x, "the displaced free", true);
            }
        }
        let (mut s, value) = self.eval(val, st)?;
        // What `x` held, read AFTER the value: a call that makes a store at a site `x`'s old
        // store came from moves that store to the older generation (`fresh`), and a key read
        // before it would name the new store instead (a loop's `fixed = step(i)`).
        let old = Self::pts(&s, x);
        // Parked in the state while the arm runs: a copy that mints at the site `x`'s old store
        // came from moves it to the older generation, and a key kept outside the state would
        // then name the new store (a loop's `class = pick(class, c)`).
        s.vars.insert(OLD_NAME, old.clone());
        // A copy reads every record of its source: a source that names a store already freed
        // is read after its end (`@FR-O-Detach`: a rebind of a by-value parameter that freed its
        // store before copying out of a view of it, `cur = cur.next`).
        if let ReArm::VarCopy { src, .. } = rb.arm {
            self.use_var(&s, src, "a copy");
        }
        let bound = match rb.arm {
            ReArm::KeyedNull => Self::read(&s, x),
            // `OpBindOrCopy` copies what lies in the witness's store and adopts the rest, as at
            // a first bind (`join_bound`): a store another variable holds, adopted here, has two
            // owners (loft#2511: a lift bound from a stored reference's referent).
            ReArm::Join { base, .. } => {
                let held = Self::join_adopts_held_on(&s, base, x, &value);
                let mut owned = value.clone();
                owned.corr.retain(|k| !held.contains(k));
                Self::join_leaves_witness(&s, base, &mut owned);
                Self::consume(&mut s, &owned);
                // `@FR-B-Copy` — with the old store stashed for its free after the bind, both
                // writers reset `x` before the copy arm (`OpInitRefSentinel`, the C writer's
                // `loft_ref_null`), so the copy is a store of its own on every pass and the
                // stashed one is not refilled: a witness still naming it names the OLDER
                // store ([`reset_copies_fresh`]).
                let fresh = rb.free == DisplacedFree::Stash && reset_copies_fresh();
                let mut bound = self.copied_into(&mut s, node, !fresh);
                bound
                    .corr
                    .extend(held.iter().copied().filter(|k| value.corr.contains(k)));
                bound.pts.extend(held.into_iter().map(Pt::Store));
                bound.pts.extend(Self::join_adopts_slots(&s, base, &value));
                bound
            }
            ReArm::OpaqueCallRef { .. } => {
                Self::consume(&mut s, &value);
                self.copied(&mut s, node)
            }
            ReArm::CallCopy { .. } => {
                let copy = self.call_copy_bound(&mut s, node, x, val, &value, &old, rb);
                self.move_held(&mut s, val, &value, &copy);
                copy
            }
            // `@FR-O-Witness` — a witnessed local owns nothing its slot names (its witness does),
            // so both writers reset the slot before the copy (`OpInitRef`, the C writer's
            // `fresh_unless_owned`): the copy is a store of its own, never the one the witness
            // still names ([`reset_copies_fresh`]).
            ReArm::VarCopy { .. }
                if reset_copies_fresh()
                    && data.body(self.d_nr).variables.owner_witness(x).is_some() =>
            {
                self.copied_into(&mut s, node, false)
            }
            ReArm::VarCopy { .. } | ReArm::ElementCopy { .. } => self.copied(&mut s, node),
            ReArm::Plain => value,
        };
        let old = s.vars.remove(&OLD_NAME).unwrap_or(old);
        // A plain stashed free (`ReBind::stash_distinct`) releases the stash even where the new
        // value names it: a later use of that value is then a use after end.
        if rb.free == DisplacedFree::Stash
            && rb.arm != ReArm::KeyedNull
            && (bound.pts != old || rb.stash_distinct)
        {
            self.stashed_free(&mut s, x, &old, &bound, rb.stash_distinct);
            return Some((s, Val::null()));
        }
        self.bind(&mut s, x, &bound);
        Some((s, Val::null()))
    }

    /// What a call copy (arm R2b) leaves in `x`: the copy's source-free consumes the answer, and
    /// the copy lands in `x`'s own store where the code generator re-initialises it in place, in
    /// a store of its own everywhere else.
    #[expect(
        clippy::too_many_arguments,
        reason = "reassign's state, passed through unchanged"
    )]
    fn call_copy_bound(
        &mut self,
        s: &mut State,
        node: &Value,
        x: u16,
        val: &Value,
        value: &Val,
        old: &Pts,
        rb: crate::bind_lowering::ReBind,
    ) -> Val {
        use crate::bind_lowering::DisplacedFree;
        // The copy arm resets `x`'s slot before the call unless `ReBind::resets_after_call`
        // says it waits; a call that reads `x` is then handed the null sentinel, and the store
        // `x` held is left with no owner (`@FR-O-Detach`).
        if rb.rhs_reads_v
            && !rb.exchange
            && !rb.resets_after_call()
            && let Some(k) = Self::stores_of(old).first()
        {
            let name = self.var_name(x);
            self.find(
                "reset-read",
                k.site,
                format!(
                    "`{name}` is reset before the call that reads it: the call is handed null \
                     and the store `{name}` held is never released"
                ),
            );
        }
        if crate::use_analysis::call_return_frees_source(self.data, self.d_nr, val) {
            Self::consume(s, value);
            if rb.free != DisplacedFree::Stash {
                self.unprotected_source_free(s, val, value);
            }
            // The copy's source-free releases what the call answered, and a call that
            // reads `x` may answer `x`'s own store.  Unprotected (`ReBind::protects_old`),
            // that store is then released by the copy AND by the stashed free after it.
            let x_arg =
                crate::use_analysis::bracketed_ref_args(self.data, self.d_nr, val).contains(&x);
            if rb.free == DisplacedFree::Stash
                && rb.copies_into_fresh()
                && rb.rhs_reads_v
                && x_arg
                && !rb.protects_old(x_arg)
                && let Some(k) = Self::stores_of(old).first()
            {
                let name = self.var_name(x);
                self.find(
                    "re-free",
                    k.site,
                    format!(
                        "`{name}`'s old store is released by the copy's source-free and \
                         again by the stashed free"
                    ),
                );
            }
        }
        // A stashed local re-initialises its own store in place after the call unless
        // the copy lands in a fresh store (`ReBind::copies_into_fresh`, the code
        // generator's own answer); anything else starts from a fresh one.
        // An exchange (`ReBind::exchange`, STORE_MODEL D43) keeps `x`'s store too: the
        // answer moves into it and the old tree leaves with the released slot.
        let in_place = (rb.free == DisplacedFree::Stash && !rb.copies_into_fresh()) || rb.exchange;
        let stores = Self::stores_of(old).len();
        if in_place && stores == 1 && old.len() == 1 {
            Val {
                pts: old.clone(),
                corr: Self::stores_of(old).into_iter().collect(),
            }
        } else if in_place && stores > 1 && stores == old.len() {
            // Whichever store `x` holds on this path takes the value, and none is left: a loop
            // whose other arm gave `x` a store of its own (`cur = match cur { C { a } =>
            // id(a[0]!), _ => Z }`).
            Self::read(s, x)
        } else if in_place && stores > 0 && old.contains(&Pt::Null) && stores + 1 == old.len() {
            // A path that gave `x` nothing yet (`if a { r = mk(5); }  if b { r = lent(g); }`)
            // takes a store of its own, and the others the one `x` holds there.
            let held = Self::read(s, x);
            let mut cp = self.copied_into(s, node, true);
            cp.pts
                .extend(held.pts.into_iter().filter(|p| *p != Pt::Null));
            cp.corr.extend(held.corr);
            cp
        } else {
            // Outside the in-place case (a stash re-initialised in place, an exchange) the
            // code generator resets the slot before the copy's `OpDatabase` — before the
            // call (`OpInitRef`), or after it on the fresh path — so the copy is a store
            // of its own ([`reset_copies_fresh`]).
            self.copied_into(s, node, in_place || !reset_copies_fresh())
        }
    }

    /// The stashed old reference of a reassignment, freed unless the new value names the
    /// same store, with `x` bound to the new value.  A `plain` free (`ReBind::stash_distinct`)
    /// asks no question: it releases every store the stash may name.
    pub(super) fn stashed_free(
        &mut self,
        s: &mut State,
        x: u16,
        old: &Pts,
        bound: &Val,
        plain: bool,
    ) {
        // `@FR-F-ParamHeap` — a visible parameter names the caller's store and is never rebound
        // (`@FR-F-ParamNoAssign`); a stash that still names it, rebound to a value that cannot
        // be that store: the guard (`OpFreeRefIfDistinct(old, new)`) is
        // distinct on every path, so the stashed free releases the caller's store.  A rebind's
        // own detach nulls the slot first; this is the rebind that lost it.  `LOFT_RECORDS_NO_STASHED_PARAM_END=1` leaves it unreported.
        if old.len() == 1
            && let Some(Pt::Param(p)) = old.iter().next()
            && !bound.pts.contains(&Pt::Param(*p))
            && !bound.pts.iter().any(|q| matches!(q, Pt::Unknown))
            && self.visible_param(*p)
            && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_STASHED_PARAM_END").is_some())
        {
            let name = self.var_name(x);
            self.find(
                "wrong-end",
                u32::MAX,
                format!("`{name}` is rebound, and the stashed free releases the caller's store"),
            );
        }
        let tmp = u16::MAX;
        s.vars.insert(tmp, old.clone());
        for k in Self::stores_of(old) {
            if let Some(info) = s.stores.get_mut(&k)
                && info.live.contains(&x)
            {
                info.live.insert(tmp);
            }
        }
        // A store `x` handed to a moved variant (`call.rs`: ended and handed under `x`) that the
        // new value cannot name: the callee released it or answered it as the new value's
        // store, so the stashed free releases it a second time.
        for k in Self::stores_of(old) {
            let info = info_of(s, k);
            if info.has(ENDED)
                && info.has(HANDED)
                && info.ended.contains(&x)
                && !bound.pts.contains(&Pt::Store(k))
            {
                let name = self.var_name(x);
                self.find(
                    "re-free",
                    k.site,
                    format!(
                        "`{name}` is rebound, and the stashed free releases the store it moved \
                         into the call"
                    ),
                );
            }
        }
        self.bind(s, x, bound);
        let shared: Vec<SKey> = Self::stores_of(old)
            .into_iter()
            .filter(|k| !plain && bound.pts.contains(&Pt::Store(*k)))
            .collect();
        if shared.is_empty() {
            self.end(s, tmp, "the stashed free", false);
        } else {
            // A store the new value may name too is freed on the paths where it does not:
            // where `x` named it on every path it was live, it stays live exactly where
            // `x` names it now (`none = rec(k - 1, none)`, answering `none` or a fresh store).
            let rest: BTreeSet<SKey> = Self::stores_of(old)
                .into_iter()
                .filter(|k| !shared.contains(k))
                .collect();
            if !rest.is_empty() {
                self.end_only(s, tmp, "the stashed free", false, Some(&rest));
            }
            for k in &shared {
                let Some(info) = s.stores.get_mut(k) else {
                    continue;
                };
                if info.has(LIVE) && (old.len() == 1 || info.live.contains(&tmp)) {
                    info.status |= ENDED;
                    info.live.insert(x);
                }
            }
        }
        s.vars.remove(&tmp);
        for info in s.stores.values_mut() {
            forget_holder(info, tmp);
            info.ended.remove(&tmp);
        }
    }

    /// A copy's source-free (`COPY_FREE_SOURCE`) releases what the call answered unless a store
    /// compare spares it: a store of the answer that no witnessed argument names
    /// (`use_analysis::protectable_ref_args`, the code generator's own list) ends here.  The
    /// arguments are read after the call (`@FR-O-Move`: a `&` argument the callee re-points
    /// holds another store than the one it answers).
    pub(super) fn unprotected_source_free(&mut self, st: &mut State, call: &Value, value: &Val) {
        let protected: BTreeSet<SKey> =
            crate::use_analysis::bracketed_ref_args(self.data, self.d_nr, call)
                .into_iter()
                .flat_map(|a| Self::stores_of(&Self::pts(st, a)))
                .collect();
        let freed: BTreeSet<SKey> = Self::stores_of(&value.pts)
            .into_iter()
            .filter(|k| !protected.contains(k) && !value.corr.contains(k))
            .filter(|k| info_of(st, *k).has(LIVE))
            .collect();
        if freed.is_empty() {
            return;
        }
        st.vars.insert(FREED_NAME - 1, value.pts.clone());
        self.end_only(
            st,
            FREED_NAME - 1,
            "the copy's source-free",
            true,
            Some(&freed),
        );
        st.vars.remove(&(FREED_NAME - 1));
    }

    pub(super) fn seq(&mut self, ops: &[Value], st: State) -> Option<(State, Val)> {
        let mut cur = (st, Val::null());
        let ret_temp = self.answers_into.take();
        let value_at = ret_temp.and_then(|_| {
            ops.iter()
                .rposition(|op| !(self.is_void_call(op) || self.is_void_release(op)))
        });
        let level = self.shapes_level_enter();
        for (i, op) in ops.iter().enumerate() {
            self.delivered_over(op, ops.get(i + 1), &cur.0);
            self.read_emptied(op, ops.get(i + 1), &cur.0);
            let value = cur.1;
            self.shapes_keep_value(&mut cur.0, level);
            self.pending.push(value.pts.clone());
            self.answers_into = ret_temp.filter(|_| value_at == Some(i));
            let next = self.eval(op, cur.0);
            self.answers_into = None;
            self.pending.pop();
            let Some(next) = next else {
                self.shapes_level_leave(None, level);
                return None;
            };
            cur = next;
            if self.traced {
                self.trace(op, &cur.0);
            }
            // A block's value is its last value-producing statement's: the cleanup frees the
            // scope pass places after it (`{ if … ; OpFreeRefIfDistinct(…) }`) run while the
            // value waits, and answer nothing.
            if self.is_void_call(op) || self.is_void_release(op) {
                cur.1 = value;
            }
            if self.statement_like(op) {
                self.shapes_restore_value(&mut cur.0, level);
            }
        }
        self.shapes_level_leave(Some(&mut cur.0), level);
        Some(cur)
    }

    /// The statement a value answers through its blocks: a block's last statement that is
    /// not a void call or a release (`seq`, which runs the scope's frees while the value
    /// waits).  A block whose statements all answer nothing is its own value.
    pub(super) fn block_value<'v>(&self, val: &'v Value) -> &'v Value {
        let mut v = val.unspan();
        while let Value::Block(b) = v
            && let Some(op) = b
                .operators
                .iter()
                .rev()
                .find(|op| !(self.is_void_call(op) || self.is_void_release(op)))
        {
            v = op.unspan();
        }
        v
    }

    /// A statement that answers no value: a bind, a void call, a release, an inserted
    /// statement, or a test whose arms are such statements.  The graphs keep the block's
    /// value across it (`shapes.rs`, the value register).
    pub(super) fn statement_like(&self, op: &Value) -> bool {
        match op.unspan() {
            Value::Set(..) | Value::Line(_) => true,
            // An arm that ends in a value of its own (`{ __lift_1 = f(…); __lift_1 }`) answers it.
            Value::Insert(ops) => ops.last().is_none_or(|last| self.statement_like(last)),
            Value::Call(..) => self.is_void_call(op) || self.is_void_release(op),
            Value::If(_, t, e) => {
                self.is_void_release(op)
                    || (self.statement_like(t)
                        && (self.statement_like(e) || matches!(e.unspan(), Value::Null)))
            }
            _ => false,
        }
    }

    /// The trace's pair relation: each kept pair of places, and its combinations (`=` one
    /// store).
    fn trace_pairs(&self, o: &mut String, st: &State) {
        let key = |k: &SKey| format!("#{}{}", k.site, if k.older { "'" } else { "" });
        if !st.rel.is_empty() {
            o.push_str("\n    pairs:");
            let pt = |p: &Pt| match p {
                Pt::Store(k) => key(k),
                Pt::Null => "null".to_string(),
                other => format!("{other:?}"),
            };
            let place = |p: &super::pairs::Place| match p {
                super::pairs::Place::Var(x) => self.var_name(*x),
                super::pairs::Place::Slot(r, off) => format!("{}@{off}", self.var_name(*r)),
            };
            for ((p, q), cs) in &st.rel {
                let combos: Vec<String> = cs
                    .iter()
                    .map(|(r, a, b, same)| {
                        let rec = if *r == Pt::Null {
                            String::new()
                        } else {
                            format!("{}:", pt(r))
                        };
                        format!("{rec}{}{}{}", pt(a), if *same { "=" } else { "," }, pt(b))
                    })
                    .collect();
                let _ = write!(o, " ({},{})[{}]", place(p), place(q), combos.join(" "));
            }
        }
    }

    /// `LOFT_STORE_TRACE=<fn substring>`: each statement of a matching function, with what
    /// every variable names, every store's statuses and holders, and every closure record's
    /// capture slots (with the stores live only through them) after it.
    pub(super) fn trace(&self, op: &Value, st: &State) {
        let names = |s: &BTreeSet<u16>| s.iter().map(|v| self.var_name(*v)).collect::<Vec<_>>();
        let key = |k: &SKey| format!("#{}{}", k.site, if k.older { "'" } else { "" });
        let mut o: String = format!("{op:?}").chars().take(110).collect();
        o.push_str("\n    vars:");
        for (v, p) in &st.vars {
            let pts: Vec<String> = p
                .iter()
                .map(|p| match p {
                    Pt::Store(k) => key(k),
                    other => format!("{other:?}"),
                })
                .collect();
            let _ = write!(o, " {}={{{}}}", self.var_name(*v), pts.join(","));
        }
        // The stored references each holder names (`@FR-H-RefHome`): stores, and parameters
        // whose own record it names.
        if !st.points.is_empty() || !st.linked.is_empty() {
            o.push_str("\n    points:");
            for (h, p) in &st.points {
                let ks: Vec<String> = Self::stores_of(p).iter().map(key).collect();
                let _ = write!(o, " {}->{{{}}}", self.var_name(*h), ks.join(","));
            }
            for (h, p) in &st.linked {
                let _ = write!(o, " {}->params{:?}", self.var_name(*h), names(p));
            }
        }
        o.push_str("\n    stores:");
        for (k, i) in &st.stores {
            let alts: Vec<Vec<String>> = i.alts.iter().map(names).collect();
            let _ = write!(
                o,
                " {}:st{} live{:?} alts{alts:?} end{:?}",
                key(k),
                i.status,
                names(&i.live),
                names(&i.ended)
            );
            if let Some(c) = &i.cover {
                let _ = write!(o, " cover{:?}", names(c));
            }
            if !i.handed_by.is_empty() {
                let _ = write!(o, " handed{:?}", names(&i.handed_by));
            }
            // The record correlations: captured by, and non-null / null wherever it is live.
            if !i.captured_by.is_empty() || !i.live_some.is_empty() || !i.live_null.is_empty() {
                let _ = write!(
                    o,
                    " cap{:?} some{:?} null{:?}",
                    names(&i.captured_by),
                    names(&i.live_some),
                    names(&i.live_null)
                );
            }
        }
        if !st.slots.is_empty() {
            o.push_str("\n    slots:");
            for (k, m) in &st.slots {
                for (off, v) in m {
                    let pts: Vec<String> = v
                        .pts
                        .iter()
                        .map(|p| match p {
                            Pt::Store(k) => key(k),
                            other => format!("{other:?}"),
                        })
                        .collect();
                    let corr: Vec<String> = v.corr.iter().map(key).collect();
                    let _ = write!(
                        o,
                        " {}@{off}={{{}}}corr{{{}}}",
                        key(k),
                        pts.join(","),
                        corr.join(",")
                    );
                }
            }
        }
        self.trace_pairs(&mut o, st);
        if st.shapes.active() {
            let _ = write!(o, "\n    {}", self.shapes_show(&st.shapes));
        }
        eprintln!("[store-trace] {o}");
    }

    /// A call to an operator or function that answers nothing (a free, a set).
    /// A release statement after a block's value (`op_sets::is_release_statement`, the one
    /// reading the C and rustc writers share): the value waits past it.
    pub(super) fn is_void_release(&self, op: &Value) -> bool {
        crate::op_sets::is_release_statement(self.data, op)
            || crate::op_sets::is_release_guard(self.data, op)
    }

    /// A call that answers nothing.  A step and a look declare no result, as the item's type is
    /// the generator's, and answer one all the same (`@FR-G-Next`, `@FR-I-Peek`).
    pub(super) fn is_void_call(&self, op: &Value) -> bool {
        let Value::Call(d, _) = op.unspan() else {
            return false;
        };
        (*d as usize) < self.data.definitions.len()
            && !matches!(self.data.def(*d).name(), "OpCoroutineNext" | "OpCursorPeek")
            && matches!(self.data.def(*d).returned().base(), crate::data::Type::Void)
    }

    pub(super) fn run_loop(&mut self, body: &[Value], st: State) -> Option<(State, Val)> {
        // The first passes on their own (`peeled_passes`), each from the state the one before
        // left: the null a variable has before its first bind, and the store it held before
        // the loop, never meet the state of a later pass at the head (a lazy buffer's mint, a
        // store rebound away, a closure built per pass).  Their exits — the zero-pass one
        // included — join the others.
        let around = Self::shapes_operands(&st);
        let mut exits: Option<State> = None;
        let mut from = st;
        let mut head = None;
        for _ in 0..peeled_passes() {
            self.loops.push((None, None));
            from.hooked_this_pass.clear();
            let out = self.seq(body, from);
            let (mut brk, mut cont) = self.loops.pop().unwrap_or_default();
            for left in [&mut brk, &mut cont].into_iter().flatten() {
                self.shapes_operands_left(left, &around);
            }
            exits = join_opt(exits, brk);
            head = join_opt(out.map(|(s, _)| s), cont);
            let Some(h) = &head else {
                break;
            };
            from = h.clone();
        }
        let Some(mut head) = head else {
            return exits.map(|s| (s, Val::null()));
        };
        self.normalize(&mut head);
        head.hooked_this_pass.clear();
        for pass in 0..LOOP_PASSES {
            self.loops.push((None, None));
            let mut pass_in = head.clone();
            pass_in.hooked_this_pass.clear();
            let out = self.seq(body, pass_in);
            let (mut brk, mut cont) = self.loops.pop().unwrap_or_default();
            for left in [&mut brk, &mut cont].into_iter().flatten() {
                self.shapes_operands_left(left, &around);
            }
            exits = join_opt(exits, brk);
            let again = join_opt(join_opt(Some(head.clone()), out.map(|(s, _)| s)), cont)
                .expect("the head state is a path");
            let mut again = again;
            self.normalize(&mut again);
            // A pass's own hooks are no fact of the head: each pass starts with none.
            again.hooked_this_pass.clear();
            if again == head || self.imprecise {
                break;
            }
            if pass + 1 == LOOP_PASSES {
                self.imprecise = true;
            }
            head = again;
        }
        exits.map(|s| (s, Val::null()))
    }

    /// The elements of a tuple literal bound into a tuple local's members: a nested tuple
    /// literal is part of its member, so it answers the stores it holds rather than handing
    /// them on (`n = ((S { … }, 22), 8)`).
    pub(super) fn tuple_elems(&mut self, xs: &[Value], st: State) -> Option<(State, Vec<Val>)> {
        let mut s = st;
        let mut vals = Vec::with_capacity(xs.len());
        for x in xs {
            if let Value::Tuple(inner) = x.unspan() {
                let (s2, parts) = self.tuple_elems(inner, s)?;
                s = s2;
                let mut whole = Val::null();
                for p in parts {
                    whole.pts.extend(p.pts);
                    whole.corr.extend(p.corr);
                }
                if whole.pts.len() > 1 {
                    whole.pts.remove(&Pt::Null);
                }
                vals.push(whole);
            } else if self.tail_is_tuple(x) {
                // A member moved out of another tuple (`u = t`): a block ending in the
                // member's own tuple literal.  Its tail is joined like a bare nested literal.
                let target = self.tuple_target.take();
                let out = self.eval_member_block(x, s);
                self.tuple_target = target;
                let (s2, v) = out?;
                s = s2;
                vals.push(v);
            } else {
                let (s2, vs) = self.args(std::slice::from_ref(x), s)?;
                s = s2;
                vals.extend(vs);
            }
        }
        Some((s, vals))
    }

    /// Is `v` a block or insert whose value is a tuple literal?
    pub(super) fn tail_is_tuple(&self, v: &Value) -> bool {
        let ops = match v.unspan() {
            Value::Block(bl) => &bl.operators,
            Value::Insert(ops) => ops,
            _ => return false,
        };
        value_statement(self.data, ops)
            .is_some_and(|at| matches!(ops[at].unspan(), Value::Tuple(_)))
    }

    /// Evaluate a [`Self::tail_is_tuple`] block with its tail read as a member.
    pub(super) fn eval_member_block(&mut self, v: &Value, st: State) -> Option<(State, Val)> {
        let ops = match v.unspan() {
            Value::Block(bl) => &bl.operators,
            Value::Insert(ops) => ops,
            _ => return self.eval(v, st),
        };
        let at = value_statement(self.data, ops)?;
        let mut s = st;
        for op in &ops[..at] {
            s = self.eval(op, s)?.0;
        }
        self.member_tuple = true;
        let out = self.eval(&ops[at], s);
        self.member_tuple = false;
        let (mut s, value) = out?;
        for op in &ops[at + 1..] {
            s = self.eval(op, s)?.0;
        }
        Some((s, value))
    }

    /// Is member `i` of tuple variable `t` a store reference?
    /// Is member `i` of tuple local `t` itself a tuple?
    pub(super) fn member_is_nested_tuple(&self, t: u16, i: u16) -> bool {
        let vars = &self.data.body(self.d_nr).variables;
        t < vars.count()
            && matches!(vars.tp(t).base(), crate::data::Type::Tuple(elems)
                if elems.get(i as usize).is_some_and(|e| matches!(e.base(), crate::data::Type::Tuple(_))))
    }

    pub(super) fn member_is_fn(&self, t: u16, i: u16) -> bool {
        let vars = &self.data.body(self.d_nr).variables;
        t < vars.count()
            && matches!(vars.tp(t).base(), crate::data::Type::Tuple(elems)
                if elems.get(i as usize).is_some_and(|e| matches!(e.base(), crate::data::Type::Function(..))))
    }

    /// `@FR-L-CapOwn` — each member of tuple local `t` where a return answers the tuple: its
    /// key, whether it is a function, and what it names: the closure records go to the caller, each
    /// with what it captured, as those of a tuple literal answered in place do
    /// (`{ __ret_1 = (fn…, 1); <releases>; return __ret_1 }`).  Empty for any other local, and
    /// for a tuple no member of which is a function.
    fn fn_members_answered(&self, st: &State, t: u16) -> Vec<(u16, bool, Val)> {
        if crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_TUPLE_FN_FRESH").is_some()) {
            return Vec::new();
        }
        let members: Vec<(u16, bool, Val)> = Self::members(st, t)
            .into_iter()
            .map(|(k, _)| (k, self.member_is_fn(t, k & 15), Self::read(st, k)))
            .collect();
        if members.iter().any(|(_, is_fn, _)| *is_fn) {
            members
        } else {
            Vec::new()
        }
    }

    /// Is the tuple member expression `x` a fn-ref: a fn local, a lambda's build, or a call
    /// answering one?
    pub(super) fn value_is_fn(&self, x: &Value) -> bool {
        let is_fn = |t: &crate::data::Type| matches!(t.base(), crate::data::Type::Function(..));
        match x.unspan() {
            Value::Var(v) => {
                let vars = &self.data.body(self.d_nr).variables;
                *v < vars.count() && is_fn(vars.tp(*v))
            }
            Value::Block(b) => is_fn(&b.result),
            Value::Call(d, _) => is_fn(self.data.def(*d).returned()),
            _ => false,
        }
    }

    pub(super) fn member_is_heap(&self, t: u16, i: u16) -> bool {
        let vars = &self.data.body(self.d_nr).variables;
        t < vars.count()
            && matches!(vars.tp(t).base(), crate::data::Type::Tuple(elems)
                if elems.get(i as usize).is_some_and(|e| crate::data::is_dbref(e.base())))
    }

    /// A user function's arguments: a tuple literal argument is the callee's to READ, so its
    /// members' stores stay with the caller, who releases them (a call-minted member is lifted
    /// into a temp the scope pass frees) — where a tuple literal elsewhere hands them on.
    pub(super) fn user_call_args(
        &mut self,
        args: &[Value],
        st: State,
    ) -> Option<(State, Vec<Val>)> {
        let mut s = st;
        let mut vals = Vec::with_capacity(args.len());
        for a in args {
            // A block ending in the literal (`{ __ref_8 = tp; (OpGetField(__ref_8, …), …) }`, a
            // boxed tuple unboxed into the argument) runs its leading statements first.
            let (prefix, lit): (&[Value], &Value) = match a.unspan() {
                Value::Block(b) => match b.operators.split_last() {
                    Some((last, init)) if matches!(last.unspan(), Value::Tuple(_)) => (init, last),
                    _ => (&[], a),
                },
                Value::Insert(ops) => match ops.split_last() {
                    Some((last, init)) if matches!(last.unspan(), Value::Tuple(_)) => (init, last),
                    _ => (&[], a),
                },
                _ => (&[], a),
            };
            if let Value::Tuple(xs) = lit.unspan() {
                if !prefix.is_empty() {
                    s = self.seq(prefix, s)?.0;
                }
                let target = self.tuple_target.take();
                let parts = self.tuple_elems(xs, s);
                self.tuple_target = target;
                let (s2, parts) = parts?;
                s = s2;
                let mut whole = Val::null();
                for p in parts {
                    whole.pts.extend(p.pts);
                }
                if whole.pts.len() > 1 {
                    whole.pts.remove(&Pt::Null);
                }
                vals.push(whole);
            } else {
                let (s2, vs) = self.args(std::slice::from_ref(a), s)?;
                s = s2;
                vals.extend(vs);
            }
        }
        Some((s, vals))
    }

    /// Evaluate call arguments left to right.  A bare variable argument is a use of its
    /// store.
    pub(super) fn args(&mut self, args: &[Value], st: State) -> Option<(State, Vec<Val>)> {
        let target = self.tuple_target.take();
        let member = std::mem::take(&mut self.member_tuple);
        let out = self.args_inner(args, st);
        self.tuple_target = target;
        self.member_tuple = member;
        out
    }

    pub(super) fn args_inner(&mut self, args: &[Value], st: State) -> Option<(State, Vec<Val>)> {
        let mut s = st;
        let mut vals = Vec::with_capacity(args.len());
        for a in args {
            let (mut s2, value) = self.eval(a, s)?;
            self.shapes_arg(&mut s2, a);
            if let Value::Var(x) = a.unspan() {
                self.use_var(&s2, *x, "a call");
                // A tuple is handed over by its members: each is read where the tuple is
                // (loft#3793).  `LOFT_RECORDS_NO_TUPLE_USE=1` reads the name alone.
                if !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_TUPLE_USE").is_some()) {
                    for (m, _) in Self::members(&s2, *x) {
                        self.use_var(&s2, m, "a call");
                    }
                }
            } else if matches!(a.unspan(), Value::Block(_))
                && let Some(x) = Self::tail_var(a)
                && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_TAIL_USE").is_some())
            {
                // A value block answering a variable — a null check's `{#ncr …; x}`, which a
                // nullable local is read through — reads that variable as the bare spelling
                // does.  `LOFT_RECORDS_NO_TAIL_USE=1` counts the bare spelling only.
                self.use_var(&s2, x, "a call");
            }
            if !self.releasing
                && let Some(h) = Self::tail_var(a)
            {
                self.use_points(&s2, h);
            }
            vals.push(value);
            s = s2;
        }
        Some((s, vals))
    }

    pub(super) fn summary_of(&self, pts: &Pts) -> Summary {
        let mut out = Summary::Bottom;
        for p in pts {
            let one = match p {
                Pt::Null => Summary::Bottom,
                Pt::Store(k) => match self.sites[k.site as usize].origin {
                    Some(Origin::MintInto(i)) => Summary::Buf(i),
                    _ => Summary::Fresh,
                },
                Pt::Param(v) => self
                    .params
                    .iter()
                    .position(|x| x == v)
                    .map_or(Summary::Unknown, |i| Summary::Arg(i as u16)),
                Pt::Slot(v, off) => self
                    .params
                    .iter()
                    .position(|x| x == v)
                    .map_or(Summary::Unknown, |i| Summary::Slot(i as u16, *off)),
                Pt::Unknown => Summary::Unknown,
            };
            out = out.join(one);
        }
        out
    }

    pub(super) fn first_var(args: &[Value], i: usize) -> Option<u16> {
        args.get(i).and_then(|a| {
            if let Value::Var(x) = a.unspan() {
                Some(*x)
            } else {
                None
            }
        })
    }

    /// The variable a place is rooted at: `h`, or `h` under field selections (`h.s`, a
    /// struct enum's inline variant).
    /// `@FR-I-Replace` — past a guarded `walk switch` the walk is on its copy on EVERY path:
    /// the guard skips the switch only where an earlier pass already made it.  The records do
    /// not keep the guard's flag across a loop's join, so they re-state the switch's effect on
    /// both arms: a vector walk's view names the copy (the switch's last `view = copy`), and a
    /// keyed walk steps the copy (`OpReplaceKeyed(src, copy)`).
    fn past_walk_switch(&mut self, then_v: &Value, out: (State, Val)) -> Option<(State, Val)> {
        let Value::Block(b) = then_v.unspan() else {
            return Some(out);
        };
        if b.name != "walk switch" {
            return Some(out);
        }
        let (mut st, val) = out;
        for op in &b.operators {
            match op.unspan() {
                Value::Set(view, cp) if matches!(cp.unspan(), Value::Var(_)) => {
                    let (s, _) = self.eval(&Value::Set(*view, cp.clone()), st)?;
                    st = s;
                }
                Value::Call(d, a)
                    if self.data.def(*d).name() == "OpReplaceKeyed"
                        && let Some(src) = Self::root_var(a.first(), self.ops.get_field)
                        && let Some(Value::Var(cp)) = a.get(1).map(Value::unspan) =>
                {
                    self.shapes_walk_onto(&mut st, src, *cp);
                }
                _ => {}
            }
        }
        Some((st, val))
    }

    /// `@FR-G-Call` — the frame of the generator call `value` reads the closure it is called
    /// through, and each closure it is handed, at every advance: whoever holds the handle
    /// (`holder`) points at them, so a closure the frame ended is a read after its end at the next
    /// step, or where the holder leaves.  A handle put into a holder brings what it points at.
    /// Asked after the call: a closure the generator's frame took (`OpCoroutineAdopt`) is the
    /// name's no more.  `LOFT_RECORDS_NO_FRAME_CLOSURE=1` reads no closure through a handle.
    pub(super) fn frame_reads(&self, s: &mut State, holder: u16, value: &Value) {
        if crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_FRAME_CLOSURE").is_some()) {
            return;
        }
        let function = &self.data.body(self.d_nr).variables;
        let is_fn = |v: u16| {
            v < function.count() && matches!(function.tp(v).base(), crate::data::Type::Function(..))
        };
        let mut read: Vec<u16> = Vec::new();
        let args = match value.tail().unspan() {
            Value::Var(h)
                if *h < function.count()
                    && *h != holder
                    && matches!(function.tp(*h).base(), crate::data::Type::Iterator(..)) =>
            {
                Self::carry_points(s, *h, holder);
                return;
            }
            Value::Call(d, args)
                if matches!(
                    self.data.def(*d).name(),
                    "OpCoroutineAdopt" | "OpCoroutineRetain"
                ) =>
            {
                return self.frame_reads(s, holder, &args[0]);
            }
            Value::Call(d, args) if self.is_generator(*d) => args,
            Value::CallRef(f, args)
                if matches!(function.tp(*f).base(), crate::data::Type::Function(_, ret, ..)
                    if matches!(ret.base(), crate::data::Type::Iterator(..))) =>
            {
                read.push(*f);
                args
            }
            _ => return,
        };
        read.extend(args.iter().filter_map(Self::tail_var).filter(|&v| is_fn(v)));
        let stores: Pts = read
            .into_iter()
            .flat_map(|v| Self::stores_of(&Self::pts(s, v)))
            .map(Pt::Store)
            .collect();
        if !stores.is_empty() {
            s.points.entry(holder).or_default().extend(stores);
        }
    }

    pub(super) fn root_var(place: Option<&Value>, get_field: u32) -> Option<u16> {
        match place?.unspan() {
            Value::Var(x) => Some(*x),
            Value::Call(op, args) if *op == get_field => Self::root_var(args.first(), get_field),
            _ => None,
        }
    }

    /// `@FR-H-RefHome` — a copy of holder `src` into `dst` (a record, a collection, or a
    /// callee's copy between two arguments): `dst` points where `src` did, and carries the
    /// parameters' references `src` carried.
    pub(super) fn carry_points(s: &mut State, src: u16, dst: u16) {
        if let Some(p) = s.points.get(&src).cloned() {
            s.points.entry(dst).or_default().extend(p);
        }
        if let Some(c) = s.carried.get(&src).cloned() {
            s.carried.entry(dst).or_default().extend(c);
        }
        if let Some(c) = s.linked.get(&src).cloned() {
            s.linked.entry(dst).or_default().extend(c);
        }
    }

    /// `@FR-H-RefHome` — each element temporary bound in `body` (`_elm_1 = OpNewRecord(v, …)`)
    /// and the variable its collection is rooted at.  A temporary bound to elements of two
    /// different collections names neither: no entry, so its references stay its own, as
    /// before.  `LOFT_RECORDS_NO_ELEMENT_HOST=1` maps none.
    pub(super) fn element_hosts(&self, body: &Value) -> BTreeMap<u16, u16> {
        let mut hosts: BTreeMap<u16, Option<u16>> = BTreeMap::new();
        if crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_ELEMENT_HOST").is_some()) {
            return BTreeMap::new();
        }
        body.walk(&mut |n| {
            if let Value::Set(x, val) = n
                && let Value::Call(op, args) = val.unspan()
                && self.data.def(*op).name() == "OpNewRecord"
            {
                let host = self.holder_root(args.first());
                let e = hosts.entry(*x).or_insert(host);
                if *e != host {
                    *e = None;
                }
            }
        });
        hosts
            .into_iter()
            .filter_map(|(x, h)| h.filter(|&h| h != x).map(|h| (x, h)))
            .collect()
    }

    /// Is `place`, which a reference is written into, a variable whose record has one field that
    /// can name another record?  Then what it named before is named no more.
    pub(super) fn writes_its_only_reference(&self, place: Option<&Value>) -> bool {
        use crate::data::Type;
        let Some(Value::Var(x)) = place.map(Value::unspan) else {
            return false;
        };
        if self.elem_hosts.contains_key(x) {
            return false;
        }
        let Type::Reference(d, _) = self.data.body(self.d_nr).variables.tp(*x).base() else {
            return false;
        };
        let holds = |t: &Type| {
            !matches!(
                t.base(),
                Type::Integer(_)
                    | Type::Float
                    | Type::Single
                    | Type::Boolean
                    | Type::Character
                    | Type::Text(_)
                    | Type::Enum(_, false, _)
            )
        };
        let fields = self.data.def(*d).attributes().iter();
        fields.filter(|a| holds(&a.typedef)).count() == 1
    }

    /// The holders whose reference a statement of `ops` sets to null point into the stores `gone`
    /// no more.
    fn references_cleared(&self, s: &mut State, ops: &[Value], gone: &[SKey]) {
        for op in ops {
            if let Value::Call(d, args) = op.unspan()
                && self.data.def(*d).name() == "OpSetDbRef"
                && let Some(Value::Call(n, _)) = args.get(2).map(Value::unspan)
                && self.data.def(*n).name() == "OpNullRefSentinel"
                && let Some(p) = self
                    .holder_root(args.first())
                    .and_then(|h| s.points.get_mut(&h))
            {
                p.retain(|x| !matches!(x, Pt::Store(k) if gone.contains(k)));
            }
        }
    }

    /// The variable a stored reference's HOLDER is rooted at, through field reads and element
    /// reads (`b.hs[i].r = …`): an element of a parameter's collection is the caller's record
    /// as the parameter is, and keeps the reference past this frame (`@FR-H-RefHome`).
    /// `LOFT_RECORDS_NO_ELEMENT_HOLDER=1` follows field reads only.
    pub(super) fn holder_root(&self, place: Option<&Value>) -> Option<u16> {
        match place?.unspan() {
            // An element temporary's references are held by its collection (`elem_hosts`).
            Value::Var(x) => {
                let mut h = *x;
                let mut steps = 0;
                while let Some(&c) = self.elem_hosts.get(&h)
                    && steps < 8
                {
                    h = c;
                    steps += 1;
                }
                Some(h)
            }
            Value::Call(op, args) if *op == self.ops.get_field => self.holder_root(args.first()),
            Value::Call(op, args)
                if matches!(
                    self.data.def(*op).name(),
                    "OpGetVector" | "OpGetVectorNullable"
                ) && !crate::env_once!(
                    std::env::var_os("LOFT_RECORDS_NO_ELEMENT_HOLDER").is_some()
                ) =>
            {
                self.holder_root(args.first())
            }
            // A `&` argument (`attach(OpCreateStack(m), w)`) names the variable it links, the
            // same place under the callee's name (`@FR-B-Ref-Uniform`).
            Value::Call(op, args)
                if super::helper_links() && self.data.def(*op).name() == "OpCreateStack" =>
            {
                self.holder_root(args.first())
            }
            _ => None,
        }
    }

    /// The variable a value block hands back as its tail (`{#Object __ref_p2_N = …;
    /// __ref_p2_N}`): a copy that frees such a source releases that variable's store.
    pub(super) fn tail_var(v: &Value) -> Option<u16> {
        match v.unspan() {
            Value::Var(x) => Some(*x),
            Value::Block(bl) => bl.operators.last().and_then(Self::tail_var),
            Value::Insert(ops) => ops.last().and_then(Self::tail_var),
            _ => None,
        }
    }
}

/// A copy the writers make after resetting the variable's slot lands in a store of its own:
/// the join binds (`OpBindOrCopy`'s copy arm, first bind and stashed rebind), a witnessed
/// local's whole-value copy, and a call copy that does not re-initialise its stashed store.  `LOFT_RECORDS_NO_RESET_COPY_FRESH=1` reads them as refilled in
/// place, as every other copy is.
fn reset_copies_fresh() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_RESET_COPY_FRESH").is_some())
}

impl Run<'_> {
    /// The record of an answered tuple that a yield takes apart (`coroutine_layout`).  Two members
    /// that view it are a double end (`@FR-H-FreeTwice`): the consumer releases each member by
    /// itself.  One that no member views has given its hooks away with its members
    /// (`@FR-H-DropOnce`), so the generator's plain release of it loses none.
    fn yielded_record(&mut self, st: &mut State, yielded: &Value) {
        if let Some(w) = crate::coroutine_layout::shared_by_members(self.data, yielded) {
            let name = self.var_name(w);
            self.find(
                "double-end",
                u32::MAX,
                format!(
                    "the yield hands over `{name}` once for each member that views it: the \
                     consumer releases one store more than once"
                ),
            );
        }
        if let Some(w) = crate::coroutine_layout::emptied_by_yield(self.data, yielded) {
            for k in Self::stores_of(&Self::pts(st, w)) {
                st.dropped.insert(k);
            }
        }
    }

    /// `(G-Own)` — what a yielded CALL of fn type hands the consumer: the closure record it
    /// answers, never a store a plain local holds.  Its answer names the stores the callee
    /// borrows (`mk(v, i)` names `v`'s), but the lambda captured a copy, so `v` stays the
    /// generator's.  A store kept is one no variable holds, or one held by a fn value, a
    /// closure record, a tuple, or a temp the yield hands over (`yield_handed_temps`); a store
    /// held by another local is dropped from the value, which can only leave an end the
    /// generator's own, never hand one over it does not own.  Any other fn value hands over
    /// all it names: a local's closure record is the generator's, which is the defect a
    /// handed-over end then shows (loft#2909).
    fn fn_yield_stores(&self, st: &State, value: &mut Val, handed: &[u16]) {
        let vars = &self.data.body(self.d_nr).variables;
        let kept_by_other = |k: SKey| {
            st.vars.iter().any(|(x, p)| {
                p.contains(&Pt::Store(k))
                    && !handed.contains(x)
                    && match vars.tp(*x).base() {
                        crate::data::Type::Function(..) | crate::data::Type::Tuple(..) => false,
                        crate::data::Type::Reference(r, _) => {
                            !self.data.def(*r).label().starts_with("__closure_")
                        }
                        _ => true,
                    }
            })
        };
        let drop: Vec<SKey> = Self::stores_of(&value.pts)
            .into_iter()
            .filter(|k| kept_by_other(*k))
            .collect();
        for k in drop {
            value.pts.remove(&Pt::Store(k));
            value.corr.remove(&k);
        }
    }

    /// `(G-Own)` — a yielded fn value naming what a parameter brought in (`yield p`) hands the
    /// consumer the closure record the CALLER built: each advance answers it, and the consumer
    /// releases it.  The positions go into this generator's carries (`Carries::yields`), which
    /// the caller's advance reads (loft#2909).  Only a generator of fn values: a yielded record
    /// is copied for the consumer.  `LOFT_RECORDS_NO_PARAM_YIELD=1` records none.
    fn yields_params(&mut self, value: &Val) {
        if crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_PARAM_YIELD").is_some())
            || !matches!(self.data.def(self.d_nr).returned().base(),
                crate::data::Type::Iterator(inner, ..)
                    if matches!(inner.base(), crate::data::Type::Function(..)))
        {
            return;
        }
        for pt in &value.pts {
            if let Pt::Param(p) = pt
                && let Some(at) = self.params.iter().position(|x| x == p)
                && let Ok(at) = u16::try_from(at)
            {
                self.yields_out.insert(at);
            }
        }
    }

    /// Does this generator yield a value that names no store (a number, a boolean, a
    /// character)?  Its consumer gets a copy, so the frame's stores stay as they were.
    fn scalar_yield(&self) -> bool {
        if crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_SCALAR_YIELD").is_some()) {
            return false;
        }
        matches!(self.data.def(self.d_nr).returned().base(),
            crate::data::Type::Iterator(inner, ..)
                if matches!(inner.base(),
                    crate::data::Type::Integer(..)
                        | crate::data::Type::Boolean
                        | crate::data::Type::Float
                        | crate::data::Type::Single
                        | crate::data::Type::Character))
    }

    /// The heap members of this generator's tuple locals, released at a stop or not: a frame with
    /// one is judged at each yield, so that a member the release passes over is a leak there.
    fn held_members(&self) -> Vec<u16> {
        let function = &self.data.body(self.d_nr).variables;
        (0..function.count())
            .filter(|&v| {
                !function.is_argument(v)
                    && matches!(function.tp(v).base(), crate::data::Type::Tuple(elems)
                        if elems.iter().any(crate::data::holds_dbref))
            })
            .collect()
    }

    /// `@FR-H-FreeTwice` — the consumer may stop the generator at this yield, and its frame
    /// then releases what its locals hold (`gen_facts::stopped_frame_release`, the one answer
    /// the code generator's release reads).  That release runs here over a copy of the state,
    /// through the frees the body's own run through, so a store it ends twice is a finding at
    /// the yield.  The copy is dropped, and with it every end it made: the frame that resumes
    /// holds what it held.  `LOFT_RECORDS_NO_STOP_AT_YIELD=1` skips it.
    pub(super) fn stop_at_yield(&mut self, st: &State) {
        if crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_STOP_AT_YIELD").is_some()) {
            return;
        }
        // A generator handle the frame was handed is held by it (`(G-Hold)`) and released with
        // it, but the records do not follow a generator handed on into another generator
        // (§ Call, generator frame): here it is the caller's, and its release is that cascade's.
        let function = &self.data.body(self.d_nr).variables;
        let release: Vec<(u16, Option<u16>)> =
            crate::gen_facts::stopped_frame_release(self.data, self.d_nr)
                .into_iter()
                .filter(|(v, _)| !function.is_argument(*v))
                .collect();
        let closures = crate::gen_facts::stopped_fn_locals(self.data, self.data.body(self.d_nr));
        let holds_a_closure = (0..function.count()).any(|v| {
            !function.is_argument(v)
                && matches!(function.tp(v).base(), crate::data::Type::Function(..))
        });
        let members = self.held_members();
        if release.is_empty() && members.is_empty() && !holds_a_closure {
            return;
        }
        let before: BTreeSet<Finding> = self.findings.keys().cloned().collect();
        let ends: Vec<BTreeSet<String>> = self.sites.iter().map(|s| s.ends.clone()).collect();
        let end_lines = self.end_lines.clone();
        let mut stop = st.clone();
        for (v, w) in release {
            // `(H-Drop)`: the drop routine the local's scope end runs, ahead of its free
            // (`gen_facts::stopped_cascade`) — a closure record's releases what it adopted.
            if let Some(d) =
                crate::gen_facts::stopped_cascade(self.data, self.data.body(self.d_nr), v)
            {
                let keep = stop.clone();
                stop = self
                    .eval(&Value::Call(d, vec![Value::Var(v)]), stop)
                    .map_or(keep, |(s, _)| s);
            }
            stop = match w {
                Some(w) => self.free_op(
                    self.ops.free_if_distinct,
                    &[Value::Var(v), Value::Var(w)],
                    stop,
                ),
                None => self.free_op(self.ops.free_ref, &[Value::Var(v)], stop),
            };
        }
        // `@FR-T-Record` — the stores the members of a tuple local hold.
        for (v, i) in crate::gen_facts::stopped_members(self.data, self.data.body(self.d_nr)) {
            let member = Value::TupleGet(v, i);
            if let Some(d) = crate::gen_facts::stopped_member_cascade(
                self.data,
                self.data.body(self.d_nr),
                (v, i),
            ) {
                let keep = stop.clone();
                stop = self
                    .eval(&Value::Call(d, vec![member.clone()]), stop)
                    .map_or(keep, |(s, _)| s);
            }
            stop = self.free_op(self.ops.free_ref, &[member], stop);
        }
        // `@FR-G-Call` — the closure a fn local holds, its captures with it.
        let drop_fn = self.data.def_nr("OpDropFnRef");
        for v in closures {
            let keep = stop.clone();
            stop = self
                .eval(&Value::Call(drop_fn, vec![Value::Var(v)]), stop)
                .map_or(keep, |(s, _)| s);
            stop = self.free_op(self.ops.free_ref, &[Value::Var(v)], stop);
            self.bind(&mut stop, v, &Val::null());
        }
        // What the stopped frame leaves live is a leak, as at any exit: a store a closure
        // record adopted stayed allocated when its release ran no cascade (P17-D8).
        // `LOFT_RECORDS_NO_STOP_LEAK=1` skips it.
        if !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_STOP_LEAK").is_some()) {
            self.exit(&mut stop, "a stop at this yield");
        }
        for (site, e) in self.sites.iter_mut().zip(ends) {
            site.ends = e;
        }
        self.end_lines = end_lines;
        let made: Vec<Finding> = self
            .findings
            .keys()
            .filter(|f| !before.contains(*f))
            .cloned()
            .collect();
        self.stop_found.extend(made);
    }
}

/// Is `a` a `&` parameter of this function (a `RefVar`, peeled of its `?`)?
fn names_link_param(a: &Value, vars: &crate::variables::Function) -> bool {
    let Value::Var(v) = a else { return false };
    vars.is_argument(*v) && matches!(vars.tp(*v).base(), crate::data::Type::RefVar(_))
}
/// Is `a` a local `&` link of this function (not a parameter)?
fn names_local_link(a: &Value, vars: &crate::variables::Function) -> bool {
    let Value::Var(v) = a else { return false };
    !vars.is_argument(*v) && matches!(vars.tp(*v).base(), crate::data::Type::RefVar(_))
}
/// `link_install_from`'s walk over the body: every install of `link`, read into `target`,
/// `other` (a re-point to a place no variable names) and `via` (the local links it copies).
fn walk_link_installs(
    node: &Value,
    link: u16,
    data: &Data,
    vars: &crate::variables::Function,
    target: &mut Option<u16>,
    other: &mut bool,
    via: &mut Vec<u16>,
) {
    if let Value::Set(set, rhs) = node
        && *set == link
    {
        match rhs.unspan() {
            Value::Call(op, args) if data.def(*op).name() == "OpCreateStack" => {
                match args.first().map(Value::unspan) {
                    Some(Value::Var(var)) if target.is_none_or(|p| p == *var) => {
                        *target = Some(*var);
                    }
                    _ => *other = true,
                }
            }
            // `l = &p` of a `&` PARAMETER `p` copies its pointer (`OpVarRef(p)`): the
            // link names the caller's place, as `p` does, so its whole write is `p`'s.
            // `LOFT_RECORDS_NO_LINK_PARAM_HAND_ON=1` reads it as a re-point.
            Value::Call(op, args)
                if data.def(*op).name() == "OpVarRef"
                    && !crate::env_once!(
                        std::env::var_os("LOFT_RECORDS_NO_LINK_PARAM_HAND_ON").is_some()
                    )
                    && args
                        .first()
                        .is_some_and(|a| names_link_param(a.unspan(), vars)) =>
            {
                match args.first().map(Value::unspan) {
                    Some(Value::Var(var)) if target.is_none_or(|p| p == *var) => {
                        *target = Some(*var);
                    }
                    _ => *other = true,
                }
            }
            // `m = &l` of a local link `l` copies its pointer: resolved below to the
            // place `l` names.  `LOFT_RECORDS_NO_LINK_CHAIN=1` reads it as a re-point.
            Value::Call(op, args)
                if data.def(*op).name() == "OpVarRef"
                    && !crate::env_once!(
                        std::env::var_os("LOFT_RECORDS_NO_LINK_CHAIN").is_some()
                    )
                    && args
                        .first()
                        .is_some_and(|a| names_local_link(a.unspan(), vars)) =>
            {
                if let Some(Value::Var(l)) = args.first().map(Value::unspan)
                    && !via.contains(l)
                {
                    via.push(*l);
                }
            }
            // A re-point to another place (`p = &v[i]`, `p = &o.f`, `p = q`).
            Value::Call(op, _)
                if matches!(
                    data.def(*op).name(),
                    "OpVarRef" | "OpGetField" | "OpGetVector" | "OpVectorRef"
                ) =>
            {
                *other = true;
            }
            _ => {}
        }
    }
    node.for_each_child(&mut |c| walk_link_installs(c, link, data, vars, target, other, via));
}
