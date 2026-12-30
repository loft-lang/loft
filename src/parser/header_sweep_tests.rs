// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR)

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
        .filter(|a| !a.hidden && (def.def_type != DefType::EnumValue || a.name != "enum"))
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
    parsed_on(file, libs, None)
}

/// `parsed`, with the standard library warm-loaded from `stdlib` when one is given — the
/// startup cache's path, which `loft test` takes for every file — instead of parsed again.
fn parsed_on(file: &str, libs: &[String], stdlib: Option<&str>) -> Parser {
    let mut p = Parser::new();
    p.lib_dirs = libs.to_vec();
    p.flag_lib_dirs = libs
        .iter()
        .map(|l| crate::file_access::plain_canonical_str(l))
        .collect();
    if !stdlib.is_some_and(|path| warm_stdlib(&mut p, path)) {
        p.parse_dir("default", true, false)
            .expect("the standard library");
    }
    p.parse(file, false);
    p
}

/// The standard library parsed once and written as a startup-cache bundle, for a test that
/// parses many programs on it.  `None` where the build has no bundles (no `mmap`).
#[cfg(feature = "mmap")]
fn stdlib_bundle() -> Option<String> {
    let mut p = Parser::new();
    p.parse_dir("default", true, false)
        .expect("the standard library");
    let path =
        std::env::temp_dir().join(format!("loft-header-sweep-{}.bundle", std::process::id()));
    let path = path.to_string_lossy().to_string();
    crate::ir_store::save_bundle(&p.data, &p.database, &path).ok()?;
    Some(path)
}

#[cfg(not(feature = "mmap"))]
fn stdlib_bundle() -> Option<String> {
    None
}

#[cfg(feature = "mmap")]
fn warm_stdlib(p: &mut Parser, path: &str) -> bool {
    match crate::ir_read::open_bundle_into(path, &mut p.database) {
        Ok(data) => {
            p.data = data;
            true
        }
        Err(_) => false,
    }
}

#[cfg(not(feature = "mmap"))]
fn warm_stdlib(_p: &mut Parser, _path: &str) -> bool {
    false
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
        if !declares_alike(swept, p.data.def(d)) {
            let (was, is) = (signature(swept), signature(p.data.def(d)));
            out.push(format!("swept:    {was}\nfinished: {is}"));
        }
    }
    out
}

/// Does the header sweep's declaration `swept` declare what the finished parse holds?  Its
/// own part, compared whole: the kind, every parameter by name and type, constness, the
/// return type.  What arrives after the sweep by design is not its part:
/// - which parameters and fields are written (`mut`): a fact of the bodies;
/// - a lambda's captures (`__closure`) and the routines an enum's methods dispatch through:
///   made where the body and the dispatch are built;
/// - a type the sweep met as a stub (`Unknown`), a `Rewritten` marker, a nullable record
///   lowered to its struct-enum twin and a tuple lowered to its `__tuple<…>` record — see
///   [`type_agrees`].
fn declares_alike(swept: &Definition, finished: &Definition) -> bool {
    let own = |def: &Definition| -> Vec<(String, crate::data::Type, bool)> {
        def.attributes
            .iter()
            .filter(|a| !a.hidden && (def.def_type != DefType::EnumValue || a.name != "enum"))
            .filter(|a| {
                a.name != "__closure" && !matches!(a.typedef.base(), crate::data::Type::Routine(_))
            })
            .map(|a| (a.name.clone(), a.typedef.clone(), a.constant))
            .collect()
    };
    let (was, is) = (own(swept), own(finished));
    swept.name == finished.name
        && swept.def_type == finished.def_type
        && type_agrees(swept.returned(), finished.returned())
        && was.len() == is.len()
        && was
            .iter()
            .zip(&is)
            .all(|(w, i)| w.0 == i.0 && w.2 == i.2 && type_agrees(&w.1, &i.1))
}

/// A type the sweep declared agrees with the finished one: the same shape, where a stub
/// (`Unknown`, resolved once the walk has seen every item) agrees with whatever it resolved
/// to, and a later lowering — `Rewritten`, `S?` of a record to its struct-enum, a tuple to its
/// `__tuple<…>` record — agrees with what it lowered.
fn type_agrees(was: &crate::data::Type, is: &crate::data::Type) -> bool {
    use crate::data::Type;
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

/// Every item kind, each used above its declaration: what the header sweep declares of it
/// is what the program ends with.  A call read before a lambda (`Scaled.shown`, whose function
/// stands further down) is not that lambda's answer.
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
struct Scaled { n: integer = 4, by: integer = [1, 2].map(|x| { x * $.n })[1], shown: text = scaled_name($.n) }
fn scaled_name(n: integer) -> text { "n{n}" }
DEFAULT_EXTRA = 5;
fn main() {
  b = Bag { items: [Item { kind: Small }, Item { kind: Large { w: 7 } }], tags: ["a", "bc"] };
  assert(total(b) == 5 + 1 + 7 + 2 + 7, "total {total(b)}");
  assert(label(b) == "2 items, first a", label(b));
  s = Scaled {};
  assert(s.by == 8 && s.shown == "n4", "{s}");
  assert(len(pairs(b)) == 2 && twice(4) == 8 && b.name == "bag", "the rest");
}
"#;
    let diff = differences(program);
    assert!(diff.is_empty(), "{}", diff.join("\n"));
}

