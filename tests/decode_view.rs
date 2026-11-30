// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-R-DecodeView` instance 1 — which functions decode into spans of their frame, and
//! which region functions are written again to read them, PINNED on the cells
//! (`tests/scripts/a-decoded-text-is-read-where-it-lies.loft`).  The cells' values hold either
//! way, so only this pin sees an admission move; it reads the C (`--native-emit`).  The plan
//! is empty in a build that ships the live tier, so the cells run here on the release build,
//! with the rule on and off.
use std::path::{Path, PathBuf};
use std::process::Command;

const CELLS: &str = "tests/scripts/a-decoded-text-is-read-where-it-lies.loft";

/// The roots: each names its frame for the length of its call (a root's `__wr` work twin
/// under a wrapper of its own).
const ROOTS: &[&str] = &[
    "n_copied",
    "n_count_unread",
    "n_first_key",
    "n_lookup",
    "n_measure",
    "n_mixed",
    "n_nested",
    "n_shout",
    "n_walk_values",
];

/// The region: every function a decoded value reaches from a root, as its `__dv` twin.  `len`
/// is not in it: `@FR-R-Wrapper` writes the call of its one-op stdlib wrapper as the op itself
/// (`wrapper_inline`, in the IR), so no decoded value reaches `t_6vector_len`.
const TWINS: &[&str] = &["n_dec", "n_get", "n_read_v", "n_text_of"];

fn loft() -> Command {
    let mut cmd =
        loft::platform::process::harness_command(PathBuf::from(env!("CARGO_BIN_EXE_loft")));
    cmd.env("LOFT_TIMEOUT", "300")
        .env("LOFT_NATIVE_NO_CACHE", "1")
        .env_remove("LOFT_NO_DECODE_VIEW");
    cmd
}

fn cells() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(CELLS)
}

/// The release build's C for the cells: the roots, the twins, and how many span writes the
/// twins make.
fn emitted(env: &[(&str, &str)], tag: &str) -> (Vec<String>, Vec<String>, usize) {
    let out = std::env::temp_dir().join(format!("loft_decode_view_{tag}_{}.c", std::process::id()));
    let mut cmd = loft();
    cmd.arg("--ship")
        .arg("--native")
        .arg("--native-emit")
        .arg(&out)
        .arg(cells());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let res = cmd.output().expect("spawn loft --native-emit");
    let text = loft::file_access::read_to_string(&out).unwrap_or_else(|e| {
        panic!(
            "no C emitted ({e}; exit {:?}): {}",
            res.status,
            String::from_utf8_lossy(&res.stderr)
        )
    });
    let _ = loft::file_access::remove_file(&out);
    let mut roots = Vec::new();
    let mut twins = Vec::new();
    let mut current: Option<String> = None;
    for line in text.lines() {
        // A function's definition: `static … n_name(loft_cx *cx, …) {`.
        if line.ends_with('{')
            && !line.starts_with(' ')
            && let Some((head, _)) = line.split_once("(loft_cx")
            && let Some(name) = head.rsplit(' ').next()
            && name.starts_with("n_")
        {
            current = Some(name.to_string());
            // A twin's ranged, destination or frame variant is the same twin; a work twin's
            // body under its frame wrapper (`__wr__dvw`) is no twin.
            if let Some((base, rest)) = name.split_once("__dv")
                && (rest.is_empty() || rest.starts_with('_'))
            {
                twins.push(base.to_string());
            }
        } else if line.contains("cx->dv_frame = v")
            && let Some(name) = current.take()
        {
            let name = name.strip_suffix("__wr").unwrap_or(&name);
            roots.push(name.to_string());
        }
    }
    roots.sort();
    roots.dedup();
    twins.sort();
    twins.dedup();
    let spans = text.matches("/* @FR-R-DecodeView */").count();
    (roots, twins, spans)
}

#[test]
fn the_roots_and_the_region_are_where_the_cells_say() {
    let (roots, twins, spans) = emitted(&[], "on");
    assert_eq!(roots, ROOTS, "the roots moved");
    assert_eq!(twins, TWINS, "the region moved");
    assert!(spans > 0, "the twins write no span");
}

#[test]
fn the_switch_keeps_every_field_owned() {
    let (roots, twins, spans) = emitted(&[("LOFT_NO_DECODE_VIEW", "1")], "off");
    assert!(
        roots.is_empty() && twins.is_empty() && spans == 0,
        "LOFT_NO_DECODE_VIEW=1 must emit no span: {roots:?} {twins:?} {spans}"
    );
}

#[test]
fn the_cells_hold_on_the_release_build() {
    for env in [("LOFT_TIMEOUT", "300"), ("LOFT_NO_DECODE_VIEW", "1")] {
        let out = loft()
            .arg("--ship")
            .arg(cells())
            .env(env.0, env.1)
            .output()
            .expect("spawn loft --ship");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success() && stdout.trim_end().ends_with("ok"),
            "the cells failed with {}={} (exit {:?}):\n{stdout}\n{stderr}",
            env.0,
            env.1,
            out.status
        );
    }
}

