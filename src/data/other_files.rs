// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I68 — Native C99 generator: what one file of a per-file build knows of the others

//! What the files of a per-file build say of each other beyond their declarations: the forms of
//! functions they ask for (`program_asks`) and the closures they write into the function fields
//! of each other's types (`program_fills`).

use super::{Data, Type};
use std::collections::BTreeMap;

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

/// One closure written into a function field, in a program whose files are read or placed here.
#[derive(Clone, Debug)]
pub struct FieldFill {
    /// The struct or variant that declares the field, by key (`program_fills::host_key`), and the field.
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

/// What a capture holds that decides how the field's record is filled and released, wherever a
/// closure of the field is written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Holds {
    /// Something with a release of its own (`Data::type_owns_droppable_anywhere`).
    pub hook: bool,
    /// A generator (`Data::type_holds_generator`).
    pub generator: bool,
}

impl Holds {
    /// The ending that says so, in the sum and in the name of a record that stands for one of a
    /// file not read here.
    #[must_use]
    pub fn mark(self) -> String {
        let marks = [(self.hook, 'h'), (self.generator, 'g')];
        (marks.iter().filter(|(holds, _)| *holds).map(|(_, m)| *m)).collect()
    }

    /// What a value of type `tp` holds.
    #[must_use]
    pub fn of_type(data: &Data, tp: &Type) -> Holds {
        Holds {
            hook: data.type_owns_droppable_anywhere(tp),
            generator: data.type_holds_generator(tp),
        }
    }

    #[must_use]
    pub fn of_mark(mark: &str) -> Holds {
        Holds {
            hook: mark.contains('h'),
            generator: mark.contains('g'),
        }
    }

    /// What the record named `name` stands for, [`STAND_IN`] and a mark at its end.
    #[must_use]
    pub fn of_record(name: &str) -> Holds {
        match name.strip_prefix(STAND_IN) {
            Some(rest) => Self::of_mark(rest.rsplit('_').next().unwrap_or_default()),
            None => Holds::default(),
        }
    }
}

/// The name of a record that stands for a capture of a file that is not read here starts so.
pub const STAND_IN: &str = "__unread_";
