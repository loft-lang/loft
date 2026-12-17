// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! `@FR-F-Order` (@PLN250 P1) — the header sweep declares what the finished parse declares.
//!
//! A per-file header (@PLN249) is written from a finished parse; the header sweep is what a
//! program reads before any body.  For the two to be one thing, every definition the header
//! sweep makes must already carry the signature its callers read: its kind, its visible
//! parameters and their types, and its return type.  What only a body can give — which
//! parameters a return borrows (its deps), the hidden buffers it takes, a default's value —
//! is left out of the comparison, as @PLN249 B5 leaves it to the header's body facts.

use super::Parser;
use crate::data::{DefType, Definition, STD_SOURCE};

/// The part of `def` a caller reads before any body: one line, so a difference names itself.
fn signature(def: &Definition) -> String {
    let params: Vec<String> = def
        .attributes
        .iter()
        // A struct-enum's unit variant gets its discriminant field from `typedef::fill_all`,
        // after pass 1, out of the enum's own declaration: in both orders alike.
        .filter(|a| !a.hidden && !(def.def_type == DefType::EnumValue && a.name == "enum"))
        .map(|a| {
            format!(
                "{}: {:?}{}{}",
                a.name,
                a.typedef.without_deps(),
                if a.mutable { " mut" } else { "" },
                if a.constant { " const" } else { "" }
            )
        })
        .collect();
    format!(
        "{} {:?} ({}) -> {:?}",
        def.name(),
        def.def_type,
        params.join(", "),
        def.returned().without_deps()
    )
}

/// Parse `program` with the standard library, and answer each definition of the program's
/// files whose signature after the header sweep differs from the finished parse's.
fn differences(program: &str) -> Vec<String> {
    let path = std::env::temp_dir().join(format!(
        "loft_header_sweep_{}_{:x}.loft",
        std::process::id(),
        program.len() * 31 + program.bytes().map(usize::from).sum::<usize>()
    ));
    crate::file_access::write(&path, program).expect("write the program");
    let mut p = Parser::new();
    p.parse_dir("default", true, false).expect("the standard library");
    p.parse(path.to_str().expect("a path"), false);
    let _ = crate::file_access::remove_file(&path);
    let errors = p.lexer.diagnostics().lines();
    assert!(
        p.lexer.diagnostics().level() < crate::diagnostics::Level::Error,
        "the program parses: {errors:?}"
    );
    assert!(
        !p.swept_declarations.is_empty(),
        "the header sweep ran (LOFT_NO_HEADER_SWEEP unset)"
    );
    let mut out = Vec::new();
    for (d, swept) in p.swept_declarations.iter().enumerate() {
        let d = d as u32;
        if swept.source == STD_SOURCE || matches!(swept.def_type, DefType::Unknown) {
            continue;
        }
        let (was, is) = (signature(swept), signature(p.data.def(d)));
        if was != is {
            out.push(format!("swept:    {was}\nfinished: {is}"));
        }
    }
    out
}

/// Every item kind, each used above its declaration: what the header sweep declares of it
/// is what the program ends with.
#[test]
fn the_header_sweep_declares_every_signature_the_parse_ends_with() {
    let program = r#"
fn total(b: Bag, extra: integer = DEFAULT_EXTRA) -> integer {
  t = extra;
  for i in b.items { t += weight(i); }
  t + len(b.tags) + weight(pick(b, 1))
}
fn weight(i: Item) -> integer { match i.kind { Small => 1, Large { w } => w } }
fn pick(b: Bag, k: integer) -> Item { b.items[k] ?? Item { kind: Small } }
fn label(b: Bag) -> text { "{len(b.items)} items, first {b.tags[0] ?? "none"}" }
fn pairs(b: Bag) -> vector<(integer, text)> { [for t in b.tags { (len(t), t) }] }
fn apply(f: fn(integer) -> integer, x: integer) -> integer { f(x) }
fn twice(x: integer) -> integer { apply(|v| { v * 2 }, x) }
struct Bag { items: vector<Item>, tags: vector<text>, name: text = label_default() }
struct Item { kind: Kind }
enum Kind { Small, Large { w: integer } }
fn label_default() -> text { "bag" }
DEFAULT_EXTRA = 5;
fn main() {
  b = Bag { items: [Item { kind: Small }, Item { kind: Large { w: 7 } }], tags: ["a", "bc"] };
  assert(total(b) == 5 + 1 + 7 + 2 + 7, "total {total(b)}");
  assert(label(b) == "2 items, first a", label(b));
  assert(len(pairs(b)) == 2 && twice(4) == 8 && b.name == "bag", "the rest");
}
"#;
    let diff = differences(program);
    assert!(diff.is_empty(), "{}", diff.join("\n"));
}
