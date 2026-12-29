// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-L-CapOwn` — a closure record a struct's fn field holds, in the heap graphs.  The record
//! is built inside the struct's own store (`OpChildRec(OpGetField(h, pos, tp))`), so the struct
//! names it after the frame's `___clos_N` lets go: what it captured is reached from `h`, leaves
//! with `h`, and ends with the cascade of `h`.  The graphs keep it as a slot of the struct's
//! node, by the field's position.  A field no build here wrote stays unknown.
//! `LOFT_RECORDS_NO_HOSTED_RECORD=1` keeps none (the bisect switch).

use super::Run;
use super::shapes::{Graph, Tgt};
use crate::data::Value;

fn on() -> bool {
    crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_HOSTED_RECORD").is_none())
}

/// The slot of a struct's node that names the closure record of the field at `pos`: apart from
/// every reference slot (an offset of zero or more) and from `HELD_SLOT`.
fn hosted_slot(pos: i32) -> i32 {
    -2 - pos
}

pub(super) fn is_hosted_slot(off: i32) -> bool {
    off <= -2 && off != super::HELD_SLOT
}

impl Run<'_> {
    /// `op(OpGetField(h, pos, tp), …)`: the struct `h`, the field's slot and the record's type.
    pub(super) fn hosted_place(&self, v: &Value, op: &str) -> Option<(u16, i32, i32)> {
        let Value::Call(d, args) = v.unspan() else {
            return None;
        };
        if !on() || self.data.def(*d).name() != op {
            return None;
        }
        let Some(Value::Call(gf, ga)) = args.first().map(Value::unspan) else {
            return None;
        };
        match (
            *gf == self.ops.get_field,
            ga.first().map(Value::unspan),
            Self::const_offset(ga.get(1)),
            Self::const_offset(ga.get(2)),
        ) {
            (true, Some(Value::Var(h)), Some(pos), Some(tp)) if pos >= 0 => {
                Some((*h, hosted_slot(pos), tp))
            }
            _ => None,
        }
    }

    /// The struct whose fn field holds the closure record named `record`: the graphs follow that
    /// record as a slot of the struct, so what they saw of its release stands under the struct's
    /// name.  `LOFT_RECORDS_NO_HOST_VETO=1` asks them under the record's own name alone.
    pub(super) fn host_of_record(&self, record: &str) -> Option<String> {
        if crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_HOST_VETO").is_some()) {
            return None;
        }
        self.hosted_in
            .iter()
            .find(|(w, _)| self.var_name(**w) == record)
            .map(|(_, (host, _))| self.var_name(*host))
    }

    /// The closure record a field's place reads (`OpRefFromChildRec(OpGetField(h, pos, tp))`),
    /// unknown where no build here wrote the field.
    pub(super) fn hosted_record(&self, g: &Graph, v: &Value) -> Tgt {
        self.hosted_place(v, "OpRefFromChildRec")
            .and_then(|(h, slot, _)| g.written_slot(g.get_pub(h), slot))
            .unwrap_or(Tgt::Unknown)
    }

    /// What `x = val` names, `t` as read so far: a record a field's build makes
    /// (`OpChildRec(OpGetField(h, pos, tp), tp)`) is a record of its own, which `h` holds from
    /// here.
    pub(super) fn host_record(&self, g: &mut Graph, val: &Value, t: Tgt) -> Tgt {
        match self.hosted_place(val, "OpChildRec") {
            Some((h, slot, tp)) if matches!(g.get_pub(h), Tgt::Node(_)) => {
                g.host(g.get_pub(h), slot, tp)
            }
            _ => t,
        }
    }

    /// The offsets the cascade of closure record type `tp` frees.
    pub(super) fn record_type_frees(&self, tp: i32) -> Vec<i32> {
        (0..self.data.definitions())
            .find(|d| {
                i32::from(self.data.def(*d).known_type()) == tp
                    && self.data.def(*d).label().starts_with("__closure_")
            })
            .map(|d| self.type_cascade_frees(d).into_iter().collect())
            .unwrap_or_default()
    }
}
