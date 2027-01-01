// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I68 — Native C99 generator: the link unit of a per-file build

//! @PLN249 B9 — the link unit of a per-file build.  Each file's unit is written by its own
//! build, which numbers types and function values for itself; the unit names them by constants
//! (`loft_tp_<ident>`, `loft_fnid_<name>`) that one unit, the link unit, defines.  The build that
//! writes the link unit is the program file's, with every other file placed from its header, so
//! it reaches only what the program's own file names.  It is handed what the other units name
//! (`LOFT_C_LINK_SEED`, a file holding their `extern const` lines and the prototypes of the
//! dispatchers they call through) and defines those too: each type's constant and its row of the
//! type table, each function value's number and dispatcher arm, each dispatcher.  A name no unit
//! of the link defines fails the link, loudly, never as a wrong number.

use super::{Cx, FnDupsScope, c_ident, c_name};
use crate::data::{Data, DefType};
use crate::database::{BASE_TYPES, NumberRange, Parts, Stores};
use crate::per_file::{RECIPE_OPEN, from_c_ident};
use std::collections::HashMap;
use std::fmt::Write as _;

/// What the other units of the link name: the idents of the types and the C names of the
/// functions used as values.
#[derive(Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one flag for each kind of thing the units ask for, any of which may be there"
)]
pub(crate) struct Seed {
    pub(crate) types: Vec<String>,
    /// The types the units parse a text or a JSON value into (`loft_ptp_<ident>`), each in
    /// `types` too.
    pub(crate) parses: Vec<String>,
    pub(crate) fns: Vec<String>,
    /// The codes of the dispatchers the units call (`loft_call_<code>`, `b` behind one that takes
    /// the caller's record buffer).
    pub(crate) calls: Vec<String>,
    /// The suffixes of the sidecars the units' loads and persists name (`loft_sidecar<suffix>`).
    pub(crate) sidecars: Vec<String>,
    /// How to make each type a unit names that no declaration makes, by its ident
    /// ([`recipe_comment`]): what [`adopt_seed_types`] reads.
    pub(crate) recipes: HashMap<String, String>,
    /// A unit releases a function value's closure record (`loft_drop_closure`, `Cx::drop_code`).
    pub(crate) drops: bool,
    /// A unit looks a type up by its name ([`TYPE_NAMED`]).
    pub(crate) named: bool,
    /// A unit loads, persists or verifies a store named by an untyped `reference`
    /// ([`SIDECAR_OPEN`]).
    pub(crate) open: bool,
    /// A unit loads over a URL or pages an image ([`NET_DEFINE`]): the link unit, which defines
    /// the runtime's functions the other units call, defines those of `loft_net.h` too.
    pub(crate) net: bool,
}

/// The prototype a unit that releases a closure record declares (`c::units`).
pub const DROP_CLOSURE: &str = "void loft_drop_closure(loft_cx *cx, loft_fn f);";

/// The prototype a unit that looks a type up by its name declares: the link unit's table has
/// every type of the program.
pub const TYPE_NAMED: &str = "loft_ref loft_type_named(loft_cx *cx, loft_str name);";

/// How the prototype opens that a unit declares which loads, persists or verifies a store named by
/// an untyped `reference`: which layout the store has is read off the store, whichever file minted
/// it.
pub const SIDECAR_OPEN: &str = "const loft_sidecar *loft_sidecar_open(";

/// The line a unit that fetches over a URL opens with (`c::fetch_defines`).
pub const NET_DEFINE: &str = "#define LOFT_NET 1";

