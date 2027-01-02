// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// @F48 — the `loft` CLI: engine behind the `loft api-surface` subcommand (@PLN102 C1).

//! @PLN102 C1 — the library's OBSERVABLE public surface: the input to the compat-verdict
//! engine. Commits 1–3 (this file): membership + visibility TIER (commit 1) + each member's
//! resolved SIGNATURE (commit 2) + canonical determinism (commit 3) — members sorted, and
//! struct fields / enum variants sorted by name (named construction → their order is not API,
//! only layout), while fn params keep declaration order (positional → their order IS API).
//! Byte layout is the separate layout axis (commit 5).
//!
//! The surface is not the `pub`-marked set but the OBSERVABLE CLOSURE: the `pub` roots
//! plus every library type reachable through a `pub` signature, INCLUDING non-`pub` ones —
//! because loft leaks a returned non-`pub` type's readable field-shape to the consumer
//! (verified: a consumer can read `make().x` on a private `Widget`), and never-break makes
//! that leak permanent, so a `pub`-only set would silently miss field-level breaks on
//! leaked types. Each member carries loft's implicit three-tier visibility:
//! - **Public** — a `pub`-marked root.
//! - **Sealed** — a value-exposed non-`pub` type: consumers read it but cannot name or
//!   construct it (the sealed/factory granularity, kept on purpose).
//!
//! A non-`pub` type unreachable through any `pub` signature is *private* and excluded.

use crate::data::{Data, DefType, Type};
use std::collections::HashSet;

/// The visibility tier of a surface member.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    Public,
    Sealed,
}

impl Tier {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Tier::Public => "public",
            Tier::Sealed => "sealed",
        }
    }
}

/// One member of the public surface: identity (`name · kind · tier`) + its resolved
/// SIGNATURE — a fn's `(params) -> return`, a struct's `{ fields }`, an enum's
/// `{ variants }`, a typedef's `= target`. Type spellings are the clean user-facing form
/// (`Data::type_name_str`: nullability as `?`, no internal ownership deps). Byte layout is
/// NOT here — that is the separate layout axis (commit 5).
#[derive(Debug, Clone)]
pub struct Member {
    pub name: String,
    pub kind: &'static str,
    pub tier: Tier,
    pub signature: String,
}

impl Member {
    /// The stable one-line form: `name · kind · tier · signature`. This IS the descriptor
    /// output and the checked-in baseline line (commit 7); [`Member::from_line`] round-trips it.
    #[must_use]
    pub fn to_line(&self) -> String {
        format!(
            "{} · {} · {} · {}",
            self.name,
            self.kind,
            self.tier.as_str(),
            self.signature
        )
    }

    /// Parse a `name · kind · tier · signature` line (a baseline member), or `None` if it is not
    /// one (a comment / blank / malformed line). The signature never contains ` · `, so a
    /// 4-way split is exact.
    #[must_use]
    pub fn from_line(line: &str) -> Option<Member> {
        let mut it = line.splitn(4, " · ");
        let name = it.next()?.to_string();
        let kind = kind_from_str(it.next()?)?;
        let tier = match it.next()? {
            "public" => Tier::Public,
            "sealed" => Tier::Sealed,
            _ => return None,
        };
        let signature = it.next()?.to_string();
        Some(Member {
            name,
            kind,
            tier,
            signature,
        })
    }
}

/// Map a printed kind back to its `&'static str` (the inverse of [`classify`]'s labels).
fn kind_from_str(s: &str) -> Option<&'static str> {
    Some(match s {
        "fn" => "fn",
        "method" => "method",
        "operator" => "operator",
        "struct" => "struct",
        "enum" => "enum",
        "typedef" => "typedef",
        "constant" => "constant",
        "interface" => "interface",
        _ => return None,
    })
}

