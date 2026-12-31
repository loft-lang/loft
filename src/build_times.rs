// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I68 — Native C99 generator: what one per-file or split build cost, by phase

//! `LOFT_BUILD_TIMES=1`: what one native build cost, printed when it ends (@PLN249).
//!
//! A per-file build (`LOFT_PER_FILE`) or a split one (`LOFT_C_UNITS`) runs its work in phases,
//! each a set of processes started side by side, `LOFT_C_UNITS_JOBS` at a time: the library
//! front ends of the files that changed (level by level, a level's files at once), the
//! program's own parts in this process (the parse, the facts its headers carry, the scope
//! pass, the lints, the headers, the bytecode, the writing of the C), the C compile of each
//! unit not in the cache, and the link.  A part of this process begins where the phase before
//! it ended, so the lines together are the total.  Per phase the report gives how many processes ran and
//! how wide, the phase's wall clock, the sum of its processes' wall clocks (their ratio is
//! what running them side by side gained), their processor time and the largest peak resident
//! size, and names the slowest process.  A last line gives the whole build's wall clock and
//! this process's own processor time and peak.
//!
//! Each process's figures are the ones its reap reported (`platform::process::Ran`), the same
//! that `times.tsv` keeps per file (`unit_times`): measuring costs no sampling.  Without the
//! switch nothing is collected and nothing is printed.

use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Instant;

/// One process a phase ran: what it built, and what its reap reported.
pub(crate) struct Proc {
    pub what: String,
    pub wall_ms: u64,
    pub cpu_ms: Option<u64>,
    pub peak_kib: Option<u64>,
}

struct Phase {
    name: &'static str,
    width: usize,
    wall_ms: u64,
    procs: Vec<Proc>,
    /// Work the phase found done already: a unit's object in the cache, a library's header.
    reused: usize,
    /// A note the phase line ends with.
    note: String,
}

struct Report {
    start: Instant,
    /// Where the last phase ended, which is where the next part of this process begins.
    mark: Instant,
    phases: Vec<Phase>,
}

static REPORT: Mutex<Option<Report>> = Mutex::new(None);

/// Is the report asked for?  `LOFT_BUILD_TIMES` set and not `0`.
pub(crate) fn asked() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    *ASKED
        .get_or_init(|| std::env::var("LOFT_BUILD_TIMES").is_ok_and(|v| !v.is_empty() && v != "0"))
}

/// The build starts: the clock the report's total runs from.  A second call (a split build
/// after the per-file build's preparation) keeps the first start.
pub(crate) fn start() {
    if !asked() {
        return;
    }
    let mut r = REPORT.lock().unwrap_or_else(PoisonError::into_inner);
    if r.is_none() {
        let now = Instant::now();
        *r = Some(Report {
            start: now,
            mark: now,
            phases: Vec::new(),
        });
    }
}

/// A phase ended at `end` after starting at `begin`: its processes, how many it ran at once,
/// and the work it found done.  A phase met twice (the levels of the library front ends) adds
/// to the first.
pub(crate) fn phase(
    name: &'static str,
    width: usize,
    begin: Instant,
    procs: Vec<Proc>,
    reused: usize,
    note: &str,
) {
    if !asked() {
        return;
    }
    start();
    // What follows is work on no file until a pass names one: left standing, the file of the last
    // function the lints read was given the writing of all the headers (`timeout::file_samples`).
    loft::timeout::checkpoint_phase("between-passes");
    let end = Instant::now();
    let wall_ms = ms(end.duration_since(begin));
    let mut guard = REPORT.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(r) = guard.as_mut() else { return };
    r.mark = end;
    if let Some(p) = r.phases.iter_mut().find(|p| p.name == name) {
        p.wall_ms += wall_ms;
        p.width = p.width.max(width);
        p.procs.extend(procs);
        p.reused += reused;
        return;
    }
    r.phases.push(Phase {
        name,
        width,
        wall_ms,
        procs,
        reused,
        note: note.to_string(),
    });
}

/// The library front ends of a per-file build ended: `reused` files kept their headers, and
/// on a `first` build none ran, since one front end reads every file.
pub(crate) fn reused_libraries(reused: usize, first: bool) {
    let note = if first {
        "none: a first build reads every file in the program's front end"
    } else {
        ""
    };
    phase(
        "library front ends",
        0,
        Instant::now(),
        Vec::new(),
        reused,
        note,
    );
}

/// The C compiles of a split build ended: one process per unit compiled, `reused` units
/// linked from the cache.  `jobs` gives each unit's file and what its compile cost.
pub(crate) fn compiles<'a>(
    begin: Instant,
    width: usize,
    jobs: impl Iterator<Item = (&'a str, Option<(u64, Option<u64>, Option<u64>)>)>,
    reused: usize,
) {
    if !asked() {
        return;
    }
    let procs = jobs
        .map(|(file, cost)| {
            let (wall_ms, peak_kib, cpu_ms) = cost.unwrap_or((0, None, None));
            Proc {
                what: file.rsplit(['/', '\\']).next().unwrap_or(file).to_string(),
                wall_ms,
                cpu_ms,
                peak_kib,
            }
        })
        .collect();
    phase("C compiles", width, begin, procs, reused, "");
}

