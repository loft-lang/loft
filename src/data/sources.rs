// Copyright (c) 2022 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I62 — IR data model, the sources of a program

//! Which source a definition came from: the names a `use` gives a source, the label it is shown
//! under, and the native symbols two sources would both claim.

use super::{AppliedImport, Data, Definition, MAIN_SOURCE, STD_SOURCE, Value};
use std::collections::HashMap;

impl Data {
    /// The retained imports in application order — what a stored image must
    /// carry so `rebuild_indices` can replay them on load (loft#1359).
    #[must_use]
    pub(crate) fn applied_imports(&self) -> &[AppliedImport] {
        &self.applied
    }

    /// Restore the retained imports from a stored image.  Call BEFORE
    /// `rebuild_indices`, which replays them into `def_names`.
    pub(crate) fn set_applied_imports(&mut self, applied: Vec<AppliedImport>) {
        self.applied = applied;
    }

    /// Every `use` short name and alias with its source number, sorted by name
    /// so two encodings of one `Data` compare equal.
    #[must_use]
    pub(crate) fn use_name_pairs(&self) -> Vec<(String, u16)> {
        let mut pairs: Vec<(String, u16)> = self
            .use_names
            .iter()
            .map(|(name, src)| (name.clone(), *src))
            .collect();
        pairs.sort();
        pairs
    }

    /// Replace the `use` name map with a stored image's.  The map is not
    /// derivable from the definitions — an alias names a SOURCE — so a load
    /// that does not restore it answers `u16::MAX` for every `lib::name`.
    pub(crate) fn set_use_names(&mut self, pairs: impl IntoIterator<Item = (String, u16)>) {
        self.use_names = pairs.into_iter().collect();
    }

    /// Bind `use` name `name` to `source` when this pass has not bound it yet: whether it did.
    pub(crate) fn lend_use_name(&mut self, name: &str, source: u16) -> bool {
        if self.use_names.contains_key(name) {
            return false;
        }
        self.use_names.insert(name.to_string(), source);
        true
    }

    /// Take back a name [`Data::lend_use_name`] bound.
    pub(crate) fn take_back_use_name(&mut self, name: &str) {
        self.use_names.remove(name);
    }

    /// Every library source with the name it was loaded under ([`Data::source_label`]),
    /// sorted by source.
    #[must_use]
    pub(crate) fn source_label_pairs(&self) -> Vec<(u16, String)> {
        let mut pairs: Vec<(u16, String)> = self
            .source_labels
            .iter()
            .map(|(src, name)| (*src, name.clone()))
            .collect();
        pairs.sort();
        pairs
    }

    /// Replace the source labels with a stored image's: like the `use` names, they are not
    /// derivable from the definitions.
    pub(crate) fn set_source_labels(&mut self, pairs: impl IntoIterator<Item = (u16, String)>) {
        self.source_labels = pairs.into_iter().collect();
    }

    #[must_use]
    pub fn get_source(&self, name: &str) -> u16 {
        if let Some(nr) = self.use_names.get(name) {
            *nr
        } else {
            u16::MAX
        }
    }

    /// loft#789 — the library short-names this compilation actually resolved.
    ///
    /// What a diagnostic needs in order to talk about the build rather than
    /// about the registry: a package name in here is one the program already
    /// has, whatever a published index of the same name may contain.
    #[must_use]
    pub fn resolved_libraries(&self) -> Vec<String> {
        self.use_names
            .keys()
            .filter(|n| !n.is_empty() && *n != "std")
            .cloned()
            .collect()
    }

