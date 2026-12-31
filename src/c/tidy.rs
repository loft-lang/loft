// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I68 — Native Rust generator: a second compiled target, C
//! The written body of one C function, without the names it declares and never uses.
//!
//! The writer declares every local of the loft function and a label for every loop, then writes
//! the statements; a rewrite that removes the last use of a local, or a loop no `continue`
//! leaves early, leaves the declaration or the label behind, which the C compiler reports
//! (`-Wunused-variable`, `-Wunused-label`, …).  A warning can mean a wrong program, so the
//! written C carries none (`scripts/c_lint_census.py`).  This pass reads the body the writer
//! produced and drops only what nothing names: a label no `goto` names; a top-level declaration
//! whose name appears nowhere else and whose initializer has no effect; a local that is only
//! ever assigned, whose assignments keep their right-hand side as `(void) (…);`.  A parameter
//! the body never names is marked `(void)`.  Nothing it removes is read, so the program does
//! what it did.

use crate::fxhash::FxHashMap as HashMap;
use std::fmt::Write as _;

/// Every identifier in `body` with how often it occurs, string and character literals and
/// comments skipped.
fn identifier_counts(body: &str) -> HashMap<&str, usize> {
    let b = body.as_bytes();
    let mut counts: HashMap<&str, usize> = HashMap::default();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'"' || c == b'\'' {
            let q = c;
            i += 1;
            while i < b.len() && b[i] != q {
                if b[i] == b'\\' {
                    i += 1;
                }
                i += 1;
            }
            i += 1;
        } else if c == b'/' && b.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                i += 1;
            }
            i += 2;
        } else if c == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let s = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            *counts.entry(&body[s..i]).or_insert(0) += 1;
        } else if c.is_ascii_digit() {
            // A number, its suffix and exponent included, is no identifier.
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'.') {
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    counts
}

fn is_ident(s: &str) -> bool {
    let mut c = s.chars();
    c.next()
        .is_some_and(|f| f.is_ascii_alphabetic() || f == '_')
        && c.all(|x| x.is_ascii_alphanumeric() || x == '_')
}

/// A label alone on its line (`cont_3:;`, or `loft_gen_end:` before its statement): its name.
fn label_of(line: &str) -> Option<&str> {
    let t = line.trim();
    let name = t.strip_suffix(":;").or_else(|| t.strip_suffix(':'))?;
    (is_ident(name) && name != "default").then_some(name)
}

/// Is `t` a C type the writer declares a local as?
fn local_type(t: &str) -> bool {
    matches!(
        t,
        "int64_t"
            | "int32_t"
            | "int16_t"
            | "int8_t"
            | "uint64_t"
            | "uint32_t"
            | "uint16_t"
            | "uint8_t"
            | "double"
            | "float"
            | "int"
            | "size_t"
    ) || t.starts_with("loft_")
        || t.starts_with("lt_")
}

/// A declaration alone on its line (`T name = init;` or `T name;`, at any indent): the name,
/// the initializer, and whether it is at the function's top level (four spaces).
fn declaration_at(line: &str) -> Option<(&str, Option<&str>, bool)> {
    let rest = line.trim_start_matches(' ');
    let top = line.len() - rest.len() == 4;
    if rest.is_empty() || !rest.ends_with(';') || line.len() == rest.len() {
        return None;
    }
    let rest = &rest[..rest.len() - 1];
    // One declaration per line: `int64_t m = LOFT_NULL; int m_set = 0;` is two, and is left
    // alone (dropping it for the first would lose the second).
    if rest.contains(';') {
        return None;
    }
    let (head, init) = match rest.split_once(" = ") {
        Some((h, i)) => (h, Some(i)),
        None => (rest, None),
    };
    // `T name`, `T *name` or `T * name`: the pointer belongs to the declarator.
    let (ty, name) = head.rsplit_once(' ')?;
    let name = name.trim_start_matches('*');
    let ty = ty.trim_end_matches(['*', ' ']);
    (local_type(ty) && is_ident(name)).then_some((name, init, top))
}

/// A top-level declaration: [`declaration_at`] at four spaces.
fn declaration(line: &str) -> Option<(&str, Option<&str>)> {
    declaration_at(line).filter(|d| d.2).map(|(n, i, _)| (n, i))
}

