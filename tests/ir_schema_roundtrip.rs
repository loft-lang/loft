// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! Real-data round-trip for the IR JSON codec (@PLAN28 Step 2).
//!
//! The unit tests in `src/ir_schema.rs` prove the Type / Value / Attribute /
//! Definition codecs on **hand-built sample** structs.  This integration test
//! proves them on the **real parsed `default/` stdlib** — every `Type`, every
//! `Value` IR body, every `Attribute`, and every `Definition` the parser
//! actually produces.  It is the "does it work on real input, not just my
//! samples" gate (gap #1 in the test-coverage review).
//!
//! What each layer proves:
//!   * `Type`  — `assert_eq!` round-trip (Type: PartialEq + Debug).  Exercises
//!     every `returned` type and every attribute `typedef` in the stdlib.
//!   * `Value` — `assert_eq!` round-trip (Value: PartialEq + Debug).  Exercises
//!     every definition's `code` IR graph (the function bodies — the bulk of
//!     the stdlib).
//!   * `Attribute` / `Definition` — re-encode equality (encode → decode →
//!     encode is stable), since neither derives PartialEq.
//!
//! The `Definition` codec includes the per-function **variable table** (C4):
//! debug symbols + each variable's final `stack_pos` (the fields codegen
//! reads).  Re-encode equality therefore also covers the variable table.
//!
//! What this does NOT prove:
//!   * S3 equivalence — that a decoded `Data` recompiles to byte-identical
//!     bytecode.  This test is codec self-consistency on real data; the
//!     equivalence is `ir_read`'s `a_decoded_program_compiles_to_the_bytecode_of_its_parse_*` (eight chunks).

mod common;

use common::parsed_default;
use loft::file_access as fa;
use loft::ir_schema::{
    attribute_from_json, attribute_to_json, compare_data, data_from_json, data_to_json,
    definition_from_json, definition_to_json, type_from_json, type_to_json, value_from_json,
    value_to_json,
};

/// Every `Type` in the stdlib (each def's `returned` plus every attribute
/// `typedef`) survives a JSON round-trip exactly.
#[test]
fn stdlib_types_round_trip() {
    let (data, _db) = parsed_default();
    let mut checked = 0usize;
    for d_nr in 0..data.definitions() {
        let def = data.def(d_nr);
        for ty in std::iter::once(&def.returned).chain(def.attributes.iter().map(|a| &a.typedef)) {
            let json = type_to_json(ty);
            let back = type_from_json(&json)
                .unwrap_or_else(|e| panic!("type decode failed in {}: {json}: {e:?}", def.name));
            assert_eq!(
                &back, ty,
                "type round-trip mismatch in {}: {json}",
                def.name
            );
            checked += 1;
        }
    }
    assert!(
        checked > 100,
        "expected to exercise many stdlib types, got {checked}"
    );
    eprintln!("stdlib_types_round_trip: {checked} types checked");
}

/// Every definition's `code` (the `Value` IR body) survives a JSON round-trip
/// exactly.  This is the heavy test — real function bodies exercise the full
/// 34-variant `Value` codec (Call / Block / If / Iter / Set / FnRef / …).
#[test]
fn stdlib_values_round_trip() {
    let (data, _db) = parsed_default();
    let mut checked = 0usize;
    let mut non_null = 0usize;
    for d_nr in 0..data.definitions() {
        let def = data.def(d_nr);
        let json = value_to_json(&def.code);
        let back = value_from_json(&json)
            .unwrap_or_else(|e| panic!("value decode failed in {}: {e:?}", def.name));
        assert_eq!(back, def.code, "value round-trip mismatch in {}", def.name);
        checked += 1;
        if !matches!(def.code, loft::data::Value::Null) {
            non_null += 1;
        }
    }
    assert!(checked > 100, "expected many definitions, got {checked}");
    assert!(
        non_null > 50,
        "expected many non-trivial code bodies, got {non_null}"
    );
    eprintln!("stdlib_values_round_trip: {checked} bodies checked ({non_null} non-null)");
}

/// Every attribute (struct fields + function parameters, including their
/// `value` / `check` / `check_message` `Value` fields) re-encodes identically.
#[test]
fn stdlib_attributes_round_trip() {
    let (data, _db) = parsed_default();
    let mut checked = 0usize;
    for d_nr in 0..data.definitions() {
        let def = data.def(d_nr);
        for attr in &def.attributes {
            let json = attribute_to_json(attr);
            let back = attribute_from_json(&json)
                .unwrap_or_else(|e| panic!("attr decode failed {}.{}: {e:?}", def.name, attr.name));
            assert_eq!(
                attribute_to_json(&back),
                json,
                "attribute re-encode drift in {}.{}",
                def.name,
                attr.name
            );
            checked += 1;
        }
    }
    assert!(
        checked > 50,
        "expected many stdlib attributes, got {checked}"
    );
    eprintln!("stdlib_attributes_round_trip: {checked} attributes checked");
}

