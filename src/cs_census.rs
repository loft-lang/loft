// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @F16 — Functions & declarations: where a function departs from the coding standard.

//! The coding standard's census (@PLN244 `coding-standard-build.md` step 1): every place a later
//! step of the standard will warn about, counted before any warning exists, so each warning's
//! cleaning is sized from the compiler's own facts and not from a text scan.
//!
//! `LOFT_CS_CENSUS=1` turns it on.  The parser records a site where it already knows the fact (a
//! loop's head, a routine's length, a dropped statement value, a parameter's write facts); the
//! call cycles and the function-typed declarations are read off the finished definitions.  The
//! report runs once, after the scope pass: one `cs\t<kind>\t<file>:<line>\t<routine>\t<detail>`
//! line per site on stderr, in source order.  An observer only: it changes no answer, and with
//! the switch off nothing is recorded.  The standard library is not counted (it is not code a
//! program's author writes), nor is a definition the compiler wrote.
//!
//! The kinds, and the step that warns of each:
//! - `recursive` — a routine on a call cycle, direct or mutual (step 4); `calls-fn-value` — a
//!   routine that calls through a function value, which may call anything (steps 4 and 7).
//! - `while`, `while-true`, `for-open-range`, `for-iterator`, `for-generator` — a loop with no
//!   end of its own (step 3); `for-grown` — a `for` over a collection its body adds to, itself
//!   or through a call (the scope pass's disturbance fact), detail `marked` when it says what
//!   ends it.
//! - `long` — a routine over 100 lines (step 2).
//! - `no-const` — a record or collection parameter the routine never writes, hands to no
//!   writing callee and returns no place of, without `const` (step 5).
//! - `dropped` — a statement that drops the value of a call (step 6).
//! - `fn-param`, `fn-field` — a parameter or a field of function type (step 7).

use crate::data::{Data, DefType, Type, Value};

/// One counted place.
#[derive(Clone, Debug)]
pub struct Site {
    pub kind: &'static str,
    pub file: String,
    pub line: u32,
    pub routine: String,
    pub detail: String,
}

/// Whether the census is on (`LOFT_CS_CENSUS`).
#[must_use]
pub fn on() -> bool {
    crate::env_once!(std::env::var_os("LOFT_CS_CENSUS").is_some())
}

/// The line count past which a routine is `long` (CS-4, `@FR-F-Long`).
pub const LONG_ROUTINE: u32 = 100;

/// The first loft that reads the deviation markers (`#long`, `@FR-F-Mark`).
pub const MARKERS_SINCE: &str = "2026.12.20261212";

/// Whether the coding standard's warnings reach the author of `file` (`@FR-F-Long`,
/// `@FR-F-Unread`): a file in no package, or in one whose `loft.toml` declares no floor, runs
/// on the loft that states the standard; a package with a floor is held to it once that floor
/// is [`MARKERS_SINCE`] or later.  A library on an older floor could not write `#long` without
/// breaking every user of that floor, and a new gate never fails a library over code it did
/// not touch: it meets the standard when it moves its floor.
#[must_use]
pub fn package_meets_standard(file: &str) -> bool {
    let Some(dir) = std::path::Path::new(file).parent() else {
        return true;
    };
    let Some(root) = crate::resolution_scope::project_root_from(dir) else {
        return true;
    };
    let manifest = root.join("loft.toml");
    match crate::manifest::read_manifest(&manifest.to_string_lossy()).and_then(|m| m.loft_version) {
        Some(floor) if !floor.trim().is_empty() => {
            crate::manifest::floor_reaches(&floor, MARKERS_SINCE)
        }
        _ => true,
    }
}

/// Whether a call whose result a statement drops is warned (`dropped-result`, `@FR-F-Unread`):
/// `LOFT_NO_DROPPED_RESULT=1` switches it off.
#[must_use]
pub fn dropped_result_warned() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_DROPPED_RESULT").is_none())
}

