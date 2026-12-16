// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! `@FR-I-Replace` — a call that hands a callee a collection it walks beside a place it gives
//! a new value while the walk runs, where the caller's two arguments may be one place: the
//! collection inside the replaced place (`f(h.r.items, h)` with `f` walking its first
//! parameter and writing `h.r = …`).  Inside the callee nothing ties the two parameters, so
//! its walk cannot keep the collection it started with; only the caller sees the overlap, and
//! where it may be there the call is refused.  Where it is ruled out — distinct locals,
//! fields that differ — the call runs.
//!
//! A callee's hazard is `(walked parameter, steps, replacing parameter, steps)`: the walk is
//! over the walked parameter's place, and inside the loop a write — in its body, or by a call
//! it makes ([`Parser::collect_call_replaced_places`]) — gives the replacing parameter's place
//! a new value.  A caller handing both its own parameters on inherits the hazard, so a wrapper
//! is judged at its callers, where the arguments are known; the refusal lands at the first
//! frame that hands both from one place.

use super::walk_replace::{
    ReplacedMap, collect_local_links, collect_local_view_aliases, find_walk_loop, is_walk_copy,
    resolve_place_links, resolved_src_places, walk_lined_ir,
};
use super::{DefType, Function, Level, Parser, Type, Value, diagnostic_format};
use crate::fxhash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crate::variables::walk_replace::{PlaceStep, ReplacePlace};

/// `(walked parameter, its steps, replacing parameter, its steps)`, parameters as variable
/// numbers of the callee (parameters lead the numbering, so each is its argument index).
type Hazard = (u16, Vec<PlaceStep>, u16, Vec<PlaceStep>);

/// The deepest place a hazard keeps: a recursive wrapper handing `n.kids[0]` on would
/// otherwise grow a new hazard each round.
const MAX_HAZARD_STEPS: usize = 12;

/// The argument index of `root` in `vars`, when it is a parameter the caller hands in (not
/// the closure record of a lambda).
fn param_slot(vars: &Function, root: u16) -> Option<usize> {
    if !vars.is_argument(root) || vars.label(root) == "__closure" {
        return None;
    }
    vars.arguments().iter().position(|&a| a == root)
}

/// The places each local of `vars` may name: a LINK bound from a place names that place, and
/// one bound in several statements names any of them.  A link is a `&` local, a local bound
/// with `&` at a record or a collection, or the carrier of a place handed to a `&` parameter
/// (`@FR-B-Ref-Alias`, `@FR-B-Ref-Lvalue`).  Any other bind is a copy (`@FR-B-Copy`) — the
/// scope pass makes it at the replace (`@FR-B-Disturb`) — so it names nothing, whatever its
/// type's dependencies say.
fn local_binds(code: &Value, vars: &Function, parser: &Parser) -> HashMap<u16, Vec<ReplacePlace>> {
    let mut out: HashMap<u16, Vec<ReplacePlace>> = HashMap::default();
    code.walk(&mut |n| {
        if let Value::Set(lhs, rhs) = n
            && !vars.is_argument(*lhs)
            && (matches!(vars.tp(*lhs).base(), Type::RefVar(_))
                || vars.is_amp_link(*lhs)
                || vars.is_amp_container_link(*lhs)
                || vars.is_place_argument_link(*lhs))
            && !matches!(rhs.unspan(), Value::Null)
            && !is_walk_copy(rhs, vars)
            && let Some(target) = parser.replace_place_of(rhs)
            && target.root != *lhs
        {
            let list = out.entry(*lhs).or_default();
            if !list.contains(&target) {
                list.push(target);
            }
        }
    });
    out
}

/// Every place `place` may name once the caller's locals are resolved ([`local_binds`]):
/// `a = &hs[i]` makes `a.r.items` the place `hs[_].r.items`.
fn resolve_arg_places(
    place: ReplacePlace,
    binds: &HashMap<u16, Vec<ReplacePlace>>,
) -> Vec<ReplacePlace> {
    let mut done: Vec<ReplacePlace> = Vec::new();
    let mut todo = vec![(place, 0usize)];
    while let Some((cur, depth)) = todo.pop() {
        match binds.get(&cur.root) {
            Some(targets) if depth < 8 && done.len() + todo.len() < 32 => {
                for t in targets {
                    todo.push((t.with_suffix(&cur.steps), depth + 1));
                }
            }
            _ => {
                if !done.contains(&cur) {
                    done.push(cur);
                }
            }
        }
    }
    done
}

