// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! `@FR-R-Base`'s split clause — a counted loop over ANOTHER held vector at its counter runs the
//! stretch where every such vector is long enough untested, then the rest as before.
//! `tests/scripts/a-loop-over-a-shorter-vector-splits-its-range.loft` answers its hand-computed
//! lines on the interpreter, `--native`, `--ship` and the C verify build (`-DLOFT_VERIFY` proves
//! each index the first stretch takes untested), with the clause on and off; and the emitted C
//! splits exactly the five loops the clause admits (one bound per other vector: seven), not the
//! loop that grows its vector.

use loft::file_access as fa;

const PROGRAM: &str = "tests/scripts/a-loop-over-a-shorter-vector-splits-its-range.loft";

const OUT: &str = "1 [2,4,6,8,10]\n2 [2,4,6,0,0]\n3 [2,4,6]\n4 [2,4,0,0,0] c=2\n5 [0,0,0] c=3\n\
                   6 [11,22,3,4]\n7 [0,10] [0,10,-1,-1]\n8 [1,0,1]\n9 [2,0,0,0,0] hits=1\n";

fn loft() -> std::process::Command {
    let mut c = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"));
    c.env("LOFT_TIMEOUT", "300");
    c
}

#[test]
fn every_stretch_answers_as_the_whole_loop() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut modes = vec!["--interpret"];
    if loft::platform::c_runtime_posix_host() {
        modes.extend(["--native", "--ship"]);
    }
    for mode in modes {
        for off in [false, true] {
            let mut c = loft();
            if off {
                c.env("LOFT_NO_COUNTER_SPLIT", "1");
            }
            let out = c
                .arg(mode)
                .arg(root.join(PROGRAM))
                .output()
                .expect("run loft");
            assert_eq!(
                String::from_utf8_lossy(&out.stdout),
                OUT,
                "{mode} (split off: {off})\n{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}

#[test]
fn the_verify_build_proves_the_untested_stretch() {
    if !loft::platform::c_runtime_posix_host() {
        return;
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = std::env::temp_dir().join(format!("loft_counter_split_{}", std::process::id()));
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
    let bounds = text
        .lines()
        .filter(|l| l.trim_start().starts_with("if ((loft_int) h") && l.contains(".len < "))
        .count();
    assert_eq!(bounds, 7, "the split loops' bounds");
    let exe = dir.join("p");
    let cc = loft::platform::process::harness_command("cc")
        .args(["-std=c11", "-O1", "-w", "-DLOFT_VERIFY"])
        .arg(&c)
        .arg("-o")
        .arg(&exe)
        .arg("-lm")
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let out = loft::platform::process::harness_command(&exe)
        .output()
        .expect("run");
    let _ = fa::remove_dir_all(&dir);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        OUT,
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
