// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I68 — Native C99 generator: which closures the files of a per-file build write into a field

//! `@FR-L-Escape`, `@FR-L-CapOwn` — the closures a program writes into the function fields of
//! types that other files declare.
//!
//! Such a field holds the closure's record beside it, one record with room for what every closure
//! of the field captures, so its layout is a fact of the whole program.  Each file's header says
//! which closures the file writes into which field; the program's process adds them up
//! ([`store`]), and a library's process lays the field out from that sum for the files it does
//! not read ([`given`]).  A sum that changed gives a type another layout, and the files built with
//! the old one are built again (`program_layouts::disagreements`).

use crate::data::{Data, EXIT_SLOT, Type};
use crate::database::Stores;
use crate::headers::FileKeys;
use std::fmt::Write as _;

/// The program's sum, in the directory of its headers.
const FILLS: &str = "program.fills";

/// One closure written into a function field, in a program whose files are read or placed here.
#[derive(Clone, Debug)]
pub struct FieldFill {
    /// The struct or variant that declares the field, by key ([`host_key`]), and the field.
    pub host: String,
    pub field: String,
    pub lambda: u32,
    /// The closure's own record, and the one of the field, which the closure builds.
    pub own: u32,
    pub record: u32,
    /// The function the closure is written in.
    pub frame: u32,
    /// Each slot of the closure's own record with the slot of the field's that holds it.
    pub slots: Vec<(String, String)>,
}

/// How a slot of a closure another file writes lies in the record: all a file needs of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    /// A store, with a slot beside it for the one handed over when the frame ends.
    Exit,
    /// A store without one.
    Store,
    /// A value of this size and alignment.
    Inline(u16, u8),
}

/// A closure of a file this process does not read.
#[derive(Clone, Debug)]
pub struct Given {
    pub host: String,
    pub field: String,
    pub file: String,
    pub frame: String,
    pub slots: Vec<(String, Slot)>,
}

/// The key of struct or variant `d`: the same in every process of a build.
#[must_use]
pub fn host_key(data: &Data, files: &FileKeys, d: u32) -> String {
    let def = data.def(d);
    let file = files.of(data, def.source);
    if def.parent < data.definitions() && def.parent != d {
        format!("{file}::{}::{}", data.def(def.parent).name(), def.name())
    } else {
        format!("{file}::{}", def.name())
    }
}

fn slot_of(data: &Data, stores: &Stores, record: u32, slot: &str) -> Slot {
    let a = data.attr(record, slot);
    let held =
        matches!(data.attr_type(record, a).base(), Type::Reference(_, deps) if !deps.is_empty());
    if held {
        if data.attr(record, &format!("{slot}{EXIT_SLOT}")) == usize::MAX {
            return Slot::Store;
        }
        return Slot::Exit;
    }
    let (size, align) = stores.field_extent(data.def(record).known_type(), slot);
    Slot::Inline(size, align)
}

/// Store which closures the program writes into the fields of other files' types into `dir`.
///
/// # Errors
/// The file cannot be written.
pub fn store(dir: &str, data: &Data, stores: &Stores) -> std::io::Result<()> {
    let files = FileKeys::new(data);
    let mut text = String::new();
    for f in &data.field_fills {
        if !data.def(f.record).is_program_record() {
            continue;
        }
        let _ = write!(
            text,
            "{}\t{}\t{}\t{}",
            f.host,
            f.field,
            files.of(data, data.def(f.lambda).source),
            data.def(f.frame).name(),
        );
        for (own, slot) in &f.slots {
            let _ = match slot_of(data, stores, f.record, slot) {
                Slot::Exit => write!(text, "\t{own} x"),
                Slot::Store => write!(text, "\t{own} r"),
                Slot::Inline(size, align) => write!(text, "\t{own} {size}/{align}"),
            };
        }
        text.push('\n');
    }
    let path = format!("{dir}/{FILLS}");
    if crate::file_access::read_to_string(&path).unwrap_or_default() == text {
        return Ok(());
    }
    crate::file_access::write(&path, text)
}

fn read_slot(text: &str) -> Option<(String, Slot)> {
    let (name, how) = text.rsplit_once(' ')?;
    let slot = match how {
        "x" => Slot::Exit,
        "r" => Slot::Store,
        _ => {
            let (size, align) = how.split_once('/')?;
            Slot::Inline(size.parse().ok()?, align.parse().ok()?)
        }
    };
    Some((name.to_string(), slot))
}

/// The closures of the program whose headers lie in `dir`, in the order of the sum.
#[must_use]
pub fn given(dir: &str) -> Vec<Given> {
    crate::file_access::read_to_string(format!("{dir}/{FILLS}"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let mut part = l.split('\t');
            Some(Given {
                host: part.next()?.to_string(),
                field: part.next()?.to_string(),
                file: part.next()?.to_string(),
                frame: part.next()?.to_string(),
                slots: part.map(read_slot).collect::<Option<Vec<_>>>()?,
            })
        })
        .collect()
}