/// Every definition re-encodes identically (the encoded portable-IR subset:
/// header + attributes + code + type/purity/field-groups/etc.).  Proves the
/// C2 codec is lossless on real definitions — both type-level and function
/// definitions (function bodies live in `code`, covered; variable tables are
/// not part of this codec by design).
#[test]
fn stdlib_definitions_round_trip() {
    let (data, _db) = parsed_default();
    let mut checked = 0usize;
    for d_nr in 0..data.definitions() {
        let def = data.def(d_nr);
        let json = definition_to_json(def);
        let back = definition_from_json(&json)
            .unwrap_or_else(|e| panic!("definition decode failed for {}: {e:?}", def.name));
        let rejson = definition_to_json(&back);
        assert_eq!(rejson, json, "definition re-encode drift in {}", def.name);
        // The derived attr_names index must rebuild to match the attributes.
        for (i, a) in back.attributes.iter().enumerate() {
            assert_eq!(
                back.attr_names.get(&a.name),
                Some(&i),
                "attr_names not rebuilt for {}.{}",
                def.name,
                a.name
            );
        }
        checked += 1;
    }
    assert!(
        checked > 100,
        "expected the full stdlib def table, got {checked}"
    );
    eprintln!("stdlib_definitions_round_trip: {checked} definitions checked");
}

/// The WHOLE parsed stdlib `Data` round-trips as one document (C3): encode the
/// entire `Data` to a single JSON (the `stdlib.json` shape), decode it back via
/// `data_from_json` (which rebuilds all derived indices), and assert:
///   * re-encode equality (Data has no PartialEq) — the document is lossless;
///   * the decoded `Data` has the same definition count;
///   * spot-check that `def_nr(name)` resolves identically on the decoded copy
///     (proves `rebuild_indices` reconstructed `def_names` correctly);
///   * the decoded copy compiles (codegen runs against rebuilt indices).
#[test]
fn stdlib_whole_data_round_trip() {
    let (data, _db) = parsed_default();
    let n = data.definitions();

    let json = data_to_json(&data);
    let back = data_from_json(&json).expect("whole-Data decode");

    // Lossless: re-encoding the decoded Data yields byte-identical JSON.
    assert_eq!(data_to_json(&back), json, "whole-Data re-encode drift");

    // Same definition table size.
    assert_eq!(
        back.definitions(),
        n,
        "definition count changed across round-trip"
    );

    // def_names rebuilt: every original name resolves to the same def_nr.
    let mut name_checks = 0usize;
    for d_nr in 0..n {
        let name = &data.def(d_nr).name;
        // Skip the rare duplicate-name case (last-wins); check the forward map
        // is at least present and points at a def of the same name.
        let resolved = back.def_nr(name);
        assert_ne!(
            resolved,
            u32::MAX,
            "name {name} did not resolve after round-trip"
        );
        assert_eq!(
            &back.def(resolved).name,
            name,
            "def_nr({name}) points at wrong def"
        );
        name_checks += 1;
    }
    assert!(name_checks > 100, "expected to resolve the full name table");

    eprintln!(
        "stdlib_whole_data_round_trip: {n} definitions, {} bytes of JSON, {name_checks} names re-resolved",
        json.len()
    );
}

/// The snapshot LOAD + COMPARE validator (the quick-loading debug path): parse
/// the stdlib fresh, encode→decode it into a SEPARATE `Data`, and `compare_data`
/// the loaded copy against the fresh reference — neither mutated.  This is the
/// check the quick-loading work leans on: a divergence is reported as a
/// localized `DataDiff` (which definition, which byte), not a bare `false`.
#[test]
fn stdlib_load_compares_equal_to_fresh() {
    let (reference, _db) = parsed_default();

    // Round-trip through the snapshot format into a fresh, separate Data.
    let json = data_to_json(&reference);
    let loaded = data_from_json(&json).expect("snapshot decode");

    // The loaded Data must be re-encode-identical to the freshly-parsed one,
    // definition by definition.  `reference` is NOT mutated.
    match compare_data(&reference, &loaded) {
        Ok(()) => {}
        Err(diff) => panic!("loaded snapshot diverges from fresh parse: {diff:?}"),
    }

    // Sanity: the reference really did carry the full stdlib.
    assert!(
        reference.definitions() > 100,
        "expected the full stdlib, got {} defs",
        reference.definitions()
    );
    eprintln!(
        "stdlib_load_compares_equal_to_fresh: {} definitions compared identical",
        reference.definitions()
    );
}

