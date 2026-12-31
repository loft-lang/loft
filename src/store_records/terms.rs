// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@PLN237` H5 — a finding in the program's terms.  The records and the graphs judge the
//! lowered function, so their findings name its temps (`__ref_p2_1`, `__ncc_1`, `___clos_1`)
//! and its ops (`OpFreeRef(__lift_1)`).  A reader knows the source: the locals, the calls,
//! the literals and the lines.  [`Terms`] describes each temp of one function by what it
//! stands for there, and [`Terms::say`] rewrites a finding's text with those descriptions and
//! plain words for the ops.  `LOFT_STORE_EXPLAIN_ALL=1` keeps the lowering's own text.

use crate::data::{Data, Value};
use std::collections::BTreeMap;

/// The lowering's own text is wanted (`LOFT_STORE_EXPLAIN_ALL`): no rewriting.
pub(super) fn raw() -> bool {
    crate::env_once!(std::env::var_os("LOFT_STORE_EXPLAIN_ALL").is_some())
}

/// What each temp of one function stands for, per line it is bound at.
pub(super) struct Terms {
    temps: BTreeMap<String, Vec<(u32, String)>>,
}

/// Note that temp `v` stands for `phrase` from `line` on.
fn add(
    temps: &mut BTreeMap<String, Vec<(u32, String)>>,
    vars: &crate::variables::Function,
    v: u16,
    line: u32,
    phrase: String,
) {
    if v < vars.count() && !is_source(vars, v) {
        temps
            .entry(vars.name(v).to_string())
            .or_default()
            .push((line, phrase));
    }
}

/// A local the source wrote (a compiler temp is generated, and a loop's helpers carry `#`).
fn is_source(vars: &crate::variables::Function, v: u16) -> bool {
    v < vars.count() && !vars.is_compiler_generated(v) && !vars.name(v).contains('#')
}

impl Terms {
    /// Describe the temps of function `d_nr` from its body.
    pub(super) fn of(data: &Data, d_nr: u32) -> Terms {
        let def = data.def(d_nr);
        let def_body = data.body(d_nr);
        let vars = &def_body.variables;
        let mut temps: BTreeMap<String, Vec<(u32, String)>> = BTreeMap::new();
        // An owner witness stands for its local; a buffer for the source local whose type
        // depends on it (`v` for `__vdb_1`).
        for t in 0..vars.count() {
            if is_source(vars, t) {
                continue;
            }
            if let Some(x) = vars.label(t).strip_prefix("__own_") {
                add(&mut temps, vars, t, 0, format!("`{x}`"));
                continue;
            }
            if let Some(s) =
                (0..vars.count()).find(|&s| is_source(vars, s) && vars.tp(s).depend().contains(&t))
            {
                add(&mut temps, vars, t, 0, format!("`{}`", vars.name(s)));
            }
        }
        let mut line = def.position.line;
        // A temp's store made in place (`OpDatabase(t, …)`), and where each temp first
        // appears: the descriptions of last resort.
        let mut made: BTreeMap<u16, u32> = BTreeMap::new();
        let mut seen: BTreeMap<u16, u32> = BTreeMap::new();
        def_body.code.walk(&mut |n| match n {
            Value::Line(l) => line = *l,
            Value::Var(t) => {
                seen.entry(*t).or_insert(line);
            }
            Value::Call(d, a) if data.def(*d).name() == "OpDatabase" => {
                if let Some(Value::Var(t)) = a.first().map(Value::unspan) {
                    made.entry(*t).or_insert(line);
                }
            }
            Value::Set(t, val) if !is_source(vars, *t) => {
                if let Some(p) = Self::describe(data, vars, *t, val, 0) {
                    add(&mut temps, vars, *t, line, p);
                }
            }
            // A closure record bound to a source fn-ref is that fn-ref's closure.
            Value::Set(g, val) if is_source(vars, *g) => {
                if let Value::Block(bl) = val.unspan()
                    && bl.name.starts_with("fn_ref_with_closure")
                    && let Some(c) = bl.operators.iter().find_map(|o| match o.unspan() {
                        Value::Call(d, a) if data.def(*d).name() == "OpDatabase" => {
                            match a.first().map(Value::unspan) {
                                Some(Value::Var(c)) => Some(*c),
                                _ => None,
                            }
                        }
                        _ => None,
                    })
                {
                    add(
                        &mut temps,
                        vars,
                        c,
                        line,
                        format!("`{}`'s closure", vars.name(*g)),
                    );
                }
            }
            // A literal built in its work reference: the block ends in it.
            Value::Block(bl) if bl.name == "Object" => {
                if let Some(Value::Var(t)) = bl.operators.last().map(Value::unspan) {
                    let tp = vars.tp(*t).source_name(data);
                    add(
                        &mut temps,
                        vars,
                        *t,
                        line,
                        format!("the `{tp} {{…}}` literal at line {line}"),
                    );
                }
            }
            _ => {}
        });
        // Where no bind said what a temp is: its own name, the store made in it, or where it
        // first appears — never the temp's name.
        for t in 0..vars.count() {
            let name = vars.name(t);
            if is_source(vars, t) || temps.contains_key(name) {
                continue;
            }
            let phrase = if name.contains("ret_tail") || name.contains("ret_join") {
                "the returned value".to_string()
            } else if let Some(l) = made.get(&t) {
                let tp = vars.tp(t).source_name(data);
                if tp.starts_with("__closure") {
                    format!("a closure built at line {l}")
                } else {
                    format!("the `{tp}` built at line {l}")
                }
            } else if let Some(l) = seen.get(&t) {
                format!("a value made at line {l}")
            } else {
                continue;
            };
            add(&mut temps, vars, t, 0, phrase);
        }
        for list in temps.values_mut() {
            list.sort_by_key(|(l, _)| *l);
        }
        Terms { temps }
    }

