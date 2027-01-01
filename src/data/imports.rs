// Copyright (c) 2022 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I62 — IR data model, imports and visibility

//! What a source may name: the visibility of a definition, the qualifier or `use` that would reach
//! one it may not, and the names an import binds, twice or ambiguously included.

use super::{
    AliasView, AppliedImport, Data, DefType, KeyKind, STD_SOURCE, SourceView, TV_SELECT, Type,
    Value, is_keyed,
};
use std::collections::HashSet;

impl Data {
    /// #271: true if some source defines `name` as a NON-`pub` struct/enum type.
    /// A consumer that `use`s a library only imports the library's `pub` names
    /// (`import_all`), so brace-constructing a private library type resolves to
    /// no definition — letting the parser explain "it's private" instead of a
    /// baffling `Expect token ;` at the `{`.
    pub fn has_private_type(&self, name: &str) -> bool {
        // Over the definitions, cheapest test first: the kind and the visibility are a byte
        // each, and only a private type's name is ever compared.  Asked once per unresolved
        // struct literal, and a walk over the name index compared every name in the program
        // first (1.9 % of a compile of the front-end corpus).
        self.definitions.iter().any(|d| {
            matches!(d.def_type, DefType::Struct | DefType::Enum)
                && !d.pub_visible
                && d.name == name
        })
    }

    /// Import all names from `lib_source` into `into_source`.
    /// Names already present in `into_source` (local definitions) are kept unchanged.
    /// The per-source name-visibility picture: one [`SourceView`] per source that has
    /// any definition or any reachable name, plus every import [`AliasView`].
    ///
    /// This is the state that decides whether an unqualified name resolves, and until
    /// now nothing could look at it: diagnosing why a `use`d library's function was
    /// unknown at a debugger frame took an `eprintln!` in the parser printing
    /// `source_nr(0..3, name)` and a rebuild (@PLN120 E.4).  An alias here is a
    /// `def_names` entry whose source differs from the definition's own — read off the
    /// table itself, so a rebuild that drops aliases shows as an empty list rather
    /// than as a call that mysteriously fails.
    #[must_use]
    pub fn resolution_view(&self) -> (Vec<SourceView>, Vec<AliasView>) {
        let mut defined: std::collections::BTreeMap<u16, usize> = std::collections::BTreeMap::new();
        let mut visible: std::collections::BTreeMap<u16, usize> = std::collections::BTreeMap::new();
        let mut file_of: std::collections::BTreeMap<u16, String> =
            std::collections::BTreeMap::new();
        for d in &self.definitions {
            *defined.entry(d.source).or_default() += 1;
            let f = &d.position.file;
            if !f.is_empty() {
                file_of.entry(d.source).or_insert_with(|| f.to_string());
            }
        }
        let mut aliases = Vec::new();
        for (name, src, def_nr) in self.def_names.iter() {
            *visible.entry(src).or_default() += 1;
            let own = self
                .definitions
                .get(def_nr as usize)
                .map_or(src, |d| d.source);
            if own != src {
                aliases.push(AliasView {
                    name: name.to_string(),
                    into_source: src,
                    from_source: own,
                    def_nr,
                });
            }
        }
        aliases.sort_by(|a, b| {
            (a.into_source, &a.name, a.from_source).cmp(&(b.into_source, &b.name, b.from_source))
        });
        // Library name per source, so a `use`d source is identifiable by the name the
        // program wrote rather than only by path.
        let mut lib_of: std::collections::BTreeMap<u16, String> = std::collections::BTreeMap::new();
        for (lib, src) in &self.use_names {
            lib_of.entry(*src).or_insert_with(|| lib.clone());
        }
        let mut srcs: Vec<u16> = defined.keys().chain(visible.keys()).copied().collect();
        srcs.sort_unstable();
        srcs.dedup();
        let views = srcs
            .into_iter()
            .map(|nr| {
                let name = match (lib_of.get(&nr), file_of.get(&nr)) {
                    (Some(lib), Some(f)) => format!("{lib} ({f})"),
                    (Some(lib), None) => lib.clone(),
                    (None, Some(f)) => f.clone(),
                    (None, None) => "<unknown>".to_string(),
                };
                SourceView {
                    nr,
                    name,
                    defined: defined.get(&nr).copied().unwrap_or(0),
                    visible: visible.get(&nr).copied().unwrap_or(0),
                }
            })
            .collect();
        (views, aliases)
    }

    /// Where `name` is defined and from which sources it is reachable — the
    /// `--why <name>` query.  Returns `(def_nr, own_source, reachable_from)`, with
    /// `reachable_from` carrying `true` when the entry is the definition's own source
    /// and `false` when it is an import alias.  `None` when no source can see it,
    /// which is itself the answer to "why can't I call this".
    #[must_use]
    pub fn visibility_of(&self, name: &str) -> Option<(u32, u16, Vec<(u16, bool)>)> {
        // Functions are stored under the `n_` prefix; accept either spelling.
        let keys = [name.to_string(), format!("n_{name}")];
        let mut def_nr = None;
        let mut reachable: Vec<(u16, bool)> = Vec::new();
        for k in &keys {
            for (_, src, nr) in self.def_names.iter().filter(|(n, _, _)| n == k) {
                let own = self.definitions.get(nr as usize).map_or(src, |d| d.source);
                if own == src && def_nr.is_none() {
                    def_nr = Some((nr, own));
                }
                reachable.push((src, own == src));
            }
        }
        reachable.sort_unstable();
        let (nr, own) = def_nr.or_else(|| {
            // Visible only as an alias (its own source is not in the table) — still
            // report it, using the first alias's target.
            reachable.first().map(|&(src, _)| {
                let nr = keys.iter().find_map(|k| self.def_names.get(k, src));
                (nr.unwrap_or(u32::MAX), src)
            })
        })?;
        Some((nr, own, reachable))
    }

    /// Note a bare `use <qualifier>;` in `into_source`.
    pub fn record_bare_use(&mut self, into_source: u16, qualifier: &str, lib_source: u16) {
        let entry = (into_source, qualifier.to_string(), lib_source);
        if !self.bare_uses.contains(&entry) {
            self.bare_uses.push(entry);
        }
    }

    /// Note qualifier `qualifier` bound onto `lib_source` by a `use` in `into_source` that
    /// is not bare: one with a spec (`use m::*;`) or an alias (`use m as q;`).
    pub fn record_spec_qualifier(&mut self, into_source: u16, qualifier: &str, lib_source: u16) {
        let entry = (into_source, qualifier.to_string(), lib_source);
        if !self.spec_qualifiers.contains(&entry) {
            self.spec_qualifiers.push(entry);
        }
    }

    /// The qualifier `into_source` names `lib_source` by through a bare `use`, if it has one.
    #[must_use]
    pub fn bare_use_qualifier(&self, into_source: u16, lib_source: u16) -> Option<&str> {
        self.bare_uses
            .iter()
            .find(|(into, _, lib)| *into == into_source && *lib == lib_source)
            .map(|(_, q, _)| q.as_str())
    }

