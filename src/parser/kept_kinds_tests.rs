// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! The definitions `Data` keeps by kind, held against a scan of the whole table.

use crate::data::{Data, DefType};

/// The kept lists of enums and interface default bodies hold what a scan of the whole
/// table finds: after a parse, where a name is used ahead of its enum, after the index
/// rebuild, and after a rollback.
#[test]
fn the_kept_kinds_are_what_a_scan_finds() {
    fn scan(d: &Data) -> (Vec<u32>, Vec<u32>) {
        let all = 0..d.definitions.len() as u32;
        (
            all.clone()
                .filter(|&n| d.def_type(n) == DefType::Enum)
                .collect(),
            all.filter(|&n| d.def(n).name.starts_with(Data::IFACE_DEFAULT_PREFIX))
                .collect(),
        )
    }
    let mut p = super::Parser::new();
    p.parse_dir("default", true, false).expect("stdlib");
    let keep = p.data.definitions();
    p.parse_str(
        "struct Shape { hue: Hue }\n\
         enum Hue { Red, Green }\n\
         interface Named { fn label(self: Self) -> text { \"none\" } }\n\
         fn main() { s = Shape { hue: Green }; println(\"{s.hue}\"); }\n",
        "<kinds>",
        false,
    );
    let found = scan(&p.data);
    assert!(found.0.iter().any(|&n| n >= keep), "the program's enum");
    assert!(found.1.iter().any(|&n| n >= keep), "the program's default");
    assert_eq!(p.data.kept_kinds(), found);
    p.data.rebuild_indices();
    assert_eq!(p.data.kept_kinds(), found);
    p.data.rollback_to(keep);
    assert_eq!(p.data.kept_kinds(), scan(&p.data));
}
