// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-R-NullSelect` — in a straight counted loop a float's or a single's `x ?? d`, `x` the element
//! the turn reads at the counter, is a mask select, so the loop vectorises; it answers what the
//! branch answers, bit for bit.  `tests/scripts/a-number-discharged-in-a-straight-loop-is-a-select.loft`
//! answers its hand-computed lines on the interpreter, `--native` and `--ship` with the rule on and
//! off, and the emitted C selects in exactly the two straight loops (each written twice by
//! `(R-Base)`'s split), never in the loop with an `if` of its own or the iteration's chain.

use loft::file_access as fa;

const PROGRAM: &str = "tests/scripts/a-number-discharged-in-a-straight-loop-is-a-select.loft";

const OUT: &str = "1 [3,14,-0,5]\n2 [1.25,0.5,-3]\n3 [1.25,null,-3]\n4 [3,0,0]\n5 4\n";

fn loft() -> std::process::Command {
    let mut c = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
    c.env("LOFT_TIMEOUT", "300");
    c
}

#[test]
fn a_select_answers_as_the_branch() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut modes = vec!["--interpret"];
    if loft::platform::c_runtime_posix_host() {
        modes.extend(["--native", "--ship"]);
    }
    for mode in modes {
        for off in [false, true] {
            let mut c = loft();
            if off {
                c.env("LOFT_NO_NULL_SELECT", "1");
            }
            let out = c
                .arg(mode)
                .arg(root.join(PROGRAM))
                .output()
                .expect("run loft");
            assert_eq!(
                String::from_utf8_lossy(&out.stdout),
                OUT,
                "{mode} (select off: {off})\n{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}

/// The selects stand in the two straight loops and nowhere else.
#[test]
fn only_a_straight_loop_reading_its_element_selects() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = std::env::temp_dir().join(format!("loft_null_select_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("scratch dir");
    let c = dir.join("p.c");
    let emit = loft()
        .arg("--emit-c")
        .arg(&c)
        .arg(root.join(PROGRAM))
        .output()
        .expect("loft --emit-c");
    assert!(
        emit.status.success(),
        "{}",
        String::from_utf8_lossy(&emit.stderr)
    );
    let text = fa::read_to_string(&c).expect("read the C");
    let _ = fa::remove_dir_all(&dir);
    for (function, selects) in [
        ("scale_single", 2),
        ("copy_float", 2),
        ("kept_if", 0),
        ("kept_chain", 0),
    ] {
        let head = format!(" n_{function}__fr(loft_cx *cx");
        let start = text
            .lines()
            .position(|l| l.contains(&head) && l.ends_with('{'))
            .unwrap_or_else(|| panic!("{function}'s body"));
        let count = text
            .lines()
            .skip(start)
            .take_while(|l| *l != "}")
            .filter(|l| l.contains("loft_nn_or_f"))
            .count();
        assert_eq!(count, selects, "{function}'s selects");
    }
}