/// The `extern const` lines of `text`, sorted into the types and the function values they name.
#[must_use]
pub(crate) fn seed_of(text: &str) -> Seed {
    let mut seed = Seed::default();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("extern const uint32_t loft_tp_") {
            seed.types.push(rest.trim_end_matches(';').to_string());
        } else if let Some(rest) = line.strip_prefix("extern const uint32_t loft_ptp_") {
            seed.types.push(rest.trim_end_matches(';').to_string());
            seed.parses.push(rest.trim_end_matches(';').to_string());
        } else if let Some(list) = line
            .strip_prefix(RECIPE_OPEN)
            .and_then(|r| r.trim_end().strip_suffix("*/"))
        {
            for r in list.split('|') {
                if let Some((id, how)) = r.trim().split_once(' ') {
                    seed.recipes
                        .entry(id.to_string())
                        .or_insert_with(|| how.to_string());
                }
            }
        } else if let Some(rest) = line.strip_prefix("extern const int64_t loft_fnid_") {
            seed.fns.push(rest.trim_end_matches(';').to_string());
        } else if let Some(rest) = line.strip_prefix("extern const loft_sidecar loft_sidecar") {
            seed.sidecars.push(rest.trim_end_matches(';').to_string());
        } else if let Some(code) = dispatcher_code(line) {
            seed.calls.push(code.to_string());
        } else if line == DROP_CLOSURE {
            seed.drops = true;
        } else if line == TYPE_NAMED {
            seed.named = true;
        } else if line.starts_with(SIDECAR_OPEN) {
            seed.open = true;
        } else if line == NET_DEFINE {
            seed.net = true;
        }
    }
    seed.calls.sort();
    seed.calls.dedup();
    seed.types.sort();
    seed.types.dedup();
    seed.parses.sort();
    seed.parses.dedup();
    seed.fns.sort();
    seed.fns.dedup();
    seed.sidecars.sort();
    seed.sidecars.dedup();
    seed
}

/// The code of the dispatcher line `line` declares (`<result> loft_call_<code>(loft_cx *cx, …);`).
#[must_use]
pub fn dispatcher_code(line: &str) -> Option<&str> {
    if !line.ends_with(");") || line.starts_with(' ') {
        return None;
    }
    let at = line.find("loft_call_")?;
    if !matches!(line[..at].chars().last(), Some(' ' | '*')) {
        return None;
    }
    let rest = &line[at + "loft_call_".len()..];
    rest.split_once("(loft_cx *cx").map(|(code, _)| code)
}

/// The seed this build was handed: the per-file build's ([`crate::per_file::seed`]), else the
/// file `LOFT_C_LINK_SEED` names, read once.
fn seed() -> Seed {
    crate::per_file::link_seed()
        .map(|t| seed_of(&t))
        .unwrap_or_default()
}

/// Does a unit of the link release a closure record ([`Seed::drops`])?
pub(crate) fn seed_drops() -> bool {
    seed().drops
}

/// Does a unit of the link fetch over a URL ([`Seed::net`])?
pub(crate) fn seed_net() -> bool {
    seed().net
}

/// The C names the link unit keeps for the other units though nothing it writes names them:
/// the sidecars the seed names, which the units that load or persist such a store are spliced
/// beside only after it is written, and the closure release ([`Seed::drops`]).
#[must_use]
pub(crate) fn seeded_kept() -> Vec<String> {
    let s = seed();
    let mut names: Vec<String> = s
        .sidecars
        .iter()
        .map(|s| format!("loft_sidecar{s}"))
        .collect();
    // The closure release a unit calls: kept and given external linkage, though nothing this
    // build writes calls it.
    if s.drops {
        names.push("loft_drop_closure".to_string());
    }
    if s.named {
        names.push("loft_type_named".to_string());
    }
    if s.open {
        names.push("loft_sidecar_open".to_string());
    }
    names
}

/// The functions the seed names as values, by definition number: roots of the link build, so
/// each is declared where its dispatcher arm calls it.
#[must_use]
pub(crate) fn seeded_functions(data: &Data, stores: &Stores) -> Vec<u32> {
    let s = seed();
    // A unit that reads a value from a text or a store file reads a function by its name, and
    // may be handed any the program has (`@FR-D-Function`).
    let mut out = if s.parses.is_empty() && s.sidecars.is_empty() {
        Vec::new()
    } else {
        stores.functions_read()
    };
    if s.fns.is_empty() {
        return out;
    }
    // One duplicate-name table for every function named, not one per name.
    let _fn_dups = FnDupsScope::enter(data);
    let by_name: HashMap<String, u32> = (0..data.definitions())
        .filter(|&d| matches!(data.def(d).def_type(), DefType::Function))
        .map(|d| (c_name(data, d), d))
        .collect();
    for d in s.fns.iter().filter_map(|n| by_name.get(n).copied()) {
        if !out.contains(&d) {
            out.push(d);
        }
    }
    out
}

/// A sidecar a unit's load or persist names, written as either arm writes it (`store_native`):
/// the type described and copied, and its converter.  The converter is read by a load, and by a
/// write only of a type that holds references, where the write arm makes it too; so one sidecar
/// serves both.
fn seed_sidecar(cx: &Cx, tp: u16) {
    cx.name_types();
    cx.describe_type(tp);
    let _ = cx.copy_type(tp);
    cx.name_types();
    cx.upgrade_of(tp);
    let _ = cx.sidecar_of(tp);
}

