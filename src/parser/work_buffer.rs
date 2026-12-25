// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)
//! `@FR-R-WorkBuffer` — a vector local that never leaves its frame is the CALLER's buffer.
//!
//! `fn f(…) { v: vector<integer> = []; …; len(v) }` minted a store at the declaration and
//! freed it at the exit on every call: 67 ns of bookkeeping around a value Rust keeps on the
//! stack, and ~45 % of the cbor bench.  Where every mention of `v` — and of a local bound as
//! a copy of it, which is how `for x in v` reads it — is an operand of a vector operator that
//! reads or writes the vector IN PLACE, `v` becomes a hidden `vector<τ>` parameter marked a
//! work buffer: every call site supplies it as the per-site work-ref a return buffer already
//! takes (`add_defaults`' vector arm; minted once per activation by `@FR-O-LazyBuffer`, freed
//! at the caller's exit), and the callee CLEARS it where the declaration stood.  A callee
//! handed the null sentinel takes the rebound-parameter road at that same site — the shape
//! the parser emits for `if c { v = [] } else { v.clear() }` on a by-value vector parameter:
//! an entry witness, a store of its own, released at exit against the witness — so no route
//! that builds a frame by hand owes the callee a buffer.
//!
//! Decided after pass 2 on the settled IR, beside the targeted `__tret` promotion whose
//! caller patching (`patch_tret_call`) it shares, so a forward- and a backward-referenced
//! caller are patched alike.  The mention test IS the escape proof: with a scalar element,
//! every admitted operand position yields a scalar or nothing, so no view, copy or link of
//! the store can leave the frame; a loft-bodied callee may take it by value where its answer
//! carries no dep on that parameter (`Walk::loft_callee_admits`).  The fallback of every walk
//! here is a DECLINE, which costs
//! the program the mint it already pays and never a wrong answer — an operator or a node this
//! file does not name keeps the local a local.
//!
//! `LOFT_NO_WORK_BUFFER=1` keeps every local; `LOFT_TRACE_WORK_BUFFER=1` names each local
//! promoted and each candidate declined with the reason; `LOFT_WORK_BUFFER_NULL=1` leaves
//! every caller-side buffer null, the positive control for the null road (`scopes`).
use std::collections::{HashMap, HashSet};

use super::Parser;
use crate::data::{Data, DefType, Deps, Type, Value, is_scalar, v_if, v_set};
use crate::variables::Function;

impl Parser {
    /// Phase A over every definition — each admitted local becomes a hidden work-buffer
    /// parameter and its declaration the null-or-clear site — then Phase B over every caller
    /// of a promoted definition, appending the buffers its calls do not carry yet.  Runs
    /// after the targeted `__tret` promotion, whose `a == v` renumbering settles the argument
    /// order Phase A reads, and before the store-text instances clone their function's final
    /// signature.  Idempotent: a promoted local is an argument and never a candidate again,
    /// and a call already carrying its buffers is left alone.
    pub(crate) fn promote_work_buffers(&mut self) {
        if !crate::keys::work_buffer_enabled() {
            return;
        }
        let addr_taken = address_taken_defs(&self.data);
        let n_defs = self.data.definitions.len() as u32;
        for d in 0..n_defs {
            crate::data::checkpoint_def("parse/work-buffers/promote", &self.data, d);
            if self.work_buffer_def_decline(d, &addr_taken).is_some() {
                continue;
            }
            if self.promote_work_buffers_in(d) > 0 {
                self.work_buffer_promoted.insert(d);
            }
        }
        // The call graph is read by the result clause and by the transitive rounds; a
        // program with neither a candidate nor a promotion never builds it.
        let mut calls = None;
        if crate::keys::result_buffer_enabled()
            && (0..n_defs).any(|d| !super::result_buffer::result_refs(self.data.def(d)).is_empty())
        {
            let graph = static_calls(&self.data);
            let again = super::result_buffer::runs_again(&self.data, &graph);
            for d in 0..n_defs {
                crate::data::checkpoint_def("parse/work-buffers/result-refs", &self.data, d);
                if self.work_buffer_def_decline(d, &addr_taken).is_some() {
                    continue;
                }
                if self.promote_result_refs_in(d, &graph, again[d as usize]) > 0 {
                    self.work_buffer_promoted.insert(d);
                }
            }
            calls = Some(graph);
        }
        self.seed_placed_work_buffers();
        if self.work_buffer_promoted.is_empty() {
            return;
        }
        // The transitive clause: a caller's work-ref handed only to work-buffer parameters is
        // itself a non-escaping vector local, so it is promoted onward and the buffer climbs
        // to the outermost frame that loops.  A caller on a cycle with its callee is what
        // could keep this going — every promotion there gains the callee a parameter and the
        // caller a fresh ref for it — so that is declined.
        //
        // Callees first, one strongly connected group of the call graph at a time: a caller
        // is patched once every callee outside its group is final, so it takes each callee's
        // buffers in one patch, in the order its body names them, as it does a callee placed
        // from a header.  So what a function's buffers are and how they are numbered does
        // not depend on the order the build reached the files in (`@PLN249`).  A group is
        // patched and promoted again while a round promotes something: a member's new buffer
        // reaches a fellow member's call only on the next patch.  The round cap bounds
        // anything the cycle test misses, and every round ends on a patch, so every buffer is
        // minted by its caller.
        const MAX_ROUNDS: usize = 16;
        let calls = calls.unwrap_or_else(|| static_calls(&self.data));
        let trace = crate::keys::trace_work_buffer();
        let groups = callee_first_groups(&calls, n_defs);
        if crate::keys::work_buffer_pool_by_cycle_enabled() {
            self.work_buffer_group = vec![u32::MAX; n_defs as usize];
            for (gi, g) in groups.iter().enumerate() {
                if g.len() > 1 || calls.of(g[0]).contains(&g[0]) {
                    for &d in g {
                        self.work_buffer_group[d as usize] = gi as u32;
                    }
                }
            }
        }
        for group in groups.iter() {
            for round in 0..MAX_ROUNDS {
                self.patch_callers_in(group);
                let mut promoted = false;
                for &d in group {
                    crate::data::checkpoint_def("parse/work-buffers/onward", &self.data, d);
                    if self.work_buffer_def_decline(d, &addr_taken).is_some() {
                        continue;
                    }
                    if self.promote_work_refs_in(d, &calls) > 0 {
                        self.work_buffer_promoted.insert(d);
                        promoted = true;
                    }
                }
                if !promoted {
                    break;
                }
                if round + 1 == MAX_ROUNDS {
                    self.patch_callers_in(group);
                    if trace {
                        eprintln!(
                            "[work-buffer] fn={} the transitive clause stopped at its cap of {MAX_ROUNDS} rounds",
                            self.data.def(group[0]).name()
                        );
                    }
                }
            }
        }
    }

    /// @PLN249 B5 — every function that declares a work buffer is one whose calls Phase B
    /// patches: `add_defaults` leaves a callee's trailing work buffers to Phase B, whatever
    /// declared them.  Phase A's and the result clause's are in the set already; a function
    /// placed from its header (`headers::place`) had its own before any caller was parsed.
    fn seed_placed_work_buffers(&mut self) {
        let placed: Vec<u32> = (0..self.data.definitions())
            .filter(|d| !self.work_buffer_promoted.contains(d))
            .filter(|&d| self.data.def(d).attributes().iter().any(|a| a.work_buffer))
            .collect();
        if crate::keys::trace_work_buffer() {
            for &d in &placed {
                eprintln!(
                    "[work-buffer] fn={} placed with its work buffers",
                    self.data.def(d).name()
                );
            }
        }
        self.work_buffer_promoted.extend(placed);
    }

