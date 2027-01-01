// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I68 — Native generators: one written C unit cut into the units of a split build
//! @PLN229 B1 — one written unit cut into the units of a split build.
//!
//! The writer writes the unit it always writes, with each function's body marked with the file
//! it is declared in (`SPLIT_FN`) and the start of what no file owns marked (`SPLIT_SHARED`).
//! This cuts it: every unit starts with the runtime's hot part, then the head items its own code
//! names — the types, tables, constants and macros, followed through what each of those names —
//! and then the prototypes its own functions call, so a unit's text changes only with what it
//! uses.  One shared unit carries what no file owns (the dispatchers, the drop cascades, the
//! generated twins, the tables, `main`) and every file gets a unit with its own functions.
//!
//! A function defined in one unit and named from another (or from the head) needs external
//! linkage, so it loses its `static` / `inline` / `LOFT_HOT_INLINE`, at its definition and at
//! its prototype.  Every other function keeps its storage: the C compiler inlines it and drops
//! what nothing calls, as in the one-unit build.  The runtime keeps its own: every unit carries
//! the runtime's hot part (`split_runtime`; the cold part is one unit of its own, the split
//! build's exception to `@C169`), and its state is declared once through `LOFT_STATE` — the shared unit is
//! compiled with `LOFT_SPLIT_OWN`, every other with `LOFT_SPLIT_USE`.  A file-scope variable a
//! body moved out (a work-text slot) keeps its `static`: it belongs to its function's unit.

use super::{SPLIT_COPY, SPLIT_FN, SPLIT_FN_END, SPLIT_PLACED, SPLIT_SHARED, SPLIT_UNIT};
use crate::fxhash::FxHashSet;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;

/// The storage words a function the units define drops (`static`, `inline`, the hot-helper
/// macro, which is `static inline` with a hint).
const STORAGE: [&str; 3] = ["static ", "inline ", "LOFT_HOT_INLINE "];

/// `line` without the leading storage words of [`STORAGE`].
fn without_storage(line: &str) -> &str {
    let mut rest = line;
    loop {
        match STORAGE.iter().find(|w| rest.starts_with(**w)) {
            Some(w) => rest = &rest[w.len()..],
            None => return rest,
        }
    }
}

/// The name a column-0 function line declares or defines, when it is one: the identifier before
/// the first `(`, with nothing that assigns before it (a variable's initializer is no function).
fn function_name(line: &str) -> Option<&str> {
    if line.starts_with([' ', '\t', '#', '/', '}', '{']) || line.is_empty() {
        return None;
    }
    let paren = line.find('(')?;
    // `T (*name)(…)` is a variable holding a function, not a function
    if line[paren + 1..].starts_with('*') {
        return None;
    }
    let head = &line[..paren];
    if head.contains('=') || head.contains('"') {
        return None;
    }
    let name = head
        .trim_end()
        .rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .next()?;
    (!name.is_empty() && !name.starts_with(|c: char| c.is_ascii_digit())).then_some(name)
}

/// Is `line` the head of a definition (`… f(…) {`) rather than a prototype (`… f(…);`)?
fn is_definition(line: &str) -> bool {
    line.trim_end().ends_with('{')
}

/// `text` with every column-0 line naming a function of `defined` written without storage: a
/// definition head everywhere, a prototype only where `prototypes` says so.
fn give_linkage(text: &str, defined: &HashSet<String>, prototypes: bool) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let bare = without_storage(line);
        let rewrite = bare.len() != line.len()
            && function_name(bare).is_some_and(|n| defined.contains(n))
            && (is_definition(bare) || (prototypes && bare.trim_end().ends_with(';')));
        out.push_str(if rewrite { bare } else { line });
    }
    out
}

/// The runtime cut in two (@C169's split-build exception): every unit carries the HOT runtime —
/// its types, its macros and its inline-hinted functions whole — and one unit, compiled once,
/// carries the COLD functions, the plain `static` ones.  At the check tier gcc inlines a plain
/// `static` function only where it is called once, so a unit loses almost nothing by calling it
/// instead; the inline-hinted helpers (store access, references, the frame) stay where the
/// generated code can inline them.
///
/// Returns `(hot, cold, callbacks)`: `hot` is `runtime` with each cold function a prototype,
/// `cold` is `runtime` with each cold function defined with external linkage, and `callbacks`
/// the functions the runtime declares and the program defines (`loft_init`): the cold unit calls
/// them, so they are declared external in both halves and the program's definition is too.  A function head is one
/// column-0 line ending in `{` and its body ends at the next column-0 `}`; a definition the writer
/// spells otherwise keeps its `static` in every unit, which costs time, never correctness.
fn split_runtime(runtime: &str) -> (String, String, HashSet<String>) {
    let lines: Vec<&str> = runtime.split_inclusive('\n').collect();
    // A `static` function that is not inline-hinted.  Its return type may start with `const` or
    // `struct` (`static const loft_tdesc *loft_parse_types(loft_cx *cx);`, a callback): a table
    // or a variable is told apart by `function_name`, which finds no function in it.
    let plain = |line: &str| -> Option<String> {
        let rest = line.strip_prefix("static ")?;
        if rest.starts_with(|c: char| c.is_ascii_uppercase()) || rest.starts_with("inline ") {
            return None;
        }
        function_name(rest).map(str::to_string)
    };
    let mut cold_names: HashSet<String> = HashSet::new();
    let mut defined: FxHashSet<&str> = FxHashSet::default();
    for line in &lines {
        // a definition of any form: a body opened on its line (`{` at its end, or a whole body
        // on one line) — everything but a prototype
        if !line.trim_end().ends_with(';')
            && let Some(n) = function_name(without_storage(line))
        {
            defined.insert(n);
        }
        if is_definition(line)
            && let Some(n) = plain(line)
        {
            cold_names.insert(n);
        }
    }
    let callbacks: HashSet<String> = lines
        .iter()
        .filter(|l| !is_definition(l) && l.trim_end().ends_with(';'))
        .filter_map(|l| plain(l))
        .filter(|n| !defined.contains(n.as_str()))
        .collect();
    let mut hot = String::with_capacity(runtime.len());
    let mut cold = String::with_capacity(runtime.len());
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let name = plain(line).filter(|n| cold_names.contains(n) || callbacks.contains(n));
        match name {
            Some(_) if is_definition(line) => {
                let bare = &line["static ".len()..];
                let head = bare.trim_end().trim_end_matches('{').trim_end();
                hot.push_str(head);
                hot.push_str(";\n");
                cold.push_str(bare);
                i += 1;
                while i < lines.len() {
                    cold.push_str(lines[i]);
                    let end = lines[i].starts_with('}');
                    i += 1;
                    if end {
                        break;
                    }
                }
                continue;
            }
            Some(_) if line.trim_end().ends_with(';') => {
                // its prototype: external, as its definition now is
                hot.push_str(&line["static ".len()..]);
                cold.push_str(&line["static ".len()..]);
            }
            _ => {
                hot.push_str(line);
                cold.push_str(line);
            }
        }
        i += 1;
    }
    (hot, cold, callbacks)
}