/// Define in this unit what the seed names: each type's constant and each function value's
/// number and dispatcher arm.  A name this build does not know is left out; the link then
/// fails on it, naming it.
pub(crate) fn seed_link(cx: &Cx) {
    let s = seed();
    if s.types.is_empty()
        && s.fns.is_empty()
        && s.calls.is_empty()
        && s.sidecars.is_empty()
        && !s.open
    {
        return;
    }
    let types = u16::try_from(cx.stores.types.len()).unwrap_or(u16::MAX);
    let by_ident: HashMap<String, u16> = (0..types).map(|tp| (cx.type_ident(tp), tp)).collect();
    for ident in &s.types {
        if let Some(&tp) = by_ident.get(ident) {
            cx.type_number(tp);
            // A unit names a type by number to read its row of the type table: a copy, a free,
            // a format of a value this build may never make.
            cx.name_types();
            cx.describe_type(tp);
        }
    }
    for ident in &s.parses {
        // The unit that parses the type was written, so its row can be: a refusal here would
        // leave the constant out, and the link names it.
        if let Some(&tp) = by_ident.get(ident)
            && cx.parse_type(tp).is_ok()
        {
            cx.parse_number(tp);
        }
    }
    for d in seeded_functions(cx.data, cx.stores) {
        cx.fn_value(d);
    }
    if !s.sidecars.is_empty() {
        let by_suffix: HashMap<String, u16> =
            (0..types).map(|tp| (cx.table_suffix(tp), tp)).collect();
        for suffix in &s.sidecars {
            if let Some(&tp) = by_suffix.get(suffix) {
                seed_sidecar(cx, tp);
            }
        }
    }
    if s.open {
        // A unit that mints a store names its type, so the types the units name hold every root.
        let mut roots = crate::ir_store::minted_types(cx.data, cx.stores);
        roots.extend(s.types.iter().filter_map(|t| by_ident.get(t)));
        cx.open_sidecars_of(roots);
    }
    for code in &s.calls {
        // The result is one shape, so a `b` behind it is the buffer variant's mark (`0l_b`
        // returns a boolean, `0l_zb` is `0l_z` with the caller's record buffer).
        let read = |text: &str| {
            Shapes {
                cx,
                text,
                by_ident: &by_ident,
            }
            .signature()
        };
        let found = read(code)
            .map(|s| (s, false))
            .or_else(|| code.strip_suffix('b').and_then(read).map(|s| (s, true)));
        if let Some(((params, ret), buf)) = found {
            let id = cx.fn_sig(params, ret);
            if buf {
                cx.fn_sigs_buf.borrow_mut().insert(id);
            }
        }
    }
}

/// @PLN249 — how to make type `tp` and each type it is made of, for a program that builds the
/// file apart: a type only a file's bodies use is made by no declaration the program places
/// (a `hash<S[k]>` local, a vector a body returns), yet its unit names it and the link unit
/// must define its number and its row.  A comment line before the type's extern line, which a
/// unit takes with the line (`units::head_items`), so each unit that names the type carries
/// it; `ident kind args…`, `|` between types.  A declared or base
/// type needs none: the program makes it.  Empty where a part has no recipe: the link then
/// names the type, as it did before.
pub(crate) fn recipe_comment(cx: &Cx, names: &crate::lib_ids::TypeNames, tp: u16) -> String {
    let mut out = Vec::new();
    if recipe(cx, names, tp, &mut out, 0).is_none() || out.is_empty() {
        return String::new();
    }
    format!("{RECIPE_OPEN}{} */\n", out.join(" | "))
}

