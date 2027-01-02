// Copyright (c) 2027 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

// @I82 — the functions of a library that is not our registry's, judged by what they do.

//! `@FR-Cap-Trusted`, `@FR-Cap-Call` — a mark (`pub fn log(t: text) io#append`) says what a function
//! does, and a profile that grants it admits the call.  A library the registry published is taken at
//! its marks, as one the profile names in `allow_libs` is as a whole.  Of any other library a marked
//! function is admitted when what it does, itself and through what it calls, lies within the rights
//! of the profile as well.
//!
//! A library function without a mark is judged the same way, wherever its library came from: one that
//! only computes is called from a sandbox as it is.  Nobody vouches for it, so it ends and never stops
//! the program, as sandboxed code itself.

use crate::data::Data;
use crate::data::{DefType, STD_SOURCE};
use crate::lexer::Position;
use crate::sandbox::{self, SandboxConfig, SandboxProfile};
use std::collections::{HashMap, HashSet};

/// What the parser noted of the bodies it read, by function.
pub struct Noted<'a> {
    pub fn_refs: &'a HashMap<u32, HashSet<u32>>,
    /// A write into what the function was handed, where no right of a field covers it.
    pub raw_writes: &'a HashMap<u32, Position>,
    /// The same, leaving out a `+=` that adds to a collection.
    pub raw_changes: &'a HashMap<u32, Position>,
    pub list_writes: &'a HashMap<u32, (String, Position)>,
    pub field_reads: &'a HashMap<u32, Vec<(String, Position)>>,
    pub field_updates: &'a HashMap<u32, Vec<(u32, String, Position)>>,
    pub field_appends: &'a HashMap<u32, Vec<(u32, String, Position)>>,
    pub unbounded_loops: &'a HashMap<u32, Position>,
}

/// How a function of a library is taken.
pub enum Taken {
    /// At the word of the host: it is the program's own.
    Own,
    /// At its mark, where it has one: it is of a release our registry published.
    AtItsMark,
    /// By what it does; why, where the reader can do something about it.
    Judged(String),
}

/// What the parser answers of a definition.
pub trait Asked {
    fn taken(&self, d: u32) -> Taken;
    /// The template `d` is an instance of.
    fn template(&self, d: u32) -> Option<u32>;
    fn links(&self, struct_nr: u32, field: &str) -> &[String];
}

/// Is `symbol`, which carries no mark, judged by what it does, so that the missing mark is no refusal?
pub fn judged_unmarked(data: &Data, asked: &dyn Asked, symbol: u32) -> bool {
    data.def(symbol).def_type == DefType::Function && !matches!(asked.taken(symbol), Taken::Own)
}

/// Every refusal of a library function that is not taken at its mark, as the sentence the author reads, by the place of
/// the call in the sandboxed function.
#[must_use]
pub fn beyond_their_rights(
    data: &Data,
    config: &SandboxConfig,
    sandboxed: &HashMap<u32, String>,
    noted: &Noted,
    asked: &dyn Asked,
) -> Vec<(Position, String)> {
    let mut out = Vec::new();
    let mut entries: Vec<u32> = sandboxed.keys().copied().collect();
    entries.sort_unstable();
    for from in entries {
        let Some(profile) = config.profiles.get(&sandboxed[&from]) else {
            continue;
        };
        for symbol in sandbox::reached_by(data, noted.fn_refs, from) {
            let cap = data.def(symbol).cap();
            if sandboxed.contains_key(&symbol)
                || of_the_stdlib(data, symbol)
                || !(cap.is_empty() || profile.allows(cap))
                || (foreign(data, symbol) && !profile.native_ffi)
                || allowed_whole(data, profile, symbol)
            {
                continue;
            }
            let why = match asked.taken(symbol) {
                Taken::Own => continue,
                Taken::AtItsMark if !cap.is_empty() => continue,
                Taken::Judged(why) if !cap.is_empty() => format!("  {why}"),
                _ => String::new(),
            };
            let Some(beyond) = first_beyond(data, profile, sandboxed, noted, asked, symbol) else {
                continue;
            };
            let at = sandbox::reference_position(data, from, symbol)
                .unwrap_or_else(|| *data.def(from).position());
            let library = sandbox::def_library(data, symbol).unwrap_or_default();
            let said = if cap.is_empty() {
                "which carries no mark and does what the profile does not allow".to_string()
            } else {
                format!("whose mark `{cap}` does not cover all it does")
            };
            out.push((
                at,
                format!(
                    "{at}: sandboxed `{}` calls `{}` of the library `{library}`, {said}: {}.\n  \
                     fix: {}, or name `{library}` in `allow_libs` if you trust the whole \
                     library.{why}",
                    sandbox::display_name(data, from),
                    sandbox::display_name(data, symbol),
                    beyond.does,
                    beyond.cure,
                ),
            ));
        }
    }
    out
}

fn of_the_stdlib(data: &Data, d: u32) -> bool {
    data.def(d).source == STD_SOURCE || sandbox::stdlib_instance(data, d)
}

fn allowed_whole(data: &Data, profile: &SandboxProfile, d: u32) -> bool {
    sandbox::def_library(data, d).is_some_and(|l| profile.allows_lib(&l))
}

/// What a function does beyond the rights it has, and what the host changes to allow it.
struct Beyond {
    does: String,
    cure: String,
}