/// The observable public surface of the library whose definitions were parsed from
/// `lib_file` (matched on `Definition.position.file`), as the tier-tagged closure. Stdlib
/// and dependency defs come from other files and are not this library's to break, so they
/// are excluded even when a `pub` signature mentions them.
#[must_use]
pub fn surface(data: &Data, lib_file: &str) -> Vec<Member> {
    let passed = passed_on(data, lib_file);
    // A def the compiler minted while parsing the library — the `main_vector<τ>` wrapper a
    // `vector<τ>` parameter registers — carries the library's position but the stdlib's
    // SOURCE: it is global, and nothing a consumer can name.  A library a `pub use lib::*`
    // hands on is this library's surface too (@C98): a consumer's `this::Name` reaches it.
    let in_lib = |d: u32| {
        d < data.definitions()
            && data.def(d).source != crate::data::STD_SOURCE
            && (data.def(d).position.file == lib_file || passed.every.contains(&data.def(d).source))
    };
    // What a signature reaches: the library, and the libraries a single name is handed on from.
    let in_reach = |d: u32| {
        in_lib(d) || (d < data.definitions() && passed.named_sources.contains(&data.def(d).source))
    };

    let mut members: Vec<Member> = Vec::new();
    let mut seen: HashSet<u32> = HashSet::new();
    let mut work: Vec<u32> = Vec::new();

    // 1. Roots — the `pub`-marked, surface-kind top-level defs of this library, and each
    //    name a `pub use lib::name` hands on.
    for d in 0..data.definitions() {
        if (in_lib(d) || passed.names.contains_key(&d))
            && data.def(d).pub_visible
            && classify(data, d).is_some()
            && !is_receiver_alias(data, d)
            && seen.insert(d)
        {
            work.push(d);
        }
    }

    // 2. Closure — follow each member's signature into the library types it mentions; a
    //    reachable non-`pub` one is Sealed. Recurse until the reachable set is closed.
    while let Some(d) = work.pop() {
        let Some((kind, mut name)) = classify(data, d) else {
            continue;
        };
        // `pub use lib::name as bind`: the consumer writes `bind`.
        if let Some((from, bind)) = passed.names.get(&d)
            && from != bind
            && (name == *from || name.starts_with(&format!("{from}.")))
        {
            name = format!("{bind}{}", &name[from.len()..]);
        }
        let tier = if data.def(d).pub_visible {
            Tier::Public
        } else {
            Tier::Sealed
        };
        let signature = signature_of(data, d, kind);
        members.push(Member {
            name,
            kind,
            tier,
            signature,
        });
        for r in referenced_defs_of(data, d, false) {
            if in_reach(r)
                && classify(data, r).is_some()
                && !is_receiver_alias(data, r)
                && seen.insert(r)
            {
                work.push(r);
            }
        }
    }

    // (Two forms of one name are told apart by their signatures.)
    members.sort_by(|a, b| (&a.name, a.kind, &a.signature).cmp(&(&b.name, b.kind, &b.signature)));
    members
}

/// What a library hands on with `pub use` (@C98), followed through the libraries it hands on.
pub struct PassedOn {
    /// The sources whose every `pub` name passes on (`pub use lib::*`).
    pub every: HashSet<u16>,
    /// Each def a `pub use lib::name [as bind]` passes on, with `(name, bind)`: the type or
    /// function of that name and the methods of a type of that name.
    pub names: std::collections::HashMap<u32, (String, String)>,
    /// The sources those single names come from: a signature of theirs reaches into them.
    pub named_sources: HashSet<u16>,
}

/// `from` and every source a `pub use lib::*` in one of them hands on, followed to its end;
/// the single names those `pub use` lines hand on, as `(lib, name, bind)`.  A plain `use`
/// passes nothing on and is not followed.
fn whole_closure(
    data: &Data,
    mut from: HashSet<u16>,
) -> (HashSet<u16>, Vec<(u16, String, String)>) {
    let mut singles: Vec<(u16, String, String)> = Vec::new();
    let mut work: Vec<u16> = from.iter().copied().collect();
    while let Some(src) = work.pop() {
        for a in data.applied_imports() {
            if !a.public || a.into_source != src {
                continue;
            }
            match &a.name {
                None => {
                    if from.insert(a.lib_source) {
                        work.push(a.lib_source);
                    }
                }
                Some((name, bind)) => singles.push((a.lib_source, name.clone(), bind.clone())),
            }
        }
    }
    (from, singles)
}

