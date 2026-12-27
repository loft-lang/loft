// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I77 — Registry / manifest / lockfile resolution

//! The names a package's own `loft.toml` may hold.  The list is `index/manifest_names.tsv`,
//! the one place a name is added; `scripts/manifest_names.py check` holds every reader against
//! it.  `selfhost/src/manifest_judge.loft` is the twin of this file.
//!
//! `@C214`: a package's own author gets these as errors, everyone else nothing.

use crate::diagnostics::suggest_similar_capped;
use crate::manifest::floor_reaches;

const LIST: &str = include_str!("../index/manifest_names.tsv");

/// One thing a manifest says that loft does not know, at its place in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub line: u32,
    pub col: u32,
    pub code: &'static str,
    pub message: String,
}

/// A dependency a manifest names without a `path`: it comes from the registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    pub name: String,
    pub line: u32,
    pub col: u32,
}

/// What [`judge`] found.
#[derive(Debug, Default)]
pub struct Judged {
    pub findings: Vec<Finding>,
    pub wanted: Vec<Wanted>,
}

struct Row {
    section: &'static str,
    name: &'static str,
    since: &'static str,
    floor: bool,
}

fn rows() -> Vec<Row> {
    LIST.lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let mut f = l.split('\t');
            let (section, name) = (f.next()?, f.next()?);
            let (since, floor) = (f.nth(1)?, f.next()?);
            Some(Row {
                section,
                name,
                since,
                floor: floor == "yes",
            })
        })
        .collect()
}

/// Section `s` as the manifest writes it is the list's section `pattern`: `*` stands for one
/// part, `**` for every part that follows.
fn is_section(pattern: &str, s: &str) -> bool {
    if pattern.starts_with("[[") || s.starts_with("[[") {
        return pattern == s;
    }
    let mut got = s.split('.');
    for want in pattern.split('.') {
        if want == "**" {
            return true;
        }
        match got.next() {
            Some(g) if !g.is_empty() && (want == "*" || want == g) => {}
            _ => return false,
        }
    }
    got.next().is_none()
}

/// The bytes of `ln` that stand outside a string, each with its place, up to a comment; the
/// second answer is where the comment begins, or the line's length.
fn outside_strings(ln: &str) -> (Vec<u8>, usize) {
    let (mut quote, mut skip) = (0u8, false);
    let mut out = Vec::new();
    for (i, c) in ln.bytes().enumerate() {
        if skip {
            skip = false;
        } else if quote == b'"' && c == b'\\' {
            skip = true;
        } else if quote != 0 {
            if c == quote {
                quote = 0;
            }
        } else if c == b'"' || c == b'\'' {
            quote = c;
        } else if c == b'#' {
            return (out, i);
        } else {
            out.push(c);
        }
    }
    (out, ln.len())
}

/// How many brackets of `ln` stay open, counted from `depth`; one inside a string is text.
fn open_brackets(ln: &str, depth: usize) -> usize {
    let mut n = depth.cast_signed();
    for c in outside_strings(ln).0 {
        match c {
            b'[' | b'{' => n += 1,
            b']' | b'}' => n -= 1,
            _ => {}
        }
    }
    n.max(0).cast_unsigned()
}

fn finding_coded(code: &'static str, (line, col): (u32, u32), message: String) -> Finding {
    Finding {
        line,
        col,
        code,
        message,
    }
}

fn shown(s: &str) -> String {
    if s.starts_with("[[") {
        s.to_string()
    } else {
        format!("[{s}]")
    }
}

fn section_error(list: &[Row], s: &str) -> String {
    let mut names: Vec<&str> = Vec::new();
    for r in list {
        if !names.contains(&r.section) && !r.section.contains('*') {
            names.push(r.section);
        }
    }
    let hint = suggest_similar_capped(s, &names)
        .map(|n| format!(" — did you mean `{}`?", shown(n)))
        .unwrap_or_default();
    format!("a loft.toml has no section `{}`{hint}", shown(s))
}

fn name_error(list: &[Row], s: &str, k: &str) -> String {
    if s.is_empty() {
        return format!(
            "`{k}` stands before the first section of the loft.toml; a name belongs under one, \
             as `[package]`"
        );
    }
    let at = shown(s);
    let names: Vec<&str> = list
        .iter()
        .filter(|r| is_section(r.section, s))
        .map(|r| r.name)
        .collect();
    if let Some(near) = suggest_similar_capped(k, &names) {
        return format!("`{at}` has no name `{k}` — did you mean `{near}`?");
    }
    match list.iter().find(|r| r.name == k) {
        Some(r) => format!(
            "`{at}` has no name `{k}`; `{k}` belongs under `{}`",
            shown(r.section)
        ),
        None => format!("`{at}` has no name `{k}`"),
    }
}

fn unquoted(s: &str) -> String {
    s.replace(['"', '\''], "")
}