    /// The qualifier of a library `into_source` imported with a bare `use`, and that
    /// declares a public `name` (a type, constant or function), or `None`.  A bare `use`
    /// brings in only the qualifier (@C98), so this answers "is this unresolved name
    /// one the program can reach as `<qualifier>::name`?".
    #[must_use]
    pub fn bare_use_provider(&self, name: &str, into_source: u16) -> Option<&str> {
        // Asked for every unresolved name, forward references in pass 1 included, so a
        // file with no bare `use` answers before anything is allocated.
        if !self
            .bare_uses
            .iter()
            .any(|(into, _, _)| *into == into_source)
        {
            return None;
        }
        let fn_key = format!("n_{name}");
        self.bare_uses
            .iter()
            .filter(|(into, _, _)| *into == into_source)
            .find(|&&(_, _, lib)| {
                lib != u16::MAX
                    && [name, fn_key.as_str()]
                        .iter()
                        .any(|key| self.exported(key, lib).is_some())
            })
            .map(|(_, q, _)| q.as_str())
    }

    /// A library `into_source` imports that uses `name` without passing it on: `(the
    /// library's qualifier, the qualifier it would `pub use` to pass the name on)`.  A
    /// plain `use` binds for the importing file's own use only (@C98), so a facade that
    /// wrote `use math;` where it meant `pub use math::*;` answers here — whether its
    /// `use` was a wildcard that kept the name, or bare and never took it.
    #[must_use]
    pub fn hidden_import_provider(
        &self,
        name: &str,
        into_source: u16,
    ) -> Option<(String, String, Option<String>)> {
        if !self.imports_into(into_source) {
            return None;
        }
        let fn_key = format!("n_{name}");
        let mut libs: Vec<u16> = self
            .applied
            .iter()
            .filter(|imp| imp.into_source == into_source)
            .map(|imp| imp.lib_source)
            .chain(
                self.bare_uses
                    .iter()
                    .filter(|(into, _, _)| *into == into_source)
                    .map(|&(_, _, lib)| lib),
            )
            .collect();
        // A library reached through a `pub use` is one the program imports too, so the
        // one that kept the name may sit below a facade: `moros_sim` passes `player` on,
        // and `player`'s plain `use moros_render::*;` is where `hex_to_world` stopped.
        // Nearest first, so the library the program named answers before its modules.
        let mut i = 0;
        while i < libs.len() {
            let lib = libs[i];
            for imp in &self.applied {
                if imp.public && imp.into_source == lib && !libs.contains(&imp.lib_source) {
                    libs.push(imp.lib_source);
                }
            }
            i += 1;
        }
        for lib in libs {
            let Some(via) = self.qualifier_of(lib) else {
                continue;
            };
            for key in [name, fn_key.as_str()] {
                if let Some(&(_, from)) = self
                    .private_imports
                    .get(&lib)
                    .and_then(|keys| keys.get(key))
                    && let Some(q) = self.qualifier_of(from)
                {
                    let module = q.rsplit("::").next().unwrap_or(&q).to_string();
                    return Some((via, module, self.writable_qualifier(&q, from)));
                }
            }
            let bare_hit = self.bare_uses.iter().find(|&&(into, _, from)| {
                into == lib
                    && from != u16::MAX
                    && [name, fn_key.as_str()]
                        .iter()
                        .any(|key| self.exported(key, from).is_some())
            });
            if let Some((_, q, from)) = bare_hit {
                return Some((via, q.clone(), self.writable_qualifier(q, *from)));
            }
        }
        None
    }

    /// `q` as a qualifier the reader can WRITE for `source`: one segment (a `a::b::name` path
    /// does not parse), and naming that source rather than a same-named module of another
    /// package.  `None` when there is no such spelling — the cure is then the facade's.
    fn writable_qualifier(&self, q: &str, source: u16) -> Option<String> {
        (!q.contains("::") && self.get_source(q) == source).then(|| q.to_string())
    }

    /// The `use` name a source is known by, shortest first, or `None`.
    pub(crate) fn qualifier_of(&self, source: u16) -> Option<String> {
        self.use_names
            .iter()
            .filter(|&(_, &s)| s == source)
            .map(|(n, _)| n)
            .min_by_key(|n| (n.contains("::"), n.len()))
            .cloned()
    }

    /// The error for a name a library in between uses but does not pass on.
    #[must_use]
    ///
    /// `module` is the module as `via` names it, for the `pub use` cure; `writable` the
    /// qualifier the reader can write, when there is one.  Without one the only cure is
    /// `via`'s: a same-named module in another package takes the short name, and a two-step
    /// `via::module::name` path does not parse.
    pub fn hidden_import_cure(
        what: &str,
        name: &str,
        via: &str,
        module: &str,
        writable: Option<&str>,
    ) -> String {
        match writable {
            Some(q) => format!(
                "{what} {name} — `{via}` uses it from `{q}` but does not pass it on, because a \
                 plain `use` binds for its own file only: write `{q}::{name}`, or have `{via}` \
                 pass it on with `pub use {module}::({name});`"
            ),
            None => format!(
                "{what} {name} — `{via}` uses it from its module `{module}` but does not pass it \
                 on, and that module has no name this file can write: have `{via}` pass it on \
                 with `pub use {module}::({name});`"
            ),
        }
    }

    /// Does `source` import anything — a `use` that bound names, or a bare one?
    #[must_use]
    pub fn imports_into(&self, source: u16) -> bool {
        self.applied.iter().any(|imp| imp.into_source == source)
            || self.bare_uses.iter().any(|(into, _, _)| *into == source)
    }

    /// The error for a name that does not resolve because of how it was imported (@C98),
    /// or `None` when the imports do not explain it: a bare `use` that brings in only the
    /// qualifier, or a library in between that uses the name without passing it on.
    #[must_use]
    pub fn import_cure(&self, what: &str, name: &str, source: u16) -> Option<String> {
        if let Some(q) = self.bare_use_provider(name, source) {
            return Some(Self::bare_use_cure(what, name, q));
        }
        if let Some(msg) =
            self.hidden_import_provider(name, source)
                .map(|(via, module, writable)| {
                    Self::hidden_import_cure(what, name, &via, &module, writable.as_deref())
                })
        {
            return Some(msg);
        }
        self.unimported_provider(what, name, source)
            .map(|q| Self::unimported_cure(what, name, &q))
    }

