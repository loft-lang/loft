// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR)

//! `@FR-F-Order` — the header sweep held against the finished parse.
//!
//! All that a caller reads of a definition is known before any body is read, and the finished
//! parse must hold the same.  `LOFT_CHECK_SWEEP=1` says on stderr which definition does not
//! (DEBUG_TRACE.md); loft in loft prints the same lines.

use super::Parser;
use crate::data::{DefType, Definition, STD_SOURCE, Type};

/// `LOFT_CHECK_SWEEP=1`, and every test of this crate: keep what the header sweep declared.
pub(super) fn on() -> bool {
    cfg!(test) || crate::env_once!(std::env::var("LOFT_CHECK_SWEEP").is_ok_and(|v| v == "1"))
}

impl Parser {
    /// One line for each definition of the program that the parse ended with otherwise.
    pub(super) fn report_sweep(&self) {
        if cfg!(test)
            || !on()
            || self.default
            || self.lexer.diagnostics().level() >= crate::diagnostics::Level::Error
        {
            return;
        }
        let program = |d: &&Definition| d.source != STD_SOURCE;
        let declared = self.swept_declarations.iter().filter(program).count();
        eprintln!("sweep: {declared} definitions declared before any body");
        for (d, swept) in self.swept_declarations.iter().enumerate() {
            if swept.source == STD_SOURCE || matches!(swept.def_type, DefType::Unknown) {
                continue;
            }
            if let Some(part) = difference(swept, self.data.def(d as u32)) {
                eprintln!("sweep: `{}` ends with another header: {part}", swept.name());
            }
        }
    }
}

/// The part of the header sweep's declaration `swept` that the finished parse does not hold, or
/// `None`.  Its own part, compared whole: the kind, every parameter by name and type, constness, the
/// return type.  What arrives after the sweep by design is not its part:
/// - which parameters and fields are written (`mut`): a fact of the bodies;
/// - a lambda's captures (`__closure`) and the routines an enum's methods dispatch through:
///   made where the body and the dispatch are built;
/// - a type the sweep met as a stub (`Unknown`), a `Rewritten` marker, a nullable record
///   lowered to its struct-enum twin and a tuple lowered to its `__tuple<…>` record — see
///   [`type_agrees`].
pub(super) fn difference(swept: &Definition, finished: &Definition) -> Option<String> {
    let own = |def: &Definition| -> Vec<(String, Type, bool)> {
        def.attributes
            .iter()
            .filter(|a| !a.hidden && (def.def_type != DefType::EnumValue || a.name != "enum"))
            .filter(|a| a.name != "__closure" && !matches!(a.typedef.base(), Type::Routine(_)))
            .map(|a| (a.name.clone(), a.typedef.clone(), a.constant))
            .collect()
    };
    if swept.name != finished.name {
        return Some("its name".into());
    }
    if swept.def_type != finished.def_type {
        return Some("its kind".into());
    }
    if !type_agrees(swept.returned(), finished.returned()) {
        return Some("what it answers".into());
    }
    let (was, is) = (own(swept), own(finished));
    for (i, (name, tp, constant)) in was.iter().enumerate() {
        match is.get(i) {
            Some(now) if now.0 == *name => {
                if now.2 != *constant {
                    return Some(format!("the `const` of `{name}`"));
                }
                if !type_agrees(tp, &now.1) {
                    return Some(format!("the type of `{name}`"));
                }
            }
            _ => return Some(format!("`{name}`")),
        }
    }
    is.get(was.len()).map(|more| format!("`{}`", more.0))
}

/// A type the sweep declared agrees with the finished one: the same shape, where a stub
/// (`Unknown`, resolved once the walk has seen every item) agrees with whatever it resolved
/// to, and a later lowering — `Rewritten`, `S?` of a record to its struct-enum, a tuple to its
/// `__tuple<…>` record — agrees with what it lowered.
fn type_agrees(was: &Type, is: &Type) -> bool {
    match (was, is) {
        (Type::Unknown(_), _) => true,
        (Type::Rewritten(w), _) => type_agrees(w, is),
        (Type::Optional(_), Type::Enum(_, true, _))
            if matches!(was.base(), Type::Reference(..) | Type::Unknown(_)) =>
        {
            true
        }
        (Type::Tuple(_), Type::Reference(..)) => true,
        (Type::Optional(w), Type::Optional(i)) | (Type::RefVar(w), Type::RefVar(i)) => {
            type_agrees(w, i)
        }
        (Type::Vector(w, _), Type::Vector(i, _)) => type_agrees(w, i),
        (Type::Tuple(w), Type::Tuple(i)) => {
            w.len() == i.len() && w.iter().zip(i).all(|(w, i)| type_agrees(w, i))
        }
        _ => was.without_deps() == is.without_deps(),
    }
}
