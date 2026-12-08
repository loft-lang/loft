// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I61 — Per-function walk/replace metadata (`@FR-I-Replace`, `@FR-I-Position`)

use super::Function;
use crate::data::{Type, Value};
use crate::database::Stores;

pub(crate) const CAPTURE_SLOT_BIT: u16 = 0x4000;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum PlaceStep {
    /// Field at `offset` inside struct database type `struct_tp` (`u16::MAX` when unknown).
    Field { struct_tp: u16, offset: u16 },
    /// Element or key lookup inside a collection (`v[i]`, `h[k]`).
    Element,
    /// Tuple member (`t.0`).
    TupleMember(u16),
    /// Somewhere further down, past the depth a summary keeps (`record_param_or_capture_effect`).
    /// It ends a place and matches no step, so the place names no vector a walk reads; what
    /// is left is its ROOT, which the shared-parameter test reads (`@FR-F-ParamHeap`).
    Deeper,
}

/// A syntactic place rooted at a frame variable (`v`, `b.nums`, `o.s.rs`, `v[0].nums`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ReplacePlace {
    pub root: u16,
    pub steps: Vec<PlaceStep>,
}

impl ReplacePlace {
    /// Does writing `=` to `self` replace `read` (either `read` itself or an enclosing holder,
    /// including a `Col-Group` sibling keyed field)?
    #[must_use]
    pub fn replaces(&self, read: &Self, database: &Stores) -> bool {
        if self.root != read.root || self.steps.len() > read.steps.len() {
            return false;
        }
        self.steps
            .iter()
            .zip(&read.steps)
            .all(|(w, r)| step_matches(w, r, database))
    }

    #[must_use]
    pub fn with_suffix(&self, suffix: &[PlaceStep]) -> Self {
        let mut steps = Vec::with_capacity(self.steps.len() + suffix.len());
        steps.extend_from_slice(&self.steps);
        steps.extend_from_slice(suffix);
        Self {
            root: self.root,
            steps,
        }
    }
}

fn step_matches(w: &PlaceStep, r: &PlaceStep, database: &Stores) -> bool {
    match (w, r) {
        (
            PlaceStep::Field {
                struct_tp: wt,
                offset: wo,
            },
            PlaceStep::Field {
                struct_tp: rt,
                offset: ro,
            },
        ) => {
            if wo == ro {
                return true;
            }
            // `@FR-Col-Group` — replacing any member of a linked keyed group replaces the shared
            // record set every member views.
            let st = if *wt == u16::MAX { *rt } else { *wt };
            st != u16::MAX
                && database
                    .keyed_group_members(st, *wo)
                    .iter()
                    .any(|(pos, _, _)| pos == ro)
        }
        (PlaceStep::Element, PlaceStep::Element) => true,
        (PlaceStep::TupleMember(a), PlaceStep::TupleMember(b)) => a == b,
        _ => false,
    }
}

#[derive(Clone, Debug)]
pub(crate) enum WalkRewrite {
    /// Source was already bound into `held_var` (`Set(held_var, src)`).
    Held { held_var: u16, coll_tp: Type },
    /// Snapshot keyed walk (`Set(scratch_var, Call(n_*_sorted | n_spatial_range | n_trie_prefix, [src, …]))`).
    Snapshot {
        scratch_var: u16,
        coll_tp: Type,
        for_var: u16,
        step_var: u16,
    },
    /// Ordered keyed walk or vector/slice walk reading `sub_expr` without a `held_var`.
    DirectIter {
        anchor_var: u16,
        sub_expr: Value,
        coll_tp: Type,
        for_var: u16,
        step_var: u16,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct WalkSite {
    pub src_places: Vec<ReplacePlace>,
    pub direct_writes: Vec<ReplacePlace>,
    /// The keyed collections the body inserts into whose element holds the walked vector: a
    /// same-key insert replaces that element (`@FR-I-Write`).
    pub inserts: Vec<ReplacePlace>,
    pub rewrite: WalkRewrite,
}

/// A walk whose body or filter is being parsed: its source places, and the writes so far that
/// may replace one of them.
#[derive(Clone, Debug, Default)]
pub(crate) struct ActiveWalk {
    pub src: Vec<ReplacePlace>,
    pub writes: Vec<ReplacePlace>,
    pub inserts: Vec<ReplacePlace>,
}

/// A statement that may replace the source of a walk it sits in, in source order: the parser
/// wraps it in a `walk replace` block (`Parser::walk_write_mark`), and the isolation pairs the
/// n-th such block with the n-th entry here (`@FR-I-Replace`).
#[derive(Clone, Debug)]
pub(crate) struct MarkedWrite {
    /// The place written: replaced by `=`, or the keyed collection a `+=` inserts into.
    pub place: ReplacePlace,
    /// For a keyed insert: the struct that holds the key fields, and their names.
    pub keyed: Option<(u32, Vec<String>)>,
}

#[derive(Clone, Debug)]
pub(crate) struct CursorSite {
    pub seq: u32,
    pub loop_nr: u16,
    pub line: u32,
    pub cursor_dnr: u32,
    pub occurrence: usize,
    pub sub_expr: Value,
    pub coll_tp: Type,
    pub src_places: Vec<ReplacePlace>,
}

#[derive(Clone, Debug)]
pub(crate) struct WriteEvent {
    pub seq: u32,
    pub loop_nr: u16,
    pub place: ReplacePlace,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct WalkReplaceFn {
    pub next_seq: u32,
    pub active_walks: Vec<ActiveWalk>,
    pub writes: Vec<WriteEvent>,
    pub marks: Vec<MarkedWrite>,
    pub walks: Vec<WalkSite>,
    pub cursors: Vec<CursorSite>,
}

impl WalkReplaceFn {
    pub fn substitute_types(&mut self, tv_nr: u32, concrete: &Type) {
        for w in &mut self.walks {
            match &mut w.rewrite {
                WalkRewrite::Held { coll_tp, .. }
                | WalkRewrite::Snapshot { coll_tp, .. }
                | WalkRewrite::DirectIter { coll_tp, .. } => {
                    *coll_tp = Function::subst_type(coll_tp.clone(), tv_nr, concrete);
                }
            }
        }
        for c in &mut self.cursors {
            c.coll_tp = Function::subst_type(c.coll_tp.clone(), tv_nr, concrete);
        }
    }
}
