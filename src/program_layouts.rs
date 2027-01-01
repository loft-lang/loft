// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I68 — Native C99 generator: the layouts a per-file build shares

//! The layouts of a program's types as a per-file build stores and compares them (loft#3041).
//!
//! `@FR-L-Total` — a type has one layout in a program.  Where that layout is a fact of the whole
//! program, a library file built apart cannot compute it: a keyed collection, a linked group or a
//! stored reference over a type, in ANY file, lays every `vector` of that type out as record ids
//! (`Stores::finish`).  So the program's process stores which types it linked
//! ([`store_links`]), every library process lays its types out from that ([`given_links`]), and
//! each library file keeps the layouts its unit was generated with ([`store_layouts`]).  The
//! process that links the program compares those with its own ([`disagreements`]); a file whose
//! unit disagrees was generated for another program than this one, and is built again.

use crate::data::{Data, DefType, Deps, Type};
use crate::database::{Parts, Stores};
use crate::headers::{FileKeys, type_names};
use crate::program_fills::Holds;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;

/// The program's linked types, in the directory of its headers.
const LINKS: &str = "program.links";

/// The extension of the layouts beside a header `<label>.hdr`.
pub const LAYOUTS: &str = "layouts";

/// Why a type of the program is in [`LINKS`].
#[derive(Clone, Copy, Default)]
struct Link {
    /// Its records must not move (`ProgramLinks::homes`).
    home: bool,
    /// A collection of it is laid out by record id already.
    by_id: bool,
    /// A stored reference names it (`Data::stored_ref_targets`).
    referenced: bool,
}

/// The program's linked types by key.
fn links(data: &Data, stores: &Stores) -> BTreeMap<String, Link> {
    let names = type_names(data, stores);
    let mut out: BTreeMap<String, Link> = BTreeMap::new();
    for &t in &stores.links.homes {
        let link = out.entry(names.key(t)).or_default();
        link.home = true;
        link.by_id |= stores.is_linked(t);
    }
    let files = FileKeys::new(data);
    for &d in &data.stored_ref_targets {
        out.entry(struct_key(data, &files, d))
            .or_default()
            .referenced = true;
    }
    out
}

/// The key of declared struct `d`, as `TypeNames::key` spells its type's.
fn struct_key(data: &Data, files: &FileKeys, d: u32) -> String {
    let def = data.def(d);
    format!("{}::{}", files.of(data, def.source), def.name())
}

fn read_links(dir: &str) -> BTreeMap<String, Link> {
    crate::file_access::read_to_string(format!("{dir}/{LINKS}"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let (why, key) = l.split_once(' ')?;
            let link = Link {
                home: why.contains('h'),
                by_id: why.contains('i'),
                referenced: why.contains('r'),
            };
            Some((key.to_string(), link))
        })
        .collect()
}

/// Store the linked types of the program this process parsed into `dir`.  A type only a placed
/// file's bodies made is unknown here and keeps what the process that parsed the file said.
///
/// # Errors
/// The file cannot be written.
pub fn store_links(dir: &str, data: &Data, stores: &Stores) -> std::io::Result<()> {
    let mut all = links(data, stores);
    let old = read_links(dir);
    if !old.is_empty() {
        let names = type_names(data, stores);
        let known: HashSet<String> = (0..stores.types.len() as u16)
            .map(|t| names.key(t))
            .collect();
        for (key, link) in old {
            if !known.contains(&key) {
                all.insert(key, link);
            }
        }
    }
    let mut text = String::new();
    for (key, link) in all {
        for (on, why) in [(link.home, 'h'), (link.by_id, 'i'), (link.referenced, 'r')] {
            if on {
                text.push(why);
            }
        }
        let _ = writeln!(text, " {key}");
    }
    crate::file_access::write(format!("{dir}/{LINKS}"), text)
}

/// The types of this library process that the program whose headers lie in `dir` links, for the
/// layout to start from (`Stores::finish`).
#[must_use]
pub fn given_links(dir: &str, data: &Data, stores: &Stores) -> Vec<(u16, bool)> {
    let given = read_links(dir);
    if given.is_empty() {
        return Vec::new();
    }
    let names = type_names(data, stores);
    (0..stores.types.len() as u16)
        .filter_map(|t| {
            let link = given.get(&names.key(t))?;
            link.home.then_some((t, link.by_id))
        })
        .collect()
}

/// The structs of this library process that a stored reference anywhere in the program whose
/// headers lie in `dir` names.
#[must_use]
pub fn given_ref_targets(dir: &str, data: &Data) -> Vec<u32> {
    let mut given = read_links(dir);
    given.retain(|_, link| link.referenced);
    if given.is_empty() {
        return Vec::new();
    }
    let files = FileKeys::new(data);
    (0..data.definitions())
        .filter(|&d| {
            data.def_type(d) == DefType::Struct && given.contains_key(&struct_key(data, &files, d))
        })
        .collect()
}

