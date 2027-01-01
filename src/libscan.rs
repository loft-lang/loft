// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I87 — Auto-use / lazy library triggers

//! Tier-0 lazy auto-`use`: a lightweight pre-scan of a loft source file for
//! `lib::…` references (lib_plans/59-lazy-stdlib).
//!
//! The parser loads explicit `use lib;` libraries at the TOP of each pass,
//! before any definition is created — which is the only place a library can be
//! loaded without the two-pass model later complaining "cannot redefine".  A
//! `lib::method` reference, however, is only discovered deep in a function
//! body.  This scan bridges the gap: run once over the file BEFORE the
//! definitions are parsed, collect every `lib::` prefix, and let the use-region
//! load those libraries — so `regex::matches(line)` works with no `use regex;`.
//!
//! Why a hand scan and not the lexer: it must see references inside
//! **format-string interpolations** (`"{regex::matches(line)}"` — the common
//! case), so it scans inside `{…}` within strings.  It deliberately stays
//! conservative: a missed reference just falls back to the normal "unknown"
//! error (the user adds `use`), and a stray hit on a name that is not a real
//! library is filtered out later by the resolver.  Two filters keep it tight:
//!
//!   * **lowercase only** — loft libraries are lowercase; types/enums are
//!     capitalised, so `Color::Red` / `Shape::Circle` are never candidates.
//!   * comments and plain (non-interpolated) string text are skipped.

/// Package names reserved for a language namespace — a library may not claim
/// one, because it resolves to a built-in namespace rather than a package
/// (@PLN13 / @C101):
///
///   * `std` — the standard library. `std::name` is the stdlib's qualified form
///     and the escape hatch when a bare name is shadowed (by a user definition
///     or a `use lib::*` import — see @C97/@C98). It is already bound in `data.rs`
///     (`use_names["std"] = STD_SOURCE`), so a `std` library could never override
///     it — reserving the *name* keeps it from being claimed or confused.
///   * `core` — held for a possible future stdlib-core split (cf. Rust). Free to
///     reserve pre-freeze; a compat break to add after the contract-1 freeze.
///
/// Enforced at `loft new` (creation) and honoured by the registry submission
/// gate. This is the canonical list.
pub const RESERVED_PACKAGE_NAMES: &[&str] = &["std", "core"];

/// True when `name` is a [`RESERVED_PACKAGE_NAMES`] entry, i.e. a library may
/// not be named `name` because it collides with a language namespace.
#[must_use]
pub fn is_reserved_package_name(name: &str) -> bool {
    RESERVED_PACKAGE_NAMES.contains(&name)
}

/// True when `name` may be used as a package name: lowercase ASCII letters,
/// digits and `_`, and not empty.
///
/// Call this on any name that arrives from a **manifest** before using it — a
/// manifest is data, and on an installed or downloaded package it is data
/// somebody else wrote. Two things depend on it:
///
/// * the name becomes a directory component (`~/.loft/lib/<name>`), and the
///   character set here admits no `/`, `\`, or `.`, so a name cannot walk out
///   of the directory it is joined into;
/// * `use <name>` has to be able to reach the package afterwards, and that
///   spelling is a loft identifier.
///
/// The same rule therefore covers a `[library] native` stem, which becomes a
/// filename in a per-package directory.
#[must_use]
pub fn is_valid_package_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

#[inline]
fn is_ident_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_'
}

