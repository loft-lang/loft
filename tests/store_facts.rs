// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! The stores' facts travel in the image written right after the scope pass
//! (`Definition::store_facts`, filled from `store_records::store_facts` before
//! `LOFT_EMIT_SCOPED` writes it), so the image's per-function state (`report::state_report`'s
//! `[state]` lines) tells what each store does in the source's terms; an image written before
//! the scope pass carries none.  The program is a closure kept across loop passes, where
//! `@FR-L-CapKeep` says the record each pass builds is released ONCE, by the last name to let
//! go of it — the rebind of `first` on the next pass, or `first`'s end — and the store it
//! captures once, by `w`'s end or the record's cascade.  The facts' own text is guarded by
//! `store_facts_tell_each_store_in_the_sources_terms` (`tests/ownership_oracle.rs`); this
//! guards that the image carries it, that no lowering temp reaches it, and that a view is told
//! apart from an owner and an elided copy (`owners=` / `views=` / `elided=`, `Hold`).
//!
//! @falsified-at: hand-measured on 597215c9b + this change — by the run that wrote this test.
//!   CHANNEL: `Definition::store_facts` read back from the image.
//!   ARMED: LOFT_EMIT_SCOPED / LOFT_EMIT_PARSED (set by the test).
//!   WITNESS: with main.rs's fill dropped (the facts computed, never stored), the first test
//!   failed: left `[]`, right the two `n_every` lines pinned here.  With the struct-projection
//!   test off (`view_type` false), it failed: left `owners=b elided=c,v`, right
//!   `owners=b views=v elided=c`.  With a borrow through a lowering temp always an owner (the
//!   other-source-local test off), `n_walked` read `owners=e,ps`.  With `Function::is_walk_hold` answering
//!   false, `n_walked` lost `walks=25` and `n_hashed` read `owners=h ends=6:end(h)`.

// The image is read back with `ir_read::open_data`, which exists only with the `mmap` feature.
#![cfg(feature = "mmap")]

