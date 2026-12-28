// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! `@FR-S-Sound` — the one walk that says whether a store's numbers hold, run at every load
//! and by `store_verify`.
//!
//! A save is a file people pass on, and every read after a load believes what the file says:
//! which record a field names, how many elements a vector has, how long a text is.  One
//! program writes an image of a struct holding a text and a vector of three records, each with
//! a text of its own.  The test then changes ONE number in a copy of that image, and a second
//! program opens the copy two ways, on the interpreter and on the C build.
//!
//! Expected, fixed in advance:
//! - `store_load` reads the untouched image and a plain copy as
//!   `name [seven77] len 3 walked 3 sum 60 labels a1b2c3` (10 + 20 + 30), and refuses every
//!   changed copy — `loaded false`, an empty value, a line saying which number;
//! - `store_load` followed by `store_verify` answers `verify true` for the two sound files;
//!   a changed one is refused by the load itself (every load walks, @C178), so the value
//!   stays empty and verifies.

use loft::file_access as fa;
use std::path::{Path, PathBuf};

const WRITER: &str = r#"struct R { label: text, v: integer }
struct W { name: text, items: vector<R> }

fn main() {
  w = W { name: "seven77", items: [R { label: "a1", v: 10 }, R { label: "b2", v: 20 }, R { label: "c3", v: 30 }] };
  println("wrote {store_persist_copy(w, "img.store")}");
}
"#;

const READER: &str = r#"struct R { label: text, v: integer }
struct W { name: text, items: vector<R> }

fn main() {
  l = W { name: "", items: [] };
  p = env_variable("IMG") ?? "";
  if (env_variable("MODE") ?? "") == "verify" {
    println("loaded {store_load(l, p)} verify {store_verify(l)}");
    return;
  }
  ok = store_load(l, p);
  s = 0;
  n = 0;
  labels = "";
  for r in l.items { s += r.v; n += 1; labels += r.label; }
  println("loaded {ok} name [{l.name}] len {len(l.items)} walked {n} sum {s} labels {labels}");
}
"#;

const SOUND: &str = "loaded true name [seven77] len 3 walked 3 sum 60 labels a1b2c3";
const REFUSED: &str = "loaded false name [] len 0 walked 0 sum 0 labels";

fn scratch() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("loft_image_sound_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("scratch");
    dir
}