/// The `pub use` lines of the library in `lib_file`, and of each library one of them hands on
/// whole.
#[must_use]
pub fn passed_on(data: &Data, lib_file: &str) -> PassedOn {
    let mut own: HashSet<u16> = (0..data.definitions())
        .filter(|&d| data.def(d).position.file == lib_file)
        .map(|d| data.def(d).source)
        .filter(|&src| src != crate::data::STD_SOURCE)
        .collect();
    // A library that only hands names on declares nothing in its entry file: that file is the program
    // read, whose source is the one the parse ends with (loft#3483).
    if own.is_empty() {
        own.insert(data.source);
    }
    let (mut every, singles) = whole_closure(data, own.clone());
    every.retain(|src| !own.contains(src));
    let mut names = std::collections::HashMap::new();
    let mut named_sources = HashSet::new();
    for (lib, name, bind) in singles {
        // the name is the library's own, or one it hands on whole
        let (within, _) = whole_closure(data, std::iter::once(lib).collect());
        for d in 0..data.definitions() {
            let src = data.def(d).source;
            if !within.contains(&src) {
                continue;
            }
            let Some((_, found)) = classify(data, d) else {
                continue;
            };
            if found == name || found.starts_with(&format!("{name}.")) {
                names.insert(d, (name.clone(), bind.clone()));
                named_sources.insert(src);
            }
        }
    }
    PassedOn {
        every,
        names,
        named_sources,
    }
}

/// Is this the bare-name alias a `both` receiver registers — a member no caller can observe?
///
/// `data.rs`'s `add_fn` gives ONE `Dynamic` dispatcher two jobs (`if is_both ||
/// overload_label.is_some()`), and only the targets tell them apart:
///
/// * an **overload set** targets free functions (`f_…`), and its dispatcher is the only member
///   carrying the name a consumer writes — `pick`, `scale`. Recording it is REQUIRED; the real
///   overloads live under mangled keys (`f_15integer#integer_pick`) nobody can call.
/// * a **`both` receiver** targets the method (`t_<LEN><Type>_<name>`) it is a second spelling
///   of. @C123 measured `self` and `both` identical across every call spelling — import lists
///   included, once methods were brought in by name — so this alias is not an independent
///   member, and recording it makes the @C123 migration it prescribes read as `removed fn`.
///
/// That is the whole defect: `regex`'s published surface carried `matches · fn · (text: fn) ->
/// unknown` beside `text.matches`, so renaming its receiver — the migration @C123 names this
/// library for — reported an API BREAK against a caller-invisible phantom.
///
/// Filtered HERE and not in [`classify`], which is the canonical def→(kind, name) mapper the LSP
/// outline reuses: this is an api-surface policy, not a naming fact.
fn is_receiver_alias(data: &Data, d: u32) -> bool {
    let def = data.def(d);
    if def.def_type != DefType::Dynamic {
        return false;
    }
    let mut targets = def
        .attributes
        .iter()
        .filter_map(|a| match a.typedef.base() {
            Type::Routine(r) => Some(*r),
            _ => None,
        });
    // Every target a method, and at least one: a dispatcher with no routine target is not a
    // spelling of anything, so it keeps whatever `classify` makes of it.
    let mut any = false;
    for r in &mut targets {
        any = true;
        if r >= data.definitions() || !data.def(r).name.starts_with("t_") {
            return false;
        }
    }
    any
}