    /// The transitive clause for one definition: the number of its work-refs promoted.
    ///
    /// A ref Phase B minted (`is_work_buffer_ref`) whose only mentions are its entry
    /// null-init and work-buffer argument positions of callees that cannot reach back to
    /// this definition becomes a hidden work-buffer parameter itself: the null-init goes, and
    /// as a parameter it takes neither the lazy mint nor an exit free — this frame never owns
    /// the store, the caller that hands it does.  Handed null, it forwards null
    /// and the innermost callee takes its null road.  Declined where the callee can reach
    /// back to this definition: a recursion needs a buffer per activation, which a ref minted
    /// here already is, and promoting it would only make the next round mint another.
    fn promote_work_refs_in(&mut self, d: u32, calls: &CallGraph) -> usize {
        let refs: Vec<u16> = {
            let vars = &self.data.definitions[d as usize].variables;
            (0..vars.count())
                .filter(|&r| vars.is_work_buffer_ref(r) && !vars.is_argument(r))
                .collect()
        };
        if refs.is_empty() {
            return 0;
        }
        let saved_ctx = self.context;
        std::mem::swap(
            &mut self.vars,
            &mut self.data.definitions[d as usize].variables,
        );
        self.context = d;
        let mut code = std::mem::replace(&mut self.data.definitions[d as usize].code, Value::Null);
        let trace = crate::keys::trace_work_buffer();
        let mut promoted = 0;
        for r in refs {
            match self.admit_work_ref(&code, r, calls) {
                Ok(elem) => {
                    let buf_tp = Type::Vector(Box::new(elem), Deps::none());
                    let name = self.vars.name(r).to_string();
                    let a = self.data.add_attribute(&mut self.lexer, d, &name, buf_tp);
                    let attr = &mut self.data.definitions[d as usize].attributes[a];
                    attr.hidden = true;
                    attr.name_made = self.vars.made(r);
                    attr.work_buffer = true;
                    self.vars.become_argument(r);
                    self.vars.retire_work_buffer_ref(r);
                    if let Value::Block(bl) = code.unspan_mut() {
                        bl.operators.retain(|op| {
                            !matches!(op.unspan(), Value::Set(x, rhs) if *x == r && matches!(rhs.unspan(), Value::Null))
                        });
                    }
                    promoted += 1;
                    crate::rewrite_census::fired("R-WorkBuffer/onward", 1);
                    if trace {
                        eprintln!(
                            "[work-buffer] fn={} ref={name} PROMOTED onward",
                            self.data.def(d).name()
                        );
                    }
                }
                Err(why) => {
                    crate::rewrite_census::declined_in(
                        "R-WorkBuffer/onward",
                        self.data.def(d).name(),
                        self.vars.name(r),
                        why,
                    );
                    if trace {
                        eprintln!(
                            "[work-buffer] fn={} ref={} stays a local: {why}",
                            self.data.def(d).name(),
                            self.vars.name(r)
                        );
                    }
                }
            }
        }
        self.data.definitions[d as usize].code = code;
        std::mem::swap(
            &mut self.vars,
            &mut self.data.definitions[d as usize].variables,
        );
        self.context = saved_ctx;
        promoted
    }