/// Does evaluating `init` do nothing but produce a value?  Literals, names, braces, and the
/// writer's constant spellings; any other call may have an effect.
fn pure(init: &str) -> bool {
    let mut s = init.to_string();
    for keep in [
        "loft_ref_null(cx)",
        "loft_ref_null(loft_fr->cx)",
        "(double) NAN",
        "(float) NAN",
        "INT64_C(",
        "UINT64_C(",
        "INT32_C(",
    ] {
        s = s.replace(keep, " ");
    }
    !s.contains('(') && !s.contains('"') && !s.contains('\'')
}

/// Is `rhs` a constant — no name a program declares (they are lower case: locals, functions),
/// only literals and the writer's constants (`LOFT_NULL`, `INT64_C(3)`)?  Dropping a constant
/// right-hand side leaves nothing unread behind; one that reads a local keeps the read.
fn constant(rhs: &str) -> bool {
    pure(rhs)
        && identifier_counts(rhs)
            .keys()
            .all(|n| n.starts_with(|c: char| c.is_ascii_uppercase()) || *n == "loft_ref_null")
}

/// Every assignment statement on `line` — at its start, or after a `{` or `;` — as (byte range
/// of the whole statement, the name assigned, the right-hand side).  The statement ends at the
/// first `;` outside brackets and literals.
fn assignment_spans(line: &str) -> Vec<(usize, usize, &str, &str)> {
    let bytes = line.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    let mut depth = 0i32;
    let mut stmt_start = true;
    while at < bytes.len() {
        let ch = bytes[at];
        if ch == b'"' || ch == b'\'' {
            let quote = ch;
            at += 1;
            while at < bytes.len() && bytes[at] != quote {
                if bytes[at] == b'\\' {
                    at += 1;
                }
                at += 1;
            }
            at += 1;
            stmt_start = false;
            continue;
        }
        if ch == b' ' {
            at += 1;
            continue;
        }
        if stmt_start && depth == 0 && (ch.is_ascii_alphabetic() || ch == b'_') {
            let s0 = at;
            let mut end = at;
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_' || bytes[end] == b'.')
            {
                end += 1;
            }
            let target = &line[s0..end];
            if line[end..].starts_with(" = ") {
                let r0 = end + 3;
                let (mut pos, mut nest) = (r0, 0i32);
                while pos < bytes.len() {
                    match bytes[pos] {
                        b'(' | b'[' | b'{' => nest += 1,
                        b')' | b']' | b'}' => nest -= 1,
                        b'"' | b'\'' => {
                            let quote = bytes[pos];
                            pos += 1;
                            while pos < bytes.len() && bytes[pos] != quote {
                                if bytes[pos] == b'\\' {
                                    pos += 1;
                                }
                                pos += 1;
                            }
                        }
                        b';' if nest == 0 => break,
                        _ => {}
                    }
                    pos += 1;
                }
                let name = target.split('.').next().unwrap_or("");
                if pos < bytes.len()
                    && is_ident(name)
                    && target.split('.').skip(1).all(is_ident)
                    && !line[r0..pos].contains(" = ")
                {
                    out.push((s0, pos + 1, name, &line[r0..pos]));
                    at = pos + 1;
                    stmt_start = true;
                    continue;
                }
            }
            at = end;
            stmt_start = false;
            continue;
        }
        match ch {
            b'{' | b';' => {
                stmt_start = true;
                if ch == b'{' {
                    depth = 0;
                }
            }
            b'(' | b'[' => {
                depth += 1;
                stmt_start = false;
            }
            b')' | b']' => {
                depth -= 1;
                stmt_start = false;
            }
            b'}' => stmt_start = true,
            _ => stmt_start = false,
        }
        at += 1;
    }
    out
}

/// `body` (the lines between the function's braces) without the labels, locals and
/// assignments nothing reads, and with every parameter of `params` (`"T name"` each) the body
/// never names marked `(void)`.  Repeated until nothing changes: a local dropped may have been
/// the last reader of another.
pub(crate) fn tidy(params: &[String], body: &str) -> String {
    let mut now = body.to_string();
    for _ in 0..8 {
        let next = tidy_once(params, &now);
        if next == now {
            break;
        }
        now = next;
    }
    now
}

