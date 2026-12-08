// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! `@FR-I-Replace` / `@FR-I-Write` — isolate collection walks and `as iterator<T>` cursors from
//! whole-collection replacement (`=`) by any route: inline in the body or filter, through a `&`
//! or record-holder callee (declared above or below the caller, `@FR-F-Order`), or through a
//! `fn(&…)` function value or capturing closure (`CallRef`), while leaving writes INTO a
//! collection (`+=`, `remove`, `clear`, element/key writes) untouched so `@FR-I-Resume`,
//! `@FR-I-Snapshot` and `@FR-I-Position` observe live mutations.
//!
//! Runs in [`Parser::after_pass2`], once every pass-2 body in the compilation unit exists, so
//! forward-declared and recursive callees are analysed from their real bodies without pass-1 /
//! pass-2 variable-counter drift.

use super::{Data, DefType, Deps, Function, Level, Parser, Type, Value, diagnostic_format, v_set};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
pub(crate) use crate::variables::walk_replace::{
    CAPTURE_SLOT_BIT, CursorSite, PlaceStep, ReplacePlace, WalkReplaceFn, WalkRewrite, WalkSite,
    WriteEvent,
};

/// Parameter / capture slot and inner steps replaced by `=` inside a callee.
type ReplacedMap = HashMap<u32, Vec<(u16, Vec<PlaceStep>)>>;

fn const_u16(v: Option<&Value>) -> Option<u16> {
    match v?.unspan() {
        Value::Int(n) => u16::try_from(*n).ok(),
        _ => None,
    }
}

impl Parser {
    /// Extract a [`ReplacePlace`] from `node`.  Fallback `_ => None`: a literal or non-projection
    /// call answers a fresh or computed value, not an assignable place in a frame variable, so no
    /// `=` write can replace it.
    pub(crate) fn replace_place_of(&self, node: &Value) -> Option<ReplacePlace> {
        let inner = crate::use_analysis::through_null_arm(&self.data, node).unspan();
        // `@FR-I-Position` — `x!` lowers to `{#ncr _ncr = x; if !_ncr panic; _ncr }`, whose
        // value on the path that goes on is `x` itself: the unwrap names `x`'s place, so a
        // move of that place reaches a walk over `vv[k]!` as it reaches one over `vv[1]`
        // (the same reading `scopes::places` gives an unwrapped argument).
        if let Value::Block(bl) = inner
            && bl.name == "ncr"
            && let [Value::Set(tmp, rhs), test, tail] = bl.operators.as_slice()
            && matches!(test.unspan(), Value::If(_, _, e) if matches!(e.unspan(), Value::Null))
            && matches!(tail.unspan(), Value::Var(tv) if tv == tmp)
        {
            return self.replace_place_of(rhs);
        }
        match inner {
            // A field of an OPEN instance, deferred to each monomorph (`Parser::TV_FIELD`): the
            // other spelling of `OpGetField`, so a generic body's walk over `q.items` and its
            // write to `q.items` are one place (`@FR-I-Snapshot`).
            Value::Block(bl) if bl.name == Self::TV_FIELD => {
                let [Value::Int(open), Value::Int(f_nr), receiver] = bl.operators.as_slice() else {
                    return None;
                };
                let mut p = self.replace_place_of(receiver)?;
                p.steps.push(PlaceStep::OpenField {
                    open: u32::try_from(*open).ok()?,
                    f_nr: u16::try_from(*f_nr).ok()?,
                });
                Some(p)
            }
            Value::Var(v) => Some(ReplacePlace {
                root: *v,
                steps: Vec::new(),
            }),
            Value::TupleGet(base, idx) => {
                let mut p = ReplacePlace {
                    root: *base,
                    steps: Vec::new(),
                };
                p.steps.push(PlaceStep::TupleMember(*idx));
                Some(p)
            }
            Value::Call(d, args) if !args.is_empty() => {
                let name = self.data.def(*d).name();
                if matches!(name, "OpVarRef" | "OpCreateStack") {
                    return self.replace_place_of(&args[0]);
                }
                if matches!(name, "OpGetField" | "OpGetDbRef") {
                    let mut p = self.replace_place_of(&args[0])?;
                    let offset = const_u16(args.get(1))?;
                    let struct_tp = if name == "OpGetField" {
                        self.keyed_field_site(inner).map_or(u16::MAX, |(st, _)| st)
                    } else {
                        u16::MAX
                    };
                    p.steps.push(PlaceStep::Field { struct_tp, offset });
                    return Some(p);
                }
                if matches!(
                    name,
                    "OpGetVector"
                        | "OpGetVectorNullable"
                        | "OpVectorRef"
                        | "OpVectorRefNullable"
                        | "OpGetRecord"
                ) {
                    let mut p = self.replace_place_of(&args[0])?;
                    p.steps.push(PlaceStep::Element);
                    return Some(p);
                }
                None
            }
            _ => None,
        }
    }

    fn walk_replace_mut(&mut self) -> &mut WalkReplaceFn {
        self.vars
            .walk_replace
            .get_or_insert_with(|| Box::new(WalkReplaceFn::default()))
    }

    fn next_walk_replace_seq(&mut self) -> u32 {
        let wr = self.walk_replace_mut();
        let s = wr.next_seq;
        wr.next_seq += 1;
        s
    }

    /// `@FR-I-Replace` — record a pass-2 `=` assignment target on the current function and on
    /// every enclosing walk.
    pub(crate) fn record_replace_write(&mut self, to: &Value, op: &str) {
        if self.first_pass || self.default || op != "=" {
            return;
        }
        let Some(place) = self.replace_place_of(to) else {
            return;
        };
        if place.root >= self.vars.count() {
            return;
        }
        let root_tp = self.vars.tp(place.root);
        // Plain scalar / text local with no steps and no `&` link cannot hold or alias a
        // collection, so skipping it avoids tracking ordinary counter / accumulator assignments.
        if place.steps.is_empty()
            && !matches!(root_tp.base(), Type::RefVar(_))
            && (crate::data::is_scalar(root_tp.base()) || matches!(root_tp.base(), Type::Text(_)))
        {
            return;
        }
        let loop_nr = self.vars.current_loop;
        let seq = self.next_walk_replace_seq();
        let wr = self.walk_replace_mut();
        for (_, writes) in &mut wr.active_walks {
            writes.push(place.clone());
        }
        wr.writes.push(WriteEvent {
            seq,
            loop_nr,
            place,
        });
    }

    /// Resolve the underlying collection expression, collection `Type`, and optional keyed-range
    /// `OpIterate` state variable before walk lowering wraps `expr` into a temp, snapshot or `Iter`.
    pub(crate) fn extract_walk_source(
        &self,
        expr: &Value,
        in_type: &Type,
    ) -> Option<(Value, Type, Option<u16>)> {
        if let Value::Iter(_, init, next, _) = expr.unspan() {
            if let Value::Block(bl) = next.unspan()
                && bl.name == "Vector Index"
                && let Some(sub) = find_slice_subject(next, &self.data)
            {
                let elm = match in_type.base() {
                    Type::Iterator(inner, ..) => (**inner).clone(),
                    other => other.clone(),
                };
                let deps = self
                    .replace_place_of(&sub)
                    .map_or_else(Deps::none, |p| Deps::frame1(p.root));
                return Some((sub, Type::Vector(Box::new(elm), deps), None));
            }
            if let Some((sv, sub)) = find_keyed_range_iterate(init, &self.data)
                && let Some(ktp) = self.range_walks.get(&(self.context, sv))
            {
                return Some((sub, ktp.peel_link().clone(), Some(sv)));
            }
            return None;
        }
        if let Value::Call(d, args) = expr.unspan()
            && !args.is_empty()
            && matches!(
                self.data.def(*d).name(),
                "n_spatial_range" | "n_trie_prefix"
            )
        {
            return Some((args[0].clone(), in_type.peel_link().clone(), None));
        }
        let peeled = in_type.peel_link();
        if matches!(peeled.base(), Type::Vector(..)) || crate::data::is_keyed(peeled.base()) {
            return Some((expr.clone(), peeled.clone(), None));
        }
        None
    }