    /// The admission of work-ref `r` of the current definition; answers its element type.
    fn admit_work_ref(
        &self,
        code: &Value,
        r: u16,
        calls: &CallGraph,
    ) -> Result<Type, &'static str> {
        let d = self.context;
        let tp = self.vars.tp(r);
        if tp.peel_optional().1 {
            return Err("a nullable buffer");
        }
        let Type::Vector(elem, _) = tp.base() else {
            return Err("not a vector");
        };
        // Attribute order is argument-number order (`check_argument_geometry`), and a ref is
        // minted after every argument unless a later round appended one after it.
        if self.vars.arguments().iter().any(|&a| a > r) {
            return Err("numbered before an argument");
        }
        let Value::Block(bl) = code.unspan() else {
            return Err("no body");
        };
        let top_init = bl
            .operators
            .iter()
            .filter(|op| matches!(op.unspan(), Value::Set(x, rhs) if *x == r && matches!(rhs.unspan(), Value::Null)))
            .count();
        if top_init != 1 || set_counts(code).get(&r).copied().unwrap_or(0) != 1 {
            return Err("assigned other than by its entry null-init");
        }
        let mut handed = 0;
        let mut why = None;
        code.walk(&mut |x| {
            let Value::Call(c, args) = x else { return };
            for (i, a) in args.iter().enumerate() {
                if !is_var(a, r) {
                    continue;
                }
                let callee = self.data.def(*c);
                if !callee.attributes().get(i).is_some_and(|at| at.work_buffer) {
                    why.get_or_insert("handed to other than a work-buffer parameter");
                } else if reaches(calls, *c, d) {
                    if crate::keys::trace_work_buffer() {
                        eprintln!(
                            "[work-buffer] fn={} cycle through {}",
                            self.data.def(d).name(),
                            call_path(calls, *c, d)
                                .iter()
                                .map(|&p| self.data.def(p).name())
                                .collect::<Vec<_>>()
                                .join(" → ")
                        );
                    }
                    why.get_or_insert("its callee is on a cycle with this function");
                } else {
                    handed += 1;
                }
            }
        });
        if let Some(why) = why {
            return Err(why);
        }
        if handed == 0 || handed != var_mentions(code, r) {
            return Err("mentioned outside a work-buffer argument");
        }
        Ok((**elem).clone())
    }

    /// Why definition `d` takes no work buffer at all, or `None` when its locals may.
    pub(super) fn work_buffer_def_decline(
        &self,
        d: u32,
        addr_taken: &HashSet<u32>,
    ) -> Option<&'static str> {
        let def = self.data.def(d);
        if def.def_type() != DefType::Function {
            return Some("not a function");
        }
        if !def.rust().is_empty() {
            return Some("a native body");
        }
        if def.instance_of != u32::MAX {
            return Some("a generic instance");
        }
        if def.synthetic().is_some() {
            return Some("a synthetic definition");
        }
        // An entry point is called by a harness (`main`, the test runners, the native test
        // `main`) that hands it no buffer, so it has no caller to take one from.
        if def.name() == "n_main" || def.is_corpus_entry_point() {
            return Some("an entry point");
        }
        // A hook is called by the drop and copy sites the scope pass places after this, with
        // the record alone (`Data::drop_hook_nr`, `lease::copy_hook_nr`): no caller there takes a
        // buffer, so a hidden parameter would be one argument short (`@FR-R-WorkBuffer`).
        if self.data.is_drop_function(d) || def.name().ends_with(crate::data::Data::COPY_SUFFIX) {
            return Some("a drop or copy hook");
        }
        // A lazy driver is called by the runtime's miss with its four arguments alone
        // (`loft_lazy_miss`, `Data::lazy_fetch_drivers`): no caller hands it a buffer.
        if self.data.is_lazy_driver_candidate(d) {
            return Some("a lazy driver");
        }
        if def.label().starts_with("n___lambda_") {
            return Some("a lambda");
        }
        // A lazy driver is called by the runtime on a miss, through the one shape every driver
        // has (`Data::lazy_fetch_drivers`): no caller there hands it a buffer.
        if self.data.is_lazy_driver_candidate(d) {
            return Some("a lazy driver");
        }
        if addr_taken.contains(&d) {
            return Some("its address is taken");
        }
        if !matches!(def.code().unspan(), Value::Block(_)) {
            return Some("no body");
        }
        if def
            .code()
            .any_node(&mut |v| matches!(v, Value::Yield(..) | Value::Parallel(..)))
        {
            return Some("a body that suspends or forks");
        }
        None
    }

    /// Phase A for one definition: the number of locals promoted.
    fn promote_work_buffers_in(&mut self, d: u32) -> usize {
        let saved_ctx = self.context;
        std::mem::swap(
            &mut self.vars,
            &mut self.data.definitions[d as usize].variables,
        );
        self.context = d;
        // A re-entry into a parsed function: the pooled counters were reset when its table
        // was stored, so the witness minted below would otherwise REUSE (and retype) a
        // `__ref_N` the parse already gave to something live (`sync_work_counters`).
        self.vars.sync_work_counters();
        let mut code = std::mem::replace(&mut self.data.definitions[d as usize].code, Value::Null);
        let mut promoted = 0;
        let trace = crate::keys::trace_work_buffer();
        let ops = Ops::new(&self.data);
        // A variable's number follows what the build parsed before it, and the promoted locals
        // become parameters in that order.  Under `LOFT_RENUMBER_VARS` they are put in the
        // order the body first names them, once all are promoted (`order_promoted`).
        let by_use: Vec<String> = if crate::keys::renumber_vars_enabled() {
            let mut seen: Vec<u16> = Vec::new();
            code.walk(&mut |n| {
                if let Some(w) = n.var_named_here()
                    && w < self.vars.count()
                    && !seen.contains(&w)
                {
                    seen.push(w);
                }
            });
            seen.iter()
                .map(|&w| self.vars.name(w).to_string())
                .collect()
        } else {
            Vec::new()
        };
        let mut taken: Vec<String> = Vec::new();
        for v in 0..self.vars.count() {
            let Some(db) = self.work_buffer_candidate(v) else {
                continue;
            };
            // A local written and never read is a dead store the post-scope lint reports;
            // promoted, it would be an argument the lint skips, and the lost write would
            // go unreported.  Nothing reads it, so the buffer would gain nothing either.
            let (reads, writes) =
                crate::use_analysis::dead_store_accesses(&code, &self.vars, &self.data)[v as usize];
            if reads == 0 && writes > 0 {
                if trace {
                    eprintln!(
                        "[work-buffer] fn={} local={} keeps its store: a dead store (written, never read)",
                        self.data.def(d).name(),
                        self.vars.name(v)
                    );
                }
                continue;
            }
            match admit(&code, &self.vars, &self.data, &ops, v, db) {
                Ok(()) => {
                    let Some((v, db)) = self.move_after_arguments(&mut code, v, db) else {
                        if trace {
                            eprintln!(
                                "[work-buffer] fn={} local={} keeps its store: numbered before an argument, and the swap cannot be made",
                                self.data.def(d).name(),
                                self.vars.name(v)
                            );
                        }
                        continue;
                    };
                    taken.push(self.vars.name(v).to_string());
                    self.promote_one(&mut code, v, db, &ops);
                    crate::rewrite_census::fired("R-WorkBuffer", 1);
                    promoted += 1;
                    if trace {
                        eprintln!(
                            "[work-buffer] fn={} local={} PROMOTED to a caller buffer",
                            self.data.def(d).name(),
                            self.vars.name(v)
                        );
                    }
                }
                Err(why) => {
                    crate::rewrite_census::declined_in(
                        "R-WorkBuffer",
                        self.data.def(d).name(),
                        self.vars.name(v),
                        why,
                    );
                    if trace {
                        eprintln!(
                            "[work-buffer] fn={} local={} keeps its store: {why}",
                            self.data.def(d).name(),
                            self.vars.name(v)
                        );
                    }
                }
            }
        }
        if taken.len() > 1 && !by_use.is_empty() {
            self.order_promoted(&mut code, d, &taken, &by_use);
            self.order_entry_stashes(&mut code, &taken, &by_use);
        }
        self.data.definitions[d as usize].code = code;
        std::mem::swap(
            &mut self.vars,
            &mut self.data.definitions[d as usize].variables,
        );
        self.context = saved_ctx;
        promoted
    }

    /// Put the locals this pass promoted (`taken`) in the order the body first names them
    /// (`by_use`): the variable numbers and the hidden attributes they hold are permuted
    /// together, so attribute order stays variable order (`move_after_arguments`).  @PLN253.
    fn order_promoted(&mut self, code: &mut Value, d: u32, taken: &[String], by_use: &[String]) {
        let var_of = |vars: &Function, name: &str| {
            (0..vars.count()).find(|&u| vars.is_argument(u) && vars.name(u) == name)
        };
        let attr_of = |data: &Data, name: &str| {
            data.def(d)
                .attributes
                .iter()
                .position(|a| a.work_buffer && a.name == name)
        };
        let mut slots: Vec<u16> = Vec::new();
        let mut attrs: Vec<usize> = Vec::new();
        for name in taken {
            let (Some(v), Some(a)) = (var_of(&self.vars, name), attr_of(&self.data, name)) else {
                return;
            };
            slots.push(v);
            attrs.push(a);
        }
        slots.sort_unstable();
        attrs.sort_unstable();
        let mut wanted: Vec<&String> = taken.iter().collect();
        wanted.sort_by_key(|n| by_use.iter().position(|b| b == *n).unwrap_or(usize::MAX));
        for (i, name) in wanted.iter().enumerate() {
            let (Some(v), Some(a)) = (var_of(&self.vars, name), attr_of(&self.data, name)) else {
                return;
            };
            if v != slots[i] {
                let slot = slots[i];
                let tmp = self.vars.count();
                Self::renumber_frame_var(code, v, tmp);
                Self::renumber_frame_var(code, slot, v);
                Self::renumber_frame_var(code, tmp, slot);
                self.vars.renumber_frame_in_types(v, tmp);
                self.vars.renumber_frame_in_types(slot, v);
                self.vars.renumber_frame_in_types(tmp, slot);
                self.vars.swap_variables(slot, v);
            }
            if a != attrs[i] {
                self.data.definitions[d as usize]
                    .attributes
                    .swap(a, attrs[i]);
            }
        }
    }

    /// The entry stashes `promote_one` wrote for `taken` (`OpPutRef(witness, local)`) and
    /// their witnesses' null inits, each kind in the places it holds now, in the order the
    /// body first names the locals (`by_use`): they stood in the order of promotion, which is
    /// the order of the variable numbers.  @PLN253.
    fn order_entry_stashes(&mut self, code: &mut Value, taken: &[String], by_use: &[String]) {
        let put = self.data.def_nr("OpPutRef");
        let rank = |vars: &Function, v: u16| {
            let name = vars.name(v);
            taken
                .iter()
                .any(|t| t == name)
                .then(|| by_use.iter().position(|b| b == name).unwrap_or(usize::MAX))
        };
        let Value::Block(bl) = code.unspan_mut() else {
            return;
        };
        let vars = &self.vars;
        // (place, rank, witness) of each stash.
        let mut stashes: Vec<(usize, usize, u16)> = Vec::new();
        for (at, op) in bl.operators.iter().enumerate() {
            if let Value::Call(f, args) = op.unspan()
                && *f == put
                && let [Value::Var(w), Value::Var(v)] = args.as_slice()
                && vars.is_argument(*v)
                && let Some(r) = rank(vars, *v)
            {
                stashes.push((at, r, *w));
            }
        }
        let mut inits: Vec<(usize, usize)> = Vec::new();
        for (at, op) in bl.operators.iter().enumerate() {
            if let Value::Set(w, rhs) = op.unspan()
                && matches!(rhs.unspan(), Value::Null)
                && let Some(&(_, r, _)) = stashes.iter().find(|s| s.2 == *w)
            {
                inits.push((at, r));
            }
        }
        // The inits are put at the front one by one, so they stand latest first.
        let pairs: Vec<(usize, usize)> = stashes.iter().map(|&(at, r, _)| (at, r)).collect();
        // And the witnesses' claims, which place their inits once the head is ordered
        // (`order_head_work_inits`), follow the same order.
        let mut by_rank: Vec<(usize, u16)> = stashes.iter().map(|&(_, r, w)| (r, w)).collect();
        by_rank.sort_unstable();
        let mut claims: Vec<(u16, u16)> = Vec::new();
        for pair in by_rank.windows(2) {
            claims.push((pair[1].1, pair[0].1));
        }
        for (list, latest_first) in [(pairs, false), (inits, true)] {
            let places: Vec<usize> = list.iter().map(|&(at, _)| at).collect();
            let mut by_rank = list.clone();
            by_rank.sort_by_key(|&(_, r)| r);
            if latest_first {
                by_rank.reverse();
            }
            let moved: Vec<Value> = by_rank
                .iter()
                .map(|&(at, _)| bl.operators[at].clone())
                .collect();
            for (at, op) in places.into_iter().zip(moved) {
                bl.operators[at] = op;
            }
        }
        for (w, after) in claims {
            self.vars.reclaim_after(w, Some(after));
        }
    }

    /// The shape test on the variable table alone: a plain local `v: vector<τ> = []` with a
    /// scalar τ, viewing one `__vdb_N` backing, numbered after every argument.  Answers the
    /// backing's number.
    fn work_buffer_candidate(&self, v: u16) -> Option<u16> {
        let vars = &self.vars;
        if vars.is_argument(v) || vars.is_caller_hidden_buf(v) || vars.is_work_ref(v) {
            return None;
        }
        // A compiler temporary is `_`-prefixed; a user local that is too gives the mint up.
        if vars.label(v).starts_with('_') {
            return None;
        }
        // A nullable vector local keeps its mint: null is a value the work buffer, which is
        // cleared where the declaration stood, cannot hold (the nullability question, asked
        // on its own — @FR-N-Shape).
        if vars.tp(v).peel_optional().1 {
            return None;
        }
        let Type::Vector(elem, _) = vars.tp(v).base() else {
            return None;
        };
        let decline = |why: &str| {
            if crate::keys::trace_work_buffer() {
                eprintln!(
                    "[work-buffer] fn={} local={} keeps its store: {why}",
                    self.data.def(self.context).name(),
                    vars.name(v)
                );
            }
            None
        };
        if !is_scalar(elem) {
            return decline("its element is a record or a text");
        }
        let [db] = vars.tp(v).depend()[..] else {
            return decline("not a view of one backing");
        };
        if !vars.label(db).starts_with("__vdb_") {
            return decline("its backing is not a `__vdb_`");
        }
        Some(db)
    }

    /// `check_argument_geometry`: argument slots are laid out in variable order and a call
    /// site pushes attribute order, so the new last attribute needs the last argument
    /// number.  A local numbered before an argument — the NRVO result local is numbered
    /// where its tail stood, after the scratch declared above it — takes the table's last
    /// number and the variable there takes its old one, the dance `av_renumber_retbuf` does
    /// for a promoted text return: the IR, every type's frame deps and the table's own
    /// index-keyed sets move together.  Answers the local's and its backing's new numbers;
    /// `None` when the last variable is itself an argument, whose order the swap would move.
    fn move_after_arguments(&mut self, code: &mut Value, v: u16, db: u16) -> Option<(u16, u16)> {
        if !self.vars.arguments().iter().any(|&a| a > v) {
            return Some((v, db));
        }
        let last = self.vars.count() - 1;
        if last == v || self.vars.is_argument(last) {
            return None;
        }
        // The return type is declared in ATTRIBUTE space, and a text-returning function's
        // body block carries it (`text[0]`: the promoted return buffer).  The swap renumbers
        // frame numbers, and here those are not the attribute's — the buffer is attribute 0
        // and a frame number after the locals — so it would rewrite the attribute list.
        if !self.data.def(self.context).returned.depend().is_empty() {
            return None;
        }
        if crate::keys::trace_work_buffer() {
            eprintln!(
                "[work-buffer] fn={} local={} ({v}) takes the number of `{}` ({last})",
                self.data.def(self.context).name(),
                self.vars.name(v),
                self.vars.name(last)
            );
        }
        let tmp = self.vars.count();
        Self::renumber_frame_var(code, last, tmp);
        Self::renumber_frame_var(code, v, last);
        Self::renumber_frame_var(code, tmp, v);
        self.vars.renumber_frame_in_types(last, tmp);
        self.vars.renumber_frame_in_types(v, last);
        self.vars.renumber_frame_in_types(tmp, v);
        self.vars.swap_variables(v, last);
        Some((last, if db == last { v } else { db }))
    }

    /// The promotion of one admitted local: the hidden attribute, the argument, the entry
    /// witness, and the declaration's trio replaced by the null-or-clear site.
    fn promote_one(&mut self, code: &mut Value, v: u16, db: u16, ops: &Ops) {
        let d = self.context;
        let name = self.vars.name(v).to_string();
        let Type::Vector(elem, _) = self.vars.tp(v).base().clone() else {
            return;
        };
        // #306 — the attribute's type carries no deps: the local's dep names a callee frame
        // variable, and inherited it would read as a caller variable number.
        let buf_tp = Type::Vector(elem, Deps::none());
        let a = self.data.add_attribute(&mut self.lexer, d, &name, buf_tp);
        let attr = &mut self.data.definitions[d as usize].attributes[a];
        attr.hidden = true;
        attr.name_made = self.vars.made(v);
        attr.work_buffer = true;
        self.vars.become_argument(v);
        // The rebound-parameter road for a null: the witness snapshots what the caller
        // handed at entry, and the scan's exit free declines on it (`ensure_rebind_witness`
        // records the pairing it reads).  The backing takes the marks the rebind path gives
        // its own (a sentinel null-init, no free of its own: the parameter's guarded free
        // releases the store it holds).
        let w = self.ensure_rebind_witness(v);
        self.vars.set_skip_free(db);
        self.vars.mark_inline_ref(db);
        let is_null = self.cl("OpRefIsNull", &[Value::Var(v)]);
        let free = self.cl("OpFreeRefIfDistinct", &[Value::Var(v), Value::Var(w)]);
        let clear = Value::Call(ops.clear, vec![Value::Var(v)]);
        let replaced = replace_trio(code, v, db, ops, |mut trio| {
            trio.insert(0, free);
            v_if(is_null, Value::Insert(trio), Value::Insert(vec![clear]))
        });
        debug_assert!(replaced, "the admitted trio was not found again");
        // The entry stash, as `finish_body` writes it for a rebound parameter: the witness's
        // null-init first (a sentinel: the witness is inline_ref), the raw copy after the
        // leading null-inits.
        if let Value::Block(bl) = code.unspan_mut() {
            let stash = self.cl("OpPutRef", &[Value::Var(w), Value::Var(v)]);
            bl.operators.insert(0, v_set(w, Value::Null));
            let at = bl
                .operators
                .iter()
                .position(|op| !matches!(op.unspan(), Value::Set(_, rhs) if matches!(rhs.unspan(), Value::Null)))
                .unwrap_or(bl.operators.len());
            bl.operators.insert(at, stash);
        }
    }

    /// Phase B: every call of a promoted definition takes the buffers its callee now
    /// declares — `add_defaults`' vector arm mints the per-site work-ref, exactly as it does
    /// for a return buffer — and each buffer minted here gets the top-level null-init the
    /// parser's preamble would have given it.
    /// Patches the definitions `callers` names, in that order.
    fn patch_callers_in(&mut self, callers: &[u32]) {
        let promoted = self.work_buffer_promoted.clone();
        // The pool persists across rounds: a later round's new call sites in a frame take the
        // buffers its earlier rounds minted (or forwarded, once promoted onward).
        let mut pool = std::mem::take(&mut self.work_buffer_pool_kept);
        if !crate::keys::work_buffer_pool_enabled() {
            pool.clear();
        }
        for &c in callers {
            crate::data::checkpoint_def("parse/work-buffers/patch-callers", &self.data, c);
            let calls_promoted = self.data.def(c).code.any_node(&mut |v| {
                matches!(v, Value::Call(d, args) if promoted.contains(d) && args.len() < self.data.attributes(*d))
            });
            if !calls_promoted {
                continue;
            }
            let saved_ctx = self.context;
            std::mem::swap(
                &mut self.vars,
                &mut self.data.definitions[c as usize].variables,
            );
            self.context = c;
            let before: HashSet<u16> = self.vars.work_ref_vars().into_iter().collect();
            // The pooling counters lag the names already in the table (`patch_tret_callers`
            // says why); every buffer minted below must be a fresh one.
            self.vars.sync_work_counters();
            let mut code =
                std::mem::replace(&mut self.data.definitions[c as usize].code, Value::Null);
            if crate::keys::work_buffer_pool_enabled() {
                self.work_buffer_pool = Some(std::mem::take(&mut pool));
            }
            self.filling_work_buffers = true;
            self.patch_tret_call(&mut code, &promoted);
            self.filling_work_buffers = false;
            if let Some(p) = self.work_buffer_pool.take() {
                pool = p;
            }
            if crate::keys::renumber_vars_enabled() {
                // @PLN253 B7: the buffers the patches added are claimed in the order the body
                // first uses each, this round's and the earlier rounds' alike: a pooled buffer
                // an earlier round minted for a later site would keep that round's place, and
                // which round reaches a site follows which callees were declared.
                let (mut seen, mut first) = (Vec::new(), Vec::new());
                code.frame_vars_by_use(&mut seen, &mut first, &[]);
                let refs: HashSet<u16> = self.vars.work_ref_vars().into_iter().collect();
                let mut last: Option<u16> = None;
                for &u in &first {
                    if !refs.contains(&u) {
                        continue;
                    }
                    if before.contains(&u) && !self.vars.is_work_buffer_ref(u) {
                        if last.is_none_or(|l| self.vars.work_claim(u) > self.vars.work_claim(l)) {
                            last = Some(u);
                        }
                    } else {
                        self.vars.reclaim_after(u, last);
                        last = Some(u);
                    }
                }
            }
            if let Value::Block(bl) = code.unspan_mut() {
                for vr in self.vars.work_ref_vars() {
                    if !before.contains(&vr) {
                        self.vars.mark_work_buffer_ref(vr);
                        bl.operators.insert(0, v_set(vr, Value::Null));
                    }
                }
                order_head_work_inits(&self.vars, &mut bl.operators, self.data.def(c).name());
            }
            self.data.definitions[c as usize].code = code;
            std::mem::swap(
                &mut self.vars,
                &mut self.data.definitions[c as usize].variables,
            );
            self.context = saved_ctx;
        }
        self.work_buffer_pool_kept = pool;
    }
}