/// Every identifier `text`'s code holds — a token of letters, digits and `_` not starting with a
/// digit, outside string and character literals and comments.  A name only a literal or a comment
/// mentions is no use of it, and taking it would make a unit's text depend on the program's other
/// files: the copy of a function the program calls elsewhere, named in a string here, would come
/// along in the whole build's cut and not in the file built alone (@PLN249 B10c).
fn identifiers(text: &str) -> FxHashSet<&str> {
    let b = text.as_bytes();
    let mut out = FxHashSet::default();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i = text[i + 2..].find("*/").map_or(b.len(), |e| i + 2 + e + 2);
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                i = text[i..].find('\n').map_or(b.len(), |e| i + e);
            }
            q @ (b'"' | b'\'') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            c if c.is_ascii_alphanumeric() || c == b'_' => {
                let start = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
                if !b[start].is_ascii_digit() {
                    out.insert(&text[start..i]);
                }
            }
            _ => i += 1,
        }
    }
    out
}

/// One top-level item of the head after the runtime: a declaration, a definition, a macro.
struct Item {
    text: String,
    /// The names it declares; an item that declares none a unit can name is in every unit.
    defines: Vec<String>,
    /// In every unit: a preprocessor group or line other than a `#define`, or an item whose names
    /// could not be read.
    always: bool,
}

/// The change in brace depth over `line`, outside string and character literals and comments;
/// `comment` carries an open `/* … */` from one line to the next.
fn brace_delta(line: &str, comment: &mut bool) -> i32 {
    let b = line.as_bytes();
    let (mut d, mut i) = (0, 0);
    while i < b.len() {
        if *comment {
            if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                *comment = false;
                i += 1;
            }
        } else {
            match b[i] {
                b'/' if b.get(i + 1) == Some(&b'*') => {
                    *comment = true;
                    i += 1;
                }
                b'/' if b.get(i + 1) == Some(&b'/') => return d,
                q @ (b'"' | b'\'') => {
                    i += 1;
                    while i < b.len() && b[i] != q {
                        if b[i] == b'\\' {
                            i += 1;
                        }
                        i += 1;
                    }
                }
                b'{' => d += 1,
                b'}' => d -= 1,
                _ => {}
            }
        }
        i += 1;
    }
    d
}

/// Is the file-scope variable `decl` (its line after `static `) a constant, which every unit may
/// hold a copy of?  Only when the object itself is `const`: `const int n`, `const char *const p`,
/// or a table (`const char *names[]`, whose rows nothing assigns).  `const loft_tdesc *p` is a
/// MUTABLE pointer to constant data: assigned at start (`loft_init`) in one unit, it would stay
/// null in every other.
fn is_constant(decl: &str) -> bool {
    let head = decl.split(['=', ';']).next().unwrap_or_default();
    if head.contains('[') {
        return head.trim_start().starts_with("const ");
    }
    match head.rfind('*') {
        Some(star) => head[star + 1..].trim_start().starts_with("const "),
        None => head.split_whitespace().any(|w| w == "const"),
    }
}

/// The names declaration `text` declares: a function's name, a variable's, a type's (its
/// `typedef` name and its tag), a macro's, and every name inside an `enum`'s braces (its
/// constants — and possibly more, which only puts the item in more units).
fn declared_names(text: &str) -> Vec<String> {
    let first = text.lines().next().unwrap_or_default();
    if let Some(rest) = first.strip_prefix("#define ") {
        let name: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        return if name.is_empty() {
            Vec::new()
        } else {
            vec![name]
        };
    }
    let bare = without_storage(first);
    if let Some(n) = function_name(bare) {
        return vec![n.to_string()];
    }
    let ident = |t: &str| -> Option<String> {
        let n = t
            .trim_end()
            .rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .next()?;
        (!n.is_empty() && !n.starts_with(|c: char| c.is_ascii_digit())).then(|| n.to_string())
    };
    let mut names = Vec::new();
    // the tag of a `struct` / `union` / `enum`, with or without `typedef`
    let words: Vec<&str> = text.split_whitespace().take(4).collect();
    if let Some(k) = words
        .iter()
        .position(|w| matches!(*w, "struct" | "union" | "enum"))
        && let Some(tag) = words
            .get(k + 1)
            .and_then(|w| ident(w.trim_end_matches(['{', ';'])))
    {
        names.push(tag);
    }
    let open = text.find('{');
    let close = text.rfind('}');
    if let (Some(o), Some(c)) = (open, close)
        && text[..o].split_whitespace().any(|w| w == "enum")
    {
        names.extend(identifiers(&text[o + 1..c]).into_iter().map(str::to_string));
    }
    // the declarator: after a closing brace (`} Name;`), else before the first `=`, `[` or `;`
    let tail = match (open, close) {
        (Some(o), Some(c)) if !text[..o].contains('=') => &text[c + 1..],
        _ => text,
    };
    let decl = tail.split(['=', '[', ';']).next().unwrap_or_default();
    let decl = match decl.find("(*") {
        Some(p) => decl[p + 2..].split(')').next().unwrap_or_default(),
        None => decl,
    };
    if let Some(n) = ident(decl)
        && !matches!(n.as_str(), "struct" | "union" | "enum")
    {
        names.push(n);
    }
    names
}

/// `text` — the head after the runtime — cut into its top-level items, in order.  A comment or a
/// blank line goes with the item after it.
fn head_items(text: &str) -> Vec<Item> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut items = Vec::new();
    let mut pending = String::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let t = line.trim();
        if t.is_empty() || t.starts_with("//") || (t.starts_with("/*") && t.ends_with("*/")) {
            pending.push_str(line);
            i += 1;
            continue;
        }
        let mut item = std::mem::take(&mut pending);
        if line.starts_with('#') {
            let mut always = !line.starts_with("#define ");
            if line.starts_with("#if") {
                // a conditional group, whole: whatever it declares, every unit has it
                let mut nest = 0;
                while i < lines.len() {
                    let l = lines[i];
                    item.push_str(l);
                    if l.starts_with("#if") {
                        nest += 1;
                    } else if l.starts_with("#endif") {
                        nest -= 1;
                    }
                    i += 1;
                    if nest == 0 {
                        break;
                    }
                }
                always = true;
            } else {
                // a line, and its continuations
                while i < lines.len() {
                    item.push_str(lines[i]);
                    i += 1;
                    if !lines[i - 1].trim_end().ends_with('\\') {
                        break;
                    }
                }
            }
            let defines = if always {
                Vec::new()
            } else {
                declared_names(&item)
            };
            let always = always || defines.is_empty();
            items.push(Item {
                text: item,
                defines,
                always,
            });
            continue;
        }
        // a declaration: up to the `;` or the `}` that closes it at depth 0
        let (mut depth, mut comment) = (0, false);
        let start = item.len();
        while i < lines.len() {
            let l = lines[i];
            item.push_str(l);
            depth += brace_delta(l, &mut comment);
            i += 1;
            let end = l.trim_end();
            if depth <= 0 && !comment && (end.ends_with(';') || end.ends_with('}')) {
                break;
            }
        }
        let defines = declared_names(&item[start..]);
        let always = defines.is_empty();
        items.push(Item {
            text: item,
            defines,
            always,
        });
    }
    if !pending.is_empty() {
        items.push(Item {
            text: pending,
            defines: Vec::new(),
            always: true,
        });
    }
    items
}