/// The surface `(kind, user-facing name)` for a def, or `None` if it is not a standalone
/// surface member (an enum VARIANT — part of its enum's shape — or an internal / unresolved
/// def). Strips loft's internal name encodings — a global fn is `n_<name>`, a method is
/// `t_<LEN><Type>_<method>`, an operator is `Op<Name>` — to the name a reader would write.
///
/// Public because it is the canonical "definition → (display kind, user name)" mapper: the
/// LSP outline (`loft::lsp::outline`) reuses it so the name-decoding lives in exactly one place.
#[must_use]
pub fn classify(data: &Data, d: u32) -> Option<(&'static str, String)> {
    let def = data.def(d);
    let name = def.name.as_str();
    // @PLN165 — a type variable's placeholder and an INSTANCE of a generic type or function
    // are the compiler's: the template stands for every instance (`Grid<T>`, `height`), and a
    // signature names one where it uses it.  A bound's method stub (`T#g2.plus`) is the
    // compiler's stand-in for the bound's requirement, which the interface itself declares.
    if data.is_type_var_placeholder(d)
        || def.instance_of != u32::MAX
        || def.is_instance()
        || Data::is_bound_stub_name(name)
    {
        return None;
    }
    if def.def_type == DefType::TypeTemplate {
        let vars: Vec<&str> = def
            .type_params
            .iter()
            .map(|v| Data::type_var_spelling(&data.def(*v).name))
            .collect();
        let kind = if matches!(def.returned.base(), Type::Enum(..)) {
            "enum"
        } else {
            "struct"
        };
        return Some((kind, format!("{name}<{}>", vars.join(", "))));
    }
    match def.def_type {
        DefType::Function | DefType::Dynamic | DefType::Generic => {
            if let Some(f) = name.strip_prefix("n_") {
                Some(("fn", f.to_string()))
            } else if let Some(k) = Data::split_key(name)
                && k.kind == crate::data::KeyKind::Method
            {
                // `@FR-Op-Name` — an operator is reached by its form, never as `x.plus(…)`.
                let kind = if k.rest.starts_with('#') {
                    "operator"
                } else {
                    "method"
                };
                Some((kind, crate::data::Definition::reader_name_of_key(name)))
            } else if name.starts_with("Op") {
                Some(("operator", name.to_string()))
            } else {
                Some(("fn", name.to_string()))
            }
        }
        DefType::Struct | DefType::TypeTemplate => Some(("struct", name.to_string())),
        DefType::Enum => Some(("enum", name.to_string())),
        DefType::Type => Some(("typedef", name.to_string())),
        DefType::Constant => Some(("constant", name.to_string())),
        DefType::Interface => Some(("interface", name.to_string())),
        DefType::EnumValue | DefType::Vector | DefType::Unknown => None,
    }
}

/// The resolved signature of a member, in the clean user-facing type spelling
/// (`Data::type_name_str` — nullability as `?`, no internal deps). Hidden
/// return-mechanism params are skipped; order follows declaration order (canonical
/// ordering is commit 3).
///
/// Public alongside [`classify`] because the LSP hover (`loft::lsp::symbol_at`)
/// renders the same clean signature the API surface does — one spelling, one home.
#[must_use]
pub fn signature_of(data: &Data, d: u32, kind: &str) -> String {
    let def = data.def(d);
    // A generic type is spelled as its author writes it — `Grid<T>`, `Slot<integer>` — where
    // the key carries the placeholder's number (`T#4`) or an argument's width.
    let generic = |t: &Type| {
        t.any_node(&mut |n| {
            matches!(n.base(), Type::Reference(r, _) | Type::Enum(r, _, _)
                if data.is_type_var_placeholder(*r) || data.def(*r).instance_of != u32::MAX)
        })
    };
    let ty = |t: &Type| {
        // A field stored as the tagged `__nullable<S>` (a recursive struct's `S?`, `@C182`) is
        // spelled as the author wrote it.
        let declared = data.tagged_pointer_type(t).map(|(_, p)| p);
        let t = declared.as_ref().unwrap_or(t);
        if generic(t) {
            t.source_name(data)
        } else {
            data.type_name_str(t)
        }
    };
    // Render a field/parameter list. Skip hidden return-mechanism params and the synthetic
    // `enum` discriminant tag (`enum` is a reserved keyword, never a user field). `sort`
    // CANONICALISES by name: struct/enum fields use NAMED construction, so their order is
    // not part of the API — a reorder is a layout change (commit 5's axis), not an API break,
    // so sorting kills that false diff. Function PARAMS are positional (calls bind by
    // position), so their order IS the API and is preserved (`sort = false`).
    // `defaults` marks a parameter that carries one, as ` = default` — the FACT that it is
    // optional, not the value. That fact is what makes appending one additive
    // (COMPATIBILITY.md § Per-surface: "a new optional parameter"), and without it in the
    // surface the diff cannot tell an optional addition from a required one, which is how a
    // library adopting the idiom loft recommends came to be told it had broken its consumers
    // (loft#1191). Only FN params carry it: a struct's members are parsed back out by
    // `api_diff::members_of` splitting on `:`, and a value after one would read as part of
    // the type. The value itself is deliberately not rendered — see the note on
    // `api_diff::signature_break`.
    // A FIELD (`sort`: a struct's or a variant's member) carries `pub ` when it is `pub`
    // (@C140): losing it breaks every reader outside the file, and `api_diff::split_pub` keeps
    // the marker out of the shape comparison.
    let render = |atts: &[crate::data::Attribute], sort: bool, defaults: bool| -> Vec<String> {
        let mut v: Vec<(&str, String)> = atts
            .iter()
            // A method of a generic struct is a MEMBER of its template (@PLN165 D6), not a
            // field: it is its own surface entry.
            .filter(|a| {
                !a.hidden && a.name != "enum" && !matches!(a.typedef.base(), Type::Routine(_))
            })
            .map(|a| {
                let opt = if defaults && !matches!(a.value, crate::data::Value::Null) {
                    " = default"
                } else {
                    ""
                };
                let vis = if sort && a.pub_field { "pub " } else { "" };
                (
                    a.name.as_str(),
                    format!("{vis}{}: {}{}", a.name, ty(&a.typedef), opt),
                )
            })
            .collect();
        if sort {
            v.sort_by(|a, b| a.0.cmp(b.0));
        }
        v.into_iter().map(|(_, s)| s).collect()
    };
    match kind {
        "fn" | "method" | "operator" => {
            format!(
                "({}) -> {}",
                render(def.attributes(), false, true).join(", "),
                ty(&def.returned)
            )
        }
        "struct" => format!("{{ {} }}", render(def.attributes(), true, false).join(", ")),
        "enum" => {
            // Variants are matched/constructed by name, so variant ORDER is not API either —
            // sort the variants, and each variant's fields, by name (the discriminant value a
            // reorder would shift is a layout concern, commit 5).
            let mut variants: Vec<(String, String)> = Vec::new();
            for v in 0..data.definitions() {
                let vd = data.def(v);
                if vd.parent == d && vd.def_type == DefType::EnumValue {
                    let fields = render(vd.attributes(), true, false);
                    let rendered = if fields.is_empty() {
                        vd.name.clone()
                    } else {
                        format!("{} {{ {} }}", vd.name, fields.join(", "))
                    };
                    variants.push((vd.name.clone(), rendered));
                }
            }
            variants.sort_by(|a, b| a.0.cmp(&b.0));
            let rendered: Vec<String> = variants.into_iter().map(|(_, s)| s).collect();
            format!("{{ {} }}", rendered.join(", "))
        }
        "typedef" => format!("= {}", ty(&def.returned)),
        "constant" => format!(": {}", ty(&def.returned)),
        _ => String::new(),
    }
}