    /// Push an active walk scope before parsing a loop's filter and body on pass 2.
    pub(crate) fn begin_walk_replace(&mut self, sub_expr: Option<&Value>) -> bool {
        if self.first_pass || self.default {
            return false;
        }
        let Some(sub) = sub_expr else {
            return false;
        };
        let Some(place) = self.replace_place_of(sub) else {
            return false;
        };
        if self.vars.is_compiler_generated(place.root) {
            return false;
        }
        self.walk_replace_mut()
            .active_walks
            .push((vec![place], Vec::new()));
        true
    }

    /// Pop the active walk scope and record its rewrite target.
    pub(crate) fn finish_walk_replace(&mut self, active: bool, rewrite: Option<WalkRewrite>) {
        if !active {
            return;
        }
        let Some(wr) = self.vars.walk_replace.as_mut() else {
            return;
        };
        let Some((src_places, direct_writes)) = wr.active_walks.pop() else {
            return;
        };
        if let Some(rewrite) = rewrite {
            wr.walks.push(WalkSite {
                src_places,
                direct_writes,
                rewrite,
            });
        }
    }

    #[must_use]
    pub(crate) fn build_walk_rewrite(
        walk_src: Option<(Value, Type, Option<u16>)>,
        held_var: Option<u16>,
        scratch_var: u16,
        iter_var: u16,
        state_var: u16,
        for_var: u16,
        step_var: u16,
    ) -> Option<WalkRewrite> {
        let (sub_expr, coll_tp, range_sv) = walk_src?;
        if scratch_var != u16::MAX {
            Some(WalkRewrite::Snapshot {
                scratch_var,
                coll_tp,
                for_var,
                step_var,
            })
        } else if let Some(hv) = held_var {
            Some(WalkRewrite::Held {
                held_var: hv,
                coll_tp,
            })
        } else {
            let eff_state = if state_var == u16::MAX {
                range_sv.unwrap_or(u16::MAX)
            } else {
                state_var
            };
            let anchor_var = if matches!(coll_tp.peel_link().base(), Type::Vector(..)) {
                iter_var
            } else if eff_state != u16::MAX {
                eff_state
            } else {
                return None;
            };
            Some(WalkRewrite::DirectIter {
                anchor_var,
                sub_expr,
                coll_tp,
                for_var,
                step_var,
            })
        }
    }

    /// Record a combinator walk (`map`, `filter`, `reduce`, `any`, `all`, `count_if`) whose
    /// callback expression was parsed before the loop scaffold.
    pub(crate) fn record_combinator_walk_replace(
        &mut self,
        src_expr: &Value,
        src_tp: &Type,
        fill: &Value,
        held: Option<u16>,
        for_var: u16,
        step_var: u16,
    ) {
        if self.first_pass || self.default {
            return;
        }
        let Some((sub, coll_tp, range_sv)) = self.extract_walk_source(src_expr, src_tp) else {
            return;
        };
        let Some(place) = self.replace_place_of(&sub) else {
            return;
        };
        if self.vars.is_compiler_generated(place.root) {
            return;
        }
        let rewrite = if let Some(held_var) = held {
            WalkRewrite::Held { held_var, coll_tp }
        } else if let Value::Set(scratch_var, _) = fill.unspan() {
            WalkRewrite::Snapshot {
                scratch_var: *scratch_var,
                coll_tp,
                for_var,
                step_var,
            }
        } else if let Some(anchor_var) = range_sv {
            WalkRewrite::DirectIter {
                anchor_var,
                sub_expr: sub,
                coll_tp,
                for_var,
                step_var,
            }
        } else {
            return;
        };
        self.walk_replace_mut().walks.push(WalkSite {
            src_places: vec![place],
            direct_writes: Vec::new(),
            rewrite,
        });
    }

    /// Record a collection cursor cast (`c as iterator<T>`) on pass 2.
    pub(crate) fn record_cursor_replace(
        &mut self,
        sub_expr: &Value,
        from_tp: &Type,
        cursor_dnr: u32,
    ) {
        if self.first_pass || self.default || cursor_dnr == u32::MAX {
            return;
        }
        let coll_tp = from_tp.peel_link().clone();
        if !matches!(coll_tp.base(), Type::Vector(..)) && !crate::data::is_keyed(coll_tp.base()) {
            return;
        }
        let Some(place) = self.replace_place_of(sub_expr) else {
            return;
        };
        if self.vars.is_compiler_generated(place.root) {
            return;
        }
        let seq = self.next_walk_replace_seq();
        let loop_nr = self.vars.current_loop;
        let line = self.lexer.pos().line;
        let wr = self.walk_replace_mut();
        let occurrence = wr
            .cursors
            .iter()
            .filter(|c| c.cursor_dnr == cursor_dnr)
            .count();
        wr.cursors.push(CursorSite {
            seq,
            loop_nr,
            line,
            cursor_dnr,
            occurrence,
            sub_expr: sub_expr.clone(),
            coll_tp,
            src_places: vec![place],
        });
    }

    /// `@FR-I-Replace` — post-pass-2 whole-program isolation and cross-argument cursor check.
    pub(crate) fn isolate_replaced_walk_sources(&mut self) {
        if self.default {
            return;
        }
        let any_sites = (0..self.data.definitions()).any(|d| {
            matches!(self.data.def(d).def_type, DefType::Function)
                && !self.data.def(d).variables.done
                && self
                    .data
                    .def(d)
                    .variables
                    .walk_replace
                    .as_ref()
                    .is_some_and(|wr| !wr.walks.is_empty() || !wr.cursors.is_empty())
        });
        if !any_sites {
            return;
        }
        let replaced_params = self.build_replaced_params_map();
        // The store checker reads which arguments each callee replaces, with or without the
        // copy below (@PLN237 H4).
        self.data.walk_replaced = replaced_params
            .iter()
            .map(|(d, places)| {
                let positions = places
                    .iter()
                    .map(|(slot, _)| *slot)
                    .filter(|slot| slot & CAPTURE_SLOT_BIT == 0)
                    .collect();
                (*d, positions)
            })
            .collect();
        let refused_calls = self.report_cursor_replace_cross_args(&replaced_params);
        if crate::env_once!(std::env::var_os("LOFT_NO_WALK_REPLACE_COPY").is_some()) {
            return;
        }
        let def_count = self.data.definitions();
        for d_nr in 0..def_count {
            if !matches!(self.data.def(d_nr).def_type, DefType::Function)
                || self.data.def(d_nr).variables.done
            {
                continue;
            }
            let Some(wr) = self.data.definitions[d_nr as usize]
                .variables
                .walk_replace
                .clone()
            else {
                continue;
            };
            if wr.walks.is_empty() && wr.cursors.is_empty() {
                continue;
            }
            self.isolate_function_walks_and_cursors(d_nr, &wr, &replaced_params, &refused_calls);
        }
    }