    /// loft#1769 — a LOADED library or module that passes on `name` publicly while nothing
    /// this file imports passes it on to here: the qualifier to import it by, or `None`.
    ///
    /// The providers above look one step down this file's imports (and through `pub use`
    /// chains).  A name two plain imports deep — `render` does `use graphics::*;`, and
    /// `graphics` does `use mesh3d::*;` for its own use — stops at neither step, so the
    /// reader got a bare "Undefined type Mesh — did you mean 'hash'?" while `mesh3d` was
    /// loaded and `use mesh3d::*;` is the whole cure.
    ///
    /// Only a definition of the kind `what` asks about counts (a type for a type, a
    /// function for a function, a constant for a variable), and only when exactly one
    /// definition answers: two libraries passing on different `name`s is not a cure.
    /// Between sources passing on the same definition, a FACADE that re-exports it wins
    /// over the module that declares it — the package name is what a consumer imports.
    #[must_use]
    pub fn unimported_provider(&self, what: &str, name: &str, into_source: u16) -> Option<String> {
        // Asked for every unresolved name, pass-1 forward references included, so the path
        // that finds nothing allocates nothing: the kind is read off `what` in place and the
        // `n_` key is built only for a function.
        let has = |w: &str| what.contains(w);
        let (types, function, variable) = (
            has("type") || has("Type") || has("enum"),
            has("function"),
            has("variable"),
        );
        let kind_fits = |d: u32| {
            let t = &self.definitions[d as usize].def_type;
            if types {
                matches!(
                    t,
                    DefType::Struct
                        | DefType::Enum
                        | DefType::Type
                        | DefType::TypeTemplate
                        | DefType::Interface
                )
            } else if function {
                matches!(t, DefType::Function | DefType::Dynamic | DefType::Generic)
            } else if variable {
                matches!(t, DefType::Constant)
            } else {
                !matches!(t, DefType::Unknown)
            }
        };
        let fn_key = if function || !(types || variable) {
            Some(format!("n_{name}"))
        } else {
            None
        };
        // The one definition every hit must agree on, and the best (qualifier, source) so far.
        let mut def: Option<u32> = None;
        let mut best: Option<(bool, &str, u16)> = None;
        for (q, &src) in &self.use_names {
            if src == into_source
                || src == STD_SOURCE
                || src == u16::MAX
                || q.is_empty()
                || q == "std"
            {
                continue;
            }
            for key in std::iter::once(name).chain(fn_key.as_deref()) {
                let Some(d) = self.exported(key, src).filter(|&d| kind_fits(d)) else {
                    continue;
                };
                if q.contains("::") || self.get_source(q) != src {
                    continue; // not a qualifier this file can write (`writable_qualifier`)
                }
                if def.is_some_and(|x| x != d) {
                    return None; // two libraries pass on different definitions: no cure
                }
                def = Some(d);
                // A facade that re-exports the name outranks the module declaring it.
                let rank = (src == self.definitions[d as usize].source, q.as_str(), src);
                if best.is_none_or(|b| (rank.0, rank.1.len(), rank.1) < (b.0, b.1.len(), b.1)) {
                    best = Some(rank);
                }
            }
        }
        best.map(|b| b.1.to_string())
    }

    /// The error for a name a loaded library passes on but this file does not import
    /// (see [`Self::unimported_provider`]).
    #[must_use]
    pub fn unimported_cure(what: &str, name: &str, q: &str) -> String {
        format!(
            "{what} {name} — it is in `{q}`, which nothing this file imports passes on: \
             import it with `use {q}::({name});` or `use {q}::*;`, or write `{q}::{name}` \
             after `use {q};`"
        )
    }

    /// The error for a name a bare `use` did not bring in: `what` is the message's
    /// head (`Unknown function`, `Undefined type`, …), `q` the library's qualifier.
    #[must_use]
    pub fn bare_use_cure(what: &str, name: &str, q: &str) -> String {
        format!(
            "{what} {name} — it is in `{q}`, and a bare `use {q};` brings in only the \
             `{q}::` qualifier: write `{q}::{name}`, or import the name with `use {q}::({name});`"
        )
    }

    /// Retain one applied import for [`rebuild_indices`](Self::rebuild_indices) to
    /// replay.  Idempotent — re-applying the same `use` does not grow the list.
    fn remember_import(
        &mut self,
        lib_source: u16,
        into_source: u16,
        name: Option<(String, String)>,
        public: bool,
    ) {
        let entry = AppliedImport {
            lib_source,
            into_source,
            name,
            public,
        };
        if !self.applied.contains(&entry) {
            self.applied.push(entry);
        }
    }

    /// Re-apply every retained import.  Called at the end of a `def_names` rebuild,
    /// which can only reconstruct each definition under its OWN source and so drops
    /// the cross-source aliases an import creates.
    pub(super) fn replay_imports(&mut self) {
        // `take` drains the list, and `import_all` / `import_name` re-`remember` each
        // entry as they run — so the list is refilled by the replay itself and a LATER
        // rebuild still has it.  Load-bearing: without the re-record, only the first
        // rebuild would restore the aliases.
        self.private_imports.clear();
        for imp in std::mem::take(&mut self.applied) {
            match &imp.name {
                None => self.import_all(imp.lib_source, imp.into_source, imp.public),
                Some((name, bind)) => {
                    self.import_name(imp.lib_source, imp.into_source, name, bind, imp.public);
                }
            }
        }
    }

    pub fn import_all(&mut self, lib_source: u16, into_source: u16, public: bool) {
        self.remember_import(lib_source, into_source, None, public);
        for (name, def_nr) in self.importable_names(lib_source, into_source) {
            if self.hides(&name, into_source, lib_source, def_nr) {
                continue;
            }
            self.note_ambiguity(&name, into_source, def_nr);
            self.bind_import(&name, (into_source, lib_source), def_nr, public, false);
        }
    }

    /// `@FR-Op-Left` — every `use` of a library binds the `operator` definitions it publishes,
    /// whatever its spec: `use time;` brings in only the `time::` qualifier (@C98), and a value
    /// of `time::DateTime` must still answer `<`, `-`, `"{dt}"` and `for … in` with the
    /// operators its package declares, as `dt.year()` answers with its methods through the
    /// type's attribute table.  Bound privately — the importer does not pass them on — and
    /// under their mangled per-type keys, which `@FR-Op-Home` places in the type's own source,
    /// so they cannot take a name the importer could declare.  Each operator site asks by
    /// name (the forms, the overload set, `to_text`, `next`), and this is the one place the
    /// names arrive.
    pub fn import_operators(&mut self, lib_source: u16, into_source: u16) {
        for (name, def_nr) in self.exported_names(lib_source) {
            if self.definitions[def_nr as usize].operator_form {
                self.bind_import(&name, (into_source, lib_source), def_nr, false, true);
            }
        }
    }

    /// Everything `lib_source` passes on to an importer: its own public definitions and
    /// what it `pub use`s — not what a plain `use` bound there for its own use (@C98).
    fn exported_names(&self, lib_source: u16) -> Vec<(String, u32)> {
        self.def_names
            .iter()
            .filter(|&(name, src, def_nr)| {
                src == lib_source
                    && self.passes_on(def_nr)
                    && !self.is_private_import(lib_source, name, def_nr)
            })
            .map(|(name, _, def_nr)| (name.to_string(), def_nr))
            .collect()
    }

