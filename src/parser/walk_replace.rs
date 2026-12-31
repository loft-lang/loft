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

use super::{
    Data, DefType, Deps, Function, Level, Parser, Type, Value, diagnostic_format, v_block, v_if,
    v_set,
};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
pub(crate) use crate::variables::walk_replace::{
    ActiveWalk, CAPTURE_SLOT_BIT, CursorSite, MarkedWrite, PlaceStep, ReplacePlace, WalkReplaceFn,
    WalkRewrite, WalkSite, WriteEvent,
};

/// Parameter / capture slot and inner steps replaced by `=` inside a callee.
pub(super) type ReplacedMap = HashMap<u32, Vec<(u16, Vec<PlaceStep>)>>;

/// The places each local that is a link may name ([`collect_link_places`]).
pub(super) type LinkPlaces = HashMap<u16, Vec<ReplacePlace>>;

fn const_u16(v: Option<&Value>) -> Option<u16> {
    match v?.unspan() {
        Value::Int(n) => u16::try_from(*n).ok(),
        _ => None,
    }
}

/// The collection a walk reads, its type, the state variable of a keyed range, and the local that
/// holds the source of one (`Parser::hold_range_source`).
pub(crate) type WalkSource = (Value, Type, Option<u16>, Option<u16>);

impl Parser {
    /// Extract a [`ReplacePlace`] from `node`.  Fallback `_ => None`: a literal or non-projection
    /// call answers a fresh or computed value, not an assignable place in a frame variable, so no
    /// `=` write can replace it.
    pub(crate) fn replace_place_of(&self, node: &Value) -> Option<ReplacePlace> {
        self.replace_place_in(&self.vars, node)
    }

    /// [`Self::replace_place_of`] for an expression of the function whose variables are `vars`:
    /// a field's struct is the declared type of the variable it is read through.
    pub(crate) fn replace_place_in(&self, vars: &Function, node: &Value) -> Option<ReplacePlace> {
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
            return self.replace_place_in(vars, rhs);
        }
        // The unwrap of a whole local checks the local itself and binds no temp.
        if let Some(local) = crate::use_analysis::discharged_variable(inner) {
            return self.replace_place_in(vars, local);
        }
        // `x?` reads the local where it is present and a value of its own where it is not.
        if let Some(local) = crate::use_analysis::defaulted_local(&self.data, inner) {
            return self.replace_place_in(vars, local);
        }
        match inner {
            // A field of an OPEN instance, deferred to each monomorph (`Parser::TV_FIELD`): the
            // other spelling of `OpGetField`, so a generic body's walk over `q.items` and its
            // write to `q.items` are one place (`@FR-I-Snapshot`).
            Value::Block(bl) if bl.name == Self::TV_FIELD => {
                let [Value::Int(open), Value::Int(f_nr), receiver] = bl.operators.as_slice() else {
                    return None;
                };
                let mut p = self.replace_place_in(vars, receiver)?;
                p.steps.push(PlaceStep::OpenField {
                    open: u32::try_from(*open).ok()?,
                    f_nr: u16::try_from(*f_nr).ok()?,
                });
                Some(p)
            }
            // `@FR-B-Ref-Lvalue` — a field or an element handed to a `&` parameter is bound to a
            // carrier in front of the call: the argument names the place the carrier links.
            Value::Insert(ops) => {
                let [Value::Set(carrier, place), link] = ops.as_slice() else {
                    return None;
                };
                let Value::Call(d, args) = link.unspan() else {
                    return None;
                };
                (self.data.def(*d).name() == "OpCreateStack"
                    && matches!(args.first().map(Value::unspan), Some(Value::Var(v)) if v == carrier))
                .then(|| self.replace_place_in(vars, place))
                .flatten()
            }
            Value::Var(v) => Some(ReplacePlace {
                root: *v,
                steps: Vec::new(),
                binds_link: false,
            }),
            Value::TupleGet(base, idx) => {
                let mut p = ReplacePlace {
                    root: *base,
                    steps: Vec::new(),
                    binds_link: false,
                };
                p.steps.push(PlaceStep::TupleMember(*idx));
                Some(p)
            }
            Value::Call(d, args) if !args.is_empty() => {
                let name = self.data.def(*d).name();
                if matches!(name, "OpVarRef" | "OpCreateStack") {
                    return self.replace_place_in(vars, &args[0]);
                }
                if matches!(name, "OpGetField" | "OpGetDbRef") {
                    let mut p = self.replace_place_in(vars, &args[0])?;
                    let offset = const_u16(args.get(1))?;
                    let struct_tp = if name == "OpGetField" {
                        self.keyed_field_site_in(vars, inner)
                            .map_or(u16::MAX, |(st, _)| st)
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
                    let mut p = self.replace_place_in(vars, &args[0])?;
                    p.steps.push(PlaceStep::Element);
                    return Some(p);
                }
                None
            }
            _ => None,
        }
    }