/// Under `LOFT_RENUMBER_VARS`, the null inits of the work refs that open a body (the preamble
/// and the buffers `patch_callers_in` adds) in the order pass 2 claimed each
/// ([`Function::work_claim`]): the source order of their sites, where the number pass 1 gave
/// can follow which callees it had declared (@PLN253 B7).  A buffer's place in the release
/// sweep is its init's (`register_binding`, `@FR-H-Drop`), and outside a cycle the two orders
/// agree.
#[track_caller]
pub(crate) fn order_head_work_inits(vars: &Function, ops: &mut [Value], fn_name: &str) {
    if !crate::keys::renumber_vars_enabled() {
        return;
    }
    let refs: HashSet<u16> = vars.work_ref_vars().into_iter().collect();
    if let Ok(f) = std::env::var("LOFT_TRACE_CLAIMS")
        && fn_name.contains(&f)
    {
        let (mut seen, mut first) = (Vec::new(), Vec::new());
        for op in ops.iter() {
            op.frame_vars_by_use(&mut seen, &mut first, &[]);
        }
        let mut claimed: Vec<(usize, u16)> = refs
            .iter()
            .filter_map(|&r| vars.work_claim(r).map(|c| (c, r)))
            .collect();
        claimed.sort_unstable();
        let at: Vec<String> = claimed
            .iter()
            .map(|&(_, r)| {
                format!(
                    "{}:{}",
                    vars.name(r),
                    first
                        .iter()
                        .position(|&u| u == r)
                        .map_or("-".into(), |i| i.to_string())
                )
            })
            .collect();
        eprintln!(
            "[claims] {fn_name} at={} refs={} run={} {}",
            std::panic::Location::caller(),
            refs.len(),
            ops.iter()
                .take_while(|op| matches!(op, Value::Set(r, _) if refs.contains(r)))
                .count(),
            at.join(" ")
        );
    }
    let run = ops
        .iter()
        .take_while(|op| matches!(op, Value::Set(r, _) if refs.contains(r)))
        .count();
    // The preamble inserts each init at the front, so it stands in reverse claim order.
    // A ref this pass never claimed stands by where the body first names it: its number is
    // pass 1's, which follows what the build parsed before.
    let unclaimed = ops[..run]
        .iter()
        .any(|op| matches!(op, Value::Set(r, _) if vars.work_claim(*r).is_none()));
    let mut first = Vec::new();
    if unclaimed {
        let mut seen = Vec::new();
        for op in ops.iter() {
            op.frame_vars_by_use(&mut seen, &mut first, &[]);
        }
    }
    let place = |r: u16| match vars.work_claim(r) {
        Some(c) => (c, 0),
        None => (
            usize::MAX,
            first.iter().position(|&u| u == r).unwrap_or(usize::MAX),
        ),
    };
    ops[..run].sort_by_key(|op| match op {
        Value::Set(r, _) => std::cmp::Reverse((place(*r), *r)),
        _ => std::cmp::Reverse(((usize::MAX, usize::MAX), u16::MAX)),
    });
}