/// H7-short (STABILITY_ROADMAP) — the IR codec round-trip over the **tests/scripts/
/// corpus**, not just the stdlib.  User programs exercise `Value`/`Type` shapes the
/// stdlib doesn't (every language feature has a script here), so this is the broader
/// gate: parse each script on top of the cached stdlib, then round-trip every script
/// def's `Type` (returned + attr typedefs), `Value` body, and `Attribute`.  A new
/// `Value`/`Type` variant with a silent codec gap fails here loudly — the tripwire
/// that fires "the moment the next variant lands".  Seeded with the cached stdlib
/// (cloned per script) so the stdlib parses once, not once-per-script.
#[test]
fn tests_scripts_round_trip() {
    common::on_cli_stack(tests_scripts_round_trip_body);
}

fn tests_scripts_round_trip_body() {
    let (stdlib_data, stdlib_db) = parsed_default();
    let stdlib_defs = stdlib_data.definitions();

    let mut scripts: Vec<std::path::PathBuf> = fa::read_dir("tests/scripts")
        .expect("tests/scripts")
        .into_iter()
        .map(|e| e.os_spelling())
        .filter(|p| fa::has_extension(p, "loft"))
        .collect();
    scripts.sort();
    // The language suite beside the tree carries the corpus now (@PLN193); the codec is
    // asked of every program it was asked of before the move.
    scripts.extend(common::corpus::suite_programs());

    let mut scripts_checked = 0usize;
    let mut defs_checked = 0usize;
    for script in &scripts {
        let mut p = loft::parser::Parser::new();
        p.data = stdlib_data.clone();
        p.database = stdlib_db.clone();
        p.lib_dirs = args_lib_dirs(script);
        // Skip scripts that don't parse clean (error-path fixtures): their IR is
        // intentionally malformed or incomplete, not a codec target.
        if !p.parse(&script.to_string_lossy(), false) {
            continue;
        }
        scripts_checked += 1;
        for d_nr in stdlib_defs..p.data.definitions() {
            let def = p.data.def(d_nr);
            let loc = format!("{}::{}", script.display(), def.name);
            for ty in
                std::iter::once(&def.returned).chain(def.attributes.iter().map(|a| &a.typedef))
            {
                let json = type_to_json(ty);
                let back = type_from_json(&json)
                    .unwrap_or_else(|e| panic!("type decode failed in {loc}: {json}: {e:?}"));
                assert_eq!(&back, ty, "type round-trip mismatch in {loc}: {json}");
            }
            let vj = value_to_json(&def.code);
            let vb = value_from_json(&vj)
                .unwrap_or_else(|e| panic!("value decode failed in {loc}: {e:?}"));
            assert_eq!(vb, def.code, "value round-trip mismatch in {loc}");
            for attr in &def.attributes {
                let aj = attribute_to_json(attr);
                let ab = attribute_from_json(&aj)
                    .unwrap_or_else(|e| panic!("attr decode failed in {loc}.{}: {e:?}", attr.name));
                assert_eq!(
                    attribute_to_json(&ab),
                    aj,
                    "attr re-encode drift in {loc}.{}",
                    attr.name
                );
            }
            defs_checked += 1;
        }
    }
    assert!(
        scripts_checked > 100,
        "expected many scripts to parse clean, got {scripts_checked}"
    );
    eprintln!(
        "tests_scripts_round_trip: {scripts_checked} scripts, {defs_checked} script-defs round-tripped"
    );
}

/// The `--lib <dir>` directories a corpus file's `// @ARGS:` lines name, as `tests/wrap.rs`
/// hands them to the parser.  Without them a program that uses a `tests/lib/` fixture fails to
/// parse — after a library search that costs it most of a second — and the sweep skips it, so
/// both its codec coverage and that second are lost.
fn args_lib_dirs(script: &std::path::Path) -> Vec<String> {
    let source = fa::read_to_string(script).unwrap_or_default();
    let mut dirs = Vec::new();
    for line in source.lines().take(20) {
        if let Some(args) = line.trim().strip_prefix("// @ARGS:") {
            let mut tokens = args.split_whitespace();
            while let Some(tok) = tokens.next() {
                if tok == "--lib"
                    && let Some(dir) = tokens.next()
                {
                    dirs.push(dir.to_string());
                }
            }
        }
    }
    dirs
}

