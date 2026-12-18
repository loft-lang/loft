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
    let p = parsed(path.to_str().expect("a path"), &[]);
    let _ = crate::file_access::remove_file(&path);
    let errors = p.lexer.diagnostics().lines();
    assert!(
        p.lexer.diagnostics().level() < crate::diagnostics::Level::Error,
        "the program parses: {errors:?}"
    );
    swept_differences(&p)
}

/// `file` parsed with the standard library, `libs` its `--lib` directories.
fn parsed(file: &str, libs: &[String]) -> Parser {
    let mut p = Parser::new();
    p.lib_dirs = libs.to_vec();
    p.flag_lib_dirs = libs
        .iter()
        .map(|l| crate::file_access::plain_canonical_str(l))
        .collect();
    p.parse_dir("default", true, false).expect("the standard library");
    p.parse(file, false);
    p
}

/// Each definition of a parsed program whose signature after the header sweep differs from
/// the finished parse's.
fn swept_differences(p: &Parser) -> Vec<String> {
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

/// The `--lib` directories a corpus program names in its `@ARGS`, relative to `root`.
fn args_libs(text: &str, root: &std::path::Path) -> Vec<String> {
    let mut libs = Vec::new();
    for line in text.lines().filter_map(|l| l.trim().strip_prefix("// @ARGS:")) {
        let words: Vec<&str> = line.split_whitespace().collect();
        for w in words.windows(2).filter(|w| w[0] == "--lib") {
            libs.push(root.join(w[1]).to_string_lossy().to_string());
        }
    }
    libs
}

/// The corpus: every `tests/scripts` program, and every cell of the language suite when its
/// checkout is there (`LOFT_SUITE_DIR`, else `../loft-suite`), each with its `--lib` dirs.
fn corpus() -> Vec<(String, Vec<String>)> {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let fixtures = repo.join("tests/fixtures/libs").to_string_lossy().to_string();
    let mut out = Vec::new();
    let mut walk = |dir: &std::path::Path, root: &std::path::Path, extra: &[String]| {
        let mut todo = vec![dir.to_path_buf()];
        while let Some(d) = todo.pop() {
            let Ok(entries) = std::fs::read_dir(&d) else { continue };
            for e in entries.flatten() {
                let path = e.path();
                if path.is_dir() {
                    todo.push(path);
                } else if path.extension().is_some_and(|x| x == "loft")
                    && !path.to_string_lossy().ends_with("_lib.loft")
                {
                    let text = std::fs::read_to_string(&path).unwrap_or_default();
                    if text.contains("@EXPECT_ERROR") || text.contains("@EXPECT_FAIL") {
                        continue; // refused on purpose: its declarations are not finished
                    }
                    let mut libs = args_libs(&text, root);
                    libs.extend(extra.iter().cloned());
                    out.push((path.to_string_lossy().to_string(), libs));
                }
            }
        }
    };
    walk(&repo.join("tests/scripts"), repo, &[fixtures]);
    let suite = std::env::var("LOFT_SUITE_DIR").map_or_else(|_| repo.join("../loft-suite"), Into::into);
    if suite.join("rules").is_dir() {
        walk(&suite.join("rules"), &suite, &[]);
    }
    out.sort();
    out
}

/// `@FR-F-Order` (@PLN250 P1) — over the whole corpus, what the header sweep declares of each
/// item is what the program ends with: the plan's guard that the sweep's declarations equal
/// `headers::declaration` for every file of the suite.  A program that does not parse cleanly
/// is skipped: its declarations are not finished either.
#[test]
fn the_header_sweep_declares_what_every_corpus_program_ends_with() {
    let programs = corpus();
    let jobs = std::thread::available_parallelism().map_or(1, usize::from).min(4);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let found = std::sync::Mutex::new(Vec::new());
    let parsed_count = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..jobs {
            std::thread::Builder::new()
                .stack_size(256 << 20)
                .spawn_scoped(s, || {
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some((file, libs)) = programs.get(i) else { break };
                        let p = parsed(file, libs);
                        if p.lexer.diagnostics().level() >= crate::diagnostics::Level::Error
                            || p.swept_declarations.is_empty()
                        {
                            continue;
                        }
                        parsed_count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let diff = swept_differences(&p);
                        if !diff.is_empty() {
                            found.lock().unwrap().push(format!("{file}:\n{}", diff.join("\n")));
                        }
                    }
                })
                .expect("a worker");
        }
    });
    let found = found.into_inner().unwrap();
    let n = parsed_count.into_inner();
    assert!(n * 2 > programs.len(), "most of the corpus parses: {n} of {}", programs.len());
    assert!(found.is_empty(), "{} of {n} programs:\n{}", found.len(), found.join("\n"));
}