fn tidy_once(params: &[String], body: &str) -> String {
    let counts = identifier_counts(body);
    let n = |s: &str| counts.get(s).copied().unwrap_or(0);
    let lines: Vec<&str> = body.split('\n').collect();
    // The locals written but never read: every occurrence beyond the declaration is the target
    // of a whole-line assignment whose right-hand side does not name it.
    let mut assigned: HashMap<&str, usize> = HashMap::default();
    for l in &lines {
        for (_, _, name, rhs) in assignment_spans(l) {
            if !identifier_counts(rhs).contains_key(name) {
                *assigned.entry(name).or_insert(0) += 1;
            }
        }
    }
    let mut set_only: Vec<&str> = Vec::new();
    // A parameter the body only ever assigns: its value is never read.
    for p in params {
        if let Some((_, name)) = p.rsplit_once(' ') {
            let name = name.trim_start_matches('*');
            if is_ident(name) && n(name) > 0 && assigned.get(name).copied().unwrap_or(0) == n(name)
            {
                set_only.push(name);
            }
        }
    }
    for l in &lines {
        if let Some((name, init)) = declaration(l)
            && init.is_none_or(pure)
            && !l.contains("volatile")
            && n(name) > 1
            && assigned.get(name).copied().unwrap_or(0) + 1 == n(name)
        {
            set_only.push(name);
        }
    }
    let mut out = String::with_capacity(body.len());
    for p in params {
        if let Some((_, name)) = p.rsplit_once(' ') {
            let name = name.trim_start_matches('*');
            if is_ident(name) && n(name) == 0 && !body.contains(&format!("(void) {name};")) {
                out.push_str("    (void) ");
                out.push_str(name);
                out.push_str(";\n");
            }
        }
    }
    for (i, l) in lines.iter().enumerate() {
        let last = i + 1 == lines.len();
        // A local the whole body names once is unused wherever it is declared; one only ever
        // assigned is dropped at the top level alone, where its name is the function's.
        let keep = if let Some(label) = label_of(l) {
            n(label) > 1
        } else if let Some((name, init, top)) = declaration_at(l) {
            !(init.is_none_or(pure)
                && !l.contains("volatile")
                && (n(name) == 1 || (top && set_only.contains(&name))))
        } else {
            true
        };
        if !keep {
            continue;
        }
        let spans: Vec<_> = assignment_spans(l)
            .into_iter()
            .filter(|(_, _, name, _)| set_only.contains(name))
            .collect();
        if !spans.is_empty() {
            // Nothing reads the local: the value is not kept, its computation still runs.
            let mut text = String::with_capacity(l.len());
            let mut at = 0;
            for (s0, e, _, rhs) in &spans {
                text.push_str(&l[at..*s0]);
                if !constant(rhs) {
                    text.push_str("(void) (");
                    text.push_str(rhs);
                    text.push_str(");");
                }
                at = *e;
            }
            text.push_str(&l[at..]);
            if !text.trim().is_empty() {
                out.push_str(text.trim_end());
                if !last {
                    out.push('\n');
                }
            }
            continue;
        }
        out.push_str(l);
        if !last {
            out.push('\n');
        }
    }
    out
}

/// The written part of a unit (everything after the runtime) with every function body tidied
/// ([`tidy`]) — the program's functions, their twins and dispatchers, generator resumes and the
/// render functions alike.  A function is a line at column 0 that ends in `) {` and the next
/// line that is `}` alone; anything else (a table, a type) is passed over as it is.
pub(crate) fn tidy_unit(written: &str) -> String {
    let lines: Vec<&str> = written.split('\n').collect();
    // The lines of each function, and the stretches between them, in the order they stand.
    let mut parts: Vec<(bool, &[&str])> = Vec::new();
    let (mut i, mut from) = (0, 0);
    while i < lines.len() {
        let l = lines[i];
        let signature = !l.starts_with(char::is_whitespace)
            && l.ends_with(") {")
            && l.contains('(')
            && !l.starts_with('#');
        if signature && let Some(end) = (i + 1..lines.len()).find(|&k| lines[k] == "}") {
            parts.push((false, &lines[from..i]));
            parts.push((true, &lines[i..end]));
            (i, from) = (end, end);
            continue;
        }
        i += 1;
    }
    parts.push((false, &lines[from..]));
    // Enough parts at a time to be worth a thread's while.
    let runs: Vec<&[(bool, &[&str])]> = parts.chunks(256).collect();
    let mut out = super::units::in_order(&runs, |run| {
        let mut out = String::new();
        for (function, lines) in *run {
            if *function {
                out.push_str(&tidy_function(lines[0], &lines[1..]));
                continue;
            }
            for l in *lines {
                out.push_str(l);
                out.push('\n');
            }
        }
        out
    })
    .concat();
    // Every line but the last ends in a line break.
    out.pop();
    out
}