/// Every library def referenced through `d`'s SIGNATURE: a fn's return + params, a typedef's
/// target, and a struct's or a variant's field types.  The body is never followed.  With
/// `pub_fields_only`, a private field is not followed either — outside its file it cannot be
/// read, so its type is not NAMEABLE through it (C140, [`name_only_defs`]).  The API surface
/// follows every field: it lists every field, so that a field gaining `pub` reads as no change
/// to a release's surface rather than as a field added.
fn referenced_defs_of(data: &Data, d: u32, pub_fields_only: bool) -> Vec<u32> {
    let def = data.def(d);
    let mut out = Vec::new();
    collect_type_defs(&def.returned, &mut out); // return / typedef target
    // @PLN187 — the `type` alias a result, a parameter or a field was declared WITH: the type
    // above is the alias's target, and the alias itself is what the signature names.
    // `vector<Handle>` records the alias with its high bit set (`parser::abstract_alias::ELEM`).
    // @PLN187 — every `type` alias a declared result, parameter or field names, by position
    // (`AliasFact`): the type above is the alias's target; the alias is what the signature
    // names.
    let mut aliases = Vec::new();
    def.returned_fact.aliases(&mut aliases);
    let record = matches!(def.def_type, DefType::Struct | DefType::EnumValue);
    for a in def.attributes() {
        if !a.hidden && (!record || !pub_fields_only || a.pub_field) {
            collect_type_defs(&a.typedef, &mut out); // `pub` fields / parameters
            a.fact.aliases(&mut aliases);
        }
    }
    out.extend(
        aliases
            .into_iter()
            .filter(|&a| a < data.definitions() && data.def(a).def_type == DefType::Type),
    );
    // An enum's variants are child defs; their `pub` fields are part of the enum's shape.
    if def.def_type == DefType::Enum {
        for v in 0..data.definitions() {
            let vd = data.def(v);
            if vd.parent == d && vd.def_type == DefType::EnumValue {
                for a in vd.attributes() {
                    if !a.hidden && (!pub_fields_only || a.pub_field) {
                        collect_type_defs(&a.typedef, &mut out);
                    }
                }
            }
        }
    }
    out
}