#[inline]
fn is_ident_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// `content` with every byte a blank that is no code: comments, the words of a text (its quotes
/// stay), a character and a backtick text (loft#3463).  What stands in a hole of a format string
/// is code, at any depth, where `in_holes` asks for it.  As long as `content`, and cut only at
/// ASCII bytes, so a name in it is a slice.
fn code_of(content: &str, in_holes: bool) -> String {
    let b = content.as_bytes();
    let mut out = b.to_vec();
    // The text we are in, `Some(true)` for one opened by `\"` inside a hole, which ends so too.
    let mut text: Option<bool> = None;
    // One entry per hole we are in: the braces open inside it, and the text it stands in.
    let mut holes: Vec<(usize, bool)> = Vec::new();
    let mut i = 0usize;
    let blank = |out: &mut [u8], from: usize, to: usize| {
        for byte in &mut out[from..to.min(b.len())] {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
    };
    while i < b.len() {
        let c = b[i];
        let next = b.get(i + 1).copied();
        if let Some(escaped) = text {
            match c {
                b'"' => text = None,
                b'\\' if escaped && next == Some(b'"') => {
                    text = None;
                    i += 1;
                }
                b'{' if next != Some(b'{') => {
                    holes.push((0, escaped));
                    text = None;
                    blank(&mut out, i, i + 1);
                }
                b'\\' | b'{' | b'}' => {
                    blank(&mut out, i, i + 2);
                    i += 1;
                }
                _ => blank(&mut out, i, i + 1),
            }
            i += 1;
            continue;
        }
        let end = match c {
            b'/' if next == Some(b'/') => b[i..].iter().position(|&x| x == b'\n').map(|n| i + n),
            b'`' => b[i + 1..]
                .iter()
                .position(|&x| x == b'`')
                .map(|n| i + n + 2),
            b'\'' => character_end(b, i).or(Some(i + 1)),
            _ => {
                match c {
                    b'"' => text = Some(i > 0 && b[i - 1] == b'\\'),
                    b'{' => {
                        if let Some((depth, _)) = holes.last_mut() {
                            *depth += 1;
                        }
                    }
                    b'}' => match holes.last_mut() {
                        Some((0, escaped)) => {
                            text = Some(*escaped);
                            holes.pop();
                            blank(&mut out, i, i + 1);
                        }
                        Some((depth, _)) => *depth -= 1,
                        None => {}
                    },
                    _ => {}
                }
                if !in_holes && !holes.is_empty() {
                    blank(&mut out, i, i + 1);
                }
                i += 1;
                continue;
            }
        };
        let end = end.unwrap_or(b.len());
        blank(&mut out, i, end);
        i = end;
    }
    String::from_utf8(out).unwrap_or_default()
}

/// Just past the character that starts at the `'` of `at`: `'x'`, `'\\n'`, `'\\u{1F600}'`, `'é'`.
fn character_end(b: &[u8], at: usize) -> Option<usize> {
    let from = if b.get(at + 1) == Some(&b'\\') {
        at + 3
    } else {
        at + 2
    };
    let to = (from + 10).min(b.len());
    (from..to)
        .take_while(|&i| b[i] != b'\n')
        .find(|&i| b[i] == b'\'')
        .map(|i| i + 1)
}

/// Collect the distinct lowercase `name` prefixes that appear as `name::` in
/// `content`, scanning code and format-string interpolations but skipping line
/// comments and plain string text.  Order-preserving, de-duplicated.
#[must_use]
pub fn scan_qualified_lib_refs(content: &str) -> Vec<String> {
    let code = code_of(content, true);
    let b = code.as_bytes();
    let mut refs: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < b.len() {
        if !is_ident_start(b[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < b.len() && is_ident_char(b[i]) {
            i += 1;
        }
        let name = &code[start..i];
        // lowercase first char → library candidate (types are capitalised)
        if b[i..].starts_with(b"::")
            && b[start].is_ascii_lowercase()
            && !refs.iter().any(|r| r == name)
        {
            refs.push(name.to_string());
        }
    }
    refs
}

/// Collect the distinct method names invoked as `.name(` in `content` —
/// the Tier-1 trigger candidates (`line.matches(…)` → `matches`).  Same
/// scanning discipline as [`scan_qualified_lib_refs`]: code + format-string
/// interpolations, skipping comments, plain string text, and `..` ranges.
/// Order-preserving, de-duplicated.  Over-collects (every `.method(` call,
/// including stdlib ones); the caller filters against the trigger map.
#[must_use]
pub fn scan_method_calls(content: &str) -> Vec<String> {
    let code = code_of(content, true);
    let b = code.as_bytes();
    let mut calls: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < b.len() {
        if b[i] != b'.' {
            i += 1;
            continue;
        }
        if b.get(i + 1) == Some(&b'.') {
            i += 2; // `..` range — skip
            continue;
        }
        let start = i + 1;
        i = start;
        while i < b.len() && is_ident_char(b[i]) {
            i += 1;
        }
        let name = &code[start..i];
        if !name.is_empty() && b.get(i) == Some(&b'(') && !calls.iter().any(|c| c == name) {
            calls.push(name.to_string());
        }
    }
    calls
}

/// The CamelCase names a file DECLARES as types — `struct X`, `enum X`, `type X` at the top level
/// of the file — outside comments, strings and every `{ … }` block.  Read before pass 1 so a
/// program type that shares a standard-library type's name owns that name in its file from the
/// first line on (@C101: the program's definition shadows the stdlib's wherever it is written),
/// not only below its declaration.  Order-preserving, de-duplicated.
#[must_use]
/// Type names a file REFERENCES, for the type half of the auto-`use` trigger surface
/// (`triggers.rs` § Type triggers): a capitalised identifier in a type position — after
/// `:`, `->`, `as` or `<`, or before `{` (a record literal) or `.Variant`.  Strings and
/// comments are skipped as `scan_method_calls` skips them.  A name a file DEFINES is still
/// reported (`c: Command` in the file that declares `Command`); the caller drops the names
/// it already knows, as it does for `lib::` references.  Deduplicated, in first-seen order.
pub fn scan_type_refs(content: &str) -> Vec<String> {
    let code = code_of(content, false);
    let bytes = code.as_bytes();
    let len = bytes.len();
    let mut types: Vec<String> = Vec::new();
    let mut i = 0usize;
    // The last token before the identifier, as a slice of `code` — the scan runs on
    // every file of every compile, so it allocates only for a hit.
    let mut prev: &str = "";
    while i < len {
        let ch = bytes[i];
        if is_ident_start(ch) {
            let start = i;
            while i < len && is_ident_char(bytes[i]) {
                i += 1;
            }
            let word = &code[start..i];
            if ch.is_ascii_uppercase() {
                let mut after = i;
                while after < len && (bytes[after] == b' ' || bytes[after] == b'\t') {
                    after += 1;
                }
                let before = matches!(prev, ":" | "->" | "as" | "<");
                let literal = after < len && bytes[after] == b'{';
                let variant = after + 1 < len
                    && bytes[after] == b'.'
                    && bytes[after + 1].is_ascii_uppercase();
                if (before || literal || variant) && !types.iter().any(|t| t == word) {
                    types.push(word.to_string());
                }
            }
            prev = word;
            continue;
        }
        if ch == b' ' || ch == b'\t' || ch == b'\n' || ch == b'\r' {
            i += 1;
            continue;
        }
        if ch == b'-' && i + 1 < len && bytes[i + 1] == b'>' {
            prev = "->";
            i += 2;
            continue;
        }
        // Only ASCII punctuation can be a "previous token"; a byte of a wider character is
        // skipped as one byte, never sliced — a slice inside `ä` or `→` is a panic.
        prev = if ch.is_ascii() { &code[i..=i] } else { "" };
        i += 1;
    }
    types
}

pub fn scan_type_declarations(content: &str) -> Vec<String> {
    scan_declarations(content).0
}

/// Every name a file DECLARES at the top level as something a `Name { … }`, `Name.X` or
/// `: Name` can reach: its types ([`scan_type_declarations`]) and its enums' variants.  A
/// struct-enum variant is written `Run { speed: 9 }` like a struct, so a program's own `Run`
/// is in reach and never a type trigger (`@FR-Disp-Trigger`): a package that also has a `Run`
/// must not shadow it.
#[must_use]
pub fn scan_declared_names(content: &str) -> Vec<String> {
    let (mut names, variants) = scan_declarations(content);
    for v in variants {
        if !names.contains(&v) {
            names.push(v);
        }
    }
    names
}

/// The top-level type declarations and, apart, the variants of each top-level `enum`: a
/// capitalised name opening the enum's body or following a `,` at its depth.  A variant's own
/// fields sit one level deeper, so a field type (`Run { to: Path }`) is no variant.
#[expect(
    clippy::too_many_lines,
    reason = "one byte-level pass that tracks strings, comments and brace depth together"
)]
fn scan_declarations(content: &str) -> (Vec<String>, Vec<String>) {
    let b = content.as_bytes();
    let n = b.len();
    let mut names: Vec<String> = Vec::new();
    let mut variants: Vec<String> = Vec::new();
    let mut i = 0usize;
    let mut depth = 0usize;
    let mut keyword_pending = false;
    // `enum Name` seen, its body not yet opened; then the depth inside that body.
    let mut enum_named = false;
    let mut enum_body: Option<usize> = None;
    // The last significant byte outside an identifier: a variant follows `{` or `,`.
    let mut last = 0u8;
    while i < n {
        let c = b[i];
        if c == b'/' && i + 1 < n && b[i + 1] == b'/' {
            while i < n && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if c == b'"' || c == b'`' {
            // A string literal, interpolations included, holds no declaration.  `{{` in it is a
            // brace of the text, not a hole.
            i += 1;
            let mut inner = 0usize;
            while i < n {
                match b[i] {
                    b'\\' => i += 2,
                    b'{' if inner == 0 && b.get(i + 1) == Some(&b'{') => i += 2,
                    b'{' => {
                        inner += 1;
                        i += 1;
                    }
                    b'}' => {
                        inner = inner.saturating_sub(1);
                        i += 1;
                    }
                    end if end == c && inner == 0 => {
                        i += 1;
                        break;
                    }
                    _ => i += 1,
                }
            }
            keyword_pending = false;
            continue;
        }
        // A character literal (`'{'`, `'\\''`) is no brace.
        if c == b'\'' {
            let close = if i + 1 < n && b[i + 1] == b'\\' {
                i + 3
            } else {
                i + 2
            };
            if close < n && b[close] == b'\'' {
                i = close + 1;
                keyword_pending = false;
                continue;
            }
        }
        match c {
            b'{' => {
                depth += 1;
                if enum_named && depth == 1 {
                    enum_body = Some(1);
                    enum_named = false;
                }
            }
            b'}' => {
                if enum_body == Some(depth) {
                    enum_body = None;
                }
                depth = depth.saturating_sub(1);
            }
            b';' if depth == 0 => enum_named = false,
            _ => {}
        }
        if is_ident_start(c) {
            let start = i;
            while i < n && is_ident_char(b[i]) {
                i += 1;
            }
            let word = &content[start..i];
            let upper = word.as_bytes()[0].is_ascii_uppercase();
            if enum_body == Some(depth)
                && matches!(last, b'{' | b',')
                && upper
                && !variants.iter().any(|w| w == word)
            {
                variants.push(word.to_string());
            }
            if keyword_pending {
                if upper && !names.iter().any(|w| w == word) {
                    names.push(word.to_string());
                }
                keyword_pending = false;
            } else {
                keyword_pending = depth == 0 && matches!(word, "struct" | "enum" | "type");
                if keyword_pending {
                    enum_named = word == "enum";
                }
            }
            last = b'a';
            continue;
        }
        if !c.is_ascii_whitespace() {
            keyword_pending = false;
            last = c;
        }
        i += 1;
    }
    (names, variants)
}

/// The bare calls a file makes and the functions it declares — `name(` with no `.` or `::`
/// before it, and `fn name(` / `operator name(` — for the builder half of the auto-`use`
/// trigger surface (`triggers.rs` § Builder triggers).  Strings and comments are skipped as
/// [`scan_method_calls`] skips them, an interpolation hole is code; a keyword before `(`
/// (`assert(`, `panic(`) is no call.  Over-collects every call the file makes (the stdlib's
/// too); the caller keeps only the names a builder map carries, minus the declared ones.
/// The third list is the declarations whose first parameter is `self` — the methods the file
/// provides, which the METHOD half of the trigger surface leaves alone (loft#2393).
/// The lists are deduplicated, in first-seen order, and borrow `content`: a name is
/// allocated only once the caller has kept it, so a corpus of three hundred functions
/// costs the front end no three hundred strings (the allocation pins).
#[must_use]
pub fn scan_bare_calls_and_fn_declarations(content: &str) -> (Vec<&str>, Vec<&str>, Vec<&str>) {
    let bytes = content.as_bytes();
    let len = bytes.len();
    let mut scan = BareScan::default();
    let mut at = 0usize;
    let mut in_string = false;
    let mut brace_depth = 0usize;
    while at < len {
        let byte = bytes[at];
        if in_string {
            match byte {
                b'\\' => at += 2,
                b'{' => {
                    brace_depth += 1;
                    scan.prev = Prev::Other;
                    at += 1;
                }
                b'}' => {
                    brace_depth = brace_depth.saturating_sub(1);
                    at += 1;
                }
                b'"' if brace_depth == 0 => {
                    in_string = false;
                    at += 1;
                }
                _ if brace_depth == 0 => at += 1,
                // Inside a hole: the same reading as code.
                _ => scan.code_byte(content, &mut at),
            }
            continue;
        }
        if byte == b'/' && at + 1 < len && bytes[at + 1] == b'/' {
            while at < len && bytes[at] != b'\n' {
                at += 1;
            }
            continue;
        }
        if byte == b'"' {
            in_string = true;
            brace_depth = 0;
            scan.prev = Prev::Other;
            at += 1;
            continue;
        }
        // A character literal (`'('`, `'\\''`) is no call.
        if byte == b'\'' {
            let close = if at + 1 < len && bytes[at + 1] == b'\\' {
                at + 3
            } else {
                at + 2
            };
            if close < len && bytes[close] == b'\'' {
                at = close + 1;
                scan.prev = Prev::Other;
                continue;
            }
        }
        scan.code_byte(content, &mut at);
    }
    (scan.calls, scan.decls, scan.methods)
}

/// The token before the identifier under the cursor: a `.`, a `::`, a `fn` / `operator`
/// keyword, or anything else.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Prev {
    Dot,
    Path,
    FnKeyword,
    #[default]
    Other,
}

/// The state of [`scan_bare_calls_and_fn_declarations`] over the code it reads.
#[derive(Default)]
struct BareScan<'a> {
    calls: Vec<&'a str>,
    decls: Vec<&'a str>,
    methods: Vec<&'a str>,
    prev: Prev,
}