/// The head a unit carries: every item it names, and every item those name, in the head's
/// order.  `names` are the identifiers of the unit's own text; `own` marks the unit that defines
/// the program's state, which carries every `LOFT_STATE` item whatever it names.  An item missed
/// here is a compile error in the unit, never a different program: C declares nothing implicitly.
///
/// The program's type table is the owning unit's alone, with external linkage: another unit
/// that names it declares it (`extern`, no length), so a type added or changed reaches the units
/// that use that type, not every unit that makes a record.  Its address stays a constant, which
/// a static table of another unit (an image's sidecar, a query plan) is initialised with.
///
/// `uses` are the identifiers of each item's text, read once for all units.
fn unit_head<'a>(
    items: &'a [Item],
    uses: &[FxHashSet<&'a str>],
    names: FxHashSet<&'a str>,
    own: bool,
) -> String {
    let mut want = names;
    let mut take = vec![false; items.len()];
    let table = |item: &Item| item.defines.iter().any(|d| TABLE.contains(&d.as_str()));
    loop {
        let mut grew = false;
        for (k, item) in items.iter().enumerate() {
            if !own && (table(item) || sidecar(item)) {
                continue;
            }
            let state = own && item.text.lines().any(|l| l.starts_with("LOFT_STATE "));
            // The owning unit defines every sidecar, whoever names it: its users are the units.
            let owned = own && sidecar(item);
            if !take[k]
                && (item.always
                    || state
                    || owned
                    || item.defines.iter().any(|d| want.contains(d.as_str())))
            {
                take[k] = true;
                grew = true;
                want.extend(&uses[k]);
            }
        }
        if !grew {
            break;
        }
    }
    let mut head = String::new();
    for (item, _) in items.iter().zip(&take).filter(|(_, t)| **t) {
        if own && (table(item) || sidecar(item)) {
            head.push_str(&table_linkage(&item.text, false));
        } else {
            head.push_str(&item.text);
        }
    }
    if !own && TABLE.iter().any(|t| want.contains(*t)) {
        let declared: String = items
            .iter()
            .filter(|i| table(i))
            .map(|i| table_linkage(&i.text, true))
            .collect();
        head.insert_str(0, &declared);
    }
    if !own {
        let declared: String = items
            .iter()
            .filter(|i| sidecar(i) && i.defines.iter().any(|d| want.contains(d.as_str())))
            .map(|i| table_linkage(&i.text, true))
            .collect();
        head.insert_str(0, &declared);
    }
    head
}

/// A store image's sidecar named by its type (`Cx::table_suffix`): its text holds type
/// numbers, which only the unit that owns the type table may write, so that unit defines it
/// and every other declares it (@PLN249 B10a).
fn sidecar(item: &Item) -> bool {
    item.defines.iter().any(|d| d.starts_with("loft_sidecar__"))
}

/// The names of the program's type table (`Cx::type_table`), which one unit of a split build
/// defines and every other declares.
const TABLE: [&str; 2] = ["loft_types", "loft_ntypes"];

/// A type-table item with external linkage: the definition without its `static`, or (`declare`)
/// only its declaration, `extern` and without the array's length.
fn table_linkage(text: &str, declare: bool) -> String {
    let mut out = String::new();
    for line in text.split_inclusive('\n') {
        let Some(rest) = line.strip_prefix("static const ") else {
            if !declare {
                out.push_str(line);
            }
            continue;
        };
        if !declare {
            out.push_str("const ");
            out.push_str(rest);
            continue;
        }
        let decl = rest.split(" = ").next().unwrap_or(rest).trim_end();
        let decl = match (decl.find('['), decl.rfind(']')) {
            (Some(o), Some(c)) if o < c => format!("{}[]", &decl[..o]),
            _ => decl.to_string(),
        };
        let _ = writeln!(out, "extern const {decl};");
    }
    out
}

/// Opens each copy a unit holds (@PLN249 B10c), followed by the name of the function it defines:
/// the driver reads them to check that every unit's copy of a function is the same text.
pub const COPY_MARK: &str = "/*@LOFT_COPY ";

/// One function no file owns, as the writer wrote it (`SPLIT_COPY`): the functions its text
/// defines, and the text.
struct Copy {
    defines: Vec<String>,
    text: String,
}

/// The functions `text` defines: each column-0 definition head's name.
fn defined_names(text: &str) -> Vec<String> {
    text.lines()
        .map(without_storage)
        .filter(|l| is_definition(l))
        .filter_map(function_name)
        .map(str::to_string)
        .collect()
}

/// The copies `body` reaches, and those they reach in turn, in the order the writer wrote them,
/// each opened by [`COPY_MARK`].  A copy keeps its storage: each unit's is its own, and the C
/// compiler inlines it and drops what nothing calls.
fn copies_for(body: &str, copies: &[Copy], by_name: &HashMap<&str, usize>) -> String {
    let mut taken = vec![false; copies.len()];
    let mut todo: Vec<String> = identifiers(body).into_iter().map(str::to_string).collect();
    while let Some(n) = todo.pop() {
        if let Some(&i) = by_name.get(n.as_str())
            && !taken[i]
        {
            taken[i] = true;
            todo.extend(identifiers(&copies[i].text).into_iter().map(str::to_string));
        }
    }
    let mut out = String::new();
    for (copy, _) in copies.iter().zip(&taken).filter(|(_, t)| **t) {
        let name = copy.defines.first().map_or("", String::as_str);
        let _ = writeln!(out, "{COPY_MARK}{name}*/");
        out.push_str(&copy.text);
    }
    out
}

