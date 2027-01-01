// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// @F48 — the `loft` CLI: engine behind the `loft api-surface` subcommand.

//! Strict, tier-aware API diff: two canonical surfaces
//! ([`crate::api_surface::Member`]) → a [`Verdict`]. **What a caller can observe is the
//! rule:** every existing public symbol present, plus additions → `Superset` (a drop-in);
//! anything an existing call site can see change → `Break`, naming it.
//!
//! The test is *observable by a caller*, not *byte-identical*, and the difference is not a
//! grace note — a rendering that changes while every call keeps compiling and keeps meaning
//! what it meant is not a break, and reporting one is its own defect: the only remedy the
//! report offers is to raise `api_compatible_with`, so a false positive here makes a library
//! publish a withdrawal it never made. Two changes are additive for that reason, each
//! measured against a real release that would otherwise have been failed:
//! * an aggregate gaining a **method** — nothing constructed or called stops working
//!   (`server` 0.3.1 → 0.5.0), see [`aggregate_break`];
//! * a function gaining a **trailing optional parameter** — every existing call still
//!   compiles and still binds the same way (`graphics` 0.8.1 → 0.9.0, loft#1191), see
//!   [`signature_break`]. [COMPATIBILITY.md § Per-surface](../doc/claude/COMPATIBILITY.md)
//!   states this one directly: under **Stdlib API**, "a new optional parameter" is additive.
//!
//! Everything else stays strict, and both of those carve narrowly: an added FIELD breaks
//! (a whole-record read — JSON, printing, a reflection walk — now carries it), and a parameter
//! that is required, or optional but inserted before an existing one, breaks (it re-binds
//! every positional call).
//!
//! Tier-aware, via **sealed inlining.** A consumer can neither name nor construct a *sealed*
//! type (only read a value's fields through a public signature that returns it), so a sealed
//! type's identity is its SHAPE, not its name. Before comparing, each sealed type's signature
//! is inlined (recursively) into the public signatures that mention it. Then only PUBLIC
//! members are compared, by name:
//! - a **sealed rename** (same shape) leaves every inlined public signature unchanged → no
//!   break — the sealed granularity stays usable without over-flagging;
//! - a **sealed field change** (different shape) flows into every public signature that
//!   returns it → break, named on the public members a consumer actually calls (the break
//!   points C-app later intersects with a consumer's usage).

use crate::api_surface::{Member, Tier};
use crate::data::Data;
use std::collections::HashMap;

/// The result of diffing an old surface against a new one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// A drop-in: every existing public symbol is unchanged; only additions.
    Superset,
    /// A break: the named public symbols are absent from or incompatible in the new surface.
    Break(Vec<String>),
}

/// Diff `old` against `new`. Additions never break; a removed or changed existing public
/// symbol does (with sealed shapes inlined, so a sealed rename is not a break).
#[must_use]
pub fn diff(old: &[Member], new: &[Member]) -> Verdict {
    // A type the OLD surface sealed and the new one PUBLISHES is compared by its shape on both
    // sides: the old signatures inlined it, so naming it now rewrites every signature that
    // uses it while no caller can tell (`arguments` 0.2.5 made `Args` pub — the type twenty
    // pub methods already took — and read as twenty dropped-parameter breaks).  Its shape is
    // the new surface's own, so a field the publication also changed still breaks.
    let old_sealed: std::collections::HashSet<&str> = old
        .iter()
        .filter(|m| m.tier == Tier::Sealed)
        .map(|m| m.name.as_str())
        .collect();
    let published: Vec<&str> = new
        .iter()
        .filter(|m| m.tier == Tier::Public && old_sealed.contains(m.name.as_str()))
        .map(|m| m.name.as_str())
        .collect();
    let old_pub = inlined_public(old);
    let new_pub = inlined_public_also(new, &published);
    let twins = twins(&old_pub, &new_pub);

    let mut breaks = Vec::new();
    for (i, (name, kind, marked)) in old_pub.iter().enumerate() {
        let (sig, old_pub_fields) = split_pub(marked);
        // One of several forms is named by the types that tell it from the others.
        let forms = old_pub.iter().filter(|o| o.0 == *name && o.1 == *kind);
        let name = if forms.count() > 1 {
            format!(
                "{name}({})",
                parameter_types(marked).unwrap_or_default().join(", ")
            )
        } else {
            name.clone()
        };
        let Some(twin) = twins[i] else {
            breaks.push(format!("removed {kind} `{name}`"));
            continue;
        };
        let new_marked = &new_pub[twin].2;
        let (new_sig, mut new_pub_fields) = split_pub(new_marked);
        // A field that LOST `pub` breaks every reader outside its file (@C140); gaining it
        // is additive.
        for f in old_pub_fields {
            if let Some(i) = new_pub_fields.iter().position(|n| *n == f) {
                new_pub_fields.swap_remove(i);
            } else if new_sig.contains(&format!("{f}:")) {
                breaks.push(format!(
                    "changed {kind} `{name}` — `{f}` is no longer `pub`"
                ));
            }
        }
        if new_sig != sig {
            // A textual difference is not automatically a break for an aggregate. A
            // struct's signature is its member list, so GAINING a method rewrites the
            // string while leaving every existing use valid. Measured on real libraries:
            // `server` 0.3.1 -> 0.5.0 added the method `bound` and read as a break, which
            // would have failed a purely additive release had this been a gate.
            let reason = if matches!(*kind, "fn" | "method" | "operator") {
                signature_break(&sig, &new_sig)
            } else {
                aggregate_break(&sig, &new_sig)
            };
            if let Some(reason) = reason {
                breaks.push(format!("changed {kind} `{name}` — {reason}"));
            }
        }
    }
    if breaks.is_empty() {
        Verdict::Superset
    } else {
        Verdict::Break(breaks)
    }
}

