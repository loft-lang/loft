// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I70 — Database (alloc/persistence/journal/snapshot): the layout identity's schema half

//! The half of a store's layout identity only the compiler can answer: the DEF-level
//! nullability schema and the program's root types, both read from the IR.  Classifying a
//! sidecar, reading and writing it stay in `schema_sidecar`, which a compiled program links
//! (@PLN191).

use crate::database::Stores;
use crate::schema_sidecar::{LayoutIdentity, SCHEMA_MARKER};

/// @PLN102 arc-E F9 — build the identity WITH the DEF-level nullability schema
/// (`Data` available: the CLI `loft layout` / api-surface sites). Two identical
/// byte layouts that differ only in a full-width `τ` vs `τ?` field now differ
/// in `schema`, so `schema_sidecar::classify` refuses the raw handoff.
#[must_use]
pub fn of_scoped(stores: &Stores, roots: &[u16], data: &crate::data::Data) -> LayoutIdentity {
    let (root, facts) = LayoutIdentity::root_and_facts(stores, roots);
    LayoutIdentity {
        layout_hash: stores.layout_algo_hash(roots),
        dump: stores.layout_dump(roots),
        schema: nullability_schema(data, roots),
        root,
        facts,
        slot: None,
        version: String::new(),
        sources: String::new(),
    }
}

/// @PLN102 arc-E F9 — the DEF-level nullability signature of `roots`: for each root
/// type, the names of its `Optional` (nullable) fields. This is the fact the storage
/// layout DROPS for full-width types (`integer` vs `integer?` share a byte layout, so
/// the same `dump`), which makes a raw handoff between them unsafe. Since every
/// user-declared type is a root ([`program_roots`]), a per-root-type signature covers
/// the whole surface without a closure walk. Sorted for determinism. ALWAYS non-empty
/// (a `SCHEMA_MARKER` version header leads it) so that an all-non-null program's schema
/// is "computed, no nullable fields" — DISTINCT from the empty string, which means
/// "schema ABSENT" (a pre-F9 sidecar, or an identity built without `Data`) and is
/// grandfathered in `schema_sidecar::classify`. Narrow nullable fields already differ in the `dump`
/// (the `null=` token), so this only becomes load-bearing for the full-width case.
#[must_use]
pub fn nullability_schema(data: &crate::data::Data, roots: &[u16]) -> String {
    use crate::data::Type;
    let rootset: std::collections::HashSet<u16> = roots.iter().copied().collect();
    let mut entries: Vec<String> = Vec::new();
    for d_nr in 0..data.definitions() {
        let def = data.def(d_nr);
        if def.known_type == u16::MAX || !rootset.contains(&def.known_type) {
            continue;
        }
        let mut nullable: Vec<&str> = def
            .attributes
            .iter()
            .filter(|a| matches!(a.typedef, Type::Optional(_)))
            .map(|a| a.name.as_str())
            .collect();
        if !nullable.is_empty() {
            nullable.sort_unstable();
            entries.push(format!("{}:{}", def.name, nullable.join(",")));
        }
    }
    entries.sort_unstable();
    // The marker leads so a NO-nullable-fields program is "computed empty" (non-empty
    // string), never confused with an ABSENT schema (the empty string).
    if entries.is_empty() {
        SCHEMA_MARKER.to_string()
    } else {
        format!("{SCHEMA_MARKER};{}", entries.join(";"))
    }
}

/// The user-defined struct / enum types of a program — the roots of its layout
/// identity. Stdlib types are excluded (the layout closure pulls in whatever
/// base / collection types they reference). Feed these to `LayoutIdentity::of`
/// to build the identity the baseline (Phase F) or the `.dschema` (Phase D) records.
#[must_use]
pub fn program_roots(data: &crate::data::Data) -> Vec<u16> {
    root_defs(data)
        .map(|d_nr| data.def(d_nr).known_type)
        .collect()
}

/// The roots of ONE package's layout identity: the struct / enum types declared in a file under
/// `own_dir`, and the types of other packages its `pub` items name — taken or answered by a
/// `pub fn`, or held in a `pub` field.  A dependency's record that no `pub` item names is that
/// dependency's own layout, held against its own data floor: counting it here made a
/// dependency's declared break read as a break of every dependent (LIBRARY_DEPENDENCIES.md
/// § What moves, 3).  A type an own record holds in any field is still reached, through the
/// layout closure of that record.  A record the package hands on with `pub use` (`entry` is its
/// entry file) is the package's own surface (@C98), so it is a root too: its reshape in the
/// other package is a layout change of this one.
#[must_use]
pub fn package_roots(data: &crate::data::Data, own_dir: &std::path::Path, entry: &str) -> Vec<u16> {
    let own_dir = crate::file_access::plain_canonical(own_dir);
    let mut under: std::collections::HashMap<String, bool> = std::collections::HashMap::new();
    let mut own = |d: u32| {
        let file = data.def(d).position.file.as_str().to_string();
        *under.entry(file).or_insert_with_key(|f| {
            crate::file_access::plain_canonical(std::path::Path::new(f)).starts_with(&own_dir)
        })
    };
    let owned: std::collections::HashSet<u32> =
        (0..data.definitions()).filter(|&d| own(d)).collect();
    let named = crate::api_surface::defs_named_by_pub_items(data, &owned);
    let passed = crate::api_surface::passed_on(data, entry);
    let handed_on = |d: u32| {
        data.def(d).pub_visible
            && (passed.every.contains(&data.def(d).source) || passed.names.contains_key(&d))
    };
    root_defs(data)
        .filter(|&d| owned.contains(&d) || named.contains(&d) || handed_on(d))
        .map(|d_nr| data.def(d_nr).known_type)
        .collect()
}