/// Every definition some `FnRef` names — promoting one changes the signature every function
/// value of it was typed against (the targeted `__tret` promotion defers them for the same
/// reason).  That node is how a capturing closure and a function value an iterator yields
/// are spelled; a function passed BY NAME is a bare definition number, is not found here and
/// IS promoted — its call through the function value is handed a buffer by the call site
/// (`@FR-R-WorkBuffer`'s function-value clause).  And every `par(…)` WORKER: the parallel builtins take the worker as a bare
/// definition number (their last operand), and the scalar-returning worker route builds the
/// frame from the element alone.
fn address_taken_defs(data: &Data) -> HashSet<u32> {
    let mut out = HashSet::new();
    for d in 0..data.definitions.len() as u32 {
        data.def(d).code.walk(&mut |v| match v {
            Value::FnRef(f, _, _) if *f >= 0 => {
                out.insert(*f as u32);
            }
            // C23-R2: the stdlib's parallel builtin, not a program's `parallel_…` (`@FR-F-Std`).
            Value::Call(callee, args)
                if data.def(*callee).name().starts_with("n_parallel_")
                    && data.def(*callee).is_stdlib() =>
            {
                // The worker sits at the builtin's `func` parameter.
                let at = data
                    .def(*callee)
                    .attributes()
                    .iter()
                    .position(|a| a.name == "func");
                if let Some(Value::Int(f)) = at.and_then(|i| args.get(i)).map(Value::unspan)
                    && *f >= 0
                {
                    out.insert(*f as u32);
                }
            }
            _ => {}
        });
    }
    out
}

/// Per definition, the definitions its body calls directly: one flat list of callees and
/// where each definition's run of it starts, so building it costs two buffers however many
/// definitions there are.  A call through a function value needs no edge here: its target
/// is handed no buffer at all (a function value's call site supplies the null sentinel),
/// so such a frame mints its own and a chain of handed-down buffers stops there.
pub(crate) struct CallGraph {
    starts: Vec<u32>,
    callees: Vec<u32>,
}