    /// Is a walk's source held by a local the lowering made, which no write of the program can
    /// name or replace?  A `match` or `is` payload binding (`_mv_ts_1`) is made too, but it views
    /// a place the program does replace (`if x is Nd { ts } { for k in ts { x = k; … } }`).
    fn compilers_own_source(&self, root: u16) -> bool {
        self.vars.is_compiler_generated(root) && !self.vars.label(root).starts_with("_mv_")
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
    /// every enclosing walk.  A write that replaces an enclosing walk's source by name marks its
    /// statement ([`Parser::walk_write_mark`]): the walk's copy is made there, so the walk
    /// follows its own moves until the replace (`@FR-I-Position`).  A `+=` into a keyed
    /// collection whose element holds a walk's vector is recorded as a possible same-key
    /// replace (`@FR-I-Write`, [`Parser::record_keyed_insert`]).  Called with the right side
    /// still to come: a `&` there makes a local a link, and writes nothing at the place it is
    /// bound to (`@FR-B-Ref-Repoint`).
    pub(crate) fn record_replace_write(&mut self, to: &Value, op: &str, to_tp: &Type) {
        if self.first_pass || self.default {
            return;
        }
        if op == "+=" {
            self.record_keyed_insert(to, to_tp);
            return;
        }
        if op != "=" {
            return;
        }
        let Some(mut place) = self.replace_place_of(to) else {
            return;
        };
        place.binds_link = place.steps.is_empty() && self.lexer.peek_token("&");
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
        let marks = self.vars.walk_replace.as_ref().is_some_and(|wr| {
            wr.active_walks
                .iter()
                .any(|a| a.src.iter().any(|sp| place.replaces(sp, &self.database)))
        });
        let wr = self.walk_replace_mut();
        for a in &mut wr.active_walks {
            a.writes.push(place.clone());
        }
        if marks {
            wr.marks.push(MarkedWrite {
                place: place.clone(),
                keyed: None,
            });
        }
        wr.writes.push(WriteEvent {
            seq,
            loop_nr,
            place,
        });
        if marks {
            self.walk_write_mark = true;
        }
    }

    /// `@FR-I-Write` — `c += [r]` into a `hash`, `index` or `sorted` whose element holds the
    /// vector an enclosing walk reads (`for x in c[k]!.items`): when `r`'s key is the walked
    /// element's, the insert replaces that element, and the walk goes on over the vector it
    /// started with (`@FR-I-Replace`).  Which it is, only the key at run time says, so the
    /// statement is marked and the isolation compares the keys there.  A `+=` that cannot
    /// reach a walked element records nothing.
    fn record_keyed_insert(&mut self, to: &Value, to_tp: &Type) {
        let (el, keys) = match to_tp.peel_link().base() {
            Type::Hash(el, keys, _) => (*el, keys.clone()),
            Type::Sorted(el, keys, _) | Type::Index(el, keys, _) => {
                (*el, keys.iter().map(|(k, _)| k.clone()).collect())
            }
            _ => return,
        };
        let Some(place) = self.replace_place_of(to) else {
            return;
        };
        let element = place.with_suffix(&[PlaceStep::Element]);
        let Some(wr) = self.vars.walk_replace.as_ref() else {
            return;
        };
        let hits: Vec<bool> = wr
            .active_walks
            .iter()
            .map(|a| {
                a.src.iter().any(|sp| {
                    sp.steps.len() > element.steps.len() && element.replaces(sp, &self.database)
                })
            })
            .collect();
        if !hits.contains(&true) {
            return;
        }
        let key_def = crate::typedef::key_bearing_def(&self.data, el);
        let wr = self.walk_replace_mut();
        for (a, hit) in wr.active_walks.iter_mut().zip(hits) {
            if hit {
                a.inserts.push(place.clone());
            }
        }
        wr.marks.push(MarkedWrite {
            place,
            keyed: Some((key_def, keys)),
        });
        self.walk_write_mark = true;
    }

    /// Resolve the underlying collection expression, collection `Type`, and optional keyed-range
    /// `OpIterate` state variable before walk lowering wraps `expr` into a temp, snapshot or `Iter`.
    pub(crate) fn extract_walk_source(&self, expr: &Value, in_type: &Type) -> Option<WalkSource> {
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
                return Some((sub, Type::Vector(Box::new(elm), deps), None, None));
            }
            if let Some((sv, sub)) = find_keyed_range_iterate(init, &self.data)
                && let Some(ktp) = self.range_walks.get(&(self.context, sv))
            {
                // The place the walk reads is the one its source names, not the local that holds
                // it (`hold_range_source`).
                let held = Self::held_range_source(expr);
                let sub = match (held, init.unspan()) {
                    (Some(_), Value::Insert(ops)) => match ops.first().map(Value::unspan) {
                        Some(Value::Set(_, source)) => (**source).clone(),
                        _ => sub,
                    },
                    _ => sub,
                };
                return Some((sub, ktp.peel_link().clone(), Some(sv), held));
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
            return Some((args[0].clone(), in_type.peel_link().clone(), None, None));
        }
        let peeled = in_type.peel_link();
        if matches!(peeled.base(), Type::Vector(..)) || crate::data::is_keyed(peeled.base()) {
            return Some((expr.clone(), peeled.clone(), None, None));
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
        if self.compilers_own_source(place.root) {
            return false;
        }
        self.walk_replace_mut().active_walks.push(ActiveWalk {
            src: vec![place],
            ..ActiveWalk::default()
        });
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
        let Some(active) = wr.active_walks.pop() else {
            return;
        };
        if let Some(rewrite) = rewrite {
            wr.walks.push(WalkSite {
                src_places: active.src,
                direct_writes: active.writes,
                inserts: active.inserts,
                rewrite,
            });
        }
    }

    #[must_use]
    pub(crate) fn build_walk_rewrite(
        walk_src: Option<WalkSource>,
        held_var: Option<u16>,
        scratch_var: u16,
        iter_var: u16,
        state_var: u16,
        for_var: u16,
        step_var: u16,
    ) -> Option<WalkRewrite> {
        let (sub_expr, coll_tp, range_sv, range_held) = walk_src?;
        if scratch_var != u16::MAX {
            Some(WalkRewrite::Snapshot {
                scratch_var,
                coll_tp,
                for_var,
                step_var,
            })
        } else if let Some(hv) = held_var.or(range_held) {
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
        let Some((sub, coll_tp, range_sv, range_held)) = self.extract_walk_source(src_expr, src_tp)
        else {
            return;
        };
        let Some(place) = self.replace_place_of(&sub) else {
            return;
        };
        if self.compilers_own_source(place.root) {
            return;
        }
        let rewrite = if let Some(held_var) = held.or(range_held) {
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
            inserts: Vec::new(),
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
        if self.compilers_own_source(place.root) {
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

    /// `@FR-I-Replace` — post-pass-2 whole-program isolation and the cross-argument checks for
    /// a cursor and for a walked parameter ([`Parser::report_walk_replace_cross_args`]).
    pub(crate) fn isolate_replaced_walk_sources(&mut self) {
        if self.default {
            return;
        }
        let any_sites = (0..self.data.definitions()).any(|d| {
            matches!(self.data.def(d).def_type, DefType::Function)
                && !self.data.body(d).variables.done
                && self
                    .data
                    .body(d).variables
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
        self.report_walk_replace_cross_args(&replaced_params, &refused_calls);
        if crate::env_once!(std::env::var_os("LOFT_NO_WALK_REPLACE_COPY").is_some()) {
            return;
        }
        let def_count = self.data.definitions();
        for d_nr in 0..def_count {
            if !matches!(self.data.def(d_nr).def_type, DefType::Function)
                || self.data.body(d_nr).variables.done
            {
                continue;
            }
            let Some(wr) = self.data.bodies[d_nr as usize].variables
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
        let mut fn_links: HashMap<u32, LinkPlaces> = HashMap::default();
        let mut max_target_steps: Option<usize> = None;
        for d_nr in 0..self.data.definitions() {
            if !matches!(self.data.def(d_nr).def_type, DefType::Function) {
                continue;
            }
            let def = self.data.def(d_nr);
            let def_body = self.data.body(d_nr);
            if matches!(def_body.code.unspan(), Value::Null) {
                continue;
            }
            let links = collect_link_places(&def_body.code, &def_body.variables, self);
            if !def_body.variables.done
                && let Some(wr) = def_body.variables.walk_replace.as_ref()
            {
                for w in &wr.walks {
                    for sp in &w.src_places {
                        for p in link_places(sp, &links) {
                            let d = p.steps.len();
                            max_target_steps = Some(max_target_steps.map_or(d, |m| m.max(d)));
                        }
                    }
                }
                for c in &wr.cursors {
                    for sp in &c.src_places {
                        for p in link_places(sp, &links) {
                            let d = p.steps.len();
                            max_target_steps = Some(max_target_steps.map_or(d, |m| m.max(d)));
                        }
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
        // A callee's replace is also held against a walk in ANOTHER frame, at the place a
        // caller's argument names (`f(h.r.items, h)`, [`Parser::report_walk_replace_cross_args`]):
        // keep places as deep as an argument's place and a walk's source together.
        let max_steps = max_steps + self.deepest_call_argument();
        for d_nr in 0..self.data.definitions() {
            if !matches!(self.data.def(d_nr).def_type, DefType::Function) {
                continue;
            }
            let def = self.data.def(d_nr);
            let def_body = self.data.body(d_nr);
            let Some(wr) = def_body.variables.walk_replace.as_ref() else {
                continue;
            };
            let empty_links = LinkPlaces::default();
            let links = fn_links.get(&d_nr).unwrap_or(&empty_links);
            for ev in &wr.writes {
                for resolved in link_places(&ev.place, links) {
                    record_param_or_capture_replace(
                        d_nr,
                        &resolved,
                        &def_body.variables,
                        max_steps,
                        &mut out,
                    );
                }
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
                let def_body = self.data.body(d_nr);
                if matches!(def_body.code.unspan(), Value::Null) {
                    continue;
                }
                let links = fn_links.get(&d_nr);
                let call_places = self.collect_call_replaced_places(d_nr, &def_body.code, &out, links);
                for place in call_places {
                    if record_param_or_capture_replace(
                        d_nr,
                        &place,
                        &def_body.variables,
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

    /// Does writing `=` to `w` give one of `sources` a new value, whichever of its links' places
    /// it writes?
    fn links_replace(
        &self,
        w: &ReplacePlace,
        links: &LinkPlaces,
        sources: &[ReplacePlace],
    ) -> bool {
        link_places(w, links)
            .iter()
            .any(|p| sources.iter().any(|sp| p.replaces(sp, &self.database)))
    }

    /// The most steps any call argument's place takes (`h.r.items` takes two), in the
    /// functions this unit compiles.
    fn deepest_call_argument(&self) -> usize {
        let mut deepest = 0;
        for d_nr in 0..self.data.definitions() {
            let def = self.data.def(d_nr);
            let def_body = self.data.body(d_nr);
            if !matches!(def.def_type, DefType::Function) || def_body.variables.done {
                continue;
            }
            def_body.code.walk(&mut |node| {
                if let Value::Call(_, args) = node {
                    for a in args {
                        if let Some(p) = self.replace_place_of(a) {
                            deepest = deepest.max(p.steps.len());
                        }
                    }
                }
            });
        }
        deepest
    }

    pub(super) fn collect_call_replaced_places(
        &self,
        d_nr: u32,
        subtree: &Value,
        replaced: &ReplacedMap,
        links: Option<&LinkPlaces>,
    ) -> Vec<ReplacePlace> {
        let def = self.data.def(d_nr);
        let def_body = self.data.body(d_nr);
        let full_code = &def_body.code;
        let vars = &def_body.variables;
        let fnref_targets = collect_fnref_targets(full_code);
        let clos_builds = collect_closure_builds(full_code, &self.vars, &self.data, self);
        let mut found = Vec::new();
        let empty_links = LinkPlaces::default();
        let links_map = links.unwrap_or(&empty_links);

        subtree.walk(&mut |node| match node {
            Value::Call(callee, args) => {
                for pl in handed_closure_replaces(args, replaced, &fnref_targets, &clos_builds) {
                    push_links(&mut found, &pl, links_map);
                }
                if let Some(entries) = replaced.get(callee) {
                    for (slot, steps) in entries {
                        if slot & CAPTURE_SLOT_BIT != 0 {
                            continue;
                        }
                        if let Some(arg) = args.get(*slot as usize)
                            && let Some(base) = self.replace_place_of(arg)
                        {
                            push_links(&mut found, &base.with_suffix(steps), links_map);
                        }
                    }
                }
            }
            Value::CallRef(fn_var, args) => {
                for pl in handed_closure_replaces(args, replaced, &fnref_targets, &clos_builds) {
                    push_links(&mut found, &pl, links_map);
                }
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
                                    push_links(&mut found, &cap_base.with_suffix(steps), links_map);
                                }
                            } else if let Some(arg) = args.get(*slot as usize)
                                && let Some(base) = self.replace_place_of(arg)
                            {
                                push_links(&mut found, &base.with_suffix(steps), links_map);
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
                            push_links(&mut found, &base, links_map);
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
                || self.data.body(d_nr).variables.done
            {
                continue;
            }
            let def = self.data.def(d_nr);
            let def_body = self.data.body(d_nr);
            let Some(wr) = def_body.variables.walk_replace.as_ref() else {
                continue;
            };
            if wr.cursors.is_empty() {
                continue;
            }
            let links = collect_link_places(&def_body.code, &def_body.variables, self);
            let cursor_vars = collect_cursor_var_places(&def_body.code, &wr.cursors, &links);
            let file = def.position.file;

            walk_lined_ir(&def_body.code, def.position.line, &mut |node, line| {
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
                    let write_places = link_places(&c_base.with_suffix(steps), &links);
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
                        if let Some(write_place) = write_places
                            .iter()
                            .find(|w| cur_places.iter().any(|cp| w.replaces(cp, &self.database)))
                        {
                            reported_pair.insert((k, j));
                            refused_sites.insert((d_nr, line));
                            let cname = def_body.variables.written_name(write_place.root);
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
        let mut code = self.data.bodies[d_nr as usize].code.clone();
        let links = collect_link_places(&code, &self.data.body(d_nr).variables, self);
        let view_aliases = collect_local_view_aliases(&code, &self.data.body(d_nr).variables, self);

        // The `walk replace` blocks, numbered in source order: the n-th is `wr.marks[n]`.  A
        // count that disagrees leaves every walk its copy at the start.
        let mut marked = 0usize;
        number_walk_marks(&mut code, &mut marked);
        let marks_paired = marked == wr.marks.len();

        // 1. Check and rewrite walks whose source place is replaced in their body/filter.
        let mut walks_to_apply: Vec<(usize, WalkRewrite, Vec<ReplacePlace>)> = Vec::new();
        for (idx, walk) in wr.walks.iter().enumerate() {
            let src_places = resolved_src_places(&walk.src_places, &links, &view_aliases);
            let direct_hit = walk
                .direct_writes
                .iter()
                .any(|w| self.links_replace(w, &links, &src_places));
            let by_call = find_walk_loop(&code, &walk.rewrite).is_some_and(|loop_ir| {
                self.collect_call_replaced_places(d_nr, loop_ir, replaced, Some(&links))
                    .iter()
                    .any(|cw| src_places.iter().any(|sp| cw.replaces(sp, &self.database)))
            });
            if direct_hit || by_call || !walk.inserts.is_empty() {
                // `@FR-I-Replace`, `@FR-I-Position` — a vector walk replaced only by marked
                // statements takes its copy at the replace (`isolate_at_the_replace`); any
                // other route keeps the copy at the walk's start.
                let marked_only = marks_paired
                    && !by_call
                    && walk.direct_writes.iter().all(|w| {
                        !self.links_replace(w, &links, &src_places)
                            || walk
                                .src_places
                                .iter()
                                .any(|sp| w.replaces(sp, &self.database))
                    });
                let late = if marked_only { src_places } else { Vec::new() };
                if direct_hit || by_call || marked_only {
                    walks_to_apply.push((idx, walk.rewrite.clone(), late));
                }
            }
        }

        // 2. Check and rewrite cursors whose source place is replaced in the function.
        let cursors_to_apply = self.cursors_replaced(
            d_nr,
            &code,
            wr,
            &links,
            &view_aliases,
            replaced,
            refused_calls,
        );

        if walks_to_apply.is_empty() && cursors_to_apply.is_empty() {
            clear_walk_marks(&mut code);
            self.data.bodies[d_nr as usize].code = code;
            return;
        }

        let prev_context = self.context;
        let prev_first_pass = self.first_pass;
        self.context = d_nr;
        self.first_pass = false;
        let saved_vars = std::mem::replace(
            &mut self.vars,
            std::mem::replace(
                &mut self.data.bodies[d_nr as usize].variables,
                Function::new("", ""),
            ),
        );

        let mut mint_seq: u16 = 0;
        for (_, rw, late) in walks_to_apply {
            let why = if late.is_empty() {
                Err(if marks_paired {
                    "replaced through a call or a link"
                } else {
                    "marks unpaired"
                })
            } else if crate::env_once!(std::env::var_os("LOFT_NO_WALK_LATE_COPY").is_some()) {
                Err("LOFT_NO_WALK_LATE_COPY")
            } else {
                self.isolate_at_the_replace(&mut code, &rw, &late, &wr.marks, &links, &mut mint_seq)
            };
            if let Err(why) = why {
                report_copied_at_start(self.data.def(d_nr).name(), why);
                self.apply_walk_isolation(&mut code, rw, &mut mint_seq);
            }
        }
        clear_walk_marks(&mut code);
        for cur in cursors_to_apply {
            self.apply_cursor_isolation(&mut code, &cur, &mut mint_seq);
        }

        let updated_vars = std::mem::replace(&mut self.vars, saved_vars);
        self.data.set_body(d_nr, updated_vars);
        self.data.bodies[d_nr as usize].code = code;
        self.context = prev_context;
        self.first_pass = prev_first_pass;
    }

    /// The cursors of the function whose source a write or a call replaces after they were
    /// made, or anywhere for one inside a loop: each takes a copy of its source.
    #[expect(
        clippy::too_many_arguments,
        reason = "the function's own maps, computed once"
    )]
    fn cursors_replaced(
        &self,
        d_nr: u32,
        code: &Value,
        wr: &WalkReplaceFn,
        links: &LinkPlaces,
        view_aliases: &HashMap<u16, ReplacePlace>,
        replaced: &ReplacedMap,
        refused_calls: &HashSet<(u32, u32)>,
    ) -> Vec<CursorSite> {
        let mut cursors_to_apply: Vec<CursorSite> = Vec::new();
        if !wr.cursors.is_empty() {
            let all_call_replaces =
                self.collect_lined_call_replaces(d_nr, code, replaced, links, refused_calls);
            for cur in &wr.cursors {
                let src_places = resolved_src_places(&cur.src_places, links, view_aliases);
                let in_loop = cur.loop_nr != u16::MAX;
                let loops = &self.data.body(d_nr).variables;
                // `@FR-I-Replace` — a write reaches a cursor it follows in the text, or one
                // it shares a loop with, whose next turn runs it again.  One that stands
                // before the cursor and outside every loop around it has run for the last
                // time: a `for` evaluates its source once (`@FR-I-For`), so the write
                // before `for x in v as iterator<T>` is no replacement under that walk.
                let reaches = |ev_loop: u16, ev_seq| {
                    if crate::env_once!(std::env::var_os("LOFT_NO_WALK_LOOP_REACH").is_some()) {
                        return in_loop || ev_loop != u16::MAX || ev_seq > cur.seq;
                    }
                    ev_seq > cur.seq || loops.loops_meet(cur.loop_nr, ev_loop)
                };
                let direct_hit = wr.writes.iter().any(|ev| {
                    reaches(ev.loop_nr, ev.seq) && self.links_replace(&ev.place, links, &src_places)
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
        cursors_to_apply
    }

    fn collect_lined_call_replaces(
        &self,
        d_nr: u32,
        code: &Value,
        replaced: &ReplacedMap,
        links: &LinkPlaces,
        refused_calls: &HashSet<(u32, u32)>,
    ) -> Vec<(u32, ReplacePlace)> {
        let def = self.data.def(d_nr);
        let fnref_targets = collect_fnref_targets(code);
        let clos_builds = collect_closure_builds(code, &self.vars, &self.data, self);
        let mut out = Vec::new();

        walk_lined_ir(code, def.position.line, &mut |node, line| {
            if refused_calls.contains(&(d_nr, line)) {
                return;
            }
            match node {
                // The walker visits a span's node itself: the span adds no call of its own.
                Value::Span(..) => {}
                Value::Call(callee, args) => {
                    for pl in handed_closure_replaces(args, replaced, &fnref_targets, &clos_builds)
                    {
                        out.extend(link_places(&pl, links).into_iter().map(|p| (line, p)));
                    }
                    if let Some(entries) = replaced.get(callee) {
                        for (slot, steps) in entries {
                            if slot & CAPTURE_SLOT_BIT != 0 {
                                continue;
                            }
                            if let Some(arg) = args.get(*slot as usize)
                                && let Some(base) = self.replace_place_of(arg)
                            {
                                out.extend(
                                    link_places(&base.with_suffix(steps), links)
                                        .into_iter()
                                        .map(|p| (line, p)),
                                );
                            }
                        }
                    }
                }
                Value::CallRef(fn_var, args) => {
                    for pl in handed_closure_replaces(args, replaced, &fnref_targets, &clos_builds)
                    {
                        out.extend(link_places(&pl, links).into_iter().map(|p| (line, p)));
                    }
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
                                        out.extend(
                                            link_places(&cap_base.with_suffix(steps), links)
                                                .into_iter()
                                                .map(|p| (line, p)),
                                        );
                                    }
                                } else if let Some(arg) = args.get(*slot as usize)
                                    && let Some(base) = self.replace_place_of(arg)
                                {
                                    out.extend(
                                        link_places(&base.with_suffix(steps), links)
                                            .into_iter()
                                            .map(|p| (line, p)),
                                    );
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
            let (copy_var, mut ops) = self.mint_walk_vector(tag, &base_tp, &elm_tp)?;
            let rec_tp = Value::Int(self.append_elem_tp(&elm_tp));
            ops.push(self.cl("OpAppendVector", &[Value::Var(copy_var), src_expr, rec_tp]));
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

    /// A vector store of the walk's own, empty: `__walk_cp_N` the vector in a fresh store
    /// `__walk_vdb_N`, which the copy depends on, and the statements that make them.
    fn mint_walk_vector(
        &mut self,
        tag: u16,
        base_tp: &Type,
        elm_tp: &Type,
    ) -> Option<(u16, Vec<Value>)> {
        let copy_var = self.vars.add_temp_var(&format!("__walk_cp_{tag}"), base_tp);
        if copy_var == u16::MAX {
            return None;
        }
        self.vars.defined(copy_var);
        let vec_def = self.data.vector_def(&mut self.lexer, elm_tp);
        let db_tp = Type::Reference(vec_def, Deps::none());
        let db = self.vars.add_temp_var(&format!("__walk_vdb_{tag}"), &db_tp);
        if db == u16::MAX {
            return None;
        }
        self.vars.defined(db);
        self.vars.depend(copy_var, db);
        let vec_db_tp = self.get_type(&db_tp);
        let vec_fld_tp = self.get_type(base_tp);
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
        ];
        Some((copy_var, ops))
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

    /// `@FR-I-Replace` with `@FR-I-Position` — a vector walk reads its own vector until a marked
    /// statement replaces it.  There, once, the vector is copied into a store of the walk's own
    /// and the walk's view (`_vector_N`) rebound to the copy, so the walk follows its own moves
    /// up to the replace and goes on over the vector it started with after it.  A `+=` into
    /// the keyed collection holding the walked element switches only where the inserted
    /// record's key is the walked element's: the walk's lookup keys are read once, into
    /// temporaries, before the walk, and compared field by field before each `OpFinishRecord`.
    ///
    /// Answers `false`, changing nothing, where the walk is not a vector walk over a view bound
    /// before its loop, where no marked statement inside the loop reaches it, or where one does
    /// and has no place for the switch (a keyed insert without `OpFinishRecord`, a lookup the
    /// walk does not read through) — the caller then copies at the walk's start, as before.
    fn isolate_at_the_replace(
        &mut self,
        code: &mut Value,
        rw: &WalkRewrite,
        src_places: &[ReplacePlace],
        marks: &[MarkedWrite],
        links: &LinkPlaces,
        mint_seq: &mut u16,
    ) -> Result<(), &'static str> {
        if let WalkRewrite::DirectIter { coll_tp, .. } = rw
            && crate::data::is_keyed(&coll_tp.peel_link().without_deps())
        {
            return self.isolate_keyed_at_the_replace(code, rw, src_places, marks, links, mint_seq);
        }
        // The walk binds its vector once, into the view its loop reads (`_vector_N`).
        let WalkRewrite::Held {
            held_var: anchor_var,
            coll_tp,
        } = rw
        else {
            return Err("not a walk over a bound view");
        };
        let mut taken = None;
        take_set_rhs(code, *anchor_var, &mut taken);
        let Some(sub_expr) = taken else {
            return Err("no anchor statement");
        };
        let sub_expr = &sub_expr;
        let base_tp = coll_tp.peel_link().without_deps();
        let Type::Vector(elm, _) = base_tp.base() else {
            return Err("not a vector walk");
        };
        let elm_tp = (**elm).clone();
        let op_finish = self.data.def_nr("OpFinishRecord");
        let Some(loop_ir) = find_walk_loop(code, rw) else {
            return Err("no walk loop");
        };
        let hits = self.marks_reaching(loop_ir, src_places, marks, links);
        if hits.is_empty() {
            return Err("no mark reaches it");
        }
        let lookups = self.keyed_lookups(code, rw, sub_expr, &hits, marks, links)?;

        // The walk's own store, empty until a replace fills it, and the flag that says it did.
        let tag = *mint_seq;
        *mint_seq = mint_seq.saturating_add(1);
        let Some((copy_var, mut setup)) = self.mint_walk_vector(tag, &base_tp, &elm_tp) else {
            return Err("no temp slot");
        };
        let flag = self
            .vars
            .add_temp_var(&format!("__walk_rep_{tag}"), &crate::data::I32);
        if flag == u16::MAX {
            return Err("no temp slot");
        }
        self.vars.defined(flag);
        let rec_tp = Value::Int(self.append_elem_tp(&elm_tp));
        setup.push(v_set(flag, Value::Int(0)));
        let key_vars = self.read_lookup_keys(tag, &lookups, &mut setup)?;

        // The switch: fill the walk's store from its view, once, and read the copy from then on.
        let switch = v_block(
            vec![
                self.cl(
                    "OpAppendVector",
                    &[Value::Var(copy_var), Value::Var(*anchor_var), rec_tp],
                ),
                v_set(flag, Value::Int(1)),
                v_set(*anchor_var, Value::Var(copy_var)),
            ],
            Type::Void,
            "walk switch",
        );
        let guards = self.switch_guards(
            code, rw, &hits, marks, links, &lookups, &key_vars, flag, &switch,
        )?;

        // Rewrite: the setup before the walk's view, the guards at the marks.
        if !insert_before_anchor(code, *anchor_var, &setup) {
            return Err("no anchor statement");
        }
        for (k, per_elm, guard) in guards {
            put_switch_at_mark(code, k, per_elm.as_ref(), &guard, op_finish);
        }
        // The view reads either store.
        let cur = self.vars.tp(*anchor_var).clone();
        let mut deps = cur.depend();
        push_unique(&mut deps, copy_var);
        self.vars
            .set_type(*anchor_var, cur.with_deps(&Deps::frame(deps)));
        Ok(())
    }

    /// For each keyed insert among `hits`: the collection's place, the walk's own lookup in it
    /// (`OpGetRecord` in `sub_expr`), the key's record type and the key's field names.  A
    /// lookup key the walk could read differently later (not a variable or a constant), or an
    /// insert with no `OpFinishRecord` to guard, leaves the walk its copy at the start.
    fn keyed_lookups(
        &self,
        code: &Value,
        rw: &WalkRewrite,
        sub_expr: &Value,
        hits: &[usize],
        marks: &[MarkedWrite],
        links: &LinkPlaces,
    ) -> Result<Vec<KeyedLookup>, &'static str> {
        let op_finish = self.data.def_nr("OpFinishRecord");
        let op_get_record = self.data.def_nr("OpGetRecord");
        let mut lookups: Vec<KeyedLookup> = Vec::new();
        for &k in hits {
            let m = &marks[k];
            let Some((key_def, keys)) = &m.keyed else {
                continue;
            };
            let place = link_places(&m.place, links);
            if lookups.iter().any(|l| l.place == place) {
                continue;
            }
            let mut found = None;
            sub_expr.any_node(&mut |n| {
                if let Value::Call(d, args) = n
                    && *d == op_get_record
                    && args.len() == 3 + keys.len()
                    && self
                        .replace_place_of(&args[0])
                        .is_some_and(|p| link_places(&p, links) == place)
                {
                    found = Some(args[3..].to_vec());
                    return true;
                }
                false
            });
            let Some(key_args) = found else {
                return Err("keyed lookup missing");
            };
            if !key_args.iter().all(|a| {
                matches!(
                    a.unspan(),
                    Value::Var(_)
                        | Value::Int(_)
                        | Value::Long(_)
                        | Value::Text(_)
                        | Value::Enum(..)
                )
            }) {
                return Err("lookup key is not a variable or a constant");
            }
            let mut has_finish = false;
            loop_ir_marked(code, rw, k, &mut |c| {
                has_finish |= matches!(c, Value::Call(d, _) if *d == op_finish);
            });
            if !has_finish {
                return Err("keyed insert without a finish");
            }
            lookups.push(KeyedLookup {
                place,
                key_args,
                key_def: *key_def,
                keys: keys.clone(),
            });
        }
        Ok(lookups)
    }

    /// The lookup keys, read once before the walk into temporaries (`__walk_key_N_i`): the
    /// walked element is the one they name, whatever the body later does to the variables
    /// they were read from.  The walk's own lookup stays as written, so the body's moves
    /// through the same lookup still name the walked vector.
    fn read_lookup_keys(
        &mut self,
        tag: u16,
        lookups: &[KeyedLookup],
        setup: &mut Vec<Value>,
    ) -> Result<Vec<Vec<(u16, usize, Type)>>, &'static str> {
        let mut key_vars = Vec::new();
        for l in lookups {
            let mut vars = Vec::new();
            for (i, name) in l.keys.iter().enumerate() {
                let attr = self.data.attr(l.key_def, name);
                if attr == usize::MAX {
                    return Err("key field missing");
                }
                let ktp = self.data.attr_type(l.key_def, attr).without_deps();
                let kv = self
                    .vars
                    .add_temp_var(&format!("__walk_key_{tag}_{i}"), &ktp);
                if kv == u16::MAX {
                    return Err("no temp slot");
                }
                self.vars.defined(kv);
                setup.push(v_set(kv, l.key_args[i].clone()));
                vars.push((kv, attr, ktp));
            }
            key_vars.push(vars);
        }
        Ok(key_vars)
    }

    /// One guard per marked statement in `hits`: `switch` once, while `flag` says it has not
    /// run.  A keyed insert gets one guard per record it finishes, which switches only where
    /// that record's key is the walked element's (`key_vars`, field by field).
    #[expect(
        clippy::too_many_arguments,
        reason = "the parts of one switch, built by the caller"
    )]
    fn switch_guards(
        &mut self,
        code: &Value,
        rw: &WalkRewrite,
        hits: &[usize],
        marks: &[MarkedWrite],
        links: &LinkPlaces,
        lookups: &[KeyedLookup],
        key_vars: &[Vec<(u16, usize, Type)>],
        flag: u16,
        switch: &Value,
    ) -> Result<Vec<SwitchGuard>, &'static str> {
        let op_finish = self.data.def_nr("OpFinishRecord");
        let not_yet = self.cl("OpEqInt", &[Value::Var(flag), Value::Int(0)]);
        let mut guards = Vec::new();
        for &k in hits {
            let m = &marks[k];
            if m.keyed.is_none() {
                guards.push((k, None, v_if(not_yet.clone(), switch.clone(), Value::Null)));
                continue;
            }
            let place = link_places(&m.place, links);
            let Some(at) = lookups.iter().position(|l| l.place == place) else {
                return Err("keyed lookup missing");
            };
            let key_def = lookups[at].key_def;
            let mut elms = Vec::new();
            loop_ir_marked(code, rw, k, &mut |n| {
                if let Value::Call(d, args) = n.unspan()
                    && *d == op_finish
                    && let Some(Value::Var(e)) = args.get(1).map(Value::unspan)
                {
                    elms.push(*e);
                }
            });
            let mut per_elm = HashMap::default();
            for e in elms {
                let mut cond = not_yet.clone();
                for (kv, attr, ktp) in key_vars[at].iter().rev() {
                    let read = self.get_field(key_def, *attr, Value::Var(e));
                    let same = self.op("==", read, Value::Var(*kv), ktp.clone());
                    cond = v_if(cond, same, Value::Boolean(false));
                }
                per_elm.insert(e, v_if(cond, switch.clone(), Value::Null));
            }
            guards.push((k, Some(per_elm), Value::Null));
        }
        Ok(guards)
    }

    /// The marked statements inside `loop_ir` that replace what the walk reads: a write whose
    /// place replaces one of the walk's source places, or a keyed insert into the collection
    /// whose element holds the walked vector.
    fn marks_reaching(
        &self,
        loop_ir: &Value,
        src_places: &[ReplacePlace],
        marks: &[MarkedWrite],
        links: &LinkPlaces,
    ) -> Vec<usize> {
        let mut inside = Vec::new();
        loop_ir.any_node(&mut |n| {
            if let Value::Block(b) = n.unspan()
                && b.name == "walk replace"
                && b.var_size > 0
            {
                inside.push(usize::from(b.var_size - 1));
            }
            false
        });
        let reaches = |m: &MarkedWrite| -> bool {
            if m.keyed.is_none() {
                return self.links_replace(&m.place, links, src_places);
            }
            link_places(&m.place, links).iter().any(|place| {
                let element = place.with_suffix(&[PlaceStep::Element]);
                src_places.iter().any(|sp| {
                    sp.steps.len() > element.steps.len() && element.replaces(sp, &self.database)
                })
            })
        };
        inside
            .into_iter()
            .filter(|&k| marks.get(k).is_some_and(reaches))
            .collect()
    }

    /// `@FR-I-Replace` with `@FR-I-Position` for a walk over a keyed collection (`sorted`,
    /// `index`, `ordered`): the walk resumes by key (`@FR-I-Resume`, `OpStepKey`) and reads its
    /// collection again at every step, so it follows the inserts and removals made before a
    /// marked replace.  At the first one the collection is copied into a store of the walk's
    /// own (`OpReplaceKeyed`), and every later step reads the copy, from the key it gave last.
    fn isolate_keyed_at_the_replace(
        &mut self,
        code: &mut Value,
        rw: &WalkRewrite,
        src_places: &[ReplacePlace],
        marks: &[MarkedWrite],
        links: &LinkPlaces,
        mint_seq: &mut u16,
    ) -> Result<(), &'static str> {
        let WalkRewrite::DirectIter {
            anchor_var,
            sub_expr,
            coll_tp,
            for_var,
            step_var,
        } = rw
        else {
            return Err("not a keyed walk");
        };
        let base_tp = coll_tp.peel_link().without_deps();
        let Some(kt) = self.keyed_known_type(&base_tp) else {
            return Err("no keyed type");
        };
        let Some(loop_ir) = find_walk_loop(code, rw) else {
            return Err("no walk loop");
        };
        let hits = self.marks_reaching(loop_ir, src_places, marks, links);
        if hits.is_empty() {
            return Err("no mark reaches it");
        }
        if hits.iter().any(|&k| marks[k].keyed.is_some()) {
            return Err("a keyed insert into a keyed walk");
        }
        let tag = *mint_seq;
        *mint_seq = mint_seq.saturating_add(1);
        let copy_var = self
            .vars
            .add_temp_var(&format!("__walk_cp_{tag}"), &base_tp);
        let flag = self
            .vars
            .add_temp_var(&format!("__walk_rep_{tag}"), &crate::data::I32);
        if copy_var == u16::MAX || flag == u16::MAX {
            return Err("no temp slot");
        }
        self.vars.defined(copy_var);
        self.vars.defined(flag);
        let setup = [v_set(copy_var, Value::Null), v_set(flag, Value::Int(0))];
        let switch = v_block(
            vec![
                self.cl(
                    "OpReplaceKeyed",
                    &[
                        sub_expr.clone(),
                        Value::Var(copy_var),
                        Value::Int(i32::from(kt)),
                    ],
                ),
                v_set(flag, Value::Int(1)),
            ],
            Type::Void,
            "walk switch",
        );
        let not_yet = self.cl("OpEqInt", &[Value::Var(flag), Value::Int(0)]);
        let guard = v_if(not_yet.clone(), switch, Value::Null);
        // Every step reads the collection the walk is on: its source, or its copy once switched.
        let read = v_if(not_yet, sub_expr.clone(), Value::Var(copy_var));
        let op_step = self.data.def_nr("OpStep");
        let op_step_key = self.data.def_nr("OpStepKey");
        let op_last = self.data.def_nr("OpWalkLast");
        if !insert_before_anchor(code, *anchor_var, &setup) {
            return Err("no anchor statement");
        }
        retarget_keyed_steps(code, *anchor_var, &read, &[op_step, op_step_key, op_last]);
        let op_finish = self.data.def_nr("OpFinishRecord");
        for k in hits {
            put_switch_at_mark(code, k, None, &guard, op_finish);
        }
        for v in [*for_var, *step_var] {
            if v == u16::MAX || v >= self.vars.count() {
                continue;
            }
            let cur = self.vars.tp(v).clone();
            if cur.carries_deps() {
                let mut deps = cur.depend();
                push_unique(&mut deps, copy_var);
                self.vars.set_type(v, cur.with_deps(&Deps::frame(deps)));
            }
        }
        Ok(())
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
            &cur.sub_expr,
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
            let target = parser.replace_place_in(vars, rhs);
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

/// `@FR-I-Replace` — the walk's own copy (`__walk_cp_N`), which a walk's view is rebound to at
/// the replace (`walk switch`): not a place the view aliases, so an alias collector skips it,
/// and the view keeps naming the vector it was bound to before.
pub(crate) fn is_walk_copy(rhs: &Value, vars: &Function) -> bool {
    matches!(rhs.unspan(), Value::Var(c) if vars.label(*c).starts_with("__walk_cp_"))
}

pub(super) fn collect_local_view_aliases(
    code: &Value,
    vars: &Function,
    parser: &Parser,
) -> HashMap<u16, ReplacePlace> {
    let mut out: HashMap<u16, Option<ReplacePlace>> = HashMap::default();
    code.walk(&mut |n| {
        if let Value::Set(lhs, rhs) = n
            && !vars.is_argument(*lhs)
            && !matches!(rhs.unspan(), Value::Null)
            && !is_walk_copy(rhs, vars)
            && !vars.tp(*lhs).depend().is_empty()
        {
            // A walk's step answers the element its last statement reads.
            let read = match rhs.unspan() {
                Value::Block(bl) if bl.name == "iter next" => bl.operators.last().unwrap_or(rhs),
                _ => &**rhs,
            };
            let target = parser
                .replace_place_in(vars, read)
                .filter(|p| p.root != *lhs);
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

/// A keyed insert's collection, the walk's lookup in it and that lookup's key arguments.
struct KeyedLookup {
    place: Vec<ReplacePlace>,
    key_args: Vec<Value>,
    key_def: u32,
    keys: Vec<String>,
}

/// The mark a guard serves, a keyed insert's guard per finished record, or the one guard.
type SwitchGuard = (usize, Option<HashMap<u16, Value>>, Value);

/// A walk's or a cursor's source places: as written, which a link bound again replaces
/// ([`ReplacePlace::binds_link`]), with links resolved, and one that a view holds also read
/// through the place its binding aliases.
pub(super) fn resolved_src_places(
    places: &[ReplacePlace],
    links: &LinkPlaces,
    view_aliases: &HashMap<u16, ReplacePlace>,
) -> Vec<ReplacePlace> {
    let mut out: Vec<ReplacePlace> = Vec::new();
    for sp in places {
        push_unique(&mut out, sp.clone());
        push_links(&mut out, sp, links);
        // A view of a view (the item of an outer walk, whose step reads the held source) names
        // the place at the end of the chain as well.
        let mut read = sp.clone();
        for _ in 0..8 {
            let Some(alias_base) = view_aliases.get(&read.root) else {
                break;
            };
            read = alias_base.with_suffix(&read.steps);
            push_links(&mut out, &read, links);
        }
    }
    out
}

/// Is `v` a local bound to a place without a copy: a `&` local, a local bound with `&` at a
/// record or a collection, the carrier of a place handed to a `&` parameter, or the carrier of
/// a written place with an unwrap in it (`b.ds[0]!.xs = …`) — `@FR-B-Ref-Alias`,
/// `@FR-B-Ref-Lvalue`.  Any other bind is a copy (`@FR-B-Copy`), made by the scope pass at the
/// replace (`@FR-B-Disturb`), so it names nothing, whatever its type's dependencies say.
fn is_place_link(vars: &Function, v: u16) -> bool {
    matches!(vars.tp(v).base(), Type::RefVar(_))
        || vars.is_amp_link(v)
        || vars.is_amp_container_link(v)
        || vars.is_place_argument_link(v)
        || vars.label(v).starts_with("__place_")
}

/// The places each link of the body may name ([`is_place_link`]): every one it is bound to
/// anywhere, so a write through a link bound in two arms reaches both places.
pub(super) fn collect_link_places(code: &Value, vars: &Function, parser: &Parser) -> LinkPlaces {
    let mut out = LinkPlaces::default();
    code.walk(&mut |n| {
        if let Value::Set(lhs, rhs) = n
            && !vars.is_argument(*lhs)
            && is_place_link(vars, *lhs)
            && !matches!(rhs.unspan(), Value::Null)
            && !is_walk_copy(rhs, vars)
            && let Some(target) = parser.replace_place_in(vars, rhs)
        {
            push_unique(out.entry(*lhs).or_default(), target);
        }
    });
    out
}

/// Every place `place` may name once its links are followed: `a = &hs[i]` makes `a.r.items`
/// the place `hs[_].r.items`.  A link bound from itself (`l = &l.next`) is followed a bounded
/// number of times, and the written place of a bind stays the name
/// ([`ReplacePlace::binds_link`]).
pub(super) fn link_places(place: &ReplacePlace, links: &LinkPlaces) -> Vec<ReplacePlace> {
    if place.binds_link {
        return vec![place.clone()];
    }
    let mut done: Vec<ReplacePlace> = Vec::new();
    let mut todo = vec![(place.clone(), 0usize)];
    while let Some((cur, depth)) = todo.pop() {
        match links.get(&cur.root) {
            Some(targets) if depth < 8 && done.len() + todo.len() < 32 => {
                for t in targets {
                    todo.push((t.with_suffix(&cur.steps), depth + 1));
                }
            }
            _ => push_unique(&mut done, cur),
        }
    }
    done
}

fn push_links(out: &mut Vec<ReplacePlace>, place: &ReplacePlace, links: &LinkPlaces) {
    for p in link_places(place, links) {
        push_unique(out, p);
    }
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
    // `@FR-B-Ref-Repoint` — a `&` parameter bound again writes nothing its caller holds.
    if !vars.is_argument(place.root) || place.binds_link {
        return false;
    }
    let (slot, rest_steps) = if vars.label(place.root) == "__closure" {
        let Some(PlaceStep::Field { offset, .. }) = place.steps.first() else {
            return false;
        };
        (CAPTURE_SLOT_BIT | *offset, place.steps[1..].to_vec())
    } else {
        let Some(pos) = vars.arguments().iter().position(|&a| a == place.root) else {
            return false;
        };
        // `@FR-F-ParamNoAssign` — a non-`&` parameter is never the target of `=`; only a `&`
        // parameter (`x = …`) or a field/subplace write inside a heap parameter (`b.nums = …`)
        // reaches the caller's value.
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

/// `@FR-I-Replace` — the places a call can replace through a closure it is HANDED: an argument
/// that is a lambda's value (`FnRef` with its closure record) or a local holding one may be
/// called by the callee, so what its body replaces among its captures is replaced at the call.
/// A callback that `map` or `filter` over a cursor runs is the case: no `CallRef` of it stands
/// in the function that owns the cursor.
fn handed_closure_replaces(
    args: &[Value],
    replaced: &ReplacedMap,
    fnref_targets: &HashMap<u16, Vec<(u32, u16)>>,
    clos_builds: &HashMap<u16, HashMap<u16, ReplacePlace>>,
) -> Vec<ReplacePlace> {
    let mut handed: Vec<(u32, u16)> = Vec::new();
    for arg in args {
        if let Value::Var(v) = arg.unspan() {
            if let Some(targets) = fnref_targets.get(v) {
                for t in targets {
                    push_unique(&mut handed, *t);
                }
            }
            continue;
        }
        arg.walk(&mut |n| {
            if let Value::FnRef(d_nr, clos_var, _) = n
                && let Ok(d) = u32::try_from(*d_nr)
            {
                push_unique(&mut handed, (d, *clos_var));
            }
        });
    }
    let mut out = Vec::new();
    for (target_d, clos_var) in handed {
        if clos_var == u16::MAX {
            continue;
        }
        let (Some(entries), Some(cap_places)) =
            (replaced.get(&target_d), clos_builds.get(&clos_var))
        else {
            continue;
        };
        for (slot, steps) in entries {
            if slot & CAPTURE_SLOT_BIT != 0
                && let Some(cap_base) = cap_places.get(&(slot & !CAPTURE_SLOT_BIT))
            {
                push_unique(&mut out, cap_base.with_suffix(steps));
            }
        }
    }
    out
}

pub(crate) fn collect_closure_builds(
    code: &Value,
    vars: &Function,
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
            && let Some(pl) = parser.replace_place_in(vars, &args[2])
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
    links: &LinkPlaces,
) -> HashMap<u16, Vec<ReplacePlace>> {
    let mut seen_counts: HashMap<u32, usize> = HashMap::default();
    let mut call_places: HashMap<(u32, usize), Vec<ReplacePlace>> = HashMap::default();
    for c in cursors {
        let resolved = c
            .src_places
            .iter()
            .flat_map(|p| link_places(p, links))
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
    links: &LinkPlaces,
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
                        push_links(&mut out, p, links);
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

/// `LOFT_WALK_LOUD=1` — a walk whose source a replace reaches and that copies it at its start
/// rather than at the replace, and why (`@FR-I-Replace`).
/// `LOFT_WALK_LOUD=1` — a walk whose replaced collection is copied at its start, which loses
/// the moves made before the replace, and why the copy could not wait for the replace.  Only
/// on standard error: a census file holds the table's walks alone.
fn report_copied_at_start(def_name: &str, why: &str) {
    if crate::env_once!(std::env::var("LOFT_WALK_LOUD").is_ok_and(|v| v == "1")) {
        eprintln!("loft: walk copied at its start: {why}\t{def_name}");
    }
}

/// Number the `walk replace` blocks in source order, `var_size = n + 1` for the n-th (the slot
/// pass sets `var_size` later and [`clear_walk_marks`] resets it before that).
fn number_walk_marks(node: &mut Value, n: &mut usize) {
    if let Value::Block(b) = node.unspan_mut()
        && b.name == "walk replace"
    {
        *n += 1;
        b.var_size = u16::try_from(*n).unwrap_or(0);
    }
    node.unspan_mut()
        .for_each_child_mut(&mut |c| number_walk_marks(c, n));
}

fn clear_walk_marks(node: &mut Value) {
    if let Value::Block(b) = node.unspan_mut()
        && b.name == "walk replace"
    {
        b.var_size = 0;
    }
    node.unspan_mut().for_each_child_mut(&mut clear_walk_marks);
}

fn is_mark(v: &Value, want: u16) -> bool {
    matches!(v.unspan(), Value::Block(b) if b.name == "walk replace" && b.var_size == want)
}

fn is_mark_end(v: &Value) -> bool {
    matches!(v.unspan(), Value::Block(b) if b.name == "walk replace end")
}

/// The statement list holding the `walk replace` block numbered `k`, and the range of the
/// marked statement's own parts: from the block to its `walk replace end`.
fn marked_range(stmts: &[Value], want: u16) -> Option<(usize, usize)> {
    let at = stmts.iter().position(|s| is_mark(s, want))?;
    let end = stmts[at + 1..].iter().position(is_mark_end)? + at + 1;
    Some((at, end))
}

/// Visit every node of the statement marked `k` inside the walk's loop.
fn loop_ir_marked(code: &Value, rw: &WalkRewrite, k: usize, f: &mut impl FnMut(&Value)) {
    fn find(node: &Value, want: u16) -> Option<&[Value]> {
        let stmts: Option<&[Value]> = match node.unspan() {
            Value::Block(b) | Value::Loop(b) => Some(&b.operators),
            Value::Insert(ops) => Some(ops),
            _ => None,
        };
        if let Some(stmts) = stmts
            && let Some((at, end)) = marked_range(stmts, want)
        {
            return Some(&stmts[at + 1..end]);
        }
        let mut found = None;
        node.for_each_child(&mut |c| {
            if found.is_none() {
                found = find(c, want);
            }
        });
        found
    }
    let Some(loop_ir) = find_walk_loop(code, rw) else {
        return;
    };
    if let Some(parts) = find(loop_ir, u16::try_from(k + 1).unwrap_or(0)) {
        for p in parts {
            p.any_node(&mut |c| {
                f(c);
                false
            });
        }
    }
}

/// `setup` right before the statement that sets `anchor`, which stays as written.
fn insert_before_anchor(node: &mut Value, anchor: u16, setup: &[Value]) -> bool {
    let stmts = match node.unspan_mut() {
        Value::Block(b) | Value::Loop(b) => &mut b.operators,
        Value::Insert(ops) => ops,
        other => {
            let mut done = false;
            other.for_each_child_mut(&mut |c| {
                if !done {
                    done = insert_before_anchor(c, anchor, setup);
                }
            });
            return done;
        }
    };
    if let Some(pos) = stmts.iter().position(|s| stmt_sets_var(s, anchor)) {
        stmts.splice(pos..pos, setup.iter().cloned());
        return true;
    }
    stmts
        .iter_mut()
        .any(|s| insert_before_anchor(s, anchor, setup))
}

/// Each step of the keyed walk whose state is `state_var` (`OpStep`, `OpStepKey`, and
/// `OpWalkLast`, which reads the step ahead) reads its collection as `read`.
fn retarget_keyed_steps(node: &mut Value, state_var: u16, read: &Value, steps: &[u32]) {
    if let Value::Call(d, args) = node.unspan_mut()
        && steps.contains(d)
        && args.len() >= 2
        && matches!(args[0].unspan(), Value::Var(v) if *v == state_var)
    {
        args[1] = read.clone();
        return;
    }
    node.unspan_mut()
        .for_each_child_mut(&mut |c| retarget_keyed_steps(c, state_var, read, steps));
}

/// The switch at the statement marked `k`: `guard` in its `walk replace` block, right before
/// the statement, or for a keyed insert the guard for each finished record right before its
/// `OpFinishRecord`.
fn put_switch_at_mark(
    node: &mut Value,
    k: usize,
    per_elm: Option<&HashMap<u16, Value>>,
    guard: &Value,
    op_finish: u32,
) -> bool {
    let want = u16::try_from(k + 1).unwrap_or(0);
    let stmts = match node.unspan_mut() {
        Value::Block(b) | Value::Loop(b) => Some(&mut b.operators),
        Value::Insert(ops) => Some(ops),
        _ => None,
    };
    if let Some(stmts) = stmts {
        if let Some((at, end)) = marked_range(stmts, want) {
            match per_elm {
                None => {
                    if let Value::Block(b) = stmts[at].unspan_mut() {
                        b.operators.push(guard.clone());
                    }
                }
                Some(map) => {
                    let mut part: Vec<Value> = stmts.drain(at + 1..end).collect();
                    for op in &mut part {
                        guard_finishes(op, map, op_finish);
                    }
                    guard_finish_list(&mut part, map, op_finish);
                    let after = at + 1;
                    stmts.splice(after..after, part);
                }
            }
            return true;
        }
        return stmts
            .iter_mut()
            .any(|s| put_switch_at_mark(s, k, per_elm, guard, op_finish));
    }
    let mut done = false;
    node.unspan_mut().for_each_child_mut(&mut |c| {
        if !done {
            done = put_switch_at_mark(c, k, per_elm, guard, op_finish);
        }
    });
    done
}

fn finish_elm(stmt: &Value, op_finish: u32) -> Option<u16> {
    if let Value::Call(d, args) = stmt.unspan()
        && *d == op_finish
        && let Some(Value::Var(e)) = args.get(1).map(Value::unspan)
    {
        return Some(*e);
    }
    None
}

fn guard_finish_list(ops: &mut Vec<Value>, map: &HashMap<u16, Value>, op_finish: u32) {
    let mut i = 0;
    while i < ops.len() {
        if let Some(e) = finish_elm(&ops[i], op_finish)
            && let Some(g) = map.get(&e)
        {
            ops.insert(i, g.clone());
            i += 1;
        }
        i += 1;
    }
}

fn guard_finishes(node: &mut Value, map: &HashMap<u16, Value>, op_finish: u32) {
    match node.unspan_mut() {
        Value::Block(b) | Value::Loop(b) => {
            for op in &mut b.operators {
                guard_finishes(op, map, op_finish);
            }
            guard_finish_list(&mut b.operators, map, op_finish);
        }
        Value::Insert(ops) => {
            for op in ops.iter_mut() {
                guard_finishes(op, map, op_finish);
            }
            guard_finish_list(ops, map, op_finish);
        }
        other => other.for_each_child_mut(&mut |c| guard_finishes(c, map, op_finish)),
    }
}

pub(super) fn find_walk_loop<'a>(code: &'a Value, rw: &WalkRewrite) -> Option<&'a Value> {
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

///
/// `@FR-I-Comp` — a cursor whose argument is not `source` walks the copy its own
/// statement took of the destination before it began to build (`v = [for y in v as … ]`:
/// the read of `v` is renamed to that copy).  Nothing else names that copy, so no write
/// replaces it under the walk, and the cursor keeps it: a copy taken here would read the
/// destination after the statement emptied it for the result.
fn hoist_nth_cursor_copy(
    node: &mut Value,
    cursor_dnr: u32,
    occurrence: usize,
    seen: &mut usize,
    source: &Value,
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
                source,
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
                source,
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
            let st =
                hoist_nth_cursor_copy(a, cursor_dnr, occurrence, seen, source, copy_var, copy_ops);
            if st != CursorHoist::Unhandled {
                return st;
            }
        }
        if *d == cursor_dnr {
            let cur = *seen;
            *seen += 1;
            if cur == occurrence && !args.is_empty() {
                if args[0].unspan() != source.unspan() {
                    return CursorHoist::Done;
                }
                args[0] = Value::Var(copy_var);
                return CursorHoist::NeedsHoist;
            }
        }
        return CursorHoist::Unhandled;
    }
    let mut state = CursorHoist::Unhandled;
    inner.for_each_child_mut(&mut |c| {
        if state == CursorHoist::Unhandled {
            state =
                hoist_nth_cursor_copy(c, cursor_dnr, occurrence, seen, source, copy_var, copy_ops);
        }
    });
    state
}