/// Push the recipe of `tp` and of its parts onto `out`, parts first; `None` where one has none.
fn recipe(
    cx: &Cx,
    names: &crate::lib_ids::TypeNames,
    tp: u16,
    out: &mut Vec<String>,
    depth: u8,
) -> Option<()> {
    if tp < BASE_TYPES || names.is_declared(tp) {
        return Some(());
    }
    let id = cx.type_ident(tp);
    if out.iter().any(|r| r.split(' ').next() == Some(id.as_str())) {
        return Some(());
    }
    if depth > 16 {
        return None;
    }
    let stores = cx.stores;
    let row = stores.types.get(usize::from(tp))?;
    let part = |c: u16, out: &mut Vec<String>| {
        recipe(cx, names, c, out, depth + 1).map(|()| cx.type_ident(c))
    };
    let key_name = |c: u16, f: u16| -> Option<String> {
        match &stores.types.get(usize::from(stores.key_owner(c)))?.parts {
            Parts::Struct(fs) | Parts::EnumValue(_, fs) => {
                Some(c_ident(&fs.get(usize::from(f))?.name))
            }
            _ => None,
        }
    };
    let how = match &row.parts {
        // An array is the vector of a linked element (`Stores::finish`, `@FR-H-LongRef`):
        // made as a vector, it is laid out by reference where the program's element is.
        Parts::Vector(c) | Parts::Array(c) => format!("vector {}", part(*c, out)?),
        Parts::Hash(c, k) | Parts::Radix(c, k) => {
            let kind = if matches!(row.parts, Parts::Hash(..)) {
                "hash"
            } else {
                "spatial"
            };
            let mut s = format!("{kind} {}", part(*c, out)?);
            for &f in k {
                s.push(' ');
                s.push_str(&key_name(*c, f)?);
            }
            s
        }
        Parts::Sorted(c, k) | Parts::Index(c, k) => {
            let kind = if matches!(row.parts, Parts::Sorted(..)) {
                "sorted"
            } else {
                "index"
            };
            let mut s = format!("{kind} {}", part(*c, out)?);
            for &(f, asc) in k {
                let name = key_name(*c, f)?;
                let _ = write!(s, " {name}:{}", u8::from(asc));
            }
            s
        }
        Parts::Trie(c, f) => format!("trie {} {}", part(*c, out)?, key_name(*c, *f)?),
        Parts::Byte(m, n) => format!("byte {m} {}", u8::from(*n)),
        Parts::Short(m, n) => format!("short {m} {}", u8::from(*n)),
        Parts::Int(..) if row.is_function() => format!("function {}", c_ident(&row.name)),
        Parts::Int(m, n) => format!("int {m} {}", u8::from(*n)),
        Parts::ShortRaw(m, n) => format!("shortraw {m} {}", u8::from(*n)),
        Parts::IntRaw(m, n) => format!("intraw {m} {}", u8::from(*n)),
        // A tuple's record: its members are one group, laid out by the group's own
        // alignment and size (`Data::tuple_def`), which the recipe carries.
        Parts::Struct(fields)
            if matches!(row.field_groups.as_slice(), [g]
                if g.kind == crate::database::LinkedFieldKind::Tuple
                    && g.instance == 0
                    && g.field_indices.iter().copied().eq(0..fields.len() as u16)) =>
        {
            let g = &row.field_groups[0];
            let mut s = format!("tuple {} {} {}", c_ident(&row.name), g.alignment, g.size);
            for f in fields {
                if f.default.is_some() || f.target != u16::MAX {
                    return None;
                }
                let c = part(f.content, out)?;
                let _ = write!(s, " {}:{c}:{}", c_ident(&f.name), nulls(f));
                push_range(&mut s, f.range);
            }
            s
        }
        Parts::Struct(fields) if row.field_groups.is_empty() => {
            let mut s = format!("struct {}", c_ident(&recipe_name(cx, names, row, fields)));
            for f in fields {
                if f.default.is_some() || f.target != u16::MAX {
                    return None;
                }
                let c = part(f.content, out)?;
                let _ = write!(s, " {}:{c}:{}", c_ident(&f.name), nulls(f));
                push_range(&mut s, f.range);
            }
            s
        }
        _ => return None,
    };
    out.push(format!("{id} {how}"));
    Some(())
}

/// The name a recipe gives struct `row`: its own, but a vector's wrapper (`main_vector<T>`) by
/// its element's identity.  The first type of a name keeps the plain wrapper
/// (`Data::vector_wrapper_name`), and which one is first follows what else the program holds,
/// while a file's unit is the same text in every build (`@FR-F-Order`).
fn recipe_name(
    cx: &Cx,
    names: &crate::lib_ids::TypeNames,
    row: &crate::database::Type,
    fields: &[crate::database::Field],
) -> String {
    if row.name.starts_with("main_vector<")
        && let [f] = fields
        && let Some(Parts::Vector(c) | Parts::Array(c)) = cx
            .stores
            .types
            .get(usize::from(f.content))
            .map(|t| &t.parts)
    {
        return format!("main_vector<{}>", names.ident(*c));
    }
    row.name.clone()
}