    /// What the value `val` bound to temp `t` is, in the source's terms.
    fn describe(
        data: &Data,
        vars: &crate::variables::Function,
        t: u16,
        val: &Value,
        depth: u8,
    ) -> Option<String> {
        let name = vars.name(t);
        if name.contains("ret_tail") || name.contains("ret_join") {
            return Some("the returned value".to_string());
        }
        match val.unspan() {
            Value::Var(y) if is_source(vars, *y) => Some(format!("`{}`", vars.name(*y))),
            Value::Call(d, args) => {
                let f = data.def(*d).name();
                if f == "OpCoroutineNext" {
                    let of = match args.first().map(Value::unspan) {
                        Some(Value::Var(i)) if is_source(vars, *i) => {
                            format!(" of `{}`", vars.name(*i))
                        }
                        _ => String::new(),
                    };
                    return Some(format!("the next item{of}"));
                }
                if let Some(user) = f.strip_prefix("n_") {
                    return Some(format!("`{user}(…)`'s answer"));
                }
                if crate::use_analysis::is_projection_op(data, *d) {
                    let mut root = args.first()?;
                    while let Value::Call(p, a) = root.unspan()
                        && crate::use_analysis::is_projection_op(data, *p)
                    {
                        root = a.first()?;
                    }
                    if let Value::Var(r) = root.unspan()
                        && is_source(vars, *r)
                    {
                        return Some(format!("a part of `{}`", vars.name(*r)));
                    }
                }
                None
            }
            // A `??` (`ncc`): its subject's value, or the fallback.
            Value::Block(bl) if bl.name == "ncc" && depth < 3 => {
                let subject = match bl.operators.first().map(Value::unspan) {
                    Some(Value::Set(n, v)) => Self::describe(data, vars, *n, v, depth + 1),
                    _ => None,
                }?;
                Some(format!("{subject} or its fallback"))
            }
            Value::Block(bl) if depth < 3 => bl
                .operators
                .last()
                .and_then(|l| Self::describe(data, vars, t, l, depth + 1)),
            Value::Insert(ops) if depth < 3 => ops
                .last()
                .and_then(|l| Self::describe(data, vars, t, l, depth + 1)),
            _ => None,
        }
    }

    /// The description of temp `name` at `line`: its bind nearest before the line, or its
    /// first.
    fn phrase(&self, name: &str, line: u32) -> Option<&str> {
        let list = self.temps.get(name)?;
        list.iter()
            .rev()
            .find(|(l, _)| *l <= line)
            .or_else(|| list.first())
            .map(|(_, p)| p.as_str())
    }

