// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

// @F48 — the loft CLI: what of a typed statement or a script holds no code.

//! What of a source text holds no code — a string, a backtick text, a character, a comment — and
//! whether the text ends inside something.  Asked before there are tokens: by the prompt, by the
//! parser for one typed statement, and by a script cut into its statements.

/// [`scan_string_end`], or `None` for a string that does not close.
pub(crate) fn string_end(b: &[u8], open: usize) -> Option<usize> {
    let n = b.len();
    // `true` = inside a string literal, `false` = inside a `{…}` hole (code).
    let mut ctx = vec![true];
    let mut i = open + 1;
    while i < n {
        if b[i] == b'\\' {
            i += 2;
            continue;
        }
        if *ctx.last().unwrap_or(&true) {
            match b[i] {
                b'{' | b'}' if b.get(i + 1).copied() == Some(b[i]) => i += 2,
                b'{' => {
                    ctx.push(false);
                    i += 1;
                }
                b'"' => {
                    ctx.pop();
                    if ctx.is_empty() {
                        return Some(i + 1);
                    }
                    i += 1;
                }
                _ => i += 1,
            }
        } else {
            match b[i] {
                b'"' => {
                    ctx.push(true);
                    i += 1;
                }
                b'{' => {
                    ctx.push(false);
                    i += 1;
                }
                b'}' => {
                    ctx.pop();
                    i += 1;
                }
                // A char or raw-string literal inside a hole cannot itself hold a hole, so
                // it is skipped whole rather than pushed.
                b'\'' | b'`' => {
                    let close = b[i];
                    i += 1;
                    while i < n && b[i] != close {
                        i += if b[i] == b'\\' { 2 } else { 1 };
                    }
                    i += 1;
                }
                _ => i += 1,
            }
        }
    }
    None
}

/// What opens at `i` and holds no code: a string, a backtick text, a character or a comment.
/// Answers the offset just past it and whether it closes; `None` where none opens (loft#3174).
pub(crate) fn opaque_end(b: &[u8], i: usize) -> Option<(usize, bool)> {
    let n = b.len();
    let next = b.get(i + 1).copied();
    // The offset past the first `close` from `from`, a backslash taking the byte after it along.
    let to = |from: usize, close: u8, escapes: bool| {
        let mut at = from;
        while at < n && b[at] != close {
            at += if escapes && b[at] == b'\\' { 2 } else { 1 };
        }
        (at < n).then_some(at + 1)
    };
    let closed = |end: Option<usize>| Some((end.unwrap_or(n), end.is_some()));
    match b[i] {
        // A hole nothing closes is a fault of that line: the string ends where it seems to.
        b'"' => closed(string_end(b, i).or_else(|| to(i + 1, b'"', true))),
        b'`' => closed(to(i + 1, b'`', false)),
        // A quote with no partner on its line opens nothing.
        b'\'' => to(i + 1, b'\'', true)
            .filter(|&end| !b[i..end].contains(&b'\n'))
            .map(|end| (end, true)),
        b'/' if next == Some(b'/') => {
            let line = b[i..].iter().position(|&c| c == b'\n');
            Some((line.map_or(n, |at| i + at), true))
        }
        b'/' if next == Some(b'*') => {
            let rest = b.get(i + 2..).unwrap_or_default();
            closed(
                rest.windows(2)
                    .position(|w| w == b"*/")
                    .map(|at| i + at + 4),
            )
        }
        _ => None,
    }
}

/// The statements of `input`: what its `;` outside every bracket part, trimmed, the empty ones
/// left out.
#[must_use]
pub fn statements(input: &str) -> Vec<&str> {
    let b = input.as_bytes();
    let mut out = Vec::new();
    let mut depth: i32 = 0;
    let mut start = 0;
    let mut i = 0;
    while i < b.len() {
        if let Some((end, _)) = opaque_end(b, i) {
            i = end;
            continue;
        }
        match b[i] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b';' if depth == 0 => {
                out.push(input[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(input[start..].trim());
    out.retain(|s| !s.is_empty());
    out
}

/// Does `input` end mid-construct, so that the next line belongs to it?
///
/// `true` when a bracket, a string, a backtick text or a block comment is still open, or the last
/// token is a binary or continuation operator (`1 +`, `x.`).  What holds no code is passed whole.
/// Deliberately conservative: a missed "incomplete" gives the ordinary parse error, never a crash.
#[must_use]
pub fn statement_incomplete(input: &str) -> bool {
    let b = input.as_bytes();
    let mut depth: i32 = 0;
    let mut last = b' ';
    let mut i = 0;
    while i < b.len() {
        if let Some((end, closes)) = opaque_end(b, i) {
            if !closes {
                return true;
            }
            if b[i] != b'/' {
                last = b[i];
            }
            i = end;
            continue;
        }
        match b[i] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            _ => {}
        }
        if !b[i].is_ascii_whitespace() {
            last = b[i];
        }
        i += 1;
    }
    depth > 0 || b"+-*/%&|^=<>,.".contains(&last)
}
