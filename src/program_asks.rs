// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I68 — Native C99 generator: what the files of a per-file build ask of each other

//! `@FR-E-Place`, `@FR-F-Order` — the forms of functions the files of a per-file build ask of each
//! other.
//!
//! A call that moves the list a written place lies in goes to a form of the function that follows
//! the element, and the file that owns the function makes the form
//! (`parser::place_follow::list_forms`).  Each file's asks, with the answers it was built with, and
//! the answers it gives lie beside its header (`<label>.hdr.asks`); those of the program's own
//! file, which has no header, in [`MAIN`].  The program is built when every ask has the answer its
//! owner gives and every form has an ask ([`unsettled`]); a file where that does not hold is built
//! again.

use crate::data::Data;
use crate::headers::FileKeys;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;

/// The asks of the program's own file, in the directory of its headers.
const MAIN: &str = "program.asks";

/// The extension of the asks beside a header `<label>.hdr`.
pub const ASKS: &str = "asks";

/// The answer to an ask whose owner has not been built with it.
pub const UNANSWERED: &str = "?";

/// Which form of which function: its key, the place it is to follow (`Parser::ask_of`) and
/// whether a written place asks (those are followed after the walks).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Ask {
    pub function: String,
    pub place: String,
    pub writes: bool,
}

/// The asks of the files a process reads.
#[derive(Clone, Default)]
pub struct Asks {
    /// By the file that asks, the file that owns the function, and the ask: the answer used.
    pub asked: BTreeMap<(u16, u16, Ask), String>,
    /// The answers given to files this process does not read, by the owner.
    pub answered: BTreeMap<(u16, Ask), String>,
}

/// One file's asks as they are stored.
#[derive(Default)]
struct Stored {
    /// By the owner's label.
    asked: BTreeMap<(String, Ask), String>,
    given: BTreeMap<Ask, String>,
}

fn line(text: &mut String, what: &str, ask: &Ask, answer: &str) {
    let pass = if ask.writes { "write" } else { "walk" };
    let _ = writeln!(
        text,
        "{what}\t{}\t{}\t{pass}\t{answer}",
        ask.function, ask.place
    );
}

fn read(path: &str) -> Stored {
    let mut out = Stored::default();
    let text = crate::file_access::read_to_string(path).unwrap_or_default();
    for l in text.lines() {
        let [what, function, place, pass, answer] = l.split('\t').collect::<Vec<_>>()[..] else {
            continue;
        };
        let ask = Ask {
            function: function.to_string(),
            place: place.to_string(),
            writes: pass == "write",
        };
        if let Some(owner) = what.strip_prefix("ask ") {
            out.asked
                .insert((owner.to_string(), ask), answer.to_string());
        } else {
            out.given.insert(ask, answer.to_string());
        }
    }
    out
}

fn file_name(label: &str) -> String {
    format!("{}.hdr.{ASKS}", label.replace("::", "."))
}

/// The asks of file `source` and the answers it gives, as the text beside its header.
#[must_use]
pub fn text_of(data: &Data, files: &FileKeys, source: u16) -> String {
    let mut text = String::new();
    let mut given: BTreeMap<&Ask, &String> = BTreeMap::new();
    for ((of, ask), answer) in &data.asks.answered {
        if *of == source {
            given.insert(ask, answer);
        }
    }
    for ((file, of, ask), answer) in &data.asks.asked {
        if *file == source {
            let what = format!("ask {}", files.of(data, *of));
            line(&mut text, &what, ask, answer);
        }
        if *of == source {
            given.insert(ask, answer);
        }
    }
    for (ask, answer) in given {
        line(&mut text, "give", ask, answer);
    }
    text
}

/// Store the asks of the program's own file into `dir`; whether they are others than it held.
///
/// # Errors
/// The file cannot be written.
pub fn store_main(dir: &str, data: &Data) -> std::io::Result<bool> {
    let text = text_of(data, &FileKeys::new(data), crate::data::MAIN_SOURCE);
    let path = format!("{dir}/{MAIN}");
    if crate::file_access::read_to_string(&path).unwrap_or_default() == text {
        return Ok(false);
    }
    crate::file_access::write(&path, text).map(|()| true)
}

