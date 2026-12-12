// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @F48 — the `loft` CLI: the exit code a run, a check or a test run answers.
//! The process exit codes of running, checking and testing a program (@C200).
//!
//! The code says which PHASE stopped the run, so a script or a CI job can tell "loft refused
//! the program" from "the program ran and failed" without reading the text.  The text — the
//! diagnostics, the failure lines — names WHAT went wrong; the code never encodes a diagnostic.
//!
//! When one run has several outcomes (a `loft test` over many files, `--deps`), the code is the
//! highest-ranked of them: a defect in loft over a refusal, a refusal over denied warnings,
//! denied warnings over a timeout, a timeout over a run that failed.  Other subcommands
//! (`install`, `fmt`, `publish`, …) answer 0 or [`RAN_AND_FAILED`] for "the command failed",
//! and [`USAGE`] for a command line they cannot read.

/// The program ran and every check it made held.
pub const OK: i32 = 0;
/// The program ran and failed: an assertion, a fault, a failed `#test`.
pub const RAN_AND_FAILED: i32 = 1;
/// The command line names no command loft can run.
pub const USAGE: i32 = 2;
/// Refused before anything ran: at least one error diagnostic.
pub const REFUSED: i32 = 3;
/// Refused only because warnings are denied (`--deny-warnings`, `LOFT_DENY_WARNINGS=1`).
pub const WARNINGS_DENIED: i32 = 4;
/// The run passed its time bound (`LOFT_TIMEOUT`), as `timeout(1)` reports it.
pub const TIMEOUT: i32 = 124;
/// A defect in loft itself: a panic of the compiler or the runtime (Rust's own code).
pub const LOFT_DEFECT: i32 = 101;

/// How much `code` outranks the others when one run reports several.  A code this table does
/// not name (a native program's own `exit(n)`) ranks as a failed run.
fn rank(code: i32) -> u8 {
    match code {
        OK => 0,
        LOFT_DEFECT => 6,
        REFUSED => 5,
        WARNINGS_DENIED => 4,
        TIMEOUT => 3,
        USAGE => 2,
        _ => 1,
    }
}

/// The code a run with outcomes `a` and `b` exits with: the higher-ranked one.
#[must_use]
pub fn worst(a: i32, b: i32) -> i32 {
    if rank(b) > rank(a) { b } else { a }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_higher_ranked_outcome_is_the_code() {
        assert_eq!(worst(OK, RAN_AND_FAILED), RAN_AND_FAILED);
        assert_eq!(worst(RAN_AND_FAILED, REFUSED), REFUSED);
        assert_eq!(worst(REFUSED, RAN_AND_FAILED), REFUSED);
        assert_eq!(worst(WARNINGS_DENIED, REFUSED), REFUSED);
        assert_eq!(worst(RAN_AND_FAILED, WARNINGS_DENIED), WARNINGS_DENIED);
        assert_eq!(worst(REFUSED, LOFT_DEFECT), LOFT_DEFECT);
        assert_eq!(worst(TIMEOUT, RAN_AND_FAILED), TIMEOUT);
        assert_eq!(worst(7, OK), 7, "a program's own code is a failed run");
    }
}