    /// `text`, a finding at `line`, in the source's terms: the ops in words, each temp by what
    /// it stands for.
    pub(super) fn say(&self, text: &str, line: u32) -> String {
        if raw() {
            return text.to_string();
        }
        let mut s = text.to_string();
        for (from, to) in [
            (
                "is freed by OpFreeRefIfDistinct",
                "is freed by a guarded free",
            ),
            ("is freed by OpFreeRef", "is freed"),
            ("is freed by the displaced free", "is freed by its rebind"),
            ("OpFreeRef releases it", "a free releases it"),
            ("by the stashed free)", "by a rebind)"),
            ("the displaced free of ", "the rebind of "),
            ("the stashed free of ", "the rebind of "),
            ("the cascade of ", "the release of the captures of "),
        ] {
            s = s.replace(from, to);
        }
        // `OpX(name)` and `the <how> free(name)` call forms, with or without backticks.
        for (op, words) in [
            ("`OpFreeRef(", "freeing `"),
            ("OpFreeRefIfDistinct(", "the guarded free of `"),
            ("OpFreeRef(", "freeing `"),
            ("the displaced free(", "the rebind of `"),
            ("the stashed free(", "the rebind of `"),
            ("the re-mint OpDatabase(", "making `"),
            (
                "the write-back through its `&` argument(",
                "the call writing back `",
            ),
        ] {
            s = Self::call_forms(&s, op, words);
        }
        // `OpGetField` on `x` — a read through an op.
        s = Self::op_reads(&s);
        Self::one_holder_each(&self.rename(&s, line))
    }

    /// A holder list (`held by a, b`) names each holder once: a buffer and the local it is
    /// read through are one name in the source.
    fn one_holder_each(s: &str) -> String {
        let Some(i) = s.find("held by ") else {
            return s.to_string();
        };
        let (head, list) = s.split_at(i + "held by ".len());
        let mut seen: Vec<&str> = Vec::new();
        for h in list.split(", ") {
            if !seen.contains(&h) {
                seen.push(h);
            }
        }
        format!("{head}{}", seen.join(", "))
    }

    /// Each `op(name)` in `s` as `words name\``: the name stays backticked, so `rename` finds it.
    fn call_forms(s: &str, op: &str, words: &str) -> String {
        let mut out = String::new();
        let mut rest = s;
        while let Some(i) = rest.find(op) {
            out.push_str(&rest[..i]);
            let after = &rest[i + op.len()..];
            let Some(close) = after.find(')') else {
                out.push_str(&rest[i..]);
                return out;
            };
            out.push_str(words);
            out.push_str(&after[..close]);
            out.push('`');
            // The closing backtick of a backticked op form is the one just written.
            let tail = &after[close + 1..];
            rest = if op.starts_with('`') {
                tail.strip_prefix('`').unwrap_or(tail)
            } else {
                tail
            };
        }
        out.push_str(rest);
        out
    }

    /// "`OpGetText` on `x`" as "a read of `x`".
    fn op_reads(s: &str) -> String {
        let mut out = String::new();
        let mut rest = s;
        while let Some(i) = rest.find("`Op") {
            let after = &rest[i + 1..];
            match after.find("` on ") {
                Some(e) if after[..e].chars().all(char::is_alphanumeric) => {
                    out.push_str(&rest[..i]);
                    out.push_str("a read of ");
                    rest = &after[e + "` on ".len()..];
                }
                _ => {
                    out.push_str(&rest[..=i]);
                    rest = after;
                }
            }
        }
        out.push_str(rest);
        out
    }

    /// Each backticked temp in `s` by its description at `line`.
    fn rename(&self, s: &str, line: u32) -> String {
        let mut out = String::new();
        let mut rest = s;
        while let Some(i) = rest.find('`') {
            let after = &rest[i + 1..];
            let Some(e) = after.find('`') else {
                break;
            };
            let name = &after[..e];
            out.push_str(&rest[..i]);
            if let Some(p) = self.phrase(name, line) {
                out.push_str(p);
            } else {
                out.push('`');
                out.push_str(name);
                out.push('`');
            }
            rest = &after[e + 1..];
        }
        out.push_str(rest);
        out
    }
}