    /// The definition `lib_source` passes on under `key`, if any (see [`Self::exported_names`]).
    fn exported(&self, key: &str, lib_source: u16) -> Option<u32> {
        self.def_names
            .get(key, lib_source)
            .filter(|&d| self.passes_on(d) && !self.is_private_import(lib_source, key, d))
    }

    /// `@FR-F-Package` — the file `into_source` was parsed from, when one is recorded: the
    /// importer a `#package` file's sharing is judged against.
    fn importer_file(&self, into_source: u16) -> Option<&str> {
        self.source_file(into_source)
    }

    /// The file `source` was parsed from, when one is recorded.
    #[must_use]
    pub fn source_file(&self, source: u16) -> Option<&str> {
        self.source_files.get(&source).map(|f| f.as_str())
    }

    /// `@FR-F-Package` — is `d_nr`, declared in `lib_source`, reached by `into_source` only
    /// because its file shares its internals with the importer's (not `pub`, a mate)?
    fn shared_with(&self, lib_source: u16, key: &str, d_nr: u32, into_source: u16) -> bool {
        !self.package_files.is_empty()
            && !self.passes_on(d_nr)
            && !self.is_private_import(lib_source, key, d_nr)
            && self.importer_file(into_source).is_some_and(|importer| {
                self.shares_internals(&self.definitions[d_nr as usize].position.file, importer)
            })
    }

    /// What `into_source` may import from `lib_source` under `key`: what the library passes
    /// on, and — to a mate of a `#package` file — that file's own items (`@FR-F-Package`).
    /// A shared item never passes on further: whether a binding re-exports is
    /// [`Self::passes_on`]'s, judged on the definition, so a mate's `pub use` carries only
    /// what is `pub`.
    fn importable(&self, key: &str, lib_source: u16, into_source: u16) -> Option<u32> {
        self.exported(key, lib_source).or_else(|| {
            let d = self.def_names.get(key, lib_source)?;
            self.shared_with(lib_source, key, d, into_source)
                .then_some(d)
        })
    }

    /// Every name [`Self::importable`] answers for a glob `use` of `lib_source`.
    fn importable_names(&self, lib_source: u16, into_source: u16) -> Vec<(String, u32)> {
        let mut names = self.exported_names(lib_source);
        if !self.package_files.is_empty() {
            names.extend(
                self.def_names
                    .iter()
                    .filter(|&(name, src, d)| {
                        src == lib_source && self.shared_with(lib_source, name, d, into_source)
                    })
                    .map(|(name, _, d)| (name.to_string(), d)),
            );
        }
        names
    }

    /// @FR-F-Surface — the error for a qualified `lib::name` that reaches what `lib`
    /// does not pass on, or `None` when `lib` passes it on (or does not have it: absence keeps its own
    /// "no such" message).
    ///
    /// The SAME rule as the glob import — [`Self::exported`]: an item `lib` declares without
    /// `pub`, or a name `lib` holds only through its own plain `use` (@C98), is not part of
    /// `lib`'s surface, so `lib::name` must not reach what `use lib::*` refuses.  The message
    /// carries the one-edit cure: the owner's own qualifier for a name `lib` merely imported,
    /// or `pub` on `lib`'s side for an item it keeps private.
    #[must_use]
    pub fn qualified_refusal(
        &self,
        lib_source: u16,
        lib: &str,
        name: &str,
        user_file: &str,
    ) -> Option<String> {
        self.surface_refusal(
            lib_source,
            lib,
            name,
            user_file,
            &format!("`{lib}::{name}`"),
        )
    }

    /// @FR-F-Surface — the error for `use lib::(name)` naming what `lib` does not pass on, in
    /// the words [`Self::qualified_refusal`] gives `lib::name`: neither spelling reaches it, and
    /// "not found" would send the reader looking for an item `lib` does declare.  `None` when
    /// the library is unnamed here or does not have the name at all.
    #[must_use]
    pub fn import_refusal(&self, lib_source: u16, name: &str, user_file: &str) -> Option<String> {
        let lib = self.qualifier_of(lib_source)?;
        let lib = self.writable_qualifier(&lib, lib_source).unwrap_or(lib);
        self.surface_refusal(
            lib_source,
            &lib,
            name,
            user_file,
            &format!("`use {lib}::({name})`"),
        )
    }

    /// The one home of the surface verdict, quoting the `spelling` that asked.
    fn surface_refusal(
        &self,
        lib_source: u16,
        lib: &str,
        name: &str,
        user_file: &str,
        spelling: &str,
    ) -> Option<String> {
        if lib_source == u16::MAX || lib_source == STD_SOURCE {
            return None;
        }
        let fn_key = format!("n_{name}");
        for key in [name, fn_key.as_str()] {
            let Some(d) = self.def_names.get(key, lib_source) else {
                continue;
            };
            // A pass-1 forward stub (a library parsed after its user, as in a mutual-use
            // pair) is not the item yet and carries no `pub`: judging it would refuse a
            // `pub struct` the second pass finds published.
            if self.exported(key, lib_source).is_some()
                || matches!(self.definitions[d as usize].def_type, DefType::Unknown)
            {
                return None;
            }
            if self.is_private_import(lib_source, key, d) {
                let owner = self
                    .private_imports
                    .get(&lib_source)
                    .and_then(|keys| keys.get(key))
                    .and_then(|&(_, from)| {
                        self.qualifier_of(from)
                            .and_then(|q| self.writable_qualifier(&q, from))
                    });
                return Some(match owner {
                    Some(m) => format!(
                        "{spelling} reaches a name `{lib}` only imports for its own use — \
                         it is `{m}`'s, and `{lib}` does not pass it on.\n  fix: write \
                         `{m}::{name}` after `use {m};` (or pass it on in `{lib}` with \
                         `pub use {m}::({name});`)"
                    ),
                    None => format!(
                        "{spelling} reaches a name `{lib}` only imports for its own use, \
                         and does not pass on.\n  fix: pass it on in `{lib}` with `pub use`"
                    ),
                });
            }
            // `@FR-F-Package` — a mate of a `#package` file reads its items as `pub`.
            if !self.definitions[d as usize].pub_visible
                && !self.shares_internals(&self.definitions[d as usize].position.file, user_file)
            {
                return Some(format!(
                    "`{name}` is not `pub` in `{lib}`, so {spelling} cannot reach it: a \
                     library's surface is its `pub` items.\n  fix: declare it `pub` in `{lib}`, \
                     or use something `{lib}` does publish"
                ));
            }
        }
        None
    }

    fn is_private_import(&self, source: u16, key: &str, def_nr: u32) -> bool {
        self.private_imports
            .get(&source)
            .and_then(|keys| keys.get(key))
            .is_some_and(|&(d, _)| d == def_nr)
            && self
                .source_files
                .get(&source)
                .is_none_or(|f| self.definitions[def_nr as usize].position.file != *f)
    }

