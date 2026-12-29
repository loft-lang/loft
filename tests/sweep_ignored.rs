// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! The disk janitor removes from a working tree only what its rules allow.
//!
//! `scripts/sweep_ignored.sh` deletes files, unattended, in every checkout on a development
//! box: what git ignores, once nothing wrote it for days.  What it must never take is
//! exactly what looks like it — an untracked file git does not ignore (new work), a tracked
//! file inside an ignored directory, a path the keep-list names, a worktree with uncommitted
//! work or with commits no ref holds, a worktree a live process has locked.
//!
//! The script carries one cell per rule (`--self-test`: a scratch repository it builds,
//! sweeps and inspects); this runs them, so a change to the sweep is checked by the gate and
//! not by the first checkout it runs in.

/// Every rule of the sweep holds on a scratch repository: what must go is gone, what must
/// stay is there, a dry run removes nothing, and a checkout with no keep-list is not swept.
#[test]
fn the_ignored_sweep_removes_only_what_its_rules_allow() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    // The interpreter is named (`platform::bash_program`): a bare `bash` on Windows is the
    // WSL launcher, which runs nothing.
    let out = loft::platform::process::harness_command(loft::platform::bash_program())
        .arg(root.join("scripts/sweep_ignored.sh"))
        .arg("--self-test")
        .current_dir(root)
        .output()
        .expect("run scripts/sweep_ignored.sh --self-test");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("self-test ok"),
        "scripts/sweep_ignored.sh --self-test failed:\n{stdout}{stderr}"
    );
}

/// Cargo 1.100+ unit GC (`scripts/sweep_target.py`): superseded test hashes, aged dep hashes,
/// idle-checkout test binaries, and `~/.loft` aged `native-auto` entries go, while hardlinked
/// top-level binaries, `.rmeta`-only clippy units alongside linked units, recent deps, and
/// locked `.cargo-lock` trees stay.
#[test]
fn the_target_sweep_removes_superseded_and_idle_units_safely() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let out = loft::platform::process::harness_command("python3")
        .arg(root.join("scripts/sweep_target.py"))
        .arg("--self-test")
        .current_dir(root)
        .output()
        .expect("run scripts/sweep_target.py --self-test");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("self-test ok"),
        "scripts/sweep_target.py --self-test failed:\n{stdout}{stderr}"
    );
}

/// Under pressure the janitor names the build output of a workspace checkout and of a worktree in a
/// session's scratch, and nothing else: `--dry-run` over a made-up home, with the limits as settings.
#[test]
fn the_janitor_clears_every_sessions_build_output_under_pressure() {
    use loft::file_access as fa;
    // Where the system does not say what runs, every place counts as one a build works in, and
    // only what a day has passed over goes.
    if !fa::is_dir("/proc/self") {
        return;
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let home = std::env::temp_dir().join(format!("janitor_home_{}", std::process::id()));
    let _ = fa::remove_dir_all(&home);
    let hash = "0123456789abcdef";
    let checkouts = [
        "ws/loft",
        "scratch/7/scratchpad/wt",
        "scratch/8/scratchpad/deep/wt",
    ];
    for co in checkouts {
        let co = home.join(co);
        let unit = co.join("target/debug/build/loft").join(hash);
        for (file, text) in [
            (co.join("Cargo.toml"), "[package]\nname = \"loft\"\n"),
            (co.join(".git/HEAD"), "ref: refs/heads/main\n"),
            (co.join("own.loft"), "fn main() {}\n"),
            (co.join("target/debug/.cargo-lock"), ""),
            (co.join("target/debug/loft"), "the finished loft"),
            (unit.join("fingerprint/bin-loft"), "x"),
            (unit.join("fingerprint/invoked.timestamp"), "x"),
            (unit.join("out/loft"), "x"),
        ] {
            fa::create_dir_all(file.parent().unwrap()).unwrap();
            fa::write(&file, text).unwrap();
        }
    }
    let run = |pressure: &str| {
        let out = loft::platform::process::harness_command(loft::platform::bash_program())
            .args([
                "-c",
                "find \"$HOME\" -exec touch -t \"$1\" {} + && exec bash \"$2\" --dry-run",
                "bash",
            ])
            // Two hours old: young for every ordinary rule, old enough under pressure.
            .arg(bash_stamp())
            .arg(root.join("scripts/disk_janitor.sh"))
            .env("HOME", &home)
            .env("TMPDIR", home.join("tmp"))
            .env("LOFT_JANITOR_WORKSPACE", home.join("ws"))
            .env(
                "LOFT_JANITOR_SCRATCH_ROOTS",
                home.join("scratch/*/scratchpad"),
            )
            .env("LOFT_JANITOR_LOW_GB", "0")
            .env("LOFT_JANITOR_PRESSURE_GB", pressure)
            .env("LOFT_JANITOR_GOAL_GB", "999999999")
            .output()
            .expect("run scripts/disk_janitor.sh");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let mut named: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| l.starts_with("would remove"))
            .filter_map(|l| l.split_once(" MB  ").map(|(_, p)| p.to_string()))
            .collect();
        named.sort();
        named
    };
    let home_shown = std::path::PathBuf::from(fa::canonical(&home).unwrap().portable());
    let mut want: Vec<String> = checkouts
        .iter()
        .map(|co| {
            let unit = home_shown.join(co).join("target/debug/build/loft");
            unit.join(hash).to_string_lossy().into_owned()
        })
        .collect();
    want.sort();
    assert_eq!(run("999999999"), want);
    assert_eq!(run("0"), Vec::<String>::new(), "swept without pressure");
    fa::remove_dir_all(&home).unwrap();
}

/// Two hours ago, as `touch -t` reads it.
fn bash_stamp() -> String {
    let out = loft::platform::process::harness_command(loft::platform::bash_program())
        .args([
            "-c",
            "date -d '2 hours ago' +%Y%m%d%H%M 2>/dev/null || date -v-2H +%Y%m%d%H%M",
        ])
        .output()
        .expect("run date");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}