impl Parser {
    /// `@FR-I-Replace` — refuse every call whose arguments may hand a walked collection beside
    /// a place the callee replaces around it while the walk runs.  `refused` holds the call
    /// sites the cursor check already refused, which are not reported twice.
    pub(super) fn report_walk_replace_cross_args(
        &mut self,
        replaced: &ReplacedMap,
        refused: &HashSet<(u32, u32)>,
    ) {
        let mut hazards = self.seed_walk_hazards(replaced);
        if hazards.is_empty() {
            return;
        }
        while self.inherit_walk_hazards(&mut hazards) {}
        let mut out: Vec<(crate::lexer::FileName, u32, String)> = Vec::new();
        let mut seen: HashSet<(u32, u32, u32)> = HashSet::default();
        for d_nr in 0..self.data.definitions() {
            let def = self.data.def(d_nr);
            if !matches!(def.def_type, DefType::Function) || def.variables.done {
                continue;
            }
            for (line, callee, hz) in self.overlapping_calls(d_nr, &hazards) {
                if refused.contains(&(d_nr, line)) || !seen.insert((d_nr, line, callee)) {
                    continue;
                }
                out.push((
                    def.position.file,
                    line,
                    self.walk_replace_message(callee, &hz),
                ));
            }
        }
        for (file, line, msg) in out {
            let pos = crate::lexer::Position { file, line, pos: 1 };
            diagnostic_at!(self.lexer, &pos, Level::Error, "{msg}");
        }
    }

    /// Each function's own hazards: a walk over a parameter's place, and in its loop a write
    /// through ANOTHER parameter that may share its store (`@FR-F-ParamHeap`).  A write
    /// through the walked parameter itself is the function's own replace, which its walk
    /// isolation already answers.
    fn seed_walk_hazards(&self, replaced: &ReplacedMap) -> HashMap<u32, Vec<Hazard>> {
        let mut out: HashMap<u32, Vec<Hazard>> = HashMap::default();
        for d_nr in 0..self.data.definitions() {
            let def = self.data.def(d_nr);
            if !matches!(def.def_type, DefType::Function) {
                continue;
            }
            let Some(wr) = def.variables.walk_replace.as_ref() else {
                continue;
            };
            if wr.walks.is_empty() {
                continue;
            }
            let vars = &def.variables;
            let links = collect_local_links(&def.code, vars, self);
            let view_aliases = collect_local_view_aliases(&def.code, vars, self);
            for walk in &wr.walks {
                let mut writes: Vec<ReplacePlace> = walk
                    .direct_writes
                    .iter()
                    .map(|w| resolve_place_links(w, &links))
                    .collect();
                if let Some(loop_ir) = find_walk_loop(&def.code, &walk.rewrite) {
                    writes.extend(self.collect_call_replaced_places(
                        d_nr,
                        loop_ir,
                        replaced,
                        Some(&links),
                    ));
                }
                for sp in resolved_src_places(&walk.src_places, &links, &view_aliases) {
                    if param_slot(vars, sp.root).is_none() {
                        continue;
                    }
                    let sharing = crate::data::store_sharing_params(&self.data, d_nr, sp.root);
                    for w in &writes {
                        if w.root == sp.root
                            || param_slot(vars, w.root).is_none()
                            || !sharing.contains(&w.root)
                            // `@FR-F-ParamNoAssign` — rebinding a non-`&` parameter's name
                            // writes nothing its caller holds.
                            || (w.steps.is_empty()
                                && !matches!(vars.tp(w.root).base(), Type::RefVar(_)))
                        {
                            continue;
                        }
                        let hz = (sp.root, sp.steps.clone(), w.root, w.steps.clone());
                        let list = out.entry(d_nr).or_default();
                        if !list.contains(&hz) {
                            list.push(hz);
                        }
                    }
                }
            }
        }
        out
    }

