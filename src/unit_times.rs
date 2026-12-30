// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I68 — Native C99 generator: what each file of a per-file build cost

//! What each file of a per-file build cost (@PLN249 B10d): one row per file in `times.tsv`,
//! so the slow files can be found and made cheaper later (`scripts/unit_times.py` lists them).
//!
//! A row holds the file, its front end's time and peak memory, its C compile's time and peak
//! memory, its unit's size and the program it was last built for.  A build replaces the rows
//! of the files it compiled and keeps every other row, so a file served from the cache keeps
//! what its last build measured.  Times are milliseconds of wall clock, memory the peak
//! resident size in KiB the kernel reported when the process was reaped
//! (`platform::process::Ran::peak_kib`).  Under `LOFT_BUILD_TIMES` a program's own front end
//! is counted per file as well, by sampling (`timeout::file_samples`), and on Linux the C
//! compiler is started so that its peak is its own (`platform::process::measured`).  Nothing
//! is printed.
//!
//! The table lies beside the headers (`per_file::write_dir`, else `LOFT_HEADERS`), or in the
//! unit cache of a split build that has no header directory.  Written under a temporary name
//! and renamed, so a reader never sees half a table; two builds writing at once keep the
//! later one's rows, which costs a measurement, never a build.

use loft::file_access as fa;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const FILE: &str = "times.tsv";
const HEAD: &str = "file\tfront_ms\tfront_kib\tcc_ms\tcc_kib\tunit_bytes\tprogram";

/// One file's costs; a column a build did not measure is `None`.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub(crate) struct Row {
    pub front_ms: Option<u64>,
    pub front_kib: Option<u64>,
    pub cc_ms: Option<u64>,
    pub cc_kib: Option<u64>,
    pub unit_bytes: Option<u64>,
    pub program: String,
}

/// The directory the table lies in: the header directory, else `fallback` (a split build's
/// unit cache).
pub(crate) fn table_dir(fallback: Option<&Path>) -> Option<PathBuf> {
    loft::per_file::write_dir()
        .into_iter()
        .chain(std::env::var("LOFT_HEADERS"))
        .find(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| fallback.map(Path::to_path_buf))
}

fn cell(v: Option<u64>) -> String {
    v.map_or_else(String::new, |n| n.to_string())
}

fn parse(text: &str) -> BTreeMap<String, Row> {
    let mut rows = BTreeMap::new();
    for line in text.lines().skip(1) {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() != 7 {
            continue;
        }
        let n = |s: &str| s.parse::<u64>().ok();
        rows.insert(
            f[0].to_string(),
            Row {
                front_ms: n(f[1]),
                front_kib: n(f[2]),
                cc_ms: n(f[3]),
                cc_kib: n(f[4]),
                unit_bytes: n(f[5]),
                program: f[6].to_string(),
            },
        );
    }
    rows
}

fn render(rows: &BTreeMap<String, Row>) -> String {
    let mut out = String::from(HEAD);
    out.push('\n');
    for (file, r) in rows {
        out.push_str(&format!(
            "{file}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            cell(r.front_ms),
            cell(r.front_kib),
            cell(r.cc_ms),
            cell(r.cc_kib),
            cell(r.unit_bytes),
            r.program
        ));
    }
    out
}

/// Merge `measured` into the table in `dir`: each file's measured columns replace its row's,
/// the columns this build did not measure keep what the row held.  Best-effort: a table that
/// cannot be written costs a measurement.
pub(crate) fn record(dir: &Path, measured: &[(String, Row)]) {
    if measured.is_empty() || fa::create_dir_all(dir).is_err() {
        return;
    }
    let path = dir.join(FILE);
    let mut rows = fa::read_to_string(&path)
        .map(|t| parse(&t))
        .unwrap_or_default();
    for (file, m) in measured {
        let r = rows.entry(file.clone()).or_default();
        let keep = |new: Option<u64>, old: Option<u64>| new.or(old);
        r.front_ms = keep(m.front_ms, r.front_ms);
        r.front_kib = keep(m.front_kib, r.front_kib);
        r.cc_ms = keep(m.cc_ms, r.cc_ms);
        r.cc_kib = keep(m.cc_kib, r.cc_kib);
        r.unit_bytes = keep(m.unit_bytes, r.unit_bytes);
        if !m.program.is_empty() {
            r.program.clone_from(&m.program);
        }
    }
    let tmp = dir.join(format!("{FILE}.{}", crate::file_access::scratch_tag()));
    if fa::write(&tmp, render(&rows)).is_ok() && fa::rename(&tmp, &path).is_err() {
        let _ = fa::remove_file(&tmp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_round_trips_and_a_merge_keeps_what_it_did_not_measure() {
        let mut rows = BTreeMap::new();
        rows.insert(
            "a.loft".to_string(),
            Row {
                front_ms: Some(1200),
                front_kib: Some(90_000),
                cc_ms: Some(300),
                cc_kib: Some(150_000),
                unit_bytes: Some(4096),
                program: "main.loft".to_string(),
            },
        );
        assert_eq!(parse(&render(&rows)), rows);
        let dir = std::env::temp_dir().join(format!("loft_unit_times_{}", std::process::id()));
        let _ = fa::remove_dir_all(&dir);
        record(&dir, &[("a.loft".to_string(), rows["a.loft"].clone())]);
        record(
            &dir,
            &[(
                "a.loft".to_string(),
                Row {
                    cc_ms: Some(250),
                    ..Row::default()
                },
            )],
        );
        let got = parse(&fa::read_to_string(dir.join(FILE)).unwrap());
        assert_eq!(got["a.loft"].cc_ms, Some(250));
        assert_eq!(
            got["a.loft"].front_ms,
            Some(1200),
            "a column not measured was lost"
        );
        assert_eq!(got["a.loft"].program, "main.loft");
        let _ = fa::remove_dir_all(&dir);
    }
}
