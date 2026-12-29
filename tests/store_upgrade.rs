// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// The compiled leg of every cell is the C backend (`--native-c`), whose runtime converts as the
// interpreter does (`src/c/loft_upgrade.h`).
//
// @PLN196 — the store upgrade: a changed definition converts its data, or says why not.
//
// Step 2: the upgrade map, derived from two layouts and nothing else.  Each case is a pair of
// programs — the one that wrote the store and the one that reads it — with the verdict and the
// reason text the map must give.  No store is involved: the map is what `loft layout check`
// prints before any data exists.

mod common;
extern crate loft;

use common::cached_default;
use loft::database::{LayoutDesc, UpgradeMap};
use loft::parser::Parser;

fn parse(src: &str) -> Parser {
    let (data, db) = cached_default();
    let mut p = Parser::new();
    p.data = data;
    p.database = db;
    // A file, as a program is: a text parsed beside the library reads `vector<i32?>` as `vector<i32>`.
    static NR: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let nr = NR.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let file = std::env::temp_dir().join(format!("loft_upgrade_{}_{nr}.loft", std::process::id()));
    loft::file_access::write(&file, src).unwrap();
    p.parse(&file.to_string_lossy(), false);
    let _ = loft::file_access::remove_file(&file);
    assert_eq!(
        p.diagnostics.error_count(),
        0,
        "does not parse:\n{src}\n{:?}",
        p.diagnostics.lines()
    );
    p
}

fn known(p: &Parser, name: &str) -> u16 {
    let kt = p.data.def(p.data.def_nr(name)).known_type;
    assert!(kt != u16::MAX, "type `{name}` did not resolve");
    kt
}

fn id_of(d: &LayoutDesc, name: &str) -> u16 {
    *d.names
        .iter()
        .find(|(_, n)| n.as_str() == name)
        .unwrap_or_else(|| panic!("`{name}` is not in the description"))
        .0
}

/// The map from `old` to `new` for the store rooted at struct `root`, with the old layout
/// taken as a sidecar gives it: the texts of its dump and its facts, read back.
fn map_of(old: &str, new: &str, root: &str) -> UpgradeMap {
    let (po, pn) = (parse(old), parse(new));
    let was = [known(&po, root)];
    let mut od =
        LayoutDesc::from_dump(&po.database.layout_dump(&was)).expect("the old dump reads back");
    od.apply_facts(&po.database.layout_descriptor(&was).render_facts())
        .expect("the old facts read back");
    let nr = known(&pn, root);
    let nd = pn.database.layout_descriptor(&[nr]);
    UpgradeMap::derive(&od, id_of(&od, root), &nd, nr)
}

/// The map's verdict as one text: its change lines, then its refusals.
fn verdict(old: &str, new: &str, root: &str) -> (bool, String) {
    let m = map_of(old, new, root);
    (m.refusals.is_empty(), m.describe())
}

#[track_caller]
fn admits(old: &str, new: &str, root: &str, expect: &[&str]) {
    let (ok, text) = verdict(old, new, root);
    assert!(ok, "expected an upgrade, got a refusal:\n{text}");
    for e in expect {
        assert!(text.contains(e), "missing `{e}` in:\n{text}");
    }
}

#[track_caller]
fn refuses(old: &str, new: &str, root: &str, expect: &str) {
    let (ok, text) = verdict(old, new, root);
    assert!(!ok, "expected a refusal, got an upgrade:\n{text}");
    assert!(text.contains(expect), "missing `{expect}` in:\n{text}");
}

#[test]
fn an_unchanged_layout_is_the_identity() {
    let s = "struct T { k: integer, n: text }\nstruct W { items: hash<T[k]>, c: integer }\n";
    let m = map_of(s, s, "W");
    assert!(m.is_identity(), "{}", m.describe());
    assert_eq!(m.describe(), "", "nothing to report");
}

#[test]
fn an_added_field_takes_its_default() {
    admits(
        "struct W { a: integer }\n",
        "struct W { a: integer, b: text, c: float = 1.5 }\n",
        "W",
        &["W.b added: filled with its default", "W.c added"],
    );
}

#[test]
fn a_removed_field_is_not_kept() {
    admits(
        "struct W { a: integer, b: text }\n",
        "struct W { a: integer }\n",
        "W",
        &["W.b removed: its values are not kept"],
    );
}

#[test]
fn a_removed_and_an_added_field_look_like_a_rename() {
    refuses(
        "struct W { a: integer, old_name: text }\n",
        "struct W { a: integer, new_name: text }\n",
        "W",
        "looks like a rename",
    );
}

#[test]
fn a_widened_number_is_converted() {
    admits(
        "struct W { a: u8, b: i16, c: single }\n",
        "struct W { a: integer, b: i32, c: float }\n",
        "W",
        &[
            "W.a: widened",
            "W.b: widened",
            "W.c: widened from single to float",
        ],
    );
}

#[test]
fn a_narrowed_number_is_refused() {
    refuses(
        "struct W { a: integer }\n",
        "struct W { a: u8 }\n",
        "W",
        "W.a — narrows",
    );
}

#[test]
fn a_shifted_range_of_the_same_width_is_refused() {
    // Both one byte; `u8` holds 0..255 and `i8` -128..127, so 200 has nowhere to go.
    refuses(
        "struct W { a: u8 }\n",
        "struct W { a: i8 }\n",
        "W",
        "narrows",
    );
}

/// @FR-L-Upgrade-Null — a number that lost its `?` is carried, and the report says what a stored
/// null becomes; so do the elements of a list, a struct and the member of a tuple.
#[test]
fn a_value_that_lost_its_question_mark_is_admitted() {
    admits(
        "struct S { x: integer }\nstruct W { a: u8?, b: vector<i32?>, c: S?, d: vector<vector<integer?>>, e: (integer, i32?) }\n",
        "struct S { x: integer }\nstruct W { a: integer limit(0, 255), b: vector<i32>, c: S, d: vector<vector<integer>>, e: (integer, i32) }\n",
        "W",
        &[
            "W.a holds no null: a stored one becomes its default",
            "W.b[] holds no null: a stored one becomes its default",
            "W.c holds no null: a stored one becomes its default",
            "W.d[][] holds no null: a stored one becomes its default",
        ],
    );
}

/// loft#2964 — two out-of-line records of different types are refused by naming their kind once,
/// not as a change from that kind to itself (`@FR-L-OutOfLine`).
/// @falsified-at d0bc599f12 the same-kind arm of `change_why` switched off: "changes from an
/// out-of-line record to an out-of-line record".
#[test]
fn an_out_of_line_record_of_another_type_is_refused_by_its_kind() {
    refuses(
        "struct A { v: integer, next: A? }\nstruct W { t: A? }\n",
        "struct B { v: integer, next: B? }\nstruct W { t: B? }\n",
        "W",
        "W.t — holds an out-of-line record, which an upgrade does not convert",
    );
}

/// A variant of an enum that holds itself gains a field: the enum's value in a record of its own
/// (`Wrap.inner`) is converted with the rest (`@FR-L-OutOfLine`, loft#2971).
/// @falsified-at 3586ec5551 (refused: holds an out-of-line record, which an upgrade does not
/// convert)
#[test]
fn a_changed_enum_that_holds_itself_is_converted() {
    admits(
        "enum Ty { Wrap { inner: Ty }, Leaf { v: integer } }\nstruct W { t: Ty }\n",
        "enum Ty { Wrap { inner: Ty }, Leaf { v: integer, w: integer } }\nstruct W { t: Ty }\n",
        "W",
        &["w added"],
    );
}

#[test]
fn a_changed_kind_is_refused() {
    refuses(
        "struct W { a: text }\n",
        "struct W { a: integer }\n",
        "W",
        "changes from text to an integer",
    );
}

#[test]
fn a_field_holding_another_struct_is_refused() {
    refuses(
        "struct A { x: integer }\nstruct B { x: integer }\nstruct W { f: A }\n",
        "struct A { x: integer }\nstruct B { x: integer }\nstruct W { f: B }\n",
        "W",
        "now holds a `B` where the store holds a `A`",
    );
}

/// A type that holds itself keeps its value in a record of its own (`@FR-L-OutOfLine`); a
/// change of that type, or one that starts or ends the holding, is carried through it.
/// @falsified-at 4f8ea80fb8 (refused as a changed kind)
#[test]
fn a_value_held_out_of_line_is_carried() {
    admits(
        "struct N { v: integer, next: N? }\nstruct W { t: N }\n",
        "struct N { v: integer, next: N?, tag: text }\nstruct W { t: N }\n",
        "W",
        &["N.tag added"],
    );
    let leaf = "enum Ty { Leaf { v: integer } }\nstruct A { t: Ty }\nstruct W { a: A }\n";
    let up =
        "enum Ty { Leaf { v: integer }, Up { a: A } }\nstruct A { t: Ty }\nstruct W { a: A }\n";
    admits(leaf, up, "W", &["moves into a record of its own"]);
    admits(up, leaf, "W", &["moves back inline"]);
}

/// A closure whose captures changed is no value to convert: its record belongs to a function named
/// by number, which only the program that wrote the store can read.
#[test]
fn a_closure_with_other_captures_is_still_refused() {
    let w = "struct W { f: fn(integer) -> integer, n: integer }\n";
    refuses(
        &format!(
            "{w}fn mk(k: integer) -> W {{ W {{ f: fn(x: integer) -> integer {{ x + k }}, n: 1 }} }}\n"
        ),
        &format!(
            "{w}fn mk(k: integer, j: integer) -> W {{ W {{ f: fn(x: integer) -> integer {{ x + k + j }}, n: 1 }} }}\n"
        ),
        "W",
        "W.f__closure_rec — the variables this function captures changed",
    );
}

#[test]
fn a_nested_struct_change_is_found_through_its_field() {
    admits(
        "struct In { x: integer }\nstruct W { inner: In, items: vector<In> }\n",
        "struct In { x: integer, y: integer }\nstruct W { inner: In, items: vector<In> }\n",
        "W",
        &["In.y added"],
    );
}

#[test]
fn an_enum_variant_added_or_removed() {
    admits(
        "enum C { Red, Green }\nstruct W { c: C }\n",
        "enum C { Red, Green, Blue }\nstruct W { c: C }\n",
        "W",
        &["C.Blue added"],
    );
    admits(
        "enum C { Red, Green, Blue }\nstruct W { c: C? }\n",
        "enum C { Red, Blue }\nstruct W { c: C? }\n",
        "W",
        &["C.Green removed: such a value becomes null"],
    );
}

#[test]
fn a_changed_key_rebuilds_the_collection() {
    admits(
        "struct T { a: integer, b: text }\nstruct W { h: hash<T[a]> }\n",
        "struct T { a: integer, b: text }\nstruct W { h: hash<T[b]> }\n",
        "W",
        &["W.h: rebuilt under the key [b] (was [a])"],
    );
}

#[test]
fn a_changed_collection_kind_is_refused() {
    refuses(
        "struct T { a: integer }\nstruct W { h: hash<T[a]> }\n",
        "struct T { a: integer }\nstruct W { h: index<T[a]> }\n",
        "W",
        "changes from a hash to an index",
    );
}

/// The owner's case: a vector's element gains an index somewhere else in the program, so
/// every element moves into a record of its own — and the reverse.
#[test]
fn the_linked_flip_both_directions() {
    let inline = "struct T { k: integer, n: text }\nstruct W { items: vector<T> }\n";
    let linked = "struct T { k: integer, n: text }\nstruct W { items: vector<T> }\n\
                  struct X { by_k: index<T[k]> }\n";
    admits(
        inline,
        linked,
        "W",
        &["W.items: each `T` moves into a record of its own"],
    );
    admits(
        linked,
        inline,
        "W",
        &["W.items: each `T` moves back inline"],
    );
}

#[test]
fn a_reference_without_its_recorded_target_is_refused() {
    // The old layout as a version-1 sidecar gives it: the dump alone, no target.
    let old =
        "struct T { k: integer }\nstruct W { items: vector<T>, r: reference<T>?, n: integer }\n";
    let new = "struct T { k: integer }\nstruct W { items: vector<T>, r: reference<T>?, n: integer, m: integer }\n";
    let (po, pn) = (parse(old), parse(new));
    let dump = po.database.layout_dump(&[known(&po, "W")]);
    let od = LayoutDesc::from_dump(&dump).expect("the old dump reads back");
    let nr = known(&pn, "W");
    let m = UpgradeMap::derive(
        &od,
        id_of(&od, "W"),
        &pn.database.layout_descriptor(&[nr]),
        nr,
    );
    let text = m.describe();
    assert!(
        !m.refusals.is_empty() && text.contains("does not say what `W.r` points at"),
        "{text}"
    );
}

#[test]
fn a_reference_with_its_recorded_target_is_carried() {
    // The old layout as a version-2 sidecar gives it: the dump and its facts.
    let old =
        "struct T { k: integer }\nstruct W { items: vector<T>, r: reference<T>?, n: integer }\n";
    let new = "struct T { k: integer }\nstruct W { items: vector<T>, r: reference<T>?, n: integer, m: integer }\n";
    let (po, pn) = (parse(old), parse(new));
    let root = [known(&po, "W")];
    let mut od = LayoutDesc::from_dump(&po.database.layout_dump(&root)).unwrap();
    od.apply_facts(&po.database.layout_descriptor(&root).render_facts())
        .unwrap();
    let nr = known(&pn, "W");
    let m = UpgradeMap::derive(
        &od,
        id_of(&od, "W"),
        &pn.database.layout_descriptor(&[nr]),
        nr,
    );
    assert!(m.refusals.is_empty(), "{}", m.describe());
    assert!(m.describe().contains("W.m added"), "{}", m.describe());
}

// ── The end-to-end cells: a store written by one program, upgraded, read by the next ─────────
//
// Each cell runs the CLI: program A writes `a.store`; `loft layout upgrade b.loft a.store`
// carries it to B's layout; B reads it back with `store_load`, on the interpreter and on
// `--native`, and its output must be the hand-computed text.  A refusing cell must leave the
// store and its sidecar byte for byte as A wrote them.

fn loft_bin() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_BIN_EXE_loft"))
}

fn cell_dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("loft_upgrade_{}_{name}", std::process::id()));
    let _ = loft::file_access::remove_dir_all(&d);
    loft::file_access::create_dir_all(&d).expect("scratch dir");
    d
}