    /// A file's place as `#package` compares it: canonical, so `./a.loft`, an absolute path
    /// and a symlinked directory name one file; as written when the file has no place on
    /// disk (a source held in memory).
    fn package_path(file: &str) -> crate::file_access::PathText {
        let path = crate::file_access::PathText::host(file);
        crate::file_access::canonical(&path).unwrap_or(path)
    }

    /// @PLN249 — can a file other than its own call definition `d`?  A `pub` one can, and so
    /// can every definition of a file that says `#package` (`@FR-F-Package`), and an
    /// `operator`, which any file holding a value of its type reaches through the form, never
    /// by name (`@FR-Op-Name`; the `drop` hook ends a value wherever it ends, `@FR-Op-Hook`).
    /// So can a private one that a body copied into other files' units names
    /// ([`Data::copied_callees`]).
    /// A per-file build decides what such a definition is from its own file alone
    /// (`Data::per_file`).  The file is the one the definition stands in: the parser records
    /// a source's file only for some imports (`source_files`), so a `#package` file that uses
    /// nothing would read as sharing nothing.
    #[must_use]
    pub fn callable_elsewhere(&self, d: u32) -> bool {
        let def = self.def(d);
        def.pub_visible
            || def.operator_form
            || self.copied_callees.contains(&d)
            || self.file_shares_package(def.position.file.as_str())
            || self.dispatches_callable(d)
            || def.is_list_form()
            || def.is_link_form()
            || crate::variants::by_value::is_owning_version(self, d)
    }

    /// Is `d` the dispatcher the compiler wrote for an enum's method, one of whose variants'
    /// own can be called from another file?  `m(x)` on the enum is then a call of `d` there.
    /// Read off the variants' member tables: a placed file has them, and no body.
    fn dispatches_callable(&self, d: u32) -> bool {
        let def = self.def(d);
        if def.synthetic != Some("enum_dispatcher") {
            return false;
        }
        let Some(&Type::Enum(e_nr, ..)) = def.attributes.first().map(|a| a.typedef.peel_link())
        else {
            return false;
        };
        let name = def.original_name();
        self.children_of(e_nr).any(|v| {
            let at = self.attr(v, &name);
            at != usize::MAX
                && matches!(self.attr_type(v, at).base(), Type::Routine(m)
                    if self.callable_elsewhere(*m))
        })
    }