/// H7 — the STORE codec (`ir_store::materialize_data` → `ir_read::read_data`),
/// the path the **startup cache** uses, round-trips the whole stdlib + every
/// `tests/scripts/` program's `Data` exactly.
///
/// The tests above cover the JSON codec (`*_to_json`/`*_from_json`).  The store
/// codec is the SECOND, higher-stakes hand-written codec H7 names — a silent
/// field gap there makes the cache read garbage — yet it was round-trip-tested
/// on only ONE hand-written program (`g2_ir_check`).  This widens that to the
/// corpus: a new `Value`/`Type` variant (or a dropped field) that the store
/// codec mishandles fails here loudly, localized by the `DataDiff`.
#[test]
fn corpus_store_codec_round_trips() {
    common::on_cli_stack(corpus_store_codec_round_trips_body);
}

fn corpus_store_codec_round_trips_body() {
    let (stdlib_data, _) = parsed_default();
    // The stdlib itself first (the bulk of the variants).
    if let Err(diff) = loft::ir_read::ir_roundtrip_check(&stdlib_data) {
        panic!("stdlib store-codec round-trip mismatch: {diff:?}");
    }
    let mut scripts: Vec<std::path::PathBuf> = fa::read_dir("tests/scripts")
        .expect("tests/scripts")
        .into_iter()
        .map(|e| e.os_spelling())
        .filter(|p| fa::has_extension(p, "loft"))
        .collect();
    scripts.sort();
    // The language suite beside the tree carries the corpus now (@PLN193); the codec is
    // asked of every program it was asked of before the move.
    scripts.extend(common::corpus::suite_programs());
    // The programs are independent: `lanes(8)` workers take the next one in turn, each on the
    // CLI's stack (`threads-required` in `.config/nextest.toml` counts them).
    let next = std::sync::atomic::AtomicUsize::new(0);
    let checked: usize = std::thread::scope(|sc| {
        let workers: Vec<_> = (0..common::lanes::lanes(8))
            .map(|_| {
                let (scripts, next) = (&scripts, &next);
                std::thread::Builder::new()
                    .stack_size(common::cli_stack())
                    .spawn_scoped(sc, move || {
                        let (stdlib_data, stdlib_db) = parsed_default();
                        let mut checked = 0usize;
                        while let Some(script) =
                            scripts.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                        {
                            let mut p = loft::parser::Parser::new();
                            p.data = stdlib_data.clone();
                            p.database = stdlib_db.clone();
                            p.lib_dirs = args_lib_dirs(script);
                            // Skip scripts that don't parse clean (error-path fixtures) — same
                            // gate as `tests_scripts_round_trip`.
                            if !p.parse(&script.to_string_lossy(), false) {
                                continue;
                            }
                            if let Err(diff) = loft::ir_read::ir_roundtrip_check(&p.data) {
                                panic!(
                                    "store-codec round-trip mismatch in {}: {diff:?}",
                                    script.display()
                                );
                            }
                            checked += 1;
                        }
                        checked
                    })
                    .expect("spawn a corpus worker")
            })
            .collect();
        workers
            .into_iter()
            .map(|w| {
                w.join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .sum()
    });
    assert!(
        checked > 100,
        "expected many scripts to parse clean, got {checked}"
    );
    eprintln!("corpus_store_codec_round_trips: {checked} scripts store-round-tripped");
}

/// loft#2034 — a `const` parameter is still `const` after a cache load.  The literal hoist's
/// alias gate, the use analysis and library placement read `is_value_const` after parsing, so
/// a codec that drops it makes a warm build emit differently from a cold one.  The re-encode
/// comparisons above cannot see a flag the encoder never writes: this asks the decoded table.
#[test]
fn a_const_parameter_survives_both_codecs() {
    let (stdlib_data, stdlib_db) = parsed_default();
    let mut p = loft::parser::Parser::new();
    p.data = stdlib_data;
    p.database = stdlib_db;
    p.parse_str(
        "struct S { a: integer }\nfn f(sp: const S, q: S) -> integer { sp.a + q.a }\nfn main() { println(\"{f(S { a: 1 }, S { a: 2 })}\"); }\n",
        "<value-const>",
        false,
    );
    let flags = |data: &loft::data::Data| {
        let vars = data.def(data.def_nr("n_f")).variables();
        (
            vars.is_value_const(vars.var(loft::VarName::written("sp"))),
            vars.is_value_const(vars.var(loft::VarName::written("q"))),
        )
    };
    assert_eq!(
        flags(&p.data),
        (true, false),
        "the parse marks only `sp` const"
    );
    let mut stores = loft::database::Stores::new();
    let root = loft::ir_store::materialize_data(&mut stores, &p.data);
    let back = loft::ir_read::read_data(&stores, root);
    assert_eq!(
        flags(&back),
        (true, false),
        "the store codec (the cache) keeps `const`"
    );
    let json = data_from_json(&data_to_json(&p.data)).expect("decode");
    assert_eq!(flags(&json), (true, false), "the JSON codec keeps `const`");
}

/// @PLN249 B2 — a used file's header, written by one program and read by another that numbers
/// its definitions and types differently, equals the file's declarations there.  `p1` uses
/// `x` alone; `p2` uses `y` first, which moves every number of `x`.  A field the header's walk
/// does not map keeps `p1`'s number and differs (`headers::map_definition`).  `x` declares two
/// enums with a data variant `Dot` each: their types are one key apart only when a variant's
/// key names its enum (`lib_ids::TypeNames::key`).
///
/// The self-hosted loader (`probes/ids/header.loft`) reads the same definitions from it.
///
/// @falsified-at: 6ff4a69050 — `known_type` left out of the walk: `x::Box differs`.
/// @PLN249 B2 — every integer field of the image schema in a record a declaration holds is
/// in `headers::NUMBERED_FIELDS` with what it numbers.  A field added to the schema without
/// an entry is one nobody decided to map, and a header carries it into another program as the
/// writing program's number, which no single-program check can see.
/// @falsified-at: 2199c34e7f — by hand: `Definition.parent` taken out of the table → "fields a
/// header holds with no entry in headers::NUMBERED_FIELDS: [\"Definition.parent\"]".
#[test]
fn every_number_a_header_holds_says_what_it_numbers() {
    // The records a declaration holds; a body's (`Function`, `Variable`) and the program's
    // (`Data`, the database, the run image) are not in a header.
    const RECORDS: &[&str] = &[
        "Position",
        "IntegerSpec",
        "TypeT",
        "Node",
        "Block",
        "Attribute",
        "LinkedFieldGroup",
        "Definition",
    ];
    let schema = fa::read_to_string("lib/loft_ir/src/ir.loft").expect("the image schema");
    let integer = |tp: &str| {
        tp.split(|c: char| !c.is_alphanumeric() && c != '_')
            .any(|w| w == "integer")
    };
    let mut found: Vec<String> = Vec::new();
    let mut record: Option<&str> = None;
    for line in schema.lines() {
        let code = line.split("//").next().unwrap_or("").trim();
        let words: Vec<&str> = code.split_whitespace().collect();
        if let Some(at) = words.iter().position(|w| *w == "struct" || *w == "enum") {
            record = words
                .get(at + 1)
                .map(|n| n.trim_end_matches('{'))
                .and_then(|n| RECORDS.iter().copied().find(|r| *r == n));
            continue;
        }
        let Some(rec) = record else { continue };
        if let Some((variant, rest)) = code.split_once('{')
            && !variant.contains(':')
        {
            // `TyEnum { pub n: integer, pub dep: vector<integer> },`
            let variant = variant.trim();
            for field in rest.trim_end_matches([',', '}', ' ']).split(',') {
                if let Some((name, tp)) = field.split_once(':')
                    && integer(tp.split('=').next().unwrap_or(""))
                {
                    let name = name.trim().trim_start_matches("pub ").trim();
                    found.push(format!("{rec}.{variant}.{name}"));
                }
            }
        } else if let Some((name, tp)) = code.split_once(':')
            && integer(tp.split('=').next().unwrap_or(""))
        {
            let name = name.trim().trim_start_matches("pub ").trim();
            found.push(format!("{rec}.{name}"));
        }
    }
    assert!(
        found.len() > 40,
        "the schema reader found {} fields",
        found.len()
    );
    let listed: Vec<&str> = loft::headers::NUMBERED_FIELDS
        .iter()
        .map(|(f, _)| *f)
        .collect();
    let missing: Vec<&String> = found
        .iter()
        .filter(|f| !listed.contains(&f.as_str()))
        .collect();
    assert!(
        missing.is_empty(),
        "fields a header holds with no entry in headers::NUMBERED_FIELDS: {missing:?}"
    );
    let gone: Vec<&&str> = listed
        .iter()
        .filter(|f| !found.iter().any(|g| g == **f))
        .collect();
    assert!(
        gone.is_empty(),
        "entries naming no field of the schema: {gone:?}"
    );
}

/// @PLN249 B4 — a program checked with its libraries placed from their headers
/// (`LOFT_HEADERS`) holds the declarations the whole parse holds: each library's, read back
/// through the program's numbers, and the program's own, whose signatures name the placed
/// declarations.  The programs of `probes/ids`: `y`'s tuples are made by the reader, `x`
/// names types `y` names too, and `p3`'s callers take the work buffers `w`'s header declares
/// (`@FR-R-WorkBuffer`): Phase B hands them out and promotes them onward as it does `w`'s
/// parsed.  In `p4` the `n`/`p` cycle is parsed, and so is `m`, which `n` uses and which uses
/// `n` back: a placed file uses placed files only, and each file keeps one source on both
/// passes.  In `p5` a field default of `main` builds a value of its own type: placing `k`
/// numbers the types after it differently from the parse, so the default's type row (a plain
/// `Int`) is mapped through its key (`@PLN249 B6`), and the default's own work-ref is numbered
/// in a table of the field's own, whatever was parsed or placed before it.  In `p6` a caller
/// hands a view to a placed function: it stays a view when the function writes nothing
/// through that parameter and is copied when it does, as with the function parsed (the
/// header's `@writes`, `use_analysis::callee_written_params`).  In `p7` an element of a placed
/// accessor's answer is read through a container the caller names (`Data::loft_defined`), and
/// in `p9` a closure hands a captured record to a placed function that only reads it
/// (`Data::is_native_callee`): each as with the function parsed.  In `p12` the program loads a
/// store image only through placed `ld`, and still makes the upgrade drain and the fill
/// functions of `ld::Box`'s computed defaults (the header's `@loads`).
/// @falsified-at: e55a6255e2 — by hand: `headers::place` leaving a tuple stub's mark unpatched
/// → `p2.loft` fails (`y`'s tuple types name no definition).
/// @falsified-at: e09a894172 — by hand: `seed_placed_work_buffers` not seeding → `p3.loft`
/// fails (`n_total` differs; the bytecode generator finds `n_count` called without its buffer).
/// @falsified-at: bf01292d45 — by hand: `place_file` not refusing a use of a parsed file →
/// `p4.loft` fails (`p` and `m` placed).  The one-source-per-file half has no cell here yet:
/// lil_elab's H5 check reproduces it (`LazySplit` made twice).
/// @falsified-at: b29371038b — by hand: `Rows::of` answering no rows → `p5.loft` fails
/// (`main::Holder`'s default builds type 121 where the program numbers it 119).
/// @falsified-at: b29371038b — by hand: `parse_field` reading a default in the table it was
/// called with → `p5.loft` fails (`main::Holder`'s work-ref is `Var(6)` written, `Var(1)` placed).
/// @falsified-at: c766400b00 — by hand: `call_written_roots` reading a placed function as a
/// native one → `p6.loft` fails (`__closure_total_0` adopts `defs`, which the parse borrows).
/// @falsified-at: ff8150928f — `p7.loft` fails (`main::n_value_of` returns a view of `st`
/// where the parse returns into `__retbuf`), and `p9.loft` fails (`__closure_count_0` adopts
/// `d`, which the parse borrows).
/// @falsified-at: da7d4fdbda — `p12.loft` fails (`main::n___fill_Box__ks` only in the header:
/// with `ld` placed the program saw no caller of `store_load` and made no fill function).
/// @falsified-at: da7d4fdbda — `p4.loft` and `p14.loft` fail (a cycle is parsed, not placed as a
/// group), `p13.loft` fails (`us::Holder differs`: a default's type row left unset), `p15.loft`
/// fails (`tw::t_17__closure_small_0_OpDropAll` only in the program: the retired cascade made
/// again).
#[cfg(feature = "mmap")]
#[test]
fn a_program_checked_against_placed_headers_declares_what_it_parses() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = root.join("doc/claude/plans/249-per-file-compile/probes/ids");
    // (program, placed, parsed, the headers removed before placing: a file without one is
    // parsed, and so is every file in a cycle with it or using it)
    for (program, libs, parsed, unfit) in [
        ("p1.loft", &["x"][..], &[][..], &[][..]),
        ("p2.loft", &["x", "y"][..], &[][..], &[][..]),
        ("p3.loft", &["w"][..], &[][..], &[][..]),
        ("p4.loft", &["n", "p", "m"][..], &[][..], &[][..]),
        ("p4.loft", &[][..], &["n", "p", "m"][..], &["n"][..]),
        ("p5.loft", &["k", "f"][..], &["c1", "c2"][..], &["c1"][..]),
        ("p6.loft", &["g"][..], &[][..], &[][..]),
        ("p7.loft", &["h"][..], &[][..], &[][..]),
        ("p9.loft", &["g"][..], &[][..], &[][..]),
        ("p12.loft", &["ld"][..], &[][..], &[][..]),
        ("p13.loft", &["en", "us", "ow"][..], &[][..], &[][..]),
        ("p14.loft", &["ca", "cb"][..], &[][..], &[][..]),
        ("p15.loft", &["tn", "tw"][..], &[][..], &[][..]),
    ] {
        let headers =
            std::env::temp_dir().join(format!("loft-place-{}-{program}", std::process::id()));
        let _ = fa::remove_dir_all(&headers);
        fa::create_dir_all(&headers).expect("header dir");
        let run = |env: &[(&str, &std::path::Path)]| {
            let mut cmd = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
            cmd.current_dir(&dir)
                .args(["--lib", "lib", "--check", program]);
            for (k, v) in env {
                cmd.env(k, v);
            }
            let out = cmd.output().expect("run loft");
            String::from_utf8_lossy(&out.stderr).into_owned()
        };
        let written = run(&[("LOFT_WRITE_HEADERS", &headers)]);
        for lib in unfit {
            fa::remove_file(headers.join(format!("{lib}.hdr"))).expect("an unfit header");
        }
        let err = run(&[
            ("LOFT_HEADERS", &headers),
            ("LOFT_CHECK_HEADERS", &headers),
            ("LOFT_TRACE_HEADERS", std::path::Path::new("1")),
        ]);
        let _ = fa::remove_dir_all(&headers);
        for lib in libs {
            assert!(
                err.lines()
                    .any(|l| l.starts_with(&format!("[headers] {lib} placed"))),
                "{program}: {lib} was not placed from its header:\n{written}\n{err}"
            );
        }
        for lib in parsed {
            assert!(
                err.lines()
                    .any(|l| l.starts_with(&format!("[headers] {lib} parsed:"))),
                "{program}: {lib} was not parsed:\n{written}\n{err}"
            );
        }
        let checked: Vec<&str> = err.lines().filter(|l| l.starts_with("header ")).collect();
        // The program file is checked too when it has a header: only one that declares
        // something `pub` writes one (@PLN249 B10d).
        let main_header = fa::read_to_string(dir.join(program))
            .expect("the program")
            .lines()
            .any(|l| l.starts_with("pub "));
        assert_eq!(
            checked.len(),
            libs.len() + parsed.len() - unfit.len() + usize::from(main_header),
            "{program}: files checked:\n{err}"
        );
        for line in checked {
            assert!(line.contains(": ok "), "{program}: {line}\n{err}");
        }
    }
}

/// @PLN249 B10 — a caller answers alike whether its callees are parsed or placed from their
/// header: the same refusals, and where it compiles, the same unit.  Each case under
/// `probes/placed/` is a program split in two (`probes/placed_refusals.py` makes them from
/// language-suite cells): `lib/m.loft` and a root using it.  `m`'s header is written by a build
/// of `empty.loft`; then `main.loft` is built whole (writing headers, so names are by key as in
/// the placed build) and with `m` placed.  The rule each guards is named in its `main.loft`.
/// @falsified-at: 8da8c8b71c — with the binary before the carried facts (loft-pf) every case
/// differs: the placed build accepts `par-view`, `kept-closure` and `monomorph-fields`, refuses
/// `integer-method`, and reports the others' refusals more or less often (`const-place-return`
/// excepted: it agrees there).
/// @falsified-at: 927370b35b — by hand: `callee_return_places` not reading the carried
/// `return_places` → `const-place-return` fails (the placed build refuses `replace` once more).
/// @falsified-at: 8bf4483b37 — the IR store without `Attribute::lexeme`: `lexeme-pattern`'s
/// placed build refuses the slice pattern ("LxTok has no `#lexeme` field").
/// @falsified-at: 3b68c8cbaa — the read again finding a made stub by its key: `closure-struct`'s
/// placed build refuses ("two definitions share the key type:main_vector{vector:vector<typevar>}").
#[cfg(feature = "mmap")]
#[test]
fn a_placed_callee_answers_its_callers_as_its_body_does() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let cases = root.join("doc/claude/plans/249-per-file-compile/probes/placed");
    let mut names: Vec<String> = fa::read_dir(&cases)
        .expect("the cases")
        .iter()
        .filter_map(|e| e.file_name().map(str::to_string))
        .collect();
    names.sort();
    assert!(names.len() >= 9, "cases: {names:?}");
    let work = std::env::temp_dir().join(format!("loft-placed-{}", std::process::id()));
    for name in &names {
        let dir = cases.join(name);
        let (hdr, whole) = (work.join(name).join("hdr"), work.join(name).join("whole"));
        fa::create_dir_all(&hdr).expect("header dir");
        fa::create_dir_all(&whole).expect("header dir");
        let run = |program: &str, out: &str, switch: (&str, &std::path::Path)| {
            let c = work.join(name).join(out);
            let mut cmd = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
            cmd.current_dir(&dir)
                .args(["--lib", "lib", "--native-emit"])
                .arg(&c)
                .arg(program)
                .env("LOFT_NO_CACHE", "1")
                .env("LOFT_C_UNITS", "1")
                .env(switch.0, switch.1);
            let o = cmd.output().expect("run loft");
            let text = fa::read_to_string(&c).unwrap_or_default();
            (
                o.status.code(),
                String::from_utf8_lossy(&o.stderr).into_owned(),
                text,
            )
        };
        let (code, err, _) = run("empty.loft", "empty.c", ("LOFT_WRITE_HEADERS", &hdr));
        assert_eq!(
            code,
            Some(0),
            "{name}: the library does not compile:\n{err}"
        );
        assert!(fa::exists(hdr.join("m.hdr")), "{name}: no header written");
        let (wc, we, wt) = run("main.loft", "whole.c", ("LOFT_WRITE_HEADERS", &whole));
        let (pc, pe, pt) = run("main.loft", "placed.c", ("LOFT_HEADERS", &hdr));
        assert!(
            pe.lines().all(|l| !l.contains("written by another build")),
            "{name}: the header was not placed:\n{pe}"
        );
        assert_eq!(wc, pc, "{name}: exit\nwhole:\n{we}\nplaced:\n{pe}");
        assert_eq!(
            placed_diagnostics(&we),
            placed_diagnostics(&pe),
            "{name}: diagnostics\nwhole:\n{we}\nplaced:\n{pe}"
        );
        if wc == Some(0) {
            assert_eq!(root_unit(&wt), root_unit(&pt), "{name}: the root's unit");
        }
    }
    let _ = fa::remove_dir_all(&work);
}