/// The new form each old item is held against.  A function, a method and an operator may have
/// several forms of one name, told apart by the types of their parameters
/// (`@FR-Op-Name`, `@FR-Disp-Trigger`): a form's twin is the one of the same types, else one
/// that every call of it still reaches, else the only one left of its name.  `None`: it is gone.
fn twins(
    old: &[(String, &'static str, String)],
    new: &[(String, &'static str, String)],
) -> Vec<Option<usize>> {
    let mut twins: Vec<Option<usize>> = vec![None; old.len()];
    let mut free: HashMap<(&str, &str), Vec<usize>> = HashMap::new();
    for (i, (name, kind, _)) in new.iter().enumerate() {
        free.entry((name.as_str(), *kind)).or_default().push(i);
    }
    let same_types = |o: &str, n: &str| parameter_types(o) == parameter_types(n);
    let still_called = |o: &str, n: &str| signature_break(o, n).is_none();
    for alike in [&same_types as &dyn Fn(&str, &str) -> bool, &still_called] {
        for (i, (name, kind, sig)) in old.iter().enumerate() {
            if twins[i].is_none()
                && let Some(left) = free.get_mut(&(name.as_str(), *kind))
                && let Some(at) = left.iter().position(|n| alike(sig, &new[*n].2))
            {
                twins[i] = Some(left.swap_remove(at));
            }
        }
    }
    for (i, (name, kind, _)) in old.iter().enumerate() {
        let alone = |t: &[Option<usize>]| {
            old.iter()
                .zip(t)
                .filter(|(o, twin)| o.0 == *name && o.1 == *kind && twin.is_none())
                .count()
                == 1
        };
        if twins[i].is_none()
            && let Some(left) = free.get_mut(&(name.as_str(), *kind))
            && left.len() == 1
            && alone(&twins)
        {
            twins[i] = left.pop();
        }
    }
    twins
}

/// The types of a function's parameters, `None` for an item that is no function.
fn parameter_types(sig: &str) -> Option<Vec<String>> {
    let (params, _) = split_signature(sig)?;
    let of = |p: &String| {
        let tp = p.split_once(':').map_or(p.as_str(), |(_, tp)| tp);
        tp.trim_end_matches(" = default").trim().to_string()
    };
    Some(params.iter().map(of).collect())
}

/// The name and the kind a caller knows a member by.  A surface may hold the key of a form
/// instead: `f_12text#integer_pick` for a function of several forms, and in one an older loft
/// wrote `D#text.show` for a method and `D.#minus`, a method, for an operator.  `None`: the
/// entry a set of functions is chosen through, which is no form of its own.
fn known_by(m: &Member) -> Option<(String, &'static str)> {
    if m.kind == "fn" {
        if m.signature == "() -> unknown" {
            return None;
        }
        let name = Data::split_key(&m.name)
            .filter(|k| m.name.starts_with("f_") && !k.rest.is_empty())
            .map_or(m.name.as_str(), |k| k.rest);
        return Some((name.to_string(), m.kind));
    }
    if !matches!(m.kind, "method" | "operator") {
        return Some((m.name.clone(), m.kind));
    }
    let Some((owner, form)) = m.name.rsplit_once('.') else {
        return Some((m.name.clone(), m.kind));
    };
    // The receiver's whole type is the first parameter's.
    let owner = owner.split(['#', '<', '?']).next().unwrap_or(owner);
    let kind = if form.starts_with('#') {
        "operator"
    } else {
        m.kind
    };
    Some((format!("{owner}.{}", Data::form_of_key(form)), kind))
}

/// Why a FUNCTION signature changed in a way a caller can observe, or `None` when the change
/// is one the caller never sees: parameters APPENDED to the end, each of them optional.
///
/// [COMPATIBILITY.md § Per-surface](../doc/claude/COMPATIBILITY.md) states it directly — under
/// **Stdlib API**, *"a new optional parameter"* is additive, and the regression beside it is
/// *"a signature change that breaks existing calls"*. A trailing default breaks none: every
/// call written against the shorter list still compiles and still means what it meant.
///
/// Both halves of that are load-bearing, and each is a real failure the other would let past:
/// * **TRAILING**, because parameters bind by POSITION. A default inserted before an existing
///   parameter re-binds every call site — `f(1, 2)` starts feeding `2` to the new parameter —
///   which is the silent version of the failure and worse than the loud one.
/// * **OPTIONAL**, because an appended REQUIRED parameter stops every existing call compiling.
///
/// What it does not see: a changed default VALUE. The surface records that a parameter is
/// optional, not what it falls back to, so `= false` becoming `= true` reads as no change
/// while every call that omitted it silently gets a different answer. That is a real gap and
/// a pre-existing one — the surface never carried the value — filed separately rather than
/// widened into here, because rendering a value means rendering an arbitrary expression.
fn signature_break(old_sig: &str, new_sig: &str) -> Option<String> {
    let (Some((old_p, old_r)), Some((new_p, new_r))) =
        (split_signature(old_sig), split_signature(new_sig))
    else {
        return Some("shape changed".to_string());
    };
    if old_r != new_r {
        return Some(format!("return type `{old_r}` became `{new_r}`"));
    }
    if new_p.len() < old_p.len() {
        return Some(format!(
            "parameters dropped from {} to {}",
            old_p.len(),
            new_p.len()
        ));
    }
    for (i, old_param) in old_p.iter().enumerate() {
        let (old_cmp, new_cmp) = if i == 0 {
            (receiver_spelling(old_param), receiver_spelling(&new_p[i]))
        } else {
            (old_param.clone(), new_p[i].clone())
        };
        if new_cmp != old_cmp {
            return Some(format!(
                "parameter {} `{old_param}` became `{}`",
                i + 1,
                new_p[i]
            ));
        }
    }
    let required: Vec<&String> = new_p[old_p.len()..]
        .iter()
        .filter(|p| !p.ends_with(" = default"))
        .collect();
    if required.is_empty() {
        None
    } else {
        Some(format!(
            "added required parameter(s) {}",
            required
                .iter()
                .map(|p| format!("`{p}`"))
                .collect::<Vec<_>>()
                .join(", ")
        ))
    }
}

/// One receiver, written either way: `both` and `self` name the SAME parameter.
///
/// @C123 revised: *"`both` still compiles and means `self`"* — the two spellings were measured
/// identical across method and free calls, overloads, **named and default arguments**, nullable
/// and scalar receivers, enum-variant and generic dispatch. So a first parameter renamed between
/// them changes nothing a caller can observe, and reporting it as a break would refuse the very
/// migration @C123 prescribes — it names `regex`'s `matches` as the published case to rename.
///
/// Applied at position 0 ONLY, because only the first parameter is the receiver: `both` at any
/// other position is an ordinary name whose rename IS a break. The type is untouched, so
/// `both: text` → `self: integer` still breaks on the half that matters.
///
/// ⚠ This is the ninth site spelling "these two names are one receiver" — `registry_index.rs`'s
/// `receiver != "self" && receiver != "both"` and `triggers.rs`'s `recv_name == "self" ||
/// recv_name == "both"` ask the same question, and `data.rs` carries three `is_self`/`is_both`
/// pairs. There is no canonical home; collapsing them is its own arc (the duplicate-predicate
/// audit in `formal/IMPLEMENTATIONS.md`), not a rider on a compat fix.
fn receiver_spelling(param: &str) -> String {
    match param.strip_prefix("both:") {
        Some(rest) => format!("self:{rest}"),
        None => param.to_string(),
    }
}

/// Split `(a: integer, b: hash<x, y>) -> R` into its parameter list and return type.
///
/// Depth-aware on `<>`, because a generic type argument carries commas of its own and a naive
/// split would tear `hash<x, y>` in half and report two parameters where there is one.
fn split_signature(sig: &str) -> Option<(Vec<String>, String)> {
    let rest = sig.trim().strip_prefix('(')?;
    let close = {
        let (mut depth, mut at) = (0usize, None);
        for (i, c) in rest.char_indices() {
            match c {
                '(' | '<' => depth += 1,
                '>' => depth = depth.saturating_sub(1),
                ')' if depth == 0 => {
                    at = Some(i);
                    break;
                }
                ')' => depth -= 1,
                _ => {}
            }
        }
        at?
    };
    let inner = &rest[..close];
    let returns = rest[close + 1..]
        .trim()
        .strip_prefix("->")?
        .trim()
        .to_string();
    let mut params = Vec::new();
    let (mut depth, mut start) = (0usize, 0usize);
    for (i, c) in inner.char_indices() {
        match c {
            '<' | '(' => depth += 1,
            '>' | ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                params.push(inner[start..i].trim().to_string());
                start = i + 1;
            }
            _ => {}
        }
    }
    let tail = inner[start..].trim();
    if !tail.is_empty() {
        params.push(tail.to_string());
    }
    Some((params, returns))
}

/// Why an aggregate's member list changed in a way a consumer can observe, or `None` when the
/// change is purely additive.
///
/// The distinction that matters is what a consumer may do with the type:
/// * a **removed** member, or one whose type changed, breaks every existing use;
/// * an added **method** (`name: fn`) is additive — nothing that compiled stops compiling;
/// * an added **field** is NOT, because it changes what a whole-record read answers:
///   `{s:j}` gains a key, and so does any reflection walk.
///
/// ⚠ The reason is NOT "a literal must now supply it": a struct literal may omit any field
/// (`S { }` compiles, each omitted field taking its declared default or its type's zero), so
/// that reason would make a defaulted field additive, and it is not (loft#1192).
/// Nor does `pub` change it: a private field is written too (@C140 — "printing, JSON and
/// placement still carry every field"), so a type whose fields are all private breaks the
/// same way.
///
/// Where the verdict comes from: [LIBRARY_AUTHORING.md § 3](../doc/claude/LIBRARY_AUTHORING.md)
/// splits the change into the two declared levels — what a release WRITES (the whole-record
/// read above) is `api_compatible_with`, its record layout is `data_compatible_with`
/// (reported beside this, by `schema_sidecar::classify`).  The **On-disk + wire** row of
/// [COMPATIBILITY.md § Per-surface](../doc/claude/COMPATIBILITY.md) — *"new optional fields
/// with defaults"* are additive — is the READ side of the same change: an old document parses
/// into the new type, the default filling the gap.  It stays true; it is the write side that
/// moved.  Contrast the PARAMETER case, where one rule said "a new optional parameter" is
/// additive with nothing against it, and [`signature_break`] follows it.
///
/// Anything whose shape this cannot parse falls back to "changed", so an unrecognised
/// rendering is reported rather than waved through — the conservative direction for a check
/// whose whole value is that a silent break is impossible.
fn aggregate_break(old_sig: &str, new_sig: &str) -> Option<String> {
    let (Some(old_m), Some(new_m)) = (members_of(old_sig), members_of(new_sig)) else {
        return Some("shape changed".to_string());
    };
    let mut reasons = Vec::new();
    for (name, ty) in &old_m {
        match new_m.iter().find(|(n, _)| n == name) {
            None => reasons.push(format!("removed `{name}`")),
            Some((_, new_ty)) if new_ty != ty => {
                reasons.push(format!("`{name}` changed type"));
            }
            Some(_) => {}
        }
    }
    let added: Vec<&str> = new_m
        .iter()
        .filter(|(name, ty)| ty != "fn" && !old_m.iter().any(|(n, _)| n == name))
        .map(|(name, _)| name.as_str())
        .collect();
    if !added.is_empty() {
        reasons.push(added_fields_reason(&added));
    }
    if reasons.is_empty() {
        None
    } else {
        // `;` between reasons: a list of added fields carries commas of its own.
        Some(reasons.join("; "))
    }
}

/// The reason added fields break, said once for all of them: what a whole-record read of the
/// type writes now carries them (see [`aggregate_break`] for why that, and not construction).
fn added_fields_reason(added: &[&str]) -> String {
    let quoted: Vec<String> = added.iter().map(|n| format!("`{n}`")).collect();
    let (noun, list, pronoun) = match quoted.as_slice() {
        [one] => ("field", one.clone(), "it"),
        [init @ .., last] => ("fields", format!("{} and {last}", init.join(", ")), "them"),
        [] => ("fields", String::new(), "them"),
    };
    format!(
        "added {noun} {list}: a whole-record read (JSON, printing, a reflection walk) now \
         carries {pronoun}"
    )
}

/// A signature without its `pub ` field markers, and the fields that carried one, in order.
/// `pub` is a keyword, so it never names a type or a field: every `pub ` before a name is a
/// marker ([`crate::api_surface`] renders one on each `pub` field).
fn split_pub(sig: &str) -> (String, Vec<String>) {
    let mut plain = String::with_capacity(sig.len());
    let mut fields = Vec::new();
    let mut rest = sig;
    while let Some(at) = rest.find("pub ") {
        let starts_word = !rest[..at]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_');
        plain.push_str(&rest[..at]);
        if starts_word {
            let after = &rest[at + 4..];
            let name: String = after
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            fields.push(name);
            rest = after;
        } else {
            plain.push_str("pub ");
            rest = &rest[at + 4..];
        }
    }
    plain.push_str(rest);
    (plain, fields)
}

/// Parse `{ a: fn, b: integer }` into `[(a, fn), (b, integer)]`. `None` when the signature is
/// not a brace-delimited member list (a plain function signature, say).
fn members_of(sig: &str) -> Option<Vec<(String, String)>> {
    let inner = sig.trim().strip_prefix('{')?.strip_suffix('}')?;
    if inner.trim().is_empty() {
        return Some(Vec::new());
    }
    top_level_parts(inner)
        .into_iter()
        .map(|part| {
            let (n, t) = part.split_once(':')?;
            Some((n.trim().to_string(), t.trim().to_string()))
        })
        .collect()
}

/// `inner` cut at the commas between members only: a member's TYPE can hold commas of its own
/// — `hash<Mark[bx, by]>`, and a sealed type inlined into it as `{ bx: integer, … }` — and
/// cutting there reported a key field of an inner type as a field of the outer one.  Depth
/// counts every bracket pair; the `>` of a fn type's `->` closes nothing.
fn top_level_parts(inner: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    let mut prev = ' ';
    for (i, c) in inner.char_indices() {
        match c {
            '<' | '(' | '[' | '{' => depth += 1,
            '>' if prev == '-' => {}
            '>' | ')' | ']' | '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(&inner[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        prev = c;
    }
    parts.push(&inner[start..]);
    parts
}

/// The PUBLIC members of a surface, each with sealed types inlined into its signature (so a
/// sealed rename is invisible and a sealed field change flows through).
fn inlined_public(surface: &[Member]) -> Vec<(String, &'static str, String)> {
    inlined_public_also(surface, &[])
}

/// [`inlined_public`], also inlining the PUBLIC types named in `also` — the ones an older
/// surface sealed, so both sides of a diff spell them the same way.
fn inlined_public_also(surface: &[Member], also: &[&str]) -> Vec<(String, &'static str, String)> {
    let sealed: HashMap<&str, &str> = surface
        .iter()
        .filter(|m| {
            m.tier == Tier::Sealed || (m.tier == Tier::Public && also.contains(&m.name.as_str()))
        })
        .map(|m| (m.name.as_str(), m.signature.as_str()))
        .collect();
    surface
        .iter()
        .filter(|m| m.tier == Tier::Public)
        .filter_map(|m| {
            let (name, kind) = known_by(m)?;
            Some((name, kind, inline(&m.signature, &sealed, 0)))
        })
        .collect()
}

/// Replace each identifier in `sig` that names a sealed type with that type's (recursively
/// inlined) shape. `depth` bounds recursive/self-referential sealed types.
fn inline(sig: &str, sealed: &HashMap<&str, &str>, depth: u8) -> String {
    if depth > 16 {
        return sig.to_string();
    }
    let mut out = String::new();
    let mut ident = String::new();
    for c in sig.chars() {
        if c.is_alphanumeric() || c == '_' {
            ident.push(c);
        } else {
            push_ident(&ident, sealed, depth, &mut out);
            ident.clear();
            out.push(c);
        }
    }
    push_ident(&ident, sealed, depth, &mut out);
    out
}

fn push_ident(ident: &str, sealed: &HashMap<&str, &str>, depth: u8, out: &mut String) {
    if ident.is_empty() {
        return;
    }
    if let Some(shape) = sealed.get(ident) {
        out.push_str(&inline(shape, sealed, depth + 1));
    } else {
        out.push_str(ident);
    }
}

#[cfg(test)]
mod tests {
    use super::{Verdict, diff};
    use crate::api_surface::{Member, Tier};

    fn pubm(name: &str, kind: &'static str, sig: &str) -> Member {
        Member {
            name: name.to_string(),
            kind,
            tier: Tier::Public,
            signature: sig.to_string(),
        }
    }
    fn sealed(name: &str, kind: &'static str, sig: &str) -> Member {
        Member {
            name: name.to_string(),
            kind,
            tier: Tier::Sealed,
            signature: sig.to_string(),
        }
    }
    fn is_break(v: &Verdict) -> bool {
        matches!(v, Verdict::Break(_))
    }

    /// loft#3765 (`@FR-Op-Name`) — each form of a name is held against its own twin, by the
    /// types of all its parameters, whatever order the surfaces list them in and however an
    /// older loft named them.
    #[test]
    fn each_form_of_a_name_has_its_own_twin() {
        let items = |lines: &[&str]| -> Vec<Member> {
            lines
                .iter()
                .map(|l| {
                    let mut it = l.splitn(3, ' ');
                    let (name, kind) = (it.next().unwrap(), it.next().unwrap());
                    let kind = ["fn", "method", "operator"]
                        .into_iter()
                        .find(|k| *k == kind)
                        .unwrap();
                    pubm(name, kind, it.next().unwrap())
                })
                .collect()
        };
        let holds = |old: &[&str], new: &[&str], want: &str| {
            let got = match diff(&items(old), &items(new)) {
                Verdict::Break(why) => why.join(" | "),
                Verdict::Superset => String::new(),
            };
            assert_eq!(got, want, "{old:?} -> {new:?}");
        };
        let by = "D.minus operator (self: D, by: S) -> D";
        let other = "D.minus operator (self: D, other: D) -> S";
        holds(&[by, other], &[other, by], "");
        holds(&[by, other], &[by], "removed operator `D.minus(D, D)`");
        holds(
            &[by, other],
            &[by, "D.minus operator (self: D, other: D) -> D"],
            "changed operator `D.minus(D, D)` — return type `S` became `D`",
        );
        holds(
            &[by, other],
            &[by, "D.minus operator (self: D, other: text) -> S"],
            "changed operator `D.minus(D, D)` — parameter 2 `other: D` became `other: text`",
        );
        holds(&[by], &[other, by], "");
        // What an older loft wrote: the types of a form in its name, an operator as a method.
        holds(
            &[
                "D#S.#minus method (self: D, by: S) -> D",
                "D.#minus method (self: D, other: D) -> S",
            ],
            &[by, other],
            "",
        );
        let listed = "D.show method (self: D, v: vector<text>) -> text";
        let counted = "D.show method (self: D, n: integer) -> text";
        holds(
            &[
                "D#vector<text>.show method (self: D, v: vector<text>) -> text",
                counted,
            ],
            &[counted, listed],
            "",
        );
        holds(
            &[
                "vector<K>.up method (self: vector<K>) -> text",
                "vector.up method (self: vector<D>) -> text",
            ],
            &["vector.up method (self: vector<K>) -> text"],
            "removed method `vector.up(vector<D>)`",
        );
        // A function that gains a second form keeps the first.
        let set = [
            "pick fn () -> unknown",
            "f_12text#integer_pick fn (a: text, b: integer) -> text",
            "f_7integer_pick fn (a: integer) -> text",
        ];
        let alone = "pick fn (a: text, b: integer) -> text";
        holds(&[alone], &set, "");
        holds(&set, &[alone], "removed fn `pick(integer)`");
        holds(
            &["pick fn (a: text) -> text"],
            &[
                "pick fn () -> unknown",
                "f_12text#integer_pick fn (a: text, b: integer = default) -> text",
                "f_7integer_pick fn (a: integer) -> text",
            ],
            "",
        );
    }

    /// The reason an added field breaks is what a whole-record read writes, not construction:
    /// a loft literal may omit any field (loft#1192).  The message says so, once for all the
    /// fields a type gained, and a type whose fields are all private still breaks (@C140:
    /// printing and JSON carry every field) — `tile_world` 0.14.0's `World`.
    #[test]
    fn an_added_field_is_reported_as_what_a_whole_record_read_writes() {
        let reason = |old: &str, new: &str| match diff(
            &[pubm("World", "struct", old)],
            &[pubm("World", "struct", new)],
        ) {
            Verdict::Break(why) => why.join(" | "),
            Verdict::Superset => panic!("an added field must break: {old} -> {new}"),
        };
        let one = reason(
            "{ chunks: integer }",
            "{ chunks: integer, changes: integer }",
        );
        assert_eq!(
            one,
            "changed struct `World` — added field `changes`: a whole-record read (JSON, \
             printing, a reflection walk) now carries it"
        );
        let three = reason(
            "{ chunks: integer }",
            "{ chunks: integer, changes: integer, kinds_at: integer, marks: text }",
        );
        assert!(
            three.ends_with(
                "added fields `changes`, `kinds_at` and `marks`: a whole-record read (JSON, \
                 printing, a reflection walk) now carries them"
            ),
            "{three}"
        );
        let mixed = reason(
            "{ chunks: integer, old: text }",
            "{ chunks: text, new: integer }",
        );
        assert_eq!(
            mixed,
            "changed struct `World` — `chunks` changed type; removed `old`; added field `new`: \
             a whole-record read (JSON, printing, a reflection walk) now carries it"
        );
        for text in [&one, &three, &mixed] {
            assert!(
                !text.contains("literal"),
                "the false reason is back: {text}"
            );
        }
        // A field whose type holds commas of its own — a keyed collection of a sealed record,
        // inlined as its shape — is ONE field: its inner record's keys are not reported.
        let keyed = match diff(
            &[
                sealed(
                    "Mark",
                    "struct",
                    "{ at: integer, bx: integer, by: integer }",
                ),
                pubm("World", "struct", "{ chunks: integer }"),
            ],
            &[
                sealed(
                    "Mark",
                    "struct",
                    "{ at: integer, bx: integer, by: integer }",
                ),
                pubm(
                    "World",
                    "struct",
                    "{ chunks: integer, marks: hash<Mark[bx, by]>, cb: fn(integer, text) -> boolean }",
                ),
            ],
        ) {
            Verdict::Break(why) => why.join(" | "),
            Verdict::Superset => panic!("added fields must break"),
        };
        assert!(
            keyed.contains("added fields `marks` and `cb`:"),
            "the inner record's keys are not fields of World: {keyed}"
        );
        // A `pub` field added beside private ones is reported the same way.
        let public = reason("{ chunks: integer }", "{ chunks: integer, pub n: integer }");
        assert!(public.contains("added field `n`:"), "{public}");
    }

    /// @C140 — a field gaining `pub` is additive, losing it breaks its readers; the marker
    /// stays out of the shape, including a sealed shape inlined into a fn signature.
    #[test]
    fn a_field_gaining_pub_is_additive_and_losing_it_breaks() {
        let plain = vec![pubm("P", "struct", "{ x: integer, y: text }")];
        let one = vec![pubm("P", "struct", "{ pub x: integer, y: text }")];
        let both = vec![pubm("P", "struct", "{ pub x: integer, pub y: text }")];
        assert_eq!(diff(&plain, &one), Verdict::Superset);
        assert_eq!(diff(&one, &both), Verdict::Superset);
        match diff(&both, &one) {
            Verdict::Break(why) => assert!(why[0].contains("`y` is no longer `pub`"), "{why:?}"),
            v @ Verdict::Superset => panic!("losing `pub` must break: {v:?}"),
        }
        let gone = vec![pubm("P", "struct", "{ pub x: integer }")];
        match diff(&both, &gone) {
            Verdict::Break(why) => assert_eq!(why.len(), 1, "removed, not also un-`pub`: {why:?}"),
            v @ Verdict::Superset => panic!("removing a field must break: {v:?}"),
        }
        let sealed_old = vec![
            sealed("Q", "struct", "{ n: integer }"),
            pubm("mk", "fn", "() -> Q"),
        ];
        let sealed_new = vec![
            sealed("Q", "struct", "{ pub n: integer }"),
            pubm("mk", "fn", "() -> Q"),
        ];
        assert_eq!(diff(&sealed_old, &sealed_new), Verdict::Superset);
        assert!(
            is_break(&diff(&sealed_new, &sealed_old)),
            "a sealed field losing `pub`"
        );
    }

    #[test]
    fn pure_additions_are_a_superset() {
        let old = vec![pubm("make", "fn", "() -> integer")];
        let new = vec![
            pubm("make", "fn", "() -> integer"),
            pubm("extra", "fn", "(a: integer) -> integer"),
        ];
        assert_eq!(diff(&old, &new), Verdict::Superset);
    }

    #[test]
    fn public_rename_is_a_break() {
        let old = vec![pubm("make", "fn", "() -> integer")];
        let new = vec![pubm("produce", "fn", "() -> integer")];
        assert!(is_break(&diff(&old, &new)), "renaming a public fn breaks");
    }

    #[test]
    fn a_receiver_renamed_both_to_self_is_not_a_break() {
        // @C123: `both` still compiles and MEANS `self`, so this rename — the migration @C123
        // prescribes, naming `regex`'s `matches` — changes nothing a caller can observe.
        let old = vec![pubm(
            "matches",
            "fn",
            "(both: text, pattern: text) -> boolean",
        )];
        let new = vec![pubm(
            "matches",
            "fn",
            "(self: text, pattern: text) -> boolean",
        )];
        assert_eq!(diff(&old, &new), Verdict::Superset);
    }

    #[test]
    fn an_ordinary_first_parameter_rename_still_breaks() {
        // The control for the rule above: it must equate the two RECEIVER spellings, not stop
        // comparing the first parameter at all.
        let old = vec![pubm("f", "fn", "(a: text) -> boolean")];
        let new = vec![pubm("f", "fn", "(b: text) -> boolean")];
        assert!(
            is_break(&diff(&old, &new)),
            "a plain first-param rename breaks"
        );
    }

    #[test]
    fn both_to_self_away_from_the_receiver_still_breaks() {
        // Only position 0 is the receiver; `both` elsewhere is an ordinary parameter name.
        let old = vec![pubm("f", "fn", "(a: text, both: text) -> boolean")];
        let new = vec![pubm("f", "fn", "(a: text, self: text) -> boolean")];
        assert!(
            is_break(&diff(&old, &new)),
            "non-receiver rename still breaks"
        );
    }

    #[test]
    fn a_receiver_whose_type_changed_still_breaks() {
        // The spelling is equated; the TYPE is not.
        let old = vec![pubm("f", "fn", "(both: text) -> boolean")];
        let new = vec![pubm("f", "fn", "(self: integer) -> boolean")];
        assert!(
            is_break(&diff(&old, &new)),
            "a retyped receiver still breaks"
        );
    }

    #[test]
    fn a_safe_widening_still_breaks() {
        // strict: ANY change to an existing public symbol is a break, no "compatible" grace.
        let old = vec![pubm("f", "fn", "(a: integer) -> integer")];
        let new = vec![pubm("f", "fn", "(a: number) -> integer")];
        assert!(is_break(&diff(&old, &new)), "a widened param still breaks");
    }

    #[test]
    fn publishing_a_sealed_type_with_its_shape_is_not_a_break() {
        // `arguments` 0.2.5: `Args` was sealed and every pub method took it; making it pub
        // names it in each signature instead of inlining it, and no caller can tell.
        let old = vec![
            pubm("flag", "method", "(self: Args, name: text)"),
            sealed("Args", "struct", "{ name: text, n: integer }"),
        ];
        let new = vec![
            pubm("flag", "method", "(self: Args, name: text)"),
            pubm("Args", "struct", "{ name: text, n: integer }"),
        ];
        assert_eq!(diff(&old, &new), Verdict::Superset);
    }

    #[test]
    fn publishing_a_sealed_type_with_a_changed_field_still_breaks() {
        let old = vec![
            pubm("flag", "method", "(self: Args, name: text)"),
            sealed("Args", "struct", "{ name: text, n: integer }"),
        ];
        let new = vec![
            pubm("flag", "method", "(self: Args, name: text)"),
            pubm("Args", "struct", "{ name: text, n: float }"),
        ];
        assert!(
            is_break(&diff(&old, &new)),
            "the field the publication changed still breaks"
        );
    }

    #[test]
    fn sealed_rename_is_not_a_break() {
        // `make` returns a sealed type; rename the sealed type (same shape). The inlined
        // public signature is unchanged, so it is a drop-in.
        let old = vec![
            pubm("make", "fn", "() -> Widget"),
            sealed("Widget", "struct", "{ x: integer }"),
        ];
        let new = vec![
            pubm("make", "fn", "() -> Gadget"),
            sealed("Gadget", "struct", "{ x: integer }"),
        ];
        assert_eq!(
            diff(&old, &new),
            Verdict::Superset,
            "a sealed rename with an unchanged shape is a drop-in"
        );
    }

    #[test]
    fn sealed_field_change_is_a_break() {
        let old = vec![
            pubm("make", "fn", "() -> Widget"),
            sealed("Widget", "struct", "{ x: integer }"),
        ];
        let new = vec![
            pubm("make", "fn", "() -> Widget"),
            sealed("Widget", "struct", "{ x: text }"),
        ];
        assert!(
            is_break(&diff(&old, &new)),
            "a sealed field change flows into the public sig and breaks"
        );
    }

    #[test]
    fn sealed_field_change_names_the_public_break_point() {
        // The break must name the PUBLIC member a consumer calls (`make`), not the sealed type.
        let old = vec![
            pubm("make", "fn", "() -> Widget"),
            sealed("Widget", "struct", "{ x: integer }"),
        ];
        let new = vec![
            pubm("make", "fn", "() -> Widget"),
            sealed("Widget", "struct", "{ x: integer, y: text }"),
        ];
        match diff(&old, &new) {
            Verdict::Break(symbols) => {
                assert!(
                    symbols.iter().any(|s| s.contains("make")),
                    "names make: {symbols:?}"
                );
            }
            Verdict::Superset => panic!("expected a break"),
        }
    }

    #[test]
    fn nested_sealed_field_change_breaks_transitively() {
        // `f` returns sealed A; A has a field of sealed B; changing B's field must break `f`.
        let old = vec![
            pubm("f", "fn", "() -> A"),
            sealed("A", "struct", "{ b: B }"),
            sealed("B", "struct", "{ n: integer }"),
        ];
        let new = vec![
            pubm("f", "fn", "() -> A"),
            sealed("A", "struct", "{ b: B }"),
            sealed("B", "struct", "{ n: text }"),
        ];
        assert!(
            is_break(&diff(&old, &new)),
            "a nested sealed field change breaks transitively"
        );
    }
}