    fn build_replaced_params_map(&self) -> ReplacedMap {
        let mut out: ReplacedMap = HashMap::default();
        let mut fn_links: HashMap<u32, HashMap<u16, ReplacePlace>> = HashMap::default();
        let mut max_target_steps: Option<usize> = None;
        for d_nr in 0..self.data.definitions() {
            if !matches!(self.data.def(d_nr).def_type, DefType::Function) {
                continue;
            }
            let def = self.data.def(d_nr);
            if matches!(def.code.unspan(), Value::Null) {
                continue;
            }
            let links = collect_local_links(&def.code, &def.variables, self);
            if !def.variables.done
                && let Some(wr) = def.variables.walk_replace.as_ref()
            {
                for w in &wr.walks {
                    for sp in &w.src_places {
                        let d = resolve_place_links(sp, &links).steps.len();
                        max_target_steps = Some(max_target_steps.map_or(d, |m| m.max(d)));
                    }
                }
                for c in &wr.cursors {
                    for sp in &c.src_places {
                        let d = resolve_place_links(sp, &links).steps.len();
                        max_target_steps = Some(max_target_steps.map_or(d, |m| m.max(d)));
                    }
                }
            }
            if !links.is_empty() {
                fn_links.insert(d_nr, links);
            }
        }
        let Some(max_steps) = max_target_steps else {
            return out;
        };
        for d_nr in 0..self.data.definitions() {
            if !matches!(self.data.def(d_nr).def_type, DefType::Function) {
                continue;
            }
            let def = self.data.def(d_nr);
            let Some(wr) = def.variables.walk_replace.as_ref() else {
                continue;
            };
            let empty_links = HashMap::default();
            let links = fn_links.get(&d_nr).unwrap_or(&empty_links);
            for ev in &wr.writes {
                let resolved = resolve_place_links(&ev.place, links);
                record_param_or_capture_replace(
                    d_nr,
                    &resolved,
                    &def.variables,
                    max_steps,
                    &mut out,
                );
            }
        }

        // Least fixpoint across direct calls and CallRef / closures, bounded by `max_steps`
        // (`base.with_suffix(steps)` never shrinks `steps.len()`, and `replaces` requires
        // `write.steps.len() <= target.steps.len() <= max_steps`, preventing unbounded growth on
        // recursive types like `grow(n.kids[0])`).
        let mut changed = !out.is_empty();
        while changed {
            changed = false;
            for d_nr in 0..self.data.definitions() {
                if !matches!(self.data.def(d_nr).def_type, DefType::Function) {
                    continue;
                }
                let def = self.data.def(d_nr);
                if matches!(def.code.unspan(), Value::Null) {
                    continue;
                }
                let links = fn_links.get(&d_nr);
                let call_places = self.collect_call_replaced_places(d_nr, &def.code, &out, links);
                for place in call_places {
                    if record_param_or_capture_replace(
                        d_nr,
                        &place,
                        &def.variables,
                        max_steps,
                        &mut out,
                    ) {
                        changed = true;
                    }
                }
            }
        }
        out
    }

    fn collect_call_replaced_places(
        &self,
        d_nr: u32,
        subtree: &Value,
        replaced: &ReplacedMap,
        links: Option<&HashMap<u16, ReplacePlace>>,
    ) -> Vec<ReplacePlace> {
        let def = self.data.def(d_nr);
        let full_code = &def.code;
        let vars = &def.variables;
        let fnref_targets = collect_fnref_targets(full_code);
        let clos_builds = collect_closure_builds(full_code, &self.data, self);
        let mut found = Vec::new();
        let empty_links = HashMap::default();
        let links_map = links.unwrap_or(&empty_links);

        subtree.walk(&mut |node| match node {
            Value::Call(callee, args) => {
                if let Some(entries) = replaced.get(callee) {
                    for (slot, steps) in entries {
                        if slot & CAPTURE_SLOT_BIT != 0 {
                            continue;
                        }
                        if let Some(arg) = args.get(*slot as usize)
                            && let Some(base) = self.replace_place_of(arg)
                        {
                            let composed = resolve_place_links(&base.with_suffix(steps), links_map);
                            push_unique(&mut found, composed);
                        }
                    }
                }
            }
            Value::CallRef(fn_var, args) => {
                if let Some(targets) = fnref_targets.get(fn_var)
                    && !targets.is_empty()
                {
                    for &(target_d, clos_var) in targets {
                        let Some(entries) = replaced.get(&target_d) else {
                            continue;
                        };
                        for (slot, steps) in entries {
                            if slot & CAPTURE_SLOT_BIT != 0 {
                                let off = slot & !CAPTURE_SLOT_BIT;
                                if clos_var != u16::MAX
                                    && let Some(cap_places) = clos_builds.get(&clos_var)
                                    && let Some(cap_base) = cap_places.get(&off)
                                {
                                    let composed = resolve_place_links(
                                        &cap_base.with_suffix(steps),
                                        links_map,
                                    );
                                    push_unique(&mut found, composed);
                                }
                            } else if let Some(arg) = args.get(*slot as usize)
                                && let Some(base) = self.replace_place_of(arg)
                            {
                                let composed =
                                    resolve_place_links(&base.with_suffix(steps), links_map);
                                push_unique(&mut found, composed);
                            }
                        }
                    }
                } else if let Type::Function(param_tps, ..) = vars.tp(*fn_var).peel_link().base() {
                    // Unresolved / parameter function value (`fn(&C)`): treat `&` parameters
                    // conservatively so an opaque callback replacing `&c` cannot UAF.
                    for (j, ptp) in param_tps.iter().enumerate() {
                        if matches!(ptp.base(), Type::RefVar(_))
                            && let Some(arg) = args.get(j)
                            && let Some(base) = self.replace_place_of(arg)
                        {
                            let composed = resolve_place_links(&base, links_map);
                            push_unique(&mut found, composed);
                        }
                    }
                }
            }
            _ => {}
        });
        found
    }

    /// `@FR-I-Replace`, `@FR-B-Ref-Reshape` — refuse passing both a cursor viewing `c` and `c`
    /// (or its holder) at a parameter the callee replaces with `=`.  Returns the `(d_nr, line)`
    /// call sites refused so cursor isolation does not hide them.
    fn report_cursor_replace_cross_args(&mut self, replaced: &ReplacedMap) -> HashSet<(u32, u32)> {
        let mut refused_sites: HashSet<(u32, u32)> = HashSet::default();
        let mut diagnostics_out: Vec<(crate::lexer::FileName, u32, String)> = Vec::new();

        for d_nr in 0..self.data.definitions() {
            if !matches!(self.data.def(d_nr).def_type, DefType::Function)
                || self.data.def(d_nr).variables.done
            {
                continue;
            }
            let def = self.data.def(d_nr);
            let Some(wr) = def.variables.walk_replace.as_ref() else {
                continue;
            };
            if wr.cursors.is_empty() {
                continue;
            }
            let links = collect_local_links(&def.code, &def.variables, self);
            let cursor_vars = collect_cursor_var_places(&def.code, &wr.cursors, &links);
            let file = def.position.file;

            walk_lined_ir(&def.code, def.position.line, &mut |node, line| {
                let Value::Call(callee, args) = node else {
                    return;
                };
                let Some(entries) = replaced.get(callee) else {
                    return;
                };
                let cdef = self.data.def(*callee);
                let mut reported_pair: HashSet<(usize, usize)> = HashSet::default();
                for (slot, steps) in entries {
                    if slot & CAPTURE_SLOT_BIT != 0 {
                        continue;
                    }
                    let k = *slot as usize;
                    let Some(c_arg) = args.get(k) else {
                        continue;
                    };
                    let Some(c_base) = self.replace_place_of(c_arg) else {
                        continue;
                    };
                    let write_place = resolve_place_links(&c_base.with_suffix(steps), &links);
                    for (j, other_arg) in args.iter().enumerate() {
                        if j == k || reported_pair.contains(&(k, j)) {
                            continue;
                        }
                        let Some(attr) = cdef.attributes.get(j) else {
                            continue;
                        };
                        if !matches!(attr.typedef.peel_link().base(), Type::Iterator(..)) {
                            continue;
                        }
                        let cur_places = arg_cursor_places(
                            other_arg,
                            &wr.cursors,
                            &cursor_vars,
                            &self.data,
                            &links,
                        );
                        if cur_places
                            .iter()
                            .any(|cp| write_place.replaces(cp, &self.database))
                        {
                            reported_pair.insert((k, j));
                            refused_sites.insert((d_nr, line));
                            let cname = def.variables.written_name(write_place.root);
                            let fname = cdef.original_name();
                            let cparam = &cdef.attributes[k].name;
                            let vparam = &attr.name;
                            diagnostics_out.push((
                                file,
                                line,
                                format!(
                                    "cannot pass both `{cname}` and a cursor over it to \
                                     `{fname}` — `{fname}` gives `{cparam}` a new value while \
                                     `{vparam}` steps it; step the cursor before replacing \
                                     `{cname}`, or pass a copy"
                                ),
                            ));
                        }
                    }
                }
            });
        }

        for (file, line, msg) in diagnostics_out {
            let pos = crate::lexer::Position { file, line, pos: 1 };
            diagnostic_at!(self.lexer, &pos, Level::Error, "{msg}");
        }
        refused_sites
    }