    /// Fill [`Data::copied_callees`] from the parsed bodies, in a per-file build.  Every body
    /// that travels, as it is or as text, is read, copied by this program or not: what a file's unit
    /// offers is a fact of the file alone.
    pub fn note_copied_callees(&mut self) {
        if !self.per_file {
            return;
        }
        let mut named = HashSet::new();
        // A closure written in such a body is made again with the copy: its body counts too.
        let mut work: Vec<u32> = (0..self.definitions())
            .filter(|&d| self.body_travels(d) || self.text_travels(d))
            .collect();
        let workers = self.def_number_args();
        while let Some(d) = work.pop() {
            self.body(d).code.walk(&mut |v| {
                let mut name = |f: u32, value: bool| {
                    if f < self.definitions()
                        && self.def(f).def_type == DefType::Function
                        && !self.def(f).is_stdlib()
                        && named.insert(f)
                        && value
                    {
                        work.push(f);
                    }
                };
                let number = |v: &Value| match v {
                    Value::Int(f) | Value::FnRef(f, ..) => u32::try_from(*f).unwrap_or(u32::MAX),
                    _ => u32::MAX,
                };
                match v {
                    Value::Call(f, args) => {
                        name(*f, false);
                        if let Some(w) = workers.get(f).and_then(|&k| args.get(k)) {
                            name(number(w), true);
                        }
                    }
                    Value::FnRef(..) => name(number(v), true),
                    // Which member of the set an instance calls is decided by its types.
                    Value::Block(bl) if bl.name == TV_SELECT => {
                        if let [set, home, Value::Text(called), ..] = &bl.operators[..] {
                            for file in [set, home].map(number) {
                                if file < self.definitions() {
                                    let set = self.source_nr(self.def(file).source, called);
                                    for f in self.set_members(set) {
                                        name(f, false);
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            });
        }
        self.copied_callees = named;
    }

    /// `@FR-F-Package` — does `file` say `#package`?
    #[must_use]
    pub fn file_shares_package(&self, file: &str) -> bool {
        self.package_files
            .contains(&Self::package_path(file).native())
    }

    /// @PLN249 — every qualifier a `use` in file `source` binds, bare or not, with the library
    /// it names: what a placed file binds again.
    #[must_use]
    pub fn qualifiers_of(&self, source: u16) -> Vec<(String, u16)> {
        self.bare_uses
            .iter()
            .chain(&self.spec_qualifiers)
            .filter(|(into, _, _)| *into == source)
            .map(|(_, q, lib)| (q.clone(), *lib))
            .collect()
    }

    /// @PLN249 — the libraries file `source` uses, by a bare `use` or an import, in the order
    /// it named them.
    #[must_use]
    pub fn uses_of(&self, source: u16) -> Vec<u16> {
        let mut out: Vec<u16> = Vec::new();
        let bare = self
            .bare_uses
            .iter()
            .filter(|(into, _, _)| *into == source)
            .map(|(_, _, lib)| *lib);
        let imported = self
            .applied
            .iter()
            .filter(|a| a.into_source == source)
            .map(|a| a.lib_source);
        for lib in bare.chain(imported) {
            if lib != crate::data::STD_SOURCE && lib != source && !out.contains(&lib) {
                out.push(lib);
            }
        }
        out
    }

    /// Is `x.name(…)` on this receiver a standard method the parser answers by its form
    /// (`Parser::field`): `map`, `filter` and `reduce` on a generator or a keyed collection
    /// (`@FR-I-Map`, `@FR-I-Filter`, `@FR-I-Reduce`), whose stdlib declarations are over
    /// `vector<T>`, and `len` on an `index`?
    pub(super) fn answered_by_form(name: &str, receiver: &Type) -> bool {
        let keyed = is_keyed(receiver.peel_link().base());
        match name {
            "map" | "filter" | "reduce" => {
                keyed || matches!(receiver.peel_link().base(), Type::Iterator(..))
            }
            "len" => matches!(receiver.peel_link().base(), Type::Index(..)),
            _ => false,
        }
    }

    /// `@FR-F-Reach` — file `into_source` reaches `lib_source` directly: it wrote a `use` of
    /// it, or, writing none, had it loaded for a qualifier it names.
    pub fn note_reach_edge(&mut self, into_source: u16, lib_source: u16) {
        if !self.reach_edges.contains(&(into_source, lib_source)) {
            self.reach_edges.push((into_source, lib_source));
        }
    }

    /// `@FR-F-Surface` (loft#801, @PLN250) — the type `name` a file that `use`s `source` declares,
    /// bound in `source` as an import of it: a module may name its importer's type.  On the
    /// single walk a body that named it above its declaration left a stub the declaration
    /// adopted, making the two one definition whether the type is `pub` or not; with every
    /// header declared first there is nothing to adopt, so the name is bound here, to the
    /// declaration.  `u32::MAX` when no importer declares such a type.
    pub fn bind_importer_type(&mut self, name: &str, source: u16) -> u32 {
        let mut importers: Vec<u16> = Vec::new();
        let edges = self.reach_edges.iter().map(|&(into, lib)| (into, lib));
        let bare = self.bare_uses.iter().map(|(into, _, lib)| (*into, *lib));
        let applied = self.applied.iter().map(|a| (a.into_source, a.lib_source));
        for (into, lib) in edges.chain(bare).chain(applied) {
            if lib == source && into != source && !importers.contains(&into) {
                importers.push(into);
            }
        }
        for s in importers {
            let Some(d) = self.def_names.get(name, s) else {
                continue;
            };
            let def = &self.definitions[d as usize];
            if def.source != s
                || !matches!(
                    def.def_type,
                    DefType::Struct | DefType::Enum | DefType::Type | DefType::EnumValue
                )
            {
                continue;
            }
            self.def_names.insert_if_absent(name, source, d);
            self.importer_types.push((name.to_string(), source, d));
            return self.def_names.get(name, source).unwrap_or(u32::MAX);
        }
        u32::MAX
    }

    /// `@FR-F-Surface` — the types file `source` names from an importer
    /// ([`Self::bind_importer_type`]): each one's file is no use of `source`'s, yet a build of
    /// `source` alone needs it.
    pub fn importer_types_of(&self, source: u16) -> impl Iterator<Item = u32> + '_ {
        self.importer_types
            .iter()
            .filter(move |(_, s, _)| *s == source)
            .map(|&(_, _, d)| d)
    }

    /// `@FR-F-Surface` — was `d` bound in `source` by [`Self::bind_importer_type`]: a type the
    /// module names from its importer, which the single walk made the module's own by adopting
    /// its stub, so the module reaches its fields as the declaring file does.
    #[must_use]
    pub fn is_importer_type(&self, d: u32, source: u16) -> bool {
        self.importer_types
            .iter()
            .any(|(_, s, x)| *s == source && *x == d)
    }

    /// `@FR-F-Reach` (@C209) — the libraries file `source` reaches: those it names in a `use` (or had
    /// loaded for a qualifier, writing none), and those a library it reaches names in one.
    #[must_use]
    pub fn reached_from(&self, source: u16) -> std::collections::HashSet<u16> {
        let mut seen = std::collections::HashSet::new();
        let mut todo = vec![source];
        while let Some(s) = todo.pop() {
            let auto = self
                .reach_edges
                .iter()
                .filter(|&&(into, _)| into == s)
                .map(|&(_, lib)| lib);
            for lib in self.uses_of(s).into_iter().chain(auto) {
                if seen.insert(lib) {
                    todo.push(lib);
                }
            }
        }
        seen
    }

    /// `#package` (`@FR-F-Package`): `file` shows its internals to the other files of its own
    /// directory.
    pub fn note_package_file(&mut self, file: &str) {
        self.package_files.insert(Self::package_path(file).native());
    }

    /// `@FR-F-Package` — does `owner`, the file that declares an item, show its internals to
    /// `user`, the file that uses it?  Exactly when `owner` says `#package` and `user` sits in
    /// `owner`'s directory or in the one directly above it — the code that composes it.  Not
    /// further up, not below, not a sibling.  The one home of the question; every visibility
    /// refusal asks it after its own "same file" test.
    #[must_use]
    pub fn shares_internals(&self, owner: &str, user: &str) -> bool {
        if self.package_files.is_empty() {
            return false;
        }
        let owner = Self::package_path(owner);
        if !self.package_files.contains(&owner.native()) {
            return false;
        }
        let user = Self::package_path(user);
        let (Some(here), Some(place)) = (owner.parent(), user.parent()) else {
            return false;
        };
        let reaches = |place: &crate::file_access::PathText| {
            *place == here || here.parent().is_some_and(|up| up == *place)
        };
        owner != user && (reaches(&place) || Self::as_tested(&place).is_some_and(|p| reaches(&p)))
    }

    /// `@FR-F-Package` — where a file inside a package's `tests/` (that directory or below
    /// it) reads `#package` sharing from: the `src/` beside that `tests/`.  Tests are part of
    /// the package and not a layer, so depth inside `tests/` walls nothing off.  `None` for a
    /// place outside any `tests/`.
    fn as_tested(place: &crate::file_access::PathText) -> Option<crate::file_access::PathText> {
        let mut dir = Some(place.clone());
        while let Some(d) = dir {
            if d.parts().last().is_some_and(|name| name == "tests") {
                return d.parent().map(|root| root.join("src"));
            }
            dir = d.parent();
        }
        None
    }

    /// Record the file `source` is parsed from (see `source_files`).
    pub fn note_source_file(&mut self, source: u16, file: crate::lexer::FileName) {
        self.source_files.entry(source).or_insert(file);
    }

    /// Bind an imported `def_nr` at `key` in `into_source` — only where the key is free,
    /// or (`over_stub`) holds an unresolved stub — and record whether it passes on.  A
    /// `pub use` of a name a plain `use` already bound makes that binding pass on.
    fn bind_import(
        &mut self,
        key: &str,
        (into_source, lib_source): (u16, u16),
        def_nr: u32,
        public: bool,
        over_stub: bool,
    ) {
        let sitting = self.def_names.get(key, into_source);
        let free = match sitting {
            None => true,
            Some(d) => {
                over_stub && matches!(self.definitions[d as usize].def_type, DefType::Unknown)
            }
        };
        if free {
            self.def_names.insert(key, into_source, def_nr);
        } else if sitting != Some(def_nr) {
            return;
        }
        if public {
            if let Some(keys) = self.private_imports.get_mut(&into_source) {
                keys.remove(key);
            }
        } else if free {
            self.private_imports
                .entry(into_source)
                .or_default()
                .insert(key.to_string(), (def_nr, lib_source));
        }
    }

    /// loft#788 — remember that a second import wanted to bind `name` too.
    ///
    /// Only a collision between two IMPORTS counts. A name already defined in
    /// the importing source is the documented local-wins shadowing (@PLN22
    /// Phase 2), and binding the same definition twice — one package
    /// re-exporting another's, or the same `use` seen twice — is not a
    /// question at all.
    fn note_ambiguity(&mut self, name: &str, into_source: u16, def_nr: u32) {
        let Some(sitting) = self.def_names.get(name, into_source) else {
            return; // nothing there yet: this import wins outright
        };
        if sitting == def_nr || self.definitions[sitting as usize].source == into_source {
            return;
        }
        let losers = self
            .ambiguous
            .entry((name.to_string(), into_source))
            .or_default();
        if !losers.contains(&def_nr) {
            losers.push(def_nr);
        }
    }

    /// loft#788 — the definitions a bare `name` could ALSO have meant in
    /// `source`, or empty when it is unambiguous.
    ///
    /// The winner is not in the list: it is what `def_nr` already answers, and
    /// the caller needs both to name every package in the message.
    #[must_use]
    pub fn ambiguous_with(&self, name: &str) -> &[u32] {
        self.ambiguous
            .get(&(name.to_string(), self.source))
            .map_or(&[][..], Vec::as_slice)
    }

    /// loft#826 — the file that `use`d THIS one and declares `name` itself.
    ///
    /// Imports flow one way: `use helper;` puts helper's public names into the
    /// importer, never the importer's names into helper.  A `use`d file is also
    /// parsed BEFORE the file that used it reaches its own definitions, so a
    /// name the importer declares is not merely out of scope — it does not
    /// exist yet when the used file asks for it.
    ///
    /// Both facts are invisible in the resulting message: `make` is right there
    /// in a sibling file, and "Unknown function make — did you mean 'move'?"
    /// points away from the reason.  This answers the question a diagnostic
    /// needs in order to name the boundary instead: *is the name declared by
    /// someone who imported me?*
    ///
    /// Returns that definition, so the caller can cite the file and line the
    /// author is looking for.  Only a DECLARATION counts, because an importer
    /// that merely re-exports a third package's name is not where the author
    /// should look — the cure there is a `use` of that third package, not the
    /// one this message gives.
    ///
    /// The test is the definition's `position`, not its `source`.  A `source`
    /// says which file first NAMED a type, which is not the same question: the
    /// three `DefType::Unknown` arms in `definitions.rs` let a declaration ADOPT
    /// a stub some other file left behind, upgrading it in place and re-pointing
    /// its `position` while its `source` keeps naming that other file.  That
    /// adoption is what makes a cross-file forward reference resolve at all, so
    /// it is the common case here rather than a corner — and it is why an
    /// importer's own `struct Thing` can be sitting under a used file's source
    /// number.  `position` is re-pointed by each of those arms, so it names the
    /// declaring file in both the adopted and the ordinary case.
    ///
    /// Unresolved stubs are skipped for the same reason they are skipped in
    /// [`refuse_ambiguous_import`](crate::parser::Parser::refuse_ambiguous_import):
    /// a stub is a placeholder for the very question being asked.
    #[must_use]
    pub fn declared_by_importer(&self, name: &str) -> Option<u32> {
        let me = self.source;
        // An importer is any file that `use`s this one — through an import that bound
        // names, or a bare `use` that bound only the qualifier (@C98).
        let importers: Vec<u16> = self
            .applied
            .iter()
            .filter(|imp| imp.lib_source == me && imp.into_source != me)
            .map(|imp| imp.into_source)
            .chain(
                self.bare_uses
                    .iter()
                    .filter(|&&(into, _, lib)| into != me && lib == me)
                    .map(|&(into, _, _)| into),
            )
            .collect();
        importers.into_iter().find_map(|into_source| {
            let d_nr = self.def_names.get(name, into_source)?;
            let def = &self.definitions[d_nr as usize];
            if matches!(def.def_type(), DefType::Unknown) {
                return None;
            }
            // Is that definition written in the importer's own file?  A file
            // is what the author sees, and it stays the right question even
            // when adoption has moved the `source` underneath it.
            self.definitions
                .iter()
                .any(|d| d.source == into_source && d.position.file == def.position.file)
                .then_some(d_nr)
        })
    }

    /// Import a single name from `lib_source` into `into_source`, BINDING it
    /// under `bind` (= `name` for a plain `use lib::name`, or the alias for
    /// `use lib::name as bind` — @PLN22 Phase 3).  Returns `false` if neither the
    /// plain name nor its `n_`-prefixed function form exists in `lib_source`, so
    /// the caller can emit an appropriate error.  Names already present in
    /// `into_source` are kept unchanged (local wins).
    pub fn import_name(
        &mut self,
        lib_source: u16,
        into_source: u16,
        name: &str,
        bind: &str,
        public: bool,
    ) -> bool {
        self.remember_import(
            lib_source,
            into_source,
            Some((name.to_string(), bind.to_string())),
            public,
        );
        // Functions are stored under the `n_` prefix; try both forms.
        let fn_key = format!("n_{name}");
        let bind_fn_key = format!("n_{bind}");
        let found_plain = self.importable(name, lib_source, into_source);
        let found_fn = self.importable(&fn_key, lib_source, into_source);
        // @C123 — a `self` method is filed under its receiver's key, `t_<LEN><Type>_<name>`,
        // and has no bare-name definition for an import list to find.  Import every public
        // method of that name the library declares, each under its own key — exactly what a
        // wildcard `use lib::*` already brings in — so after `use lib::(twice)` both
        // `twice(b)` and `b.twice()` resolve by the receiver, as they do after the wildcard.
        // A method's name is part of its key, so it cannot be imported under an alias.
        let methods: Vec<(String, u32)> = if bind == name {
            self.def_names
                .iter()
                .filter(|&(key, src, d)| {
                    src == lib_source
                        && !self.is_private_import(lib_source, key, d)
                        && Self::method_name_of_key(key) == Some(name)
                        && (self.definitions[d as usize].pub_visible
                            || self.shared_with(lib_source, key, d, into_source))
                })
                .map(|(key, _, d)| (key.to_string(), d))
                .collect()
        } else {
            Vec::new()
        };
        if found_plain.is_none() && found_fn.is_none() && methods.is_empty() {
            return false;
        }
        for (key, def_nr) in methods {
            self.note_ambiguity(&key, into_source, def_nr);
            self.bind_import(&key, (into_source, lib_source), def_nr, public, false);
        }
        if let Some(def_nr) = found_plain {
            self.note_ambiguity(bind, into_source, def_nr);
            self.bind_import(bind, (into_source, lib_source), def_nr, public, false);
        }
        if let Some(def_nr) = found_fn {
            self.note_ambiguity(&bind_fn_key, into_source, def_nr);
            self.bind_import(
                &bind_fn_key,
                (into_source, lib_source),
                def_nr,
                public,
                false,
            );
        }
        true
    }

    /// The method a `t_<LEN><Type>_<method>` key files, or `None` for a key of any other
    /// shape — a free function, a type, a bound stub.
    fn method_name_of_key(key: &str) -> Option<&str> {
        Self::split_key(key)
            .filter(|k| k.kind == KeyKind::Method)
            .map(|k| k.rest)
    }

    /// Variant of [`import_all`] that **overwrites** forward-reference stubs
    /// in the target source.  Real local definitions still win (local
    /// precedence), but bindings that currently point to a `DefType::Unknown`
    /// stub are replaced by the imported real definition.
    ///
    /// Used by the package-mode driver's Phase C: when file B creates an
    /// Unknown stub for a type that will come from file A's re-exported
    /// namespace, this variant is what makes B's later references resolve
    /// to A's real definition.
    pub fn import_all_overwrite(&mut self, lib_source: u16, into_source: u16, public: bool) {
        for (name, def_nr) in self.importable_names(lib_source, into_source) {
            if self.hides(&name, into_source, lib_source, def_nr) {
                continue;
            }
            self.bind_import(&name, (into_source, lib_source), def_nr, public, true);
        }
    }

    /// Variant of [`import_name`] that overwrites forward-reference stubs.
    /// See [`import_all_overwrite`] for the rationale.  Returns the same
    /// `false` on lookup miss as [`import_name`].
    pub fn import_name_overwrite(
        &mut self,
        lib_source: u16,
        into_source: u16,
        name: &str,
        bind: &str,
        public: bool,
    ) -> bool {
        let fn_key = format!("n_{name}");
        let bind_fn_key = format!("n_{bind}");
        let found_plain = self.importable(name, lib_source, into_source);
        let found_fn = self.importable(&fn_key, lib_source, into_source);
        if found_plain.is_none() && found_fn.is_none() {
            return false;
        }
        if let Some(def_nr) = found_plain {
            self.bind_import(bind, (into_source, lib_source), def_nr, public, true);
        }
        if let Some(def_nr) = found_fn {
            self.bind_import(
                &bind_fn_key,
                (into_source, lib_source),
                def_nr,
                public,
                true,
            );
        }
        true
    }
}

#[cfg(test)]
mod package_tests {
    use super::Data;
    use crate::file_access as fa;

    /// `@FR-F-Package` — `#package` reaches the files of its own directory and of the one
    /// directly above, and only from the file that says it; the place is the canonical one,
    /// whatever the spelling.
    #[test]
    fn package_reaches_its_directory_and_the_one_above() {
        let root = std::env::temp_dir().join(format!("loft_package_{}", std::process::id()));
        let _ = fa::remove_dir_all(&root);
        for dir in ["top/dir/sub", "top/other"] {
            fa::create_dir_all(root.join(dir)).unwrap();
        }
        for file in [
            "top/dir/a.loft",
            "top/dir/b.loft",
            "top/dir/sub/c.loft",
            "top/p.loft",
            "top/other/a.loft",
            "g.loft",
        ] {
            fa::write(root.join(file), b"").unwrap();
        }
        let path = |f: &str| root.join(f).to_string_lossy().into_owned();
        let a = path("top/dir/a.loft");
        let mut data = Data::new();
        assert!(
            !data.shares_internals(&a, &path("top/dir/b.loft")),
            "no directive: file-local"
        );
        data.note_package_file(&a);
        let cells = [
            ("top/dir/b.loft", true, "a file of the same directory"),
            (
                "top/p.loft",
                true,
                "a file of the directory above: the composer",
            ),
            ("g.loft", false, "two directories up"),
            ("top/dir/sub/c.loft", false, "a subdirectory: never down"),
            (
                "top/other/a.loft",
                false,
                "a sibling directory, a file of the same name",
            ),
            (
                "top/dir/a.loft",
                false,
                "the file itself: its own rule covers it",
            ),
        ];
        for (user, shared, what) in cells {
            assert_eq!(data.shares_internals(&a, &path(user)), shared, "{what}");
        }
        assert!(
            !data.shares_internals(&path("top/dir/b.loft"), &a),
            "only the declaring file's directive counts"
        );
        // Other spellings of the same places.
        let dotted = root
            .join("top/dir/../dir/b.loft")
            .to_string_lossy()
            .into_owned();
        assert!(
            data.shares_internals(&a, &dotted),
            "`..` names the same directory"
        );
        let dotted_up = root
            .join("top/other/../p.loft")
            .to_string_lossy()
            .into_owned();
        assert!(
            data.shares_internals(&a, &dotted_up),
            "`..` names the same parent"
        );
        // A link the OS refuses to make (Windows without the symlink privilege) has no cell.
        if fa::symlink(root.join("top/dir"), root.join("top/link")).is_ok() {
            assert!(
                data.shares_internals(&path("top/link/a.loft"), &path("top/dir/b.loft")),
                "a symlinked directory is the directory it names"
            );
        }
        let _ = fa::remove_dir_all(&root);
    }

    /// `@FR-F-Package` (S0.3c) — a file anywhere inside a package's `tests/` reads `#package`
    /// sharing as if it sat in the `src/` beside it; a helper in `tests/` still shares with
    /// the tests beside it, and nothing outside the package gains.
    #[test]
    fn package_tests_read_as_their_src() {
        let root = std::env::temp_dir().join(format!("loft_package_tests_{}", std::process::id()));
        let _ = fa::remove_dir_all(&root);
        for dir in [
            "pkg/src/interp",
            "pkg/src/tests",
            "pkg/tests/sub",
            "other/tests",
        ] {
            fa::create_dir_all(root.join(dir)).unwrap();
        }
        for file in [
            "pkg/src/a.loft",
            "pkg/src/interp/x.loft",
            "pkg/src/tests/t.loft",
            "pkg/tests/t.loft",
            "pkg/tests/helper.loft",
            "pkg/tests/sub/t.loft",
            "other/tests/t.loft",
        ] {
            fa::write(root.join(file), b"").unwrap();
        }
        let path = |f: &str| root.join(f).to_string_lossy().into_owned();
        let mut data = Data::new();
        for shared in [
            "pkg/src/a.loft",
            "pkg/src/interp/x.loft",
            "pkg/tests/helper.loft",
        ] {
            data.note_package_file(&path(shared));
        }
        let cells = [
            (
                "pkg/src/a.loft",
                "pkg/tests/t.loft",
                true,
                "a test reads its src",
            ),
            (
                "pkg/src/a.loft",
                "pkg/tests/sub/t.loft",
                true,
                "and so does the tests subtree",
            ),
            (
                "pkg/src/interp/x.loft",
                "pkg/tests/t.loft",
                true,
                "one up from src/interp is src",
            ),
            (
                "pkg/src/a.loft",
                "pkg/src/tests/t.loft",
                false,
                "a tests INSIDE src is below src",
            ),
            (
                "pkg/src/a.loft",
                "other/tests/t.loft",
                false,
                "another package's tests",
            ),
            (
                "pkg/tests/helper.loft",
                "pkg/tests/t.loft",
                true,
                "a test helper shares with tests",
            ),
        ];
        for (owner, user, shared, what) in cells {
            assert_eq!(
                data.shares_internals(&path(owner), &path(user)),
                shared,
                "{what}"
            );
        }
        let mut plain = Data::new();
        plain.note_package_file(&path("pkg/src/interp/x.loft"));
        assert!(
            !plain.shares_internals(&path("pkg/src/a.loft"), &path("pkg/tests/t.loft")),
            "without #package a test reads only pub"
        );
        let _ = fa::remove_dir_all(&root);
    }

    /// A source with no place on disk compares as written.
    #[test]
    fn package_compares_an_in_memory_source_as_written() {
        let mut data = Data::new();
        data.note_package_file("mem/a.loft");
        assert!(data.shares_internals("mem/a.loft", "mem/b.loft"));
        assert!(!data.shares_internals("mem/a.loft", "elsewhere/b.loft"));
    }
}