/// The function with signature line `l` and the lines `body`, up to its closing brace.
fn tidy_function(l: &str, body: &[&str]) -> String {
    let open = l.find('(').unwrap_or(0);
    let close = l.rfind(')').unwrap_or(l.len());
    let params: Vec<String> = l[open + 1..close]
        .split(", ")
        .filter(|p| *p != "void" && !p.is_empty() && !p.contains('('))
        .map(str::to_string)
        .collect();
    let tidied = tidy(&params, &format!("{}\n", body.join("\n")));
    let (sig, tidied) = ref_params_copied(l, open, close, &params, tidied);
    format!("{sig}\n{tidied}")
}

/// `@FR-R-RefParam`: every `loft_ref` parameter the body names taken as `<name>__in` and copied
/// into the local `<name>` by `LOFT_REF_IN` as the body's first statement — field by field under
/// gcc, which then keeps `rec` and `pos` apart instead of reloading them with one load across the
/// two spilled halves of the argument (loft_rt.h, at `LOFT_REF_IN`).  The body is unchanged.
/// Switch `LOFT_NO_REF_PARAM_COPY`.
fn ref_params_copied(
    sig: &str,
    open: usize,
    close: usize,
    params: &[String],
    body: String,
) -> (String, String) {
    if crate::env_once!(std::env::var("LOFT_NO_REF_PARAM_COPY").is_ok_and(|v| v != "0")) {
        return (sig.to_string(), body);
    }
    let counts = identifier_counts(&body);
    let copied: Vec<&str> = params
        .iter()
        .filter_map(|p| p.strip_prefix("loft_ref "))
        .filter(|n| is_ident(n) && counts.get(n).is_some_and(|c| *c > 0))
        .collect();
    if copied.is_empty() {
        return (sig.to_string(), body);
    }
    let list: Vec<String> = sig[open + 1..close]
        .split(", ")
        .map(|p| match p.strip_prefix("loft_ref ") {
            Some(n) if copied.contains(&n) => format!("loft_ref {n}__in"),
            _ => p.to_string(),
        })
        .collect();
    let sig = format!("{}{}{}", &sig[..=open], list.join(", "), &sig[close..]);
    let mut head = String::new();
    for n in &copied {
        let _ = writeln!(head, "    LOFT_REF_IN({n});");
    }
    // @no-decline: every by-value `loft_ref` parameter the body names is copied in; one it does
    //   not name has nothing to copy and is no site
    crate::rewrite_census::fired("R-RefParam", copied.len());
    (sig, head + &body)
}

/// The name a column-0 line defines or declares: a function (`static T name(…) {` or its
/// prototype `…);`, a body always inlined into its wrapper spelled `LOFT_HOT_INLINE T name(…)`),
/// or a one-line table (`static const T name[…] = …;`).
fn defined_name(l: &str) -> Option<(&str, bool)> {
    if !l.starts_with("static ") && !l.starts_with("LOFT_HOT_INLINE ") {
        return None;
    }
    if let Some(open) = l.find('(')
        && (l.ends_with(") {") || l.ends_with(");"))
    {
        let name = l[..open].rsplit([' ', '*']).next()?;
        return is_ident(name).then_some((name, l.ends_with(") {")));
    }
    if l.starts_with("static const ") && l.ends_with(';') {
        // `static const T name[…] = …;` or `static const T name = …;`
        let head = l.split_once(" = ")?.0;
        let head = head.split_once('[').map_or(head, |(h, _)| h);
        let name = head.rsplit([' ', '*']).next()?;
        return is_ident(name).then_some((name, false));
    }
    None
}