    /// One round of the least fixpoint: a function that hands two of its own parameters to a
    /// callee with a hazard, where they reach its walked and its replaced place, takes that
    /// hazard over its own parameters.  Answers whether any function gained one.
    fn inherit_walk_hazards(&self, hazards: &mut HashMap<u32, Vec<Hazard>>) -> bool {
        let mut gained: Vec<(u32, Hazard)> = Vec::new();
        for d_nr in 0..self.data.definitions() {
            let def = self.data.def(d_nr);
            if !matches!(def.def_type, DefType::Function) || matches!(def.code, Value::Null) {
                continue;
            }
            let vars = &def.variables;
            let binds = local_binds(&def.code, vars, self);
            def.code.walk(&mut |node| {
                let Value::Call(callee, args) = node else {
                    return;
                };
                let Some(list) = hazards.get(callee) else {
                    return;
                };
                for (walked, repl) in list
                    .iter()
                    .flat_map(|hz| self.hazard_places(args, hz, &binds))
                {
                    if walked.root == repl.root
                        || param_slot(vars, walked.root).is_none()
                        || param_slot(vars, repl.root).is_none()
                        || walked.steps.len() > MAX_HAZARD_STEPS
                        || repl.steps.len() > MAX_HAZARD_STEPS
                        || !crate::data::store_sharing_params(&self.data, d_nr, walked.root)
                            .contains(&repl.root)
                    {
                        continue;
                    }
                    let own = (walked.root, walked.steps, repl.root, repl.steps);
                    if !hazards.get(&d_nr).is_some_and(|l| l.contains(&own)) {
                        gained.push((d_nr, own));
                    }
                }
            });
        }
        let mut changed = false;
        for (d_nr, hz) in gained {
            let list = hazards.entry(d_nr).or_default();
            if !list.contains(&hz) {
                list.push(hz);
                changed = true;
            }
        }
        changed
    }

    /// The caller's places for a hazard's two arguments, each pair the walked place and the
    /// replaced one as the caller's locals may resolve them.  None where an argument is no
    /// place: a fresh value overlaps nothing.
    fn hazard_places(
        &self,
        args: &[Value],
        hz: &Hazard,
        binds: &HashMap<u16, Vec<ReplacePlace>>,
    ) -> Vec<(ReplacePlace, ReplacePlace)> {
        let (p, ref t, q, ref s) = *hz;
        let place = |slot: u16, steps: &[PlaceStep]| {
            args.get(usize::from(slot))
                .and_then(|a| self.replace_place_of(a))
                .map(|ap| resolve_arg_places(ap.with_suffix(steps), binds))
                .unwrap_or_default()
        };
        let walked = place(p, t);
        let repl = place(q, s);
        let mut out = Vec::new();
        for w in &walked {
            for r in &repl {
                out.push((w.clone(), r.clone()));
            }
        }
        out
    }

    /// The calls in `d_nr` whose replaced place may hold their walked place: `(line, callee,
    /// hazard)`.  It does where it is that place or a holder of it ([`ReplacePlace::replaces`]),
    /// an `Element` step matching any index, so `f(hs[i].items, hs[j])` is one of them.
    fn overlapping_calls(
        &self,
        d_nr: u32,
        hazards: &HashMap<u32, Vec<Hazard>>,
    ) -> Vec<(u32, u32, Hazard)> {
        let def = self.data.def(d_nr);
        let binds = local_binds(&def.code, &def.variables, self);
        let mut found = Vec::new();
        walk_lined_ir(&def.code, def.position.line, &mut |node, line| {
            let Value::Call(callee, args) = node else {
                return;
            };
            let Some(list) = hazards.get(callee) else {
                return;
            };
            for hz in list {
                if self
                    .hazard_places(args, hz, &binds)
                    .iter()
                    .any(|(walked, repl)| repl.replaces(walked, &self.database))
                {
                    found.push((line, *callee, hz.clone()));
                    return;
                }
            }
        });
        found
    }

    /// The refusal, naming the callee's two parameters: the cure is a copy the walk owns.
    fn walk_replace_message(&self, callee: u32, hz: &Hazard) -> String {
        let cdef = self.data.def(callee);
        let fname = cdef.original_name();
        let (p, _, q, ref s) = *hz;
        let walked = cdef.variables.written_name(p);
        let replaced = cdef.variables.written_name(q);
        let what = if s.is_empty() {
            format!("`{replaced}`")
        } else {
            format!("a part of `{replaced}`")
        };
        format!(
            "cannot pass both a collection and the place holding it to `{fname}` — `{fname}` \
             gives {what} a new value while it walks `{walked}`, and the walk would lose the \
             collection it started with; pass a copy of the collection"
        )
    }
}
