// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I68 — Native C99 generator: the link unit of a per-file build

//! @PLN249 B9 — the link unit of a per-file build.  Each file's unit is written by its own
//! build, which numbers types and function values for itself; the unit names them by constants
//! (`loft_tp_<ident>`, `loft_fnid_<name>`) that one unit, the link unit, defines.  The build that
//! writes the link unit is the program file's, with every other file placed from its header, so
//! it reaches only what the program's own file names.  It is handed what the other units name
//! (`LOFT_C_LINK_SEED`, a file holding their `extern const` lines and the prototypes of the
//! dispatchers they call through) and defines those too: each type's constant and its row of the
//! type table, each function value's number and dispatcher arm, each dispatcher.  A name no unit
//! of the link defines fails the link, loudly, never as a wrong number.

use super::{Cx, c_name};
use crate::data::{Data, DefType};
use std::collections::HashMap;

/// What the other units of the link name: the idents of the types and the C names of the
/// functions used as values.
#[derive(Default)]
pub(crate) struct Seed {
    pub(crate) types: Vec<String>,
    pub(crate) fns: Vec<String>,
    /// The codes of the dispatchers the units call (`loft_call_<code>`, `b` behind one that takes
    /// the caller's record buffer).
    pub(crate) calls: Vec<String>,
    /// The suffixes of the sidecars the units' loads and persists name (`loft_sidecar<suffix>`).
    pub(crate) sidecars: Vec<String>,
    /// A unit releases a function value's closure record (`loft_drop_closure`, `Cx::drop_code`).
    pub(crate) drops: bool,
}

/// The prototype a unit that releases a closure record declares (`c::units`).
pub const DROP_CLOSURE: &str = "void loft_drop_closure(loft_cx *cx, loft_fn f);";

/// The `extern const` lines of `text`, sorted into the types and the function values they name.
#[must_use]
pub(crate) fn seed_of(text: &str) -> Seed {
    let mut seed = Seed::default();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("extern const uint32_t loft_tp_") {
            seed.types.push(rest.trim_end_matches(';').to_string());
        } else if let Some(rest) = line.strip_prefix("extern const int64_t loft_fnid_") {
            seed.fns.push(rest.trim_end_matches(';').to_string());
        } else if let Some(rest) = line.strip_prefix("extern const loft_sidecar loft_sidecar") {
            seed.sidecars.push(rest.trim_end_matches(';').to_string());
        } else if let Some(code) = dispatcher_code(line) {
            seed.calls.push(code.to_string());
        } else if line == DROP_CLOSURE {
            seed.drops = true;
        }
    }
    seed.calls.sort();
    seed.calls.dedup();
    seed.types.sort();
    seed.types.dedup();
    seed.fns.sort();
    seed.fns.dedup();
    seed.sidecars.sort();
    seed.sidecars.dedup();
    seed
}

/// The code of the dispatcher line `line` declares (`<result> loft_call_<code>(loft_cx *cx, …);`).
#[must_use]
pub fn dispatcher_code(line: &str) -> Option<&str> {
    if !line.ends_with(");") || line.starts_with(' ') {
        return None;
    }
    let at = line.find("loft_call_")?;
    if !matches!(line[..at].chars().last(), Some(' ' | '*')) {
        return None;
    }
    let rest = &line[at + "loft_call_".len()..];
    rest.split_once("(loft_cx *cx").map(|(code, _)| code)
}

/// The seed this build was handed: the per-file build's ([`crate::per_file::seed`]), else the
/// file `LOFT_C_LINK_SEED` names, read once.
fn seed() -> Seed {
    crate::per_file::seed()
        .or_else(|| {
            crate::env_once!(@value Option<String>, {
                std::env::var("LOFT_C_LINK_SEED")
                    .ok()
                    .and_then(|p| crate::file_access::read_to_string(p.as_str()).ok())
            })
            .clone()
        })
        .map(|t| seed_of(&t))
        .unwrap_or_default()
}

/// Does a unit of the link release a closure record ([`Seed::drops`])?
pub(crate) fn seed_drops() -> bool {
    seed().drops
}

/// The C names the link unit keeps for the other units though nothing it writes names them:
/// the sidecars the seed names, which the units that load or persist such a store are spliced
/// beside only after it is written, and the closure release ([`Seed::drops`]).
#[must_use]
pub(crate) fn seeded_kept() -> Vec<String> {
    let s = seed();
    let mut names: Vec<String> = s
        .sidecars
        .iter()
        .map(|s| format!("loft_sidecar{s}"))
        .collect();
    // The closure release a unit calls: kept and given external linkage, though nothing this
    // build writes calls it.
    if s.drops {
        names.push("loft_drop_closure".to_string());
    }
    names
}

/// The functions the seed names as values, by definition number: roots of the link build, so
/// each is declared where its dispatcher arm calls it.
#[must_use]
pub(crate) fn seeded_functions(data: &Data) -> Vec<u32> {
    let s = seed();
    if s.fns.is_empty() {
        return Vec::new();
    }
    let by_name: HashMap<String, u32> = (0..data.definitions())
        .filter(|&d| matches!(data.def(d).def_type(), DefType::Function))
        .map(|d| (c_name(data, d), d))
        .collect();
    s.fns
        .iter()
        .filter_map(|n| by_name.get(n).copied())
        .collect()
}