/// `text` — the parts the bodies wrote beside themselves (a body's cold arms, its closures, a
/// callee's work twin) — with each function no mark gives a file made a copy ([`SPLIT_COPY`]),
/// for a per-file build (@PLN249).  A unit that build stores is used again by builds that do
/// not write its bodies, and so not their parts either: each unit carries its own copy of every
/// part it names.  A function already marked keeps its mark; a definition inside a
/// preprocessor conditional stays with the one that opened it.
#[must_use]
pub fn parts_as_copies(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + text.len() / 8);
    let mut cursor = text;
    let stretch = |out: &mut String, part: &str| {
        let mut chunk = String::new();
        let mut depth = 0usize;
        let flush = |out: &mut String, chunk: &mut String| {
            if chunk.trim().is_empty() {
                out.push_str(chunk);
            } else {
                let _ = write!(out, "\n{SPLIT_FN}{SPLIT_COPY}*/\n{chunk}{SPLIT_FN_END}\n");
            }
            chunk.clear();
        };
        for line in part.split_inclusive('\n') {
            let bare = without_storage(line);
            if depth == 0 && is_definition(bare) && function_name(bare).is_some() {
                // The lines directly above the head that lead into it (a `#define` its body
                // uses, a comment) go with it.
                let mut lead = chunk.len();
                for l in chunk.split_inclusive('\n').rev() {
                    if !(l.starts_with("#define") || l.starts_with("/*") || l.starts_with("//")) {
                        break;
                    }
                    lead -= l.len();
                }
                let next = chunk.split_off(lead);
                flush(out, &mut chunk);
                chunk = next;
            }
            if line.starts_with("#if") {
                depth += 1;
            } else if line.starts_with("#endif") {
                depth = depth.saturating_sub(1);
            }
            chunk.push_str(line);
        }
        flush(out, &mut chunk);
    };
    while let Some(open) = cursor.find(SPLIT_FN) {
        stretch(&mut out, &cursor[..open]);
        let marked = &cursor[open..];
        let end = marked
            .find(SPLIT_FN_END)
            .map_or(marked.len(), |e| e + SPLIT_FN_END.len());
        out.push_str(&marked[..end]);
        cursor = &marked[end..];
    }
    stretch(&mut out, cursor);
    out
}

/// `rest` — the unit past its `SPLIT_SHARED` mark — cut into what no file owns, each file's
/// functions and the copies (`SPLIT_COPY`), in the order the writer wrote them.
fn by_file(rest: &str) -> (String, BTreeMap<String, String>, Vec<Copy>) {
    let mut shared = String::new();
    let mut files: BTreeMap<String, String> = BTreeMap::new();
    let mut copies: Vec<Copy> = Vec::new();
    let mut cursor = rest;
    while let Some(open) = cursor.find(SPLIT_FN) {
        // The newlines around a mark are no one's: kept, the shared unit's text (and so its
        // object's key) would change with how many functions the files wrote.
        let gap = &cursor[..open];
        if !gap.trim().is_empty() {
            shared.push_str(gap);
        }
        let after = &cursor[open + SPLIT_FN.len()..];
        let Some(name_end) = after.find("*/") else {
            break;
        };
        let file = after[..name_end].to_string();
        let body_start = &after[name_end + 2..];
        let Some(close) = body_start.find(SPLIT_FN_END) else {
            break;
        };
        let text = &body_start[..close];
        if file == SPLIT_COPY {
            copies.push(Copy {
                defines: defined_names(text),
                text: text.to_string(),
            });
        } else if !text.trim().is_empty() {
            // A mark `tidy` emptied (a function nothing names) leaves no blank line behind:
            // which functions a build wrote and dropped follows the files it parsed (@PLN253).
            files.entry(file).or_default().push_str(text);
        }
        cursor = &body_start[close + SPLIT_FN_END.len()..];
    }
    shared.push_str(cursor);
    (shared, files, copies)
}

/// The bodies of `files` divided over `n` units of about one size, the largest file first, each to
/// the unit that has the least.  The C compiler's memory follows the size of its unit, and it still
/// inlines between the files of one.
fn in_parts(files: BTreeMap<String, String>, n: usize) -> BTreeMap<String, String> {
    let mut largest: Vec<(String, String)> = files.into_iter().collect();
    largest.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(&b.0)));
    let mut parts = vec![String::new(); n];
    for (_, body) in largest {
        if let Some(least) = parts.iter_mut().min_by_key(|p| p.len()) {
            least.push_str(&body);
        }
    }
    let filled = parts.into_iter().filter(|p| !p.is_empty());
    filled
        .enumerate()
        .map(|(i, body)| (format!("part {i:03}"), body))
        .collect()
}

/// The unit each function of `bodies` is defined in, and the first line of its definition.  A
/// function placed from its header (`SPLIT_PLACED`) is its file's unit's, as in the build that
/// wrote that file.
fn definers(bodies: &[&String]) -> (HashMap<String, usize>, HashMap<String, String>) {
    let mut definer: HashMap<String, usize> = HashMap::new();
    let mut heads: HashMap<String, String> = HashMap::new();
    for (u, text) in bodies.iter().enumerate() {
        for line in text.lines() {
            if let Some(proto) = line.strip_prefix(SPLIT_PLACED)
                && let Some(n) = function_name(without_storage(proto))
            {
                definer.insert(n.to_string(), u);
                heads
                    .entry(n.to_string())
                    .or_insert_with(|| proto.trim_end().trim_end_matches(';').to_string());
                continue;
            }
            let bare = without_storage(line);
            if is_definition(bare)
                && let Some(n) = function_name(bare)
            {
                definer.insert(n.to_string(), u);
                heads
                    .entry(n.to_string())
                    .or_insert_with(|| line.to_string());
            }
        }
    }
    (definer, heads)
}

/// `kept` (the head past the runtime) without the definitions of `callbacks`, each replaced by its
/// prototype, and those definitions apart: the shared unit's.
fn take_callbacks(kept: &str, callbacks: &HashSet<String>) -> (String, String) {
    let mut called_back = String::new();
    let mut rest_of_head = String::with_capacity(kept.len());
    let mut lines = kept.split_inclusive('\n');
    while let Some(line) = lines.next() {
        let bare = without_storage(line);
        let named = function_name(bare).is_some_and(|n| callbacks.contains(n));
        // The head keeps the callback's prototype, unconditionally: the runtime's own may sit in
        // a conditional group this build leaves out (`loft_text_lower` under `LOFT_PATH_FOLD`),
        // where the one-unit build was declared by this definition.
        if named && !is_definition(bare) && !bare.trim_end().ends_with(';') {
            // a whole definition on its line
            if let Some(end) = bare.find(") {") {
                rest_of_head.push_str(&bare[..=end]);
                rest_of_head.push_str(";\n");
            }
            called_back.push_str(bare);
        } else if named && is_definition(bare) {
            rest_of_head.push_str(bare.trim_end().trim_end_matches('{').trim_end());
            rest_of_head.push_str(";\n");
            called_back.push_str(bare);
            for body in lines.by_ref() {
                called_back.push_str(body);
                if body.starts_with('}') {
                    break;
                }
            }
        } else {
            rest_of_head.push_str(line);
        }
    }
    (rest_of_head, called_back)
}