/// The first thing the function `entry` does, itself or through what it calls, that lies
/// outside `profile`.
fn first_beyond(
    data: &Data,
    profile: &SandboxProfile,
    sandboxed: &HashMap<u32, String>,
    noted: &Noted,
    asked: &dyn Asked,
    entry: u32,
) -> Option<Beyond> {
    let right_of = |d: u32| {
        data.def(d)
            .cap()
            .rsplit('#')
            .next()
            .unwrap_or("")
            .to_string()
    };
    // A function without a mark acts under the mark of the one that called it, or under none.
    let mut work = vec![(entry, right_of(entry))];
    let mut seen = HashSet::new();
    let mut unmarked = HashMap::new();
    while let Some((f, right)) = work.pop() {
        if !seen.insert((f, right.clone())) {
            continue;
        }
        if right.is_empty() {
            unmarked.insert(f, String::new());
        }
        if let Some(b) =
            native(data, profile, f).or_else(|| own_acts(data, profile, noted, asked, f, &right))
        {
            return Some(b);
        }
        for r in sandbox::reached_by(data, noted.fn_refs, f) {
            if sandboxed.contains_key(&r) || allowed_whole(data, profile, r) {
                continue;
            }
            let cap = data.def(r).cap();
            if !cap.is_empty() && !profile.allows(cap) {
                return Some(Beyond {
                    does: format!(
                        "{}`{}` reaches `{}`, which needs capability `{cap}` — not granted",
                        place(sandbox::reference_position(data, f, r).as_ref()),
                        sandbox::display_name(data, f),
                        sandbox::display_name(data, r),
                    ),
                    cure: format!("add `{cap}` to `allow`"),
                });
            }
            if of_the_stdlib(data, r) || data.def(r).def_type != DefType::Function {
                continue;
            }
            if cap.is_empty() {
                work.push((r, right.clone()));
            } else if matches!(asked.taken(r), Taken::Judged(_)) {
                work.push((r, right_of(r)));
            }
        }
    }
    let endless = sandbox::admit_totality(data, &unmarked, noted.unbounded_loops, noted.fn_refs);
    endless.first().map(|v| {
        let said = sandbox::describe_totality_violation(data, v);
        let (does, cure) = said.split_once("\n  fix: ").unwrap_or((&said, ""));
        Beyond {
            does: does
                .replacen("sandboxed `", "`", 1)
                .trim_end_matches('.')
                .to_string(),
            cure: cure.trim_end_matches('.').to_string(),
        }
    })
}

fn place(at: Option<&Position>) -> String {
    at.map_or_else(String::new, |p| format!("{p}: "))
}

fn foreign(data: &Data, f: u32) -> bool {
    let def = data.def(f);
    !def.c_sig.is_empty() || data.native_symbol_crates.contains_key(def.native())
}

/// Machine code has no body to judge.
fn native(data: &Data, profile: &SandboxProfile, f: u32) -> Option<Beyond> {
    (foreign(data, f) && !profile.native_ffi).then(|| Beyond {
        does: format!(
            "`{}` is native code, which nothing here can judge",
            sandbox::display_name(data, f)
        ),
        cure: "set `native_ffi = true` for this profile".to_string(),
    })
}

/// What `f` does itself, by the right its mark has: `update` covers a write into what it was
/// handed, `append` a `+=` that adds to a collection there, `read` neither (`@FR-Cap-Write`).  A
/// field with marks of its own asks for those.
fn own_acts(
    data: &Data,
    profile: &SandboxProfile,
    noted: &Noted,
    asked: &dyn Asked,
    f: u32,
    right: &str,
) -> Option<Beyond> {
    let name = sandbox::display_name(data, f);
    // What a template does is noted once, at the template.
    for at in [Some(f), asked.template(f)].into_iter().flatten() {
        let (write, missing) = match right {
            "update" => (None, ""),
            "append" => (
                noted
                    .raw_changes
                    .get(&at)
                    .or_else(|| noted.list_writes.get(&at).map(|(_, p)| p)),
                "update",
            ),
            _ => (
                noted
                    .raw_writes
                    .get(&at)
                    .or_else(|| noted.list_writes.get(&at).map(|(_, p)| p)),
                "update",
            ),
        };
        if let Some(p) = write {
            let but = if right.is_empty() {
                "and it has none".to_string()
            } else {
                format!("and `{right}` does not")
            };
            return Some(Beyond {
                does: format!(
                    "{p}: `{name}` writes into what it was handed, which a mark with the right \
                     `{missing}` covers {but}"
                ),
                cure: format!("mark the function with the right `{missing}` and grant that"),
            });
        }
        let refused = |token: &String| !profile.allows(token);
        for (writes, suffix, verb) in [
            (noted.field_updates, "#update", "writes"),
            (noted.field_appends, "#append", "appends to"),
        ] {
            for (sd, field, p) in writes.get(&at).into_iter().flatten() {
                let token = asked
                    .links(*sd, field)
                    .iter()
                    .find(|t| t.ends_with(suffix) && refused(t));
                if let Some(token) = token {
                    return Some(Beyond {
                        does: format!(
                            "{p}: `{name}` {verb} host field `{field}`, which needs capability \
                             `{token}` — not granted"
                        ),
                        cure: format!("add `{token}` to `allow`"),
                    });
                }
            }
        }
        for (token, p) in noted.field_reads.get(&at).into_iter().flatten() {
            if refused(token) {
                return Some(if token.contains('#') {
                    Beyond {
                        does: format!(
                            "{p}: `{name}` reads a host field that needs capability `{token}` — not \
                             granted"
                        ),
                        cure: format!("add `{token}` to `allow`"),
                    }
                } else {
                    Beyond {
                        does: format!(
                            "{p}: `{name}` reads `{token}`, a host field that holds a function \
                             and carries no mark — not permitted, since nothing judges what that \
                             function does"
                        ),
                        cure: "mark the field where it is declared (`f: fn(…) group#read`) and add that \
                               `group#read` to `allow`"
                            .to_string(),
                    }
                });
            }
        }
    }
    None
}
