// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! @PLN157 § V-s (loft#1426) — a loop that APPENDS a record element (the mint group:
//! `OpPreAllocVector · OpNewRecord · in-place sets or a retbuf callee · OpFinishRecord`)
//! still hoists its invariant record scalars on the native backend.
//!
//! The mint is a mover admitted like a push (`@FR-R-Mint` beside `@FR-R-Alias`); a write
//! into the freshly minted element — a literal element's direct sets, § V-d's
//! `OpCopyRecord` delivery tail — evicts nothing, because a record minted inside the body
//! cannot be named by a variable whose getter the prelude already ran.  The cell corpus
//! (`bytecode-comparisons/V-s-mint-hoist-cells.loft`) can only say the VALUES hold; this
//! pins the EMISSION per cell — which cells hoist, how many scalars each — and the switch
//! (`LOFT_NO_MINT_HOIST=1`) that restores the per-iteration reads, which is what makes it
//! red on the build before the admission and on one that lost it.  Read off `--native-emit`.
use loft::file_access as fa;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const CELLS: &str =
    "doc/claude/plans/157-native-4x-drawing/bytecode-comparisons/V-s-mint-hoist-cells.loft";

/// `(function, hoisted scalars)` — the predictions written beside the cells before the
/// admission existed, and confirmed by the first run.
const EXPECTED: &[(&str, usize)] = &[
    ("n_seg1", 4),   // c1: the literal append — a.ptx, a.pty, b.ptx, b.pty
    ("n_seg2", 4),   // c2: the call append (smooth's shape), § V-d delivery admitted
    ("n_mint3", 2),  // c3: an owned local out vector
    ("n_mint4", 1),  // c4: growth across 100 elements
    ("n_mint5", 2),  // c5: a mint and a fused push, two exclusive movers
    ("n_mint6", 3),  // c6: boolean, integer, float kinds
    ("n_mint7", 0),  // c7: a keyed container is a keyed insert — not admitted
    ("n_mint8", 0),  // c8: index of one-field records — keyed, and a field path
    ("n_mint9", 0),  // c9: the loop writes the field through the parameter
    ("n_mint10", 0), // c10: the write arrives through a `&` alias — evicted by type
    ("n_mint11", 0), // c11: the pushed vector is rebound — the C writer keeps the reads
    ("n_mint12", 0), // c12: the `v[i]?` discharge's default-record OpDatabase blocks
    ("n_mint13", 2), // c13: same-type local survives the mint's own element writes
    ("n_mint14", 1), // c14: a field-path mint is admitted (`(R-Mint)`'s field clause): `a.ptx` hoists
    ("n_mint16", 1), // c16: outer mints and hoists a.ptx; a.pty evicted by the element write
];

fn emit(src: &Path, out: &Path, env: &[(&str, &str)]) -> String {
    let mut cmd =
        loft::platform::process::harness_command(PathBuf::from(env!("CARGO_BIN_EXE_loft")));
    cmd.arg("--native")
        .arg("--native-emit")
        .arg(out)
        .arg(src)
        .env("LOFT_TIMEOUT", "120");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let status = cmd.output().expect("spawn loft --native-emit");
    assert!(
        fa::exists(out),
        "no C emitted (exit {:?}): {}",
        status.status,
        String::from_utf8_lossy(&status.stderr)
    );
    fa::read_to_string(out).expect("read the emitted C")
}

/// Per emitted function: how many `s<N>` scalars its preludes bind.
fn scalar_counts(c: &str) -> HashMap<String, usize> {
    let mut map: HashMap<String, usize> = HashMap::new();
    let mut current = String::new();
    for line in c.lines() {
        if !line.starts_with(' ')
            && line.ends_with(") {")
            && let Some((head, _)) = line.split_once("(loft_cx *cx")
        {
            // A body with a frame of its own is `<name>__fr`.
            let name = head.rsplit([' ', '*']).next().unwrap_or(head);
            current = name.trim_end_matches("__fr").to_string();
        }
        let mut words = line.split_whitespace();
        let bound = words.nth(1).and_then(|w| w.strip_prefix('s'));
        if line.starts_with(' ')
            && bound.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            && words.next() == Some("=")
        {
            *map.entry(current.clone()).or_default() += 1;
        }
    }
    map
}

fn cells() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(CELLS)
}

/// The rule on: each cell hoists what [`EXPECTED`] says, which shows that [`scalar_counts`] can
/// see a hoisted scalar at all.
#[test]
fn a_record_appending_loop_hoists_its_scalars() {
    let out = std::env::temp_dir().join("loft_mint_hoist_on.c");
    let got = scalar_counts(&emit(&cells(), &out, &[]));
    for (name, want) in EXPECTED {
        assert_eq!(got.get(*name).copied().unwrap_or(0), *want, "{name}");
    }
    let _ = fa::remove_file(&out);
}

#[test]
fn the_switch_restores_the_per_iteration_reads() {
    let out = std::env::temp_dir().join("loft_mint_hoist_off.c");
    let c = emit(&cells(), &out, &[("LOFT_NO_MINT_HOIST", "1")]);
    let got = scalar_counts(&c);
    for (name, _) in EXPECTED {
        assert_eq!(
            got.get(*name).copied().unwrap_or(0),
            0,
            "{name}: under LOFT_NO_MINT_HOIST=1 a record-appending loop hoists nothing"
        );
    }
    let _ = fa::remove_file(&out);
}