    /// A library-qualified database name for a struct/enum-value
    /// definition, e.g. `"moros_map::Chunk"`.  Used by database type
    /// registration to disambiguate two libraries that each define a
    /// struct of the same bare name (function access is already namespaced
    /// per library; this gives the flat database type table the same
    /// namespacing).  Falls back to `"src<N>::<name>"` if the source id
    /// has no recorded library short-name (keeps the key unique either way).
    #[must_use]
    pub fn qualified_type_name(&self, d_nr: u32) -> String {
        let def = self.def(d_nr);
        // One source can be reachable under SEVERAL names — a package's own module is
        // keyed `<pkg>::<module>` and also carries the short `<module>` qualifier
        // (loft#976) — and `use_names` is a HashMap, so taking the first match made this
        // answer depend on iteration order: the same program named the same definition
        // `con::catalogue::part_list` on one run and `catalogue::part_list` on the next.
        // Pick the MOST qualified spelling, ties broken alphabetically: it is the one that
        // says where the definition actually lives, and it is stable.
        let best = self
            .use_names
            .iter()
            .filter(|(lib, id)| **id == def.source && !lib.is_empty() && lib.as_str() != "std")
            .map(|(lib, _)| lib)
            .max_by(|a, b| {
                a.matches("::")
                    .count()
                    .cmp(&b.matches("::").count())
                    .then_with(|| b.as_str().cmp(a.as_str()))
            });
        match best {
            Some(lib) => format!("{lib}::{}", def.name),
            None => format!("src{}::{}", def.source, def.name),
        }
    }

    /// The native backend emits each loft function as a flat
    /// `n_<name>` Rust symbol.  Two libraries that each define a function of
    /// the same name would produce duplicate-definition Rust.
    /// Rename the higher-source duplicates to a source-qualified symbol
    /// (`n_s<N>_<name>`) so generated code has unique names.  Calls resolve
    /// by `d_nr` → `def.name`, so renaming the definition keeps every call
    /// site consistent automatically.
    ///
    /// No-op unless two distinct sources define the same function name, so
    /// single-library / non-colliding programs are byte-identical.  The
    /// lowest-source definer keeps the bare name (stdlib is source 0, so a
    /// user fn never displaces a stdlib symbol).  Must run AFTER the two-pass
    /// parse and BEFORE native emit.  Idempotent (a renamed `n_s<N>_…` symbol
    /// no longer collides, so a second call is a no-op).
    pub fn namespace_colliding_native_fns(&mut self) {
        let mut by_name: HashMap<String, Vec<(u32, u16)>> = HashMap::new();
        for d in 0..self.definitions() {
            let def = self.def(d);
            let def_body = self.body(d);
            // user loft function: has a body and the `n_` user-fn prefix.
            if def_body.code != Value::Null && def.name.starts_with("n_") {
                by_name
                    .entry(def.name.clone())
                    .or_default()
                    .push((d, def.source));
            }
        }
        for (name, mut defs) in by_name {
            let mut srcs: Vec<u16> = defs.iter().map(|(_, s)| *s).collect();
            srcs.sort_unstable();
            srcs.dedup();
            if srcs.len() < 2 {
                continue; // no cross-source collision — nothing to rename
            }
            defs.sort_by_key(|(_, s)| *s);
            let keep_src = defs[0].1; // lowest source keeps the bare name
            let rest = name.strip_prefix("n_").unwrap_or(&name).to_string();
            for (d, src) in &defs {
                if *src != keep_src {
                    self.definitions[*d as usize].name = format!("n_s{src}_{rest}");
                }
            }
        }
    }

    /// Body-less `#native` symbols declared by 2+ distinct
    /// sources (libraries).  Unlike a wrapper *name* (which
    /// `namespace_colliding_native_fns` renames), a `#native` *symbol* lives in
    /// the package's cdylib and cannot be renamed by the consumer.  The C-ABI
    /// native link puts every package's exports in one flat namespace (and the
    /// interpreter's `BRIDGE_REGISTRY` is keyed by symbol), so two packages
    /// exporting the same symbol resolve first-`.so`-wins / last-loaded-wins —
    /// silently the wrong fn.  Native codegen turns each collision into a
    /// `compile_error!`.  Returns `(symbol, sorted distinct sources)` per
    /// collision (deterministic order).
    ///
    /// A declaration counts only where something can EXPORT the symbol: a script
    /// that is no native package (its file under no registered `[native] crate`
    /// directory) ships no cdylib, so its `#native` line binds a library's export
    /// rather than competing with it.
    #[must_use]
    pub fn native_symbol_collisions(&self) -> Vec<(String, Vec<u16>)> {
        let mut by_sym: HashMap<String, Vec<u16>> = HashMap::new();
        for d in 0..self.definitions() {
            let def = self.def(d);
            let def_body = self.body(d);
            if def_body.code == Value::Null
                && !def.native().is_empty()
                && !self.binds_without_exporting(def)
            {
                by_sym
                    .entry(def.native().to_string())
                    .or_default()
                    .push(def.source);
            }
        }
        let mut out: Vec<(String, Vec<u16>)> = by_sym
            .into_iter()
            .filter_map(|(sym, mut srcs)| {
                srcs.sort_unstable();
                srcs.dedup();
                (srcs.len() > 1).then_some((sym, srcs))
            })
            .collect();
        out.sort();
        out
    }