/// Every declared type of the program with what generated code reads of its layout, as text:
/// its size and alignment, whether its collections hold record ids, where each field lies and
/// what lies there, whether it is copied as a value, and which drop and copy hooks run for it: a
/// hook over a library's type may be the program's own (`@FR-Op-Hook`).  With the file that
/// declares it.
fn layouts(data: &Data, stores: &Stores) -> BTreeMap<String, (u16, String)> {
    let names = type_names(data, stores);
    let mut defs: Vec<Option<u32>> = vec![None; stores.types.len()];
    for d in 0..data.definitions() {
        let def = data.def(d);
        if matches!(
            def.def_type(),
            DefType::Struct | DefType::Enum | DefType::EnumValue
        ) && let Some(at) = defs.get_mut(usize::from(def.known_type()))
        {
            at.get_or_insert(d);
        }
    }
    let mut out = BTreeMap::new();
    for (t, row) in stores.types.iter().enumerate() {
        let tp = t as u16;
        if !names.is_declared(tp) || stores.size(tp) == u16::MAX {
            continue;
        }
        let mut text = format!(
            "{}/{} {}{}",
            stores.size(tp),
            row.align(),
            u8::from(stores.is_linked(tp)),
            u8::from(stores.links.homes.contains(&tp)),
        );
        if let Some(d) = defs[t] {
            let _ = write!(
                text,
                "{} {}{}{}{}",
                u8::from(data.is_value_struct(d)),
                u8::from(data.drop_hook_nr(d) != u32::MAX),
                u8::from(data.has_drop_cascade(d)),
                u8::from(crate::lease::copy_hook_nr(data, d) != u32::MAX),
                u8::from(crate::lease::copy_cascade_nr(data, d) != u32::MAX),
            );
        }
        match &row.parts {
            Parts::Struct(fields) | Parts::EnumValue(_, fields) => {
                if let Parts::EnumValue(tag, _) = &row.parts {
                    let _ = write!(text, " #{tag}");
                }
                // A slot of a record that closures of several files share has another name and
                // type in a process that does not read its file (`field_fills`).  Whether any of
                // them holds a hook decides how each file fills and drops the record.
                let shared = defs[t].is_some_and(|d| data.def(d).is_program_record());
                if shared && let Some(d) = defs[t] {
                    let of = Type::Reference(d, Deps::none());
                    let _ = write!(text, " ={}", Holds::of_type(data, &of).mark());
                }
                for f in fields {
                    if shared {
                        let _ = write!(text, " @{}/{}", f.position, stores.size(f.content));
                        continue;
                    }
                    let _ = write!(
                        text,
                        " {}@{}:{}/{}",
                        f.name,
                        f.position,
                        names.key(f.content),
                        stores.size(f.content)
                    );
                }
            }
            Parts::Enum(values) => {
                for (_, name) in values {
                    let _ = write!(text, " {name}");
                }
            }
            _ => {}
        }
        let of = defs[t].map_or(crate::data::STD_SOURCE, |d| data.def(d).source);
        out.insert(names.key(tp), (of, text));
    }
    out
}

/// The layouts of the types a library process knows, as the text beside each header it writes.
#[must_use]
pub fn layouts_text(data: &Data, stores: &Stores) -> String {
    let mut text = String::new();
    for (key, (_, layout)) in layouts(data, stores) {
        let _ = writeln!(text, "{key}\t{layout}");
    }
    text
}

/// A placed file whose unit was generated with other layouts than this program's.
pub struct Moved {
    /// The placed file.
    pub source: u16,
    /// The files that declare the types whose layouts differ.
    pub types_of: HashSet<u16>,
    /// The first of them, with both layouts.
    pub why: String,
}

/// The placed files whose units were generated with another layout of a type than this program
/// gives it.  A type either side does not know is not compared: its code is in the units that
/// know it.
#[must_use]
pub fn disagreements(dir: &str, data: &Data, stores: &Stores) -> Vec<Moved> {
    let files = FileKeys::new(data);
    let mine = layouts(data, stores);
    let mut placed: Vec<u16> = data.placed_sources.iter().copied().collect();
    placed.sort_unstable();
    // One process writes the same text beside each of its headers.
    let mut read: HashMap<u64, (HashSet<u16>, String)> = HashMap::new();
    let mut out = Vec::new();
    for source in placed {
        let label = files.of(data, source);
        let path = format!("{dir}/{}.hdr.{LAYOUTS}", label.replace("::", "."));
        let Ok(text) = crate::file_access::read_to_string(&path) else {
            out.push(Moved {
                source,
                types_of: HashSet::from([source]),
                why: "has no stored layouts".to_string(),
            });
            continue;
        };
        let (types_of, why) = read
            .entry(crate::cache::stable_hash(&[text.as_bytes()]))
            .or_insert_with(|| {
                let mut types_of = HashSet::new();
                let mut why = String::new();
                for line in text.lines() {
                    if let Some((key, theirs)) = line.split_once('\t')
                        && let Some((of, here)) = mine.get(key)
                        && here != theirs
                    {
                        types_of.insert(*of);
                        if why.is_empty() {
                            why = format!(
                                "was built with {key} laid out as `{theirs}`, the program has \
                                 `{here}`"
                            );
                        }
                    }
                }
                (types_of, why)
            });
        if !types_of.is_empty() {
            out.push(Moved {
                source,
                types_of: types_of.clone(),
                why: why.clone(),
            });
        }
    }
    out
}