impl<'a> BareScan<'a> {
    /// One step over code at `*at`: an identifier is classified by what precedes it and
    /// whether `(` follows; `.` and `::` set `prev` for the next one.  Always moves.
    fn code_byte(&mut self, content: &'a str, at: &mut usize) {
        let bytes = content.as_bytes();
        let len = bytes.len();
        let byte = bytes[*at];
        if is_ident_start(byte) {
            let start = *at;
            let mut end = *at;
            while end < len && is_ident_char(bytes[end]) {
                end += 1;
            }
            let word = &content[start..end];
            let mut next = skip_blanks(bytes, end);
            // A generic declares its type variables between its name and `(`:
            // `fn put<T>(self: vector<T>, …)` declares the method `put` as `fn put(` does.
            // Missing it let the program's own generic `put` load (and download) a library's
            // (`@FR-Disp-Trigger`, loft#2393).
            if self.prev == Prev::FnKeyword
                && let Some(close) = generic_close(bytes, next)
            {
                next = skip_blanks(bytes, close + 1);
            }
            let called = next < len && bytes[next] == b'(';
            match self.prev {
                Prev::FnKeyword if called => {
                    push_once(word, &mut self.decls);
                    if takes_self(&content[next + 1..]) {
                        push_once(word, &mut self.methods);
                    }
                }
                Prev::Other if called && !crate::lexer::is_keyword(word) => {
                    push_once(word, &mut self.calls);
                }
                _ => {}
            }
            self.prev = if matches!(word, "fn" | "operator") {
                Prev::FnKeyword
            } else {
                Prev::Other
            };
            *at = end;
        } else if byte == b':' && *at + 1 < len && bytes[*at + 1] == b':' {
            self.prev = Prev::Path;
            *at += 2;
        } else if byte == b'.' {
            self.prev = Prev::Dot;
            *at += 1;
        } else {
            if !byte.is_ascii_whitespace() {
                self.prev = Prev::Other;
            }
            *at += 1;
        }
    }
}