/// The finished program (`main` included) without the written functions and one-line tables
/// nothing names: a twin the writer declined, a default function no constructor calls, a
/// default image or key table no code reads.  Only the part after `runtime_end` is touched;
/// the whole text is what names them.  Repeated until nothing changes, since a function dropped
/// may have been its callee's last caller.
pub(crate) fn drop_unnamed(program: &str, runtime_end: &str) -> String {
    drop_unnamed_keeping(program, runtime_end, &std::collections::HashSet::new())
}

/// [`drop_unnamed`], keeping the functions named in `keep` whether or not anything here names
/// them: a per-file build's unit is called by files this build does not see (@PLN249 B10a).
pub(crate) fn drop_unnamed_keeping(
    program: &str,
    runtime_end: &str,
    keep: &std::collections::HashSet<String>,
) -> String {
    let Some(at) = program.find(runtime_end).map(|a| a + runtime_end.len()) else {
        return program.to_string();
    };
    let (runtime, written) = program.split_at(at);
    let mut lines: Vec<&str> = written.split('\n').collect();
    // The program is read once; what a round drops is taken off the counts.
    let mut counts = identifier_counts(program);
    // How many lines of the program define or declare each name: those are no use of it.
    let mut decls: HashMap<&str, usize> = HashMap::default();
    for l in program.split('\n') {
        if let Some((name, _)) = defined_name(l) {
            *decls.entry(name).or_insert(0) += 1;
        }
    }
    // A function's mentions inside its own body (it calls itself) are no use of it either.
    let own_mentions = |name: &str, body: &[&str]| {
        if body.iter().any(|l| l.contains(name)) {
            identifier_counts(&body.join("\n"))
                .get(name)
                .copied()
                .unwrap_or(0)
        } else {
            0
        }
    };
    let mut own: HashMap<&str, usize> = HashMap::default();
    let mut k = 0;
    while k < lines.len() {
        if let Some((name, true)) = defined_name(lines[k])
            && let Some(end) = (k + 1..lines.len()).find(|&e| lines[e] == "}")
        {
            *own.entry(name).or_insert(0) += own_mentions(name, &lines[k + 1..end]);
            k = end + 1;
            continue;
        }
        k += 1;
    }
    for _ in 0..8 {
        let of = |m: &HashMap<&str, usize>, name: &str| m.get(name).copied().unwrap_or(0);
        let unused = |name: &str| {
            name != "main"
                && !keep.contains(name)
                && of(&counts, name) <= of(&decls, name) + of(&own, name)
        };
        let mut kept: Vec<&str> = Vec::with_capacity(lines.len());
        let mut dropped: Vec<std::ops::RangeInclusive<usize>> = Vec::new();
        let mut i = 0;
        while i < lines.len() {
            match defined_name(lines[i]) {
                Some((name, body)) if unused(name) => {
                    let end = if body {
                        (i + 1..lines.len()).find(|&k| lines[k] == "}").unwrap_or(i)
                    } else {
                        i
                    };
                    // The blank line the function was written after goes with it.
                    if body && kept.len() > 1 && kept.last().is_some_and(|l| l.is_empty()) {
                        kept.pop();
                    }
                    dropped.push(i..=end);
                    i = end + 1;
                }
                _ => {
                    kept.push(lines[i]);
                    i += 1;
                }
            }
        }
        let Some(last) = dropped.last() else {
            break;
        };
        // The text still ends with the line break before what was dropped.
        if last.end() + 1 == lines.len() {
            kept.push("");
        }
        for gone in dropped {
            let gone = &lines[gone];
            for (name, n) in identifier_counts(&gone.join("\n")) {
                if let Some(c) = counts.get_mut(name) {
                    *c -= n;
                }
            }
            for l in gone {
                if let Some((name, _)) = defined_name(l) {
                    decls.entry(name).and_modify(|d| *d -= 1);
                }
            }
            if let Some((name, true)) = defined_name(gone[0]) {
                let mentions = own_mentions(name, &gone[1..]);
                own.entry(name).and_modify(|o| *o -= mentions);
            }
        }
        lines = kept;
    }
    format!("{runtime}{}", lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::tidy;

    #[test]
    fn an_unused_label_and_local_go_and_a_used_one_stays() {
        let body = "    loft_ref v1___retbuf = { 0xFFFF, 0, 0, 0 };\n    int64_t v0_a = LOFT_NULL;\n    \
                    for (;;) {\n        v0_a = 3;\n        if (v0_a > 2) goto brk_1;\n    cont_1:;\n    }\n    \
                    brk_1:;\n    return v0_a;\n";
        let t = tidy(&[], body);
        assert!(!t.contains("v1___retbuf"), "{t}");
        assert!(!t.contains("cont_1"), "{t}");
        assert!(t.contains("brk_1:;") && t.contains("int64_t v0_a"), "{t}");
    }

    #[test]
    fn a_write_only_local_keeps_its_effect() {
        let body = "    int64_t v2__discard_1 = LOFT_NULL;\n    v2__discard_1 = n_f(3);\n    v2__discard_1 = 4;\n";
        let t = tidy(&[], body);
        assert_eq!(t, "    (void) (n_f(3));\n");
    }

    #[test]
    fn an_initializer_with_an_effect_is_kept() {
        let body = "    loft_text v1_s = loft_text_from(n_g());\n    return 0;\n";
        assert_eq!(tidy(&[], body), body);
    }

    #[test]
    fn a_name_in_a_string_or_comment_is_no_use() {
        let body = "    int64_t v0_x = 0;\n    /* v0_x */ n_p(\"v0_x\");\n";
        assert_eq!(tidy(&[], body), "    /* v0_x */ n_p(\"v0_x\");\n");
    }

    #[test]
    fn a_function_and_a_table_nothing_names_are_dropped() {
        let p = "RT\n/*end*/\nstatic const uint8_t loft_dflt4[2] = { 0, 0 };\n\
                 static const loft_rtype loft_rnone = { \"\", 1 };\n\
                 static int n_r(int k);\nstatic int n_r(int k) {\n    return k ? n_r(k - 1) : 0;\n}\n\
                 static int n_a(void);\nstatic int n_b(void);\n\
                 static int n_a(void) {\n    return n_b();\n}\nstatic int n_b(void) {\n    return 1;\n}\n\
                 static int n_c(void) {\n    return 2;\n}\nint main(void) {\n    return n_c();\n}\n";
        let t = super::drop_unnamed(p, "/*end*/\n");
        assert!(
            !t.contains("loft_dflt4") && !t.contains("n_a") && !t.contains("n_b"),
            "{t}"
        );
        assert!(
            t.contains("static int n_c(void) {") && t.contains("int main"),
            "{t}"
        );
    }

    #[test]
    fn a_parameter_only_assigned_keeps_its_effect() {
        let t = tidy(
            &["int64_t v0_b".into()],
            "    v0_b = n_f(1);\n    return 0;\n",
        );
        assert_eq!(t, "    (void) v0_b;\n    (void) (n_f(1));\n    return 0;\n");
    }

    #[test]
    fn a_pointer_local_nothing_reads_goes() {
        let body = "    lt_103 * v2___ref_p2_1 = 0;\n    uint8_t *loft_pa0_0 = 0;\n    v2___ref_p2_1 = 0;\n    return 1;\n";
        assert_eq!(tidy(&[], body), "    return 1;\n");
    }

    #[test]
    fn a_write_only_local_in_a_compound_line_keeps_its_effect() {
        let body = "    int64_t v4_r = LOFT_NULL;\n    if (n > 0) { uint64_t u = n_t(); v4_r = u > 1 ? 2 : 3; }\n    return 0;\n";
        let t = tidy(&[], body);
        assert_eq!(
            t,
            "    if (n > 0) { uint64_t u = n_t(); (void) (u > 1 ? 2 : 3); }\n    return 0;\n"
        );
    }

    #[test]
    fn a_line_of_two_declarations_is_left_alone() {
        let body =
            "    int64_t ia1 = LOFT_NULL; int ia1_set = 0;\n    if (!ia1_set) { ia1_set = 1; }\n";
        assert_eq!(tidy(&[], body), body);
    }

    #[test]
    fn an_unused_parameter_is_marked() {
        let t = tidy(
            &["loft_ref v0_t".into(), "loft_vh hi0".into()],
            "    return v0_t;\n",
        );
        assert_eq!(t, "    (void) hi0;\n    return v0_t;\n");
    }
}