/// @PLN187 (@C140, @FR-F-Visible) — every type that is NAME ONLY: not `pub`, but named by a `pub` item's
/// signature in its own file, or by a `pub` field of a type visible there — transitively,
/// through type arguments.  Outside its file such a type can be named, passed and stored,
/// never built; it is the `Sealed` tier of [`surface`], computed for every file at once.
/// A signature names only its own file's types into this set: a `pub fn` cannot make
/// another file's private type visible, since it cannot name it.
#[must_use]
pub(crate) fn name_only_defs(data: &Data) -> HashSet<u32> {
    let same_file = |a: u32, b: u32| data.def(a).position.file == data.def(b).position.file;
    let mut out: HashSet<u32> = HashSet::new();
    let mut work: Vec<u32> = (0..data.definitions())
        .filter(|&d| data.def(d).pub_visible && classify(data, d).is_some())
        .collect();
    let mut seen: HashSet<u32> = work.iter().copied().collect();
    while let Some(d) = work.pop() {
        // An instance stands for its template and for its type arguments: `-> Box<Secret>`
        // names `Box` and `Secret`.
        let mut refs = referenced_defs_of(data, d, true);
        let mut i = 0;
        while i < refs.len() {
            if refs[i] < data.definitions() && data.def(refs[i]).instance_of != u32::MAX {
                let def = data.def(refs[i]);
                for a in &def.instance_args {
                    collect_type_defs(a, &mut refs);
                }
                refs[i] = def.instance_of;
            }
            i += 1;
        }
        for r in refs {
            if r < data.definitions()
                && same_file(d, r)
                && classify(data, r).is_some()
                && seen.insert(r)
            {
                // The type of a slot that may be absent (`__nullable<Rec>`) is the compiler's: no
                // one builds it, and what is built into the slot answers for itself (loft#3756).
                if !data.def(r).pub_visible && !data.def(r).name().starts_with("__") {
                    out.insert(r);
                }
                work.push(r);
            }
        }
    }
    out
}

/// Every def of ANOTHER package that a `pub` item of `own` names in its signature: a `pub fn`'s
/// parameters and result, a `pub` record's `pub` fields — through type arguments (`-> Box<T>`
/// names `Box` and `T`).  What a consumer of `own` can be handed, and so store; the layout
/// roots of one package ([`crate::layout_schema::package_roots`]).  A private item, or a
/// private field, names nothing outside its package.
#[must_use]
pub(crate) fn defs_named_by_pub_items(data: &Data, own: &HashSet<u32>) -> HashSet<u32> {
    let mut out = HashSet::new();
    for &d in own {
        if !data.def(d).pub_visible || classify(data, d).is_none() {
            continue;
        }
        let mut refs = referenced_defs_of(data, d, true);
        let mut i = 0;
        while i < refs.len() {
            if refs[i] < data.definitions() && data.def(refs[i]).instance_of != u32::MAX {
                let def = data.def(refs[i]);
                for a in &def.instance_args {
                    collect_type_defs(a, &mut refs);
                }
                refs[i] = def.instance_of;
            }
            i += 1;
        }
        out.extend(refs.into_iter().filter(|r| !own.contains(r)));
    }
    out
}

/// Collect the user-def numbers a `Type` references, recursing through wrappers. Base /
/// scalar / routine / unknown types reference no user def (the `_` arm).
fn collect_type_defs(t: &Type, out: &mut Vec<u32>) {
    match t {
        Type::Reference(n, _) | Type::Enum(n, _, _) => out.push(*n),
        Type::Sorted(n, _, _)
        | Type::Index(n, _, _)
        | Type::Radix(n, _, _)
        | Type::Trie(n, _, _)
        | Type::Hash(n, _, _) => out.push(*n),
        Type::Vector(b, _) | Type::Optional(b) | Type::RefVar(b) | Type::Rewritten(b) => {
            collect_type_defs(b, out);
        }
        Type::Iterator(a, b, _) => {
            collect_type_defs(a, out);
            collect_type_defs(b, out);
        }
        Type::Function(ps, r, ..) => {
            for p in ps {
                collect_type_defs(p, out);
            }
            collect_type_defs(r, out);
        }
        Type::Tuple(es) => {
            for e in es {
                collect_type_defs(e, out);
            }
        }
        _ => {}
    }
}