/// The functions, types, interfaces and constants a file declares at its top level, private ones
/// included (`@FR-F-Hide`): the names a `use lib::*` leaves to the file.  A method (`self`) is
/// none: it is reached through its type.  Strings and comments are skipped.
#[must_use]
pub fn scan_own_names(content: &str) -> Vec<&str> {
    let b = content.as_bytes();
    let mut names: Vec<&str> = Vec::new();
    let (mut i, mut depth) = (0usize, 0usize);
    // The keyword a name may follow, and whether a declaration may start here.
    let mut keyword = "";
    let mut fresh = true;
    while i < b.len() {
        let c = b[i];
        if c == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if c == b'"' || c == b'`' {
            i = past_string(b, i);
            fresh = false;
        } else if c == b'\'' {
            let close = if b.get(i + 1) == Some(&b'\\') {
                i + 3
            } else {
                i + 2
            };
            i = if b.get(close) == Some(&b'\'') {
                close + 1
            } else {
                i + 1
            };
            fresh = false;
        } else if is_ident_start(c) {
            let start = i;
            while i < b.len() && is_ident_char(b[i]) {
                i += 1;
            }
            let word = &content[start..i];
            let next = skip_blanks(b, i);
            if depth > 0 {
                continue;
            }
            match keyword {
                "fn" => {
                    let open = generic_close(b, next).map_or(next, |g| skip_blanks(b, g + 1));
                    if b.get(open) == Some(&b'(') && !takes_self(&content[open + 1..]) {
                        push_once(word, &mut names);
                    }
                }
                "" if fresh && matches!(b.get(next), Some(b'=' | b':')) => {
                    push_once(word, &mut names);
                }
                "" => {}
                _ => push_once(word, &mut names),
            }
            keyword = match word {
                "fn" | "struct" | "enum" | "type" | "interface" | "const"
                    if keyword.is_empty() && fresh =>
                {
                    word
                }
                _ => "",
            };
            fresh = fresh && matches!(word, "pub" | "value" | "const");
        } else {
            match c {
                b'{' | b'(' | b'[' => depth += 1,
                b'}' | b')' | b']' => depth = depth.saturating_sub(1),
                _ => {}
            }
            // A directive (`#pure`, `#c "name"`) ends with its line.
            if c == b'\n' {
                fresh = depth == 0;
            } else if !c.is_ascii_whitespace() {
                fresh = depth == 0 && matches!(c, b'}' | b';');
                keyword = "";
            }
            i += 1;
        }
    }
    names
}

