// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! The refusal reasons of `@FR-R-RecPtr`'s held-element clause and `@FR-R-DecodeView`'s root
//! test, read off `LOFT_DECLINE_CENSUS_FN` (doc/claude/REWRITE_REASONS.md).  Each gate used to
//! answer `None` without a word, so a routine the rule missed was invisible to the decline
//! census; these pin that a program holding the refused shape names the test that refused it,
//! under the function it stands in.  The programs also run, so the reason is read off code
//! that compiles and answers what it says.
use std::path::PathBuf;

fn loft() -> std::process::Command {
    let mut cmd =
        loft::platform::process::harness_command(PathBuf::from(env!("CARGO_BIN_EXE_loft")));
    cmd.env("LOFT_TIMEOUT", "300")
        .env("LOFT_NO_CACHE", "1")
        .env_remove("LOFT_NO_RECPTR_HELD")
        .env_remove("LOFT_NO_RECORD_PTR")
        .env_remove("LOFT_NO_DECODE_VIEW");
    cmd
}

/// The `function<TAB>rule<TAB>reason` lines the whole-program C emission of `src` refuses.
fn refusals(name: &str, src: &str) -> String {
    let dir = std::env::temp_dir().join(format!("loft_decline_reasons_{}", std::process::id()));
    loft::file_access::create_dir_all(&dir).expect("temp dir");
    let prog = dir.join(format!("{name}.loft"));
    loft::file_access::write(&prog, src).expect("write program");
    let run = loft()
        .arg("--interpret")
        .arg(&prog)
        .output()
        .expect("spawn loft");
    assert!(
        run.status.success(),
        "{name}: the program fails\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let table = dir.join(format!("{name}.tsv"));
    let _ = loft::file_access::remove_file(&table);
    let out = loft()
        .env("LOFT_DECLINE_CENSUS_FN", &table)
        .arg("--emit-c")
        .arg(dir.join(format!("{name}.c")))
        .arg(&prog)
        .output()
        .expect("spawn loft");
    assert!(
        out.status.success(),
        "{name}: the emission fails\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    loft::file_access::read_to_string(&table)
        .unwrap_or_default()
        .lines()
        .map(|l| l.rsplit_once('\t').map_or(l, |(head, _count)| head))
        .collect::<Vec<_>>()
        .join("\n")
}

const HELD: &str = r#"
struct P { a: integer, b: integer, c: integer }
fn mk(n: integer) -> vector<P> {
  v: vector<P> = [];
  for i in 0..n { v += [P { a: i, b: 2 * i, c: 3 * i }]; }
  v
}
fn computed(v: const vector<P>) -> integer {
  t = 0;
  for i in 0..len(v) / 2 { p = v[i * 2]; t += p.a + p.b + p.c; }
  t
}
fn plain(v: const vector<P>) -> integer {
  t = 0;
  for i in 0..len(v) { p = v[i]; t += p.a + p.b + p.c; }
  t
}
fn main() {
  v = mk(10);
  assert_eq(computed(v), 120, "every second element");
  assert_eq(plain(v), 270, "every element");
}
"#;

#[test]
fn decline_census_a_held_element_bind_at_a_computed_index_names_its_test() {
    let got = refusals("held", HELD);
    assert!(
        got.contains("n_computed\tR-RecPtr/held\tthe index is neither a variable nor a counter"),
        "{got}"
    );
    assert!(
        !got.lines().any(|l| l.starts_with("n_plain\tR-RecPtr/held")),
        "a bind at the loop's own index is admitted, not refused:\n{got}"
    );
}

const DECODE: &str = r#"
enum Val {
  VNull,
  VInt { value: integer },
  VText { value: text },
}

struct Dec {
  value: Val,
  next: integer,
  ok: boolean,
}

fn read_v(bytes: vector<u8>, pos: integer) -> Dec {
  n = len(bytes);
  if pos + 1 >= n { return Dec { value: VNull, next: pos, ok: false }; }
  tag = bytes[pos] ?? 0;
  arg = bytes[pos + 1] ?? 0;
  at = pos + 2;
  if tag == 1 { return Dec { value: VInt { value: arg - 100 }, next: at, ok: true }; }
  if tag == 2 {
    if at + arg > n { return Dec { value: VNull, next: pos, ok: false }; }
    tb: vector<u8> = [];
    for k in 0..arg { tb += [bytes[at + k] ?? 0]; }
    return Dec { value: VText { value: text_from_bytes(tb) }, next: at + arg, ok: true };
  }
  Dec { value: VNull, next: pos, ok: false }
}

fn text_len(bytes: vector<u8>) -> integer {
  d = read_v(bytes, 0);
  match d.value {
    VText { value } => len(value),
    _ => -1,
  }
}

fn local_frame(k: integer) -> integer {
  bytes: vector<u8> = [2, 3, 97, 98, 99];
  d = read_v(bytes, 0);
  d.next + k
}

fn into_list(bytes: vector<u8>, out: &vector<integer>) {
  d = read_v(bytes, 0);
  out += [d.next];
}

fn main() {
  assert_eq(text_len([2, 3, 97, 98, 99]), 3, "a parameter frame");
  assert_eq(local_frame(0), 5, "a local frame");
  l: vector<integer> = [];
  into_list([1, 107], l);
  assert_eq(l[0] ?? -1, 2, "a frame beside a collection");
}
"#;

#[test]
fn decline_census_a_decoder_fed_bytes_no_root_frame_names_its_test() {
    let got = refusals("decode", DECODE);
    assert!(
        got.contains("n_into_list\tR-DecodeView\tanother parameter may alias the frame"),
        "{got}"
    );
    assert!(
        got.contains("n_local_frame\tR-DecodeView\tthe byte string is a buffer the call hands in"),
        "{got}"
    );
    assert!(
        !got.lines()
            .any(|l| l.starts_with("n_text_len\tR-DecodeView")),
        "the parameter frame is a root, not a refusal:\n{got}"
    );
    assert!(
        !got.lines().any(|l| l.starts_with("n_main\tR-DecodeView")),
        "a function that hands no bytes to a decoder is no refusal:\n{got}"
    );
}