    fn isolate_function_walks_and_cursors(
        &mut self,
        d_nr: u32,
        wr: &WalkReplaceFn,
        replaced: &ReplacedMap,
        refused_calls: &HashSet<(u32, u32)>,
    ) {
        let mut code = self.data.definitions[d_nr as usize].code.clone();
        let links = collect_local_links(&code, &self.data.def(d_nr).variables, self);
        let view_aliases = collect_local_view_aliases(&code, &self.data.def(d_nr).variables, self);

        // 1. Check and rewrite walks whose source place is replaced in their body/filter.
        let mut walks_to_apply: Vec<(usize, WalkRewrite)> = Vec::new();
        for (idx, walk) in wr.walks.iter().enumerate() {
            let mut src_places: Vec<ReplacePlace> = walk
                .src_places
                .iter()
                .map(|p| resolve_place_links(p, &links))
                .collect();
            for sp in walk.src_places.clone() {
                if sp.steps.is_empty()
                    && let Some(alias_base) = view_aliases.get(&sp.root)
                {
                    push_unique(&mut src_places, resolve_place_links(alias_base, &links));
                }
            }
            let direct_hit = walk.direct_writes.iter().any(|w| {
                let rw = resolve_place_links(w, &links);
                src_places.iter().any(|sp| rw.replaces(sp, &self.database))
            });
            let call_hit = if direct_hit {
                true
            } else if let Some(loop_ir) = find_walk_loop(&code, &walk.rewrite) {
                self.collect_call_replaced_places(d_nr, loop_ir, replaced, Some(&links))
                    .iter()
                    .any(|cw| src_places.iter().any(|sp| cw.replaces(sp, &self.database)))
            } else {
                false
            };
            if call_hit {
                walks_to_apply.push((idx, walk.rewrite.clone()));
            }
        }

        // 2. Check and rewrite cursors whose source place is replaced in the function.
        let mut cursors_to_apply: Vec<CursorSite> = Vec::new();
        if !wr.cursors.is_empty() {
            let all_call_replaces =
                self.collect_lined_call_replaces(d_nr, &code, replaced, &links, refused_calls);
            for cur in &wr.cursors {
                let mut src_places: Vec<ReplacePlace> = cur
                    .src_places
                    .iter()
                    .map(|p| resolve_place_links(p, &links))
                    .collect();
                for sp in &cur.src_places {
                    if sp.steps.is_empty()
                        && let Some(alias_base) = view_aliases.get(&sp.root)
                    {
                        push_unique(&mut src_places, resolve_place_links(alias_base, &links));
                    }
                }
                let in_loop = cur.loop_nr != u16::MAX;
                let direct_hit = wr.writes.iter().any(|ev| {
                    (in_loop || ev.loop_nr != u16::MAX || ev.seq > cur.seq) && {
                        let rw = resolve_place_links(&ev.place, &links);
                        src_places.iter().any(|sp| rw.replaces(sp, &self.database))
                    }
                });
                let call_hit = direct_hit
                    || all_call_replaces.iter().any(|(line, cw)| {
                        (in_loop || *line >= cur.line)
                            && src_places.iter().any(|sp| cw.replaces(sp, &self.database))
                    });
                if call_hit {
                    cursors_to_apply.push(cur.clone());
                }
            }
        }

        if walks_to_apply.is_empty() && cursors_to_apply.is_empty() {
            return;
        }

        let prev_context = self.context;
        let prev_first_pass = self.first_pass;
        self.context = d_nr;
        self.first_pass = false;
        let saved_vars = std::mem::replace(
            &mut self.vars,
            std::mem::replace(
                &mut self.data.definitions[d_nr as usize].variables,
                Function::new("", ""),
            ),
        );

        let mut mint_seq: u16 = 0;
        for (_, rw) in walks_to_apply {
            self.apply_walk_isolation(&mut code, rw, &mut mint_seq);
        }
        for cur in cursors_to_apply {
            self.apply_cursor_isolation(&mut code, &cur, &mut mint_seq);
        }

        let updated_vars = std::mem::replace(&mut self.vars, saved_vars);
        self.data.definitions[d_nr as usize].variables = updated_vars;
        self.data.definitions[d_nr as usize].code = code;
        self.context = prev_context;
        self.first_pass = prev_first_pass;
    }