/// The position behind the string that opens at `at`, its interpolations included.
fn past_string(b: &[u8], at: usize) -> usize {
    let quote = b[at];
    let mut i = at + 1;
    let mut inner = 0usize;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'{' if inner == 0 && b.get(i + 1) == Some(&b'{') => i += 2,
            b'{' => {
                inner += 1;
                i += 1;
            }
            b'}' => {
                inner = inner.saturating_sub(1);
                i += 1;
            }
            end if end == quote && inner == 0 => return i + 1,
            _ => i += 1,
        }
    }
    i
}

/// The first position at or after `at` that is not a space or a tab.
fn skip_blanks(bytes: &[u8], mut at: usize) -> usize {
    while at < bytes.len() && (bytes[at] == b' ' || bytes[at] == b'\t') {
        at += 1;
    }
    at
}

/// The `>` closing a type-variable list that opens with the `<` at `at`, or `None` when
/// `at` holds no `<` or the list ends before its close (a `(`, `{`, `;` or line end first).
fn generic_close(bytes: &[u8], at: usize) -> Option<usize> {
    if bytes.get(at) != Some(&b'<') {
        return None;
    }
    let mut depth = 0usize;
    for (i, &b) in bytes.iter().enumerate().skip(at) {
        match b {
            b'<' => depth += 1,
            b'>' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            b'(' | b'{' | b';' | b'\n' => return None,
            _ => {}
        }
    }
    None
}