/// What the manifest `content` says that loft does not know, and the dependencies it takes from
/// the registry.  `[thirdparty]` holds what `scripts/thirdparty.py` checks, so only its place in
/// the list is judged here.
#[must_use]
pub fn judge(content: &str) -> Judged {
    let list = rows();
    let mut out = Judged::default();
    let mut required = String::new();
    // Each name that asks for a floor: its place, what it is called, and the loft it came with.
    let mut needs: Vec<(u32, u32, String, &'static str)> = Vec::new();
    let mut section = String::new();
    let mut known = true;
    let mut depth = 0;
    for (n, raw) in content.lines().enumerate() {
        let ln = raw[..outside_strings(raw).1].trim();
        if ln.is_empty() {
            continue;
        }
        let line = u32::try_from(n + 1).unwrap_or(u32::MAX);
        let col = u32::try_from(raw.len() - raw.trim_start().len() + 1).unwrap_or(1);
        if depth > 0 {
            depth = open_brackets(ln, depth);
            continue;
        }
        if ln.starts_with('[') {
            section = if ln.starts_with("[[") {
                ln.replace(' ', "")
            } else {
                ln.replace(['[', ']', ' '], "")
            };
            let parent = format!("{section}.");
            known = list
                .iter()
                .any(|r| is_section(r.section, &section) || r.section.starts_with(&parent));
            if !known {
                out.findings.push(finding_coded(
                    "unknown-manifest-name",
                    (line, col),
                    section_error(&list, &section),
                ));
            }
            continue;
        }
        let Some((k, value)) = ln.split_once('=') else {
            continue;
        };
        depth = open_brackets(value, 0);
        if !known {
            continue;
        }
        let k = unquoted(k.trim());
        let Some(row) = list
            .iter()
            .find(|r| is_section(r.section, &section) && (r.name == k || r.name == "*"))
        else {
            out.findings.push(finding_coded(
                "unknown-manifest-name",
                (line, col),
                name_error(&list, &section, &k),
            ));
            continue;
        };
        if section == "package" && k == "loft" {
            required = unquoted(value).trim().to_string();
        }
        if row.floor && row.since != "first" {
            needs.push((line, col, format!("`{} {k}`", shown(&section)), row.since));
        }
        if section == "dependencies" && !value.contains("path") {
            out.wanted.push(Wanted { name: k, line, col });
        }
    }
    if !required.is_empty() {
        for (line, col, name, since) in needs {
            if !floor_reaches(&required, since) {
                out.findings.push(finding_coded(
                    "manifest-name-above-floor",
                    (line, col),
                    format!(
                        "{name} came with loft {since}, and `loft = \"{required}\"` admits an \
                         older one, which would pass over it; write `loft = \">={since}\"`"
                    ),
                ));
            }
        }
    }
    out
}

/// The error for dependency `name`, which nothing on this machine answers and the registry's
/// index does not list among `packages`.
#[must_use]
pub fn unknown_dependency(name: &str, packages: &[&str]) -> String {
    let hint = suggest_similar_capped(name, packages)
        .map(|n| format!(" — did you mean `{n}`?"))
        .unwrap_or_default();
    format!(
        "the registry has no package `{name}`{hint}  A package of your own is named with its \
         folder: `{name} = {{ path = \"../{name}\" }}`"
    )
}

#[cfg(test)]
mod tests {
    use super::judge;
    use std::fmt::Write as _;

    fn said(toml: &str) -> String {
        let j = judge(toml);
        let mut out = String::new();
        for f in j.findings {
            let _ = writeln!(out, "{}:{} {} {}", f.line, f.col, f.code, f.message);
        }
        for w in j.wanted {
            let _ = writeln!(out, "{}:{} wants {}", w.line, w.col, w.name);
        }
        out
    }

    /// Each case of the twin's tests (`selfhost/tests/manifest_judge_test.loft`), read from
    /// there: one text of what is right, two compilers held against it.
    #[test]
    fn the_twins_cases_answer_the_same() {
        let twin = include_str!("../selfhost/tests/manifest_judge_test.loft");
        let text = |s: &str| {
            s.replace("\\n", "\n")
                .replace("\\\"", "\"")
                .replace("{{", "{")
                .replace("}}", "}")
        };
        let quoted = |s: &str| s.split_once('"').map(|(_, r)| r.to_string());
        let pkg = twin
            .lines()
            .find_map(|l| l.strip_prefix("PKG = \""))
            .and_then(|l| l.strip_suffix("\";"))
            .map(text)
            .expect("the twin's PKG");
        let mut cases = 0;
        for l in twin.lines().map(str::trim) {
            let Some(rest) = l.strip_prefix("holds(").and_then(|r| r.strip_suffix(");")) else {
                continue;
            };
            let (toml, want) = if let Some(w) = rest.strip_prefix("PKG, ") {
                (pkg.clone(), quoted(w))
            } else {
                let (a, b) = rest.split_once("\", \"").expect("two texts");
                let a = quoted(a).expect("a text").replace("{PKG}", "\u{1}");
                (text(&a).replace('\u{1}', &pkg), Some(b.to_string()))
            };
            let want = want.expect("the expected text");
            assert_eq!(
                said(&toml),
                text(want.strip_suffix('"').unwrap_or(&want)),
                "{toml}"
            );
            cases += 1;
        }
        assert!(cases >= 12, "only {cases} cases read from the twin");
    }
}