fn loft(dir: &Path, backend: &str, program: &str, image: &str, mode: &str) -> (String, String) {
    let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .arg(backend)
        .arg("--no-warnings")
        .arg(program)
        .current_dir(dir)
        .env("IMG", image)
        .env("MODE", mode)
        .env("LOFT_TIMEOUT", "300")
        .output()
        .expect("loft runs");
    (
        String::from_utf8_lossy(&out.stdout).trim_end().to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

fn u32_at(image: &[u8], byte: usize) -> u32 {
    u32::from_le_bytes(image[byte..byte + 4].try_into().expect("four bytes"))
}

// Guards the finding written up in doc/security/2026-11-store-image-soundness.md.
#[test]
fn a_number_inside_an_image_that_does_not_hold_refuses_the_load() {
    let dir = scratch();
    fa::write(dir.join("write.loft"), WRITER).expect("writer");
    fa::write(dir.join("read.loft"), READER).expect("reader");
    let (wrote, err) = loft(&dir, "--interpret", "write.loft", "", "");
    assert_eq!(wrote, "wrote true", "{err}");
    let image = fa::read(dir.join("img.store")).expect("the image");
    let sidecar = fa::read(dir.join("img.store.dschema")).expect("its sidecar");

    // Where the numbers are, read off the image itself: the root's payload is at word 1
    // byte 8 (`W`: name at 0, items at 4); a text or vector record holds its length at
    // byte 4 and its content from byte 8; an element is 16 bytes (`R`: v at 0, label at 8).
    let name = u32_at(&image, 16) as usize;
    let items = u32_at(&image, 20) as usize;
    let label1_at = items * 8 + 8 + 16 + 8;
    let label1 = u32_at(&image, label1_at) as usize;
    assert_eq!(u32_at(&image, items * 8 + 4), 3, "the vector's length");
    assert_eq!(&image[name * 8 + 8..name * 8 + 15], b"seven77");
    assert_eq!(&image[label1 * 8 + 8..label1 * 8 + 10], b"b2");
    let far = 0x00F0_0000u32;
    // The element's label with 0xFF for its first byte: an element's text that is not UTF-8.
    let label1_bad = (u32_at(&image, label1 * 8 + 8) & !0xFF) | 0xFF;
    let cells: [(&str, usize, u32); 10] = [
        ("vector_length", items * 8 + 4, 1000),
        ("vector_record_past_the_image", 20, far),
        ("vector_record_inside_a_block", 20, name as u32 + 1),
        ("vector_record_too_small", 20, name as u32),
        ("text_record_past_the_image", 16, far),
        ("text_length", name * 8 + 4, 100_000),
        ("element_text_record_past_the_image", label1_at, far),
        ("element_text_length", label1 * 8 + 4, 100_000),
        // 0xFF where the `s` of `seven77` was: bytes that are not UTF-8.
        ("text_not_utf8", name * 8 + 8, 0x6576_65FF),
        ("element_text_not_utf8", label1 * 8 + 8, label1_bad),
    ];
    let write = |tag: &str, bytes: &[u8]| {
        fa::write(dir.join(format!("{tag}.store")), bytes).expect("an image");
        fa::write(dir.join(format!("{tag}.store.dschema")), &sidecar).expect("a sidecar");
    };
    write("copy", &image);
    for (tag, byte, value) in cells {
        let mut changed = image.clone();
        changed[byte..byte + 4].copy_from_slice(&value.to_le_bytes());
        write(tag, &changed);
    }

    let mut backends = vec!["--interpret"];
    if loft::platform::c_runtime_posix_host() {
        backends.push("--native-c");
    }
    for backend in backends {
        for tag in ["img", "copy"] {
            let file = format!("{tag}.store");
            let (out, err) = loft(&dir, backend, "read.loft", &file, "");
            assert_eq!(out, SOUND, "{backend} {tag}: a sound image loads\n{err}");
            let (out, err) = loft(&dir, backend, "read.loft", &file, "verify");
            assert_eq!(out, "loaded true verify true", "{backend} {tag}\n{err}");
        }
        for (tag, _, _) in cells {
            let file = format!("{tag}.store");
            let (out, err) = loft(&dir, backend, "read.loft", &file, "");
            assert_eq!(out, REFUSED, "{backend} {tag}: the image is refused\n{err}");
            assert!(
                err.contains("[cr-check]") && err.contains("store_load: refusing"),
                "{backend} {tag}: and the refusal says which number\n{err}"
            );
            let (out, err) = loft(&dir, backend, "read.loft", &file, "verify");
            assert_eq!(out, "loaded false verify true", "{backend} {tag}\n{err}");
        }
    }
    let _ = fa::remove_dir_all(&dir);
}

const TREE_WRITER: &str = r#"struct R { label: text, v: integer }
struct T { key: text, n: integer }
struct W { name: text, by: index<R[v]>, pick: reference<R>? }
struct Churned { by: index<R[v]>, words: index<T[key]>, pick: reference<R>? }

fn main() {
  w = W { name: "seven77" };
  for i in 0..40 { w.by += [R { label: "r{i}", v: 100 + i }]; }
  w.pick = w.by[117];
  println("wrote {store_persist_copy(w, "tree.store")}");
  // Trees that lived: removals leave free nodes and new separators, a text key a prefix.
  c = Churned { };
  for i in 0..600 { c.by += [R { label: "r{i}", v: (i * 7919) % 1000 }]; }
  for i in 0..600 { if i % 3 != 0 { c.by[(i * 7919) % 1000] = null; } }
  for i in 0..90 { c.by += [R { label: "again{i}", v: 2000 + i }]; }
  for i in 0..300 { c.words += [T { key: "prefix/shared/key{i % 97}/{i}", n: i }]; }
  for i in 0..300 { if i % 4 == 1 { c.words["prefix/shared/key{i % 97}/{i}"] = null; } }
  c.pick = c.by[2005];
  println("wrote {store_persist_copy(c, "churned.store")}");
}
"#;

const TREE_READER: &str = r#"struct R { label: text, v: integer }
struct T { key: text, n: integer }
struct W { name: text, by: index<R[v]>, pick: reference<R>? }
struct Churned { by: index<R[v]>, words: index<T[key]>, pick: reference<R>? }

fn main() {
  p = env_variable("IMG") ?? "";
  if (env_variable("MODE") ?? "") == "churned" {
    c = Churned { };
    ok = store_load(c, p);
    n = 0; for _ in c.by { n += 1; }
    m = 0; for _ in c.words { m += 1; }
    println("loaded {ok} by {n} words {m} pick {c.pick.label}");
    return;
  }
  l = W { name: "" };
  ok = store_load(l, p);
  if !ok { println("loaded false name [{l.name}]"); return; }
  n = 0; s = 0;
  for r in l.by { n += 1; s += r.v; }
  println("loaded true by[105] {l.by[105].label} walked {n} sum {s} pick {l.pick.label}");
}
"#;

// Guards the finding written up in doc/security/2026-11-store-soundness-trees-and-refs.md.
/// `@FR-S-Sound` — an index's tree and a stored reference are walked too.
///
/// One image holds an index of 40 records (keys 100..139: a root over four leaves) and a
/// reference to the record under 117; a second holds two trees that went through removals,
/// one keyed by text.  Each cell changes ONE number of the first image; the layout it is
/// found by is `btree.rs`'s (`@FR-S-Index`): the arena's header at byte 8 of its record,
/// node `n` at byte `8 + 296 n`, a node's count at 0, its kind at 4, its next leaf at 8, its
/// records at 144 and its children at 208.
///
/// Expected, fixed in advance: both sound images load through `store_load` on both
/// backends — `by[105] r5 walked 40 sum 4780 pick r17` (the sum of 100..139), and
/// `by 290 words 225 pick again5` (600 − 400 + 90, and 300 − 75) — and every changed copy
/// is refused with a line saying which number.  Before the walk read a tree, the same copies
/// loaded and then stopped the interpreter on a store bound, answered with other records'
/// bytes, or never ended; a sound image holding a reference was refused, its reference still
/// naming the slot it was written from.
#[test]
fn a_tree_or_a_reference_that_does_not_hold_refuses_the_load() {
    // A directory of its own: `scratch()` empties the one the other test works in.
    let dir = std::env::temp_dir().join(format!("loft_image_tree_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("scratch");
    fa::write(dir.join("write.loft"), TREE_WRITER).expect("writer");
    fa::write(dir.join("read.loft"), TREE_READER).expect("reader");
    let (wrote, err) = loft(&dir, "--interpret", "write.loft", "", "");
    assert_eq!(wrote, "wrote true\nwrote true", "{err}");
    let image = fa::read(dir.join("tree.store")).expect("the image");
    let sidecar = fa::read(dir.join("tree.store.dschema")).expect("its sidecar");

    // The root's payload is at byte 16: name, the index's arena record, then the reference
    // (store, record, byte).
    let name = u32_at(&image, 16);
    let arena = u32_at(&image, 20) as usize;
    let header = arena * 8 + 8;
    let node = |n: usize, field: usize| header + n * 296 + field;
    let root = u32_at(&image, header) as usize;
    let first = u32_at(&image, header + 24) as usize;
    assert_eq!(u32_at(&image, header + 4), 1, "a root over leaves");
    assert_eq!(u32_at(&image, header + 8), 40, "forty records");
    assert_eq!(
        u32_at(&image, node(root, 4)) & 0xFFFF,
        0,
        "the root is an inner node"
    );
    assert_eq!(
        u32_at(&image, node(first, 4)) & 0xFFFF,
        1,
        "the first leaf is a leaf"
    );
    let far = 0x00F0_0000u32;
    let cells: [(&str, usize, u32); 23] = [
        ("arena_past_the_image", 20, far),
        ("arena_too_small", 20, name),
        ("arena_inside_a_block", 20, arena as u32 + 1),
        ("header_root", header, 9999),
        ("header_height", header + 4, 1_000_000),
        ("header_length", header + 8, 5000),
        ("header_used", header + 12, 60_000),
        ("header_first_leaf", header + 24, 9999),
        ("header_last_leaf", header + 28, 9999),
        ("root_child", node(root, 208 + 4), 9999),
        ("root_child_is_the_root", node(root, 208 + 4), root as u32),
        ("root_count", node(root, 0), 1000),
        ("root_separator", node(root, 144 + 4), far),
        ("leaf_count", node(first, 0), 1000),
        ("leaf_record_past_the_image", node(first, 144), far),
        ("leaf_record_inside_a_block", node(first, 144), name + 1),
        ("leaf_next", node(first, 8), 9999),
        ("leaf_next_is_itself", node(first, 8), first as u32),
        ("leaf_marked_inner", node(first, 4), 0),
        ("reference_record_past_the_image", 28, far),
        ("reference_record_inside_a_block", 28, name + 1),
        ("reference_byte_past_its_record", 32, 100_000),
        ("reference_into_another_store", 24, 7),
    ];
    for (tag, byte, value) in cells {
        let mut changed = image.clone();
        changed[byte..byte + 4].copy_from_slice(&value.to_le_bytes());
        fa::write(dir.join(format!("{tag}.store")), &changed).expect("an image");
        fa::write(dir.join(format!("{tag}.store.dschema")), &sidecar).expect("a sidecar");
    }

    let mut backends = vec!["--interpret"];
    if loft::platform::c_runtime_posix_host() {
        backends.push("--native-c");
    }
    for backend in backends {
        let (out, err) = loft(&dir, backend, "read.loft", "tree.store", "");
        assert_eq!(
            out, "loaded true by[105] r5 walked 40 sum 4780 pick r17",
            "{backend}: a sound tree and reference load\n{err}"
        );
        let (out, err) = loft(&dir, backend, "read.loft", "churned.store", "churned");
        assert_eq!(
            out, "loaded true by 290 words 225 pick again5",
            "{backend}: trees that went through removals load\n{err}"
        );
        for (tag, _, _) in cells {
            let (out, err) = loft(&dir, backend, "read.loft", &format!("{tag}.store"), "");
            assert_eq!(
                out, "loaded false name []",
                "{backend} {tag}: the image is refused\n{err}"
            );
            assert!(
                err.contains("[cr-check]") && err.contains("store_load: refusing"),
                "{backend} {tag}: and the refusal says which number\n{err}"
            );
        }
    }
    let _ = fa::remove_dir_all(&dir);
}

const KEYED_WRITER: &str = r#"struct P { x: integer, y: integer, tag: text }
struct K { w: text, n: integer }
struct W { name: text, at: spatial<P[x, y]>, words: trie<K[w]> }

fn main() {
  w = W { name: "seven77" };
  for i in 0..60 { w.at += [P { x: (i * 37) % 50, y: (i * 11) % 40, tag: "p{i}" }]; }
  for i in 0..60 { w.words += [K { w: "key/{i % 7}/{i}", n: i }]; }
  for i in 0..60 { if i % 3 == 1 { w.words["key/{i % 7}/{i}"] = null; } }
  for i in 0..10 { w.words += [K { w: "late{i}", n: 100 + i }]; }
  println("wrote {store_persist_copy(w, "keyed.store")}");
}
"#;

const KEYED_READER: &str = r#"struct P { x: integer, y: integer, tag: text }
struct K { w: text, n: integer }
struct W { name: text, at: spatial<P[x, y]>, words: trie<K[w]> }

fn main() {
  l = W { name: "" };
  ok = store_load(l, env_variable("IMG") ?? "");
  if !ok { println("loaded false name [{l.name}]"); return; }
  n = 0; s = 0;
  for p in l.at { n += 1; s += p.x + p.y; }
  m = 0; k = 0;
  for e in l.words { m += 1; k += e.n; }
  println("loaded true points {n} sum {s} words {m} sum {k} has {l.words["late3"].n}");
}
"#;

// Guards the finding written up in doc/security/2026-11-store-soundness-trees-and-refs.md.
/// `@FR-S-Sound` — the tree of a spatial and of a trie collection is walked too.
///
/// One image holds a spatial of 60 points and a trie that had 60 words, lost 20 and gained
/// 10.  Each cell changes ONE number of it; the layout is `radix_tree.rs`'s (`@FR-S-Tree`):
/// in the tree's record the root child at byte 4 (negative: a node), the record count at 8,
/// the nodes minted at 12, the trie's tagged null-key record at 16, the free list at 20, and
/// node `n` at byte `24 + 16 (n − 1)` as bit, parent, false child, true child.
///
/// Expected, fixed in advance: the sound image loads on both backends as
/// `points 60 sum 2640 words 50 sum 2225 has 103` — the sums of `37i mod 50 + 11i mod 40`
/// over 0..59, and of the 40 kept numbers (1770 − 590) plus 100..109 — and so does a copy
/// whose spare header word holds an UNTAGGED number, which names no record; every other
/// changed copy is refused with a line saying which number.
#[test]
fn a_spatial_or_trie_tree_that_does_not_hold_refuses_the_load() {
    let dir = std::env::temp_dir().join(format!("loft_image_keyed_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("scratch");
    fa::write(dir.join("write.loft"), KEYED_WRITER).expect("writer");
    fa::write(dir.join("read.loft"), KEYED_READER).expect("reader");
    let (wrote, err) = loft(&dir, "--interpret", "write.loft", "", "");
    assert_eq!(wrote, "wrote true", "{err}");
    let image = fa::read(dir.join("keyed.store")).expect("the image");
    let sidecar = fa::read(dir.join("keyed.store.dschema")).expect("its sidecar");

    // The root's payload is at byte 16: name, the spatial's tree record, the trie's.
    let name = u32_at(&image, 16);
    let at = u32_at(&image, 20) as usize * 8;
    let words = u32_at(&image, 24) as usize * 8;
    let node = |tree: usize, n: usize, field: usize| tree + 24 + 16 * (n - 1) + field;
    let minus = |n: u32| n.wrapping_neg();
    assert_eq!(
        u32_at(&image, at + 4),
        minus(1),
        "the spatial's root child is node 1"
    );
    assert_eq!(u32_at(&image, at + 8), 60, "sixty points");
    assert_eq!(u32_at(&image, words + 8), 50, "fifty words");
    // A node of the spatial whose false child is a record: follow false children down.
    let mut low = 1usize;
    while (u32_at(&image, node(at, low, 8)) as i32) < 0 {
        low = (u32_at(&image, node(at, low, 8)) as i32).unsigned_abs() as usize;
    }
    let far = 0x00F0_0000u32;
    let cells: [(&str, usize, u32); 17] = [
        ("tree_past_the_image", 20, far),
        ("tree_too_small", 20, name),
        ("tree_inside_a_block", 20, u32_at(&image, 20) + 1),
        ("root_child_is_no_node", at + 4, minus(9999)),
        ("record_count", at + 8, 5000),
        ("nodes_minted", at + 12, 100_000),
        ("free_list_names_a_live_node", at + 20, 7),
        ("child_is_no_node", node(at, 1, 8), minus(9999)),
        ("child_is_its_own_node", node(at, 1, 8), minus(1)),
        ("child_missing", node(at, 1, 12), 0),
        ("bit_not_later_than_above", node(at, 2, 0), 0),
        ("parent_wrong", node(at, 2, 4), 7),
        ("leaf_record_past_the_image", node(at, low, 8), far),
        ("leaf_record_inside_a_block", node(at, low, 8), name + 1),
        ("trie_root_child_is_no_node", words + 4, minus(9999)),
        ("trie_null_key_record", words + 16, far | 0x8000_0000),
        ("trie_child_is_its_own_node", node(words, 1, 12), minus(1)),
    ];
    let write = |tag: &str, byte: usize, value: u32| {
        let mut changed = image.clone();
        changed[byte..byte + 4].copy_from_slice(&value.to_le_bytes());
        fa::write(dir.join(format!("{tag}.store")), &changed).expect("an image");
        fa::write(dir.join(format!("{tag}.store.dschema")), &sidecar).expect("a sidecar");
    };
    for (tag, byte, value) in cells {
        write(tag, byte, value);
    }
    write("trie_untagged_word", words + 16, far);

    let sound = "loaded true points 60 sum 2640 words 50 sum 2225 has 103";
    let mut backends = vec!["--interpret"];
    if loft::platform::c_runtime_posix_host() {
        backends.push("--native-c");
    }
    for backend in backends {
        for tag in ["keyed", "trie_untagged_word"] {
            let (out, err) = loft(&dir, backend, "read.loft", &format!("{tag}.store"), "");
            assert_eq!(out, sound, "{backend} {tag}: a sound image loads\n{err}");
        }
        for (tag, _, _) in cells {
            let (out, err) = loft(&dir, backend, "read.loft", &format!("{tag}.store"), "");
            assert_eq!(
                out, "loaded false name []",
                "{backend} {tag}: the image is refused\n{err}"
            );
            assert!(
                err.contains("[cr-check]") && err.contains("store_load: refusing"),
                "{backend} {tag}: and the refusal says which number\n{err}"
            );
        }
    }
    let _ = fa::remove_dir_all(&dir);
}

// `@C178`, `@FR-S-Sound` — a loop that holds a vector's header takes its length once and
// reads and writes elements through a raw base, trusting that length.  Every load walks the image
// first, so a vector whose length word claims more than its record holds (here a three-element
// vector changed to claim 1,000,000) is refused at the load: a checked read, a long loop, a write
// loop and a call through a twin that takes the header all find the load refused, and none
// reads or writes past the record.
const HOIST_WRITER: &str = r#"struct W { name: text, v: vector<integer> }
fn main() {
  w = W { name: "n63", v: [10, 20, 30] };
  println("wrote {store_persist_copy(w, "img.store")}");
}
"#;

const HOIST_READER: &str = r#"struct W { name: text, v: vector<integer> }
fn main() {
  l = W { name: "", v: [] };
  ok = store_load(l, env_variable("IMG") ?? "");
  n = 0;
  s = 0;
  for i in 0..2000 {
    x = l.v[i];
    if x != null { n += 1; s += x; }
  }
  println("loaded {ok} len {len(l.v)} present {n} sum {s}");
}
"#;

/// The other routes through a held header: a loop far longer than the store, a write loop, and
/// a call whose twin takes the caller's header.
const HOIST_ROUTES: &str = r#"struct W { name: text, v: vector<integer> }
fn at(v: vector<integer>, i: integer) -> integer { v[i] ?? 0 }
fn main() {
  l = W { name: "", v: [] };
  ok = store_load(l, env_variable("IMG") ?? "");
  if !ok { println("refused"); return; }
  n = 0;
  for i in 0..200000 { if l.v[i] != null { n += 1; } }
  t = 0;
  for i in 0..200000 { t += at(l.v, i); }
  for i in 0..200000 { l.v[i] = 5; }
  w = 0;
  for i in 0..200000 { w += l.v[i] ?? 0; }
  println("long {n} twin {t} written {w}");
}
"#;

// Guards the finding written up in doc/security/2026-11-c-held-vector-room-bound.md.
// Guards the finding written up in doc/security/2026-11-hoisted-vector-header-room-bound.md.
#[test]
fn a_hoisted_loop_reads_no_further_than_the_record_holds() {
    // Its own directory: `scratch()` empties the one the other tests share.
    let dir = std::env::temp_dir().join(format!("loft_image_hoist_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("scratch");
    fa::write(dir.join("write.loft"), HOIST_WRITER).expect("writer");
    fa::write(dir.join("read.loft"), HOIST_READER).expect("reader");
    fa::write(dir.join("routes.loft"), HOIST_ROUTES).expect("routes");
    let (wrote, err) = loft(&dir, "--interpret", "write.loft", "", "");
    assert_eq!(wrote, "wrote true", "{err}");
    let image = fa::read(dir.join("img.store")).expect("the image");
    let sidecar = fa::read(dir.join("img.store.dschema")).expect("its sidecar");
    // The root's payload at word 1 byte 8 (`W`: name at 0, v at 4); the vector record holds
    // its claim in words at byte 0 and its length at byte 4.
    let v = u32_at(&image, 20) as usize;
    assert_eq!(u32_at(&image, v * 8 + 4), 3, "the vector's length");
    let held = (u32_at(&image, v * 8) as usize * 8 - 8) / 8;
    assert!(
        (3..2000).contains(&held),
        "the record holds {held} elements"
    );
    let mut changed = image.clone();
    changed[v * 8 + 4..v * 8 + 8].copy_from_slice(&1_000_000u32.to_le_bytes());
    fa::write(dir.join("bad.store"), &changed).expect("an image");
    fa::write(dir.join("bad.store.dschema"), &sidecar).expect("a sidecar");

    let (out, err) = loft(&dir, "--native", "read.loft", "img.store", "");
    assert_eq!(
        out, "loaded true len 3 present 3 sum 60",
        "a sound image\n{err}"
    );
    // The changed one is refused at the load (`@FR-S-Sound`, every load walks): the value stays
    // empty, so no read reaches a length that lies.
    let (out, err) = loft(&dir, "--native", "read.loft", "bad.store", "");
    assert_eq!(
        out, "loaded false len 0 present 0 sum 0",
        "the load refuses the image\n{err}"
    );
    assert!(err.contains("store_load: refusing"), "and says so\n{err}");
    // The sound image: 3 present, 10+20+30 through the twin, and the writes land in the 3.
    let (out, err) = loft(&dir, "--native", "routes.loft", "img.store", "");
    assert_eq!(out, "long 3 twin 60 written 15", "a sound image\n{err}");
    // The changed one: refused at the load, so no route runs over it.
    let (out, err) = loft(&dir, "--native", "routes.loft", "bad.store", "");
    assert_eq!(out, "refused", "the load refuses the image\n{err}");
    let _ = fa::remove_dir_all(&dir);
}

// `@C178`, `@FR-S-Sound` — the same on the PROVEN routes: a counter over `len(v)` and an
// element walk over records read without an index test, trusting the length.  The changed image
// (both length words set to 1,000,000) is refused at the load, so neither runs over it.  With the
// load's walk switched off and the room gone from the accessors, the walk below reads outside the
// store and segfaults.
const PROVEN_WRITER: &str = r#"struct R { v: integer, k: integer }
struct W { name: text, v: vector<integer>, rs: vector<R> }
fn main() {
  w = W { name: "n63", v: [10, 20, 30], rs: [R { v: 1, k: 2 }, R { v: 3, k: 4 }, R { v: 5, k: 6 }] };
  println("wrote {store_persist_copy(w, "img.store")}");
}
"#;

const PROVEN_READER: &str = r#"struct R { v: integer, k: integer }
struct W { name: text, v: vector<integer>, rs: vector<R> }
fn main() {
  l = W { name: "", v: [], rs: [] };
  ok = store_load(l, env_variable("IMG") ?? "");
  n = 0;
  s = 0;
  for i in 0..len(l.v) { x = l.v[i] ?? -1; if x >= 0 { n += 1; s += x; } }
  m = 0;
  t = 0;
  for r in l.rs { if r.v != null { m += 1; t += r.v + r.k; } }
  println("loaded {ok} len {len(l.v)} {len(l.rs)} counter {n} {s} walk {m} {t}");
}
"#;

// Guards the finding written up in doc/security/2026-11-c-held-vector-room-bound.md.
#[test]
fn a_proven_index_and_an_element_walk_read_no_further_than_the_record_holds() {
    let dir = std::env::temp_dir().join(format!("loft_image_proven_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("scratch");
    fa::write(dir.join("write.loft"), PROVEN_WRITER).expect("writer");
    fa::write(dir.join("read.loft"), PROVEN_READER).expect("reader");
    let (wrote, err) = loft(&dir, "--interpret", "write.loft", "", "");
    assert_eq!(wrote, "wrote true", "{err}");
    let image = fa::read(dir.join("img.store")).expect("the image");
    let sidecar = fa::read(dir.join("img.store.dschema")).expect("its sidecar");
    // The root's payload at word 1 byte 8 (`W`: name at 0, v at 4, rs at 8); a vector record
    // holds its claim in words at byte 0 and its length at byte 4; an `R` is 16 bytes.
    let v = u32_at(&image, 20) as usize;
    let rs = u32_at(&image, 24) as usize;
    assert_eq!(u32_at(&image, v * 8 + 4), 3, "the integers' length");
    assert_eq!(u32_at(&image, rs * 8 + 4), 3, "the records' length");
    let held_v = (u32_at(&image, v * 8) as usize * 8 - 8) / 8;
    let held_r = (u32_at(&image, rs * 8) as usize * 8 - 8) / 16;
    assert!(
        (3..1000).contains(&held_v) && (3..1000).contains(&held_r),
        "{held_v} {held_r}"
    );
    let mut changed = image.clone();
    changed[v * 8 + 4..v * 8 + 8].copy_from_slice(&1_000_000u32.to_le_bytes());
    changed[rs * 8 + 4..rs * 8 + 8].copy_from_slice(&1_000_000u32.to_le_bytes());
    fa::write(dir.join("bad.store"), &changed).expect("an image");
    fa::write(dir.join("bad.store.dschema"), &sidecar).expect("a sidecar");
    for backend in ["--native", "--ship"] {
        let (out, err) = loft(&dir, backend, "read.loft", "img.store", "");
        assert_eq!(
            out, "loaded true len 3 3 counter 3 60 walk 3 21",
            "{backend}: a sound image\n{err}"
        );
        // Refused at the load: the value stays empty, so the counter and the walk never meet
        // a length that lies.
        let (out, err) = loft(&dir, backend, "read.loft", "bad.store", "");
        assert_eq!(
            out, "loaded false len 0 0 counter 0 0 walk 0 0",
            "{backend}: the load refuses the image\n{err}"
        );
        assert!(
            err.contains("store_load: refusing"),
            "{backend}: and says so\n{err}"
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

const HASH_WRITER: &str = r#"struct E { k: integer, label: text }
struct W { name: text, h: hash<E[k]> }

fn main() {
  w = W { name: "seven77" };
  for i in 0..40 { w.h += [E { k: 100 + i, label: "e{i}" }]; }
  for i in 0..40 { if i % 4 == 1 { w.h[100 + i] = null; } }
  println("wrote {store_persist_copy(w, env_variable("IMG") ?? "")}");
}
"#;

/// After the load, thirty inserts: what an insert believes of the table — its stride, its
/// counts, its arena's cursor, free list and chunks — is what decides where they are written.
const HASH_READER: &str = r#"struct E { k: integer, label: text }
struct W { name: text, h: hash<E[k]> }

fn main() {
  l = W { name: "" };
  ok = store_load(l, env_variable("IMG") ?? "");
  if !ok { println("loaded false name [{l.name}]"); return; }
  n = 0; s = 0;
  for e in l.h { n += 1; s += e.k; }
  for i in 0..30 { l.h += [E { k: 500 + i, label: "n{i}" }]; }
  m = 0; t = 0;
  for e in l.h { m += 1; t += e.k; }
  println("loaded true walked {n} sum {s} has {l.h[102].label} then {m} sum {t} has {l.h[517].label}");
}
"#;

// Guards the finding written up in doc/security/2026-11-store-walk-hash-layout.md.
/// `@FR-S-Sound` — a hash's table is walked for its layout, not only for its entries.
///
/// Two images of one hash that had 40 entries and lost 10: one written with its entries in the
/// table's own record (`(S-Inline)`), one with them in an arena (`LOFT_NO_HASH_INLINE=1`,
/// `(S-Arena)`).  The table's fields are `(S-Hash)`'s: at byte 4 the length (an inline table:
/// its owner), 16 the directory (inline: the length), 20 the cursor, 24 the free list (inline:
/// the tombstones), 28 the flags — the stride in bits 0..16, an inline table's log2 bucket count
/// in bits 16..21 — and the tagged 8-byte buckets from 32.  Each cell changes ONE number.
///
/// Expected, fixed in advance: both sound images load on both backends and take thirty inserts —
/// `walked 30 sum 3590 has e2 then 60 sum 19025 has n17` (100..139 is 4780, less the ten keys
/// 100 + 4j + 1, 1190; then 500..529, 15435 more) — and every changed copy is refused with a
/// line saying which number.  Before the walk read the layout, every one of them loaded: an
/// inline table's count or stride, an arena's chunk, cursor or free list sent the inserts past
/// the record they believed in, or onto an entry still in use.
#[test]
fn a_hash_table_whose_layout_does_not_hold_refuses_the_load() {
    let dir = std::env::temp_dir().join(format!("loft_image_hash_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("scratch");
    fa::write(dir.join("write.loft"), HASH_WRITER).expect("writer");
    fa::write(dir.join("read.loft"), HASH_READER).expect("reader");
    for (image, inline) in [("inline.store", true), ("arena.store", false)] {
        let mut cmd = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
        cmd.args(["--interpret", "--no-warnings", "write.loft"])
            .current_dir(&dir)
            .env("IMG", image)
            .env("LOFT_TIMEOUT", "300");
        if !inline {
            cmd.env("LOFT_NO_HASH_INLINE", "1");
        }
        let out = cmd.output().expect("loft runs");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim_end(),
            "wrote true",
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let read = |name: &str| fa::read(dir.join(name)).expect("an image");
    let (inline, arena) = (read("inline.store"), read("arena.store"));
    let (inline_side, arena_side) = (read("inline.store.dschema"), read("arena.store.dschema"));

    // The root's payload at byte 16: the name's text record, then the hash's table record.
    let name = u32_at(&inline, 16);
    let it = u32_at(&inline, 20) as usize * 8;
    let iflags = u32_at(&inline, it + 28);
    assert_eq!(iflags & 0x4000_0000, 0x4000_0000, "an inline table");
    assert_eq!(iflags & 0xFFFF, 16, "entries of 16 bytes");
    assert_eq!(u32_at(&inline, it + 16), 30, "thirty entries");
    let exp = |flags: u32, e: u32| (flags & !(31 << 16)) | (e << 16);
    let stride = |flags: u32, s: u32| (flags & !0xFFFF) | s;

    let table = u32_at(&arena, 20);
    let at = table as usize * 8;
    let aflags = u32_at(&arena, at + 28);
    assert_eq!(aflags & 0xC000_0000, 0x8000_0000, "a tagged arena table");
    assert_eq!(u32_at(&arena, at + 4), 30, "thirty entries");
    assert_eq!(u32_at(&arena, at + 20), 31, "thirty handed out");
    let dir_rec = u32_at(&arena, at + 16) as usize;
    let chunk0 = dir_rec * 8 + 8;
    let buckets = u32_at(&arena, at) as usize - 4;
    let bucket = |i: usize| at + 32 + 8 * i;
    let full = (0..buckets)
        .find(|&i| u32_at(&arena, bucket(i)) != 0)
        .expect("a bucket in use");
    let empty = (0..buckets)
        .find(|&i| u32_at(&arena, bucket(i)) == 0)
        .expect("an empty bucket");
    let live = u32_at(&arena, bucket(full));
    let far = 0x00F0_0000u32;

    // The inline table's buckets: 4 bytes each where they are narrow, else 8, the entry's
    // number in the low 24 bits of a narrow one and in the first word of a wide one.
    let narrow = iflags & 0x1000_0000 != 0;
    let ibucket = |i: usize| it + 32 + if narrow { 4 } else { 8 } * i;
    let ifull = (0..1usize << ((iflags >> 16) & 31))
        .find(|&i| u32_at(&inline, ibucket(i)) != 0)
        .expect("a bucket in use");
    let ilive = u32_at(&inline, ibucket(ifull));
    let past = if narrow {
        (ilive & !0xFF_FFFF) | 31
    } else {
        41
    };
    assert_eq!(u32_at(&inline, it + 20), 31, "thirty handed out");

    let inline_cells: [(&str, usize, u32); 8] = [
        ("inline_entry_no_bucket_names", ibucket(ifull), 0),
        ("inline_bucket_past_the_entries", ibucket(ifull), past),
        ("inline_count_past_its_record", it + 28, exp(iflags, 20)),
        ("inline_stride_narrower", it + 28, stride(iflags, 8)),
        ("inline_stride_wider", it + 28, exp(stride(iflags, 24), 5)),
        ("inline_stride_zero", it + 28, stride(iflags, 0)),
        ("inline_length_short", it + 16, 0),
        ("inline_length_past_its_buckets", it + 16, 1000),
    ];
    let arena_cells: [(&str, usize, u32); 12] = [
        ("arena_stride_narrower", at + 28, stride(aflags, 8)),
        ("arena_directory_past_the_image", at + 16, far),
        ("arena_directory_missing", at + 16, 0),
        ("arena_chunk_too_small", chunk0, name),
        ("arena_chunk_missing", chunk0, 0),
        ("arena_cursor_behind_its_entries", at + 20, 5),
        ("arena_cursor_past_its_chunks", at + 20, 100_000),
        ("arena_free_list_in_use", at + 24, live),
        ("arena_free_list_past_the_cursor", at + 24, 5000),
        ("arena_bucket_past_the_cursor", bucket(full), 9999),
        ("arena_bucket_named_twice", bucket(empty), live),
        ("arena_record_too_small", bucket(full), 0x8000_0000 | name),
    ];
    let write = |tag: &str, base: &[u8], side: &[u8], byte: usize, value: u32| {
        let mut changed = base.to_vec();
        changed[byte..byte + 4].copy_from_slice(&value.to_le_bytes());
        fa::write(dir.join(format!("{tag}.store")), &changed).expect("an image");
        fa::write(dir.join(format!("{tag}.store.dschema")), side).expect("a sidecar");
    };
    for (tag, byte, value) in inline_cells {
        write(tag, &inline, &inline_side, byte, value);
    }
    for (tag, byte, value) in arena_cells {
        write(tag, &arena, &arena_side, byte, value);
    }
    // The length, short by the ten removed, is counted with the tombstones it no longer has.
    write("arena_length_short", &arena, &arena_side, at + 4, 3);

    let mut backends = vec!["--interpret"];
    if loft::platform::c_runtime_posix_host() {
        backends.push("--native-c");
    }
    let refused = inline_cells
        .iter()
        .chain(arena_cells.iter())
        .map(|c| c.0)
        .chain(["arena_length_short"]);
    for backend in backends {
        for image in ["inline.store", "arena.store"] {
            let (out, err) = loft(&dir, backend, "read.loft", image, "");
            assert_eq!(
                out, "loaded true walked 30 sum 3590 has e2 then 60 sum 19025 has n17",
                "{backend} {image}: a sound table loads and takes inserts\n{err}"
            );
        }
        for tag in refused.clone() {
            let (out, err) = loft(&dir, backend, "read.loft", &format!("{tag}.store"), "");
            assert_eq!(
                out, "loaded false name []",
                "{backend} {tag}: the image is refused\n{err}"
            );
            assert!(
                err.contains("[cr-check]") && err.contains("store_load: refusing"),
                "{backend} {tag}: and the refusal says which number\n{err}"
            );
        }
    }
    let _ = fa::remove_dir_all(&dir);
}

const REF_WRITER: &str = r#"struct S { v: vector<integer>, n: integer }
struct W { data: vector<integer>, items: vector<S>, pick: reference<S>? }
struct N { v: integer, next: reference<N>? }
struct G { nodes: vector<N> }

fn main() {
  w = W { data: [], items: [] };
  for _i in 0..16 { w.data += [15728640]; }
  w.items += [S { v: [7, 8, 9], n: 3 }];
  w.pick = w.items[0];
  println("wrote {store_persist_copy(w, "ref.store")}");
  g = G { nodes: [] };
  for i in 0..6000 { g.nodes += [N { v: i }]; }
  for i in 0..6000 { g.nodes[i].next = g.nodes[(i + 1) % 6000]; }
  println("wrote {store_persist_copy(g, "ring.store")}");
}
"#;

const REF_READER: &str = r#"struct S { v: vector<integer>, n: integer }
struct W { data: vector<integer>, items: vector<S>, pick: reference<S>? }
struct N { v: integer, next: reference<N>? }
struct G { nodes: vector<N> }

fn main() {
  p = env_variable("IMG") ?? "";
  if (env_variable("MODE") ?? "") == "ring" {
    g = G { nodes: [] };
    if !store_load(g, p) { println("loaded false"); return; }
    s = 0;
    for n in g.nodes { s += n.next!.v; }
    println("loaded true len {len(g.nodes)} sum {s}");
    return;
  }
  l = W { data: [], items: [] };
  if !store_load(l, p) { println("loaded false"); return; }
  v = l.pick!.v ?? [];
  s = 0;
  for x in v { s += x; }
  println("loaded true n {l.pick!.n} len {len(v)} sum {s}");
}
"#;

/// `@FR-S-Sound` — a stored reference is followed as its target type.
///
/// The walk once checked only that a reference names a record and a byte inside it.  The
/// bytes there can be another value's — here the numbers of a `vector<integer>` — and a read
/// through the reference then takes a record number and a length from them: the interpreter
/// stopped on a store bound, the C build read and wrote outside the store.  The root's
/// payload is at byte 16: `data`, `items`, then the reference (store, record, byte).
///
/// Expected, fixed in advance, on both backends: the sound image loads as
/// `n 3 len 3 sum 24`; a reference moved onto `data`'s numbers (byte 8 of its record: the
/// first number, 15728640, read as `S.v`) is refused, no `S` being kept there; one
/// with no room for its 16-byte target is refused with that reason; and a ring of 6000
/// references, longer than the walk's nesting limit, loads (`sum 17997000`, 0 + … + 5999):
/// a target is judged once, after every value has its record.
///
/// @falsified-at: a66fe8d98d — `--interpret onto_numbers` loaded the image and panicked at
///   src/store.rs:4678 on a store bound (`rec=15728640`) instead of refusing it; the same
///   image on `--native-c` ended in SIGSEGV (run by hand, the test stops at the first cell).
#[test]
fn a_stored_reference_is_walked_as_its_target_type() {
    let dir = std::env::temp_dir().join(format!("loft_image_ref_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("scratch");
    fa::write(dir.join("write.loft"), REF_WRITER).expect("writer");
    fa::write(dir.join("read.loft"), REF_READER).expect("reader");
    let (wrote, err) = loft(&dir, "--interpret", "write.loft", "", "");
    assert_eq!(wrote, "wrote true\nwrote true", "{err}");
    let image = fa::read(dir.join("ref.store")).expect("the image");
    let sidecar = fa::read(dir.join("ref.store.dschema")).expect("its sidecar");
    let data = u32_at(&image, 16);
    let pick = u32_at(&image, 28) as usize;
    let pick_words = u32_at(&image, pick * 8);
    let cells: [(&str, u32, u32, &str); 3] = [
        ("onto_numbers", data, 8, "no value of its type is kept"),
        (
            "onto_numbers_later",
            data,
            16,
            "no value of its type is kept",
        ),
        (
            "no_room",
            pick as u32,
            pick_words * 8 - 4,
            "no room for its 16-byte target",
        ),
    ];
    for (tag, rec, byte, _) in cells {
        let mut changed = image.clone();
        changed[28..32].copy_from_slice(&rec.to_le_bytes());
        changed[32..36].copy_from_slice(&byte.to_le_bytes());
        fa::write(dir.join(format!("{tag}.store")), &changed).expect("an image");
        fa::write(dir.join(format!("{tag}.store.dschema")), &sidecar).expect("a sidecar");
    }
    let mut backends = vec!["--interpret"];
    if loft::platform::c_runtime_posix_host() {
        backends.push("--native-c");
    }
    for backend in backends {
        let (out, err) = loft(&dir, backend, "read.loft", "ref.store", "");
        assert_eq!(
            out, "loaded true n 3 len 3 sum 24",
            "{backend}: the sound image\n{err}"
        );
        let (out, err) = loft(&dir, backend, "read.loft", "ring.store", "ring");
        assert_eq!(
            out, "loaded true len 6000 sum 17997000",
            "{backend}: a ring of references loads\n{err}"
        );
        for (tag, _, _, why) in cells {
            let (out, err) = loft(&dir, backend, "read.loft", &format!("{tag}.store"), "");
            assert_eq!(
                out, "loaded false",
                "{backend} {tag}: the image is refused\n{err}"
            );
            assert!(
                err.contains("[cr-check]") && err.contains(why),
                "{backend} {tag}: and the refusal says why ({why})\n{err}"
            );
        }
    }
    let _ = fa::remove_dir_all(&dir);
}

const OLD_WRITER: &str = r#"struct S { v: vector<integer>, n: integer }
struct W { a: integer, items: vector<integer> }
struct R { held: vector<S>, pick: reference<S>? }

fn main() {
  w = W { a: 5, items: [] };
  for i in 0..4 { w.items += [100 + i]; }
  println("wrote {store_persist_copy(w, "old.store")}");
  r = R { held: [] };
  r.held += [S { v: [7], n: 1 }];
  r.pick = r.held[0];
  println("wrote {store_persist_copy(r, "oldref.store")}");
}
"#;

// Each reader type has one field more, so every load goes through the store upgrade: the old
// image is read under its own layout and converted.
const NEW_READER: &str = r#"struct S { v: vector<integer>, n: integer }
struct W { a: integer, items: vector<integer>, b: integer }
struct R { held: vector<S>, pick: reference<S>?, c: integer }

fn main() {
  p = env_variable("IMG") ?? "";
  if (env_variable("MODE") ?? "") == "ref" {
    r = R { held: [], c: 0 };
    println("loaded {store_load(r, p)}");
    return;
  }
  w = W { a: 0, items: [], b: 0 };
  if !store_load(w, p) { println("loaded false"); return; }
  s = 0;
  for x in w.items { s += x; }
  println("loaded true a {w.a} len {len(w.items)} sum {s} b {w.b}");
}
"#;

/// `@FR-S-Sound` (@C178) — an image written under another layout is walked under that
/// layout before the store upgrade converts it.
///
/// The converter adopted the old image without the walk and then took vector lengths and
/// record numbers from it unchecked: the interpreter stopped on a store bound, the C build
/// read outside the store.  `W`'s root payload is at byte 16: `a` (8 bytes), then `items`;
/// `R`'s is `held`, then the reference (store, record, byte) at 20.
///
/// Expected, fixed in advance, on both backends: `W`'s image converts as
/// `a 5 len 4 sum 406 b 0` (100 + … + 103, `b` its default); a vector length that claims
/// 50000000 elements and a vector record past the image are refused, the walk saying which
/// number.  `R`'s image passes the walk — its reference is read against the slot it was
/// written from — and is then refused by the converter, which does not carry a reference to
/// a vector's element (no `[cr-check]` line); with its reference's byte past its record the
/// walk refuses it first.
///
/// @falsified-at: 5f1d247bee — `--interpret items_length` panicked at src/store.rs:4678 on a
///   store bound instead of refusing; on `--native-c` the same image ended in SIGSEGV (run
///   by hand, the test stops at the first cell).
#[test]
fn an_image_under_another_layout_is_walked_before_it_is_converted() {
    let dir = std::env::temp_dir().join(format!("loft_image_upgrade_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("scratch");
    fa::write(dir.join("write.loft"), OLD_WRITER).expect("writer");
    fa::write(dir.join("read.loft"), NEW_READER).expect("reader");
    let (wrote, err) = loft(&dir, "--interpret", "write.loft", "", "");
    assert_eq!(wrote, "wrote true\nwrote true", "{err}");
    let image = fa::read(dir.join("old.store")).expect("the image");
    let sidecar = fa::read(dir.join("old.store.dschema")).expect("its sidecar");
    let items = u32_at(&image, 24) as usize;
    let cells: [(&str, usize, u32, &str); 2] = [
        (
            "items_length",
            items * 8 + 4,
            50_000_000,
            "says 50000000 elements",
        ),
        ("items_record", 24, 0x00F0_0000, "is not a record"),
    ];
    for (tag, byte, value, _) in cells {
        let mut changed = image.clone();
        changed[byte..byte + 4].copy_from_slice(&value.to_le_bytes());
        fa::write(dir.join(format!("{tag}.store")), &changed).expect("an image");
        fa::write(dir.join(format!("{tag}.store.dschema")), &sidecar).expect("a sidecar");
    }
    let mut broken = fa::read(dir.join("oldref.store")).expect("the reference image");
    broken[28..32].copy_from_slice(&100_000u32.to_le_bytes());
    fa::write(dir.join("ref_byte.store"), &broken).expect("an image");
    let ref_sidecar = fa::read(dir.join("oldref.store.dschema")).expect("its sidecar");
    fa::write(dir.join("ref_byte.store.dschema"), &ref_sidecar).expect("a sidecar");
    let mut backends = vec!["--interpret"];
    if loft::platform::c_runtime_posix_host() {
        backends.push("--native-c");
    }
    for backend in backends {
        let (out, err) = loft(&dir, backend, "read.loft", "old.store", "");
        assert_eq!(
            out, "loaded true a 5 len 4 sum 406 b 0",
            "{backend}: the old image converts\n{err}"
        );
        for (tag, _, _, why) in cells {
            let (out, err) = loft(&dir, backend, "read.loft", &format!("{tag}.store"), "");
            assert_eq!(
                out, "loaded false",
                "{backend} {tag}: the image is refused\n{err}"
            );
            assert!(
                err.contains("[cr-check]") && err.contains(why),
                "{backend} {tag}: and the walk says which number ({why})\n{err}"
            );
        }
        let (out, err) = loft(&dir, backend, "read.loft", "oldref.store", "ref");
        assert_eq!(
            out, "loaded false",
            "{backend}: the converter refuses the reference\n{err}"
        );
        assert!(
            !err.contains("[cr-check]") && err.contains("a reference names a record"),
            "{backend}: the walk passed the sound reference\n{err}"
        );
        let (out, err) = loft(&dir, backend, "read.loft", "ref_byte.store", "ref");
        assert_eq!(
            out, "loaded false",
            "{backend} ref_byte: the image is refused\n{err}"
        );
        assert!(
            err.contains("[cr-check]") && err.contains("stored reference names byte 100000"),
            "{backend} ref_byte: and the walk says which number\n{err}"
        );
    }
    let _ = fa::remove_dir_all(&dir);
}

const LIST_WRITER: &str = r#"struct N { v: integer, next: N? }
struct W { t: N }
struct K { v: integer, kids: vector<K> }

fn main() {
  for n in [3, 20000] {
    l = N { v: 0, next: null };
    for i in 1..n { l = N { v: i, next: l }; }
    w = W { t: l };
    println("wrote {store_persist_copy(w, "list{n}.store")}");
  }
  k = K { v: 0, kids: [] };
  for i in 1..20000 { k = K { v: i, kids: [k] }; }
  println("wrote {store_persist_copy(k, "nest.store")}");
}
"#;

const LIST_READER: &str = r#"struct N { v: integer, next: N? }
struct W { t: N }
struct K { v: integer, kids: vector<K> }

fn main() {
  p = env_variable("IMG") ?? "";
  if (env_variable("MODE") ?? "") == "nest" {
    k = K { v: 0, kids: [] };
    println("loaded {store_load(k, p)} v {k.v}");
    return;
  }
  w = W { t: N { v: -1, next: null } };
  if !store_load(w, p) { println("loaded false"); return; }
  s = 0;
  n = 0;
  c: N? = w.t;
  #ends "the list ends"
  while c != null { s += c!.v; n += 1; c = c!.next; }
  println("loaded true len {n} sum {s}");
}
"#;

// The same list under a program that added a field to its node and to the nest's: every node is
// converted, and each new field's default is computed from the node it is in.
const LIST_UPGRADER: &str = r#"struct N { v: integer, twice: integer = $.v * 2, next: N? }
struct W { t: N }
struct K { v: integer, kids: vector<K>, name: text = "k{$.v}" }

fn main() {
  p = env_variable("IMG") ?? "";
  if (env_variable("MODE") ?? "") == "nest" {
    k = K { v: 0, kids: [] };
    ok = store_load(k, p);
    d = 0;
    at: K? = k;
    #ends "the nest ends"
    while at != null { if at!.name == "k{at!.v}" { d += 1; } at = if len(at!.kids) > 0 { at!.kids[0] } else { null }; }
    println("loaded {ok} named {d}");
    return;
  }
  w = W { t: N { v: -1, next: null } };
  if !store_load(w, p) { println("loaded false"); return; }
  s = 0;
  n = 0;
  c: N? = w.t;
  #ends "the list ends"
  while c != null { s += c!.twice; n += 1; c = c!.next; }
  println("loaded true len {n} sum {s}");
}
"#;

/// `@FR-S-Sound`, loft#2973 — a value is as sound as its numbers, however deep it nests: what a
/// save wrote, a load reads back.  A ring of records that own each other is still refused.
///
/// `W`'s root payload is at byte 16: `t` inline, its `v` and then the record of its `next` at
/// byte 24; a node of its own holds `v` at byte 8 and `next` at byte 16.
///
/// Expected, fixed in advance, on both backends: the list of 20000 loads as
/// `sum 199990000` (0 + … + 19999) and the nest of 20000 vectors with `v 19999`; converted by
/// a program with a new field each, the list sums `399980000` and every one of the 20000 nest
/// records has the name made from its own number.  The list of 3 whose last node names the
/// first one's `next` again is refused, its record being held by two values.
///
/// @falsified-at: 4f8ea80fb8 — `--interpret list20000.store` answered `loaded false`
///   (`nested more than 4096 deep`), as did the nest, on both backends.
#[test]
fn a_value_is_loaded_however_deep_it_nests() {
    let dir = std::env::temp_dir().join(format!("loft_image_deep_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("scratch");
    fa::write(dir.join("write.loft"), LIST_WRITER).expect("writer");
    fa::write(dir.join("read.loft"), LIST_READER).expect("reader");
    fa::write(dir.join("upgrade.loft"), LIST_UPGRADER).expect("upgrader");
    let (wrote, err) = loft(&dir, "--interpret", "write.loft", "", "");
    assert_eq!(wrote, "wrote true\nwrote true\nwrote true", "{err}");
    let mut ring = fa::read(dir.join("list3.store")).expect("the image");
    let second = u32_at(&ring, 24);
    let third = u32_at(&ring, second as usize * 8 + 16) as usize;
    ring[third * 8 + 16..third * 8 + 20].copy_from_slice(&second.to_le_bytes());
    fa::write(dir.join("ring.store"), &ring).expect("the ring");
    let sidecar = fa::read(dir.join("list3.store.dschema")).expect("its sidecar");
    fa::write(dir.join("ring.store.dschema"), &sidecar).expect("a sidecar");
    let mut backends = vec!["--interpret"];
    if loft::platform::c_runtime_posix_host() {
        backends.push("--native-c");
    }
    let cells = [
        ("read.loft", "list3.store", "", "loaded true len 3 sum 3"),
        (
            "read.loft",
            "list20000.store",
            "",
            "loaded true len 20000 sum 199990000",
        ),
        ("read.loft", "nest.store", "nest", "loaded true v 19999"),
        (
            "upgrade.loft",
            "list20000.store",
            "",
            "loaded true len 20000 sum 399980000",
        ),
        (
            "upgrade.loft",
            "nest.store",
            "nest",
            "loaded true named 20000",
        ),
        ("read.loft", "ring.store", "", "loaded false"),
        ("upgrade.loft", "ring.store", "", "loaded false"),
    ];
    for backend in backends {
        for (program, image, mode, want) in cells {
            let (out, err) = loft(&dir, backend, program, image, mode);
            assert_eq!(out, want, "{backend} {program} {image}\n{err}");
            assert!(
                image != "ring.store" || err.contains("is held by two values"),
                "{backend} {program}: the ring is refused as one\n{err}"
            );
        }
    }
    let _ = fa::remove_dir_all(&dir);
}

const FILE_WRITER: &str = r#"struct D { id: integer, f: File }
struct W { n: integer, f: File, by: hash<D[id]> }

fn main() {
  w = W { n: 5, f: file("own.txt"), by: [] };
  w.by += [D { id: 7, f: file("own.txt") }];
  println("wrote {store_persist_copy(w, "file.store")}");
  h: hash<D[id]> = [];
  h += [D { id: 7, f: file("own.txt") }];
  println("wrote {store_persist_copy(h, "files.store")}");
}
"#;

const FILE_READER: &str = r#"struct D { id: integer, f: File }
struct W { n: integer, f: File, by: hash<D[id]> }

fn all(f: File) -> text { f#read(30) as text }

fn main() {
  p = env_variable("IMG") ?? "";
  a = file("other.txt");
  b = file("other.txt");
  first = a#read(3) as text;
  second = b#read(3) as text;
  if (env_variable("MODE") ?? "") == "key" {
    h: hash<D[id]> = [];
    ok = store_load_key(h, p, 7);
    println("{first} {second} {ok} [{all(h[7].f)}]");
    return;
  }
  w = W { n: 0, f: file("unset.txt"), by: [] };
  ok = store_load(w, p);
  println("{first} {second} {ok} [{all(w.f)}] [{all(w.by[7].f)}]");
}
"#;

/// `@FR-H-Handle` — a `File` read from an image names no open handle: it opens the file its
/// path names, whatever number the image holds where the writer's handle was.
///
/// The number was used as it stood, so it named whichever file the reading program had open
/// under it.  The reader opens `other.txt` twice first.  Each cell writes one number over
/// every handle in the image and loads it whole, one entry by its key, and through the
/// conversion of a layout with one field more.
///
/// Expected, fixed in advance, on both backends: `oth oth true`, then `own content` for each
/// `File` loaded; the untouched images answer the same.
///
/// @falsified-at: 0801bff7fe — `--interpret read.loft file_0` read `other content` for both.
#[test]
fn a_file_in_an_image_opens_the_file_its_path_names() {
    let dir = std::env::temp_dir().join(format!("loft_image_file_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("scratch");
    fa::write(dir.join("own.txt"), "own content").expect("a file");
    fa::write(dir.join("other.txt"), "other content").expect("a file");
    fa::write(dir.join("write.loft"), FILE_WRITER).expect("writer");
    fa::write(dir.join("read.loft"), FILE_READER).expect("reader");
    let newer = FILE_READER
        .replace(
            "struct W { n: integer,",
            "struct W { n: integer, more: integer,",
        )
        .replace("W { n: 0,", "W { n: 0, more: 0,");
    fa::write(dir.join("newer.loft"), newer).expect("reader");
    let (wrote, err) = loft(&dir, "--interpret", "write.loft", "", "");
    assert_eq!(wrote, "wrote true\nwrote true", "{err}");

    // A `File` that was never opened: its path's record, then the null handle.
    let unopened = i32::MIN.to_le_bytes();
    let handles = |image: &[u8]| -> Vec<usize> {
        (24..image.len() - 4)
            .step_by(4)
            .filter(|&b| {
                let path = u32_at(image, b - 4) as usize * 8;
                image[b..b + 4] == unopened
                    && path != 0
                    && image.get(path + 8..path + 15) == Some(b"own.txt".as_slice())
            })
            .collect()
    };
    let mut images = vec!["file".to_string()];
    let mut keyed = vec!["files".to_string()];
    for (base, names, count) in [("file", &mut images, 2), ("files", &mut keyed, 1)] {
        let image = fa::read(dir.join(format!("{base}.store"))).expect("the image");
        let sidecar = fa::read(dir.join(format!("{base}.store.dschema"))).expect("its sidecar");
        let at = handles(&image);
        // A record the writer gave back may still hold one more.
        assert!(at.len() >= count, "{base}: {} handles found", at.len());
        for number in [0u32, 1, 4, 5, 1000] {
            let mut changed = image.clone();
            for b in &at {
                changed[*b..*b + 4].copy_from_slice(&number.to_le_bytes());
            }
            let name = format!("{base}_{number}");
            fa::write(dir.join(format!("{name}.store")), &changed).expect("an image");
            fa::write(dir.join(format!("{name}.store.dschema")), &sidecar).expect("a sidecar");
            names.push(name);
        }
    }
    let mut backends = vec!["--interpret"];
    if loft::platform::c_runtime_posix_host() {
        backends.push("--native-c");
    }
    for backend in backends {
        for image in &images {
            for program in ["read.loft", "newer.loft"] {
                let (out, err) = loft(&dir, backend, program, &format!("{image}.store"), "");
                assert_eq!(
                    out, "oth oth true [own content] [own content]",
                    "{backend} {program} {image}\n{err}"
                );
            }
        }
        for image in &keyed {
            let (out, err) = loft(&dir, backend, "read.loft", &format!("{image}.store"), "key");
            assert_eq!(
                out, "oth oth true [own content]",
                "{backend} {image}\n{err}"
            );
        }
    }
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-S-Sound` — the layout an image was written under holds together before the conversion
/// reads the image through it: every type takes room, a field lies inside its struct, and no
/// struct holds itself.
///
/// The offsets and sizes were followed as they stood.  Each cell changes one of them in the
/// sidecar of `OLD_WRITER`'s first image and leaves the image alone.
///
/// Expected, fixed in advance, on both backends: the untouched pair converts as
/// `a 5 len 4 sum 406 b 0`; each changed one is refused, the line saying which type.
///
/// @falsified-at: 0801bff7fe — `--interpret field_past_its_struct` stopped on a store bound.
#[test]
fn a_layout_that_does_not_hold_together_refuses_the_conversion() {
    let dir = std::env::temp_dir().join(format!("loft_image_layout_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("scratch");
    fa::write(dir.join("write.loft"), OLD_WRITER).expect("writer");
    fa::write(dir.join("read.loft"), NEW_READER).expect("reader");
    let (wrote, err) = loft(&dir, "--interpret", "write.loft", "", "");
    assert_eq!(wrote, "wrote true\nwrote true", "{err}");
    let image = fa::read(dir.join("old.store")).expect("the image");
    let sidecar = fa::read_to_string(dir.join("old.store.dschema")).expect("its sidecar");
    let cells = [
        (
            "field_past_its_struct",
            "a@0:integer",
            "a@9000:integer",
            "does not lie inside",
        ),
        (
            "type_without_size",
            "integer\tsize=8",
            "integer\tsize=0",
            "has no size",
        ),
        (
            "element_without_size",
            "integer\tsize=8",
            "Zero\tsize=0\tstruct{}\ninteger\tsize=8",
            "`Zero` has no size",
        ),
        ("struct_in_itself", "a@0:integer", "a@0:W", "holds itself"),
    ];
    for (tag, from, to, _) in cells {
        assert!(sidecar.contains(from), "{tag}: `{from}` in\n{sidecar}");
        fa::write(dir.join(format!("{tag}.store")), &image).expect("an image");
        // A vector's line names its element's size too: the layout still agrees with itself.
        let mut changed = sidecar.replace(from, to);
        if tag == "type_without_size" {
            changed = changed.replace("elem_size=8", "elem_size=0");
        }
        if tag == "element_without_size" {
            changed = changed.replace("vector<integer>(elem_size=8)", "vector<Zero>(elem_size=0)");
            assert!(
                changed.contains("vector<Zero>"),
                "{tag}: no vector in\n{changed}"
            );
        }
        fa::write(dir.join(format!("{tag}.store.dschema")), changed).expect("a sidecar");
    }
    let mut backends = vec!["--interpret"];
    if loft::platform::c_runtime_posix_host() {
        backends.push("--native-c");
    }
    for backend in backends {
        let (out, err) = loft(&dir, backend, "read.loft", "old.store", "");
        assert_eq!(out, "loaded true a 5 len 4 sum 406 b 0", "{backend}\n{err}");
        for (tag, _, _, why) in cells {
            let (out, err) = loft(&dir, backend, "read.loft", &format!("{tag}.store"), "");
            assert_eq!(out, "loaded false", "{backend} {tag}\n{err}");
            assert!(
                err.contains(why),
                "{backend} {tag}: and says why ({why})\n{err}"
            );
        }
    }
    let _ = fa::remove_dir_all(&dir);
}

const HELD_WRITER: &str = r#"struct R { k: integer, w: text }
struct S { t: text }
struct N { v: integer, next: N? }
struct G { all: vector<R>, by: hash<R[k]> }
struct W { a: text, b: text, nums: vector<integer>, more: vector<integer>, rows: vector<S>, c: N?, d: N?, g: G, h: G }

fn main() {
  w = W { a: "first", b: "other", nums: [0, 0], more: [3, 4], rows: [S { t: "row" }], g: G { }, h: G { } };
  w.c = N { v: 5, next: N { v: 6, next: null } };
  w.d = N { v: 7, next: N { v: 8, next: null } };
  for i in 0..3 { w.g.all += [R { k: i, w: "g{i}" }]; w.h.all += [R { k: 10 + i, w: "h{i}" }]; }
  println("wrote {store_persist_copy(w, "held.store")}");
}
"#;

const HELD_READER: &str = r#"struct R { k: integer, w: text }
struct S { t: text }
struct N { v: integer, next: N? }
struct G { all: vector<R>, by: hash<R[k]> }
struct W { a: text, b: text, nums: vector<integer>, more: vector<integer>, rows: vector<S>, c: N?, d: N?, g: G, h: G }

fn main() {
  w = W { a: "", b: "", g: G { }, h: G { } };
  if !store_load(w, env_variable("IMG") ?? "") { println("loaded false"); return; }
  w.g.by[1]!.w = "changed";
  println("loaded true {w.a} {w.b} {w.nums} {w.more} {w.rows[0]!.t} {w.c!.next!.v} {w.d!.next!.v} {w.g.all[1]!.w} {w.h.by[11]!.w}");
}
"#;

/// `@FR-S-Sound` — a record of an image has one holder.
///
/// The walk asked of each number whether it names a record that is large enough, and not
/// whether another value names that record too.  Two values of one record then loaded, and a
/// write through the one changed the other: a text of `rows` read what was written to `nums`.
///
/// The root's payload is at byte 16, every slot four bytes: `a`, `b`, `nums`, `more`, `rows`,
/// `c`, `d`, then `g` and `h`, each its array and its table.  An array record holds its
/// elements' record numbers from byte 8.
///
/// Expected, fixed in advance, on both backends: the image as written loads, its elements
/// shared by the array and the table of one `G` (the write through `by` is read through
/// `all`); each copy with one number changed is refused, the line saying `is held by two
/// values`.
///
/// @falsified-at: 0801bff7fe — on both backends seven of the eight copies loaded (`texts`
///   answered `first first`, `children` `6 6`) and `tables` ended the program on a missing key.
#[test]
fn a_record_two_values_hold_refuses_the_load() {
    let dir = std::env::temp_dir().join(format!("loft_image_held_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("scratch");
    fa::write(dir.join("write.loft"), HELD_WRITER).expect("writer");
    fa::write(dir.join("read.loft"), HELD_READER).expect("reader");
    let (wrote, err) = loft(&dir, "--interpret", "write.loft", "", "");
    assert_eq!(wrote, "wrote true", "{err}");
    let image = fa::read(dir.join("held.store")).expect("the image");
    let sidecar = fa::read(dir.join("held.store.dschema")).expect("its sidecar");
    let slot = |n: usize| 16 + 4 * n;
    let [g_all, h_all] = [7, 9].map(|n| u32_at(&image, slot(n)) as usize * 8);
    // Each cell: the slot that is changed, and the one whose record it names then.
    let cells: [(&str, usize, usize); 8] = [
        ("texts", slot(1), slot(0)),
        ("vectors", slot(3), slot(2)),
        ("vectors_of_two_types", slot(4), slot(2)),
        ("children", slot(6), slot(5)),
        ("arrays", slot(9), slot(7)),
        ("tables", slot(10), slot(8)),
        ("elements_of_two_structs", h_all + 8, g_all + 8),
        ("an_element_twice", g_all + 12, g_all + 8),
    ];
    for (tag, at, from) in cells {
        let mut changed = image.clone();
        changed.copy_within(from..from + 4, at);
        assert_ne!(changed, image, "{tag}: the cell changes the image");
        fa::write(dir.join(format!("{tag}.store")), &changed).expect("an image");
        fa::write(dir.join(format!("{tag}.store.dschema")), &sidecar).expect("a sidecar");
    }
    let mut backends = vec!["--interpret"];
    if loft::platform::c_runtime_posix_host() {
        backends.push("--native-c");
    }
    for backend in backends {
        let (out, err) = loft(&dir, backend, "read.loft", "held.store", "");
        assert_eq!(
            out, "loaded true first other [0,0] [3,4] row 6 8 changed h1",
            "{backend}: the image as written\n{err}"
        );
        for (tag, _, _) in cells {
            let (out, err) = loft(&dir, backend, "read.loft", &format!("{tag}.store"), "");
            assert_eq!(
                out, "loaded false",
                "{backend} {tag}: the image is refused\n{err}"
            );
            assert!(
                err.contains("is held by two values"),
                "{backend} {tag}: and the refusal says why\n{err}"
            );
        }
    }
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-S-Sound`, `@FR-S-Pair`, `@FR-H-Removed` — a save answers true exactly when it wrote an
/// image a load takes.
///
/// Expected, fixed in advance, on both backends.  A reference to a removed record reads null, so
/// the value holding it verifies, is saved, and reads null in the loaded copy, which holds the
/// five records left.
/// A reference to a struct kept inside another one cannot be carried: the save answers false and
/// leaves the earlier file, which the load reads back.
///
/// @falsified-at: 055e1772ac — removed: `store_verify` answered false on both backends and the
/// interpreter's save false; inline: the C build's save answered true and the load refused the
/// file (`loaded false`).
#[test]
fn a_save_answers_true_for_what_a_load_takes() {
    let removed = r#"
struct R { k: integer, w: text }
struct G { all: vector<R>, by: hash<R[k]>, pick: reference<R>? }
fn main() {
  g = G { };
  for i in 0..6 { g.all += [R { k: i, w: "w{i}" }]; }
  g.pick = g.by[2];
  println("saved {store_persist_copy(g, "a.store")}");
  g.by[2] = null;
  println("saved {store_verify(g)} {store_persist_copy(g, "a.store")}");
  h = G { };
  println("loaded {store_load(h, "a.store")} {len(h.all)} {h.pick == null} {store_verify(h)}");
}
"#;
    let inline = r#"
struct P { x: integer, y: integer }
struct R { p: P, n: integer }
struct G { all: vector<R>, whole: reference<R>?, at: reference<P>? }
fn main() {
  g = G { };
  for i in 0..3 { g.all += [R { p: P { x: i, y: 2 * i }, n: i }]; }
  g.whole = g.all[1];
  println("saved {store_persist_copy(g, "a.store")}");
  g.at = g.all[2].p;
  println("saved {store_persist_copy(g, "a.store")}");
  h = G { };
  println("loaded {store_load(h, "a.store")} {len(h.all)} {h.whole?.p.y ?? -1}");
}
"#;
    let dir = std::env::temp_dir().join(format!("loft_image_save_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("scratch");
    for (program, read_back) in [
        (removed, "saved true true\nloaded true 5 true true"),
        (inline, "saved false\nloaded true 3 2"),
    ] {
        fa::write(dir.join("save.loft"), program).unwrap();
        for backend in ["--interpret", "--native"] {
            let (out, err) = loft(&dir, backend, "save.loft", "", "");
            assert_eq!(out, format!("saved true\n{read_back}"), "{backend}\n{err}");
        }
    }
    let _ = fa::remove_dir_all(&dir);
}

/// `@FR-S-Side`, `@FR-H-Removed` — an image is read without the removed records of the value it
/// is loaded into: a reference in it that names no record is refused, not read as null because
/// that value once had a removed record there.
///
/// Expected, fixed in advance, on both backends: of the copies whose reference names record 0 to
/// 199, a load takes the null (0) and the six that name one of the image's six records, so 7, into
/// a value that removed six records of its own before.
///
/// Falsified with the C load leaving the target's removed set in place for the walk: 25 taken.
#[test]
fn a_load_does_not_read_the_removed_records_of_its_target() {
    let program = r#"
struct R { k: integer, w: text }
struct G { all: vector<R>, by: hash<R[k]>, pick: reference<R>? }
fn full() -> G { g = G { }; for i in 0..6 { g.all += [R { k: i, w: "w{i}" }]; } g }
fn main() {
  if (env_variable("MODE") ?? "") == "write" {
    g = full();
    g.pick = g.by[2];
    println("saved {store_persist_copy(g, "a.store")}");
    return;
  }
  took = 0;
  gone = 0;
  for i in 0..200 {
    h = full();
    for k in 0..6 { h.pick = h.by[k]; h.by[k] = null; }
    if h.pick == null { gone += 1; }
    if store_load(h, "c{i}.store") { took += 1; }
  }
  println("gone {gone} took {took}");
}
"#;
    let dir = std::env::temp_dir().join(format!("loft_image_target_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("scratch");
    fa::write(dir.join("p.loft"), program).unwrap();
    let (out, err) = loft(&dir, "--interpret", "p.loft", "", "write");
    assert_eq!(out, "saved true", "{err}");
    let image = fa::read(dir.join("a.store")).unwrap();
    let sidecar = fa::read(dir.join("a.store.dschema")).unwrap();
    // The root's one reference: slot, record, and byte 8 of it.
    let at = (16..48)
        .step_by(4)
        .find(|&b| u32_at(&image, b + 4) != 0 && u32_at(&image, b + 8) == 8)
        .expect("the reference in the root record");
    for n in 0..200u32 {
        let mut copy = image.clone();
        copy[at + 4..at + 8].copy_from_slice(&n.to_le_bytes());
        fa::write(dir.join(format!("c{n}.store")), copy).unwrap();
        fa::write(dir.join(format!("c{n}.store.dschema")), &sidecar).unwrap();
    }
    for backend in ["--interpret", "--native"] {
        let (out, err) = loft(&dir, backend, "p.loft", "", "read");
        let tail: String = err.lines().rev().take(4).collect::<Vec<_>>().join("\n");
        assert_eq!(out, "gone 200 took 7", "{backend}\n{tail}");
    }
    let _ = fa::remove_dir_all(&dir);
}