/// Does a parameter list (the text after its `(`) open with `self`?
/// `both` declares a method and a free function at once, so it is a method here too.
fn takes_self(params: &str) -> bool {
    let first = params.trim_start();
    ["self", "both"].iter().any(|word| {
        first
            .strip_prefix(word)
            .is_some_and(|rest| !rest.bytes().next().is_some_and(is_ident_char))
    })
}

fn push_once<'a>(name: &'a str, list: &mut Vec<&'a str>) {
    if !list.contains(&name) {
        list.push(name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_top_level_type_declarations() {
        let src = "// struct Commented { }\nfn f() -> File { file(\"struct Quoted\") }\n\
                   pub struct File { name: text, open: character = '{' }\n\
                   enum Format { A, B }\nfn g() { struct_like = 1; }\ntype Meters = float;\n";
        assert_eq!(
            scan_type_declarations(src),
            vec!["File", "Format", "Meters"]
        );
    }

    #[test]
    fn a_text_declares_no_type() {
        let src = "const A = `struct File {{ size: integer }}`;\nconst B = \"open {{\";\n\
                   const C = `one \" {B} `;\nstruct Own { n: integer }\n";
        assert_eq!(scan_type_declarations(src), vec!["Own"]);
    }

    #[test]
    fn a_files_own_names_are_its_functions_types_and_constants() {
        let src = "use q::*;\n#pure\nfn grow(a: integer,\n  b: text) -> integer { in = 1; a }\n\
                   pub fn put<T>(v: vector<T>) {}\nfn hit(self: Rec) {}\npub struct Rec { a: integer }\n\
                   enum Kind { One }\nconst LOW = 1;\nHIGH: u8 = 2;\nvalue struct Pt { x: float }\n\
                   #c \"fn no(\"\nfn bound(a: integer);\n// fn never() {}\ninterface Named { fn label(self: Self) }\n";
        assert_eq!(
            scan_own_names(src),
            [
                "grow", "put", "Rec", "Kind", "LOW", "HIGH", "Pt", "bound", "Named"
            ]
        );
    }

    #[test]
    fn a_files_enum_variants_are_declared_names_and_their_field_types_are_not() {
        let src = "enum Mode { Idle, Run { to: Path, n: integer }, Halt }\n\
                   pub enum G<T> { Stop, Go { v: T } }\nstruct S { m: Mode }\n\
                   fn f() { x = Mode.Idle; if x == Idle { } }\nenum Plain { A, B };\n";
        assert_eq!(
            scan_declared_names(src),
            vec![
                "Mode", "G", "S", "Plain", "Idle", "Run", "Halt", "Stop", "Go", "A", "B"
            ]
        );
        assert_eq!(scan_type_declarations(src), vec!["Mode", "G", "S", "Plain"]);
    }

    #[test]
    fn finds_type_references_in_type_positions() {
        let src = "// c: Commented = 1\nfn f(a: Alpha, n: integer) -> Beta? { x = (\"g: Quoted\" as Gamma); \
                   d = Delta { k: 1 }; e = Epsilon.One; v: vector<Zeta> = []; lower {} \
                   println(\"{Eta.Two}\"); Theta }";
        assert_eq!(
            scan_type_refs(src),
            vec!["Alpha", "Beta", "Gamma", "Delta", "Epsilon", "Zeta"]
        );
    }

    #[test]
    fn a_wide_character_outside_a_literal_is_skipped_not_sliced() {
        // `ä` and `→` outside strings and comments: the scanner steps over their bytes.
        assert_eq!(
            scan_type_refs("fn f(a: Alpha) { ä = 1; x → Beta; c: Gamma = 1 }"),
            vec!["Alpha", "Gamma"]
        );
    }

    #[test]
    fn finds_method_calls() {
        assert_eq!(
            scan_method_calls("fn f() { x = line.matches(\"a\"); n = v.len() }"),
            vec!["matches".to_string(), "len".to_string()]
        );
    }

    #[test]
    fn method_calls_in_format_string_and_skip_ranges() {
        assert_eq!(
            scan_method_calls("print(\"{s.matches(p)}\"); for i in 0..3 {}"),
            vec!["matches".to_string()]
        );
    }

    #[test]
    fn a_package_name_is_lowercase_ascii_digits_and_underscore() {
        for ok in [
            "goodpkg",
            "hex_world",
            "loft_graphics_native",
            "arcf",
            "loft_b3",
            "a",
        ] {
            assert!(is_valid_package_name(ok), "{ok} is a real package name");
        }
        // Every rejection here is also a path component that could leave the directory
        // it is joined into, or a spelling no `use` could reach.
        for bad in [
            "",
            "..",
            ".",
            "../../escaped",
            "a/b",
            "a\\b",
            "/etc",
            "Cargo",
            "my-pkg",
            "a b",
        ] {
            assert!(!is_valid_package_name(bad), "{bad:?} must be refused");
        }
    }

    #[test]
    fn finds_plain_code_reference() {
        assert_eq!(
            scan_qualified_lib_refs("fn f() { x = regex::find(\"a\", line) }"),
            vec!["regex".to_string()]
        );
    }

    /// loft#3463.
    /// @falsified-at: ba163d5d2 — a `'"'` ahead of it hid `zork`, and a text after one gave `el`.
    #[test]
    fn a_quote_that_is_no_text_hides_no_name_and_shows_none() {
        for quote in [
            r#"'"'"#,
            r#"'\"'"#,
            r#"`a " b`"#,
            r#""{{""#,
            r#""}}""#,
            r#""\"""#,
            r#""{f(\"a\")}""#,
            r#""{f("a")}""#,
            r#""{ {a: '"'} }""#,
            "'é'",
        ] {
            let src =
                format!("fn m() {{ c = {quote}; x = zork::one(\"el::a.b( as C\", p.q() as Td); }}");
            assert_eq!(scan_qualified_lib_refs(&src), ["zork"], "{src}");
            assert_eq!(scan_method_calls(&src), ["q"], "{src}");
            assert_eq!(scan_type_refs(&src), ["Td"], "{src}");
        }
        assert_eq!(scan_method_calls(r#""{"{a.b()}"} c.d()""#), ["b"]);
    }

    #[test]
    fn finds_reference_inside_format_string() {
        // The common case: a `lib::` call inside `{…}` interpolation.
        assert_eq!(
            scan_qualified_lib_refs("print(\"hit at {regex::find(p, s)}\\n\")"),
            vec!["regex".to_string()]
        );
    }

    #[test]
    fn skips_plain_string_text_and_comments() {
        // `::` in plain (non-interpolated) text and in a comment are NOT refs.
        let unexpected = scan_qualified_lib_refs("// see regex::docs for more");
        assert!(unexpected.is_empty(), "{unexpected:?}");
        let unexpected = scan_qualified_lib_refs("s = \"path is a::b not a lib\"");
        assert!(unexpected.is_empty(), "{unexpected:?}");
    }

    #[test]
    fn skips_capitalised_enum_variants() {
        // `Enum::Variant` (capitalised) is a type, never a library.
        let unexpected = scan_qualified_lib_refs("match c { Color::Red => 1, Shape::Box => 2 }");
        assert!(unexpected.is_empty(), "{unexpected:?}");
    }

    #[test]
    fn dedups_and_keeps_order() {
        assert_eq!(
            scan_qualified_lib_refs("a::x; b::y; a::z"),
            vec!["a".to_string(), "b".to_string()]
        );
    }

    #[test]
    fn mixed_code_and_interpolation() {
        let src = "fn f() {\n  if regex::matches(p, s) { print(\"{time::now()}\") }\n}";
        assert_eq!(
            scan_qualified_lib_refs(src),
            vec!["regex".to_string(), "time".to_string()]
        );
    }

    #[test]
    fn finds_bare_calls_and_fn_declarations() {
        let src = "// set(commented)\nfn main() {\n  s = set([\"a\"]);\n  t = x.set(1);\n  u = script::set([]);\n\
                   assert(s.has(\"a\"));\n  println(\"{count(s)} set(\");\n  c = '(';\n  v = keep (2);\n}\n\
                   pub fn count(s: Bag) -> integer { 1 }\noperator to_text(self: Bag) -> text { \"\" }\n";
        let (calls, decls, methods) = scan_bare_calls_and_fn_declarations(src);
        assert_eq!(calls, vec!["set", "println", "count", "keep"], "{calls:?}");
        assert_eq!(decls, vec!["main", "count", "to_text"], "{decls:?}");
        assert_eq!(methods, vec!["to_text"], "{methods:?}");
    }

    /// loft#2393: a generic method is declared with its type variables between the name and
    /// `(`, spaced or not, and with a bound; `x < y (` in a body is a comparison, no call.
    #[test]
    fn a_generic_declaration_is_a_declaration() {
        let src = "fn put < T > (self: vector<T>, s: vector<T>) { }\n\
                   fn get<T: Ordered>(self: vector<T>) -> T { self[0] }\n\
                   fn make<T>(n: integer) -> vector<T> { [] }\n\
                   fn main() { v.put(w); b = a < c (d); }\n";
        let (_, decls, methods) = scan_bare_calls_and_fn_declarations(src);
        assert_eq!(decls, vec!["put", "get", "make", "main"], "{decls:?}");
        assert_eq!(methods, vec!["put", "get"], "{methods:?}");
    }
}