/// `@FR-R-DecodeView` — direct field literals `VBytes { value: bytes[at..at + arg] }` and
/// `VText { value: text_from_byte_range(bytes, at, at + arg) }` inside an early-exit map decoder
/// are admitted as frame spans without misclassifying the slice destination as a read of a
/// decoded byte string, and answer identically on `--interpret`, `--ship`, and
/// `LOFT_NO_DECODE_VIEW=1`.
#[test]
fn direct_slice_and_byte_range_field_literals_are_admitted_as_spans() {
    let pid = std::process::id();
    let src_path = std::env::temp_dir().join(format!("loft_dv_direct_{pid}.loft"));
    let c_path = std::env::temp_dir().join(format!("loft_dv_direct_{pid}.c"));
    let prog = r#"
enum Val {
  VNull,
  VInt { value: integer },
  VText { value: text },
  VBytes { value: vector<u8> },
  VMap { entries: vector<Entry> },
}
struct Entry { key: Val, value: Val }
struct Dec { value: Val, next: integer, ok: boolean }

fn read_v(bytes: vector<u8>, pos: integer, depth: integer) -> Dec {
  n = len(bytes);
  if pos + 1 >= n || depth > 8 { return Dec { value: VNull, next: pos, ok: false }; }
  tag = bytes[pos] ?? 0;
  arg = bytes[pos + 1] ?? 0;
  at = pos + 2;
  if tag == 1 { return Dec { value: VInt { value: arg - 100 }, next: at, ok: true }; }
  if tag == 3 {
    if at + arg > n { return Dec { value: VNull, next: pos, ok: false }; }
    return Dec { value: VBytes { value: bytes[at..at + arg] }, next: at + arg, ok: true };
  }
  if tag == 2 {
    if at + arg > n { return Dec { value: VNull, next: pos, ok: false }; }
    return Dec { value: VText { value: text_from_byte_range(bytes, at, at + arg) }, next: at + arg, ok: true };
  }
  if tag == 4 {
    entries: vector<Entry> = [];
    p = at;
    mok = true;
    for _ in 0..arg {
      kd = read_v(bytes, p, depth + 1);
      if !kd.ok { mok = false; break; }
      vd = read_v(bytes, kd.next, depth + 1);
      if !vd.ok { mok = false; break; }
      entries += [Entry { key: kd.value, value: vd.value }];
      p = vd.next;
    }
    if !mok { return Dec { value: VNull, next: pos, ok: false }; }
    return Dec { value: VMap { entries: entries }, next: p, ok: true };
  }
  return Dec { value: VNull, next: pos, ok: false };
}

fn dec(bytes: vector<u8>) -> Dec { read_v(bytes, 0, 0) }

fn lookup_op(frame: vector<u8>, want: text) -> text {
  d = dec(frame);
  if !d.ok { return "bad"; }
  match d.value {
    VMap { entries } => {
      for e in entries {
        match e.key {
          VText { value } => {
            if value == want {
              match e.value { VText { value: v } => { return "{v}:{len(entries)}"; }, _ => {} }
            }
          },
          _ => {}
        }
      }
    },
    _ => {}
  }
  return "miss";
}

fn main() {
  // Map of 2 entries: ("op" -> "ping"), ("raw" -> bytes [9, 8, 7])
  frame: vector<u8> = [
    4, 2,
    2, 2, 111 as u8, 112 as u8,
    2, 4, 112 as u8, 105 as u8, 110 as u8, 103 as u8,
    2, 3, 114 as u8, 97 as u8, 119 as u8,
    3, 3, 9, 8, 7
  ];
  bad: vector<u8> = [4, 2, 2, 2, 111 as u8, 112 as u8, 2, 9, 65 as u8];
  println("{lookup_op(frame, \"op\")} {lookup_op(frame, \"nope\")} {lookup_op(bad, \"op\")}");
}
"#;
    loft::file_access::write(&src_path, prog).expect("write temp loft source");
    let emit = loft()
        .arg("--ship")
        .arg("--native")
        .arg("--native-emit")
        .arg(&c_path)
        .arg(&src_path)
        .output()
        .expect("emit C");
    let c_text = loft::file_access::read_to_string(&c_path).unwrap_or_else(|e| {
        panic!(
            "no C emitted ({e}; exit {:?}): {}",
            emit.status,
            String::from_utf8_lossy(&emit.stderr)
        )
    });
    let _ = loft::file_access::remove_file(&c_path);
    assert!(
        c_text.contains("cx->dv_frame = v"),
        "lookup_op must be admitted as an R-DecodeView root"
    );
    assert!(
        c_text.contains("/* @FR-R-DecodeView */"),
        "direct slice and text_from_byte_range literals must emit R-DecodeView spans"
    );

    let want = "ping:2 miss bad\n";
    for (label, args, extra_env) in [
        ("interpret", &["--interpret"][..], None),
        ("ship-on", &["--ship"][..], None),
        (
            "ship-off",
            &["--ship"][..],
            Some(("LOFT_NO_DECODE_VIEW", "1")),
        ),
    ] {
        let mut cmd = loft();
        cmd.args(args)
            .arg(&src_path)
            .env("LOFT_NATIVE_LEAK_CHECK", "1");
        if let Some((k, v)) = extra_env {
            cmd.env(k, v);
        }
        let out = cmd.output().expect("run loft");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success() && stdout == want,
            "{label} failed (exit {:?}): got {stdout:?}, want {want:?}\n{stderr}",
            out.status
        );
    }
    let _ = loft::file_access::remove_file(&src_path);
}