impl CallGraph {
    /// The definitions `d` calls directly, each once.
    pub(crate) fn of(&self, d: u32) -> &[u32] {
        let d = d as usize;
        match (self.starts.get(d), self.starts.get(d + 1)) {
            (Some(&from), Some(&to)) => &self.callees[from as usize..to as usize],
            _ => &[],
        }
    }

    pub(super) fn len(&self) -> usize {
        self.starts.len().saturating_sub(1)
    }
}

pub(crate) fn static_calls(data: &Data) -> CallGraph {
    let n = data.definitions.len();
    let mut starts = Vec::with_capacity(n + 1);
    let mut callees: Vec<u32> = Vec::with_capacity(4 * n);
    // @PLN249 B18 — a function placed from its header calls what its header says.
    let placed = crate::headers::placed_calls(data);
    for d in 0..n as u32 {
        let from = callees.len();
        starts.push(from as u32);
        data.def(d).code.walk(&mut |v| {
            if let Value::Call(c, _) = v
                && !callees[from..].contains(c)
            {
                callees.push(*c);
            }
        });
        for &c in placed.get(&d).map_or(&[][..], Vec::as_slice) {
            if !callees[from..].contains(&c) {
                callees.push(c);
            }
        }
    }
    starts.push(callees.len() as u32);
    CallGraph { starts, callees }
}

/// Can `from` reach `to` through direct calls (`from == to` included)?  Asked once per call
/// handing a work buffer on, so the walk marks definitions in a vector indexed by number
/// rather than a hashed set: a call graph holds every definition of the program.
/// The definitions `0..n` in groups, callees first: each group is a strongly connected part
/// of the call graph (a single definition that does not call itself is a group of one), and
/// every definition a group calls outside itself is in an earlier group.
pub(crate) fn callee_first_groups(calls: &CallGraph, n: u32) -> crate::frame_calls::Groups {
    crate::frame_calls::sccs_of_all(n, &|d| calls.of(d))
}

/// The calls [`reaches`] follows from `from` to `to`, both ends included; empty when it does
/// not reach.  For the trace that names why a buffer stays a local (`LOFT_TRACE_WORK_BUFFER`).
pub(super) fn call_path(calls: &CallGraph, from: u32, to: u32) -> Vec<u32> {
    let mut parent: std::collections::HashMap<u32, u32> = std::collections::HashMap::new();
    let mut stack = vec![from];
    parent.insert(from, from);
    while let Some(d) = stack.pop() {
        if d == to {
            let mut path = vec![d];
            let mut at = d;
            while at != from {
                at = parent[&at];
                path.push(at);
            }
            path.reverse();
            return path;
        }
        for &c in calls.of(d) {
            if let std::collections::hash_map::Entry::Vacant(e) = parent.entry(c) {
                e.insert(d);
                stack.push(c);
            }
        }
    }
    Vec::new()
}

pub(super) fn reaches(calls: &CallGraph, from: u32, to: u32) -> bool {
    // A number past the graph (a definition made after it was built) calls nothing.
    let mut seen = vec![false; calls.len().max(from as usize + 1)];
    seen[from as usize] = true;
    let mut stack = vec![from];
    while let Some(d) = stack.pop() {
        if d == to {
            return true;
        }
        for &c in calls.of(d) {
            let at = c as usize;
            if at >= seen.len() {
                seen.resize(at + 1, false);
            }
            if !seen[at] {
                seen[at] = true;
                stack.push(c);
            }
        }
    }
    false
}

/// The operator numbers the trio and the clear are spelled with.
struct Ops {
    database: u32,
    get_field: u32,
    set_int4: u32,
    clear: u32,
}

impl Ops {
    fn new(data: &Data) -> Self {
        Ops {
            database: data.def_nr("OpDatabase"),
            get_field: data.def_nr("OpGetField"),
            set_int4: data.def_nr("OpSetInt4"),
            clear: data.def_nr("t_6vector_clear"),
        }
    }
}

pub(super) fn is_var(v: &Value, x: u16) -> bool {
    matches!(v.unspan(), Value::Var(y) if *y == x)
}

/// The three statements `vector_db` lowers `v: vector<τ> = []` to, at `ops[i..i + 3]`:
/// the backing's mint, the local bound as a view of it, and the length written 0.
fn is_trio(stmts: &[Value], i: usize, v: u16, db: u16, ops: &Ops) -> bool {
    let Some(window) = stmts.get(i..i + 3) else {
        return false;
    };
    let mint = matches!(window[0].unspan(), Value::Call(d, args) if *d == ops.database && args.first().is_some_and(|a| is_var(a, db)));
    let bind = matches!(window[1].unspan(), Value::Set(x, rhs) if *x == v
        && matches!(rhs.unspan(), Value::Call(d, args) if *d == ops.get_field && args.first().is_some_and(|a| is_var(a, db))));
    let len = matches!(window[2].unspan(), Value::Call(d, args) if *d == ops.set_int4 && args.first().is_some_and(|a| is_var(a, db)));
    mint && bind && len
}

/// How many blocks of `node` hold the trio of `v`.
fn trio_sites(node: &Value, v: u16, db: u16, ops: &Ops) -> usize {
    let mut n = 0;
    node.walk(&mut |x| {
        if let Value::Block(bl) | Value::Loop(bl) = x {
            n += (0..bl.operators.len())
                .filter(|&i| is_trio(&bl.operators, i, v, db, ops))
                .count();
        }
    });
    n
}

/// Replace the (one) trio of `v` by `build(trio)`; true when it was found.
fn replace_trio(
    node: &mut Value,
    v: u16,
    db: u16,
    ops: &Ops,
    build: impl FnOnce(Vec<Value>) -> Value,
) -> bool {
    fn go<'b>(
        node: &mut Value,
        v: u16,
        db: u16,
        ops: &Ops,
        build: &mut Option<Box<dyn FnOnce(Vec<Value>) -> Value + 'b>>,
    ) -> bool {
        match node.unspan_mut() {
            Value::Block(bl) | Value::Loop(bl) => {
                if let Some(i) =
                    (0..bl.operators.len()).find(|&i| is_trio(&bl.operators, i, v, db, ops))
                {
                    let trio: Vec<Value> = bl.operators.drain(i..i + 3).collect();
                    let build = build.take().expect("one trio");
                    bl.operators.insert(i, build(trio));
                    return true;
                }
                bl.operators.iter_mut().any(|op| go(op, v, db, ops, build))
            }
            other => {
                let mut found = false;
                other.for_each_child_mut(&mut |c| {
                    if !found {
                        found = go(c, v, db, ops, build);
                    }
                });
                found
            }
        }
    }
    let mut build: Option<Box<dyn FnOnce(Vec<Value>) -> Value + '_>> = Some(Box::new(build));
    go(node, v, db, ops, &mut build)
}

/// Per variable, how many `Set`s target it.
pub(super) fn set_counts(node: &Value) -> HashMap<u16, usize> {
    let mut out = HashMap::new();
    node.walk(&mut |x| {
        if let Value::Set(v, _) = x {
            *out.entry(*v).or_insert(0) += 1;
        }
    });
    out
}

/// How many `Var(x)` nodes `node` holds.
pub(super) fn var_mentions(node: &Value, x: u16) -> usize {
    let mut n = 0;
    node.walk(&mut |y| {
        if is_var(y, x) {
            n += 1;
        }
    });
    n
}