/// The user-declared struct / enum definitions [`program_roots`] and [`package_roots`] choose from.
fn root_defs(data: &crate::data::Data) -> impl Iterator<Item = u32> + '_ {
    use crate::data::DefType;
    (0..data.definitions()).filter(move |&d_nr| {
        let def = data.def(d_nr);
        matches!(def.def_type, DefType::Struct | DefType::Enum)
                // User-declared types have plain-identifier names. Compiler-
                // generated ones (`__tuple<…>`, `main_vector<…>`, closures) carry
                // `__` or a `<…>` instantiation suffix; the layout closure reaches
                // them via the user types that use them, so they aren't roots.
                && !def.name.starts_with("__")
                && !def.name.contains('<')
                && !crate::file_access::is_stdlib_source(def.position.file.as_str())
                && def.known_type != u16::MAX
    })
}

/// The roots of a release baseline: the user types whose values outlive the program
/// (`Data::surviving`), or every user type ([`program_roots`]) when that set is unknown.
#[must_use]
pub fn surviving_roots(data: &crate::data::Data) -> Vec<u16> {
    let all = program_roots(data);
    match &data.surviving {
        None => all,
        Some(set) => all
            .into_iter()
            .filter(|t| set.iter().any(|d| data.def(*d).known_type == *t))
            .collect(),
    }
}

/// Whether the struct named `tp` outlives the program (`Data::surviving`; all do when unknown).
fn survives(data: &crate::data::Data, tp: &str) -> bool {
    data.surviving
        .as_ref()
        .is_none_or(|set| set.contains(&data.def_nr(tp)))
}

// ── @PLN196 step 9: where a computed field's value comes from ──────────────────────────────

/// `@FR-L-Upgrade-Source` — the sources section of a project baseline: per field of a user
/// struct whose default reads the record, the stored fields it reads and the release that first
/// recorded the line.  `previous` is the baseline being replaced: a line it already had keeps
/// its release, so the section says when a value started being computed from its sources, not
/// when the baseline was last accepted.  `version` is this release (empty: none recorded).
#[must_use]
pub fn render_sources(data: &crate::data::Data, previous: &str, version: &str) -> String {
    let recorded: std::collections::BTreeMap<&str, &str> = previous
        .lines()
        .filter_map(|l| l.split_once(" since "))
        .collect();
    let mut out = String::new();
    for ((tp, field), paths) in &data.default_sources {
        let d_nr = data.def_nr(tp);
        if d_nr == u32::MAX
            || crate::file_access::is_stdlib_source(data.def(d_nr).position.file.as_str())
            || !survives(data, tp)
        {
            continue;
        }
        let head = format!("{tp}.{field} <- {}", paths.join(", "));
        let since = recorded.get(head.as_str()).copied().unwrap_or(version);
        out.push_str(&head);
        if !since.is_empty() {
            out.push_str(" since ");
            out.push_str(since);
        }
        out.push('\n');
    }
    out
}

/// `@FR-L-Upgrade-Source` — what a build would lose of the values its baseline's computed
/// fields were made from: for each sources line whose struct and field still exist while at
/// least one source field is absent from this build, a sentence naming the dropped field, the
/// computed one, and the two cures — an `upgrade` routine for the struct, or a floor
/// (`data_compatible_with`) at or above the release that started computing it.  Each
/// refusal is at the computed field (`Item.count`).  Empty when nothing is lost.
///
/// `routines` names the structs the build has an `upgrade` routine for.
#[must_use]
pub fn lost_sources(
    data: &crate::data::Data,
    sources: &str,
    release: &crate::database::Release,
    routines: &[String],
) -> Vec<Refused> {
    use crate::data::{DefType, Type};
    let floor = crate::database::version_triple(&release.oldest);
    // The struct field a path stops resolving at (`Inner.label`), or `None` when it resolves.
    let broken = |mut d_nr: u32, path: &str| -> Option<String> {
        let segs: Vec<&str> = path.split('.').collect();
        for (i, seg) in segs.iter().enumerate() {
            let a = data.attr(d_nr, seg);
            if a == usize::MAX {
                return Some(format!("{}.{seg}", data.def(d_nr).name()));
            }
            if i + 1 < segs.len() {
                match data.attr_type(d_nr, a).base() {
                    Type::Reference(next, _) if data.def_type(*next) == DefType::Struct => {
                        d_nr = *next;
                    }
                    _ => return None,
                }
            }
        }
        None
    };
    let mut out = Vec::new();
    for line in sources.lines() {
        let (head, since) = line.split_once(" since ").unwrap_or((line, ""));
        let Some((target, paths)) = head.split_once(" <- ") else {
            continue;
        };
        let Some((tp, field)) = target.split_once('.') else {
            continue;
        };
        let d_nr = data.def_nr(tp);
        if d_nr == u32::MAX
            || data.def_type(d_nr) != DefType::Struct
            || data.attr(d_nr, field) == usize::MAX
            || routines.iter().any(|r| r == tp)
            || !survives(data, tp)
        {
            continue; // gone with its value, or carried by the type's routine
        }
        if let (Some(f), Some(s)) = (floor, crate::database::version_triple(since))
            && f >= s
        {
            continue; // every store this build reads already holds the computed value
        }
        for path in paths.split(", ") {
            let Some(dropped) = broken(d_nr, path) else {
                continue;
            };
            let from = if since.is_empty() {
                "the baseline".to_string()
            } else {
                since.to_string()
            };
            let floor_cure = if since.is_empty() {
                "record releases in loft.toml".to_string()
            } else {
                format!("raise `data_compatible_with` to \"{since}\"")
            };
            out.push(Refused {
                at: target.to_string(),
                text: format!(
                    "{dropped} is dropped, and {from} computes {target} from it: a store older \
                     than that holds no {target} and would lose the value — write \
                     `fn upgrade(from: Release, old: <the old fields>, item: {tp})`, or \
                     {floor_cure}"
                ),
            });
        }
    }
    out
}