const PROG: &str = "struct In { v: vector<integer> }
struct Box { inner: In }
fn mk(n: integer) -> In { In { v: [1, 2, n] } }
fn every() -> integer {
  w = mk(3);
  first = fn() -> integer { 0 };
  for _ in 0..2 {
    f = fn() -> integer { len(w.v) };
    first = f;
  }
  first()
}
fn main() {
  println(\"{every()} {viewed()} {walked()}\");
}
fn viewed() -> integer {
  b = Box { inner: mk(5) };
  v = b.inner;
  c = b.inner.v;
  len(v.v) + len(c)
}
fn walked() -> integer {
  ps = [In { v: [1] }, In { v: [2, 3] }];
  n = 0;
  for e in ps { n += len(e.v); }
  n
}
";

/// Each walk kind over a collection a local owns: a hash walk (its scratch holds the
/// collection), a sorted walk over the local (`OpIterate` takes it), a comprehension (its
/// source temp holds it).
const WALKS: &str = "struct P { k: integer, v: text }
fn hashed() -> integer {
  h: hash<P[k]> = [P { k: 2, v: \"a\" }, P { k: 4, v: \"b\" }];
  t = 0;
  for p in h { t += p.k; }
  t
}
fn ordered() -> integer {
  s: sorted<P[k]> = [P { k: 2, v: \"a\" }, P { k: 4, v: \"b\" }];
  t = 0;
  for p in s { t += p.k; }
  t
}
fn built() -> integer {
  v = [1, 2, 3];
  w = [for x in v { x * 2 }];
  len(w)
}
fn main() { println(\"{hashed()} {ordered()} {built()}\"); }
";

fn emit(var: &str) -> (String, loft::data::Data) {
    emit_prog(PROG, var)
}

fn emit_prog(src: &str, var: &str) -> (String, loft::data::Data) {
    let dir = std::env::temp_dir().join(format!(
        "loft-store-facts-{}-{var}-{}",
        std::process::id(),
        src.len()
    ));
    loft::file_access::create_dir_all(&dir).unwrap();
    let prog = dir.join("p.loft");
    let img = dir.join("p.img");
    loft::file_access::write(&prog, src).unwrap();
    let mut cmd = loft::platform::process::harness_command(std::path::PathBuf::from(env!(
        "CARGO_BIN_EXE_loft"
    )));
    cmd.arg("--no-warnings").arg(&prog).env(var, &img);
    let o = cmd.output().expect("loft runs");
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    let data = loft::ir_read::open_data(&img.to_string_lossy())
        .unwrap_or_else(|e| panic!("no image ({e}): {err}"));
    (String::from_utf8_lossy(&o.stdout).into_owned(), data)
}

fn facts(data: &loft::data::Data, name: &str) -> String {
    let d = data.def_nr(name);
    assert_ne!(d, u32::MAX, "no `{name}` in the image");
    data.def(d).store_facts.clone()
}

#[test]
fn a_scoped_image_tells_what_each_store_does_in_the_sources_terms() {
    let (_, data) = emit("LOFT_EMIT_SCOPED");
    let every = facts(&data, "n_every");
    let lines: Vec<&str> = every.lines().collect();
    assert_eq!(
        lines,
        [
            "store=mk@5 owners=w in=record@8 ends=11:end(w),11:with(record@8)",
            "store=record@8 owners=f,first holds=mk@5 ends=9:rebind(first),11:end(first)",
        ],
        "n_every's facts:\n{every}"
    );
    for l in &lines {
        assert!(
            !l.contains("__") && !l.contains("___clos"),
            "a lowering temp in a fact: {l}"
        );
    }
    assert_eq!(facts(&data, "n_mk"), "store=new@3 returned");
    // `b` owns its record; `v = b.inner`, a struct-typed projection, views it (`@FR-B-View`);
    // `c = b.inner.v` is a plain bind of a vector, a copy by `@FR-B-Copy`, which the lowering
    // shares with `b`'s store instead (`elided=`).  The store ends once, with `b`.
    let viewed = facts(&data, "n_viewed");
    assert_eq!(
        viewed.lines().nth(1),
        Some("store=new@17 owners=b views=v elided=c ends=20:end(b)"),
        "n_viewed's facts:\n{viewed}"
    );
    // A walk's loop variable views the element it was given (`@FR-I-Item`): it reaches `ps`'s
    // store through the iterator, a lowering temp, and is a view of the store `ps` owns.
    assert_eq!(
        facts(&data, "n_walked"),
        "store=new@23 owners=ps views=e walks=25 ends=26:end(ps)"
    );
}

#[test]
fn an_image_before_the_scope_pass_carries_no_facts() {
    let (_, data) = emit("LOFT_EMIT_PARSED");
    assert_eq!(facts(&data, "n_every"), "");
}

/// The line of the store fact of `name` that holds `owner`, by its `owners=` list.
fn fact_of(data: &loft::data::Data, name: &str, owner: &str) -> String {
    let all = facts(data, name);
    all.lines()
        .find(|l| l.contains(&format!(" owners={owner} ")))
        .unwrap_or_else(|| panic!("no store owned by `{owner}` in {name}:\n{all}"))
        .to_string()
}

#[test]
fn a_walk_holds_the_collection_it_walks() {
    // `@FR-I-Replace`: a walk goes on over the collection it started with, so it holds that
    // collection from its start to its end — `walks=<line>` on the store, from the walk's hold
    // (`Function::is_walk_hold`) or, over an ordered collection a local names, its `OpIterate`.
    let (out, data) = emit_prog(WALKS, "LOFT_EMIT_SCOPED");
    let _ = out;
    assert_eq!(
        fact_of(&data, "n_hashed", "h"),
        "store=copy@3 owners=h walks=5 ends=6:end(h)"
    );
    assert_eq!(
        fact_of(&data, "n_ordered", "s"),
        "store=copy@9 owners=s walks=11 ends=12:end(s)"
    );
    assert!(fact_of(&data, "n_built", "v").contains(" walks=16 "));
    assert!(!fact_of(&data, "n_built", "w").contains(" walks="));
}