/// The mutable `static` variables of `hot` (the runtime every unit carries) and `kept` (the
/// head past it): each would be a copy per unit.
fn unshared_statics(hot: &str, kept: &str) -> Vec<String> {
    let mut unshared: Vec<String> = Vec::new();
    for line in hot.lines().chain(kept.lines()) {
        if let Some(rest) = line.strip_prefix("static ")
            && !rest.starts_with("inline ")
            && function_name(rest).is_none()
            && !is_constant(rest)
            && let Some(name) = rest
                .split(['=', '[', ';'])
                .next()
                .and_then(|d| d.trim_end().rsplit([' ', '*']).next())
        {
            unshared.push(name.to_string());
        }
    }
    unshared
}

/// The functions that need external linkage: those named outside the unit that defines them —
/// from another unit (`bodies`), from the head (`head_names`), or by the cold runtime
/// (`callbacks`).
fn exported_fns(
    bodies: &[&String],
    definer: &HashMap<String, usize>,
    head_names: &FxHashSet<&str>,
    callbacks: &HashSet<String>,
) -> HashSet<String> {
    let mut exported: HashSet<String> = HashSet::new();
    for (u, text) in bodies.iter().enumerate() {
        for n in identifiers(text) {
            if definer.get(n).is_some_and(|&home| home != u) {
                exported.insert(n.to_string());
            }
        }
    }
    exported.extend(
        definer
            .keys()
            .filter(|n| head_names.contains(n.as_str()) || callbacks.contains(n.as_str()))
            .cloned(),
    );
    exported
}

/// The written `unit` as the units of a split build, each starting with a
/// `SPLIT_UNIT <name>*/` line: the shared unit first, then one per file in a fixed order.
/// `runtime_end` closes the runtime in the head: nothing before it is rewritten.  A unit with no
/// `SPLIT_SHARED` mark is returned as it is.  The build calls [`into_units_exporting`].
#[cfg(test)]
pub(crate) fn into_units(unit: &str, runtime_end: &str) -> String {
    into_units_exporting(unit, runtime_end, &HashSet::new(), None)
}

/// The prototypes of the units' functions, by name, taken out of the head `past_runtime`, and
/// what remains of it: each unit gets the prototypes its body names, so a unit's text changes
/// only with what it calls.  One the head's own code names (a table naming a function) is put
/// back by the caller, for every unit.
fn take_prototypes<V>(
    past_runtime: &str,
    definer: &HashMap<String, V>,
) -> (Vec<(String, String)>, String) {
    let mut moved: Vec<(String, String)> = Vec::new();
    let mut kept = String::with_capacity(past_runtime.len());
    for line in past_runtime.split_inclusive('\n') {
        let bare = without_storage(line);
        let proto = !is_definition(bare)
            && bare.trim_end().ends_with(';')
            && function_name(bare).is_some_and(|n| definer.contains_key(n));
        if proto {
            moved.push((
                function_name(bare).unwrap_or_default().to_string(),
                line.to_string(),
            ));
        } else {
            kept.push_str(line);
        }
    }
    (moved, kept)
}

/// The directive lines of `head` taken out of it, in order: the link inputs a `[c]` shim or a
/// `#c` library gives the program, which the driver reads from the program's C
/// (`c_driver::link_inputs`, `/* shim-archive: */`, `/* shim-source: */`, `/* bound: */`),
/// and the comment that heads each library's lines.  Left in the head, that comment rode with
/// whichever item followed it, into whichever unit wanted the item — another unit in a build
/// that reaches other files (@PLN249 B8).
fn take_directives(head: &mut String) -> String {
    const DIRECTIVES: [&str; 6] = [
        "/* link: ",
        "/* shim-archive: ",
        "/* shim-source: ",
        "/* bound: ",
        "/* `[c] shim` of package ",
        "/* `#c` library ",
    ];
    let mut taken = String::new();
    let mut rest = String::with_capacity(head.len());
    for line in head.split_inclusive('\n') {
        if DIRECTIVES.iter().any(|d| line.starts_with(d)) {
            taken.push_str(line);
        } else {
            rest.push_str(line);
        }
    }
    *head = rest;
    taken
}