/// The asks files of `dir`, each by the name of the header it lies beside; the program's own
/// under [`MAIN`].
fn stored(dir: &str) -> BTreeMap<String, Stored> {
    let mut out = BTreeMap::new();
    for entry in crate::file_access::read_dir(dir).unwrap_or_default() {
        let Some(name) = crate::file_access::file_name(&entry) else {
            continue;
        };
        if name == MAIN || name.ends_with(&format!(".hdr.{ASKS}")) {
            let asks = read(&format!("{dir}/{name}"));
            out.insert(name, asks);
        }
    }
    out
}

/// What the files of the program whose headers lie in `dir` ask of the files this process reads,
/// by the file that owns the function.
#[must_use]
pub fn given(dir: &str, data: &Data) -> BTreeSet<(u16, Ask)> {
    let keys = FileKeys::new(data);
    let mut here: HashMap<String, u16> = HashMap::new();
    // The files read here say themselves what they ask.
    let mut own: BTreeSet<String> = BTreeSet::new();
    for (source, _) in crate::headers::files_of(data) {
        if !data.placed_sources.contains(&source) {
            let label = keys.of(data, source);
            own.insert(file_name(&label));
            here.insert(label, source);
        }
    }
    if crate::per_file::unit_ids().is_empty() {
        own.insert(MAIN.to_string());
    }
    stored(dir)
        .into_iter()
        .filter(|(name, _)| !own.contains(name))
        .flat_map(|(_, s)| s.asked.into_keys())
        .filter_map(|(owner, ask)| Some((*here.get(&owner)?, ask)))
        .collect()
}

/// The answers of the placed file `source` beside its header in `dir`.
#[must_use]
pub fn answers_of(dir: &str, data: &Data, source: u16) -> HashMap<Ask, String> {
    let label = FileKeys::new(data).of(data, source);
    let stored = read(&format!("{dir}/{}", file_name(&label)));
    stored.given.into_iter().collect()
}

/// A file that is built again for the asks: by its label, empty for the program's own.
pub struct Unsettled {
    pub label: String,
    pub why: String,
}

/// The files of the program whose headers lie in `dir` that were built with other asks or answers
/// than the program has now, each once.  `labels` are its library files'.
#[must_use]
pub fn unsettled(dir: &str, labels: &[String]) -> Vec<Unsettled> {
    let all = stored(dir);
    let none = Stored::default();
    let of = |label: &str| all.get(&file_name(label)).unwrap_or(&none);
    let mut wanted: HashMap<&str, BTreeSet<&Ask>> = HashMap::new();
    for s in all.values() {
        for (owner, ask) in s.asked.keys() {
            wanted.entry(owner).or_default().insert(ask);
        }
    }
    let mut out = Vec::new();
    for label in labels {
        let given = &of(label).given;
        let asks = wanted.remove(label.as_str()).unwrap_or_default();
        let why = (asks.iter().find(|a| !given.contains_key(**a)))
            .map(|a| ("is asked for", *a))
            .or_else(|| {
                // An answer that made no form is no part of the unit.
                given
                    .iter()
                    .find(|(a, answer)| !answer.starts_with(['-', '!']) && !asks.contains(a))
                    .map(|(a, _)| ("is no longer asked for", a))
            });
        if let Some((what, ask)) = why {
            out.push(Unsettled {
                label: label.clone(),
                why: format!("the form of {} {what}", described(ask)),
            });
        }
    }
    let files =
        (labels.iter().map(|l| (l.as_str(), of(l)))).chain(all.get(MAIN).map(|main| ("", main)));
    for (label, s) in files {
        let moved = s.asked.iter().find(|((owner, ask), used)| {
            of(owner)
                .given
                .get(ask)
                .is_some_and(|answer| answer != *used)
        });
        if let Some(((owner, ask), _)) = moved
            && !out.iter().any(|u| u.label == label)
        {
            out.push(Unsettled {
                label: label.to_string(),
                why: format!("{owner} answers for {} now", described(ask)),
            });
        }
    }
    out
}

/// `ask` as a message names it: the function, and the path of the place from its parameter.
fn described(ask: &Ask) -> String {
    let name = ask.function.split('@').next().unwrap_or(&ask.function);
    let name = name.strip_prefix("n_").unwrap_or(name);
    let place: Vec<String> = (ask.place.split(' '))
        .map(|p| {
            let mut parts = p.split('=');
            let param = parts.next().unwrap_or_default();
            let steps = parts.next().unwrap_or_default().replace('|', ".");
            format!("parameter {param}, {steps}")
        })
        .collect();
    format!("`{name}` that follows a place ({})", place.join("; "))
}