/// The whole admission of `v`: one trio, a backing named nowhere else, and every mention of
/// `v` and of its aliases an admitted operand.
fn admit(
    code: &Value,
    function: &Function,
    data: &Data,
    ops: &Ops,
    v: u16,
    db: u16,
) -> Result<(), &'static str> {
    let Value::Block(bl) = code.unspan() else {
        return Err("no body");
    };
    if trio_sites(code, v, db, ops) != 1 {
        return Err("declared other than once as `[]`");
    }
    // Declared inside a loop: `@FR-R-LoopBuffer` keeps its store across the passes and
    // `@FR-R-LitHoist` builds an invariant literal once, both keyed on the declaration this
    // promotion would rewrite — and per pass, where the work buffer saves once per call.
    let mut in_loop = false;
    code.walk(&mut |x| {
        if matches!(x, Value::Loop(_)) && trio_sites(x, v, db, ops) > 0 {
            in_loop = true;
        }
    });
    if in_loop {
        return Err("declared inside a loop");
    }
    let sets = set_counts(code);
    if sets.get(&v).copied().unwrap_or(0) != 1 {
        if crate::keys::trace_work_buffer() {
            code.walk(&mut |x| {
                if let Value::Set(y, rhs) = x
                    && *y == v
                {
                    let shape = format!("{:?}", rhs.unspan());
                    eprintln!(
                        "[work-buffer]   `{}` = {}",
                        function.name(v),
                        shape.chars().take(100).collect::<String>()
                    );
                }
            });
        }
        return Err("assigned a second time");
    }
    // The backing: its top-level null-init and the trio's three operands, nothing else.
    let db_inits = bl
        .operators
        .iter()
        .filter(|op| matches!(op.unspan(), Value::Set(x, rhs) if *x == db && matches!(rhs.unspan(), Value::Null)))
        .count();
    if db_inits != 1 || sets.get(&db).copied().unwrap_or(0) != 1 || var_mentions(code, db) != 3 {
        return Err("its backing is named elsewhere");
    }
    let mut walk = Walk {
        data,
        function,
        sets: &sets,
        v,
        db,
        ops,
        tracked: HashSet::from([v]),
        aliases: Vec::new(),
        copy_bound: copy_bound(code, data, v),
    };
    // An alias found on one round is judged on the next; the set only grows.
    loop {
        walk.node(code, Pos::Other)?;
        let new: Vec<u16> = walk
            .aliases
            .drain(..)
            .filter(|a| !walk.tracked.contains(a))
            .collect();
        if new.is_empty() {
            return Ok(());
        }
        walk.tracked.extend(new);
    }
}

/// Is `v` filled only by one whole copy of another vector (see `Walk::copy_bound`)?
///
/// A copy inside a LOOP builds the vector up — `keybuf += k` once per key, cbor's
/// `encode_map` — however many copies the code spells: it is an accumulator, which no copy
/// elision borrows, and never the single bind `a = s.v` this answer exists to keep a local.
fn copy_bound(code: &Value, data: &Data, v: u16) -> bool {
    fn count(x: &Value, data: &Data, v: u16, in_loop: bool, copies: &mut u32, builds: &mut u32) {
        if let Value::Call(d, args) = x
            && args.first().is_some_and(|a| is_var(a, v))
        {
            let name = data.def(*d).name();
            if copied_from_at_1(name) {
                if in_loop {
                    *builds += 1;
                } else {
                    *copies += 1;
                }
            } else if name.starts_with("OpPush") || name == "OpInsertVector" {
                *builds += 1;
            }
        }
        let inner = in_loop || matches!(x, Value::Loop(_));
        x.for_each_child(&mut |c| count(c, data, v, inner, copies, builds));
    }
    let (mut copies, mut builds) = (0, 0);
    count(code, data, v, false, &mut copies, &mut builds);
    copies == 1 && builds == 0
}

/// Where a node stands: an argument of a call (named) or anywhere else.
#[derive(Clone, Copy)]
enum Pos<'a> {
    Other,
    Arg { name: &'a str, d: u32, i: usize },
}

struct Walk<'a> {
    data: &'a Data,
    function: &'a Function,
    sets: &'a HashMap<u16, usize>,
    v: u16,
    db: u16,
    ops: &'a Ops,
    tracked: HashSet<u16>,
    aliases: Vec<u16>,
    /// `v`'s only fill is one whole copy of another vector: nothing pushes or inserts into
    /// it, so it is the bind `a = s.v` and not a buffer built up (`v += extra` among pushes).
    copy_bound: bool,
}

/// An operator that reads or writes its first operand's vector IN PLACE, or yields an
/// element PLACE of it (admitted only under a scalar accessor, see `is_element_place`).
fn in_place_at_0(name: &str) -> bool {
    name.starts_with("OpPush")
        || matches!(
            name,
            "OpPreAllocVector"
                | "OpReserveVector"
                | "OpLengthVector"
                | "OpSizeVector"
                | "OpVectorIsNull"
                | "OpClearVector"
                | "OpRemoveVector"
                | "OpKeepVectorRange"
                | "OpPrependVector"
                | "OpAppendTextBytes"
                | "OpAppendVector"
                | "OpReplaceVector"
                | "OpGetVector"
                | "OpGetVectorNullable"
                | "OpInsertVector"
                | "OpVectorRef"
                | "OpVectorRefNullable"
        )
}

/// An operator whose SECOND operand's elements are copied out of it.
fn copied_from_at_1(name: &str) -> bool {
    matches!(name, "OpAppendVector" | "OpReplaceVector")
}

/// An operator answering a place inside the vector, which only a scalar accessor may take.
fn is_element_place(name: &str) -> bool {
    matches!(
        name,
        "OpGetVector"
            | "OpGetVectorNullable"
            | "OpInsertVector"
            | "OpVectorRef"
            | "OpVectorRefNullable"
    )
}

/// A getter or setter of a scalar at a place: the place is consumed, never kept.
pub(crate) fn is_scalar_accessor(name: &str) -> bool {
    matches!(
        name,
        "OpGetInt"
            | "OpGetInt4"
            | "OpGetInt4Raw"
            | "OpGetInt4Full"
            | "OpGetCharacter"
            | "OpGetSingle"
            | "OpGetFloat"
            | "OpGetByte"
            | "OpGetByteNullable"
            | "OpGetEnum"
            | "OpGetBoolean"
            | "OpGetShort"
            | "OpGetShortRaw"
            | "OpGetShortSpare"
            | "OpGetShortFull"
            | "OpSetInt"
            | "OpSetInt4"
            | "OpSetInt4Raw"
            | "OpSetCharacter"
            | "OpSetSingle"
            | "OpSetFloat"
            | "OpSetByte"
            | "OpSetByteNullable"
            | "OpSetShort"
            | "OpSetShortRaw"
            | "OpSetEnum"
            | "OpSetBoolean"
    )
}