    /// The main program's `#native` declaration when the program is no native package.
    fn binds_without_exporting(&self, def: &Definition) -> bool {
        def.source == MAIN_SOURCE
            && !self.native_packages.iter().any(|(_, pkg_dir)| {
                crate::file_access::is_under(def.position().file.as_str(), pkg_dir)
            })
    }

    #[must_use]
    pub fn use_exists(&self, file: &str) -> bool {
        self.use_names.contains_key(file)
    }

    pub fn use_add(&mut self, short: &str) {
        self.use_add_as(short, None);
    }

    /// [`Data::use_add`], numbering the library `at` when given: the number the first pass
    /// gave the file it is read from (`Parser::use_add_file`), so a file keeps one source on
    /// both passes whatever name reached it.
    pub fn use_add_as(&mut self, short: &str, at: Option<u16>) {
        // @PLN22 Phase 2 — source 0 = stdlib prelude, source 1 = the main program
        // (MAIN_SOURCE, reserved so a user def can shadow a prelude name without a
        // `(name, source)` collision); imported libraries number up from 2.
        // `use_names` holds std + the libs (never the main file), so `len() + 1`
        // is the next free source after the reserved main slot.
        let n = at.unwrap_or_else(|| {
            // The next number no library holds: a name the first pass never loaded
            // (`opt_length` beside its package's `loft_opt::opt_length`) must not take a
            // number the first pass gave another library, whose definitions would then
            // be made a second time.
            let mut n = self.use_names.len() as u16 + 1;
            while self.source_labels.contains_key(&n) {
                n += 1;
            }
            n
        });
        self.use_names.insert(short.to_string(), n);
        self.source_labels.entry(n).or_insert_with(|| {
            crate::per_file::unit_label(short).unwrap_or_else(|| short.to_string())
        });
        self.source = n;
    }

    /// @PLN199 G0b-2 — the program-independent name of `source`: `std` for the standard
    /// library, `main` for the program, a library file in a package by its file key (the
    /// package's name and its path inside, [`Data::key_source`]), and any other library by the
    /// name its `use` loaded it under.
    #[must_use]
    pub fn source_label(&self, source: u16) -> String {
        match source {
            STD_SOURCE => "std".to_string(),
            MAIN_SOURCE => "main".to_string(),
            s => self
                .source_labels
                .get(&s)
                .cloned()
                .unwrap_or_else(|| format!("#{s}")),
        }
    }

    /// @PLN249 B10b — label library `source`, read from `file`, by its file key when the file is
    /// in a package: one file reached through its package (`loft_opt::opt_names`) and through
    /// a `--lib` directory (`opt_names`) is one label, whichever way the program reached it
    /// first.  A label spells an instance's key (`declared_identity`), so a file's units name
    /// their instances alike in every build the file is in.
    pub fn key_source(&mut self, source: u16, file: &str) {
        if matches!(source, STD_SOURCE | MAIN_SOURCE) {
            return;
        }
        if let Some(key) = crate::manifest::package_key(file) {
            self.source_labels.insert(source, key);
        }
    }

    /// @PLN22 Phase 3 — register an additional name (`use lib as alias`) for an
    /// ALREADY-loaded library source, so `alias::fn` resolves the same source as
    /// `lib::fn`.  Unlike [`use_add`] this allocates no new source and does not
    /// switch `self.source`; it only adds a qualifier alias to `use_names`.
    pub fn use_alias(&mut self, alias: &str, source: u16) {
        self.use_names.insert(alias.to_string(), source);
    }
}
