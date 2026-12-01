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
//! guards that the image carries it, and that no lowering temp reaches it.
//!
//! @falsified-at: hand-measured on 597215c9b + this change — by the run that wrote this test.
//!   CHANNEL: `Definition::store_facts` read back from the image.
//!   ARMED: LOFT_EMIT_SCOPED / LOFT_EMIT_PARSED (set by the test).
//!   WITNESS: with main.rs's fill dropped (the facts computed, never stored), the first test
//!   failed: left `[]`, right the two `n_every` lines pinned here.

const PROG: &str = "struct In { v: vector<integer> }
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
  println(\"{every()}\");
}
";

fn emit(var: &str) -> (String, loft::data::Data) {
    let dir = std::env::temp_dir().join(format!("loft-store-facts-{}-{var}", std::process::id()));
    loft::file_access::create_dir_all(&dir).unwrap();
    let prog = dir.join("p.loft");
    let img = dir.join("p.img");
    loft::file_access::write(&prog, PROG).unwrap();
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
            "store=mk@4 named=w in=record@7 ends=10:end(w),10:with(record@7)",
            "store=record@7 named=f,first holds=mk@4 ends=8:rebind(first),10:end(first)",
        ],
        "n_every's facts:\n{every}"
    );
    for l in &lines {
        assert!(
            !l.contains("__") && !l.contains("___clos"),
            "a lowering temp in a fact: {l}"
        );
    }
    assert_eq!(facts(&data, "n_mk"), "store=new@2 returned");
}

#[test]
fn an_image_before_the_scope_pass_carries_no_facts() {
    let (_, data) = emit("LOFT_EMIT_PARSED");
    assert_eq!(facts(&data, "n_every"), "");
}