/// The `--lib` directories a corpus program names in its `@ARGS`, relative to `root`.
fn args_libs(text: &str, root: &std::path::Path) -> Vec<String> {
    let mut libs = Vec::new();
    for line in text
        .lines()
        .filter_map(|l| l.trim().strip_prefix("// @ARGS:"))
    {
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
    let fixtures = repo
        .join("tests/fixtures/libs")
        .to_string_lossy()
        .to_string();
    let mut out = Vec::new();
    let mut walk = |dir: &std::path::Path, root: &std::path::Path, extra: &[String]| {
        let mut todo = vec![dir.to_path_buf()];
        while let Some(d) = todo.pop() {
            let Ok(entries) = crate::file_access::read_dir(&d) else {
                continue;
            };
            for e in entries {
                let path = std::path::PathBuf::from(e.native());
                if crate::file_access::is_dir(&e) {
                    todo.push(path);
                } else if crate::file_access::extension(&e).as_deref() == Some("loft")
                    && !path.to_string_lossy().ends_with("_lib.loft")
                {
                    let text = crate::file_access::read_to_string(&e).unwrap_or_default();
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
    let suite =
        std::env::var("LOFT_SUITE_DIR").map_or_else(|_| repo.join("../loft-suite"), Into::into);
    if crate::file_access::is_dir(suite.join("rules")) {
        walk(&suite.join("rules"), &suite, &[]);
    }
    out.sort();
    out
}

/// `@FR-F-Order` (@PLN250 P1) — over the whole corpus, what the header sweep declares of each
/// item is what the program ends with: the plan's guard that the sweep's declarations equal
/// `headers::declaration` for every file of the suite.  Only a program that declares its refusal
/// is left out ([`corpus`]); any other that does not parse fails here with its name.
#[test]
fn the_header_sweep_declares_what_every_corpus_program_ends_with() {
    let programs = corpus();
    // The corpus is thousands of programs: each warm-loads the standard library, as `loft
    // test` does, instead of parsing `default/` again.
    let stdlib = stdlib_bundle();
    let jobs = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(4);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let found = std::sync::Mutex::new(Vec::new());
    let unread = std::sync::Mutex::new(Vec::new());
    let parsed_count = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..jobs {
            std::thread::Builder::new()
                .stack_size(256 << 20)
                .spawn_scoped(s, || {
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some((file, libs)) = programs.get(i) else {
                            break;
                        };
                        let p = parsed_on(file, libs, stdlib.as_deref());
                        let entries = p.lexer.diagnostics().entries();
                        if let Some(e) = entries
                            .iter()
                            .find(|e| e.level >= crate::diagnostics::Level::Error)
                        {
                            unread
                                .lock()
                                .unwrap()
                                .push(format!("{file}: {}", e.message));
                            continue;
                        }
                        if p.swept_declarations.is_empty() {
                            unread
                                .lock()
                                .unwrap()
                                .push(format!("{file}: the sweep declared nothing"));
                            continue;
                        }
                        parsed_count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let diff = swept_differences(&p);
                        if !diff.is_empty() {
                            found
                                .lock()
                                .unwrap()
                                .push(format!("{file}:\n{}", diff.join("\n")));
                        }
                    }
                })
                .expect("a worker");
        }
    });
    if let Some(path) = &stdlib {
        let _ = crate::file_access::remove_file(path);
    }
    let found = found.into_inner().unwrap();
    let n = parsed_count.into_inner();
    let mut unread: Vec<String> = unread.into_inner().unwrap();
    unread.sort();
    assert!(
        unread.is_empty(),
        "{} of {} programs do not parse and declare no @EXPECT_ERROR, so they are not checked:\n{}",
        unread.len(),
        programs.len(),
        unread.join("\n")
    );
    assert!(n > 100, "expected many programs to parse, got {n}");
    assert!(
        found.is_empty(),
        "{} of {n} programs:\n{}",
        found.len(),
        found.join("\n")
    );
}

/// `@FR-F-Default` — a default that becomes a function is read twice, the second time from the
/// tokens of the first.  What the scanner said of its text is said once all the same.
#[test]
fn what_the_scanner_says_of_a_default_is_said_once() {
    let bundle = stdlib_bundle();
    let path = std::env::temp_dir().join(format!("loft_scan_said_{}.loft", std::process::id()));
    let hole = "Escape '\\n' is not allowed inside a {...} format expression";
    let brace = "a literal `}` in a format string";
    let mut wrong = Vec::new();
    for (item, says) in [
        (r#"fn g(a: text = "x{\n}") -> integer { 1 }"#, hole),
        (r#"fn g(a: vector<text> = ["{\n}"]) -> integer { 1 }"#, hole),
        (r#"fn g(a: text = "a" + "b}") -> integer { 1 }"#, brace),
        (
            r#"struct S { a: vector<text> = ["{\n}"], b: integer }"#,
            hole,
        ),
        (r#"struct S { b: integer, a: text = "{$.b}{\n}" }"#, hole),
        (
            r#"struct S { a: vector<text> = ["b}"], b: integer }"#,
            brace,
        ),
    ] {
        for program in [
            format!("fn main() {{ }}\n{item}"),
            format!("{item}\nfn main() {{ }}\n"),
        ] {
            crate::file_access::write(&path, &program).expect("write the program");
            let p = parsed_on(path.to_str().expect("a path"), &[], bundle.as_deref());
            let lines = p.lexer.diagnostics().lines();
            let said: Vec<&String> = lines.iter().filter(|l| l.contains(says)).collect();
            // (A line holds its place: two loose braces are two lines.)
            let places: std::collections::BTreeSet<&String> = said.iter().copied().collect();
            if said.is_empty() || places.len() != said.len() {
                wrong.push(format!("{program}\n  {lines:?}"));
            }
        }
    }
    let _ = crate::file_access::remove_file(&path);
    if let Some(bundle) = bundle {
        let _ = crate::file_access::remove_file(std::path::Path::new(&bundle));
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// loft#3218 — an item whose text stops the lexer ends the walk of the file, on the body sweep
/// as on the header sweep: each parse ends, and says why it stopped, once.
#[test]
fn an_item_the_lexer_stops_in_ends_both_sweeps() {
    let bundle = stdlib_bundle();
    let path = std::env::temp_dir().join(format!("loft_swept_stop_{}.loft", std::process::id()));
    let hole = "Escape '\\n' is not allowed inside a {...} format expression";
    let mut wrong = Vec::new();
    for (item, says) in [
        (r#"const P = "{\n}";"#, hole),
        (r#"P: text = "a{\n}b";"#, hole),
        (r#"pub const P = ["a", "{\n}"];"#, hole),
        (r#"const P = fn() -> text { "{\n}" };"#, hole),
        (r#"const P = "{\n}"; const Q = "{\n}";"#, hole),
        (r#"struct S { a: text = "{\n}", b: integer }"#, hole),
        (r#"struct S { a: integer assert(a > 0, "{\n}") }"#, hole),
        (r#"enum E { A { t: text = "{\n}" }, B }"#, hole),
        (
            r#"interface I { fn g(self: Self, a: text = "{\n}") }"#,
            hole,
        ),
        (r#"interface I { "{\n}" }"#, hole),
        (r#"fn g(a: text = "{\n}") -> integer { 1 }"#, hole),
        (r#"fn g() { x = "{\n}"; }"#, hole),
        (r#"enum E { A, "b" }"#, "Expect name in type definition"),
        (r#"use "{\n}";"#, "Syntax error: unexpected"),
        (r#"const P = "abc"#, "Expect token ;"),
        (r#"const P = "{"#, "a literal `{` in a format string"),
        ("struct S { a: integer", "Expect token }"),
        ("enum E { A, B", "Expect token }"),
        ("interface I { fn g(self: Self", "Expect token )"),
        ("fn g(a: integer", "Expect token )"),
        ("fn g() { if true {", "Expect token }"),
    ] {
        // The item last, so that an open text or brace runs to the end of the file, and first.
        for program in [
            format!("fn main() {{ }}\n{item}"),
            format!("{item}\nfn main() {{ }}\n"),
        ] {
            crate::file_access::write(&path, &program).expect("write the program");
            let p = parsed_on(path.to_str().expect("a path"), &[], bundle.as_deref());
            let lines = p.lexer.diagnostics().lines();
            let said = lines.iter().filter(|l| l.contains(says)).count();
            // Behind an open text `fn main` is part of it, and a `use` behind it is late: there
            // the message is another one.
            let elsewhere = program.ends_with("}\n") && !item.ends_with(['}', ';'])
                || program.starts_with("fn main") && item.starts_with("use");
            if lines.is_empty() || (said != 1 && !elsewhere) {
                wrong.push(format!("{program}\n  {lines:?}"));
            }
        }
    }
    let _ = crate::file_access::remove_file(&path);
    if let Some(bundle) = bundle {
        let _ = crate::file_access::remove_file(std::path::Path::new(&bundle));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