/// Run `loft <args>` in `dir`; (exit code, stdout, stderr).
fn run_loft(dir: &std::path::Path, args: &[&str]) -> (i32, String, String) {
    let out = loft::platform::process::harness_command(loft_bin())
        .args(args)
        .current_dir(dir)
        .env("LOFT_TIMEOUT", "120")
        .output()
        .expect("loft runs");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// Write the store with `writer` (which must print `saved true`), and answer the cell's dir.
/// The writer is the cell's fixture, so it runs on the interpreter; the READER is what each
/// cell checks, on the interpreter and on the C.
fn write_store(name: &str, writer: &str) -> std::path::PathBuf {
    let dir = cell_dir(name);
    loft::file_access::write(dir.join("a.loft"), writer).unwrap();
    let (code, out, err) = run_loft(&dir, &["--interpret", "a.loft"]);
    assert!(
        code == 0 && out.contains("saved true"),
        "{name}: the writer failed ({code}):\n{out}\n{err}"
    );
    dir
}

/// Run `b.loft` on both backends and require `expect` on stdout.
#[track_caller]
fn reads(name: &str, dir: &std::path::Path, expect: &str, when: &str) {
    for mode in [&[][..], &["--native-c"][..]] {
        let mut args: Vec<&str> = mode.to_vec();
        args.push("b.loft");
        let (code, out, err) = run_loft(dir, &args);
        assert_eq!(
            (code, out.as_str()),
            (0, expect),
            "{name} {mode:?} {when}: the reader saw\n{out}\n{err}"
        );
    }
}

/// The store file and its sidecar, to compare before and after.
fn store_bytes(dir: &std::path::Path) -> (Vec<u8>, Vec<u8>) {
    (
        loft::file_access::read(dir.join("a.store")).unwrap(),
        loft::file_access::read(dir.join("a.store.dschema")).unwrap(),
    )
}

/// An upgrade that must succeed: B reads `expect` on both backends — first from the OLD file,
/// which its `store_load` converts in memory and leaves as it was, then from the file
/// `loft layout upgrade` converted.
#[track_caller]
fn upgrades(name: &str, writer: &str, reader: &str, expect: &str) {
    let dir = write_store(name, writer);
    loft::file_access::write(dir.join("b.loft"), reader).unwrap();
    let before = store_bytes(&dir);
    reads(name, &dir, expect, "converting in memory");
    assert!(
        store_bytes(&dir) == before,
        "{name}: a converting store_load changed the file"
    );
    let (code, out, err) = run_loft(&dir, &["layout", "upgrade", "b.loft", "a.store"]);
    assert_eq!(code, 0, "{name}: the upgrade was refused:\n{out}\n{err}");
    assert!(
        loft::file_access::exists(dir.join("a.store.old")),
        "{name}: the old store is kept"
    );
    reads(name, &dir, expect, "after the upgrade");
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// An upgrade that must be refused with `reason`, leaving the store untouched.
#[track_caller]
fn upgrade_refused(name: &str, writer: &str, reader: &str, reason: &str) {
    let dir = write_store(name, writer);
    loft::file_access::write(dir.join("b.loft"), reader).unwrap();
    let before = store_bytes(&dir);
    // The reader's own `store_load` refuses it too, with the same reason.
    for mode in [&[][..], &["--native-c"][..]] {
        let mut args: Vec<&str> = mode.to_vec();
        args.push("b.loft");
        let (code, out, err) = run_loft(&dir, &args);
        assert!(
            code == 0 && out.starts_with("not loaded") && err.contains(reason),
            "{name} {mode:?}: store_load must refuse with `{reason}` ({code}):\n{out}\n{err}"
        );
    }
    let (code, out, err) = run_loft(&dir, &["layout", "upgrade", "b.loft", "a.store"]);
    assert_eq!(code, 1, "{name}: expected a refusal:\n{out}\n{err}");
    assert!(
        err.contains(reason),
        "{name}: missing `{reason}` in:\n{err}"
    );
    let after = store_bytes(&dir);
    assert!(
        before == after,
        "{name}: a refused upgrade changed the store"
    );
    assert!(
        !loft::file_access::exists(dir.join("a.store.old")),
        "{name}: nothing was swapped"
    );
    let _ = loft::file_access::remove_dir_all(&dir);
}

const T_W: &str = "struct T { k: integer, n: text }\nstruct W { a: integer, items: vector<T> }\n";

/// The writer every field cell shares: `a = 5`, three items `k = 1..3`, `n = "t0".."t2"`.
fn writer_w(types: &str) -> String {
    format!(
        "{types}fn main() {{\n  w = W {{ a: 5 }};\n  for i in 0..3 {{ w.items += [T {{ k: i + 1, n: \"t{{i}}\" }}]; }}\n  println(\"saved {{store_persist_copy(w, \\\"a.store\\\")}}\");\n}}\n"
    )
}

fn reader(types: &str, body: &str) -> String {
    format!(
        "{types}fn main() {{\n  w = W {{}};\n  if !store_load(w, \"a.store\") {{ println(\"not loaded\"); return; }}\n{body}}}\n"
    )
}

#[test]
fn cell_unchanged_needs_no_upgrade() {
    let dir = write_store("same", &writer_w(T_W));
    loft::file_access::write(dir.join("b.loft"), reader(T_W, "  println(\"{w.a}\");\n")).unwrap();
    let before = loft::file_access::read(dir.join("a.store")).unwrap();
    let (code, out, err) = run_loft(&dir, &["layout", "upgrade", "b.loft", "a.store"]);
    assert_eq!(
        (code, out.as_str(), err.as_str()),
        (0, "", ""),
        "silent when current"
    );
    assert_eq!(
        loft::file_access::read(dir.join("a.store")).unwrap(),
        before,
        "untouched"
    );
    let _ = loft::file_access::remove_dir_all(&dir);
}

#[test]
fn cell_field_added_at_the_top() {
    // a=5 carried, b takes its declared default, c (integer, no default) its zero; the three
    // items arrive in order.
    upgrades(
        "add_top",
        &writer_w(T_W),
        &reader(
            "struct T { k: integer, n: text }\nstruct W { a: integer, items: vector<T>, b: text = \"dflt\", c: integer }\n",
            "  println(\"{w.a} {w.b} {w.c} {len(w.items)} {w.items[0].n} {w.items[2].n}\");\n",
        ),
        "5 dflt 0 3 t0 t2\n",
    );
}

/// `@FR-D-Enum`: an enum field the old store lacks takes the variant its enum defaults to, a
/// declared default first, and null where its type has a `?` — at the top, in a tuple and in
/// the elements of a list.
#[test]
fn cell_enum_field_added() {
    let enums = "enum Rank { Low, High }\nenum Sh { Sq { a: integer, r: Rank }, Dot }\n\
                 enum Tree { Node { left: Tree }, Leaf }\n";
    upgrades(
        "add_enum",
        &writer_w(&format!("{enums}{T_W}")),
        &reader(
            &format!(
                "{enums}struct T {{ k: integer, n: text, r: Rank, o: Rank?, d: Late = Two }}\n\
                 struct W {{ a: integer, items: vector<T>, r: Rank, d: Rank = High, o: Rank?, \
                 s: Sh, sd: Sh = Dot, so: Sh?, t: Tree, l: Late? = Two, p: (integer, Rank) }}\n\
                 enum Late {{ One, Two }}\n"
            ),
            "  println(\"{w.a} {w.r} {w.d} {w.o} {w.s} {w.sd} {w.so} {w.t} {w.l} {w.p.1}\");\n  \
             t = w.items[2];\n  println(\"{len(w.items)} {t.n} {t.r} {t.o} {t.d}\");\n",
        ),
        "5 Low High null Sq {a:0,r:Low} Dot {} null Leaf {} Two Low\n3 t2 Low null Two\n",
    );
}

#[test]
fn cell_field_added_in_a_vector_element() {
    // Each of the three items gains m = 7: the sum is 21, and k still sums to 1+2+3 = 6.
    upgrades(
        "add_elem",
        &writer_w(T_W),
        &reader(
            "struct T { k: integer, n: text, m: integer = 7 }\nstruct W { a: integer, items: vector<T> }\n",
            "  s = 0; ks = 0;\n  for t in w.items { s += t.m; ks += t.k; }\n  println(\"{s} {ks} {w.items[1].n}\");\n",
        ),
        "21 6 t1\n",
    );
}

#[test]
fn cell_field_removed() {
    upgrades(
        "remove",
        &writer_w(T_W),
        &reader(
            "struct T { k: integer }\nstruct W { items: vector<T> }\n",
            "  println(\"{len(w.items)} {w.items[2].k}\");\n",
        ),
        "3 3\n",
    );
}

#[test]
fn cell_empty_and_single_vectors() {
    // An empty container hides append against replace: the empty one stays empty, the single
    // one carries its one element.
    let writer = "struct T { k: integer, n: text }\nstruct W { a: integer, items: vector<T>, one: vector<T> }\nfn main() {\n  w = W { a: 1 };\n  w.one += [T { k: 42, n: \"x\" }];\n  println(\"saved {store_persist_copy(w, \\\"a.store\\\")}\");\n}\n";
    upgrades(
        "empty_one",
        writer,
        &reader(
            "struct T { k: integer, n: text, m: integer = 9 }\nstruct W { a: integer, items: vector<T>, one: vector<T> }\n",
            "  println(\"{len(w.items)} {len(w.one)} {w.one[0].k} {w.one[0].m}\");\n",
        ),
        "0 1 42 9\n",
    );
}

#[test]
fn cell_number_widened() {
    // u8 250, 251, 252 → integer: they sum to 753; a null u8? stays null.
    let writer = "struct T { k: u8, q: u8? }\nstruct W { items: vector<T> }\nfn main() {\n  w = W {};\n  for i in 0..3 { w.items += [T { k: (250 + i) & 255, q: if i == 1 { null } else { i & 255 } }]; }\n  println(\"saved {store_persist_copy(w, \\\"a.store\\\")}\");\n}\n";
    upgrades(
        "widen",
        writer,
        &reader(
            "struct T { k: integer, q: integer? }\nstruct W { items: vector<T> }\n",
            "  s = 0;\n  for t in w.items { s += t.k; }\n  println(\"{s} {w.items[0].q} {w.items[1].q ?? -1} {w.items[2].q}\");\n",
        ),
        "753 0 -1 2\n",
    );
}

#[test]
fn cell_a_null_narrow_number_widens_to_null() {
    // `@FR-L-Null`: u8? 5, null, 250 → u16?: the null arrives as the new encoding's null, not
    // as the live value 0 a truncated wide null would store.
    let writer = "struct T { q: u8? }\nstruct W { items: vector<T> }\nfn main() {\n  w = W {};\n  w.items += [T { q: 5 }, T { q: null }, T { q: 250 }];\n  println(\"saved {store_persist_copy(w, \\\"a.store\\\")}\");\n}\n";
    upgrades(
        "widen_null",
        writer,
        &reader(
            "struct T { q: u16? }\nstruct W { items: vector<T> }\n",
            "  for t in w.items { if t.q == null { println(\"null\"); } else { println(\"{t.q}\"); } }\n",
        ),
        "5\nnull\n250\n",
    );
}

#[test]
fn cell_enum_variant_added_and_removed() {
    let writer = "enum C { Red, Green, Blue }\nstruct W { cs: vector<C?> }\nfn main() {\n  w = W {};\n  w.cs += [Red, Green, Blue];\n  println(\"saved {store_persist_copy(w, \\\"a.store\\\")}\");\n}\n";
    // Green is gone: its value reads null; Red and Blue keep their names although Blue's
    // position moved, and the new variant Teal is unused.
    upgrades(
        "variants",
        writer,
        &reader(
            "enum C { Teal, Red, Blue }\nstruct W { cs: vector<C?> }\n",
            "  for c in w.cs { if c == null { println(\"null\"); } else { println(\"{c}\"); } }\n",
        ),
        "Red\nnull\nBlue\n",
    );
}

#[test]
fn cell_rename_in_one_step_is_refused() {
    upgrade_refused(
        "rename",
        &writer_w(T_W),
        &reader(
            "struct T { key: integer, n: text }\nstruct W { a: integer, items: vector<T> }\n",
            "  println(\"{len(w.items)}\");\n",
        ),
        "looks like a rename",
    );
}

#[test]
fn cell_narrowed_number_is_refused() {
    upgrade_refused(
        "narrow",
        &writer_w(T_W),
        &reader(
            "struct T { k: u8, n: text }\nstruct W { a: integer, items: vector<T> }\n",
            "  println(\"{len(w.items)}\");\n",
        ),
        "narrows",
    );
}

/// Every kind a store holds, in one record: the same text printed from the writer's live data
/// before it saves and from the reader's upgraded data after.  The writer's print is the
/// oracle — it is computed from the data as built, never from the converter.
const SINK_TYPES: &str = "\
enum Mood { Calm, Busy, Gone }
enum Shape { Dot, Circle { r: integer }, Box { w: u8, h: u8 } }
struct Inner { x: integer, label: text }
struct Item { id: integer, name: text, score: float, tags: vector<text>, small: u16? }
struct Pin { x: integer, y: integer, what: text }
struct Word { w: text, n: integer }
struct Shared { k: integer, s: text }
struct Sink {
  i: integer, f: float, sg: single, b: boolean, c: character, t: text, n8: u8, i16v: i16,
  mood: Mood, shape: Shape, inner: Inner,
  items: vector<Item>, texts: vector<text>, grid: vector<vector<integer>>,
  by_id: hash<Item[id]>, by_name: sorted<Item[name]>, ordered: index<Item[score, id]>,
  pins: spatial<Pin[x, y]>, words: trie<Word[w]>,
  sh: hash<Shared[k]>, sh_by_s: index<Shared[s]>
}
";

const SINK_DIGEST: &str = r#"fn digest(s: Sink) -> text {
  out = "{s.i} {s.f} {s.sg} {s.b} {s.c} {s.t} {s.n8} {s.i16v} {s.mood} {s.inner.x} {s.inner.label}";
  match s.shape { Circle { r } => { out += " circle {r}"; }, Box { w, h } => { out += " box {w}x{h}"; }, _ => { out += " dot"; } };
  out += " | items";
  for it in s.items { out += " {it.id}:{it.name}:{it.score}:{len(it.tags)}:{it.small ?? -1}"; }
  out += " | texts {s.texts}";
  out += " | grid";
  for row in s.grid { out += " {row}"; }
  out += " | by_id";
  for k in [3, 1, 2, 9] { if s.by_id[k] != null { out += " {k}={s.by_id[k].name}"; } else { out += " {k}=none"; } }
  out += " | by_name";
  for it in s.by_name { out += " {it.name}"; }
  out += " | ordered";
  for it in s.ordered { out += " {it.score}/{it.id}"; }
  out += " | pins";
  for p in s.pins { out += " {p.what}"; }
  out += " | words";
  for w in s.words { out += " {w.w}={w.n}"; }
  out += " | sh";
  for x in s.sh_by_s { out += " {x.s}={x.k}"; }
  out += " {len(s.sh)} {s.sh[20].s}";
  out
}
"#;

fn sink_writer() -> String {
    format!(
        "{SINK_TYPES}{SINK_DIGEST}fn main() {{
  s = Sink {{ i: -7, f: 2.5, sg: 1.25f, b: true, c: 'q', t: \"top\", n8: 200, i16v: -300,
    mood: Busy, shape: Box {{ w: 3, h: 4 }}, inner: Inner {{ x: 11, label: \"in\" }} }};
  for i in 0..3 {{
    it = Item {{ id: i + 1, name: \"n{{3 - i}}\", score: 0.5 * i, tags: [\"a{{i}}\", \"b\"], small: if i == 1 {{ null }} else {{ i * 1000 }} }};
    s.items += [it];
    s.by_id += [Item {{ id: i + 1, name: \"n{{3 - i}}\", score: 0.5 * i, tags: [], small: 7 }}];
    s.by_name += [Item {{ id: i + 1, name: \"n{{3 - i}}\", score: 0.5 * i, tags: [\"z\"], small: null }}];
    s.ordered += [Item {{ id: 10 - i, name: \"o\", score: 1.0 - 0.5 * (i % 2), tags: [], small: i }}];
    s.pins += [Pin {{ x: i * 10, y: 20 - i, what: \"p{{i}}\" }}];
    s.words += [Word {{ w: \"w{{2 - i}}\", n: i }}];
    s.sh += [Shared {{ k: (i + 1) * 10, s: \"s{{2 - i}}\" }}];
  }}
  s.texts += [\"x\", \"\", \"zz\"];
  s.grid += [[1, 2], [], [3]];
  println(digest(s));
  println(\"saved {{store_persist_copy(s, \\\"a.store\\\")}}\");
}}
"
    )
}

fn sink_reader(types: &str) -> String {
    format!(
        "{types}{SINK_DIGEST}fn main() {{
  s = Sink {{ mood: Calm, shape: Dot }};
  if !store_load(s, \"a.store\") {{ println(\"not loaded\"); return; }}
  println(digest(s));
}}
"
    )
}

/// Step 1 through the CLI: the kitchen-sink store, upgraded across one added top-level field,
/// reads back every value the writer printed.  The added field forces a real upgrade; every
/// type below it is unchanged, so this is the identity conversion of all of them.
#[test]
fn cell_every_kind_survives_an_upgrade() {
    let dir = write_store("sink", &sink_writer());
    let (_, out, _) = run_loft(&dir, &["--interpret", "a.loft"]);
    let expect = out
        .lines()
        .next()
        .expect("the writer printed its digest")
        .to_string()
        + "\n";
    let _ = loft::file_access::remove_dir_all(&dir);
    let reader_types = SINK_TYPES.replace(
        "  sh: hash<Shared[k]>",
        "  added: integer = 3,\n  sh: hash<Shared[k]>",
    );
    upgrades(
        "sink_up",
        &sink_writer(),
        &sink_reader(&reader_types),
        &expect,
    );
}

/// Step 1 proper: the identity conversion with whole-type copies OFF, so every record and
/// collection crosses through the old description, compared against the store it came from.
/// The rendering of the root value is the digest: equal text = every value, length and order
/// arrived.  With copies on (the fast path) it must agree too.
#[test]
fn the_identity_conversion_reproduces_the_store() {
    let dir = write_store("identity", &sink_writer());
    let bytes = loft::file_access::read(dir.join("a.store")).unwrap();
    let side = loft::file_access::read_to_string(dir.join("a.store.dschema")).unwrap();
    let id = loft::schema_sidecar::LayoutIdentity::from_sidecar(&side).expect("sidecar");
    let old = LayoutDesc::from_dump(&id.dump).expect("the sink layout reads back");
    let mut p = parse(SINK_TYPES);
    let root = known(&p, "Sink");
    let slot = p
        .database
        .adopt_store(loft::store::Store::from_bytes(&bytes).expect("an image"));
    let show = |db: &loft::database::Stores, s: u16| {
        let mut out = String::new();
        let r = loft::keys::DbRef {
            store_nr: s,
            rec: loft::store::PRIMARY,
            pos: 8,
        };
        db.show(&mut out, &r, root, false);
        out
    };
    let original = show(&p.database, slot);
    assert!(
        original.contains("top") && original.contains("w0"),
        "the digest sees the data: {original}"
    );
    for whole in [false, true] {
        let types_before = p.database.types_len();
        let new = p
            .database
            .upgrade_store(slot, &old, id_of(&old, "Sink"), root, id.slot, whole)
            .unwrap_or_else(|e| panic!("identity upgrade (whole={whole}) refused: {e}"));
        assert_eq!(
            p.database.types_len(),
            types_before,
            "the old rows are gone again"
        );
        assert_eq!(show(&p.database, new), original, "whole={whole}");
        assert_eq!(
            show(&p.database, slot),
            original,
            "the old store is untouched"
        );
        drop(p.database.take_store(new));
    }
    let _ = loft::file_access::remove_dir_all(&dir);
}

// ── Step 4: keyed collections ──────────────────────────────────────────────────────────────

/// The writer the keyed cells share: four records `k = 1..4`, `n = "n3".."n0"` (so `k + n`'s
/// digit is always 4), in a hash and a sorted, both keyed on `k`.
const KEYED_A: &str = "struct T { k: integer, n: text }\nstruct W { h: hash<T[k]>, s: sorted<T[k]> }\nfn main() {\n  w = W {};\n  for i in 0..4 { w.h += [T { k: i + 1, n: \"n{3 - i}\" }]; w.s += [T { k: i + 1, n: \"n{3 - i}\" }]; }\n  println(\"saved {store_persist_copy(w, \\\"a.store\\\")}\");\n}\n";

#[test]
fn cell_changed_key_rebuilds_hash_and_sorted() {
    upgrades(
        "rekey",
        KEYED_A,
        &reader(
            "struct T { k: integer, n: text }\nstruct W { h: hash<T[n]>, s: sorted<T[n]> }\n",
            "  println(\"{len(w.h)} {w.h[\\\"n0\\\"].k} {w.h[\\\"n3\\\"].k} {w.h[\\\"n9\\\"] == null}\");\n  o = \"\"; for t in w.s { o += \" {t.n}:{t.k}\"; }\n  println(o);\n",
        ),
        "4 4 1 true\n n0:4 n1:3 n2:2 n3:1\n",
    );
}

#[test]
fn cell_duplicate_under_the_new_key_is_refused() {
    // n = "n0", "n1", "n0", "n1": the new key repeats.
    upgrade_refused(
        "dupkey",
        &KEYED_A.replace("\"n{3 - i}\"", "\"n{i % 2}\""),
        &reader(
            "struct T { k: integer, n: text }\nstruct W { h: hash<T[n]>, s: sorted<T[n]> }\n",
            "  println(\"{len(w.h)}\");\n",
        ),
        "W.h: two stored records share the key [\"n0\"]",
    );
}

const GROUP_A: &str = "struct T { k: integer, n: text }\nstruct W { h: hash<T[k]> }\nfn main() {\n  w = W {};\n  for i in 0..4 { w.h += [T { k: i + 1, n: \"n{3 - i}\" }]; }\n  println(\"saved {store_persist_copy(w, \\\"a.store\\\")}\");\n}\n";

#[test]
fn cell_index_added_over_records_already_stored() {
    // `by_n` joins `h` in one group: it is built from the four records `h` holds, in key
    // order, and a later insert reaches both.
    upgrades(
        "group_add",
        GROUP_A,
        &reader(
            "struct T { k: integer, n: text }\nstruct W { h: hash<T[k]>, by_n: index<T[n]> }\n",
            "  o = \"\"; for t in w.by_n { o += \" {t.n}:{t.k}\"; }\n  println(\"{len(w.h)}{o}\");\n  w.h += [T { k: 9, n: \"a\" }];\n  o = \"\"; for t in w.by_n { o += \" {t.n}\"; }\n  println(\"{len(w.h)}{o} {store_verify(w)}\");\n",
        ),
        "4 n0:4 n1:3 n2:2 n3:1\n5 a n0 n1 n2 n3 true\n",
    );
}

#[test]
fn cell_index_removed_from_a_group() {
    let writer = GROUP_A.replace(
        "struct W { h: hash<T[k]> }",
        "struct W { h: hash<T[k]>, by_n: index<T[n]> }",
    );
    upgrades(
        "group_remove",
        &writer,
        &reader(
            "struct T { k: integer, n: text }\nstruct W { h: hash<T[k]> }\n",
            "  println(\"{len(w.h)} {w.h[4].n} {w.h[1].n} {store_verify(w)}\");\n",
        ),
        "4 n0 n3 true\n",
    );
}

/// The owner's case: a vector's element gains an index elsewhere in the program, so each
/// element moves into a record of its own; and the reverse.  An append after the upgrade
/// shows the new layout is the one the program writes.
#[test]
fn cell_linked_flip_both_directions() {
    let inline = "struct T { k: integer, n: text }\nstruct W { a: integer, items: vector<T> }\n";
    let linked = "struct T { k: integer, n: text }\nstruct W { a: integer, items: vector<T> }\nstruct X { by_k: index<T[k]> }\n";
    let body = "  w.items += [T { k: 4, n: \"t3\" }];\n  o = \"\"; for t in w.items { o += \" {t.k}:{t.n}\"; }\n  println(\"{w.a}{o} {store_verify(w)}\");\n";
    upgrades(
        "flip_in",
        &writer_w(inline),
        &reader(linked, body),
        "5 1:t0 2:t1 3:t2 4:t3 true\n",
    );
    upgrades(
        "flip_out",
        &writer_w(linked),
        &reader(inline, body),
        "5 1:t0 2:t1 3:t2 4:t3 true\n",
    );
}

// ── loft#2100: a method on an enum is not one of its values ────────────────────────────────

/// Adding a method changes no byte of a store, so the store needs no upgrade at all: the
/// identity is the same and `store_load` reads it directly.  Measured before the fix: the
/// method was an entry of the enum's storage type and the load was refused ("reshaped: E").
#[test]
fn an_enum_method_leaves_the_layout_alone() {
    let writer = "enum E { A, B { x: integer } }\nstruct W { e: E, n: integer }\nfn main() {\n  w = W { e: B { x: 5 }, n: 1 };\n  println(\"saved {store_persist_copy(w, \\\"a.store\\\")}\");\n}\n";
    let dir = write_store("enum_method", writer);
    let reader = "enum E { A, B { x: integer } }\nfn label(self: E) -> text { match self { B { x } => \"b{x}\", _ => \"a\" } }\nstruct W { e: E, n: integer }\nfn main() {\n  w = W { e: A, n: 0 };\n  ok = store_load(w, \"a.store\");\n  println(\"{ok} {w.n} {w.e.label()}\");\n}\n";
    loft::file_access::write(dir.join("b.loft"), reader).unwrap();
    let (code, out, err) = run_loft(&dir, &["layout", "upgrade", "b.loft", "a.store"]);
    assert_eq!((code, out.as_str()), (0, ""), "nothing to upgrade:\n{err}");
    for mode in [&[][..], &["--native-c"][..]] {
        let mut args: Vec<&str> = mode.to_vec();
        args.push("b.loft");
        let (code, out, err) = run_loft(&dir, &args);
        assert_eq!((code, out.as_str()), (0, "true 1 b5\n"), "{mode:?}:\n{err}");
    }
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// A method's name is not a variant: text naming it parses to null, as any non-variant does.
#[test]
fn an_enum_method_name_does_not_parse_as_a_variant() {
    let dir = cell_dir("enum_method_text");
    let src = "enum E { A, B }\nfn label(self: E) -> text { if self == A { \"a\" } else { \"b\" } }\nfn main() {\n  t = \"label\";\n  e = t as E?;\n  f = \"B\" as E;\n  println(\"{e == null} {f} {f.label()}\");\n}\n";
    loft::file_access::write(dir.join("p.loft"), src).unwrap();
    for mode in [&[][..], &["--native-c"][..]] {
        let mut args: Vec<&str> = mode.to_vec();
        args.push("p.loft");
        let (code, out, err) = run_loft(&dir, &args);
        assert_eq!((code, out.as_str()), (0, "true B b\n"), "{mode:?}:\n{err}");
    }
    let _ = loft::file_access::remove_dir_all(&dir);
}

// ── loft#2099: a stored reference names its store by slot, and a load moves the slot ───────

const REF_TYPES: &str =
    "struct T { k: integer }\nstruct W { items: vector<T>, r: reference<T>?, n: integer }\n";

/// The reader allocates another store first, so the loaded one lands in a different slot
/// than it had when it was written.  Measured before the fix: `r.k=0` and `0` on both
/// backends (right only when the slots happened to coincide).
#[test]
fn a_stored_reference_survives_a_load_into_another_slot() {
    let writer = format!(
        "{REF_TYPES}fn main() {{\n  w = W {{ n: 1 }};\n  for i in 0..3 {{ w.items += [T {{ k: (i + 1) * 10 }}]; }}\n  w.r = w.items[1];\n  println(\"saved {{store_persist_copy(w, \\\"a.store\\\")}}\");\n}}\n"
    );
    let dir = write_store("ref_slot", &writer);
    let reader = format!(
        "{REF_TYPES}fn main() {{\n  pad = W {{ n: 9 }};\n  w = W {{ n: 0 }};\n  ok = store_load(w, \"a.store\");\n  println(\"{{ok}} {{pad.n}} {{w.r.k ?? -1}}\");\n  w.items[1].k = 77;\n  println(\"{{w.r.k ?? -1}}\");\n}}\n"
    );
    loft::file_access::write(dir.join("b.loft"), &reader).unwrap();
    for mode in [&[][..], &["--native-c"][..]] {
        let mut args: Vec<&str> = mode.to_vec();
        args.push("b.loft");
        let (code, out, err) = run_loft(&dir, &args);
        assert_eq!(
            (code, out.as_str()),
            (0, "true 9 20\n77\n"),
            "{mode:?}:\n{err}"
        );
    }
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// A reference into a store that is not part of the image cannot be carried by it: the write
/// answers `false`, leaves no file, and says which reference it is, on both backends.
#[test]
fn a_reference_into_another_store_refuses_the_write() {
    let writer = format!(
        "{REF_TYPES}fn main() {{\n  other = W {{ n: 2 }};\n  other.items += [T {{ k: 5 }}];\n  w = W {{ n: 1 }};\n  w.r = other.items[0];\n  println(\"saved {{store_persist_copy(w, \\\"a.store\\\")}} {{file(\\\"a.store\\\").size}}\");\n}}\n"
    );
    let dir = cell_dir("ref_foreign");
    loft::file_access::write(dir.join("a.loft"), &writer).unwrap();
    for mode in ["--interpret", "--native"] {
        let (_, out, err) = run_loft(&dir, &[mode, "a.loft"]);
        assert_eq!(out, "saved false 0\n", "{mode}: {err}");
        assert!(
            err.contains("which is not part of the file"),
            "{mode}: {err}"
        );
    }
    let _ = loft::file_access::remove_dir_all(&dir);
}

// ── Step 6: references across an upgrade ───────────────────────────────────────────────────

fn ref_writer(types: &str) -> String {
    format!(
        "{types}fn main() {{\n  w = W {{ n: 1 }};\n  for i in 0..3 {{ w.items += [T {{ k: (i + 1) * 10 }}]; }}\n  w.r = w.items[1];\n  println(\"saved {{store_persist_copy(w, \\\"a.store\\\")}}\");\n}}\n"
    )
}

/// A reference into the store crosses an upgrade that changes both its own record and the
/// record it points at: it names the same element afterwards (k = 20), and a write through
/// the collection is seen through it.
#[test]
fn cell_a_reference_is_repointed() {
    upgrades(
        "ref_repoint",
        &ref_writer(REF_TYPES),
        &reader(
            "struct T { k: integer, tag: text = \"t\" }\nstruct W { items: vector<T>, r: reference<T>?, n: integer, m: integer = 4 }\n",
            "  println(\"{w.n} {w.m} {w.r.k ?? -1} {w.r.tag ?? \\\"-\\\"}\");\n  w.items[1].k = 77;\n  println(\"{w.r.k ?? -1} {store_verify(w)}\");\n",
        ),
        "1 4 20 t\n77 true\n",
    );
}

// ── Values held out of line (`@FR-L-OutOfLine`) ──────────────────────────────────────────────

/// A list and an enum tree, each three deep, whose types gain a field: every record along the
/// chain is converted, and the reference into the middle of the list still names it.
/// @falsified-at 4f8ea80fb8 (`not loaded`)
#[test]
fn cell_a_self_holding_type_changes() {
    upgrades(
        "a_self_holding_type_changes",
        "enum Ty { Wrap { inner: Ty }, Leaf { v: integer } }\nstruct N { v: integer, next: N? }\nstruct W { e: Ty, t: N, at: reference<N>? }\nfn main() {\n  w = W { e: Wrap { inner: Wrap { inner: Leaf { v: 7 } } }, t: N { v: 1, next: N { v: 2, next: N { v: 3, next: null } } } };\n  w.at = w.t.next!;\n  println(\"saved {store_persist_copy(w, \"a.store\")}\");\n}\n",
        "enum Ty { Wrap { inner: Ty }, Leaf { v: integer, w: integer = 5 } }\nstruct N { v: integer, next: N?, tag: text = \"a\" }\nstruct W { e: Ty, t: N, at: reference<N>? }\nfn show(t: Ty) -> text { match t { Wrap { inner } => \"W({show(inner)})\", Leaf { v, w } => \"L{v}/{w}\" } }\nfn list(n: N?) -> text { if n == null { return \".\"; } \"{n!.v}{n!.tag}{list(n!.next)}\" }\nfn main() {\n  w = W { e: Leaf { v: 0 }, t: N { v: 0, next: null } };\n  if !store_load(w, \"a.store\") { println(\"not loaded\"); return; }\n  println(\"{show(w.e)} {list(w.t)} {w.at!.v}{w.at!.tag}\");\n}\n",
        "W(W(L7/5)) 1a2a3a. 2a\n",
    );
}

/// The value moves from the field into a record of its own.
/// @falsified-at 4f8ea80fb8 (`not loaded`)
#[test]
fn cell_an_enum_starts_to_hold_itself() {
    upgrades(
        "an_enum_starts_to_hold_itself",
        "enum Ty { Leaf { v: integer } }\nstruct A { t: Ty?, z: integer }\nstruct W { a: A }\nfn main() {\n  w = W { a: A { t: Leaf { v: 7 }, z: 4 } };\n  println(\"saved {store_persist_copy(w, \"a.store\")}\");\n}\n",
        "enum Ty { Leaf { v: integer }, Up { a: A } }\nstruct A { t: Ty?, z: integer }\nstruct W { a: A }\nfn main() {\n  w = W { a: A { t: null, z: 0 } };\n  if !store_load(w, \"a.store\") { println(\"not loaded\"); return; }\n  println(\"{match w.a.t! { Leaf { v } => v, Up { a } => -a.z }} {w.a.z}\");\n}\n",
        "7 4\n",
    );
}

/// The value moves back into the field; a value of the variant that went is null.
/// @falsified-at 4f8ea80fb8 (`not loaded`)
#[test]
fn cell_an_enum_stops_holding_itself() {
    upgrades(
        "an_enum_stops_holding_itself",
        "enum Ty { Leaf { v: integer }, Up { a: A } }\nstruct A { t: Ty?, z: integer }\nstruct W { a: A, b: A }\nfn main() {\n  w = W { a: A { t: Leaf { v: 7 }, z: 4 }, b: A { t: Up { a: A { t: null, z: 1 } }, z: 5 } };\n  println(\"saved {store_persist_copy(w, \"a.store\")}\");\n}\n",
        "enum Ty { Leaf { v: integer } }\nstruct A { t: Ty?, z: integer }\nstruct W { a: A, b: A }\nfn main() {\n  w = W { a: A { t: null, z: 0 }, b: A { t: null, z: 0 } };\n  if !store_load(w, \"a.store\") { println(\"not loaded\"); return; }\n  println(\"{match w.a.t! { Leaf { v } => v }} {w.a.z} {w.b.t == null} {w.b.z}\");\n}\n",
        "7 4 true 5\n",
    );
}

/// The payload of a nullable struct field moves out, its own vector with it; an absent one stays
/// absent.
/// @falsified-at 4f8ea80fb8 (`not loaded`)
#[test]
fn cell_a_nullable_struct_starts_to_hold_itself() {
    upgrades(
        "a_nullable_struct_starts_to_hold_itself",
        "struct A { n: integer, b: B? }\nstruct B { m: vector<text> }\nstruct W { t: A, u: A }\nfn main() {\n  w = W { t: A { n: 1, b: B { m: [\"x\", \"y\"] } }, u: A { n: 2, b: null } };\n  println(\"saved {store_persist_copy(w, \"a.store\")}\");\n}\n",
        "struct A { n: integer, b: B? }\nstruct B { m: vector<text>, a: A? }\nstruct W { t: A, u: A }\nfn main() {\n  w = W { t: A { n: 0, b: null }, u: A { n: 0, b: null } };\n  if !store_load(w, \"a.store\") { println(\"not loaded\"); return; }\n  println(\"{w.t.b!.m} {w.t.b!.a == null} {w.u.b == null}{w.u.n}\");\n}\n",
        "[\"x\",\"y\"] true true2\n",
    );
}

/// The way back: the payload returns to the field, and what it held is gone.
/// @falsified-at 4f8ea80fb8 (`not loaded`)
#[test]
fn cell_a_nullable_struct_stops_holding_itself() {
    upgrades(
        "a_nullable_struct_stops_holding_itself",
        "struct A { n: integer, b: B? }\nstruct B { m: vector<text>, a: A? }\nstruct W { t: A, u: A }\nfn main() {\n  w = W { t: A { n: 1, b: B { m: [\"x\", \"y\"], a: A { n: 9, b: null } } }, u: A { n: 2, b: null } };\n  println(\"saved {store_persist_copy(w, \"a.store\")}\");\n}\n",
        "struct A { n: integer, b: B? }\nstruct B { m: vector<text> }\nstruct W { t: A, u: A }\nfn main() {\n  w = W { t: A { n: 0, b: null }, u: A { n: 0, b: null } };\n  if !store_load(w, \"a.store\") { println(\"not loaded\"); return; }\n  println(\"{w.t.b!.m} {w.u.b == null}{w.u.n}\");\n}\n",
        "[\"x\",\"y\"] true2\n",
    );
}

/// A reference whose target type changed cannot be carried: the stored records are of the
/// old type.
#[test]
fn cell_a_reference_to_another_type_is_refused() {
    upgrade_refused(
        "ref_retarget",
        &ref_writer(REF_TYPES),
        &reader(
            "struct T { k: integer }\nstruct U { k: integer }\nstruct W { items: vector<T>, r: reference<U>?, n: integer, us: vector<U> }\n",
            "  println(\"{w.n}\");\n",
        ),
        "now points at a `U`",
    );
}

/// A method's name used where a variant is expected is not a variant: the program does not
/// compile, rather than storing a value named after the method (measured before the fix:
/// `e: E = label` printed `[label]`).
#[test]
fn an_enum_method_name_is_not_a_bare_variant() {
    let dir = cell_dir("enum_method_bare");
    let src = "enum E { A, B }\nfn label(self: E) -> text { if self == A { \"a\" } else { \"b\" } }\nfn main() {\n  e: E = label;\n  println(\"[{e}]\");\n}\n";
    loft::file_access::write(dir.join("p.loft"), src).unwrap();
    let (code, out, _) = run_loft(&dir, &["--interpret", "p.loft"]);
    assert!(
        code != 0 && !out.contains("label"),
        "compiled to a value: {out}"
    );
    let _ = loft::file_access::remove_dir_all(&dir);
}

// ── loft#2102: a spatial and a trie field render as the list of their elements ─────────────

/// Measured before the fix: a panic on both backends (`Undefined iterate on non-collection
/// type: spatial<…>`, `not implemented: trie rendering`).  The trie renders in key order;
/// the spatial in its tree's Morton order, where (1,2) interleaves to 9 and (5,0) to 17.
#[test]
fn a_spatial_and_a_trie_field_render() {
    let dir = cell_dir("render_keyed");
    let src = "struct Pin { x: integer, y: integer }\nstruct Wd { w: text }\nstruct M { pins: spatial<Pin[x, y]>, t: trie<Wd[w]>, n: integer }\nfn main() {\n  m = M { n: 1 };\n  m.pins += [Pin { x: 5, y: 0 }, Pin { x: 1, y: 2 }];\n  m.t += [Wd { w: \"pear\" }, Wd { w: \"apple\" }];\n  println(\"{m}\");\n}\n";
    loft::file_access::write(dir.join("p.loft"), src).unwrap();
    for mode in [&["--interpret"][..], &["--native-c"][..]] {
        let mut args: Vec<&str> = mode.to_vec();
        args.push("p.loft");
        let (code, out, err) = run_loft(&dir, &args);
        assert_eq!(
            (code, out.as_str()),
            (
                0,
                "{pins:[{x:1,y:2},{x:5,y:0}],t:[{w:\"apple\"},{w:\"pear\"}],n:1}\n"
            ),
            "{mode:?}:\n{err}"
        );
    }
    let _ = loft::file_access::remove_dir_all(&dir);
}

// ── Step 5: an added field is filled by its default, and a default may be an expression ───

/// The defaults these cells exercise: arithmetic, a default reading an earlier default, a
/// format string, a method and a concatenation, a vector literal, an `if` choosing a variant,
/// a nested struct literal, a nullable conditional, and a call to a user function.
const FILLED: &str = "\
enum Size { Small, Big }
struct P { x: integer, y: integer }
fn describe(l: text, p: integer) -> text { \"{l}@{p}\" }
struct Item {
  id: integer,
  label: text,
  price: integer,
  a: integer = $.id * 2,
  b: integer = $.a + 1,
  title: text = \"{$.id}: {$.label}\",
  shout: text = $.label.to_uppercase() + \"!\",
  tags: vector<text> = [$.label, \"x\"],
  size: Size = if $.price > 10 { Big } else { Small },
  at: P = P { x: $.id, y: $.price },
  half: integer? = if $.price % 2 == 0 { $.price / 2 } else { null },
  word: text = describe($.label, $.price)
}
fn line(x: Item) -> text {
  \"{x.a} {x.b} {x.title} {x.shout} {x.tags} {x.size} {x.at.x},{x.at.y} {x.half ?? -1} {x.word}\"
}
";

/// Hand-computed for (7, \"pen\", 12) and (2, \"ink\", 3).
const FILLED_PEN: &str = "14 15 7: pen PEN! [\"pen\",\"x\"] Big 7,12 6 pen@12";
const FILLED_INK: &str = "4 5 2: ink INK! [\"ink\",\"x\"] Small 2,3 -1 ink@3";

/// The construction half: every one of these defaults was refused or compiled before only in
/// part (*"both reads `$` and needs a temporary value"*).  A supplied field still beats its
/// default (`title: "given"`).
#[test]
fn dollar_defaults_construct_on_both_backends() {
    let dir = cell_dir("dollar_construct");
    let src = format!(
        "{FILLED}fn main() {{\n  i = Item {{ id: 7, label: \"pen\", price: 12 }};\n  j = Item {{ id: 2, label: \"ink\", price: 3, title: \"given\" }};\n  println(line(i));\n  println(line(j));\n}}\n"
    );
    loft::file_access::write(dir.join("p.loft"), &src).unwrap();
    let expect = format!("{FILLED_PEN}\n{}\n", FILLED_INK.replace("2: ink", "given"));
    for mode in [&["--interpret"][..], &["--native-c"][..]] {
        let mut args: Vec<&str> = mode.to_vec();
        args.push("p.loft");
        let (code, out, err) = run_loft(&dir, &args);
        assert_eq!(
            (code, out.as_str()),
            (0, expect.as_str()),
            "{mode:?}:\n{err}"
        );
    }
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// The upgrade half: a store of items written before any of those fields existed, upgraded,
/// reads every added field as its default evaluated over the stored record.  `items` and `h`
/// are two collections over `Item` in one struct, so they are ONE record set
/// (`@FR-Col-Group`): the writer's four appends leave four records in `items` (pen, ink, pen,
/// ink) and one per key in `h` — the writer's own semantics, which the upgrade keeps.
#[test]
fn cell_expression_defaults_fill_an_upgrade() {
    let writer = "struct Item { id: integer, label: text, price: integer }\nstruct W { items: vector<Item>, h: hash<Item[id]> }\nfn main() {\n  w = W {};\n  w.items += [Item { id: 7, label: \"pen\", price: 12 }, Item { id: 2, label: \"ink\", price: 3 }];\n  w.h += [Item { id: 7, label: \"pen\", price: 12 }, Item { id: 2, label: \"ink\", price: 3 }];\n  println(\"saved {store_persist_copy(w, \\\"a.store\\\")}\");\n}\n";
    let reader = format!(
        "{FILLED}struct W {{ items: vector<Item>, h: hash<Item[id]> }}\nfn main() {{\n  w = W {{}};\n  if !store_load(w, \"a.store\") {{ println(\"not loaded\"); return; }}\n  for x in w.items {{ println(line(x)); }}\n  println(line(w.h[2]));\n  println(line(w.h[7]));\n}}\n"
    );
    upgrades(
        "dollar_upgrade",
        writer,
        &reader,
        &format!(
            "{FILLED_PEN}\n{FILLED_INK}\n{FILLED_PEN}\n{FILLED_INK}\n{FILLED_INK}\n{FILLED_PEN}\n"
        ),
    );
}

/// @FR-F-Default-Field, loft#3249 — a field an enum's variant gained gets the default the program
/// computes, wherever the enum stands: beside a second enum, in a list, behind a `?`, inside a
/// struct field, and in the variant a new enum field takes.
/// @falsified-at a393b2caf2 (every computed field of a variant 0, or empty)
#[test]
fn cell_a_variants_computed_default_fills_an_upgrade() {
    let types = |n: &str, more: &str| {
        format!(
            "fn seven() -> integer {{ 7 }}\nfn abc() -> text {{ c = \"c\"; \"ab{{c}}\" }}\nenum E {{ V {{ id: integer{n} }}, U }}\nenum F {{ G {{ g: integer }}, H {{ id: integer{n} }} }}\nstruct P {{ e: E, q: integer }}\nstruct R {{ k: integer, e: E, f: F, l: vector<E>, o: E?, p: P{more} }}\nstruct W {{ h: hash<R[k]> }}\n"
        )
    };
    let writer = types("", "")
        + "fn main() {\n  w = W {};\n  w.h += [R { k: 1, e: V { id: 1 }, f: H { id: 2 }, l: [V { id: 3 }, U, V { id: 4 }], o: V { id: 5 }, p: P { e: V { id: 6 }, q: 8 } }];\n  w.h += [R { k: 2, e: U, f: G { g: 9 }, l: [], o: null, p: P { e: U, q: 8 } }];\n  println(\"saved {store_persist_copy(w, \\\"a.store\\\")}\");\n}\n";
    let reader = types(", n: integer = seven(), t: text = abc()", ", z: D")
        + "enum D { Q { m: integer = seven() + 1 }, X }\nfn main() {\n  w = W {};\n  if !store_load(w, \"a.store\") { println(\"not loaded\"); return; }\n  for k in 1..3 { r = w.h[k]!; println(\"{r.e} {r.f} {r.l} {r.o} {r.p} {r.z}\"); }\n}\n";
    upgrades(
        "variant_computed",
        &writer,
        &reader,
        "V {id:1,n:7,t:\"abc\"} H {id:2,n:7,t:\"abc\"} [V {id:3,n:7,t:\"abc\"},U {},V {id:4,n:7,t:\"abc\"}] V {id:5,n:7,t:\"abc\"} {e:V {id:6,n:7,t:\"abc\"},q:8} Q {m:8}\nU {} G {g:9} [] null {e:U {},q:8} Q {m:8}\n",
    );
}

/// A rename is two upgrades: v2 keeps `label` and fills `name` from it, v3 drops `label`.
/// Skipping v2 is refused with the cure in the reason, and leaves the store as it was.
#[test]
fn cell_rename_in_two_upgrades() {
    let v1 = "struct T { k: integer, label: text }\nstruct W { items: vector<T> }\n";
    let v2 = "struct T { k: integer, label: text, name: text = $.label }\nstruct W { items: vector<T> }\n";
    let v3 = "struct T { k: integer, name: text }\nstruct W { items: vector<T> }\n";
    let writer = format!(
        "{v1}fn main() {{\n  w = W {{}};\n  w.items += [T {{ k: 1, label: \"one\" }}, T {{ k: 2, label: \"two\" }}];\n  println(\"saved {{store_persist_copy(w, \\\"a.store\\\")}}\");\n}}\n"
    );
    let body = "  o = \"\"; for t in w.items { o += \" {t.k}={t.name}\"; }\n  println(o);\n";
    // Skipping step 1 is refused.
    upgrade_refused(
        "rename_skip",
        &writer,
        &reader(v3, body),
        "give the new one a default that reads it",
    );
    // Step 1 then step 2.
    let dir = write_store("rename_two", &writer);
    loft::file_access::write(dir.join("b.loft"), reader(v2, body)).unwrap();
    let (code, out, err) = run_loft(&dir, &["layout", "upgrade", "b.loft", "a.store"]);
    assert_eq!(code, 0, "step 1:\n{out}\n{err}");
    loft::file_access::write(dir.join("c.loft"), reader(v3, body)).unwrap();
    let (code, out, err) = run_loft(&dir, &["layout", "upgrade", "c.loft", "a.store"]);
    assert_eq!(code, 0, "step 2:\n{out}\n{err}");
    assert!(out.contains("T.label removed"), "{out}");
    for mode in [&["--interpret"][..], &["--native-c"][..]] {
        let mut args: Vec<&str> = mode.to_vec();
        args.push("c.loft");
        let (code, out, err) = run_loft(&dir, &args);
        assert_eq!(
            (code, out.as_str()),
            (0, " 1=one 2=two\n"),
            "{mode:?}:\n{err}"
        );
    }
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// The same fill for a hash on its own: its entries live in the hash's arena, not in records
/// of their own, and each one is filled in place.
#[test]
fn cell_expression_defaults_fill_hash_entries() {
    let writer = "struct Item { id: integer, label: text, price: integer }\nstruct H { h: hash<Item[id]> }\nfn main() {\n  w = H {};\n  w.h += [Item { id: 7, label: \"pen\", price: 12 }, Item { id: 2, label: \"ink\", price: 3 }];\n  println(\"saved {store_persist_copy(w, \\\"a.store\\\")}\");\n}\n";
    let reader = format!(
        "{FILLED}struct H {{ h: hash<Item[id]> }}\nfn main() {{\n  w = H {{}};\n  if !store_load(w, \"a.store\") {{ println(\"not loaded\"); return; }}\n  println(\"{{len(w.h)}}\");\n  for k in [2, 7] {{ if w.h[k] != null {{ println(line(w.h[k]?)); }} }}\n}}\n"
    );
    upgrades(
        "dollar_hash",
        writer,
        &reader,
        &format!("2\n{FILLED_INK}\n{FILLED_PEN}\n"),
    );
}

// @PLN196 step 8 — the loads that convert by themselves.

const ITEM_V1: &str = "struct Item { id: integer, name: text }\n";
const ITEM_V2: &str = "struct Item { id: integer, name: text, price: integer = 10, title: text = \"{$.id}: {$.name}\" }\n";

/// Version 1 writes `a.store` with four items, `id = 1..4`, `name = "n1".."n4"`.
fn item_writer() -> String {
    format!(
        "{ITEM_V1}fn main() {{\n  h: hash<Item[id]> = [];\n  for i in 1..5 {{ h += [Item {{ id: i, name: \"n{{i}}\" }}]; }}\n  println(\"saved {{store_persist_copy(h, \\\"a.store\\\")}}\");\n}}\n"
    )
}

/// Two converting loads in one program: each fills its own records, and the second starts
/// with nothing left owed from the first.
#[test]
fn cell_two_converting_loads_in_one_program() {
    let dir = write_store("two_loads", &item_writer());
    let reader = format!(
        "{ITEM_V2}fn main() {{\n  a: hash<Item[id]> = [];\n  b: hash<Item[id]> = [];\n  if !store_load(a, \"a.store\") {{ println(\"not loaded\"); return; }}\n  a[2].price = 77;\n  if !store_load(b, \"a.store\") {{ println(\"not loaded\"); return; }}\n  println(\"{{a[2].price}} [{{a[3].title}}] {{b[2].price}} [{{b[4].title}}] {{len(a)}} {{len(b)}}\");\n}}\n"
    );
    loft::file_access::write(dir.join("b.loft"), reader).unwrap();
    let before = store_bytes(&dir);
    reads(
        "two_loads",
        &dir,
        "77 [3: n3] 10 [4: n4] 4 4\n",
        "two loads",
    );
    assert!(
        store_bytes(&dir) == before,
        "store_load leaves the file as it was"
    );
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// The other whole-image loaders convert an older layout as `store_load` does: the trusted
/// URL loader and the pinned URL loader (whose pin is the OLD file's
/// hash, checked before anything is converted).  A `file://` URL keeps the cell off the
/// network.  A wrong pin still refuses, before any conversion.
#[test]
fn cell_every_whole_image_loader_converts() {
    let dir = write_store("other_loaders", &item_writer());
    let before = store_bytes(&dir);
    // Forward slashes: the URL is spliced into a loft string literal, where a Windows `\`
    // starts an escape sequence.
    let url = format!(
        "file://{}",
        dir.join("a.store").display().to_string().replace('\\', "/")
    );
    let pin = loft::integrity::sha256_hex(&before.0);
    let show = "  println(\"{h[1].price} [{h[2].title}] {len(h)}\");\n";
    for (name, call) in [
        (
            "url_trusted",
            format!("store_load_url_trusted(h, \"{url}\")"),
        ),
        (
            "url_pinned",
            format!("store_load_url(h, \"{url}\", \"{pin}\")"),
        ),
    ] {
        let reader = format!(
            "{ITEM_V2}fn main() {{\n  h: hash<Item[id]> = [];\n  if !{call} {{ println(\"not loaded\"); return; }}\n{show}}}\n"
        );
        loft::file_access::write(dir.join("b.loft"), reader).unwrap();
        reads(name, &dir, "10 [2: n2] 4\n", name);
        assert!(
            store_bytes(&dir) == before,
            "{name}: the file is left as it was"
        );
    }
    let wrong = "0".repeat(64);
    let reader = format!(
        "{ITEM_V2}fn main() {{\n  h: hash<Item[id]> = [];\n  if !store_load_url(h, \"{url}\", \"{wrong}\") {{ println(\"not loaded {{len(h)}}\"); return; }}\n{show}}}\n"
    );
    loft::file_access::write(dir.join("b.loft"), reader).unwrap();
    reads("url_wrong_pin", &dir, "not loaded 0\n", "a wrong pin");
    let _ = loft::file_access::remove_dir_all(&dir);
}

// Guards the finding written up in doc/security/2026-11-store-load-url-sidecar-pin.md.
/// `store_load_url`'s fourth argument pins the layout sidecar beside the image: the
/// `.dschema` decides how the pinned bytes are read, so whoever can change it on the host
/// could change what the image means.  Expected, both backends: the image pin alone loads
/// (the sidecar unpinned, as before); both pins load; a wrong sidecar pin, a sidecar that
/// was edited after it was pinned, and a pinned sidecar that is missing each refuse the
/// load and leave the collection empty.
#[test]
fn cell_store_load_url_pins_the_sidecar_when_asked() {
    let writer = "struct Item { id: integer, title: text }\nfn main() {\n  h: hash<Item[id]> = [];\n  h += [Item { id: 1, title: \"one1\" }, Item { id: 2, title: \"two2\" }];\n  println(\"saved {store_persist_copy(h, \\\"a.store\\\")}\");\n}\n";
    let dir = write_store("url_sidecar_pin", writer);
    let (image, sidecar) = store_bytes(&dir);
    let url = format!(
        "file://{}",
        dir.join("a.store").display().to_string().replace('\\', "/")
    );
    let pin = loft::integrity::sha256_hex(&image);
    let schema = loft::integrity::sha256_hex(&sidecar);
    let wrong = "0".repeat(64);
    let reader = |extra: &str| {
        format!(
            "struct Item {{ id: integer, title: text }}\nfn main() {{\n  h: hash<Item[id]> = [];\n  ok = store_load_url(h, \"{url}\", \"{pin}\"{extra});\n  println(\"{{ok}} {{len(h)}} {{h[2]?.title}}\");\n}}\n"
        )
    };
    let cases = [
        ("image_pin_only", String::new(), "true 2 two2\n"),
        ("both_pins", format!(", \"{schema}\""), "true 2 two2\n"),
        ("wrong_schema_pin", format!(", \"{wrong}\""), "false 0 \n"),
    ];
    for (name, extra, expect) in &cases {
        loft::file_access::write(dir.join("b.loft"), reader(extra)).unwrap();
        reads(name, &dir, expect, name);
    }
    // The sidecar edited after it was pinned: a trailing byte the layout reader ignores.
    let mut edited = sidecar.clone();
    edited.push(b'\n');
    loft::file_access::write(dir.join("a.store.dschema"), &edited).unwrap();
    loft::file_access::write(dir.join("b.loft"), reader(&format!(", \"{schema}\""))).unwrap();
    reads(
        "edited_sidecar",
        &dir,
        "false 0 \n",
        "a sidecar changed after its pin",
    );
    loft::file_access::remove_file(dir.join("a.store.dschema")).unwrap();
    reads(
        "missing_sidecar",
        &dir,
        "false 0 \n",
        "a pinned sidecar that is missing",
    );
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// The live build swap's restore (@PLN196 step 8, open question 4): `swap_world` takes the
/// previous build's world from `LOFT_RESUME` as a store image and converts it into this
/// build's types.  The world holds a hash and a REFERENCE into it, which survive the load into
/// another slot (`@FR-L-Ref-Slot`); both structs grew a field whose default is computed from
/// the record (`size = len($.name)` per item, `bonus = len($.items) * 10` on the world), filled
/// by the drain the parser puts after `swap_world`.  Both backends.  The writer writes its
/// world, which writes the live bytes and the slot exactly as the swap's snapshot does.
#[test]
fn cell_swap_world_restores_and_converts_a_world_with_a_reference() {
    let writer = "struct Item { id: integer, name: text }\nstruct World { items: hash<Item[id]>, best: reference<Item>? }\nfn main() {\n  w = World {};\n  w.items += [Item { id: 1, name: \"a\" }, Item { id: 2, name: \"bb\" }, Item { id: 3, name: \"ccc\" }];\n  w.best = w.items[2];\n  println(\"saved {store_persist_copy(w, \\\"a.store\\\")}\");\n}\n";
    let reader = "use engine_host;\nstruct Item { id: integer, name: text, size: integer = len($.name) }\nstruct World { items: hash<Item[id]>, best: reference<Item>?, bonus: integer = len($.items) * 10 }\nfn main() {\n  w = World {};\n  r = engine_host::swap_world(w);\n  println(\"{r} {len(w.items)} {w.best.id} {w.best.name} {w.best.size} {w.bonus} {w.items[3].size}\");\n}\n";
    let dir = write_store("swap_world_restore", writer);
    loft::file_access::write(dir.join("b.loft"), reader).unwrap();
    let lib = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("lib");
    for mode in ["--interpret", "--native-c"] {
        let out = loft::platform::process::harness_command(loft_bin())
            .args([mode, "--lib"])
            .arg(&lib)
            .arg("b.loft")
            .current_dir(&dir)
            .env("LOFT_TIMEOUT", "120")
            .env("LOFT_RESUME", dir.join("a.store"))
            .output()
            .expect("loft runs");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            (out.status.code(), stdout.as_ref()),
            (Some(0), "true 3 2 bb 2 30 3\n"),
            "{mode}: the restored world:\n{stdout}\n{stderr}"
        );
    }
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// A live rebuild decides at COMPILE time whether the next instance can take over the running
/// world (owner, 2026-10-21): the build is checked against the world's layout
/// (`LOFT_CHECK_WORLD`, written by `live_rebuild::spawn_build`), so a refused change fails the
/// BUILD and the swap is never offered.  An unchanged world checks silently, a grown one names
/// what converts, a refused one fails with the reason — under `--check --native` too, before
/// any code is generated.
#[test]
fn cell_a_rebuild_checks_the_running_world_before_it_compiles() {
    let writer = "struct W { events: integer, name: text }\nfn main() {\n  w = W { events: 3, name: \"a\" };\n  println(\"saved {store_persist_copy(w, \\\"a.store\\\")}\");\n}\n";
    let dir = write_store("rebuild_check", writer);
    let check = |name: &str, src: &str, native: bool| -> (i32, String, String) {
        loft::file_access::write(dir.join(format!("{name}.loft")), src).unwrap();
        let mut args = vec!["--check"];
        if native {
            args.push("--native-c");
        }
        let file = format!("{name}.loft");
        args.push(&file);
        let out = loft::platform::process::harness_command(loft_bin())
            .args(&args)
            .current_dir(&dir)
            .env("LOFT_TIMEOUT", "120")
            .env("LOFT_CHECK_WORLD", dir.join("a.store.dschema"))
            .output()
            .expect("loft runs");
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    // Every version builds the world without naming `name`, whose type is what changes.
    let main = "fn main() {\n  w = W { events: 0 };\n  println(\"{w.events}\");\n}\n";
    let (code, out, err) = check(
        "same",
        &format!("struct W {{ events: integer, name: text }}\n{main}"),
        false,
    );
    assert_eq!((code, out.as_str()), (0, "ok\n"), "unchanged:\n{err}");
    assert!(
        !err.contains("loft-live"),
        "an unchanged world checks silently:\n{err}"
    );
    let (code, out, err) = check(
        "grown",
        &format!(
            "struct W {{ events: integer, name: text, bonus: integer = $.events * 10 }}\n{main}"
        ),
        false,
    );
    assert_eq!((code, out.as_str()), (0, "ok\n"), "grown:\n{err}");
    assert!(
        err.contains("the running world converts to this build") && err.contains("bonus"),
        "a grown world names what converts:\n{err}"
    );
    for native in [false, true] {
        let (code, out, err) = check(
            "refused",
            &format!("struct W {{ events: integer, name: integer }}\n{main}"),
            native,
        );
        assert!(
            code == 1
                && out.is_empty()
                && err.contains("this build cannot take over the running world")
                && err.contains("name"),
            "native={native}: a refused world fails the build with the reason ({code}):\n{out}\n{err}"
        );
    }
    let _ = loft::file_access::remove_dir_all(&dir);
}

// ── Step 9: skipped versions ─────────────────────────────────────────────────────────────────
//
// The sidecar records the release that wrote the store (its `loft.toml` version).  A store
// older than the reading program goes through the `upgrade(from, old, item)` routines it wrote,
// after the fields carried by name; `data_compatible_with` is the oldest release it reads, and
// `data_bridge` the release a refusal names.  Each cell writes the store under one manifest and
// reads it under the next, in the same directory.  Rules: @FR-L-Release, @FR-L-Upgrade-Routine,
// @FR-L-Upgrade-Old (formal/layout.md § Releases a store skipped).

/// The manifest of a release: `version`, plus any extra `[package]` lines.
fn manifest(dir: &std::path::Path, version: &str, extra: &str) {
    loft::file_access::write(
        dir.join("loft.toml"),
        format!("[package]\nname = \"cell\"\nversion = \"{version}\"\n{extra}"),
    )
    .unwrap();
}

/// Write the store with `writer` as release `version` (none when empty).
fn write_store_as(name: &str, version: &str, writer: &str) -> std::path::PathBuf {
    let dir = cell_dir(name);
    if !version.is_empty() {
        manifest(&dir, version, "");
    }
    loft::file_access::write(dir.join("a.loft"), writer).unwrap();
    let (code, out, err) = run_loft(&dir, &["--interpret", "a.loft"]);
    assert!(
        code == 0 && out.contains("saved true"),
        "{name}: the writer failed ({code}):\n{out}\n{err}"
    );
    dir
}

/// v1: three items `id = 10, 20, 30`, `label = "x", "yyyy", "zzzzzzz"`, in a root that holds
/// `tag = "ab"`.
const V1: &str =
    "struct Item { id: integer, label: text }\nstruct S { tag: text, items: vector<Item> }\n";

fn writer_v1(types: &str) -> String {
    format!(
        "{types}fn main() {{\n  s = S {{ tag: \"ab\" }};\n  s.items += [Item {{ id: 10, label: \"x\" }}];\n  s.items += [Item {{ id: 20, label: \"yyyy\" }}];\n  s.items += [Item {{ id: 30, label: \"zzzzzzz\" }}];\n  println(\"saved {{store_persist_copy(s, \\\"a.store\\\")}}\");\n}}\n"
    )
}

/// v3: `label` and `tag` are gone, `count` and `size` arrived.  v2 (never run here) computed
/// `count = len($.label)`; a v1 store skipped it.
const V3: &str = "struct Item { id: integer, count: integer }\nstruct S { size: integer, items: vector<Item> }\n";

/// The routines a v3 program writes: one per converted type, an overload set.
const V3_ROUTINES: &str = "struct ItemBefore2 { label: text }\nstruct SBefore2 { tag: text }\nfn upgrade(from: Release, old: ItemBefore2, item: Item) {\n  if from < \"2.0\" { item.count = len(old.label) }\n}\nfn upgrade(from: Release, old: SBefore2, item: S) {\n  if from < \"2.0\" { item.size = len(old.tag) * 100 }\n}\n";

fn reader_s(types: &str) -> String {
    format!(
        "{types}fn main() {{\n  s = S {{}};\n  if !store_load(s, \"a.store\") {{ println(\"not loaded\"); return; }}\n  t = \"{{s.size}}\";\n  for i in s.items {{ t += \" {{i.id}}:{{i.count}}\"; }}\n  println(t);\n}}\n"
    )
}

/// Cases 1 and 8: a v1 store opened by v3 arrives with the value v2 would have moved, through
/// the routine — on every element and on the root, read by `store_load` from the old file and
/// again after `loft layout upgrade`, both backends.
#[test]
fn cell_a_skipped_version_runs_the_routine() {
    let dir = write_store_as("skip_routine", "1.0", &writer_v1(V1));
    manifest(&dir, "3.0", "");
    loft::file_access::write(dir.join("b.loft"), reader_s(&format!("{V3}{V3_ROUTINES}"))).unwrap();
    let side = loft::file_access::read_to_string(dir.join("a.store.dschema")).unwrap();
    assert!(
        side.contains("\nversion=1.0\n"),
        "the writer's release is recorded:\n{side}"
    );
    let before = store_bytes(&dir);
    // len("ab") * 100 = 200; len("x"), len("yyyy"), len("zzzzzzz") = 1, 4, 7.
    reads(
        "skip_routine",
        &dir,
        "200 10:1 20:4 30:7\n",
        "converting in memory",
    );
    assert!(
        store_bytes(&dir) == before,
        "a converting store_load changed the file"
    );
    let (code, out, err) = run_loft(&dir, &["layout", "upgrade", "b.loft", "a.store"]);
    assert_eq!(code, 0, "the upgrade was refused:\n{out}\n{err}");
    let side = loft::file_access::read_to_string(dir.join("a.store.dschema")).unwrap();
    assert!(
        side.contains("\nversion=3.0\n"),
        "the upgraded store records 3.0:\n{side}"
    );
    reads(
        "skip_routine",
        &dir,
        "200 10:1 20:4 30:7\n",
        "after the upgrade",
    );
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// Case 2: the same change with no routine is refused, naming the release that wrote the store,
/// and the store is left as it was.
#[test]
fn cell_a_skipped_version_without_a_routine_is_refused() {
    let dir = write_store_as("skip_refused", "1.0", &writer_v1(V1));
    manifest(&dir, "3.0", "");
    loft::file_access::write(dir.join("b.loft"), reader_s(V3)).unwrap();
    let before = store_bytes(&dir);
    for mode in [&[][..], &["--native-c"][..]] {
        let mut args: Vec<&str> = mode.to_vec();
        args.push("b.loft");
        let (code, out, err) = run_loft(&dir, &args);
        assert!(
            code == 0
                && out == "not loaded\n"
                && err.contains("the store was written by 1.0")
                && err.contains("looks like a rename")
                && err.contains("fn upgrade(from: Release"),
            "{mode:?}: ({code})\n{out}\n{err}"
        );
    }
    let (code, out, err) = run_loft(&dir, &["layout", "upgrade", "b.loft", "a.store"]);
    assert!(
        code == 1 && err.contains("the store was written by 1.0"),
        "({code})\n{out}\n{err}"
    );
    assert!(store_bytes(&dir) == before, "a refusal changed the store");
    assert!(
        !loft::file_access::exists(dir.join("a.store.old")),
        "nothing was swapped"
    );
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// Case 3: a v2 store already holds the moved value; the routine runs with `from = 2.0`, its
/// branch for older stores is skipped, and the stored counts (v2's `len * 100`) arrive.
#[test]
fn cell_a_routine_skips_the_steps_a_store_already_took() {
    let v2 = "struct Item { id: integer, label: text, count: integer = len($.label) * 100 }\nstruct S { tag: text, size: integer = 5, items: vector<Item> }\n";
    let dir = write_store_as("skip_v2", "2.0", &writer_v1(v2));
    manifest(&dir, "3.0", "");
    loft::file_access::write(dir.join("b.loft"), reader_s(&format!("{V3}{V3_ROUTINES}"))).unwrap();
    reads("skip_v2", &dir, "5 10:100 20:400 30:700\n", "from 2.0");
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// Case 9: a store a LATER release wrote is not older than this program, so no routine runs on
/// it (this one would add 1 to every count).
#[test]
fn cell_a_newer_store_runs_no_routine() {
    let v2 = "struct Item { id: integer, label: text, count: integer = len($.label) * 100 }\nstruct S { tag: text, size: integer = 5, items: vector<Item> }\n";
    let dir = write_store_as("skip_newer", "4.0", &writer_v1(v2));
    manifest(&dir, "3.0", "");
    let routine = "struct ItemOld { label: text }\nfn upgrade(from: Release, old: ItemOld, item: Item) {\n  item.count += 1;\n}\n";
    loft::file_access::write(dir.join("b.loft"), reader_s(&format!("{V3}{routine}"))).unwrap();
    reads("skip_newer", &dir, "5 10:100 20:400 30:700\n", "from 4.0");
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// Case 6: a field the routine's `old` declares that the stored record lacks takes the value a
/// constructor gives an omitted field — `""` for a text — never another field's value, so a
/// routine tells the releases apart by `from`.
#[test]
fn cell_a_routine_field_the_store_lacks_is_absent() {
    let dir = write_store_as("skip_absent", "1.0", &writer_v1(V1));
    manifest(&dir, "3.0", "");
    let routine = "struct ItemOld { label: text, note: text }\nfn upgrade(from: Release, old: ItemOld, item: Item) {\n  item.count = len(old.label) + len(old.note) * 1000;\n}\nfn upgrade(from: Release, old: ItemOld, item: S) { item.size = 9 }\n";
    // `ItemOld` reads `label` from a stored `S` too: S has no `label`, so nothing there.
    let types = V3.to_string();
    loft::file_access::write(dir.join("b.loft"), reader_s(&format!("{types}{routine}"))).unwrap();
    reads(
        "skip_absent",
        &dir,
        "9 10:1 20:4 30:7\n",
        "absent old field",
    );
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// A field that lost its `?`, of every type a slot can hold null in: `Seen` for the writer and
/// the routine's `old`, `Item` for the reader.  The first record holds values, the second nulls.
const NULLABLE: &str = "a: integer?, b: i32?, c: u8?, d: text?, e: float?, f: boolean?, g: character?, h: single?, k: Tone?, m: i16?, n: u32?, o: u16?";
const PRESENT: &str = "a: integer, b: i32, c: u8, d: text, e: float, f: boolean, g: character, h: single, k: Tone, m: i16, n: u32, o: u16";
const TONE: &str = "enum Tone { Low, High }\n";

fn writer_nullable() -> String {
    format!(
        "{TONE}struct Item {{ id: integer, {NULLABLE} }}\nstruct S {{ items: hash<Item[id]> }}\nfn main() {{\n  s = S {{}};\n  s.items += [Item {{ id: 1, a: 5, b: 6, c: 7, d: \"x\", e: 1.5, f: true, g: 'q', h: 2.5f, k: High, m: 8, n: 9, o: 10 }}];\n  s.items += [Item {{ id: 2 }}];\n  println(\"saved {{store_persist_copy(s, \\\"a.store\\\")}}\");\n}}\n"
    )
}

fn reader_present(routine: &str) -> String {
    let show = "{v.a} {v.b} {v.c} [{v.d}] {v.e} {v.f} {v.g} {v.h} {v.k} {v.m} {v.n} {v.o}";
    format!(
        "{TONE}struct Item {{ id: integer, {PRESENT} }}\nstruct S {{ items: hash<Item[id]> }}\nstruct Seen {{ {NULLABLE} }}\n{routine}fn main() {{\n  s = S {{}};\n  if !store_load(s, \"a.store\") {{ println(\"not loaded\"); return; }}\n  for i in 1..3 {{ v = s.items[i]; if v != null {{ println(\"{show}\") }} }}\n}}\n"
    )
}

/// @FR-L-Upgrade-Null — a routine that reads the nullable field is asked when the `?` goes, on
/// every type: a stored value is carried, and a stored null is what the routine says.
/// @falsified-at c9ba869746 (refused: `i32` cannot hold null)
#[test]
fn cell_a_routine_gives_a_lost_null_its_value() {
    let dir = write_store_as("null_value", "1.0", &writer_nullable());
    manifest(&dir, "2.0", "");
    let routine = "fn upgrade(from: Release, old: Seen, item: Item) {\n  item.a = old.a ?? -1;\n  item.b = old.b ?? -2;\n  item.c = old.c ?? 3;\n  item.d = old.d ?? \"none\";\n  item.e = old.e ?? -4.5;\n  if old.f == null { item.f = true }\n  item.g = old.g ?? 'z';\n  item.h = old.h ?? -5.5f;\n  if old.k == null { item.k = High }\n  item.m = old.m ?? -6;\n  item.n = old.n ?? 77;\n  item.o = old.o ?? 88;\n}\n";
    loft::file_access::write(dir.join("b.loft"), reader_present(routine)).unwrap();
    let want =
        "5 6 7 [x] 1.5 true q 2.5 High 8 9 10\n-1 -2 3 [none] -4.5 true z -5.5 High -6 77 88\n";
    reads("null_value", &dir, want, "converting in memory");
    let (code, out, err) = run_loft(&dir, &["layout", "upgrade", "b.loft", "a.store"]);
    assert_eq!(code, 0, "the upgrade was refused:\n{out}\n{err}");
    reads("null_value", &dir, want, "after the upgrade");
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// @FR-L-Upgrade-Null — a routine that reads the field and writes nothing leaves the default a
/// constructor gives, never the null; a stored value stays.  An enum's is its first variant.
/// @falsified-at c9ba869746 (refused: `i32` cannot hold null)
#[test]
fn cell_a_routine_that_writes_nothing_leaves_the_default() {
    let dir = write_store_as("null_default", "1.0", &writer_nullable());
    manifest(&dir, "2.0", "");
    let routine =
        "fn upgrade(from: Release, old: Seen, item: Item) { if old.a == 99 { item.a = 98 } }\n";
    let made = "d = Item { id: 3, k: High };\n  println(\"{d.a} {d.b} {d.c} [{d.d}] {d.e} {d.f} {d.g} {d.h} {d.k} {d.m} {d.n} {d.o}\");\n}\n";
    let program = reader_present(routine);
    let program = format!("{}  {made}", program.trim_end().trim_end_matches('}'));
    loft::file_access::write(dir.join("b.loft"), program).unwrap();
    for mode in ["--interpret", "--native-c"] {
        let (code, out, err) = run_loft(&dir, &[mode, "b.loft"]);
        let lines: Vec<&str> = out.lines().collect();
        assert!(
            code == 0
                && lines.len() == 3
                && lines[0] == "5 6 7 [x] 1.5 true q 2.5 High 8 9 10"
                && lines[1] == lines[2].replace("High", "Low")
                && lines[1].starts_with("0 0 0 [] 0"),
            "{mode}: ({code})\n{out}\n{err}"
        );
    }
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// @FR-L-Upgrade-Null — a routine that reads one of two fields gives that one its value, and the
/// other takes its default; a store that is not older runs no routine, and both do.
/// @falsified-at 176fbba813 (refused: `i32` cannot hold null)
#[test]
fn cell_a_null_the_routine_does_not_read_becomes_the_default() {
    let writer = "struct Item { a: i32?, b: i32? }\nstruct S { items: vector<Item> }\nfn main() {\n  s = S {};\n  s.items += [Item { a: 1, b: 2 }, Item { a: null, b: null }];\n  println(\"saved {store_persist_copy(s, \\\"a.store\\\")}\");\n}\n";
    let reader = |old: &str| {
        format!(
            "struct Item {{ a: i32, b: i32 = 6 }}\nstruct S {{ items: vector<Item> }}\nstruct Old {{ {old} }}\nfn upgrade(from: Release, old: Old, item: Item) {{ item.a = old.a ?? 4; }}\nfn main() {{\n  s = S {{}};\n  println(\"{{store_load(s, \\\"a.store\\\")}} {{s}}\");\n}}\n"
        )
    };
    for (name, version, old, want) in [
        ("null_unread", "1.0", "a: i32?", 4),
        ("null_newer", "3.0", "a: i32?, b: i32?", 0),
    ] {
        let dir = write_store_as(name, version, writer);
        manifest(&dir, "2.0", "");
        loft::file_access::write(dir.join("b.loft"), reader(old)).unwrap();
        let want = format!("true {{items:[{{a:1,b:2}},{{a:{want},b:6}}]}}\n");
        reads(name, &dir, &want, "store_load");
        let _ = loft::file_access::remove_dir_all(&dir);
    }
}

/// @FR-L-Upgrade-Null, @C216 — without a routine a stored null becomes the default, the value a
/// constructor gives an omitted field, wherever the `?` went: a declared constant, a computed
/// default, the bound of a range, a struct with its own computed default, a list, its elements at
/// any level, a tuple's member and a record of a keyed collection.  Stored values stay.
/// @falsified-at 176fbba813 (`store_load` answers false: `i32` cannot hold null)
#[test]
fn a_stored_null_becomes_the_default_of_a_field_that_lost_its_question_mark() {
    let program = |q: &str, own: &str, main: &str| {
        let d = |v: &str| {
            if q.is_empty() {
                format!(" = {v}")
            } else {
                String::new()
            }
        };
        format!(
            "enum Tone {{ Low, High }}\nenum Shape {{ Sq {{ a: integer, t: Tone }}, Dot }}\nstruct In {{ a: integer, b: text = \"bb\", c: integer = $.a + 1 }}\nstruct E {{ k: integer, v: i32{q} }}\nstruct T {{ id: integer, i: integer{q}, d: integer{q}{}, c: integer{q}{}, n: i32{q}, r: integer limit(5, 9){q}, t: text{q}, b: boolean{q}, f: float{q}, s: In{q}, k: Tone{q}{}, l: vector<integer>{q}, e: vector<integer{q}>, en: vector<i32{q}>, er: vector<integer limit(5, 9){q}>, et: vector<text{q}>, es: vector<In{q}>, nn: vector<vector<integer{q}>>, p: (integer, i32{q}), h: hash<E[k]>, m: Tone{q}, w: Shape{q}, ek: vector<Tone{q}> }}\nstruct G {{ ts: vector<T> }}\n{own}fn main() {{\n{main}\n}}\n",
            d("5"),
            d("$.id * 10"),
            d("High"),
        )
    };
    let writer = program(
        "?",
        "",
        "  g = G { ts: [\n    T { id: 1, i: 1, d: 2, c: 3, n: 4, r: 6, t: \"x\", b: true, f: 1.5, s: In { a: 3 }, k: Low, l: [1], e: [1, 2], en: [3], er: [7], et: [\"y\"], es: [In { a: 4, c: 9 }], nn: [[1], [2]], p: (1, 2), h: [E { k: 1, v: 2 }], m: High, w: Dot, ek: [High] },\n    T { id: 2, i: null, d: null, c: null, n: null, r: null, t: null, b: null, f: null, s: null, k: null, l: null, e: [1, null], en: [null, 3], er: [null], et: [null, \"y\"], es: [null, In { a: 4, c: 9 }], nn: [[1, null], []], p: (1, null), h: [E { k: 1, v: null }], m: null, w: null, ek: [null, High] }] };\n  println(\"saved {store_persist_copy(g, \\\"a.store\\\")}\");",
    );
    let reader = program(
        "",
        "",
        "  g = G { ts: [] };\n  println(\"{store_load(g, \\\"a.store\\\")}\");\n  for t in g.ts {\n    println(\"{t.i} {t.d} {t.c} {t.n} {t.r} [{t.t}] {t.b} {t.f} {t.s} {t.k} {t.l}\");\n    println(\"{t.e} {t.en} {t.er} {t.et} {t.es} {t.nn} {t.p.0},{t.p.1} {t.h[1]} {t.m} {t.w} {t.ek}\");\n  }",
    );
    upgrades(
        "null_defaults",
        &writer,
        &reader,
        "true\n1 2 3 4 6 [x] true 1.5 {a:3,b:\"bb\",c:4} Low [1]\n[1,2] [3] [7] [\"y\"] [{a:4,b:\"bb\",c:9}] [[1],[2]] 1,2 {k:1,v:2} High Dot {} [High]\n0 5 20 0 5 [] false 0 {a:0,b:\"bb\",c:1} High []\n[1,0] [0,3] [5] [\"\",\"y\"] [{a:0,b:\"bb\",c:1},{a:4,b:\"bb\",c:9}] [[1,0],[]] 1,0 {k:1,v:0} Low Sq {a:0,t:Low} [Low,High]\n",
    );
}

/// @FR-L-Upgrade-Null, @FR-S-Paged — the loaders that read page by page do the same to each entry
/// they copy: by key, by a list of keys, by a range, by a prefix, in a box and through a lazy
/// binding, for a field, a list's elements, and the records inside an entry.
/// @falsified-at c58bc468e9 (`a:null`, `v:null` and `t:null` in the loaded entry)
#[test]
fn a_page_by_page_loader_gives_a_stored_null_its_default() {
    let types = |q: &str, d: &str| {
        format!(
            "enum Tone {{ Low, High }}\nstruct In {{ x: integer{q}, n: vector<integer{q}> }}\nstruct P {{ k: integer, v: vector<integer>{q}, a: integer{q}{d}, e: vector<integer{q}>, t: text{q}, m: Tone{q}, i: In, l: vector<In> }}\nstruct R {{ t: text, a: integer{q}{d}, x: integer, y: integer }}\n"
        )
    };
    let writer = types("?", "")
        + r#"fn row(k: integer) -> P { P { k: k, v: null, a: null, e: [null, 3], t: null, m: null, i: In { x: null, n: [null] }, l: [In { x: null, n: [5, null] }] } }
fn full(k: integer) -> P { P { k: k, v: [7], a: 8, e: [9], t: "x", m: High, i: In { x: 1, n: [] }, l: [] } }
fn main() {
  h: hash<P[k]> = [row(1), full(2)];
  s: sorted<P[k]> = [row(1), full(2), row(3)];
  t: trie<R[t]> = [R { t: "kerk", a: null, x: 1, y: 1 }, R { t: "kerkweg", a: 3, x: 2, y: 2 }, R { t: "plein", a: null, x: 9, y: 9 }];
  b: spatial<R[x, y]> = [R { t: "a", a: null, x: 1, y: 1 }, R { t: "b", a: 3, x: 2, y: 2 }, R { t: "c", a: null, x: 9, y: 9 }];
  println("saved {store_persist_copy(h, "a.store") && store_persist_copy(s, "s.store") && store_persist_copy(t, "t.store") && store_persist_copy(b, "b.store")}");
}
"#;
    let reader = types("", " = 4")
        + r#"fn main() {
  h: hash<P[k]> = [];
  println("{store_load_key(h, "a.store", 1)} {h}");
  g: hash<P[k]> = [];
  println("{store_load_keys(g, "a.store", [2, 1, 9])} {g[1]?.a} {g[2]?.a}");
  z: hash<P[k]> = [];
  println("{store_bind_lazy(z, "a.store")} {z[1]?.a} {z[2]?.t}");
  s: sorted<P[k]> = [];
  println("{store_load_range(s, "s.store", 1, 2)} {s}");
  t: trie<R[t]> = [];
  println("{store_load_prefix(t, "t.store", "kerk", 9)} {t}");
  b: spatial<R[x, y]> = [];
  println("{store_load_box(b, "b.store", [0, 0], [5, 5], 9)} {b}");
}
"#;
    let row = "{k:1,v:[],a:4,e:[0,3],t:\"\",m:Low,i:{x:0,n:[0]},l:[{x:0,n:[5,0]}]}";
    let expect = format!(
        "true [{row}]\n2 4 8\ntrue 4 x\n2 [{row},{{k:2,v:[7],a:8,e:[9],t:\"x\",m:High,i:{{x:1,n:[]}},l:[]}}]\n2 [{{t:\"kerk\",a:4,x:1,y:1}},{{t:\"kerkweg\",a:3,x:2,y:2}}]\n2 [{{t:\"a\",a:4,x:1,y:1}},{{t:\"b\",a:3,x:2,y:2}}]\n"
    );
    let dir = write_store("paged_nulls", &writer);
    loft::file_access::write(dir.join("b.loft"), reader).unwrap();
    let before = store_bytes(&dir);
    reads("paged_nulls", &dir, &expect, "page by page");
    assert!(store_bytes(&dir) == before, "a paged load changed the file");
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// @FR-L-Upgrade-Null, @FR-S-Paged, loft#3148 — a loader that reads page by page runs no expression:
/// a load that needs a computed default is refused before it files anything, and one whose records
/// have their own values goes on.  Loaded whole and saved again, the store answers by key.
/// @falsified-at a393b2caf2 (`key true 1 true 5`, and `n` 0)
#[test]
fn a_page_by_page_loader_refuses_a_default_it_would_have_to_compute() {
    let types = |q: &str, d: &str| {
        format!("struct Row {{ id: integer, t: text, x: integer, y: integer, n: integer{q}{d} }}\n")
    };
    let writer = types("?", "")
        + r#"fn rows() -> vector<Row> {
  [Row { id: 7, t: "kerk", x: 1, y: 1, n: null }, Row { id: 8, t: "kerkweg", x: 2, y: 2, n: 5 }, Row { id: 9, t: "plein", x: 9, y: 9, n: null }]
}
fn main() {
  h: hash<Row[id]> = [];
  g: hash<Row[t]> = [];
  s: sorted<Row[id]> = [];
  t: trie<Row[t]> = [];
  b: spatial<Row[x, y]> = [];
  for r in rows() {
    h += [r];
    g += [r];
    s += [r];
    t += [r];
    b += [r];
  }
  ok = store_persist_copy(h, "a.store") && store_persist_copy(g, "g.store") && store_persist_copy(s, "s.store");
  println("saved {ok && store_persist_copy(t, "t.store") && store_persist_copy(b, "b.store")}");
}
"#;
    let reader = types("", " = $.id * 10")
        + r#"fn main() {
  h: hash<Row[id]> = [];
  println("key {store_load_key(h, "a.store", 7)} {len(h)} {store_load_key(h, "a.store", 8)} {h[8]?.n}");
  k: hash<Row[id]> = [];
  println("keys {store_load_keys(k, "a.store", [8, 7])} {len(k)} {store_load_keys(k, "a.store", [8, 1])} {len(k)}");
  g: hash<Row[t]> = [];
  println("key_text {store_load_key_text(g, "g.store", "kerk")} {len(g)} {store_load_key_text(g, "g.store", "kerkweg")} {len(g)}");
  l: hash<Row[t]> = [];
  println("keys_text {store_load_keys_text(l, "g.store", ["kerkweg", "plein"])} {len(l)} {store_load_keys_text(l, "g.store", ["kerkweg"])} {len(l)}");
  s: sorted<Row[id]> = [];
  println("range {store_load_range(s, "s.store", 7, 8)} {len(s)} {store_load_range(s, "s.store", 8, 8)} {s[8]?.n}");
  t: trie<Row[t]> = [];
  println("prefix {store_load_prefix(t, "t.store", "kerk", 9)} {len(t)} {store_load_prefix(t, "t.store", "kerkw", 9)} {len(t)}");
  b: spatial<Row[x, y]> = [];
  println("box {store_load_box(b, "b.store", [0, 0], [5, 5], 9)} {len(b)} {store_load_box(b, "b.store", [2, 2], [5, 5], 9)} {len(b)}");
  z: hash<Row[id]> = [];
  println("lazy {store_bind_lazy(z, "a.store")} {z[8]?.n} {z[7] == null} {(store_lazy_error(z) ?? "").contains("`Row.n` holds no null")}");
  w: hash<Row[id]> = [];
  println("whole {store_load(w, "a.store")} {w[7]?.n} {w[8]?.n} {w[9]?.n} {store_persist_copy(w, "c.store")}");
  a: hash<Row[id]> = [];
  println("again {store_load_keys(a, "c.store", [7, 8])} {a[7]?.n} {a[8]?.n}");
}
"#;
    let why = |file: &str| {
        format!(
            "{file} — `Row.n` holds no null, the store holds a null there, and its default is computed, which a loader that reads page by page does not do: load the store whole once with `store_load` and save it again with `store_persist_copy`"
        )
    };
    let expect = [
        "key false 0 true 5",
        "keys 0 0 1 1",
        "key_text false 0 true 1",
        "keys_text 0 0 1 1",
        "range 0 0 1 5",
        "prefix 0 0 1 1",
        "box 0 0 1 1",
        "lazy true 5 true true",
        "whole true 70 5 90 true",
        "again 2 70 5",
        "",
    ]
    .join("\n");
    let dir = write_store("paged_computed", &writer);
    loft::file_access::write(dir.join("b.loft"), reader).unwrap();
    reads("paged_computed", &dir, &expect, "page by page");
    for mode in [&[][..], &["--native-c"][..]] {
        let mut args: Vec<&str> = mode.to_vec();
        args.push("b.loft");
        let (_, _, err) = run_loft(&dir, &args);
        for file in ["s.store", "g.store", "t.store", "b.store"] {
            assert!(err.contains(&why(file)), "{mode:?}: no {file} in\n{err}");
        }
    }
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// @FR-L-Upgrade-Null — a stored null of an enum that has no default (@FR-D-Enum) has no value to
/// become: the load is refused by the field's name, a list's element too, and a store without one loads.
#[test]
fn a_stored_null_without_a_default_is_refused() {
    let program = |q: &str, value: &str, main: &str| {
        format!(
            "struct P {{ n: integer }}\nenum No {{ Only {{ r: reference<P> }} }}\nstruct T {{ id: integer, f: vector<No{q}>, g: No{q}{value} }}\nstruct W {{ t: vector<T> }}\nfn main() {{\n{main}\n}}\n"
        )
    };
    let write = |f: &str| {
        program(
            "?",
            "",
            &format!(
                "  w = W {{ t: [T {{ id: 1, f: {f}, g: null }}] }};\n  println(\"saved {{store_persist_copy(w, \\\"a.store\\\")}}\");"
            ),
        )
    };
    let read = program(
        "",
        "",
        "  w = W { t: [] };\n  if !store_load(w, \"a.store\") { println(\"not loaded\"); return; }\n  println(\"{len(w.t)}\");",
    );
    upgrade_refused(
        "null_no_default",
        &write("[]"),
        &read,
        "`T.g` holds no null and has no default",
    );
    upgrade_refused(
        "null_no_default_element",
        &write("[null]"),
        &read,
        "`T.f[]` holds no null and has no default",
    );
}

/// @FR-S-Sound — a store that holds a null collection, of each kind, is read back by the program
/// that wrote it (loft#3188).
/// @falsified-at 176fbba813 (refused: vector record 4294967295 is not a record)
#[test]
fn a_null_collection_is_read_back() {
    let program = |main: &str| {
        format!(
            "struct E {{ k: integer, t: text, v: integer }}\nstruct F {{ k: integer, v: integer }}\nstruct H {{ k: integer, v: integer }}\nstruct T {{ id: integer, a: vector<integer>?, b: vector<text>?, c: hash<E[k]>?, d: sorted<F[k]>?, e: index<H[v]>?, f: vector<vector<integer>?> }}\nstruct G {{ ts: vector<T> }}\nfn main() {{\n{main}\n}}\n"
        )
    };
    let name = "null_lists";
    let dir = write_store(
        name,
        &program(
            "  g = G { ts: [T { id: 1, a: [4], b: [], c: null, d: null, e: null, f: [null, [3]] }, T { id: 2, a: null, b: null, c: [E { k: 1, t: \"u\", v: 2 }], d: [F { k: 3, v: 4 }], e: [H { k: 5, v: 6 }], f: [] }] };\n  println(\"saved {store_persist_copy(g, \\\"a.store\\\")}\");",
        ),
    );
    loft::file_access::write(
        dir.join("b.loft"),
        program(
            "  g = G { ts: [] };\n  println(\"{store_load(g, \\\"a.store\\\")}\");\n  for t in g.ts { println(\"{t.a == null} {t.b == null} {t.c == null} {t.d == null} {t.e == null} {t.f}\"); }",
        ),
    )
    .unwrap();
    reads(
        name,
        &dir,
        "true\nfalse false true true true [null,[3]]\ntrue true false false false []\n",
        "store_load",
    );
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// @FR-L-Upgrade-Null — `integer?` and `integer` are one layout, so nothing but the lost `?`
/// says the store differs: the routine is asked of an older store and of no other, where the
/// default stands.
/// @falsified-at c9ba869746 (the routine is not asked: `true 4 null`)
#[test]
fn cell_a_lost_null_alone_asks_the_routine() {
    let writer = "struct W { k: integer, v: integer? }\nfn main() {\n  w = W { k: 4 };\n  println(\"saved {store_persist_copy(w, \\\"a.store\\\")}\");\n}\n";
    let reader = "struct W { k: integer, v: integer }\nstruct Old { v: integer? }\nfn upgrade(from: Release, old: Old, item: W) { println(\"asked\"); item.v = old.v ?? 7; }\nfn main() {\n  w = W { k: 0 };\n  println(\"{store_load(w, \\\"a.store\\\")} {w.k} {w.v}\");\n}\n";
    for (name, version, want) in [
        ("null_alone", "1.0", "asked\ntrue 4 7\n"),
        ("null_alone_same", "2.0", "true 4 0\n"),
    ] {
        let dir = write_store_as(name, version, writer);
        manifest(&dir, "2.0", "");
        loft::file_access::write(dir.join("b.loft"), reader).unwrap();
        reads(name, &dir, want, "store_load");
        let _ = loft::file_access::remove_dir_all(&dir);
    }
}

/// @FR-D-Scalar — a narrow field the program added holds 0 in an older record, or the bound of its
/// range nearest to it, as in a record the program makes; not the lowest number of the range
/// (loft#3159).
/// @falsified-at caea887418 (`-32768 -128 -10 5 -30 0`)
#[test]
fn cell_an_added_narrow_field_holds_its_default() {
    upgrades(
        "added_narrow",
        "struct S { k: integer }\nstruct W { s: S }\nfn main() {\n  w = W { s: S { k: 4 } };\n  println(\"saved {store_persist_copy(w, \\\"a.store\\\")}\");\n}\n",
        "struct T { t: i16 }\nstruct S { k: integer, a: i16, b: i8, c: integer limit(-10, 10), d: integer limit(5, 300), e: integer limit(-30, -20), f: integer limit(100000, 200000), g: T }\nstruct W { s: S }\nfn main() {\n  w = W { s: S { k: 0 } };\n  if !store_load(w, \"a.store\") { println(\"not loaded\"); return; }\n  s = w.s;\n  println(\"{s.k} {s.a} {s.b} {s.c} {s.d} {s.e} {s.f} {s.g.t}\");\n}\n",
        "4 0 0 0 5 -20 100000 0\n",
    );
}

/// @FR-L-Upgrade-Null — a routine that never writes the field is told so at compile time; one that
/// writes it on some path, or hands the record on, is not, nor is a field that keeps its `?`.
/// @falsified-at caea887418 (no warning)
#[test]
fn a_routine_that_drops_a_stored_null_is_warned_about() {
    let dir = cell_dir("null_dropped");
    let program = |body: &str| {
        format!(
            "struct T {{ k: integer, i: i32, e: integer? }}\nstruct Old {{ i: i32?, e: integer? }}\nfn put(t: T) {{ t.i = 3; }}\nfn upgrade(from: Release, old: Old, item: T) {{ if from < \"2.0\" {{ {body} }} }}\nfn main() {{ t = T {{ k: 1, i: 2 }}; println(\"{{t.i}}\"); }}\n"
        )
    };
    for (body, warned) in [
        ("item.k = (old.i ?? 7) as integer;", true),
        ("println(\"{old.i} {item.i}\");", true),
        ("item.i = old.i ?? 7;", false),
        ("if old.i == null { item.i = 7; }", false),
        ("put(item);", false),
    ] {
        loft::file_access::write(dir.join("b.loft"), program(body)).unwrap();
        let (code, out, err) = run_loft(&dir, &["--interpret", "b.loft"]);
        assert!(
            code == 0
                && out == "2\n"
                && err
                    .matches("warning[upgrade-null-dropped]: `i` lost its `?`")
                    .count()
                    == usize::from(warned)
                && !err.contains("`e` lost"),
            "{body}: ({code})\n{out}\n{err}"
        );
    }
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// Case 7: the routine lives in a separate upgrade module, so the program's normal build
/// carries no code for it: `loft layout upgrade up.loft` brings the store forward once, and the
/// program, which has no routine, then reads it as its own.
#[test]
fn cell_a_routine_in_a_separate_upgrade_module() {
    let dir = write_store_as("skip_module", "1.0", &writer_v1(V1));
    manifest(&dir, "3.0", "");
    loft::file_access::write(dir.join("b.loft"), reader_s(V3)).unwrap();
    loft::file_access::write(
        dir.join("up.loft"),
        format!("{V3}{V3_ROUTINES}fn main() {{}}\n"),
    )
    .unwrap();
    let (code, out, err) = run_loft(&dir, &["layout", "upgrade", "up.loft", "a.store"]);
    assert_eq!(code, 0, "the upgrade module was refused:\n{out}\n{err}");
    reads(
        "skip_module",
        &dir,
        "200 10:1 20:4 30:7\n",
        "after the upgrade module ran",
    );
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// Case 4: a store older than the oldest release the program reads is refused naming the
/// release that bridges the gap — whether or not its layout changed — and is left byte for
/// byte as it was.
#[test]
fn cell_a_store_below_the_oldest_release_is_refused() {
    for (cell, reader_types) in [("below_same", V1), ("below_changed", V3)] {
        let dir = write_store_as(cell, "1.4", &writer_v1(V1));
        manifest(
            &dir,
            "3.0",
            "data_compatible_with = \"2.0\"\ndata_bridge = \"2.3\"\n",
        );
        let body = "  println(\"{len(s.items)}\");\n";
        loft::file_access::write(
            dir.join("b.loft"),
            format!(
                "{reader_types}{}fn main() {{\n  s = S {{}};\n  if !store_load(s, \"a.store\") {{ println(\"not loaded\"); return; }}\n{body}}}\n",
                if reader_types == V3 { V3_ROUTINES } else { "" }
            ),
        )
        .unwrap();
        let before = store_bytes(&dir);
        let reason = "this store was written by 1.4, and this program reads stores from 2.0 on; open it once with 2.3, then with this one";
        for mode in [&[][..], &["--native-c"][..]] {
            let mut args: Vec<&str> = mode.to_vec();
            args.push("b.loft");
            let (code, out, err) = run_loft(&dir, &args);
            assert!(
                code == 0 && out == "not loaded\n" && err.contains(reason),
                "{cell} {mode:?}: ({code})\n{out}\n{err}"
            );
        }
        let (code, out, err) = run_loft(&dir, &["layout", "upgrade", "b.loft", "a.store"]);
        assert!(
            code == 1 && err.contains(reason),
            "{cell}: ({code})\n{out}\n{err}"
        );
        assert!(
            store_bytes(&dir) == before,
            "{cell}: a refusal changed the store"
        );
        assert!(
            !loft::file_access::exists(dir.join("a.store.old")),
            "{cell}: nothing swapped"
        );
        let _ = loft::file_access::remove_dir_all(&dir);
    }
}

/// `@FR-L-Release` × `@FR-S-Format` — the release floor is asked before the image's placement
/// token is.  The image is `tests/golden/images/trie-edge-t1`, a trie written under placement
/// token 1 (loft#2241), which a whole load converts (`placement::TRIE_READS`); its sidecar is
/// given the `version=` line a release that records itself writes.
///   written by 1.4, reader reads from 2.0 on -> refused naming the bridge, both backends, and
///                                                the image left byte for byte as it was
///   written by 1.4, reader reads from 1.0 on -> loaded and converted: `5 1,2,3,4,5,`
///   no release recorded, reader reads from 2.0 -> predates the recording, loaded the same
/// Falsified with `Release::admits` answering `Ok` always: the first case loads.
#[test]
fn cell_an_older_token_image_meets_the_release_floor() {
    let images =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/images/trie-edge-t1");
    let golden = images.join("trie.store");
    let side = loft::file_access::read_to_string(images.join("trie.store.dschema")).unwrap();
    let recorded = side.replacen("slot=3\n", "slot=3\nversion=1.4\n", 1);
    assert!(
        recorded != side,
        "the golden sidecar's root block moved:\n{side}"
    );
    let reader = "struct EWord { w: text, v: integer }\nfn main() {\n  t: trie<EWord[w]> = [];\n  \
        if !store_load(t, \"a.store\") { println(\"not loaded\"); return; }\n  \
        s = \"\";\n  for e in t { s += \"{e.v},\"; }\n  println(\"{len(t)} {s}\");\n}\n";
    for (cell, sidecar, floor, expect) in [
        (
            "token_below",
            &recorded,
            "data_compatible_with = \"2.0\"\ndata_bridge = \"2.3\"\n",
            "not loaded\n",
        ),
        (
            "token_above",
            &recorded,
            "data_compatible_with = \"1.0\"\n",
            "5 1,2,3,4,5,\n",
        ),
        (
            "token_unrecorded",
            &side,
            "data_compatible_with = \"2.0\"\n",
            "5 1,2,3,4,5,\n",
        ),
    ] {
        let dir = cell_dir(cell);
        loft::file_access::write(
            dir.join("a.store"),
            loft::file_access::read(&golden).unwrap(),
        )
        .unwrap();
        loft::file_access::write(dir.join("a.store.dschema"), sidecar).unwrap();
        manifest(&dir, "3.0", floor);
        loft::file_access::write(dir.join("b.loft"), reader).unwrap();
        let before = store_bytes(&dir);
        let reason = "this store was written by 1.4, and this program reads stores from 2.0 on; open it once with 2.3, then with this one";
        for mode in [&[][..], &["--native-c"][..]] {
            let mut args: Vec<&str> = mode.to_vec();
            args.push("b.loft");
            let (code, out, err) = run_loft(&dir, &args);
            assert!(
                code == 0 && out == expect && (expect != "not loaded\n" || err.contains(reason)),
                "{cell} {mode:?}: ({code})\n{out}\n{err}"
            );
        }
        assert!(
            store_bytes(&dir) == before,
            "{cell}: reading the image changed it"
        );
        let _ = loft::file_access::remove_dir_all(&dir);
    }
}

/// `@FR-S-Inline` × `@FR-S-Format` — an inline hash written under placement 3 (each entry at its
/// bucket) with tombstones among its buckets reads right through a LAYOUT change: the converter
/// reads the old table only after the load's walk has made it dense.  The image is
/// `tests/golden/images/inline-removed-h3` (`inline-removed.loft`): keys 3i for i in 0..500,
/// those with i mod 4 = 1 removed, `n` = "n{i}"; the reader's `T` gains a field.
///   375 live: 500 − 125 removed; the lookups find all 375
///   nsum 1418: the live `n` lengths, 7·2 (i < 10) + 68·3 (i < 100) + 300·4
///   walk 280875: 3·Σi over the live i = 3·(124750 − 31125)
///   k 3 (i = 1) is gone, k 6 (i = 2) is there; an add and a remove keep 375
/// Read on both backends converting in memory, then after `loft layout upgrade`.  Falsified with
/// `hash::inline_densify` answering at once (the interpreter refuses the image: "not loaded"),
/// and again with `loft_h_inline_densify` alone (the C runtime refuses it).
#[test]
fn cell_an_older_inline_hash_upgrades() {
    let images = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden/images/inline-removed-h3");
    let dir = cell_dir("inline_h3");
    for f in ["inline.store", "inline.store.dschema"] {
        let to = dir.join(f.replace("inline", "a"));
        loft::file_access::write(to, loft::file_access::read(images.join(f)).unwrap()).unwrap();
    }
    let reader = reader(
        "struct T { k: integer, n: text, x: integer }\nstruct W { h: hash<T[k]> }\n",
        "  hits = 0; nsum = 0;\n  for i in 0..500 { e = w.h[i * 3]; if e != null { hits += 1; nsum += len(e.n); } }\n  \
         walk = 0; for t in w.h { walk += t.k; }\n  w.h += [T { k: 9999, n: \"z\", x: 1 }];\n  w.h[0] = null;\n  \
         println(\"{len(w.h)} {hits} {nsum} {walk} {w.h[3] == null} {w.h[6] != null} {store_verify(w)}\");\n",
    );
    loft::file_access::write(dir.join("b.loft"), &reader).unwrap();
    let expect = "375 375 1418 280875 true true true\n";
    let before = store_bytes(&dir);
    for when in ["converting in memory", "after the upgrade"] {
        for mode in ["--interpret", "--native"] {
            let (code, out, err) = run_loft(&dir, &[mode, "b.loft"]);
            assert!(
                code == 0 && out == expect,
                "{when} {mode}: ({code})\n{out}\n{err}"
            );
        }
        if when == "converting in memory" {
            assert!(
                store_bytes(&dir) == before,
                "a converting store_load changed the file"
            );
            let (code, out, err) = run_loft(&dir, &["layout", "upgrade", "b.loft", "a.store"]);
            assert_eq!(code, 0, "the upgrade was refused:\n{out}\n{err}");
        }
    }
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// Case 5: a store that records no release predates the recording and is read, as a sidecar
/// without a `schema=` line is — an existing store is never newly refused by a floor.
#[test]
fn cell_a_store_without_a_recorded_release_passes_the_floor() {
    let dir = write_store_as("below_unrecorded", "", &writer_v1(V1));
    let side = loft::file_access::read_to_string(dir.join("a.store.dschema")).unwrap();
    assert!(
        !side.contains("version="),
        "no manifest, no release:\n{side}"
    );
    manifest(&dir, "3.0", "data_compatible_with = \"2.0\"\n");
    loft::file_access::write(
        dir.join("b.loft"),
        format!("{V1}fn main() {{\n  s = S {{}};\n  if !store_load(s, \"a.store\") {{ println(\"not loaded\"); return; }}\n  println(\"{{len(s.items)}} {{s.tag}}\");\n}}\n"),
    )
    .unwrap();
    reads("below_unrecorded", &dir, "3 ab\n", "unrecorded release");
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// Case 10: `Release` orders releases by number and compares against the text of one.
#[test]
fn version_orders_releases_by_number() {
    let dir = cell_dir("version_order");
    loft::file_access::write(
        dir.join("b.loft"),
        "fn main() {\n  a = Release { major: 10 };\n  b = Release { major: 9, minor: 2, patch: 7 };\n  println(\"{a > b} {a < \\\"9.0\\\"} {b < \\\"9.10\\\"} {a >= \\\"10\\\"} {b}\");\n}\n",
    )
    .unwrap();
    reads("version_order", &dir, "true false true true 9.2.7\n", "");
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// A conversion that stops part way — here on a duplicate under the new key, after the root
/// already owed `b` its computed default — leaves nothing owed: the drain after the refused
/// `store_load` must not fill a record of the store the conversion released.  Before, both
/// backends wrote into freed memory and died at exit (`unaligned tcache chunk detected`).
#[test]
fn cell_a_conversion_refused_part_way_leaves_nothing_owed() {
    let writer = "struct T { k: integer, n: text }\nstruct W { a: integer, h: hash<T[k]> }\nfn main() {\n  w = W { a: 21 };\n  for i in 0..4 { w.h += [T { k: i + 1, n: \"n{i % 2}\" }]; }\n  println(\"saved {store_persist_copy(w, \\\"a.store\\\")}\");\n}\n";
    let dir = write_store("refused_part_way", writer);
    loft::file_access::write(
        dir.join("b.loft"),
        "struct T { k: integer, n: text, m: integer = $.k * 1000 }\nstruct W { a: integer, b: integer = $.a * 2, h: hash<T[n]> }\nfn main() {\n  w = W {};\n  ok = store_load(w, \"a.store\");\n  println(\"ok={ok} a={w.a} b={w.b} len={len(w.h)}\");\n}\n",
    )
    .unwrap();
    for mode in [&[][..], &["--native-c"][..]] {
        let mut args: Vec<&str> = mode.to_vec();
        args.push("b.loft");
        let (code, out, err) = run_loft(&dir, &args);
        assert!(
            code == 0
                && out == "ok=false a=0 b=0 len=0\n"
                && err.contains("share the key [\"n0\"]")
                && !err.contains("tcache"),
            "{mode:?}: ({code})\n{out}\n{err}"
        );
    }
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// The in-process case: a live rebuild checks the next build against the running world, whose
/// sidecar records the EXACT release of the instance that runs it.  The same decision as a
/// load: built as a later release with a routine, the world converts; without one the drop and
/// the add are refused naming that release; rebuilt as the SAME release (the edit loop) the
/// routine does not run, and the one-step rule stands.  `--check` on both backends.
#[test]
fn cell_a_rebuild_decides_the_routine_by_the_worlds_release() {
    let writer = "struct W { events: integer, name: text }\nfn main() {\n  w = W { events: 3, name: \"abcd\" };\n  println(\"saved {store_persist_copy(w, \\\"a.store\\\")}\");\n}\n";
    let dir = write_store_as("rebuild_release", "1.0", writer);
    let side = loft::file_access::read_to_string(dir.join("a.store.dschema")).unwrap();
    assert!(
        side.contains("\nversion=1.0\n"),
        "the world records its release:\n{side}"
    );
    let check = |version: &str, src: &str, native: bool| -> (i32, String) {
        manifest(&dir, version, "");
        loft::file_access::write(dir.join("next.loft"), src).unwrap();
        let mut args = vec!["--check"];
        if native {
            args.push("--native-c");
        }
        args.push("next.loft");
        let out = loft::platform::process::harness_command(loft_bin())
            .args(&args)
            .current_dir(&dir)
            .env("LOFT_TIMEOUT", "120")
            .env("LOFT_CHECK_WORLD", dir.join("a.store.dschema"))
            .output()
            .expect("loft runs");
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let types = "struct W { events: integer, label: integer }\n";
    let routine = "struct WOld { name: text }\nfn upgrade(from: Release, old: WOld, item: W) { item.label = len(old.name) }\n";
    let main = "fn main() {\n  w = W { events: 0 };\n  println(\"{w.events}\");\n}\n";
    for native in [false, true] {
        let (code, err) = check("2.0", &format!("{types}{routine}{main}"), native);
        assert!(
            code == 0 && err.contains("the running world converts to this build"),
            "native={native}: a later release with a routine takes over ({code}):\n{err}"
        );
        let (code, err) = check("2.0", &format!("{types}{main}"), native);
        assert!(
            code == 1
                && err.contains("the store was written by 1.0")
                && err.contains("looks like a rename"),
            "native={native}: without a routine the build is refused ({code}):\n{err}"
        );
        let (code, err) = check("1.0", &format!("{types}{routine}{main}"), native);
        assert!(
            code == 1 && err.contains("looks like a rename") && !err.contains("written by"),
            "native={native}: the same release keeps the one-step rule ({code}):\n{err}"
        );
    }
    let _ = loft::file_access::remove_dir_all(&dir);
}

// ── Step 9: the baseline records where a computed field's value comes from ─────────────────
//
// `loft layout accept` writes, beside the layout, the stored fields each computed field's
// default reads and the release that started computing it (`@FR-L-Upgrade-Source`).  A later
// release that drops one of them is refused by `loft layout check` — at the edit, before any
// store meets it — unless an `upgrade` routine for the struct or a floor at that release says
// what happens to older stores.

/// `loft layout <sub> prog.loft` in `dir` as release `version` with extra manifest lines.
fn layout_as(
    dir: &std::path::Path,
    sub: &str,
    version: &str,
    extra: &str,
    src: &str,
) -> (i32, String) {
    manifest(dir, version, extra);
    loft::file_access::write(dir.join("prog.loft"), src).unwrap();
    let (code, out, err) = run_loft(dir, &["layout", sub, "prog.loft"]);
    (code, format!("{out}{err}"))
}

const SRC_V2: &str = "struct Inner { label: text, size: integer }\npub struct Item { id: integer, note: text, inner: Inner, count: integer = len($.inner.label), tag: integer = len($.note) }\nfn main() {}\n";
const SRC_V3: &str = "struct Inner { size: integer }\npub struct Item { id: integer, note: text, inner: Inner, count: integer, tag: integer }\nfn main() {}\n";

/// Cases 2 and 7: the sources are recorded, and a drop across records is refused naming the
/// dropped field, the computed one and the release; the in-record case (`note`, cell below)
/// is the same check.
#[test]
fn layout_check_refuses_a_dropped_source() {
    let dir = cell_dir("src_cross");
    let (code, out) = layout_as(&dir, "accept", "2.0", "", SRC_V2);
    assert_eq!(code, 0, "{out}");
    let lock = loft::file_access::read_to_string(dir.join("layout.lock")).unwrap();
    assert!(
        lock.contains("\nversion=2.0\n")
            && lock.contains(
                "--sources--\nItem.count <- inner.label since 2.0\nItem.tag <- note since 2.0\n"
            ),
        "the baseline records the sources:\n{lock}"
    );
    let (code, out) = layout_as(&dir, "check", "3.0", "", SRC_V3);
    assert!(
        code == 1
            && out.contains("refused: Inner.label is dropped, and 2.0 computes Item.count from it")
            && out.contains("fn upgrade(from: Release, old: <the old fields>, item: Item)")
            && out.contains("raise `data_compatible_with` to \"2.0\"")
            && !out.contains("Item.tag from it"),
        "({code})\n{out}"
    );
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// Case 1, and cases 3 and 4: the in-record drop is refused too, and each cure clears it — a
/// routine for the struct, or a floor at the release that started computing the field.
#[test]
fn layout_check_dropped_source_is_cured_by_a_routine_or_the_floor() {
    let dir = cell_dir("src_cures");
    assert_eq!(layout_as(&dir, "accept", "2.0", "", SRC_V2).0, 0);
    let v3 = "struct Inner { label: text, size: integer }\npub struct Item { id: integer, inner: Inner, count: integer, tag: integer }\nfn main() {}\n";
    let (code, out) = layout_as(&dir, "check", "3.0", "", v3);
    assert!(
        code == 1
            && out.contains("refused: Item.note is dropped, and 2.0 computes Item.tag from it"),
        "in-record ({code})\n{out}"
    );
    let routine = "struct ItemOld { note: text }\nfn upgrade(from: Release, old: ItemOld, item: Item) { if from < \"2.0\" { item.tag = len(old.note) } }\n";
    let (code, out) = layout_as(&dir, "check", "3.0", "", &format!("{v3}{routine}"));
    assert!(
        code == 0 && !out.contains("refused"),
        "a routine cures it ({code})\n{out}"
    );
    let (code, out) = layout_as(&dir, "check", "3.0", "data_compatible_with = \"2.0\"\n", v3);
    assert!(
        code == 0 && !out.contains("refused"),
        "the floor cures it ({code})\n{out}"
    );
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// Case 5: a line keeps the release that FIRST recorded it across later accepts, so the floor
/// is compared with when the value started being computed; and case 6, a drop nothing was
/// computed from is a plain removal.
#[test]
fn layout_check_source_release_carries_forward() {
    let dir = cell_dir("src_since");
    assert_eq!(layout_as(&dir, "accept", "2.0", "", SRC_V2).0, 0);
    assert_eq!(layout_as(&dir, "accept", "2.3", "", SRC_V2).0, 0);
    let lock = loft::file_access::read_to_string(dir.join("layout.lock")).unwrap();
    assert!(
        lock.contains("\nversion=2.3\n") && lock.contains("Item.count <- inner.label since 2.0\n"),
        "the release a line started in is kept:\n{lock}"
    );
    let (code, out) = layout_as(
        &dir,
        "check",
        "3.0",
        "data_compatible_with = \"2.3\"\n",
        SRC_V3,
    );
    assert!(
        code == 0 && !out.contains("refused"),
        "floor 2.3 >= 2.0 ({code})\n{out}"
    );
    let (code, out) = layout_as(
        &dir,
        "check",
        "3.0",
        "data_compatible_with = \"1.5\"\n",
        SRC_V3,
    );
    assert!(
        code == 1 && out.contains("2.0 computes Item.count"),
        "floor 1.5 < 2.0 ({code})\n{out}"
    );
    // Dropping `size`, which no default reads, is a plain removal.
    let v3b = "struct Inner { label: text }\npub struct Item { id: integer, note: text, inner: Inner, count: integer = len($.inner.label), tag: integer = len($.note) }\nfn main() {}\n";
    let (code, out) = layout_as(&dir, "check", "3.0", "", v3b);
    assert!(
        code == 0 && out.contains("Inner.size removed") && !out.contains("refused"),
        "an unrelated drop ({code})\n{out}"
    );
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// The same check, at compile time: an ordinary run of the program warns at the stored type's
/// declaration (`layout-upgrade-refused`) and still runs.  The cells: a dropped source and a
/// changed field type each warn, a routine or an unchanged layout is silent, and the warning
/// survives a warm program cache and goes when the baseline does.
#[test]
fn parser_warns_on_an_upgrade_the_baseline_refuses() {
    let dir = cell_dir("parse_warn");
    assert_eq!(layout_as(&dir, "accept", "2.0", "", SRC_V2).0, 0);
    let run = |src: &str| {
        loft::file_access::write(dir.join("prog.loft"), src).unwrap();
        let (code, out, err) = run_loft(&dir, &["prog.loft"]);
        (code, format!("{out}{err}"))
    };
    manifest(&dir, "3.0", "");
    let lost = "Inner.label is dropped, and 2.0 computes Item.count from it";
    let (code, out) = run(SRC_V3);
    assert!(
        code == 0
            && out.contains("warning[layout-upgrade-refused]")
            && out.contains(lost)
            && out.contains("prog.loft:2:"),
        "a dropped source warns at `struct Item` and the program runs ({code})\n{out}"
    );
    let (code, again) = run(SRC_V3);
    assert!(
        code == 0 && again.contains(lost),
        "a warm program cache replays it ({code})\n{again}"
    );
    let changed = SRC_V2.replace("size: integer", "size: text");
    let (code, out) = run(&changed);
    assert!(
        code == 0 && out.contains("warning[layout-upgrade-refused]") && out.contains("Inner.size"),
        "a changed field type warns ({code})\n{out}"
    );
    let (code, out) = run(SRC_V2);
    assert!(
        code == 0 && !out.contains("layout-upgrade-refused"),
        "an unchanged layout is silent ({code})\n{out}"
    );
    let routine = "struct ItemOld { note: text }\nfn upgrade(from: Release, old: ItemOld, item: Item) { if from < \"2.0\" { item.count = len(old.note) } }\n";
    let (code, out) = run(&format!("{SRC_V3}{routine}"));
    assert!(
        code == 0 && !out.contains(lost),
        "a routine for the struct cures the dropped source ({code})\n{out}"
    );
    loft::file_access::remove_file(dir.join("layout.lock")).unwrap();
    let (code, out) = run(SRC_V3);
    assert!(
        code == 0 && !out.contains("layout-upgrade-refused"),
        "without a baseline nothing warns, warm cache or not ({code})\n{out}"
    );
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// Only a type whose values outlive the program warns: one a store call hands over, one such
/// a type holds (here through a vector), and a `pub` one, which a library's user may store.
/// A type nothing stores stays silent, unless a store call takes an untyped `reference`,
/// which could be any type.  `loft layout check` draws the same line.
#[test]
fn parser_warns_only_for_types_that_outlive_the_program() {
    let dir = cell_dir("parse_survive");
    let base = "struct World { items: vector<Item> }\nstruct Item { id: integer, label: text }\n\
                struct Popup { text: text, ttl: integer }\n\
                fn save(w: World) -> boolean { store_persist_copy(w, \"w.db\") }\nfn main() {}\n";
    assert_eq!(layout_as(&dir, "accept", "2.0", "", base).0, 0);
    let lock = loft::file_access::read_to_string(dir.join("layout.lock")).unwrap();
    assert!(
        lock.contains("Item") && !lock.contains("Popup"),
        "the baseline holds the stored types only:\n{lock}"
    );
    let run = |src: &str| {
        let (code, out) = layout_as(&dir, "check", "3.0", "", src);
        let (_, run_out, run_err) = run_loft(&dir, &["prog.loft"]);
        (code, out, format!("{run_out}{run_err}"))
    };
    let popup = base.replace("ttl: integer", "ttl: text");
    let (code, out, warn) = run(&popup);
    assert!(
        code == 0 && !out.contains("refused") && !warn.contains("layout-upgrade-refused"),
        "a type nothing stores is silent ({code})\n{out}\n{warn}"
    );
    let (code, out, warn) = run(&base.replace("label: text", "label: integer"));
    assert!(
        code == 1 && out.contains("Item.label") && warn.contains("layout-upgrade-refused"),
        "a type the stored world holds warns ({code})\n{out}\n{warn}"
    );
    // Each of the two below is its own 2.0 release, in which Popup outlived the program too:
    // a release whose stores never held a Popup has none to convert.
    let keep = "fn keep(r: reference) -> boolean { store_persist_copy(r, \"r.db\") }\n";
    assert_eq!(
        layout_as(&dir, "accept", "2.0", "", &format!("{base}{keep}")).0,
        0
    );
    let (code, _, warn) = run(&format!("{popup}{keep}"));
    assert!(
        code == 1 && warn.contains("layout-upgrade-refused") && warn.contains("Popup.ttl"),
        "an untyped store call counts every type ({code})\n{warn}"
    );
    let public = |src: &str| src.replace("struct Popup", "pub struct Popup");
    assert_eq!(layout_as(&dir, "accept", "2.0", "", &public(base)).0, 0);
    let (code, _, warn) = run(&public(&popup));
    assert!(
        code == 1 && warn.contains("layout-upgrade-refused") && warn.contains("Popup.ttl"),
        "a pub type counts ({code})\n{warn}"
    );
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// `loft package` does not release over the warning: it stops before recording a new
/// baseline, so the one the refusal is measured against stays.
#[test]
fn loft_package_refuses_an_upgrade_the_baseline_refuses() {
    let dir = cell_dir("pkg_refuse");
    let write = |version: &str, src: &str| {
        loft::file_access::write(
            dir.join("loft.toml"),
            format!("[package]\nname = \"cellpkg\"\nversion = \"{version}\"\nloft = \">=0.8\"\n"),
        )
        .unwrap();
        loft::file_access::create_dir_all(dir.join("src")).unwrap();
        loft::file_access::write(dir.join("src/cellpkg.loft"), src).unwrap();
    };
    write(
        "2.0",
        "pub struct Item { pub id: integer, pub label: text, pub count: integer = len($.label) }\n",
    );
    let (code, out, err) = run_loft(&dir, &["package", "."]);
    assert!(
        loft::file_access::exists(dir.join("layout.lock")),
        "2.0 records its baseline ({code})\n{out}\n{err}"
    );
    write(
        "3.0",
        "pub struct Item { pub id: integer, pub count: integer }\n",
    );
    let (code, out, err) = run_loft(&dir, &["package", "."]);
    let lock = loft::file_access::read_to_string(dir.join("layout.lock")).unwrap();
    assert!(
        code != 0
            && err.contains("Item.label is dropped, and 2.0 computes Item.count from it")
            && lock.contains("\nversion=2.0\n"),
        "3.0 is refused and the 2.0 baseline stays ({code})\n{out}\n{err}\n{lock}"
    );
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// A library release records its baseline: `loft package` writes `layout.lock` beside
/// `loft.toml` — where it is committed, unlike the cache directory `.loft/` — with the
/// release and the sources, before the tarball; `--tarball-only`, a byte comparison, writes
/// nothing.
#[test]
fn loft_package_records_the_release_baseline() {
    let dir = cell_dir("pkg_baseline");
    loft::file_access::write(
        dir.join("loft.toml"),
        "[package]\nname = \"cellpkg\"\nversion = \"2.0\"\nloft = \">=0.8\"\n",
    )
    .unwrap();
    loft::file_access::create_dir_all(dir.join("src")).unwrap();
    loft::file_access::write(
        dir.join("src/cellpkg.loft"),
        "pub struct Item { pub id: integer, pub label: text, pub count: integer = len($.label) }\n",
    )
    .unwrap();
    let (code, out, err) = run_loft(&dir, &["package", "--tarball-only", "."]);
    assert_eq!(code, 0, "tarball-only:\n{out}\n{err}");
    assert!(
        !loft::file_access::exists(dir.join("layout.lock")),
        "a byte comparison records nothing"
    );
    let _ = run_loft(&dir, &["package", "."]);
    let lock = loft::file_access::read_to_string(dir.join("layout.lock"))
        .unwrap_or_else(|_| panic!("no layout.lock beside loft.toml"));
    assert!(
        lock.contains("\nversion=2.0\n")
            && lock.contains("--sources--\nItem.count <- label since 2.0\n"),
        "the release's baseline:\n{lock}"
    );
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// An application releases the same way: a manifest with no `[library]` section, its program
/// at the default entry, `loft package` records the baseline of the types that program reaches.
#[test]
fn loft_package_records_an_applications_baseline() {
    let dir = cell_dir("app_baseline");
    loft::file_access::write(
        dir.join("loft.toml"),
        "[package]\nname = \"cellgame\"\nversion = \"0.0.2\"\nloft = \">=0.8\"\n",
    )
    .unwrap();
    loft::file_access::create_dir_all(dir.join("src")).unwrap();
    loft::file_access::write(
        dir.join("src/cellgame.loft"),
        "struct Unit { id: integer, hp: integer, hp_max: integer = $.hp }\n\
         fn save(u: Unit) -> boolean { store_persist_copy(u, \"units.db\") }\n\
         fn main() { u = Unit { id: 1, hp: 5 }; println(\"{u.hp_max}\"); }\n",
    )
    .unwrap();
    let _ = run_loft(&dir, &["package", "."]);
    let lock = loft::file_access::read_to_string(dir.join("layout.lock"))
        .unwrap_or_else(|_| panic!("no layout.lock beside the application's loft.toml"));
    assert!(
        lock.contains("\nversion=0.0.2\n") && lock.contains("Unit.hp_max <- hp since 0.0.2\n"),
        "the application's baseline:\n{lock}"
    );
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// `@FR-L-OutOfLine` (@C159, S7) — a stored type that gains a field of its own type takes it
/// absent (a child record number 0), and one that loses it drops the subtree with it; neither
/// is a rename or a changed kind.
#[test]
fn an_added_or_removed_child_field_upgrades() {
    let without = "struct T { k: integer, n: text }\nstruct W { items: hash<T[k]> }\n";
    let with = "struct T { k: integer, n: text, next: T? }\nstruct W { items: hash<T[k]> }\n";
    let (ok, text) = verdict(without, with, "W");
    assert!(ok, "a child added is an upgrade:\n{text}");
    assert!(
        text.contains("T.next added"),
        "named as an added field:\n{text}"
    );
    let (ok, text) = verdict(with, without, "W");
    assert!(ok, "a child removed is an upgrade:\n{text}");
    assert!(text.contains("T.next"), "named as a removed field:\n{text}");
}

// Guards the finding written up in doc/security/2026-11-c-layout-reader-overflow.md.
/// A struct with more fields of one type than the layout has types, four times over: 60 texts
/// in a layout of five types.  The C converter's walk of the types a type reaches kept a work
/// stack of `count * 4 + 8` entries and pushed a field's type once per FIELD that named it, so
/// this layout wrote 32 entries past it.  The store converts — `a = 5` carried, the added `b`
/// its zero, three items, the third item's first text `x2` — and under the compiled leg's
/// allocator the overrun is what stops it.
///
/// @falsified-at: 4e992f30d — by hand: the walk pushed per field again, marked on pop, on a
/// stack of `count * 4 + 8` → the compiled leg crashed (signal 5) converting the store.
#[test]
fn cell_a_struct_wider_than_its_layout_has_types() {
    let texts: String = (0..60).map(|i| format!(", t{i:02}: text")).collect();
    let t = format!("struct T {{ k: integer{texts} }}\n");
    let writer = format!(
        "{t}struct W {{ a: integer, items: vector<T> }}\nfn main() {{\n  w = W {{ a: 5 }};\n  for i in 0..3 {{ w.items += [T {{ k: i + 1, t00: \"x{{i}}\" }}]; }}\n  println(\"saved {{store_persist_copy(w, \\\"a.store\\\")}}\");\n}}\n"
    );
    upgrades(
        "wide",
        &writer,
        &reader(
            &format!("{t}struct W {{ a: integer, items: vector<T>, b: integer }}\n"),
            "  println(\"{w.a} {w.b} {len(w.items)} {w.items[2].t00}\");\n",
        ),
        "5 0 3 x2\n",
    );
}

// Guards the finding written up in doc/security/2026-11-c-layout-reader-overflow.md.
/// A sidecar that states one field's index group twice: the second statement replaces the
/// first, as each backend's layout reader keeps the last fact it reads.  The first statement
/// here names 400 members and the second one, so a reader that kept counting from the first
/// writes 400 entries past the room it made for the second.  The store converts on both
/// backends — `a = 5` carried, the added `b` its zero, two items, item 2's name `two` — and the
/// compiled leg, rebuilt under AddressSanitizer where `cc` has one, converts without a report.
///
/// @falsified-at: 4e992f30d — by hand: the second `group=` no longer frees the first nor resets
/// its count → AddressSanitizer: heap-buffer-overflow, a WRITE in `loft_ld_facts` (the plain
/// compiled leg passes: without the sanitizer the overrun shows nothing).
#[test]
fn cell_a_repeated_group_fact_replaces_the_first() {
    let types = "struct T { k: integer, n: text }\nstruct W { a: integer, items: hash<T[k]>, by_n: index<T[n]>";
    let writer = format!(
        "{types} }}\nfn main() {{\n  w = W {{ a: 5 }};\n  w.items += [T {{ k: 1, n: \"one\" }}, T {{ k: 2, n: \"two\" }}];\n  println(\"saved {{store_persist_copy(w, \\\"a.store\\\")}}\");\n}}\n"
    );
    let dir = write_store("repeated_group", &writer);
    let side = loft::file_access::read_to_string(dir.join("a.store.dschema")).unwrap();
    let fact = "W.items\tgroup=2\n";
    assert!(side.contains(fact), "the sidecar states the group:\n{side}");
    let long = vec!["2"; 400].join(",");
    let side = side.replacen(fact, &format!("W.items\tgroup={long}\n{fact}"), 1);
    loft::file_access::write(dir.join("a.store.dschema"), &side).unwrap();
    loft::file_access::write(
        dir.join("b.loft"),
        reader(
            &format!("{types}, b: integer }}\n"),
            "  println(\"{w.a} {w.b} {len(w.items)} {w.items[2].n}\");\n",
        ),
    )
    .unwrap();
    let expect = "5 0 2 two\n";
    reads("repeated_group", &dir, expect, "a group stated twice");
    if !common::c_sanitized::available(&dir) {
        eprintln!("skipped the sanitized leg: no AddressSanitizer runtime for cc here");
    } else {
        let c = common::c_sanitized::emit(&dir, &dir.join("b.loft"));
        let exe = common::c_sanitized::build(&c, &c);
        let run =
            common::c_sanitized::run(&exe, &[], &dir, &[], std::time::Duration::from_secs(120));
        assert!(
            run.code == Some(0) && run.out == expect && !run.reported(),
            "the sanitized reader: {:?}\n{}\n{}",
            run.code,
            run.out,
            run.err
        );
    }
    let _ = loft::file_access::remove_dir_all(&dir);
}

// The name a store records for a library type depends on what else its WRITER
// loaded: the second definition of a name registers as `lib::Name` (`typedef::fill_database`),
// so `assets`' `Scene`, written beside `mesh3d`'s, is `assets::Scene` in the sidecar, and
// `assets`' own hosted unit, compiled alone, calls it `Scene`.  A library qualifier one side
// lacks names the same type; the fields decide the rest.

/// Write library `name` under `libs`: a manifest and `src/<name>.loft` holding `src`.
fn lib_package(libs: &std::path::Path, name: &str, src: &str) {
    let dir = libs.join(name);
    loft::file_access::create_dir_all(dir.join("src")).unwrap();
    loft::file_access::write(
        dir.join("loft.toml"),
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nloft = \">=0.8\"\n\n[library]\nentry = \"src/{name}.loft\"\n"),
    )
    .unwrap();
    loft::file_access::write(dir.join("src").join(format!("{name}.loft")), src).unwrap();
}

const OTHER_SCENE: &str =
    "pub struct Scene { pub a_x: integer }\npub fn mk_a() -> Scene { Scene { a_x: 3 } }\n";
const PACK_LIB: &str = "pub struct Scene { pub sc_name: text, pub sc_w: integer }\npub struct Pack { pub scenes: vector<Scene> }\npub fn first_w(p: Pack) -> integer { p.scenes[0].sc_w }\n";
const PACK_READER: &str = "use pack;\nfn main() {\n  p = pack::Pack {};\n  if !store_load(p, \"a.store\") { println(\"not loaded\"); return; }\n  println(\"{pack::first_w(p)}\");\n}\n";

/// The store a program that loads BOTH libraries writes: `pack`'s `Scene` is the second
/// definition of the name, so the sidecar records it as `pack::Scene`.
fn write_beside_another_scene(name: &str) -> std::path::PathBuf {
    let dir = cell_dir(name);
    let libs = dir.join("libs");
    lib_package(&libs, "early", OTHER_SCENE);
    lib_package(&libs, "pack", PACK_LIB);
    loft::file_access::write(
        dir.join("a.loft"),
        "use early;\nuse pack;\nfn main() {\n  e = early::mk_a();\n  p = pack::Pack {};\n  p.scenes += [pack::Scene { sc_name: \"s\", sc_w: 7 }];\n  println(\"saved {store_persist_copy(p, \\\"a.store\\\")} {e.a_x}\");\n}\n",
    )
    .unwrap();
    let libs = libs.to_string_lossy().into_owned();
    let (code, out, err) = run_loft(&dir, &["--lib", &libs, "--interpret", "a.loft"]);
    assert!(
        code == 0 && out.contains("saved true"),
        "{name}: the writer failed ({code}):\n{out}\n{err}"
    );
    let side = loft::file_access::read_to_string(dir.join("a.store.dschema")).unwrap();
    assert!(
        side.contains("pack::Scene"),
        "the writer records the qualified name:\n{side}"
    );
    dir
}

/// A program that loads only `pack` reads it on both backends: its `Scene` is bare, and a
/// library qualifier one side lacks names the same type.
#[test]
fn cell_a_store_written_beside_another_same_named_type_reads_without_it() {
    let dir = write_beside_another_scene("lib_qualifier");
    loft::file_access::write(dir.join("b.loft"), PACK_READER).unwrap();
    let libs = dir.join("libs").to_string_lossy().into_owned();
    for mode in [&[][..], &["--native-c"][..]] {
        let mut args: Vec<&str> = vec!["--lib", &libs];
        args.extend_from_slice(mode);
        args.push("b.loft");
        let (code, out, err) = run_loft(&dir, &args);
        assert_eq!(
            (code, out.as_str()),
            (0, "7\n"),
            "{mode:?}: the reader saw\n{out}\n{err}"
        );
    }
}

/// The qualifier is all the name rule forgives: a `Scene` whose field changed kind is still
/// refused, by the field.
#[test]
fn cell_a_qualified_type_whose_field_changed_is_still_refused() {
    let dir = write_beside_another_scene("lib_qualifier_changed");
    let libs2 = dir.join("libs2");
    lib_package(
        &libs2,
        "pack",
        &PACK_LIB
            .replace("pub sc_w: integer", "pub sc_w: text")
            .replace(
                "-> integer { p.scenes[0].sc_w }",
                "-> text { p.scenes[0].sc_w }",
            ),
    );
    loft::file_access::write(dir.join("b.loft"), PACK_READER).unwrap();
    let libs2 = libs2.to_string_lossy().into_owned();
    for mode in [&[][..], &["--native-c"][..]] {
        let mut args: Vec<&str> = vec!["--lib", &libs2];
        args.extend_from_slice(mode);
        args.push("b.loft");
        let (code, out, err) = run_loft(&dir, &args);
        assert!(
            code == 0 && out.starts_with("not loaded"),
            "{mode:?}: a changed field was read ({code}):\n{out}\n{err}"
        );
    }
}

// Guards the finding written up in doc/security/2026-11-lone-nul-text-read-as-null.md.
/// `@FR-L-Null-Text` × `@FR-S-Format`, `@C171` — an image written while a null text was stored as a
/// record holding one NUL byte still reads every such slot as null.  The image is
/// `tests/golden/images/null-text-n0` (`tests/golden/images/null-text.loft`): a nullable and a
/// plain field, a nested field, a vector element and a hash, sorted and index key, each null,
/// beside `""` and a present text — seven NUL records, one per place.  Read whole, on the
/// interpreter and on the C:
///   fields, element    -> `N N '' 'a' N 7 | 'a' N ''`
///   hash lookups       -> the null key finds 1, `""` 2, `b` 3
///   sorted and index   -> walked null first: `N '' 'b'`
/// and the reading leaves the image's bytes as they were.
/// Falsified with `schema_sidecar::nul_is_null` answering false: every null reads back as a
/// one-NUL text and the null hash key is not found (`' ' ' ' '' 'a' ' ' 7 | … | -123 | …`).
#[test]
fn cell_an_image_holding_the_nul_record_reads_null() {
    let images =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/images/null-text-n0");
    let reader = r#"struct NT { k: text, v: integer }
struct NS { k: text, v: integer }
struct NI { k: text, v: integer }
struct NInner { t: text?, n: integer }
struct NRoot {
  opt: text?, plain: text, empty: text, here: text, inner: NInner,
  elems: vector<text?>, h: hash<NT[k]>, s: sorted<NS[k]>, i: index<NI[k]>
}
fn show(t: text?) -> text { if t == null { "N" } else { "'" + t + "'" } }
fn main() {
  e = "";
  r = NRoot { opt: e, plain: e, empty: e, here: e, inner: NInner { t: e, n: 0 }, elems: [], h: [], s: [], i: [] };
  if !store_load(r, "a.store") { println("not loaded"); return; }
  nt: text? = null;
  b = "b";
  out = "{show(r.opt)} {show(r.plain)} {show(r.empty)} {show(r.here)} {show(r.inner.t)} {r.inner.n} |";
  for x in r.elems { out += " {show(x)}"; }
  out += " | {r.h[nt].v ?? -1}{r.h[e].v ?? -1}{r.h[b].v ?? -1} |";
  for x in r.s { out += " {show(x.k)}"; }
  out += " |";
  for x in r.i { out += " {show(x.k)}"; }
  println(out);
}
"#;
    let expect = "N N '' 'a' N 7 | 'a' N '' | 123 | N '' 'b' | N '' 'b'\n";
    let dir = cell_dir("nul_record");
    for name in ["root.store", "root.store.dschema"] {
        let to = name.replacen("root", "a", 1);
        loft::file_access::write(
            dir.join(to),
            loft::file_access::read(images.join(name)).unwrap(),
        )
        .unwrap();
    }
    loft::file_access::write(dir.join("b.loft"), reader).unwrap();
    let before = store_bytes(&dir);
    for mode in [&["--interpret"][..], &["--native-c"][..]] {
        let mut args: Vec<&str> = mode.to_vec();
        args.push("b.loft");
        let (code, out, err) = run_loft(&dir, &args);
        assert!(
            code == 0 && out == expect,
            "{mode:?}: ({code})\n{out}\n{err}"
        );
    }
    assert!(store_bytes(&dir) == before, "reading the image changed it");
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// `@FR-S-Sound`, `@FR-M-Unit` — a variant without fields and with a method is stored as
/// itself, and a store whose layout gives it no size is converted.
///
/// Such a variant had no tag in the layout and size 0 (loft#3042).  A check that asked every
/// type of a layout for a size refused such a store.
///
/// Expected, fixed in advance: each variant answers its own number (1, 7, or its side squared)
/// as a field, in a vector and in a keyed record.  The image release 2026.12.0 wrote of the
/// same values (`tests/golden/images/unit-variant.loft`) holds tag 0 for each one without
/// fields: those read as null, and all else as it was written.
///
/// @falsified-at: 7ed71edc8c — under the earlier layout `store_load` refused on both backends:
/// "the type `Dot` has no size"; the store as written answered null for `Dot` and `Gap`.
#[test]
fn a_variant_without_fields_and_with_a_method_is_carried() {
    let types = |extra: &str| {
        format!(
            r#"enum Mix {{ Dot, Sq {{ side: integer }}, Gap }}
fn area(self: Dot) -> integer {{ 1 }}
fn area(self: Sq) -> integer {{ self.side * self.side }}
fn area(self: Gap) -> integer {{ 7 }}
struct R {{ k: integer, m: Mix }}
struct W {{ a: integer, {extra}one: Mix, two: Mix, v: vector<Mix>, h: hash<R[k]> }}
"#
        )
    };
    let writer = types("")
        + r#"fn main() {
  w = W { a: 5, one: Mix.Gap, two: Sq { side: 4 } };
  w.v = [Mix.Gap, Sq { side: 3 }, Mix.Dot];
  w.h += [R { k: 1, m: Mix.Gap }, R { k: 2, m: Sq { side: 6 } }];
  println("saved {store_persist_copy(w, "a.store")}");
}
"#;
    let reader = types("z: integer, ")
        + r#"fn main() {
  w = W { one: Mix.Dot, two: Mix.Dot };
  println("{store_load(w, "a.store")} {w.a} {w.z} {w.one.area()} {w.two.area()}");
  for m in w.v { print("{m.area()} "); }
  println("{w.h[1]!.m.area()} {w.h[2]!.m.area()}");
}
"#;
    let name = "variant_without_fields";
    upgrades(name, &writer, &reader, "true 5 0 7 16\n7 9 1 7 36\n");

    let images = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden/images/unit-variant-2026.12.0");
    let dir = cell_dir("variant_without_fields_golden");
    for file in ["root.store", "root.store.dschema"] {
        loft::file_access::write(
            dir.join(file.replacen("root", "a", 1)),
            loft::file_access::read(images.join(file)).unwrap(),
        )
        .unwrap();
    }
    let layout = loft::file_access::read_to_string(dir.join("a.store.dschema")).unwrap();
    assert!(
        layout.contains("Dot\tsize=0\tenumvalue[1]{}"),
        "the earlier layout:\n{layout}"
    );
    let whole = types("z: integer, ")
        + r#"fn main() {
  w = W { one: Mix.Dot, two: Mix.Dot };
  println("{store_load(w, "a.store")} {store_verify(w)} {w}");
}
"#;
    loft::file_access::write(dir.join("b.loft"), whole).unwrap();
    reads(
        "variant_without_fields_golden",
        &dir,
        "true true {a:5,z:0,one:null,two:Sq {side:4},v:[null,Sq {side:3},null],\
         h:[{k:1,m:null},{k:2,m:Sq {side:6}}]}\n",
        "the image of release 2026.12.0",
    );
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// `@FR-S-Sound` — the layout baseline of a program with a generic reads back.
///
/// The baseline lists the type variable of a bounded generic, of size 0 and held by nothing.
///
/// Expected, fixed in advance: `check` against the baseline names the field added since and
/// answers 0.
///
/// @falsified-at: 7ed71edc8c — `check` answered 1: "the type `__typevar_T#…` has no size".
#[test]
fn the_baseline_of_a_program_with_a_generic_reads_back() {
    let dir = cell_dir("baseline_generic");
    let program = |extra: &str| {
        format!(
            r#"pub interface Source {{ fn rows(self: Self) -> integer; }}
pub fn count<T: Source>(v: T) -> integer {{ v.rows() }}
pub struct R {{ k: integer{extra} }}
pub fn keep(r: R, p: text) -> boolean {{ store_persist_copy(r, p) }}
"#
        )
    };
    let write = |text: String| loft::file_access::write(dir.join("p.loft"), text).unwrap();
    write(program(""));
    let (code, out, err) = run_loft(&dir, &["layout", "accept", "p.loft"]);
    assert_eq!(code, 0, "accept:\n{out}\n{err}");
    let baseline = loft::file_access::read_to_string(dir.join("layout.lock")).unwrap();
    assert!(
        baseline.contains("\tsize=0\t"),
        "the cell needs a type without a size:\n{baseline}"
    );
    write(program(", b: integer"));
    let (code, out, err) = run_loft(&dir, &["layout", "check", "p.loft"]);
    assert_eq!(code, 0, "check:\n{out}\n{err}");
    assert!(out.contains("R.b added"), "{out}\n{err}");
    let _ = loft::file_access::remove_dir_all(&dir);
}

/// `@FR-D-Function` — a store names the functions its records hold, so a program that has other
/// functions finds each by its name, whatever its number is there; one that is gone, or that has no
/// name, gives the field its default, and one line says which.
#[test]
fn cell_a_function_is_found_by_its_name_in_another_program() {
    let types = "struct B { n: integer, c: fn() -> text = zero }\nstruct D { l: vector<B> }\n";
    let dir = write_store(
        "function_names",
        &format!(
            "fn zero() -> text {{ \"zero\" }}\nfn aa() -> text {{ \"a\" }}\nfn bb() -> text {{ \"b\" }}\n{types}fn main() {{\n  d = D {{ l: [B {{ n: 1, c: aa }}, B {{ n: 2, c: bb }}, B {{ n: 3, c: fn() -> text {{ \"x\" }} }}] }};\n  println(\"saved {{store_persist_copy(d, \\\"a.store\\\")}}\");\n}}\n"
        ),
    );
    let reader = |functions: &str| {
        format!(
            "{functions}{types}fn main() {{\n  d = D {{ l: [] }};\n  println(\"{{store_load(d, \\\"a.store\\\")}}\");\n  for x in d.l {{ println(\"{{x.n}} {{x.c()}}\"); }}\n}}\n"
        )
    };
    let write = |text: String| loft::file_access::write(dir.join("b.loft"), text).unwrap();
    write(reader(
        "fn first() -> text { \"first\" }\nfn bb() -> text { \"b\" }\nfn aa() -> text { \"a\" }\nfn zero() -> text { \"zero\" }\n",
    ));
    reads(
        "function_names",
        &dir,
        "true\n1 a\n2 b\n3 zero\n",
        "with the functions in another order",
    );
    write(reader(
        "fn bb() -> text { \"b\" }\nfn zero() -> text { \"zero\" }\n",
    ));
    reads(
        "function_names",
        &dir,
        "true\n1 zero\n2 b\n3 zero\n",
        "without one of them",
    );
}