/// `make` of each of `items`, in their order, made on up to four threads: work on the finished
/// text, a function's or a unit's, which reads nothing another item's makes.
pub(super) fn in_order<T: Sync, F: Fn(&T) -> String + Sync>(items: &[T], make: F) -> Vec<String> {
    let width = if cfg!(target_family = "wasm") {
        1
    } else {
        std::thread::available_parallelism().map_or(1, |n| n.get().min(4))
    };
    if width == 1 || items.len() < 2 {
        return items.iter().map(make).collect();
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut texts: Vec<(usize, String)> = std::thread::scope(|s| {
        let workers: Vec<_> = (0..width.min(items.len()))
            .map(|_| {
                s.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let k = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(item) = items.get(k) else {
                            return mine;
                        };
                        mine.push((k, make(item)));
                    }
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().unwrap_or_else(|p| std::panic::resume_unwind(p)))
            .collect()
    });
    texts.sort_by_key(|(k, _)| *k);
    texts.into_iter().map(|(_, text)| text).collect()
}

/// The prototypes of the `exported` functions that no line of `moved` declares, by name: a
/// function another unit names that the head declares nowhere (a helper the writer defined
/// before its callers, as the function-value calls are) is declared from its definition.
fn undeclared(
    exported: &HashSet<String>,
    moved: &[(String, String)],
    heads: &HashMap<String, String>,
) -> Vec<(String, String)> {
    let declared: HashSet<&str> = moved.iter().map(|(n, _)| n.as_str()).collect();
    let mut out: Vec<(String, String)> = exported
        .iter()
        .filter(|n| !declared.contains(n.as_str()))
        .filter_map(|n| {
            let def = heads.get(n)?;
            let proto = format!("{};\n", def.trim_end().trim_end_matches('{').trim_end());
            Some((n.clone(), proto))
        })
        .collect();
    out.sort();
    out
}

/// [`into_units`], with the functions named in `called_elsewhere` given external linkage
/// whether or not another unit here names them: a per-file build's unit is called from units
/// other builds write (@PLN249 B10a).  With `parts` the files share that many units ([`in_parts`]).
pub(crate) fn into_units_exporting(
    unit: &str,
    runtime_end: &str,
    called_elsewhere: &HashSet<String>,
    parts: Option<usize>,
) -> String {
    let Some(at) = unit.find(SPLIT_SHARED) else {
        return unit.to_string();
    };
    crate::timeout::checkpoint_phase("codegen-c/units");
    let head = &unit[..at];
    let rest = &unit[at + SPLIT_SHARED.len()..];
    let (shared, mut files, copies) = by_file(rest);
    if let Some(n) = parts {
        files = in_parts(files, n);
    }
    // The functions each unit defines, and which unit that is.  A copy is no unit's: each unit
    // that reaches it holds its own (@PLN249 B10c).
    let bodies: Vec<&String> = std::iter::once(&shared).chain(files.values()).collect();
    let (definer, heads) = definers(&bodies);
    let by_name: HashMap<&str, usize> = copies
        .iter()
        .enumerate()
        .flat_map(|(i, c)| c.defines.iter().map(move |n| (n.as_str(), i)))
        .collect();
    let with_copies: Vec<String> = bodies
        .iter()
        .map(|b| format!("{b}{}", copies_for(b, &copies, &by_name)))
        .collect();
    let runtime_at = head.find(runtime_end).map_or(0, |a| a + runtime_end.len());
    let (hot, cold, callbacks) = split_runtime(&head[..runtime_at]);
    let (mut moved, kept) = take_prototypes(&head[runtime_at..], &definer);
    // A callback the head defines (`loft_init`) is called by the cold runtime: its definition is
    // the shared unit's, with external linkage, and every other unit gets its prototype.
    let (mut kept, called_back) = take_callbacks(&kept, &callbacks);
    // The lines the driver reads its link inputs from are no item a unit names: the shared unit
    // carries them, once, whatever item follows them in the head.
    let directives = take_directives(&mut kept);
    // A variable the head declares `static` is a copy in every unit: one unit's write is not
    // another's read.  Program state is declared through `LOFT_STATE` (one definition, `extern`
    // elsewhere); a mutable `static` left in the head stops the build here, loudly, rather than
    // leaving each unit its own copy.
    let unshared = unshared_statics(&hot, &kept);
    if let Some(name) = unshared.first() {
        let _ = writeln!(
            kept,
            "#error \"a split build cannot share the static variable `{name}`: declare it through LOFT_STATE\""
        );
    }
    let head_names = identifiers(&kept);
    // A function needs external linkage only when something outside its own unit names it: the
    // head, or another unit.  Every other keeps its storage, so the C compiler still inlines it
    // and drops what nothing calls, as in the one-unit build.
    let held_refs: Vec<&String> = with_copies.iter().collect();
    let mut exported = exported_fns(&held_refs, &definer, &head_names, &callbacks);
    exported.extend(
        called_elsewhere
            .iter()
            .filter(|n| definer.contains_key(n.as_str()))
            .cloned(),
    );
    moved.extend(undeclared(&exported, &moved, &heads));
    let mut stay = String::new();
    moved.retain(|(n, line)| {
        let named = head_names.contains(n.as_str());
        if named {
            stay.push_str(line);
        }
        !named
    });
    let moved: Vec<(String, String)> = moved
        .into_iter()
        .map(|(n, line)| {
            let line = give_linkage(&line, &exported, true);
            (n, line)
        })
        .collect();
    // Past the runtime, each unit carries only the head items it names (`unit_head`): a type, a
    // table or a constant changes the units that use it, not every unit.
    let items = head_items(&format!("{}{kept}", give_linkage(&stay, &exported, true)));
    let uses: Vec<FxHashSet<&str>> = items.iter().map(|i| identifiers(&i.text)).collect();
    let unit = |name: &str, body: &str, own: bool| {
        let body = give_linkage(body, &exported, false);
        // In name order: the order the writer declared them follows definition numbers, which
        // change with every other file of the program (@PLN249 B8).
        let names = identifiers(&body);
        let mut called: Vec<&(String, String)> = moved
            .iter()
            .filter(|(n, _)| names.contains(n.as_str()))
            .collect();
        called.sort_by(|a, b| a.0.cmp(&b.0));
        let protos: String = called.iter().map(|(_, line)| line.as_str()).collect();
        let mut wanted = names;
        wanted.extend(identifiers(&protos));
        let head = unit_head(&items, &uses, wanted, own);
        let mut out =
            String::with_capacity(hot.len() + head.len() + protos.len() + body.len() + 256);
        out.push_str(SPLIT_UNIT);
        out.push_str(name);
        out.push_str("*/\n");
        out.push_str(&hot);
        if own {
            out.push_str(&directives);
        }
        out.push_str(&head);
        out.push_str(&protos);
        out.push_str(&body);
        out
    };
    // A file's unit is named by its file, so a build that reaches fewer files (one placed from
    // headers, @PLN249 B8) names the units it shares with a whole build alike.
    let files: Vec<(&String, &String)> = files.keys().zip(&with_copies[1..]).collect();
    let mut out = unit("shared", &format!("{called_back}{}", with_copies[0]), true);
    for text in in_order(&files, |(file, body)| {
        unit(&format!("file {file}"), body, false)
    }) {
        out.push_str(&text);
    }
    // The cold runtime, alone: it names nothing the program wrote.
    out.push_str(SPLIT_UNIT);
    out.push_str("runtime*/\n");
    out.push_str(&cold);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// @PLN249 — every part a body wrote beside itself becomes a copy of its own; a function
    /// the writer marked keeps its mark, and a conditional stays one copy.
    #[test]
    fn a_bodys_parts_are_copies_each_unit_carries() {
        let text = format!(
            "\nstatic void p_cold0(loft_cx *cx) {{\n  f();\n}}\n\nstatic inline void q__wr(void) {{\n}}\n\
             {SPLIT_FN}one.loft*/\nvoid wrap(void) {{\n}}\n{SPLIT_FN_END}\n\
             #if X\nstatic void r(void) {{\n}}\n#else\nstatic void r(void) {{\n}}\n#endif\n\
             #define S 1\nstatic void s(void) {{\n  S;\n}}\n#undef S\n"
        );
        let out = parts_as_copies(&text);
        let (shared, files, copies) = by_file(&out);
        assert!(
            shared.trim().is_empty(),
            "nothing is left to the shared unit: {shared:?}"
        );
        assert_eq!(
            files.get("one.loft").map(String::as_str),
            Some("\nvoid wrap(void) {\n}\n")
        );
        let defines: Vec<Vec<String>> = copies.iter().map(|c| c.defines.clone()).collect();
        assert_eq!(
            defines,
            [vec!["p_cold0"], vec!["q__wr"], vec!["r", "r"], vec!["s"]]
        );
        assert!(
            copies[3].text.starts_with("\n#define S 1\n"),
            "a `#define` above a head goes with it: {:?}",
            copies[3].text
        );
    }

    #[test]
    fn a_function_line_names_its_function_and_a_variable_none() {
        assert_eq!(function_name("int64_t n_f(int64_t v0_a) {"), Some("n_f"));
        assert_eq!(function_name("loft_text *n_g(void);"), Some("n_g"));
        assert_eq!(
            function_name("loft_text loft_wp_n_f_2 = { 0, 0, 0 };"),
            None
        );
        assert_eq!(function_name("    if (x) {"), None);
    }

    /// `(@PLN249)` — the driver reads a library's link inputs from the program's C: the
    /// directive lines reach the linked units once, in the shared unit, whatever item follows
    /// them in the head, and so does the comment that heads them.  Here the typedef after them
    /// is named by no unit and is dropped.
    /// @falsified-at 8857f4eb03: no unit carries the `/* link: */` line.  At 3a5877f104 with the
    /// comment left in the head: it rode with the dropped typedef, and no unit carried it.
    #[test]
    fn the_link_directives_stay_with_the_shared_unit() {
        let directives = "/* `[c] shim` of package p, 1 sources */\n/* shim-archive: /p/libx.a */\n/* link: /p/libx.a */\n/* shim-source: /p/x.c */\n/* bound: libx.dylib */\n";
        let unit = format!(
            "RT\nEND\n{directives}typedef struct lt_9 lt_9;\nstatic int64_t n_a(void);\n{SPLIT_SHARED}int main(void) {{ return n_a(); }}\n{SPLIT_FN}one.loft*/\nstatic int64_t n_a(void) {{\n  return 1;\n}}\n{SPLIT_FN_END}\n"
        );
        let units = into_units(&unit, "END\n");
        assert!(
            !units.contains("lt_9"),
            "the unnamed typedef is dropped: {units}"
        );
        let parts: Vec<&str> = units.split(SPLIT_UNIT).filter(|p| !p.is_empty()).collect();
        for line in [
            "/* `[c] shim` of package p, 1 sources */",
            "/* link: /p/libx.a */",
            "/* shim-archive: /p/libx.a */",
            "/* shim-source: /p/x.c */",
            "/* bound: libx.dylib */",
        ] {
            assert_eq!(units.matches(line).count(), 1, "{line} once: {units}");
            assert!(
                parts[0].starts_with("shared*/") && parts[0].contains(line),
                "{line} in the shared unit: {units}"
            );
        }
    }

    /// Four files over two units: the largest alone, the three others together, and no unit
    /// where there are more units than files.
    #[test]
    fn files_share_the_units_of_a_shipped_build_by_size() {
        let files = || {
            [("a", 2), ("b", 9), ("c", 3), ("d", 2)]
                .into_iter()
                .map(|(f, n): (&str, usize)| (f.to_string(), f.repeat(n)))
                .collect::<BTreeMap<_, _>>()
        };
        let two = in_parts(files(), 2);
        assert_eq!(two.keys().collect::<Vec<_>>(), ["part 000", "part 001"]);
        assert_eq!(two["part 000"], "b".repeat(9));
        assert_eq!(two["part 001"], "cccaadd");
        assert_eq!(in_parts(files(), 9).len(), 4);
    }

    #[test]
    fn the_units_share_the_head_and_each_file_gets_its_functions() {
        let unit = format!(
            "RT\nEND\nstatic int64_t n_a(void);\nstatic inline int64_t n_b(void);\n{SPLIT_SHARED}int main(void) {{ return n_a(); }}\n{SPLIT_FN}one.loft*/\nstatic int64_t n_a(void) {{\n  return n_b();\n}}\n{SPLIT_FN_END}\n{SPLIT_FN}two.loft*/\nstatic inline int64_t n_b(void) {{\n  return 1;\n}}\n{SPLIT_FN_END}\n"
        );
        let units = into_units(&unit, "END\n");
        let parts: Vec<&str> = units.split(SPLIT_UNIT).filter(|p| !p.is_empty()).collect();
        assert_eq!(parts.len(), 4, "{units}");
        assert!(parts[3].starts_with("runtime*/"));
        assert!(parts[0].starts_with("shared*/") && parts[0].contains("int main(void)"));
        assert!(
            parts[1].contains("int64_t n_a(void) {")
                && !parts[1].contains("static int64_t n_a(void) {")
        );
        assert!(
            parts[2].contains("int64_t n_b(void) {")
                && !parts[2].contains("inline int64_t n_b(void) {")
        );
        // a prototype goes, without its storage, to the units whose functions name it: `n_b` to
        // the file calling it and the file defining it, not to the shared unit, which calls `n_a`
        assert!(
            parts[1].contains("\nint64_t n_b(void);") && parts[2].contains("\nint64_t n_b(void);")
        );
        assert!(!parts[0].contains("n_b(void);") && parts[0].contains("\nint64_t n_a(void);"));
        assert!(
            parts
                .iter()
                .all(|p| !p.contains("static inline int64_t n_b"))
        );
        // the runtime before the end mark is untouched
        assert!(parts.iter().all(|p| p.contains("RT\nEND\n")));
    }

    #[test]
    fn the_cold_runtime_is_one_unit_and_the_hot_part_stays_in_every_unit() {
        let rt = "static void loft_init(loft_cx *cx);\n\
                  static const loft_tdesc *loft_parse_types(loft_cx *cx);\n\
                  static const char *loft_name(int64_t a) {\n    return \"n(\";\n}\n\
                  static const char *const loft_names[] = { \"a(b\" };\n\
                  static struct loft_pair loft_pair_zero = { 0 };\n\
                  static inline int64_t loft_hot(int64_t a) { return a; }\n\
                  static int64_t loft_cold(int64_t a);\n\
                  static int64_t loft_cold(int64_t a) {\n    return loft_hot(a) + 1;\n}\n\
                  static const int loft_table[1] = { 0 };\n\
                  LOFT_HOT_INLINE int64_t loft_fast(void) {\n    return 2;\n}\n";
        let (hot, cold, callbacks) = split_runtime(rt);
        // a function the runtime declares and the program defines is external in both halves
        // — whatever its return type is spelled with (a `const` pointer)
        assert_eq!(
            callbacks,
            HashSet::from(["loft_init".to_string(), "loft_parse_types".to_string()])
        );
        assert!(
            hot.starts_with("void loft_init(loft_cx *cx);") && cold.starts_with("void loft_init(")
        );
        assert!(
            hot.contains("\nconst loft_tdesc *loft_parse_types(loft_cx *cx);\n")
                && cold.contains("\nconst loft_tdesc *loft_parse_types(loft_cx *cx);\n")
        );
        // a function returning a `const` pointer is cold like any other
        assert!(
            hot.contains("\nconst char *loft_name(int64_t a);\n"),
            "{hot}"
        );
        assert!(
            cold.contains("\nconst char *loft_name(int64_t a) {\n"),
            "{cold}"
        );
        // tables and variables keep their `static` in every unit
        for t in [
            "static const char *const loft_names[]",
            "static struct loft_pair loft_pair_zero",
        ] {
            assert!(hot.contains(t) && cold.contains(t), "{t}");
        }
        // the hot part keeps the inline helpers whole and declares the cold function
        assert!(hot.contains("static inline int64_t loft_hot(int64_t a) { return a; }"));
        assert!(hot.contains("LOFT_HOT_INLINE int64_t loft_fast(void) {\n    return 2;\n}"));
        assert!(hot.contains("\nint64_t loft_cold(int64_t a);\n"));
        assert!(!hot.contains("return loft_hot(a) + 1"), "{hot}");
        assert!(!hot.contains("static int64_t loft_cold"), "{hot}");
        // the cold unit defines it with external linkage, beside everything it calls
        assert!(
            cold.contains("\nint64_t loft_cold(int64_t a) {\n    return loft_hot(a) + 1;\n}\n")
        );
        assert!(cold.contains("static inline int64_t loft_hot"));
        assert!(!cold.contains("static int64_t loft_cold"), "{cold}");
        // a table is no function: every unit keeps its own
        assert!(
            hot.contains("static const int loft_table[1]")
                && cold.contains("static const int loft_table[1]")
        );
    }

    #[test]
    fn a_callback_the_head_defines_is_declared_in_every_unit() {
        // the runtime declares `loft_cb` only under a switch this build leaves out; the program's
        // head defines it, and a file's function calls it
        let unit = format!(
            "#ifdef LOFT_OFF\nstatic int64_t loft_cb(int64_t a);\n#endif\nEND\n\
             static int64_t loft_cb(int64_t a) {{ return a + 1; }}\nstatic int64_t n_a(void);\n\
             {SPLIT_SHARED}int main(void) {{ return (int) n_a(); }}\n\
             {SPLIT_FN}one.loft*/\nstatic int64_t n_a(void) {{\n  return loft_cb(2);\n}}\n{SPLIT_FN_END}\n"
        );
        let units = into_units(&unit, "END\n");
        let parts: Vec<&str> = units.split(SPLIT_UNIT).filter(|p| !p.is_empty()).collect();
        let one = parts
            .iter()
            .find(|p| p.contains("n_a(void) {"))
            .unwrap_or_else(|| {
                panic!(
                    "one.loft's unit: {:?}",
                    parts
                        .iter()
                        .map(|p| &p[..p.len().min(40)])
                        .collect::<Vec<_>>()
                )
            });
        // past the runtime (so outside its switched-off group), before the call
        let head = &one[one.find("END\n").expect("the runtime's end")..];
        let at = head
            .find("\nint64_t loft_cb(int64_t a);\n")
            .unwrap_or(usize::MAX);
        assert!(
            head.find("loft_cb(2)").is_some_and(|call| at < call),
            "{one}"
        );
        assert!(
            !one.contains("return a + 1"),
            "the definition is the shared unit's: {one}"
        );
        assert!(parts[0].contains("int64_t loft_cb(int64_t a) { return a + 1; }"));
    }

    #[test]
    fn a_pointer_to_constant_data_is_no_constant() {
        // shared by copy: the object is const, or a table
        for c in [
            "const int loft_n = 3;",
            "const uint32_t loft_cwords_C[] = { 1, 2 };",
            "const char *const loft_name = \"x\";",
            "const char *loft_kinds[] = { \"a\", \"b\" };",
        ] {
            assert!(is_constant(c), "{c}");
        }
        // state: one unit's write must be every unit's read
        for v in [
            "const loft_c_boundlib *loft_cbl = 0;",
            "const char *loft_anchor = \"\";",
            "const loft_lg_site *loft_lg_sites;",
            "uint32_t loft_count = 0;",
        ] {
            assert!(!is_constant(v), "{v}");
        }
    }

    #[test]
    fn a_head_item_declares_its_names() {
        let names = |t: &str| declared_names(t);
        assert_eq!(
            names("typedef struct lt_A {\n  int x;\n} lt_A;\n"),
            ["lt_A", "lt_A"]
        );
        assert_eq!(
            names("static const uint32_t loft_cwords_C[] = { 1, 2 };\n"),
            ["loft_cwords_C"]
        );
        assert_eq!(
            names("LOFT_STATE loft_ref loft_const_C;\n"),
            ["loft_const_C"]
        );
        assert_eq!(names("#define LOFT_N 3\n"), ["LOFT_N"]);
        assert_eq!(
            names("static void loft_show_a(loft_cx *cx) {\n}\n"),
            ["loft_show_a"]
        );
        let e = names("enum lt_E { LT_A = 1, LT_B };\n");
        assert!(
            e.contains(&"LT_A".to_string()) && e.contains(&"LT_B".to_string()),
            "{e:?}"
        );
    }

    #[test]
    fn a_unit_carries_the_head_items_it_names_and_what_they_name() {
        let head = "#define LOFT_K 2\n\
                    typedef struct lt_A { int x; } lt_A;\n\
                    /* B holds an A */\n\
                    typedef struct lt_B {\n  lt_A a;\n  char s[LOFT_K];\n} lt_B;\n\
                    typedef struct lt_C { int y; } lt_C;\n\
                    static const char loft_brace[] = \"}{\";\n\
                    LOFT_STATE loft_ref loft_const_C;\n\
                    #if defined(X)\nint loft_x;\n#endif\n";
        let items = head_items(head);
        assert_eq!(
            items.len(),
            7,
            "{:?}",
            items.iter().map(|i| &i.text).collect::<Vec<_>>()
        );
        let uses_b: FxHashSet<&str> = ["lt_B"].into_iter().collect();
        let uses: Vec<FxHashSet<&str>> = items.iter().map(|i| identifiers(&i.text)).collect();
        let got = unit_head(&items, &uses, uses_b, false);
        assert!(
            got.contains("lt_A a;")
                && got.contains("typedef struct lt_A")
                && got.contains("#define LOFT_K"),
            "{got}"
        );
        assert!(
            got.contains("/* B holds an A */"),
            "a comment goes with its item: {got}"
        );
        assert!(
            !got.contains("lt_C") && !got.contains("loft_brace"),
            "{got}"
        );
        assert!(
            got.contains("#if defined(X)"),
            "a conditional group is in every unit: {got}"
        );
        let none: FxHashSet<&str> = FxHashSet::default();
        assert!(!unit_head(&items, &uses, none.clone(), false).contains("loft_const_C"));
        assert!(
            unit_head(&items, &uses, none, true).contains("LOFT_STATE loft_ref loft_const_C;"),
            "the unit that owns the state declares all of it"
        );
    }
}