/// What a store written with the project's release baseline (`layout.lock`) does on its way
/// into this program: the changes it goes through, and the refusals that would stop it.
#[derive(Debug, Default)]
pub struct UpgradeReport {
    /// Each change a converting load makes, in words.
    pub changes: Vec<String>,
    /// Each change no load can carry.
    pub refused: Vec<Refused>,
}

/// One change no load can carry.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Refused {
    /// The field path it is about, from a stored type's name (`Item.count`, `World.items[].x`).
    pub at: String,
    /// What is refused and how to cure it, as a sentence.
    pub text: String,
}

/// The upgrade from the baseline recorded in `project` to this program — the one answer
/// `loft layout check` prints and the parser's `layout-upgrade-refused` warning shows
/// (`@FR-L-Upgrade-Source`, `@FR-L-Upgrade-Routine`).  `Ok(None)`: no baseline, or one this
/// program matches.  `routines` is the program's `upgrade` routines
/// (`Parser::upgrade_routines`, which the caller asks: this layer names no parser).
///
/// # Errors
/// A baseline this version of loft cannot read, in words.
pub fn baseline_report(
    project: &std::path::Path,
    stores: &Stores,
    data: &crate::data::Data,
    release: &crate::database::Release,
    routines: &crate::database::Routines,
) -> Result<Option<UpgradeReport>, String> {
    use crate::database::LayoutDesc;
    use crate::schema_sidecar::{self as ss, SchemaVerdict};
    let Some(text) = ss::read_baseline(project) else {
        return Ok(None);
    };
    let roots = surviving_roots(data);
    let identity = of_scoped(stores, &roots, data);
    // A baseline is read with no release floor: it is this project's own earlier release.
    match ss::verdict_for_sidecar_text(&text, &identity, &crate::database::Release::default()) {
        SchemaVerdict::Changed(_) => {}
        SchemaVerdict::Unreadable => {
            return Err(
                "the baseline is unreadable — delete `layout.lock` and accept again".into(),
            );
        }
        _ => return Ok(None),
    }
    let baseline = LayoutIdentity::from_sidecar(&text)
        .ok_or_else(|| "the baseline is not a layout file".to_string())?;
    let mut old = LayoutDesc::from_dump(&baseline.dump)?;
    old.apply_facts(&baseline.facts)?;
    let (mut changes, map_refused) =
        stores.baseline_upgrade(&old, &baseline.version, &roots, routines);
    let mut refused: Vec<Refused> = map_refused
        .into_iter()
        .map(|r| Refused {
            text: format!("{} — {}", r.path, r.reason),
            at: r.path,
        })
        .collect();
    let new_names: std::collections::BTreeSet<&str> = roots
        .iter()
        .map(|r| stores.types[*r as usize].name.as_str())
        .collect();
    for (id, name) in &old.names {
        let user = !matches!(
            old.nodes.get(id),
            Some(crate::database::LayoutNode::Base(_))
        ) && name.chars().next().is_some_and(char::is_uppercase)
            && !name.contains("::");
        if user && !new_names.contains(name.as_str()) && !stores.names.contains_key(name) {
            changes.push(format!(
                "{name} is gone: a store whose root is a `{name}` cannot be read"
            ));
        }
    }
    let named: Vec<String> = routines
        .keys()
        .map(|t| stores.types[*t as usize].name.clone())
        .collect();
    refused.extend(lost_sources(data, &baseline.sources, release, &named));
    changes.sort();
    changes.dedup();
    refused.sort_by(|a, b| a.text.cmp(&b.text));
    refused.dedup();
    if changes.is_empty() && refused.is_empty() {
        return Ok(None);
    }
    Ok(Some(UpgradeReport { changes, refused }))
}
