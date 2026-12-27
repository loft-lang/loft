// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! `@FR-C-Publish`, `@FR-C-Adopt` — logging from several threads (LOGGER.md § Rate Limiting):
//! each thread counts what a site logged in a table of its own, handed to its starter at the
//! join, and writes each record in one write through a handle of its own.  Every program runs on
//! both backends.

use loft::file_access as fa;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const BACKENDS: [&str; 2] = ["--interpret", "--native"];

fn dir_for(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("loft_logthr_{name}_{}", std::process::id()));
    let _ = fa::remove_dir_all(&dir);
    fa::create_dir_all(&dir).expect("mkdir");
    dir
}

/// Run `source` with `conf`; its stdout.  It exits 0.
fn run(dir: &Path, backend: &str, source: &str, conf: &str) -> String {
    fa::write(dir.join("p.loft"), source).expect("write program");
    fa::write(dir.join("log.conf"), conf).expect("write conf");
    let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .args([backend, "--no-warnings"])
        .arg(dir.join("p.loft"))
        .env("LOFT_TIMEOUT", "180")
        .current_dir(dir)
        .output()
        .expect("spawn loft");
    assert!(
        out.status.success(),
        "[{backend}] {:?}\n{}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Every line of the logs of `dir` whose name starts with `stem`, archives among them.
fn lines(dir: &Path, stem: &str) -> Vec<String> {
    let mut all = Vec::new();
    for entry in fa::read_dir(dir).expect("list") {
        let path = entry.os_spelling();
        let name = entry.file_name().unwrap_or_default().to_string();
        if name.starts_with(stem) && name.ends_with(".txt") {
            let text = fa::read_to_string(&path).expect("read log");
            assert!(text.is_empty() || text.ends_with('\n'), "{name} ends whole");
            all.extend(text.lines().map(str::to_string));
        }
    }
    all
}

/// The words of a message `<word> <number>`, counted.
fn words(lines: &[String]) -> BTreeMap<String, usize> {
    let mut n = BTreeMap::new();
    for l in lines {
        let message = l.split("  ").nth(2).unwrap_or(l);
        let word = message.split(' ').next().unwrap_or_default();
        *n.entry(word.to_string()).or_insert(0) += 1;
    }
    n
}

/// Four threads at one site write five records each, a second site beside it its own five each,
/// and after the join the site is over its limit: neither the next `par` nor the main thread
/// writes there.  A site that logged nothing before is not held back by them.
#[test]
fn a_site_is_limited_per_thread_and_the_counts_join() {
    let source = "fn noisy(n: integer) -> integer {
  log_warn(\"noisy {n}\");
  log_warn(\"beside {n}\");
  n
}
fn say(n: integer) { log_warn(\"both {n}\"); }
fn from_worker(n: integer) -> integer { say(n); n }
fn main() {
  v = [for i in 0..800 { i }];
  t = 0;
  for _k in 0..3 { for x in v par(r = noisy(x), 4) { t += r; } }
  for x in v par(r = from_worker(x), 4) { t += r; }
  say(1);
  log_warn(\"quiet\");
  println(\"{t}\");
}
";
    for backend in BACKENDS {
        let dir = dir_for("limit");
        let conf = "[log]\nfile = log.txt\nlevel = info\n";
        assert_eq!(run(&dir, backend, source, conf).trim(), "1278400");
        let n = words(&lines(&dir, "log"));
        let want = [("beside", 20), ("both", 20), ("noisy", 20), ("quiet", 1)];
        let want = want.map(|(w, c)| (w.to_string(), c)).into();
        assert_eq!(n, want, "[{backend}]");
        let _ = fa::remove_dir_all(&dir);
    }
}

/// A worker starts with its starter's counts: a site the main thread has used up stays silent.
#[test]
fn a_worker_starts_with_the_counts_of_its_starter() {
    let source = "fn say(n: integer) -> integer { log_warn(\"used {n}\"); n }
fn main() {
  t = 0;
  for i in 0..3 { t += say(i); }
  v = [for i in 0..100 { i }];
  for x in v par(r = say(x), 2) { t += r; }
  println(\"{t}\");
}
";
    for backend in BACKENDS {
        let dir = dir_for("start");
        run(
            &dir,
            backend,
            source,
            "[log]\nfile = log.txt\nlevel = info\n",
        );
        // Three from the main thread, then two more from each of two workers.
        assert_eq!(words(&lines(&dir, "log"))["used"], 7, "[{backend}]");
        let _ = fa::remove_dir_all(&dir);
    }
}

/// Without a limit, 24 threads write records longer than a page while the log rotates under them:
/// each record arrives once, whole, in one of the files.
#[test]
fn records_of_many_threads_arrive_whole_and_once() {
    let source = "fn say(n: integer) -> integer {
  pad = \"\";
  for _i in 0..500 { pad += \"0123456789\"; }
  log_warn(\"rec {n} {pad} end{n}\");
  n
}
fn main() {
  v = [for i in 0..2400 { i }];
  t = 0;
  for x in v par(r = say(x), 24) { t += r; }
  println(\"{t}\");
}
";
    let pad = "0123456789".repeat(500);
    for backend in BACKENDS {
        let dir = dir_for("whole");
        let conf = "[log]\nfile = log.txt\nlevel = info\n[rotation]\nmax_size_mb = 1\n\
                    max_files = 200\n[rate_limit]\nper_site = 0\n";
        run(&dir, backend, source, conf);
        assert!(fa::is_file(dir.join("log.1.txt")), "[{backend}] it rotated");
        let mut seen = vec![0; 2400];
        for l in lines(&dir, "log") {
            let message = l.split("  ").nth(2).unwrap_or_default();
            let n: usize = message
                .split(' ')
                .nth(1)
                .and_then(|n| n.parse().ok())
                .unwrap_or_else(|| panic!("[{backend}] a torn record: {l:.120}"));
            assert_eq!(message, format!("rec {n} {pad} end{n}"), "[{backend}]");
            seen[n] += 1;
        }
        let wrong: Vec<usize> = (0..2400).filter(|&n| seen[n] != 1).collect();
        assert!(wrong.is_empty(), "[{backend}] lost or double: {wrong:?}");
        let _ = fa::remove_dir_all(&dir);
    }
}

/// The config changes while the program runs and is read again by the threads of a `par`: every
/// record is in the old log or in the new one, and the new one has the last.
#[test]
fn a_changed_config_is_read_during_a_par() {
    let source = "fn say(n: integer) -> integer { log_warn(\"rec {n}\"); n }
fn main() {
  log_warn(\"before\");
  f = file(\"log.conf\");
  f.write(\"[log]\\nfile = new.txt\\nlevel = info\\n[rate_limit]\\nper_site = 0\\n\");
  start = ticks();
  for _w in 0..2000000000 { if ticks() - start > 5200000 { break; } }
  v = [for i in 0..4000 { i }];
  t = 0;
  for x in v par(r = say(x), 8) { t += r; }
  log_warn(\"after\");
  println(\"{t}\");
}
";
    for backend in BACKENDS {
        let dir = dir_for("reload");
        run(
            &dir,
            backend,
            source,
            "[log]\nfile = old.txt\nlevel = info\n[rate_limit]\nper_site = 0\n",
        );
        let (old, new) = (lines(&dir, "old"), lines(&dir, "new"));
        assert!(old[0].ends_with("before"), "[{backend}]");
        assert!(new.last().unwrap().ends_with("after"), "[{backend}]");
        let mut recs: Vec<&str> = old
            .iter()
            .chain(&new)
            .filter_map(|l| l.split("rec ").nth(1))
            .collect();
        recs.sort_unstable();
        recs.dedup();
        assert_eq!(recs.len(), 4000, "[{backend}]");
        assert_eq!(old.len() + new.len(), 4002, "[{backend}]");
        let _ = fa::remove_dir_all(&dir);
    }
}

/// `program` as C, built with `flags` and run in `dir`; its exit status and the log's lines.
fn built(dir: &Path, flags: &[&str]) -> Vec<String> {
    let unit = dir.join("p.c");
    let emit = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .args(["--no-warnings", "--emit-c"])
        .arg(&unit)
        .arg(dir.join("p.loft"))
        .output()
        .expect("emit C");
    assert!(
        emit.status.success(),
        "{}",
        String::from_utf8_lossy(&emit.stderr)
    );
    let bin = dir.join("p");
    let cc = loft::platform::process::harness_command("cc")
        .args(["-O1", "-w"])
        .args(flags)
        .arg("-o")
        .arg(&bin)
        .arg(&unit)
        .args(["-lm", "-lpthread"])
        .output()
        .expect("run cc");
    assert!(
        cc.status.success(),
        "{flags:?}: {}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let out = loft::platform::process::harness_command(&bin)
        .current_dir(dir)
        .env("LOFT_LOG_CONF", dir.join("log.conf"))
        .output()
        .expect("run");
    assert!(
        out.status.success(),
        "{flags:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    lines(dir, "log")
}

/// What the limit holds back is counted, in a worker too: with a window of a tenth of a second,
/// the next record of the site after it says how many lines are missing.  Built with threads,
/// and without them, where the rows run in turn on one context.
#[test]
fn every_line_held_back_is_counted_in_the_notice() {
    let cc = loft::platform::process::harness_command("cc")
        .arg("--version")
        .output();
    if !cc.is_ok_and(|o| o.status.success()) {
        println!("every_line_held_back_is_counted_in_the_notice: skipped (no cc)");
        return;
    }
    let source = "fn say(n: integer) -> integer { log_warn(\"rec {n}\"); n }
fn main() {
  v = [for i in 0..1000 { i }];
  t = 0;
  for x in v par(r = say(x), 4) { t += r; }
  start = ticks();
  for _w in 0..2000000000 { if ticks() - start > 1200000 { break; } }
  t += say(1);
  println(\"{t}\");
}
";
    for (flags, written) in [
        (&["-DLOFT_LOG_WINDOW_US=1000000"][..], 20),
        (
            &["-DLOFT_LOG_WINDOW_US=1000000", "-DLOFT_NO_THREADS=1"][..],
            5,
        ),
    ] {
        let dir = dir_for("notice");
        fa::write(dir.join("p.loft"), source).expect("write program");
        fa::write(
            dir.join("log.conf"),
            "[log]\nfile = log.txt\nlevel = info\n",
        )
        .expect("conf");
        let got = built(&dir, flags);
        assert_eq!(got.len(), written + 2, "{flags:?}: {got:?}");
        let notice = format!(
            "[suppressed {} identical messages in the last 60s]",
            1000 - written
        );
        assert!(got[written].ends_with(&notice), "{flags:?}: {got:?}");
        assert!(got[written + 1].ends_with("rec 1"), "{flags:?}: {got:?}");
        let _ = fa::remove_dir_all(&dir);
    }
}

/// A message below the level is not even formatted, and still a config that lowers the level is
/// seen by the call: the question whether to format it looks at the file too.
#[test]
fn a_lowered_level_is_seen_by_calls_below_the_old_one() {
    let source = "fn main() {
  log_info(\"hidden\");
  f = file(\"log.conf\");
  f.write(\"[log]\\nfile = log.txt\\nlevel = info\\n\");
  start = ticks();
  for _w in 0..2000000000 { if ticks() - start > 5200000 { break; } }
  log_info(\"shown {start > 0}\");
}
";
    for backend in BACKENDS {
        let dir = dir_for("lower");
        run(
            &dir,
            backend,
            source,
            "[log]\nfile = log.txt\nlevel = warn\n",
        );
        let got = lines(&dir, "log");
        assert_eq!(got.len(), 1, "[{backend}] {got:?}");
        assert!(got[0].ends_with("shown true"), "[{backend}] {got:?}");
        let _ = fa::remove_dir_all(&dir);
    }
}

/// A library compiled to C and called by the interpreter logs through the program's logger: its
/// site is counted with the program's, in a `par` worker and after it.
#[test]
fn a_compiled_library_logs_through_the_program() {
    let dir = dir_for("library");
    let lib = dir.join("lib").join("noisy");
    fa::create_dir_all(lib.join("src")).expect("mkdir");
    fa::write(
        lib.join("loft.toml"),
        "[package]\nname = \"noisy\"\nversion = \"0.1.0\"\nloft = \">=2026.1.0\"\n",
    )
    .expect("manifest");
    fa::write(
        lib.join("src").join("noisy.loft"),
        "pub fn say(n: integer) -> integer {
  log_warn(\"lib {n}\");
  log_info(\"below {n}\");
  s = 0;
  for i in 0..100 { s += i * n; }
  s
}
",
    )
    .expect("library");
    let loft = |args: &[&str]| {
        loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
            .args(args)
            .env("LOFT_TIMEOUT", "60")
            .current_dir(&dir)
            .output()
            .expect("spawn loft")
    };
    fa::write(
        dir.join("p.loft"),
        "use noisy;
fn w(n: integer) -> integer { noisy::say(n) }
fn main() {
  v = [for i in 0..100 { i }];
  t = 0;
  for _k in 0..20 { for x in v par(r = w(x), 4) { t += r; } }
  t += noisy::say(1);
  println(\"{t}\");
}
",
    )
    .expect("program");
    fa::write(
        dir.join("log.conf"),
        "[log]\nfile = log.txt\nlevel = warn\n",
    )
    .expect("conf");
    // The interpreted library first, then compiled: the same records.
    for compiled in [false, true] {
        if compiled {
            let built = loft(&["build-native", lib.to_str().unwrap()]);
            assert!(
                built.status.success(),
                "{}",
                String::from_utf8_lossy(&built.stderr)
            );
            assert!(
                fa::is_dir(lib.join("native-auto")),
                "the library was compiled"
            );
        }
        let _ = fa::remove_file(dir.join("log.txt"));
        let out = loft(&["--interpret", "--no-warnings", "--lib", "lib", "p.loft"]);
        assert!(
            out.status.success(),
            "compiled {compiled}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "490054950");
        let want = [("lib".to_string(), 20)].into();
        assert_eq!(words(&lines(&dir, "log")), want, "compiled {compiled}");
    }
    let _ = fa::remove_dir_all(&dir);
}