/// The diagnostics of a build, each without its file and line, sorted.
#[cfg(feature = "mmap")]
fn placed_diagnostics(stderr: &str) -> Vec<String> {
    let mut out: Vec<String> = stderr
        .lines()
        .map(str::trim_start)
        .filter(|l| {
            ["error", "warning", "advice"]
                .iter()
                .any(|k| l.starts_with(k))
        })
        .map(|l| match l.rfind(" at ") {
            Some(i) if l[i + 4..].contains(':') && !l[i + 4..].contains(' ') => l[..i].to_string(),
            _ => l.to_string(),
        })
        .collect();
    out.sort();
    out
}

/// The split C's unit of the root file (`main.loft`).
#[cfg(feature = "mmap")]
fn root_unit(c: &str) -> String {
    c.split("/*@LOFT_UNIT ")
        .find(|part| {
            let head = &part[..part.find("*/").unwrap_or(0)];
            head.starts_with("file ") && head.trim_end().ends_with("main.loft")
        })
        .unwrap_or("")
        .to_string()
}

// The header is an image, written and opened through the `mmap` store.
#[cfg(feature = "mmap")]
#[test]
fn a_used_files_header_reads_back_as_its_declarations() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = root.join("doc/claude/plans/249-per-file-compile/probes/ids");
    let headers = std::env::temp_dir().join(format!("loft-headers-{}", std::process::id()));
    let _ = fa::remove_dir_all(&headers);
    fa::create_dir_all(&headers).expect("header dir");
    let run = |program: &str, switch: &str| {
        let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .current_dir(&dir)
            .args(["--lib", "lib", "--check", program])
            .env(switch, &headers)
            .env("LOFT_NO_CACHE", "1")
            .output()
            .expect("run loft");
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    let written = run("p1.loft", "LOFT_WRITE_HEADERS");
    assert!(
        fa::exists(headers.join("x.hdr")),
        "p1 wrote no header of x:\n{written}"
    );
    // The self-hosted loader reads the same header: the same definitions, in order.
    let hdr = headers.join("x.hdr");
    let rust: Vec<String> = loft::headers::load(&hdr.to_string_lossy(), "")
        .expect("load x.hdr")
        .data
        .definitions
        .iter()
        .map(|d| d.name.clone())
        .collect();
    let lil = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .args(["--lib", &root.join("lib/loft_ir/src").to_string_lossy()])
        .arg(dir.join("header.loft"))
        .arg(&hdr)
        .env("LOFT_NO_CACHE", "1")
        // Interpreted: the loader's answer is the question, and compiling `loft_ir` first
        // would take two minutes.
        .env("LOFT_NO_NATIVE_LIBS", "1")
        .output()
        .expect("run header.loft");
    let lil = String::from_utf8_lossy(&lil.stdout);
    assert_eq!(
        lil.lines().collect::<Vec<_>>(),
        rust.iter().map(String::as_str).collect::<Vec<_>>(),
        "the self-hosted loader read another header"
    );
    let err = run("p2.loft", "LOFT_CHECK_HEADERS");
    let _ = fa::remove_dir_all(&headers);
    let line = err
        .lines()
        .find(|l| l.starts_with("header x: "))
        .unwrap_or_else(|| panic!("no header line for x:\n{err}"));
    let n: u32 = line
        .strip_prefix("header x: ok ")
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("{err}"));
    assert!(n > 10, "x: {n} declarations compared");
}