/// @PLN249 — make in the program's `stores` every type the link's units name that the
/// program's own parse did not make, by the recipes the units carry ([`recipe_comment`]), so
/// the link unit defines its number and row.  Run before the link unit is written.
pub fn adopt_seed_types(data: &Data, stores: &mut Stores) {
    let s = seed();
    if s.recipes.is_empty() {
        return;
    }
    let mut have: HashMap<String, u16> = {
        let names = crate::headers::type_names(data, stores);
        (0..u16::try_from(stores.types.len()).unwrap_or(u16::MAX))
            .map(|tp| (c_ident(&names.ident(tp)), tp))
            .collect()
    };
    let mut made = false;
    let trace = std::env::var_os("LOFT_TRACE_PER_FILE").is_some();
    for ident in &s.types {
        if !have.contains_key(ident) {
            let tp = make_type(ident, &s.recipes, stores, &mut have, 0);
            if trace {
                match tp {
                    Some(tp) => eprintln!("per-file: type {ident} made as {tp}"),
                    None => eprintln!(
                        "per-file: type {ident} not made ({})",
                        s.recipes.get(ident).map_or("no recipe", String::as_str)
                    ),
                }
            }
            made |= tp.is_some();
        }
    }
    if made {
        stores.finish();
    }
}

/// Where a field's declaration allows null, as its recipe's third word: the field itself in the
/// lowest bit, its elements in the eight above it.  The bit after those says that the program
/// computes its default.
fn nulls(f: &crate::database::Field) -> u16 {
    u16::from(f.nullable) | u16::from(f.elem_null) << 1 | u16::from(f.computed) << 9
}

/// What [`nulls`] wrote, back onto the field.
fn read_nulls(stores: &mut Stores, structure: u16, field: &str, nulls: u16) {
    if nulls & 1 != 0 {
        stores.set_field_nullable(structure, field, true);
    }
    stores.set_field_elem_null(structure, field, (nulls >> 1) as u8);
    if nulls & 512 != 0 {
        stores.set_field_computed(structure, field);
    }
}

/// Write a field's declared range onto its recipe: `:low:high`, and `:absent` where an element
/// without a value holds a number.
fn push_range(recipe: &mut String, range: Option<NumberRange>) {
    if let Some(r) = range {
        let _ = write!(recipe, ":{}:{}", r.low, r.high);
        if r.absent != i64::MIN {
            let _ = write!(recipe, ":{}", r.absent);
        }
    }
}

/// The range [`push_range`] wrote, from the words after a field's `nullable`.
fn read_range(words: &mut std::str::Split<'_, char>) -> Option<NumberRange> {
    let mut number = || words.next()?.parse().ok();
    Some(NumberRange {
        low: number()?,
        high: number()?,
        absent: number().unwrap_or(i64::MIN),
    })
}