/// Whether a loop with no end of its own and no marker is warned (`loop-without-end`,
/// `@FR-F-Ends`): `LOFT_NO_LOOP_WITHOUT_END=1` switches it off.
#[must_use]
pub fn loop_without_end_warned() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_LOOP_WITHOUT_END").is_none())
}

/// Whether a routine's length is warned (`@FR-F-Long`): `LOFT_NO_LONG_ROUTINE=1` switches
/// `long-routine` and `stale-long-mark` off.
#[must_use]
pub fn long_routine_warned() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_LONG_ROUTINE").is_none())
}

/// Whether definition `d` is counted: a function or record a program's author wrote, outside the
/// standard library.
fn counted(data: &Data, d: u32) -> bool {
    let def = data.def(d);
    !def.is_stdlib()
        && !def.name.starts_with("__")
        && !def.is_compiler_written_fn()
        && !def.position.file.is_empty()
}

/// Record a site found by the parser, when the census is on and `d` is counted.
pub fn note(data: &mut Data, kind: &'static str, d: u32, line: u32, detail: String) {
    if !on() || d == u32::MAX || !counted(data, d) {
        return;
    }
    let def = data.def(d);
    let site = Site {
        kind,
        file: def.position.file.to_string(),
        line,
        routine: def.original_name().clone(),
        detail,
    };
    data.cs_sites.push(site);
}

/// The calls a body makes: user routines by number, and whether it calls a function value.
/// Every `Value` variant that holds code is walked by `Value::walk`; a call is a `Call` of a
/// function definition, and a call through a value is a `CallRef`.
fn calls_of(data: &Data, code: &Value) -> (Vec<u32>, bool) {
    let mut out = Vec::new();
    let mut by_value = false;
    code.walk(&mut |v| match v {
        Value::Call(c, _) if matches!(data.def_type(*c), DefType::Function) => out.push(*c),
        Value::CallRef(..) => by_value = true,
        _ => {}
    });
    out.sort_unstable();
    out.dedup();
    (out, by_value)
}

/// The routines on a call cycle: Tarjan's strongly connected components over the counted
/// routines, a component of two or more, or one that calls itself.
fn on_cycle(graph: &[(u32, Vec<u32>)]) -> Vec<u32> {
    let index_of: std::collections::HashMap<u32, usize> = graph
        .iter()
        .enumerate()
        .map(|(i, (d, _))| (*d, i))
        .collect();
    let n = graph.len();
    let mut index = vec![usize::MAX; n];
    let mut low = vec![0usize; n];
    let mut on_stack = vec![false; n];
    let mut stack: Vec<usize> = Vec::new();
    let mut next = 0usize;
    let mut result = Vec::new();
    // Iterative: a deep call chain in a program must not overflow the compiler's own stack.
    for root in 0..n {
        if index[root] != usize::MAX {
            continue;
        }
        let mut work: Vec<(usize, usize)> = vec![(root, 0)];
        while let Some(&mut (v, ref mut edge)) = work.last_mut() {
            if *edge == 0 && index[v] == usize::MAX {
                index[v] = next;
                low[v] = next;
                next += 1;
                stack.push(v);
                on_stack[v] = true;
            }
            let callees = &graph[v].1;
            if *edge < callees.len() {
                let callee = callees[*edge];
                *edge += 1;
                if let Some(&w) = index_of.get(&callee) {
                    if index[w] == usize::MAX {
                        work.push((w, 0));
                    } else if on_stack[w] {
                        low[v] = low[v].min(index[w]);
                    }
                }
                continue;
            }
            work.pop();
            if let Some(&(parent, _)) = work.last() {
                low[parent] = low[parent].min(low[v]);
            }
            if low[v] == index[v] {
                let mut component = Vec::new();
                while let Some(w) = stack.pop() {
                    on_stack[w] = false;
                    component.push(w);
                    if w == v {
                        break;
                    }
                }
                let self_call = graph[v].1.contains(&graph[v].0);
                if component.len() > 1 || self_call {
                    result.extend(component.iter().map(|&w| graph[w].0));
                }
            }
        }
    }
    result
}