impl Walk<'_> {
    /// A stdlib one-op wrapper (`len(v)`, `v.clear()`) is its op — `hoist::one_op_wrapper`
    /// is the one home of that reading — provided the wrapper's FIRST parameter is the op's
    /// first operand and no other operand names it.
    fn one_op_wrapper(&self, d: u32) -> Option<u32> {
        use crate::ir_shape::WrapperOperand;
        let (op, operands) = crate::ir_shape::one_op_wrapper(self.data, d)?;
        let first = matches!(operands.first(), Some(WrapperOperand::Param(0)));
        let rest_free = !operands
            .iter()
            .skip(1)
            .any(|o| matches!(o, WrapperOperand::Param(0)));
        (first && rest_free).then_some(op)
    }

    /// May a tracked vector stand as operand `i` of `name`?
    fn allowed_operand(&self, name: &str, d: u32, i: usize) -> bool {
        if i == 0 && in_place_at_0(name) {
            return true;
        }
        if i == 1 && copied_from_at_1(name) {
            return true;
        }
        if i == 0
            && self
                .one_op_wrapper(d)
                .is_some_and(|op| in_place_at_0(self.data.def(op).name()))
        {
            return true;
        }
        self.loft_callee_admits(d, i)
    }

    /// A loft-bodied callee may take a tracked vector at parameter `i` BY VALUE when its
    /// answer cannot hold it.  A by-value heap parameter is a view for the call's duration
    /// (`@FR-F-ParamHeap`) that no store of the callee's retains by identity — a field store
    /// or a bind copies (`@FR-B-Copy`), a link cannot be stored, and the parameter is never
    /// rebound (`@FR-F-ParamNoAssign`) — so the store
    /// leaves the callee only through its ANSWER: `heap_return_delivery` is the one home of
    /// "does this function's result view an argument" (a `View` names a parameter's store),
    /// a field of a returned record may view a parameter on its own (O-ViewField), which the
    /// nested types' deps carry, and a function value could capture the parameter.  A `&`
    /// parameter is declined: a rebind through it repoints the CALLER's variable, which is
    /// the buffer.  A callee with no loft body — an operator, a native, a parallel builtin —
    /// is judged by the operator lists alone.
    fn loft_callee_admits(&self, d: u32, i: usize) -> bool {
        let def = self.data.def(d);
        if !self.data.has_loft_body(d) {
            return false;
        }
        let Some(a) = def.attributes().get(i) else {
            return false;
        };
        if !matches!(a.typedef.base(), Type::Vector(_, _)) {
            return false;
        }
        if crate::keys::trace_work_buffer() {
            let ret = def.returned();
            eprintln!(
                "[work-buffer]   callee {} param {i}: returned={} depend={:?} heap_dep={:?} delivery={:?} ownership={:?}",
                def.name(),
                ret.name(self.data), // schema-key — a developer trace
                ret.depend(),
                ret.heap_dep(),
                crate::use_analysis::heap_return_delivery(self.data, d),
                crate::use_analysis::return_ownership(self.data, d)
            );
        }
        if crate::use_analysis::heap_return_delivery(self.data, d)
            == crate::use_analysis::HeapDelivery::View
        {
            return false;
        }
        let idx = i as u16;
        // `@FR-G-Arg-Rebind`, `@FR-R-WorkBuffer` — a generator frame (`Type::Iterator`) holds
        // its vector argument's store past the call just as a capturing closure (`Type::Function`)
        // can; promoting the caller's local to a shared work buffer would clear it in place on
        // the next call while the frame still walks it.
        !def.returned().any_node(&mut |t| {
            t.heap_dep().is_some_and(|deps| deps.contains(&idx))
                || matches!(t.base(), Type::Function(..) | Type::Iterator(..))
        })
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn node(&mut self, node: &Value, pos: Pos<'_>) -> Result<(), &'static str> {
        match node.unspan() {
            Value::Var(x) if self.tracked.contains(x) => match pos {
                Pos::Arg { name, d, i } if self.allowed_operand(name, d, i) => Ok(()),
                Pos::Arg { name, i, .. } => {
                    if crate::keys::trace_work_buffer() {
                        eprintln!(
                            "[work-buffer]   `{}` is operand {i} of `{name}`",
                            self.function.name(*x)
                        );
                    }
                    Err("handed to a call")
                }
                Pos::Other => Err("mentioned outside a vector operator"),
            },
            Value::Call(d, args) => {
                let data = self.data;
                let name = data.def(*d).name();
                if is_element_place(name)
                    && args.first().is_some_and(
                        |a| matches!(a.unspan(), Value::Var(x) if self.tracked.contains(x)),
                    )
                    && !matches!(pos, Pos::Arg { name: p, i: 0, .. } if is_scalar_accessor(p))
                {
                    return Err("an element place not read or written as a scalar");
                }
                // A work buffer is a local whose contents are used in place. Whole-vector
                // copies belong to copy/move elision passes that require a normal local —
                // whether bound as a copy of another vector (`a = s.v` under `copy_bound`)
                // or copied out into a field, element, or return buffer (`@FR-R-ElemFirst`,
                // `@FR-R-RetAdopt`) — so a candidate involved in an external whole copy is
                // rejected here. Copies between two tracked names are aliases judged together.
                if copied_from_at_1(name) {
                    let tracked = |i: usize| {
                        args.get(i).is_some_and(
                            |a| matches!(a.unspan(), Value::Var(x) if self.tracked.contains(x)),
                        )
                    };
                    if tracked(1) && !tracked(0) {
                        return Err("copied whole into another place");
                    }
                    if tracked(0) && !tracked(1) && self.copy_bound {
                        return Err("bound as a copy of another vector");
                    }
                }
                for (i, a) in args.iter().enumerate() {
                    self.node(a, Pos::Arg { name, d: *d, i })?;
                }
                Ok(())
            }
            Value::Set(x, rhs) => {
                if self.tracked.contains(x) {
                    // The admitted writes: the trio's bind of `v` to its backing, and an
                    // alias's one binding, met again on the round after it was admitted.
                    let trio_bind = *x == self.v
                        && matches!(rhs.unspan(), Value::Call(d, args) if *d == self.ops.get_field && args.first().is_some_and(|a| is_var(a, self.db)));
                    let alias_bind = *x != self.v
                        && matches!(rhs.unspan(), Value::Var(y) if self.tracked.contains(y));
                    return if trio_bind || alias_bind {
                        Ok(())
                    } else {
                        Err("assigned again")
                    };
                }
                if let Value::Var(y) = rhs.unspan()
                    && self.tracked.contains(y)
                {
                    // A copy into another local is an ALIAS, judged by the same rules on the
                    // next round — provided it is a plain local bound once.
                    if self.function.is_argument(*x) {
                        return Err("copied into a parameter");
                    }
                    if self.sets.get(x).copied().unwrap_or(0) != 1 {
                        return Err("copied into a local assigned more than once");
                    }
                    self.aliases.push(*x);
                    return Ok(());
                }
                self.node(rhs, Pos::Other)
            }
            Value::Iter(x, a, b, c) => {
                if self.tracked.contains(x) {
                    return Err("bound by a loop");
                }
                self.node(a, Pos::Other)?;
                self.node(b, Pos::Other)?;
                self.node(c, Pos::Other)
            }
            Value::TupleGet(base, _) => {
                if self.tracked.contains(base) {
                    Err("in a tuple")
                } else {
                    Ok(())
                }
            }
            Value::TuplePut(base, _, inner) => {
                if self.tracked.contains(base) {
                    return Err("in a tuple");
                }
                self.node(inner, Pos::Other)
            }
            Value::CallRef(f, xs) => {
                if self.tracked.contains(f) {
                    return Err("called as a function value");
                }
                for x in xs {
                    self.node(x, Pos::Other)?;
                }
                Ok(())
            }
            Value::FnRef(_, clos, _) => {
                if self.tracked.contains(clos) {
                    Err("captured by a closure")
                } else {
                    Ok(())
                }
            }
            Value::FnRefDnr(x) => {
                if self.tracked.contains(x) {
                    Err("read as a function reference")
                } else {
                    Ok(())
                }
            }
            Value::Block(bl) | Value::Loop(bl) => {
                for op in &bl.operators {
                    self.node(op, Pos::Other)?;
                }
                Ok(())
            }
            Value::Insert(xs) | Value::Tuple(xs) | Value::Parallel(xs) => {
                for x in xs {
                    self.node(x, Pos::Other)?;
                }
                Ok(())
            }
            Value::If(c, t, e) => {
                self.node(c, Pos::Other)?;
                self.node(t, Pos::Other)?;
                self.node(e, Pos::Other)
            }
            Value::Return(e) | Value::Drop(e) | Value::Yield(e) => self.node(e, Pos::Other),
            // A leaf, or a node that names no variable (`Keys` describes a keyed
            // collection's key, which a scalar vector never has): nothing here can reach
            // the store.  Every child-bearing variant is named above, so a variant this
            // arm meets carries no `Value` and no variable number.
            _ => Ok(()),
        }
    }
}
