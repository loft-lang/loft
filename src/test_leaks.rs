// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @F89 — Test runner (`#test`, loft --tests)

//! What the tests of one file left behind when they returned (`@FR-H-FreeAll`: every store is
//! freed exactly once by exit).
//!
//! A store left over is a defect in loft: no loft program frees one.  `loft test` tells it in one
//! line for the file and still counts the tests as passed, since whoever runs them cannot cure
//! it.  Under `LOFT_LEAK_CHECK=1` each such test fails, which is how loft's own suite asks.

use loft::data::Type;
use loft::database::Stores;
use std::cell::RefCell;

const REPORT: &str = " stores not freed at program exit: ";

/// The leaks of one file's tests, and whether one fails its test.
pub(crate) struct TestLeaks {
    gate: bool,
    /// The test, how many stores it left, and the `Type×N` rows naming them.
    left: RefCell<Vec<(String, usize, Vec<String>)>>,
}

impl TestLeaks {
    pub(crate) fn new(gate: bool) -> Self {
        TestLeaks {
            gate,
            left: RefCell::new(Vec::new()),
        }
    }

    pub(crate) fn gates(&self) -> bool {
        self.gate
    }

    /// Whether a test that answers `returned` is asked what it left.  One that answers a record,
    /// a collection or a text hands its caller a value to release, and the runner is no caller:
    /// what is left then is the runner's.
    pub(crate) fn asks(returned: &Type) -> bool {
        matches!(
            returned.base(),
            Type::Void
                | Type::Integer(_)
                | Type::Boolean
                | Type::Float
                | Type::Single
                | Type::Character
        )
    }

    /// `test` left the stores of `rows` ([`State::collect_store_leaks`]'s `kt=N Type×M`).
    ///
    /// [`State::collect_store_leaks`]: loft::interp::state::State::collect_store_leaks
    pub(crate) fn note(&self, test: &str, rows: &[String]) {
        self.push(
            test,
            Stores::leak_total(rows),
            rows.iter().map(String::as_str),
        );
    }

    /// The report of a compiled test, out of what it wrote on stderr: the line itself under the
    /// gate, and otherwise nothing, with the line noted and taken out of `stderr`.
    pub(crate) fn of_native(&self, test: &str, stderr: &mut String) -> Option<String> {
        let line = stderr.lines().find(|l| l.contains(REPORT))?.to_string();
        if self.gate {
            return Some(line.trim().to_string());
        }
        let (head, rows) = line.split_once(REPORT)?;
        let count = head.rsplit(' ').next()?.parse().ok()?;
        self.push(test, count, rows.split(", "));
        *stderr = stderr
            .split_inclusive('\n')
            .filter(|l| l.trim_end() != line.trim_end())
            .collect();
        None
    }

    fn push<'a>(&self, test: &str, count: usize, rows: impl Iterator<Item = &'a str>) {
        let named = rows.filter_map(type_of_row).collect();
        self.left
            .borrow_mut()
            .push((test.to_string(), count, named));
    }

    /// The one line `file` gets, or nothing when its tests left nothing.
    pub(crate) fn line(&self, file: &str) -> Option<String> {
        let left = self.left.borrow();
        let (first, ..) = left.first()?;
        let count: usize = left.iter().map(|(_, n, _)| n).sum();
        let stores = if count == 1 { "store" } else { "stores" };
        let who = match left.len() - 1 {
            0 => first.clone(),
            1 => format!("{first} and 1 more test"),
            n => format!("{first} and {n} more tests"),
        };
        let mut rows: Vec<&str> = Vec::new();
        for row in left.iter().flat_map(|(_, _, r)| r) {
            if !rows.contains(&row.as_str()) {
                rows.push(row);
            }
        }
        let types = if rows.is_empty() {
            String::new()
        } else {
            let more = if rows.len() > 3 { ", …" } else { "" };
            rows.truncate(3);
            format!(" ({}{more})", rows.join(", "))
        };
        Some(format!(
            "Notice: {file}: loft did not free {count} {stores} made by {who}{types}. This is a \
             defect in loft, not in your program; please report it: \
             https://github.com/loft-lang/loft/issues"
        ))
    }
}

/// A `kt=N Type×M` row as its reader knows the type; `None` for a record loft made up.
fn type_of_row(row: &str) -> Option<String> {
    let row = row.split(" ... and ").next()?;
    let name = match row.strip_prefix("kt=") {
        Some(rest) => rest.split_once(' ')?.1,
        None => row,
    };
    if name.starts_with("__") || name.starts_with('?') {
        return None;
    }
    Some(name.replace("main_vector<", "vector<"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(r: &[&str]) -> Vec<String> {
        r.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn one_line_names_the_first_test_and_counts_the_rest() {
        let l = TestLeaks::new(false);
        assert_eq!(l.line("a.loft"), None);
        l.note("test_go", &rows(&["kt=109 main_vector<P>×2", "kt=7 V×1"]));
        let one = l.line("a.loft").unwrap();
        assert!(
            one.starts_with(
                "Notice: a.loft: loft did not free 3 stores made by test_go (vector<P>×2, V×1). "
            ),
            "{one}"
        );
        l.note("test_b", &rows(&["kt=7 V×1"]));
        l.note("test_c", &rows(&["kt=90 __closure_2×1"]));
        let more = l.line("a.loft").unwrap();
        assert!(
            more.contains("5 stores made by test_go and 2 more tests (vector<P>×2, V×1). "),
            "{more}"
        );
        assert_eq!(more.lines().count(), 1);
    }

    #[test]
    fn a_compiled_tests_report_is_taken_out_of_its_output_or_is_its_failure() {
        let told = "note\nWarning: 1 stores not freed at program exit: kt=7 V×1\nlast\n";
        let l = TestLeaks::new(false);
        let mut err = told.to_string();
        assert_eq!(l.of_native("test_go", &mut err), None);
        assert_eq!(err, "note\nlast\n");
        let line = l.line("a.loft").unwrap();
        assert!(line.contains("1 store made by test_go (V×1). "), "{line}");

        let gate = TestLeaks::new(true);
        let mut err = told.to_string();
        assert_eq!(
            gate.of_native("test_go", &mut err).as_deref(),
            Some("Warning: 1 stores not freed at program exit: kt=7 V×1")
        );
        assert_eq!(err, told);
        assert_eq!(gate.line("a.loft"), None);
    }

    #[test]
    fn a_test_that_answers_a_record_is_not_asked() {
        assert!(TestLeaks::asks(&Type::Void));
        assert!(TestLeaks::asks(&Type::Boolean));
        assert!(TestLeaks::asks(&Type::Character));
        assert!(!TestLeaks::asks(&Type::Unknown(0)));
    }
}