fn type_text(data: &Data, tp: &Type) -> String {
    data.type_name_str(tp)
}

/// The report for a program the compiler refused: the scope pass, where [`report`] runs, is not
/// reached after an error, so the census reports what pass 2 read instead.  `default`: the
/// standard library's own parse, never reported.
pub fn report_refused(data: &Data, default: bool, level: crate::diagnostics::Level) {
    if !default
        && matches!(
            level,
            crate::diagnostics::Level::Error | crate::diagnostics::Level::Fatal
        )
    {
        report(data);
    }
}

/// Print the census to stderr when `LOFT_CS_CENSUS` is set; a no-op otherwise.
pub fn report(data: &Data) {
    if !on() {
        return;
    }
    let mut sites = data.cs_sites.clone();
    let mut graph: Vec<(u32, Vec<u32>)> = Vec::new();
    let mut files: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for d in 0..data.definitions() {
        if !counted(data, d) {
            continue;
        }
        files.insert(data.def(d).position.file.to_string());
        let def = data.def(d);
        let def_body = data.body(d);
        let line = def.position.line;
        let site = |kind: &'static str, detail: String| Site {
            kind,
            file: def.position.file.to_string(),
            line,
            routine: def.original_name().clone(),
            detail,
        };
        match def.def_type {
            DefType::Function => {
                let (callees, by_value) = calls_of(data, def_body.code());
                if by_value {
                    sites.push(site("calls-fn-value", String::new()));
                }
                graph.push((d, callees));
                for a in &def.attributes {
                    if matches!(a.typedef.base(), Type::Function(..)) {
                        sites.push(site(
                            "fn-param",
                            format!("{}: {}", a.name, type_text(data, &a.typedef)),
                        ));
                    }
                }
            }
            DefType::Struct => {
                for a in &def.attributes {
                    if matches!(a.typedef.base(), Type::Function(..)) {
                        sites.push(site(
                            "fn-field",
                            format!("{}: {}", a.name, type_text(data, &a.typedef)),
                        ));
                    }
                }
            }
            _ => {}
        }
    }
    for d in on_cycle(&graph) {
        let def = data.def(d);
        let marked = def
            .marks
            .iter()
            .any(|m| matches!(m, crate::data::RoutineMark::Recursive { .. }));
        sites.push(Site {
            kind: "recursive",
            file: def.position.file.to_string(),
            line: def.position.line,
            routine: def.original_name().clone(),
            detail: if marked {
                "marked".to_string()
            } else {
                String::new()
            },
        });
    }
    // The scope pass runs for the standard library's own builds too, where nothing is counted.
    if files.is_empty() {
        return;
    }
    // One spelling per file: a package reached through `../` is the same file as reached
    // directly, and the run that merges several compiles keys on the path.
    let canonical =
        |f: &str| crate::file_access::canonical(f).map_or_else(|| f.to_string(), |p| p.native());
    for f in &files {
        eprintln!("cs-file\t{}", canonical(f));
    }
    for s in &mut sites {
        s.file = canonical(&s.file);
    }
    // A pass that runs twice notes a site twice, with the same detail; two parameters of one
    // routine share its line and differ in theirs.
    sites.sort_by(|a, b| {
        (&a.file, a.line, a.kind, &a.detail).cmp(&(&b.file, b.line, b.kind, &b.detail))
    });
    sites.dedup_by(|a, b| {
        a.kind == b.kind && a.file == b.file && a.line == b.line && a.detail == b.detail
    });
    let mut tally: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
    for s in &sites {
        *tally.entry(s.kind).or_default() += 1;
        eprintln!(
            "cs\t{}\t{}:{}\t{}\t{}",
            s.kind, s.file, s.line, s.routine, s.detail
        );
    }
    let totals: Vec<String> = tally.iter().map(|(k, n)| format!("{k}={n}")).collect();
    eprintln!("cs-total\t{}", totals.join(" "));
}