    fn collect_lined_call_replaces(
        &self,
        d_nr: u32,
        code: &Value,
        replaced: &ReplacedMap,
        links: &HashMap<u16, ReplacePlace>,
        refused_calls: &HashSet<(u32, u32)>,
    ) -> Vec<(u32, ReplacePlace)> {
        let def = self.data.def(d_nr);
        let fnref_targets = collect_fnref_targets(code);
        let clos_builds = collect_closure_builds(code, &self.data, self);
        let mut out = Vec::new();

        walk_lined_ir(code, def.position.line, &mut |node, line| {
            if refused_calls.contains(&(d_nr, line)) {
                return;
            }
            match node {
                // The walker visits a span's node itself: the span adds no call of its own.
                Value::Span(..) => {}
                Value::Call(callee, args) => {
                    if let Some(entries) = replaced.get(callee) {
                        for (slot, steps) in entries {
                            if slot & CAPTURE_SLOT_BIT != 0 {
                                continue;
                            }
                            if let Some(arg) = args.get(*slot as usize)
                                && let Some(base) = self.replace_place_of(arg)
                            {
                                out.push((
                                    line,
                                    resolve_place_links(&base.with_suffix(steps), links),
                                ));
                            }
                        }
                    }
                }
                Value::CallRef(fn_var, args) => {
                    if let Some(targets) = fnref_targets.get(fn_var)
                        && !targets.is_empty()
                    {
                        for &(target_d, clos_var) in targets {
                            let Some(entries) = replaced.get(&target_d) else {
                                continue;
                            };
                            for (slot, steps) in entries {
                                if slot & CAPTURE_SLOT_BIT != 0 {
                                    let off = slot & !CAPTURE_SLOT_BIT;
                                    if clos_var != u16::MAX
                                        && let Some(cap_places) = clos_builds.get(&clos_var)
                                        && let Some(cap_base) = cap_places.get(&off)
                                    {
                                        out.push((
                                            line,
                                            resolve_place_links(
                                                &cap_base.with_suffix(steps),
                                                links,
                                            ),
                                        ));
                                    }
                                } else if let Some(arg) = args.get(*slot as usize)
                                    && let Some(base) = self.replace_place_of(arg)
                                {
                                    out.push((
                                        line,
                                        resolve_place_links(&base.with_suffix(steps), links),
                                    ));
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        });
        out
    }

    /// Mint an owning collection temporary `__walk_cp_N` and return `(copy_var, setup_ops)` that
    /// deep-copies `src_expr` into `copy_var`.  Uses `add_temp_var` for the vector backing as well
    /// so post-pass-2 mints never collide with pass-2 `__vdb_N` names.
    fn mint_isolated_collection_copy(
        &mut self,
        mint_seq: &mut u16,
        src_expr: Value,
        coll_tp: &Type,
    ) -> Option<(u16, Vec<Value>)> {
        let tag = *mint_seq;
        *mint_seq = mint_seq.saturating_add(1);
        let base_tp = coll_tp.peel_link().without_deps();
        if let Type::Vector(elm, _) = base_tp.base() {
            let elm_tp = (**elm).clone();
            let copy_var = self
                .vars
                .add_temp_var(&format!("__walk_cp_{tag}"), &base_tp);
            if copy_var == u16::MAX {
                return None;
            }
            self.vars.defined(copy_var);
            let vec_def = self.data.vector_def(&mut self.lexer, &elm_tp);
            let db_tp = Type::Reference(vec_def, Deps::none());
            let db = self.vars.add_temp_var(&format!("__walk_vdb_{tag}"), &db_tp);
            if db == u16::MAX {
                return None;
            }
            self.vars.defined(db);
            self.vars.depend(copy_var, db);
            let vec_db_tp = self.get_type(&db_tp);
            let vec_fld_tp = self.get_type(&base_tp);
            let rec_tp = Value::Int(self.append_elem_tp(&elm_tp));
            let ops = vec![
                v_set(db, Value::Null),
                self.cl(
                    "OpDatabase",
                    &[Value::Var(db), Value::Int(i32::from(vec_db_tp))],
                ),
                v_set(
                    copy_var,
                    self.cl(
                        "OpGetField",
                        &[
                            Value::Var(db),
                            Value::Int(0),
                            Value::Int(i32::from(vec_fld_tp)),
                        ],
                    ),
                ),
                self.cl("OpSetInt4", &[Value::Var(db), Value::Int(0), Value::Int(0)]),
                self.cl("OpAppendVector", &[Value::Var(copy_var), src_expr, rec_tp]),
            ];
            Some((copy_var, ops))
        } else if crate::data::is_keyed(&base_tp) {
            let kt = self.keyed_known_type(&base_tp)?;
            let copy_var = self
                .vars
                .add_temp_var(&format!("__walk_cp_{tag}"), &base_tp);
            if copy_var == u16::MAX {
                return None;
            }
            self.vars.defined(copy_var);
            let ops = vec![
                v_set(copy_var, Value::Null),
                self.cl(
                    "OpReplaceKeyed",
                    &[src_expr, Value::Var(copy_var), Value::Int(i32::from(kt))],
                ),
            ];
            Some((copy_var, ops))
        } else {
            None
        }
    }

    fn retarget_item_deps(&mut self, for_var: u16, step_var: u16, copy_var: u16) {
        for v in [for_var, step_var] {
            if v == u16::MAX || v >= self.vars.count() {
                continue;
            }
            let cur = self.vars.tp(v).clone();
            if cur.carries_deps() || matches!(cur.base(), Type::RefVar(_)) {
                let updated = replace_type_deps(&cur, Deps::frame1(copy_var));
                self.vars.set_type(v, updated);
            }
        }
    }

    fn apply_walk_isolation(&mut self, code: &mut Value, rw: WalkRewrite, mint_seq: &mut u16) {
        match rw {
            WalkRewrite::Held { held_var, coll_tp } => {
                let mut src_taken = None;
                take_set_rhs(code, held_var, &mut src_taken);
                let Some(src_expr) = src_taken else {
                    return;
                };
                let Some((copy_var, mut ops)) =
                    self.mint_isolated_collection_copy(mint_seq, src_expr, &coll_tp)
                else {
                    return;
                };
                ops.push(v_set(held_var, Value::Var(copy_var)));
                replace_set_node(code, held_var, Value::Insert(ops));
                let held_tp = coll_tp.peel_link().without_deps().depending(copy_var);
                self.vars.set_type(held_var, held_tp);
            }
            WalkRewrite::Snapshot {
                scratch_var,
                coll_tp,
                for_var,
                step_var,
            } => {
                let mut src_taken = None;
                take_snapshot_arg0(code, scratch_var, &mut src_taken);
                let Some(src_expr) = src_taken else {
                    return;
                };
                let Some((copy_var, mut ops)) =
                    self.mint_isolated_collection_copy(mint_seq, src_expr, &coll_tp)
                else {
                    return;
                };
                let mut snap_set = None;
                set_snapshot_arg0_and_take(code, scratch_var, Value::Var(copy_var), &mut snap_set);
                if let Some(set_node) = snap_set {
                    ops.push(set_node);
                    replace_set_node(code, scratch_var, Value::Insert(ops));
                }
                let scratch_tp =
                    replace_type_deps(self.vars.tp(scratch_var), Deps::frame1(copy_var));
                self.vars.set_type(scratch_var, scratch_tp);
                self.retarget_item_deps(for_var, step_var, copy_var);
            }
            WalkRewrite::DirectIter {
                anchor_var,
                sub_expr,
                coll_tp,
                for_var,
                step_var,
            } => {
                let Some((copy_var, copy_ops)) =
                    self.mint_isolated_collection_copy(mint_seq, sub_expr.clone(), &coll_tp)
                else {
                    return;
                };
                let is_vec = matches!(coll_tp.peel_link().base(), Type::Vector(..));
                let op_iterate = self.data.def_nr("OpIterate");
                let op_step = self.data.def_nr("OpStep");
                let op_step_key = self.data.def_nr("OpStepKey");
                let op_len_vec = self.data.def_nr("OpLengthVector");
                let op_get_vn = self.data.def_nr("OpGetVectorNullable");
                let op_ref_vn = self.data.def_nr("OpVectorRefNullable");
                rewrite_direct_iter_in_code(
                    code,
                    anchor_var,
                    &sub_expr,
                    copy_var,
                    &copy_ops,
                    is_vec,
                    (
                        op_iterate,
                        op_step,
                        op_step_key,
                        op_len_vec,
                        op_get_vn,
                        op_ref_vn,
                    ),
                );
                self.retarget_item_deps(for_var, step_var, copy_var);
            }
        }
    }

    fn apply_cursor_isolation(&mut self, code: &mut Value, cur: &CursorSite, mint_seq: &mut u16) {
        let Some((copy_var, ops)) =
            self.mint_isolated_collection_copy(mint_seq, cur.sub_expr.clone(), &cur.coll_tp)
        else {
            return;
        };
        let mut seen = 0usize;
        hoist_nth_cursor_copy(
            code,
            cur.cursor_dnr,
            cur.occurrence,
            &mut seen,
            copy_var,
            &ops,
        );
    }
}

fn find_slice_subject(next: &Value, data: &Data) -> Option<Value> {
    let mut found = None;
    next.walk(&mut |n| {
        if found.is_none()
            && let Value::Call(d, args) = n
            && !args.is_empty()
            && matches!(
                data.def(*d).name(),
                "OpGetVectorNullable" | "OpVectorRefNullable"
            )
        {
            found = Some(args[0].clone());
        }
    });
    found
}

fn replace_type_deps(tp: &Type, deps: Deps) -> Type {
    match tp {
        Type::Optional(inner) => Type::Optional(Box::new(replace_type_deps(inner, deps))),
        Type::RefVar(inner) => Type::RefVar(Box::new(replace_type_deps(inner, deps))),
        Type::Reference(d, _) => Type::Reference(*d, deps),
        Type::Enum(d, s, _) => Type::Enum(*d, *s, deps),
        Type::Vector(e, _) => Type::Vector(e.clone(), deps),
        Type::Sorted(d, k, _) => Type::Sorted(*d, k.clone(), deps),
        Type::Index(d, k, _) => Type::Index(*d, k.clone(), deps),
        Type::Hash(d, k, _) => Type::Hash(*d, k.clone(), deps),
        Type::Radix(d, k, _) => Type::Radix(*d, k.clone(), deps),
        Type::Trie(d, k, _) => Type::Trie(*d, k.clone(), deps),
        other => other.clone(),
    }
}

pub(crate) fn push_unique<T: PartialEq>(vec: &mut Vec<T>, item: T) {
    if !vec.contains(&item) {
        vec.push(item);
    }
}

pub(crate) fn collect_local_links(
    code: &Value,
    vars: &Function,
    parser: &Parser,
) -> HashMap<u16, ReplacePlace> {
    let mut out: HashMap<u16, Option<ReplacePlace>> = HashMap::default();
    code.walk(&mut |n| {
        if let Value::Set(lhs, rhs) = n
            && !vars.is_argument(*lhs)
            && matches!(vars.tp(*lhs).base(), Type::RefVar(_))
            && !matches!(rhs.unspan(), Value::Null)
        {
            let target = parser.replace_place_of(rhs);
            out.entry(*lhs)
                .and_modify(|prev| {
                    if *prev != target {
                        *prev = None;
                    }
                })
                .or_insert(target);
        }
    });
    out.into_iter()
        .filter_map(|(k, v)| v.map(|p| (k, p)))
        .collect()
}

fn collect_local_view_aliases(
    code: &Value,
    vars: &Function,
    parser: &Parser,
) -> HashMap<u16, ReplacePlace> {
    let mut out: HashMap<u16, Option<ReplacePlace>> = HashMap::default();
    code.walk(&mut |n| {
        if let Value::Set(lhs, rhs) = n
            && !vars.is_argument(*lhs)
            && !matches!(rhs.unspan(), Value::Null)
            && !vars.tp(*lhs).depend().is_empty()
        {
            let target = parser.replace_place_of(rhs).filter(|p| p.root != *lhs);
            out.entry(*lhs)
                .and_modify(|prev| {
                    if *prev != target {
                        *prev = None;
                    }
                })
                .or_insert(target);
        }
    });
    out.into_iter()
        .filter_map(|(k, v)| v.map(|p| (k, p)))
        .collect()
}

pub(crate) fn resolve_place_links(
    place: &ReplacePlace,
    links: &HashMap<u16, ReplacePlace>,
) -> ReplacePlace {
    let mut cur = place.clone();
    for _ in 0..8 {
        let Some(base) = links.get(&cur.root) else {
            break;
        };
        if base.root == cur.root {
            break;
        }
        cur = base.with_suffix(&cur.steps);
    }
    cur
}

fn record_param_or_capture_replace(
    d_nr: u32,
    place: &ReplacePlace,
    vars: &Function,
    max_steps: usize,
    out: &mut ReplacedMap,
) -> bool {
    if !vars.is_argument(place.root) {
        return false;
    }
    let (slot, rest_steps) = if vars.name(place.root) == "__closure" {
        let Some(PlaceStep::Field { offset, .. }) = place.steps.first() else {
            return false;
        };
        (CAPTURE_SLOT_BIT | *offset, place.steps[1..].to_vec())
    } else {
        let Some(pos) = vars.arguments().iter().position(|&a| a == place.root) else {
            return false;
        };
        // `@FR-F-ParamRebind` — a whole-variable `=` on a non-`&` parameter rebinds only the
        // callee's local slot; only a `&` parameter (`x = …`) or a field/subplace write inside a
        // heap parameter (`b.nums = …`) reaches the caller's value.
        if place.steps.is_empty() && !matches!(vars.tp(place.root).base(), Type::RefVar(_)) {
            return false;
        }
        let Ok(s) = u16::try_from(pos) else {
            return false;
        };
        (s, place.steps.clone())
    };
    if rest_steps.len() > max_steps {
        return false;
    }
    let entry = (slot, rest_steps);
    let list = out.entry(d_nr).or_default();
    if list.contains(&entry) {
        false
    } else {
        list.push(entry);
        true
    }
}

/// The functions each called local can hold, with the closure record a lambda's value carries
/// (`(d_nr, closure var)`).  A local is answered only where EVERY bind of it names a function:
/// a lambda or a function reference (`FnRef`), a named function bound to it (`g = flip`, which
/// arrives as its definition number — a variable that is called is a function, so an integer
/// bound to it is one), or a copy of a local answered the same way.  A local bound anywhere
/// from something else — a parameter, a call's answer — may hold any function and is left out,
/// so a walk calling it stays an opaque call (`walk_decline_reason`), never one taken to hold
/// only the functions some of its binds name (@C187's reading for the scope pass).
pub(crate) fn collect_fnref_targets(code: &Value) -> HashMap<u16, Vec<(u32, u16)>> {
    let mut called: HashSet<u16> = HashSet::default();
    code.walk(&mut |n| {
        if let Value::CallRef(fv, _) = n {
            called.insert(*fv);
        }
    });
    let mut direct: HashMap<u16, Vec<(u32, u16)>> = HashMap::default();
    let mut copies: Vec<(u16, u16)> = Vec::new();
    let mut unknown: HashSet<u16> = HashSet::default();
    code.walk(&mut |n| {
        if let Value::Set(lhs, rhs) = n {
            let mut found = false;
            rhs.walk(&mut |r| match r {
                Value::FnRef(d_nr, clos_var, _) => {
                    if let Ok(d) = u32::try_from(*d_nr) {
                        push_unique(direct.entry(*lhs).or_default(), (d, *clos_var));
                        found = true;
                    }
                }
                Value::FnRefDnr(d_nr) => {
                    push_unique(
                        direct.entry(*lhs).or_default(),
                        (u32::from(*d_nr), u16::MAX),
                    );
                    found = true;
                }
                _ => {}
            });
            if found || !called.contains(lhs) {
                if !found && let Value::Var(src) = rhs.unspan() {
                    copies.push((*lhs, *src));
                }
                return;
            }
            match rhs.unspan() {
                Value::Null => {}
                Value::Int(d) => match u32::try_from(*d) {
                    Ok(d) => push_unique(direct.entry(*lhs).or_default(), (d, u16::MAX)),
                    Err(_) => {
                        unknown.insert(*lhs);
                    }
                },
                Value::Var(src) => copies.push((*lhs, *src)),
                _ => {
                    unknown.insert(*lhs);
                }
            }
        }
    });
    let mut changed = true;
    while changed {
        changed = false;
        for &(dst, src) in &copies {
            if (unknown.contains(&src) || !direct.contains_key(&src)) && called.contains(&dst) {
                changed |= unknown.insert(dst);
            }
            if let Some(ts) = direct.get(&src).cloned() {
                let entry = direct.entry(dst).or_default();
                for t in ts {
                    if !entry.contains(&t) {
                        entry.push(t);
                        changed = true;
                    }
                }
            }
        }
    }
    direct.retain(|v, _| !unknown.contains(v));
    direct
}

pub(crate) fn collect_closure_builds(
    code: &Value,
    data: &Data,
    parser: &Parser,
) -> HashMap<u16, HashMap<u16, ReplacePlace>> {
    let set_dbref = data.def_nr("OpSetDbRef");
    let mut out: HashMap<u16, HashMap<u16, ReplacePlace>> = HashMap::default();
    code.walk(&mut |n| {
        if let Value::Call(op, args) = n
            && *op == set_dbref
            && args.len() >= 3
            && let Value::Var(clos) = args[0].unspan()
            && let Value::Int(off) = args[1].unspan()
            && let Ok(off_u16) = u16::try_from(*off)
            && let Some(pl) = parser.replace_place_of(&args[2])
        {
            out.entry(*clos).or_default().entry(off_u16).or_insert(pl);
        }
    });
    out
}

pub(crate) fn walk_lined_ir(code: &Value, line: u32, f: &mut impl FnMut(&Value, u32)) {
    let node = code.unspan();
    let stmts: Option<&[Value]> = match node {
        Value::Block(b) | Value::Loop(b) => Some(&b.operators),
        Value::Insert(ops) => Some(ops),
        _ => None,
    };
    f(node, line);
    if let Some(stmts) = stmts {
        let mut cur = line;
        for s in stmts {
            if let Value::Line(n) = s.unspan() {
                cur = *n;
            }
            walk_lined_ir(s, cur, f);
        }
    } else {
        node.for_each_child(&mut |c| walk_lined_ir(c, line, f));
    }
}

fn collect_cursor_var_places(
    code: &Value,
    cursors: &[CursorSite],
    links: &HashMap<u16, ReplacePlace>,
) -> HashMap<u16, Vec<ReplacePlace>> {
    let mut seen_counts: HashMap<u32, usize> = HashMap::default();
    let mut call_places: HashMap<(u32, usize), Vec<ReplacePlace>> = HashMap::default();
    for c in cursors {
        let resolved = c
            .src_places
            .iter()
            .map(|p| resolve_place_links(p, links))
            .collect();
        call_places.insert((c.cursor_dnr, c.occurrence), resolved);
    }
    let mut var_map: HashMap<u16, Vec<ReplacePlace>> = HashMap::default();
    let mut copies: Vec<(u16, u16)> = Vec::new();
    fn scan(
        node: &Value,
        seen_counts: &mut HashMap<u32, usize>,
        call_places: &HashMap<(u32, usize), Vec<ReplacePlace>>,
        var_map: &mut HashMap<u16, Vec<ReplacePlace>>,
        copies: &mut Vec<(u16, u16)>,
        enclosing_lhs: Option<u16>,
    ) {
        let inner = node.unspan();
        if let Value::Set(lhs, rhs) = inner {
            if let Value::Var(src) = rhs.unspan() {
                copies.push((*lhs, *src));
            }
            scan(rhs, seen_counts, call_places, var_map, copies, Some(*lhs));
            return;
        }
        if let Value::Call(d, args) = inner {
            for a in args {
                scan(a, seen_counts, call_places, var_map, copies, enclosing_lhs);
            }
            if call_places.keys().any(|(cd, _)| cd == d) {
                let occ = {
                    let e = seen_counts.entry(*d).or_insert(0);
                    let cur = *e;
                    *e += 1;
                    cur
                };
                if let Some(lhs) = enclosing_lhs
                    && let Some(pls) = call_places.get(&(*d, occ))
                {
                    let dst = var_map.entry(lhs).or_default();
                    for p in pls {
                        push_unique(dst, p.clone());
                    }
                }
            }
            return;
        }
        inner.for_each_child(&mut |c| {
            scan(c, seen_counts, call_places, var_map, copies, enclosing_lhs);
        });
    }
    scan(
        code,
        &mut seen_counts,
        &call_places,
        &mut var_map,
        &mut copies,
        None,
    );
    let mut changed = true;
    while changed {
        changed = false;
        for &(dst, src) in &copies {
            if let Some(pls) = var_map.get(&src).cloned() {
                let entry = var_map.entry(dst).or_default();
                for p in pls {
                    if !entry.contains(&p) {
                        entry.push(p);
                        changed = true;
                    }
                }
            }
        }
    }
    var_map
}

fn arg_cursor_places(
    arg: &Value,
    cursors: &[CursorSite],
    cursor_vars: &HashMap<u16, Vec<ReplacePlace>>,
    data: &Data,
    links: &HashMap<u16, ReplacePlace>,
) -> Vec<ReplacePlace> {
    let mut out = Vec::new();
    arg.walk(&mut |n| match n {
        Value::Var(v) => {
            if let Some(pls) = cursor_vars.get(v) {
                for p in pls {
                    push_unique(&mut out, p.clone());
                }
            }
        }
        Value::Call(d, cargs) => {
            for c in cursors {
                if c.cursor_dnr == *d
                    && cargs
                        .first()
                        .is_some_and(|a| a.unspan() == c.sub_expr.unspan())
                {
                    for p in &c.src_places {
                        push_unique(&mut out, resolve_place_links(p, links));
                    }
                }
            }
            let _ = data;
        }
        _ => {}
    });
    out
}

fn find_keyed_range_iterate(init: &Value, data: &Data) -> Option<(u16, Value)> {
    let mut found = None;
    init.walk(&mut |n| {
        if found.is_none()
            && let Value::Set(sv, rhs) = n
            && let Value::Call(d, args) = rhs.unspan()
            && data.def(*d).name() == "OpIterate"
            && let Some(sub) = args.first()
        {
            found = Some((*sv, sub.clone()));
        }
    });
    found
}

fn stmt_sets_var(stmt: &Value, target: u16) -> bool {
    match stmt.unspan() {
        Value::Set(v, _) => *v == target,
        Value::Insert(ops) => ops.iter().any(|o| stmt_sets_var(o, target)),
        _ => false,
    }
}

fn find_walk_loop<'a>(code: &'a Value, rw: &WalkRewrite) -> Option<&'a Value> {
    let anchor = match rw {
        WalkRewrite::Held { held_var, .. } => *held_var,
        WalkRewrite::Snapshot { scratch_var, .. } => *scratch_var,
        WalkRewrite::DirectIter { anchor_var, .. } => *anchor_var,
    };
    fn search(node: &Value, anchor: u16) -> Option<&Value> {
        let inner = node.unspan();
        let stmts: Option<&[Value]> = match inner {
            Value::Block(b) => Some(&b.operators),
            Value::Insert(ops) => Some(ops),
            _ => None,
        };
        if let Some(stmts) = stmts {
            if let Some(pos) = stmts.iter().position(|s| stmt_sets_var(s, anchor)) {
                for after in &stmts[pos + 1..] {
                    if matches!(after.unspan(), Value::Loop(_)) {
                        return Some(after);
                    }
                    if let Value::Insert(inner_ops) = after.unspan() {
                        for io in inner_ops {
                            if matches!(io.unspan(), Value::Loop(_)) {
                                return Some(io);
                            }
                        }
                    }
                }
            }
            for s in stmts {
                if let Some(found) = search(s, anchor) {
                    return Some(found);
                }
            }
            return None;
        }
        match inner {
            Value::Loop(b) => {
                for s in &b.operators {
                    if let Some(found) = search(s, anchor) {
                        return Some(found);
                    }
                }
                None
            }
            Value::If(c, t, e) => search(c, anchor)
                .or_else(|| search(t, anchor))
                .or_else(|| search(e, anchor)),
            Value::Set(_, r) | Value::Return(r) | Value::Drop(r) | Value::Yield(r) => {
                search(r, anchor)
            }
            Value::Call(_, args) | Value::CallRef(_, args) | Value::Tuple(args) => {
                args.iter().find_map(|a| search(a, anchor))
            }
            Value::TuplePut(_, _, r) => search(r, anchor),
            _ => None,
        }
    }
    search(code, anchor)
}

fn take_set_rhs(node: &mut Value, target: u16, out: &mut Option<Value>) {
    if out.is_some() {
        return;
    }
    match node.unspan_mut() {
        Value::Set(v, rhs) if *v == target => {
            *out = Some((**rhs).clone());
        }
        other => other.for_each_child_mut(&mut |c| take_set_rhs(c, target, out)),
    }
}

fn replace_set_node(node: &mut Value, target: u16, replacement: Value) -> bool {
    if matches!(node.unspan(), Value::Set(v, _) if *v == target) {
        *node = replacement;
        return true;
    }
    let mut done = false;
    node.unspan_mut().for_each_child_mut(&mut |c| {
        if !done && replace_set_node(c, target, replacement.clone()) {
            done = true;
        }
    });
    done
}

fn take_snapshot_arg0(node: &mut Value, scratch_var: u16, out: &mut Option<Value>) {
    if out.is_some() {
        return;
    }
    match node.unspan_mut() {
        Value::Set(v, rhs) if *v == scratch_var => {
            if let Value::Call(_, args) = rhs.unspan()
                && !args.is_empty()
            {
                *out = Some(args[0].clone());
            }
        }
        other => other.for_each_child_mut(&mut |c| take_snapshot_arg0(c, scratch_var, out)),
    }
}

fn set_snapshot_arg0_and_take(
    node: &mut Value,
    scratch_var: u16,
    new_arg0: Value,
    out: &mut Option<Value>,
) {
    if out.is_some() {
        return;
    }
    match node.unspan_mut() {
        Value::Set(v, rhs) if *v == scratch_var => {
            if let Value::Call(_, args) = rhs.unspan_mut()
                && !args.is_empty()
            {
                args[0] = new_arg0;
                *out = Some(node.clone());
            }
        }
        other => other.for_each_child_mut(&mut |c| {
            set_snapshot_arg0_and_take(c, scratch_var, new_arg0.clone(), out);
        }),
    }
}

fn rewrite_direct_iter_in_code(
    node: &mut Value,
    anchor_var: u16,
    sub_expr: &Value,
    copy_var: u16,
    copy_ops: &[Value],
    is_vec: bool,
    ops: (u32, u32, u32, u32, u32, u32),
) -> bool {
    let inner = node.unspan_mut();
    if let Value::Block(bl) = inner {
        if rewrite_direct_iter_stmts(
            &mut bl.operators,
            anchor_var,
            sub_expr,
            copy_var,
            copy_ops,
            is_vec,
            ops,
        ) {
            return true;
        }
        for s in &mut bl.operators {
            if rewrite_direct_iter_in_code(s, anchor_var, sub_expr, copy_var, copy_ops, is_vec, ops)
            {
                return true;
            }
        }
        return false;
    }
    if let Value::Insert(stmts) = inner {
        if rewrite_direct_iter_stmts(stmts, anchor_var, sub_expr, copy_var, copy_ops, is_vec, ops) {
            return true;
        }
        for s in stmts {
            if rewrite_direct_iter_in_code(s, anchor_var, sub_expr, copy_var, copy_ops, is_vec, ops)
            {
                return true;
            }
        }
        return false;
    }
    let mut done = false;
    inner.for_each_child_mut(&mut |c| {
        if !done
            && rewrite_direct_iter_in_code(c, anchor_var, sub_expr, copy_var, copy_ops, is_vec, ops)
        {
            done = true;
        }
    });
    done
}

fn rewrite_direct_iter_stmts(
    stmts: &mut Vec<Value>,
    anchor_var: u16,
    sub_expr: &Value,
    copy_var: u16,
    copy_ops: &[Value],
    is_vec: bool,
    ops: (u32, u32, u32, u32, u32, u32),
) -> bool {
    let Some(anchor_pos) = stmts.iter().position(|s| stmt_sets_var(s, anchor_var)) else {
        return false;
    };
    let (op_iterate, op_step, op_step_key, op_len_vec, op_get_vn, op_ref_vn) = ops;
    let replacement = Value::Var(copy_var);
    let loop_pos = stmts[anchor_pos + 1..]
        .iter()
        .position(|s| {
            matches!(s.unspan(), Value::Loop(_))
                || matches!(s.unspan(), Value::Insert(inner) if inner.iter().any(|x| matches!(x.unspan(), Value::Loop(_))))
        })
        .map(|rel| anchor_pos + 1 + rel);
    if is_vec {
        let setup_end = loop_pos.unwrap_or(anchor_pos + 1);
        for setup in &mut stmts[anchor_pos..setup_end] {
            replace_sub_expr(setup, sub_expr, &replacement);
        }
        if let Some(lp) = loop_pos {
            retarget_vec_loop_ops(
                &mut stmts[lp],
                anchor_var,
                sub_expr,
                &replacement,
                (op_len_vec, op_get_vn, op_ref_vn),
            );
        }
    } else {
        for item in &mut stmts[anchor_pos..] {
            retarget_keyed_iter_ops(
                item,
                anchor_var,
                &replacement,
                (op_iterate, op_step, op_step_key),
            );
        }
    }
    stmts.splice(anchor_pos..anchor_pos, copy_ops.iter().cloned());
    true
}

fn replace_sub_expr(node: &mut Value, sub: &Value, replacement: &Value) {
    if node.unspan() == sub.unspan() {
        *node = replacement.clone();
        return;
    }
    node.unspan_mut()
        .for_each_child_mut(&mut |c| replace_sub_expr(c, sub, replacement));
}

fn retarget_keyed_iter_ops(
    node: &mut Value,
    state_var: u16,
    replacement: &Value,
    (op_iterate, op_step, op_step_key): (u32, u32, u32),
) {
    if let Value::Set(lhs, rhs) = node.unspan_mut()
        && *lhs == state_var
        && let Value::Call(d, args) = rhs.unspan_mut()
        && *d == op_iterate
        && !args.is_empty()
    {
        args[0] = replacement.clone();
        return;
    }
    if let Value::Call(d, args) = node.unspan_mut()
        && (*d == op_step || *d == op_step_key)
        && args.len() >= 2
        && matches!(args[0].unspan(), Value::Var(v) if *v == state_var)
    {
        args[1] = replacement.clone();
    }
    node.unspan_mut().for_each_child_mut(&mut |c| {
        retarget_keyed_iter_ops(
            c,
            state_var,
            replacement,
            (op_iterate, op_step, op_step_key),
        );
    });
}

fn retarget_vec_loop_ops(
    node: &mut Value,
    iter_var: u16,
    sub_expr: &Value,
    replacement: &Value,
    (op_len_vec, op_get_vn, op_ref_vn): (u32, u32, u32),
) {
    if let Value::Block(bl) = node.unspan_mut()
        && bl.name == "Vector Index"
        && bl.operators.iter().any(|o| o.reads_var(iter_var))
    {
        for op in &mut bl.operators {
            replace_sub_expr(op, sub_expr, replacement);
        }
        return;
    }
    if let Value::Call(d, args) = node.unspan_mut() {
        if (*d == op_get_vn || *d == op_ref_vn)
            && !args.is_empty()
            && args.last().is_some_and(|idx| idx.reads_var(iter_var))
            && args[0].unspan() == sub_expr.unspan()
        {
            args[0] = replacement.clone();
            return;
        }
        if args.len() == 2 && (args[0].reads_var(iter_var) || args[1].reads_var(iter_var)) {
            for a in args.iter_mut() {
                if let Value::Call(ld, largs) = a.unspan_mut()
                    && *ld == op_len_vec
                    && largs
                        .first()
                        .is_some_and(|x| x.unspan() == sub_expr.unspan())
                {
                    largs[0] = replacement.clone();
                }
            }
        }
    }
    node.unspan_mut().for_each_child_mut(&mut |c| {
        retarget_vec_loop_ops(
            c,
            iter_var,
            sub_expr,
            replacement,
            (op_len_vec, op_get_vn, op_ref_vn),
        );
    });
}

/// Return status when locating and rewriting the `occurrence`-th cursor creation call:
/// `Unhandled` = not in this subtree; `NeedsHoist` = replaced inside this expression, splice
/// `copy_ops` ahead of the enclosing statement; `Done` = already hoisted into a statement list.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CursorHoist {
    Unhandled,
    NeedsHoist,
    Done,
}

fn hoist_nth_cursor_copy(
    node: &mut Value,
    cursor_dnr: u32,
    occurrence: usize,
    seen: &mut usize,
    copy_var: u16,
    copy_ops: &[Value],
) -> CursorHoist {
    let inner = node.unspan_mut();
    if let Value::Block(bl) | Value::Loop(bl) = inner {
        for idx in 0..bl.operators.len() {
            match hoist_nth_cursor_copy(
                &mut bl.operators[idx],
                cursor_dnr,
                occurrence,
                seen,
                copy_var,
                copy_ops,
            ) {
                CursorHoist::Unhandled => {}
                CursorHoist::NeedsHoist => {
                    bl.operators.splice(idx..idx, copy_ops.iter().cloned());
                    return CursorHoist::Done;
                }
                CursorHoist::Done => return CursorHoist::Done,
            }
        }
        return CursorHoist::Unhandled;
    }
    if let Value::Insert(stmts) = inner {
        for idx in 0..stmts.len() {
            match hoist_nth_cursor_copy(
                &mut stmts[idx],
                cursor_dnr,
                occurrence,
                seen,
                copy_var,
                copy_ops,
            ) {
                CursorHoist::Unhandled => {}
                CursorHoist::NeedsHoist => {
                    stmts.splice(idx..idx, copy_ops.iter().cloned());
                    return CursorHoist::Done;
                }
                CursorHoist::Done => return CursorHoist::Done,
            }
        }
        return CursorHoist::Unhandled;
    }
    if let Value::Call(d, args) = inner {
        for a in args.iter_mut() {
            let st = hoist_nth_cursor_copy(a, cursor_dnr, occurrence, seen, copy_var, copy_ops);
            if st != CursorHoist::Unhandled {
                return st;
            }
        }
        if *d == cursor_dnr {
            let cur = *seen;
            *seen += 1;
            if cur == occurrence && !args.is_empty() {
                args[0] = Value::Var(copy_var);
                return CursorHoist::NeedsHoist;
            }
        }
        return CursorHoist::Unhandled;
    }
    let mut state = CursorHoist::Unhandled;
    inner.for_each_child_mut(&mut |c| {
        if state == CursorHoist::Unhandled {
            state = hoist_nth_cursor_copy(c, cursor_dnr, occurrence, seen, copy_var, copy_ops);
        }
    });
    state
}