/// A sidecar a unit's load or persist names, written as either arm writes it (`store_native`):
/// the type described and copied, and its converter.  The converter is read by a load, and by a
/// write only of a type that holds references, where the write arm makes it too; so one sidecar
/// serves both.
fn seed_sidecar(cx: &Cx, tp: u16) {
    cx.name_types();
    cx.describe_type(tp);
    let _ = cx.copy_type(tp);
    cx.name_types();
    cx.upgrade_of(tp);
    let _ = cx.sidecar_of(tp);
}

/// Define in this unit what the seed names: each type's constant and each function value's
/// number and dispatcher arm.  A name this build does not know is left out; the link then
/// fails on it, naming it.
pub(crate) fn seed_link(cx: &Cx) {
    let s = seed();
    if s.types.is_empty() && s.fns.is_empty() && s.calls.is_empty() && s.sidecars.is_empty() {
        return;
    }
    let types = u16::try_from(cx.stores.types.len()).unwrap_or(u16::MAX);
    let by_ident: HashMap<String, u16> = (0..types).map(|tp| (cx.type_ident(tp), tp)).collect();
    for ident in &s.types {
        if let Some(&tp) = by_ident.get(ident) {
            cx.type_number(tp);
            // A unit names a type by number to read its row of the type table: a copy, a free,
            // a format of a value this build may never make.
            cx.name_types();
            cx.describe_type(tp);
        }
    }
    for d in seeded_functions(cx.data) {
        cx.fn_value(d);
    }
    if !s.sidecars.is_empty() {
        let by_suffix: HashMap<String, u16> =
            (0..types).map(|tp| (cx.table_suffix(tp), tp)).collect();
        for suffix in &s.sidecars {
            if let Some(&tp) = by_suffix.get(suffix) {
                seed_sidecar(cx, tp);
            }
        }
    }
    for code in &s.calls {
        // The result is one shape, so a `b` behind it is the buffer variant's mark (`0l_b`
        // returns a boolean, `0l_zb` is `0l_z` with the caller's record buffer).
        let read = |text: &str| {
            Shapes {
                cx,
                text,
                by_ident: &by_ident,
            }
            .signature()
        };
        let found = read(code)
            .map(|s| (s, false))
            .or_else(|| code.strip_suffix('b').and_then(read).map(|s| (s, true)));
        if let Some(((params, ret), buf)) = found {
            let id = cx.fn_sig(params, ret);
            if buf {
                cx.fn_sigs_buf.borrow_mut().insert(id);
            }
        }
    }
}

/// Reads a dispatcher's code back into its shapes ([`Cx::sig_code`]): each parameter's passing
/// mode and shape, `_`, the result's shape.  A shape the code does not spell out (a returned
/// `&` pointer, `p`) reads as nothing: that dispatcher is left out, and the link names it.
struct Shapes<'a, 'b> {
    cx: &'a Cx<'b>,
    text: &'a str,
    by_ident: &'a HashMap<String, u16>,
}

impl Shapes<'_, '_> {
    fn signature(&mut self) -> Option<(Vec<(super::CType, u8)>, super::CType)> {
        let mut params = Vec::new();
        while !self.text.starts_with('_') {
            let digits = self.text.chars().take_while(char::is_ascii_digit).count();
            let mode: u8 = self.text[..digits].parse().ok()?;
            self.text = &self.text[digits..];
            params.push((self.shape()?, mode));
        }
        self.text = &self.text[1..];
        let ret = self.shape()?;
        self.text.is_empty().then_some((params, ret))
    }

    fn counted(&mut self) -> Option<&str> {
        let digits = self.text.chars().take_while(char::is_ascii_digit).count();
        let len: usize = self.text[..digits].parse().ok()?;
        let body = self.text.get(digits..digits + len)?;
        self.text = &self.text[digits + len..];
        Some(body)
    }

    fn shape(&mut self) -> Option<super::CType> {
        use super::CType;
        let c = self.text.chars().next()?;
        self.text = &self.text[1..];
        Some(match c {
            'l' => CType::Int,
            'i' => CType::Int32,
            'b' => CType::Bool,
            't' => CType::Text,
            'r' => CType::Ref,
            'e' => CType::Enum,
            'd' => CType::Float,
            'f' => CType::Single,
            'c' => CType::Char,
            'n' => CType::Fn,
            'v' => CType::TrVec,
            'z' => CType::Void,
            'T' => {
                let inner = self.counted()?.to_string();
                let mut sub = Shapes {
                    cx: self.cx,
                    text: &inner,
                    by_ident: self.by_ident,
                };
                let mut members = Vec::new();
                while !sub.text.is_empty() {
                    members.push(sub.shape()?);
                }
                CType::Tuple(self.cx.tuple_id(members))
            }
            'R' => {
                let ident = self.counted()?.to_string();
                CType::Tr(*self.by_ident.get(&ident)?)
            }
            _ => return None,
        })
    }
}