/// The link of a split build ended: its one process, then the report, which ends with it.
pub(crate) fn link(begin: Instant, ran: Option<&loft::platform::process::Ran>) {
    if !asked() {
        return;
    }
    if let Some(ran) = ran {
        let proc = Proc {
            what: "link".into(),
            wall_ms: ms(begin.elapsed()),
            cpu_ms: ran.cpu_ms,
            peak_kib: ran.peak_kib,
        };
        phase("link", 1, begin, vec![proc], 0, "");
    }
    print();
}

/// The time since the last phase ended, as a phase of this process: the program's parse, scope
/// pass and so on, each marked where it ends.
pub(crate) fn since_mark(name: &'static str, note: &str) {
    if !asked() {
        return;
    }
    start();
    let begin = REPORT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map(|r| r.mark);
    if let Some(begin) = begin {
        phase(name, 1, begin, Vec::new(), 0, note);
    }
}

fn ms(d: std::time::Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

fn secs(ms: u64) -> String {
    format!("{}.{:02} s", ms / 1000, ms % 1000 / 10)
}

fn mib(kib: u64) -> String {
    format!("{} MiB", kib.div_ceil(1024))
}

/// This process's own processor time and peak resident size, where the system says.
fn own_usage() -> (Option<u64>, Option<u64>) {
    let u = loft::platform::process::own_usage();
    (u.cpu_ms, u.peak_kib)
}

/// The report's lines, from what was collected.
fn render(r: &Report, total_ms: u64, own: (Option<u64>, Option<u64>)) -> String {
    let mut out = format!(
        "build times ({} processes at a time, LOFT_C_UNITS_JOBS):\n",
        crate::c_driver::units_jobs()
    );
    for p in &r.phases {
        let mut line = format!("  {:<20} wall {:>9}", p.name, secs(p.wall_ms));
        if !p.procs.is_empty() {
            let sum: u64 = p.procs.iter().map(|q| q.wall_ms).sum();
            // In tenths: what running side by side gained, the sum over the phase's wall.
            let gain = sum * 10 / p.wall_ms.max(1);
            line.push_str(&format!(
                "  {} process{} at most {} at once, their sum {} ({}.{}x)",
                p.procs.len(),
                if p.procs.len() == 1 { "" } else { "es" },
                p.width.min(p.procs.len()),
                secs(sum),
                gain / 10,
                gain % 10
            ));
            let cpu: Vec<u64> = p.procs.iter().filter_map(|q| q.cpu_ms).collect();
            if !cpu.is_empty() {
                line.push_str(&format!(", cpu {}", secs(cpu.iter().sum())));
            }
            if let Some((peak, who)) = p
                .procs
                .iter()
                .filter_map(|q| q.peak_kib.map(|k| (k, &q.what)))
                .max_by_key(|(k, _)| *k)
            {
                line.push_str(&format!(", peak {} ({who})", mib(peak)));
            }
            if let Some(slow) = p.procs.iter().max_by_key(|q| q.wall_ms) {
                line.push_str(&format!(", slowest {} {}", slow.what, secs(slow.wall_ms)));
            }
        }
        if p.reused > 0 {
            line.push_str(&format!(", {} reused", p.reused));
        }
        if !p.note.is_empty() {
            line.push_str(&format!(", {}", p.note));
        }
        out.push_str(&line);
        out.push('\n');
    }
    out.push_str(&format!("  {:<20} wall {:>9}", "total", secs(total_ms)));
    if let Some(cpu) = own.0 {
        out.push_str(&format!("  this process: cpu {}", secs(cpu)));
    }
    if let Some(kib) = own.1 {
        out.push_str(&format!(", peak {}", mib(kib)));
    }
    out.push('\n');
    out
}

/// The build ended: print the report to stderr, once.
pub(crate) fn print() {
    if !asked() {
        return;
    }
    let taken = REPORT.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some(r) = taken {
        let total = ms(r.start.elapsed());
        eprint!("{}", render(&r, total, own_usage()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phase_line_gives_the_gain_of_running_side_by_side() {
        let now = Instant::now();
        let r = Report {
            start: now,
            mark: now,
            phases: vec![
                Phase {
                    name: "C compiles",
                    width: 4,
                    wall_ms: 1000,
                    procs: vec![
                        Proc {
                            what: "a.loft".into(),
                            wall_ms: 900,
                            cpu_ms: Some(850),
                            peak_kib: Some(2048),
                        },
                        Proc {
                            what: "b.loft".into(),
                            wall_ms: 1000,
                            cpu_ms: Some(950),
                            peak_kib: Some(4096),
                        },
                    ],
                    reused: 3,
                    note: String::new(),
                },
                Phase {
                    name: "scope pass",
                    width: 1,
                    wall_ms: 500,
                    procs: Vec::new(),
                    reused: 0,
                    note: "this process".into(),
                },
            ],
        };
        let text = render(&r, 1600, (Some(700), Some(10240)));
        assert!(
            text.contains("C compiles           wall    1.00 s  2 processes at most 2 at once, their sum 1.90 s (1.9x), cpu 1.80 s, peak 4 MiB (b.loft), slowest b.loft 1.00 s, 3 reused"),
            "{text}"
        );
        assert!(
            text.contains("scope pass           wall    0.50 s, this process"),
            "{text}"
        );
        assert!(
            text.contains(
                "total                wall    1.60 s  this process: cpu 0.70 s, peak 10 MiB"
            ),
            "{text}"
        );
    }
}