/// The program's type of `ident`: its own, else made by its recipe.
fn make_type(
    ident: &str,
    recipes: &HashMap<String, String>,
    stores: &mut Stores,
    have: &mut HashMap<String, u16>,
    depth: u8,
) -> Option<u16> {
    if let Some(&tp) = have.get(ident) {
        return Some(tp);
    }
    if depth > 16 {
        return None;
    }
    let mut words = recipes.get(ident)?.split(' ');
    let kind = words.next()?;
    let mut part =
        |w: Option<&str>, stores: &mut Stores| make_type(w?, recipes, stores, have, depth + 1);
    let narrow = |w: &mut std::str::Split<'_, char>| -> Option<(i32, bool)> {
        Some((w.next()?.parse().ok()?, w.next()? == "1"))
    };
    let tp = match kind {
        "vector" => {
            let c = part(words.next(), stores)?;
            stores.vector(c)
        }
        "hash" | "spatial" | "trie" => {
            let c = part(words.next(), stores)?;
            let key: Vec<String> = words.map(from_c_ident).collect::<Option<_>>()?;
            match kind {
                "hash" => stores.hash(c, &key),
                "spatial" => stores.spatial(c, &key),
                _ => stores.trie(c, key.first()?),
            }
        }
        "sorted" | "index" => {
            let c = part(words.next(), stores)?;
            let key: Vec<(String, bool)> = words
                .map(|w| {
                    let (f, asc) = w.split_once(':')?;
                    Some((from_c_ident(f)?, asc == "1"))
                })
                .collect::<Option<_>>()?;
            if kind == "sorted" {
                stores.sorted(c, &key)
            } else {
                stores.index(c, &key)
            }
        }
        // Made with its names before the link unit is written (`seeded_function_types`); one that
        // is not there has none, and the link names it.
        "function" => return None,
        "byte" | "short" | "int" | "shortraw" | "intraw" => {
            let (m, n) = narrow(&mut words)?;
            match kind {
                "byte" => stores.byte(m, n),
                "short" => stores.short(m, n),
                "int" => stores.int(m, n),
                "shortraw" => stores.short_raw(m, n),
                _ => stores.int_raw(m, n),
            }
        }
        "struct" | "tuple" => {
            let name = from_c_ident(words.next()?)?;
            let group = if kind == "tuple" {
                Some((
                    words.next()?.parse::<u8>().ok()?,
                    words.next()?.parse::<u16>().ok()?,
                ))
            } else {
                None
            };
            let mut fields = Vec::new();
            for w in words {
                let mut f = w.split(':');
                let fname = from_c_ident(f.next()?)?;
                let c = part(f.next(), stores)?;
                let nulls: u16 = f.next()?.parse().ok()?;
                fields.push((fname, c, nulls, read_range(&mut f)));
            }
            // A row of this name the program has is another type: two can share a name only
            // under different keys, and this one is not the program's to rename.
            if stores.has_type(&name) {
                return None;
            }
            let s = stores.structure(&name, 0);
            for (fname, c, nulls, range) in &fields {
                stores.field(s, fname, *c);
                if let Some(range) = range {
                    stores.set_field_range(s, fname, *range);
                }
                read_nulls(stores, s, fname, *nulls);
            }
            if let Some((alignment, size)) = group {
                stores.types[usize::from(s)]
                    .field_groups
                    .push(crate::database::LinkedFieldGroup {
                        kind: crate::database::LinkedFieldKind::Tuple,
                        instance: 0,
                        field_indices: (0..fields.len() as u16).collect(),
                        alignment,
                        size,
                    });
            }
            s
        }
        _ => return None,
    };
    have.insert(ident.to_string(), tp);
    Some(tp)
}

/// Reads a dispatcher's code back into its shapes ([`Cx::sig_code`]): each parameter's passing
/// mode and shape, `_`, the result's shape.  A shape the code does not spell out (a returned
/// `&` pointer, `p`) reads as nothing: that dispatcher is left out, and the link names it.
struct Shapes<'a, 'b> {
    cx: &'a Cx<'b>,
    text: &'a str,
    by_ident: &'a HashMap<String, u16>,
}

impl Shapes<'_, '_> {
    fn signature(&mut self) -> Option<(Vec<(super::CType, u8)>, super::CType)> {
        let mut params = Vec::new();
        while !self.text.starts_with('_') {
            let digits = self.text.chars().take_while(char::is_ascii_digit).count();
            let mode: u8 = self.text[..digits].parse().ok()?;
            self.text = &self.text[digits..];
            params.push((self.shape()?, mode));
        }
        self.text = &self.text[1..];
        let ret = self.shape()?;
        self.text.is_empty().then_some((params, ret))
    }

    fn counted(&mut self) -> Option<&str> {
        let digits = self.text.chars().take_while(char::is_ascii_digit).count();
        let len: usize = self.text[..digits].parse().ok()?;
        let body = self.text.get(digits..digits + len)?;
        self.text = &self.text[digits + len..];
        Some(body)
    }

    fn shape(&mut self) -> Option<super::CType> {
        use super::CType;
        let c = self.text.chars().next()?;
        self.text = &self.text[1..];
        Some(match c {
            'l' => CType::Int,
            'i' => CType::Int32,
            'b' => CType::Bool,
            't' => CType::Text,
            'r' => CType::Ref,
            'e' => CType::Enum,
            'd' => CType::Float,
            'f' => CType::Single,
            'c' => CType::Char,
            'n' => CType::Fn,
            'v' => CType::TrVec,
            'z' => CType::Void,
            'T' => {
                let inner = self.counted()?.to_string();
                let mut sub = Shapes {
                    cx: self.cx,
                    text: &inner,
                    by_ident: self.by_ident,
                };
                let mut members = Vec::new();
                while !sub.text.is_empty() {
                    members.push(sub.shape()?);
                }
                CType::Tuple(self.cx.tuple_id(members))
            }
            'R' => {
                let ident = self.counted()?.to_string();
                CType::Tr(*self.by_ident.get(&ident)?)
            }
            _ => return None,
        })
    }
}
