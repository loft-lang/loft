// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! `use` inside a program: the import spec after a target, a package's own modules, the
//! pending imports applied when their file becomes current, the trigger maps that auto-`use` a
//! package for a method name, and the clashes and ambiguities a bare name can run into.

use super::{DefType, Level, Parser, diagnostic_format, other_sep, script_dir, sep_str};

/// Why a header is not placed while the file it uses is parsed (`Parser::place_file`).
#[cfg(feature = "mmap")]
const USES_PARSED: &str = "which this program parses";

/**
The number of defined reserved text worker variables. A worker variable is needed when
two texts are added or a formatting text is used, and the result is used as a parameter to a call.
These are reused when possible. However, when calculating a text, a new text expression
is used a next worker variable is needed.
This number indicated the depth of these expressions, not the number of these expressions in a
function.
*/
// The parser holds several independent boolean mode flags (in_loop, default, first_pass,
// reverse_iterator) that each track a distinct parse phase or context.  Combining them into
// an enum or state machine would add complexity without benefit.
/// Whether a `use lib::...` statement imports all names or a specific subset.
#[derive(Clone)]
pub(super) enum ImportSpec {
    Wildcard,
    /// Each entry is `(name_in_library, bind_name)`; `bind_name == name` for a
    /// plain `use lib::name`, or the alias for `use lib::name as bind` (@PLN22
    /// Phase 3).
    Names(Vec<(String, String)>),
}

/// A pending import queued when `use lib::spec` is parsed.
/// Applied after all definitions in `for_source` are fully parsed.
#[derive(Clone)]
pub(super) struct PendingImport {
    pub(super) for_source: u16,
    pub(super) lib_source: u16,
    pub(super) spec: ImportSpec,
    /// `pub use`: the names pass on to whoever imports `for_source` (@C98).
    pub(super) public: bool,
}

/// A name and the package that provides it.
type Names = std::collections::HashMap<String, String>;
/// A name and the packages that each provide it.
type Twice = std::collections::HashMap<String, Vec<String>>;

/// What one package's files load by themselves (`Parser::trigger_map`).
#[derive(Default)]
pub(super) struct TriggerMaps {
    methods: Option<std::collections::HashMap<String, String>>,
    types: std::collections::HashMap<String, String>,
    builders: std::collections::HashMap<String, String>,
    ambiguous: std::collections::HashMap<String, Vec<String>>,
}

impl Parser {
    /// #322: switch the lexer to a `use`-resolved dependency file,
    /// recording it for the program startup-cache manifest first.
    /// Library files are parsed via an inline lexer switch (never a
    /// `parse()` entry), so without this record the manifest misses
    /// them and an edited library keeps executing from the stale
    /// cached program.
    #[track_caller]
    pub(super) fn switch_to_dep(&mut self, f: &str) {
        // A `pub` the use region consumed belongs to the file being left; that file is
        // re-parsed from its start when it resumes.
        self.pub_taken = false;
        // One file, one name: a position names its file, and a test of two positions for one
        // file compares names (a call of a function declared in another file waits for pass 2,
        // `Parser::call`).  Read under a second spelling, a file's bodies stood in another file
        // than its declarations.
        let f = self
            .file_names
            .entry(crate::file_access::plain_canonical_str(f))
            .or_insert_with(|| f.to_string())
            .clone();
        let f = f.as_str();
        if std::env::var("LOFT_LIB_ORDER").is_ok() {
            eprintln!(
                "[liborder] switch {} -> {} (from {})",
                self.lexer.pos().file,
                f.rsplit('/').next().unwrap_or(f),
                std::panic::Location::caller()
            );
        }
        if self.track_sources && !self.parsed_sources.iter().any(|s| s == f) {
            self.parsed_sources.push(f.to_string());
        }
        self.lexer.switch(f);
        // A used file's own directives: `#package` (`@FR-F-Package`) and `#width`.
        self.parse_file_directives(false);
        // The file's own types win over the standard library's above their declarations too,
        // as the file a parse starts on has it (`parse_file_body`).
        self.claim_declared_type_names(f);
    }

    /// Note what this parse read of each file, for the headers written after it: a file edited
    /// since is not what they say.
    pub fn note_read_files(&mut self) {
        self.data.read_files = self.lexer.read_files();
    }

    /// Apply all pending imports whose target source matches the currently active source.
    pub(super) fn apply_pending_imports(&mut self) {
        let cur = self.data.source;
        // Partition: imports targeting `cur` are applied now; others wait for their source.
        let mut to_apply = Vec::new();
        let mut remaining = Vec::new();
        for pi in self.pending_imports.drain(..) {
            if pi.for_source == cur {
                to_apply.push(pi);
            } else {
                remaining.push(pi);
            }
        }
        self.pending_imports = remaining;
        if !to_apply.is_empty() {
            // The file these imports serve: a definition written in it is never one of its
            // private imports (see `Data::note_source_file`).
            let here_file = self.lexer.pos().file;
            self.data.note_source_file(cur, here_file);
        }
        for pi in to_apply {
            // retain a copy so `resolve_deferred_unknowns` can re-apply
            // with overwrite semantics after a cyclic `use` has finished
            // registering the partner file's definitions.
            self.applied_imports.push(pi.clone());
            self.data.import_operators(pi.lib_source, cur);
            match pi.spec {
                ImportSpec::Wildcard => {
                    self.data.import_all(pi.lib_source, cur, pi.public);
                }
                ImportSpec::Names(names) => {
                    // loft#1766 — the library may be suspended at its own `use` of this
                    // file, with nothing declared yet: ask again once it has.
                    let suspended = self.todo_files.iter().any(|(_, s)| *s == pi.lib_source);
                    for (name, bind) in &names {
                        if self
                            .data
                            .import_name(pi.lib_source, cur, name, bind, pi.public)
                        {
                            continue;
                        }
                        if suspended {
                            if self.first_pass {
                                self.deferred_import_misses.push((
                                    pi.lib_source,
                                    cur,
                                    name.clone(),
                                    bind.clone(),
                                    pi.public,
                                    *self.lexer.pos(),
                                ));
                            }
                        } else {
                            // `@FR-F-Surface` — a name the library declares but keeps is refused
                            // as not `pub`, never as missing.
                            let file = self.lexer.pos().file;
                            let msg = self
                                .data
                                .import_refusal(pi.lib_source, name, &file)
                                .unwrap_or_else(|| format!("Name '{name}' not found in library"));
                            diagnostic!(self.lexer, Level::Error, "{msg}");
                        }
                    }
                }
            }
        }
    }

    /// Read a source file's content for the Tier-0 auto-`use` pre-scan.
    /// Honours the wasm VirtFS; an empty string on a read error (the scan then
    /// finds nothing and normal resolution proceeds unchanged).
    pub(super) fn read_source(&self, filename: &str) -> String {
        if let Some(c) = self.lexer.page_file(filename) {
            return c.to_string();
        }
        crate::file_access::read_to_string(filename).unwrap_or_default()
    }

    /// Make the trigger maps those of `from_file`'s package: what a file loads by itself is asked
    /// of its own package's manifest, whichever file asked first.
    fn turn_to_maps_of(&mut self, from_file: &str) {
        let dir = super::packages::script_dir(from_file).to_string();
        let of = self
            .package_declared_deps(&dir)
            .map_or_else(String::new, |(root, _)| root);
        if of == self.auto_use_maps_of {
            return;
        }
        let next = self.auto_use_maps_kept.remove(&of).unwrap_or_default();
        let left = TriggerMaps {
            methods: std::mem::replace(&mut self.auto_use_trigger_map, next.methods),
            types: std::mem::replace(&mut self.auto_use_type_map, next.types),
            builders: std::mem::replace(&mut self.auto_use_builder_map, next.builders),
            ambiguous: std::mem::replace(&mut self.auto_use_ambiguous, next.ambiguous),
        };
        let from = std::mem::replace(&mut self.auto_use_maps_of, of);
        self.auto_use_maps_kept.insert(from, left);
    }

    /// Tier-1: build (once, cached) the `method name -> providing package` map
    /// from the current package's declared triggers — `[triggers] enabled` plus
    /// the text-methods derived from its source — and those of its
    /// trigger-enabled dependencies.  The package is located by walking up from
    /// `from_file` to the nearest `loft.toml`.  Each package's copy is the one a `use`
    /// would load (`@FR-Disp-Trigger`).
    pub(super) fn trigger_map(
        &mut self,
        from_file: &str,
    ) -> std::collections::HashMap<String, String> {
        self.turn_to_maps_of(from_file);
        if let Some(m) = &self.auto_use_trigger_map {
            return m.clone();
        }
        let mut map = std::collections::HashMap::new();
        let mut types = std::collections::HashMap::new();
        let mut builders = std::collections::HashMap::new();
        let mut dir = std::path::Path::new(from_file)
            .parent()
            .map(std::path::Path::to_path_buf);
        while let Some(d) = dir {
            let toml = d.join("loft.toml");
            if crate::file_access::exists(&toml) {
                Self::add_pkg_triggers(&toml, &d, &mut map, &mut types, &mut builders);
                if let Some(man) = self.read_manifest(&toml.to_string_lossy()) {
                    for (dep, value) in &man.dependencies {
                        // PURE lookups only: a sibling package, a `path =` dependency, the
                        // project's `lib/<dep>`, or a registry dependency's EXTRACTED copy
                        // under the cache (the lock's pin, else the newest cached copy its
                        // range admits) — by path, never through `lib_path`, whose side
                        // effects queue every dependency of the manifest found above the
                        // file as a dependency of that file (a root manifest with registry
                        // packages loaded `graphics` into a one-line script and crashed the
                        // compiler in `imaging`).  The catalogue is the fallback for a
                        // package nothing declares, and it carries no TYPE triggers: a
                        // registry dependency read only through it left `names:
                        // sorted<Word[key]>` undefined while the `path =` form of the same
                        // package fired (@PLN179 finding 018's registry half).
                        // `@C173` — a `--lib` copy of this run comes first, then the lock's pin,
                        // where `lib_path` puts them: the flag outranks a `path =` dependency
                        // and anything installed, the pin a same-named directory.
                        let flagged = self
                            .flag_dep_root(dep)
                            .or_else(|| Self::locked_dep_root(&d, dep, value));
                        let entry = if flagged.is_some() {
                            None
                        } else {
                            self.lib_path_manifest_resolve(&d.to_string_lossy(), dep)
                                .map(|r| r.entry)
                                .or_else(|| self.dep_entry_by_path(&d, dep, value))
                        };
                        let root = if flagged.is_some() {
                            flagged
                        } else {
                            match entry {
                                Some(entry) => std::path::Path::new(&entry)
                                    .parent()
                                    .and_then(|p| p.parent())
                                    .map(std::path::Path::to_path_buf),
                                None => self
                                    .cmdline_dep_root(dep, from_file)
                                    .or_else(|| Self::registry_dep_root(&d, dep, value)),
                            }
                        };
                        if let Some(root) = root {
                            Self::add_pkg_triggers(
                                &root.join("loft.toml"),
                                &root,
                                &mut map,
                                &mut types,
                                &mut builders,
                            );
                        }
                    }
                }
                break;
            }
            dir = d.parent().map(std::path::Path::to_path_buf);
        }
        // A package nothing declares is the catalogue's to name, unless a `--lib` or `LOFT_LIB`
        // directory holds it — one step, the two directory lists `use` searches after the
        // declared copies: `use` would load that copy, so its triggers answer
        // before the catalogue's, and a method only that copy has (a library under
        // development) fires too.  A name two packages of the step both derive is chosen by no
        // directory order: it is left out, and a METHOD so left out is refused by name at the
        // call (`auto_use_ambiguous`).  A declared copy that already answers a name
        // keeps it.  Each map keeps its own ambiguity — a builder two packages share says
        // nothing about a method of that name.
        let (flag, twice) = self.directory_triggers(from_file);
        let [twice_methods, twice_types, twice_builders] = twice;
        let [flag_methods, flag_types, flag_builders] = flag;
        for (all, seen, into) in [
            (flag_methods, &twice_methods, &mut map),
            (flag_types, &twice_types, &mut types),
            (flag_builders, &twice_builders, &mut builders),
        ] {
            for (name, pkg) in all {
                if !seen.contains_key(&name) {
                    into.entry(name).or_insert(pkg);
                }
            }
        }
        self.auto_use_ambiguous = twice_methods
            .into_iter()
            .filter(|(name, _)| !map.contains_key(name))
            .collect();
        self.auto_use_trigger_map = Some(map.clone());
        self.auto_use_type_map = types;
        self.auto_use_builder_map = builders;
        map
    }

    /// The methods, types and builders of the packages in the `--lib` and `LOFT_LIB` directories,
    /// and for each of the three the names that two of those packages derive.
    fn directory_triggers(&mut self, from_file: &str) -> ([Names; 3], [Twice; 3]) {
        let mut flag: [Names; 3] = [Names::new(), Names::new(), Names::new()];
        let mut twice: [Twice; 3] = Default::default();
        let mut dirs = self.search_dirs(from_file);
        dirs.extend(Self::loft_lib_dirs());
        for root in Self::packages_in(&dirs) {
            let mut one: [Names; 3] = [Names::new(), Names::new(), Names::new()];
            let [m, t, b] = &mut one;
            Self::add_pkg_triggers(&root.join("loft.toml"), &root, m, t, b);
            for ((mine, all), seen) in one.into_iter().zip(flag.iter_mut()).zip(twice.iter_mut()) {
                for (name, pkg) in mine {
                    match all.get(&name) {
                        Some(other) if *other != pkg => {
                            let both = seen.entry(name).or_insert_with(|| vec![other.clone()]);
                            if !both.contains(&pkg) {
                                both.push(pkg);
                            }
                        }
                        Some(_) => {}
                        None => {
                            all.insert(name, pkg);
                        }
                    }
                }
            }
        }
        (flag, twice)
    }

    /// The `--lib` copy of the package `dep`, the one `lib_path` would load from a command-line
    /// directory: the directory itself when it IS that package (#408), else `<dir>/<dep>`.
    fn cmdline_dep_root(&mut self, dep: &str, from_file: &str) -> Option<std::path::PathBuf> {
        let mut dirs = self.search_dirs(from_file);
        dirs.extend(Self::loft_lib_dirs());
        self.dep_root_in(dep, dirs)
    }

    /// `@C173` — the root of `dep`'s copy in a `--lib` directory of this run, the copy
    /// `lib_path` loads before any declared or installed one.
    fn flag_dep_root(&mut self, dep: &str) -> Option<std::path::PathBuf> {
        let dirs = self.flag_lib_dirs.clone();
        self.dep_root_in(dep, dirs)
    }

    /// The root of the first packaged copy of `dep` in `dirs`.
    fn dep_root_in(&mut self, dep: &str, dirs: Vec<String>) -> Option<std::path::PathBuf> {
        for l in dirs {
            if self.lib_path_manifest_resolve(&l, dep).is_none() {
                continue;
            }
            let dir = std::path::Path::new(&l);
            return Some(
                if crate::file_access::file_name(dir).as_deref() == Some(dep) {
                    dir.to_path_buf()
                } else {
                    dir.join(dep)
                },
            );
        }
        None
    }

    /// The `LOFT_LIB` directories, in order — the search step after `--lib` (`lib_path`'s
    /// `probe_loft_lib_*`), spelled as those probes spell them.
    fn loft_lib_dirs() -> Vec<String> {
        let Some(v) = std::env::var_os("LOFT_LIB") else {
            return Vec::new();
        };
        std::env::split_paths(&v)
            .map(|l| {
                l.to_string_lossy()
                    .replace(crate::platform::other_sep(), crate::platform::sep_str())
            })
            .collect()
    }

    /// Every package a library directory holds: the directory itself when it carries a
    /// `loft.toml`, else each subdirectory that does.  A hidden entry is a cache or a
    /// checkout's history, never a package (loft#1761).
    fn packages_in(dirs: &[String]) -> Vec<std::path::PathBuf> {
        let mut out = Vec::new();
        for l in dirs {
            let dir = std::path::Path::new(l);
            if crate::file_access::is_file(dir.join("loft.toml")) {
                out.push(dir.to_path_buf());
                continue;
            }
            for p in crate::file_access::read_dir(l.as_str()).unwrap_or_default() {
                let Some(name) = crate::file_access::file_name(&p) else {
                    continue;
                };
                if name.starts_with('.') {
                    continue;
                }
                let sub = dir.join(&name);
                if crate::file_access::is_file(sub.join("loft.toml")) {
                    out.push(sub);
                }
            }
        }
        out
    }

    /// Add a package's derived triggers to the three maps — its text methods
    /// (`method -> package`), its public types and its declared builders — when the
    /// package opts in via `[triggers] enabled`.
    pub(super) fn add_pkg_triggers(
        toml: &std::path::Path,
        pkg_root: &std::path::Path,
        map: &mut std::collections::HashMap<String, String>,
        types: &mut std::collections::HashMap<String, String>,
        builders: &mut std::collections::HashMap<String, String>,
    ) {
        // A candidate is read for its triggers only, so its manifest's errors are not this
        // program's: a package a trigger then loads is read again where it is used, and its
        // errors are reported there (`Self::read_manifest`).
        let Some(man) = crate::manifest::read_manifest(&toml.to_string_lossy()) else {
            return;
        };
        if !man.trigger_enabled {
            return;
        }
        let Some(name) = man.name else { return };
        let entry = man.entry.unwrap_or_else(|| format!("src/{name}.loft"));
        let src = crate::file_access::read_to_string(pkg_root.join(&entry)).unwrap_or_default();
        let derived = crate::triggers::derive_triggers(&src, &man.trigger_builders);
        for mt in derived.methods {
            map.entry(mt.name).or_insert_with(|| name.clone());
        }
        for t in derived.types {
            types.entry(t).or_insert_with(|| name.clone());
        }
        for b in derived.builders {
            builders.entry(b).or_insert_with(|| name.clone());
        }
    }

    /// Tier-1 lazy *catalog* fallback (`method -> package`), read once from the
    /// registry's derived trigger sidecar.  This is what makes `line.matches(p)`
    /// work against a package the user has NOT declared as a dependency: the local
    /// `trigger_map` misses, so we look the method up across the whole catalog,
    /// get the package name, and hand it to `lib_path` — which resolves it via
    /// the same lockfile → installed → auto-install chain an explicit `use`
    /// would take.  Ambiguity is dropped by `trigger_providers` (registry
    /// submission already rejects true collisions).  Cached (empty on absent
    /// catalog) so the lookup happens at most once per parse.
    ///
    /// Reads [`registry_index::catalog_trigger_map`](crate::registry_index::catalog_trigger_map)
    /// rather than the index itself: the map is a few hundred bytes, the index is
    /// the whole published catalog, and parsing the second to answer the first put
    /// the entire registry's growth on the compile path.
    #[cfg(feature = "registry")]
    pub(super) fn catalog_trigger_map(&mut self) -> std::collections::HashMap<String, String> {
        if let Some(m) = &self.auto_use_catalog_map {
            return m.clone();
        }
        let map: std::collections::HashMap<String, String> =
            crate::registry_index::catalog_trigger_map()
                .into_iter()
                .collect();
        self.auto_use_catalog_map = Some(map.clone());
        map
    }

    /// No-op when the registry feature is off — there is no cached catalog to
    /// consult, so Tier-1 resolves only via declared dependencies.
    #[cfg(not(feature = "registry"))]
    #[allow(clippy::unused_self)]
    pub(super) fn catalog_trigger_map(&mut self) -> std::collections::HashMap<String, String> {
        std::collections::HashMap::new()
    }

    /// The builder half of the catalog fallback (`function -> package`), from the same
    /// sidecar as [`Self::catalog_trigger_map`]: what lets a bare `set(words)` reach a
    /// package the user has not declared.
    #[cfg(feature = "registry")]
    pub(super) fn catalog_builder_map(&mut self) -> std::collections::HashMap<String, String> {
        if let Some(m) = &self.auto_use_catalog_builders {
            return m.clone();
        }
        let map: std::collections::HashMap<String, String> =
            crate::registry_index::catalog_builder_map()
                .into_iter()
                .collect();
        self.auto_use_catalog_builders = Some(map.clone());
        map
    }

    #[cfg(not(feature = "registry"))]
    #[allow(clippy::unused_self)]
    pub(super) fn catalog_builder_map(&mut self) -> std::collections::HashMap<String, String> {
        std::collections::HashMap::new()
    }

    /// The one package that provides the method `name` by its trigger, the declared
    /// packages' first and then the catalogue's, when the program has not loaded it — the
    /// hint for a method call nothing answers (loft#2393).
    pub(super) fn method_provider(&mut self, name: &str) -> Option<String> {
        let file = self.lexer.pos().file.to_string();
        let pkg = match self.trigger_map(&file).get(name) {
            Some(p) => p.clone(),
            None => self.catalog_trigger_map().get(name)?.clone(),
        };
        (!self.data.use_exists(&pkg)).then_some(pkg)
    }

    /// The packages that each provide the method `name` with none of them chosen
    /// (`@FR-Disp-Trigger`): two of one library-directory step, or — when no
    /// declared or library-directory copy answers the name — two of the catalogue.  `None`
    /// once the program `use`s one of them: it has said which, and the method is then
    /// missing on this receiver, not ambiguous.
    pub(super) fn ambiguous_providers(&mut self, name: &str) -> Option<Vec<String>> {
        let mut pkgs = if let Some(p) = self.auto_use_ambiguous.get(name) {
            p.clone()
        } else if self
            .auto_use_trigger_map
            .as_ref()
            .is_some_and(|m| m.contains_key(name))
        {
            return None;
        } else {
            self.catalog_ambiguous_map()
                .get(name)?
                .split(',')
                .map(str::to_string)
                .collect()
        };
        if pkgs.iter().any(|p| self.data.use_exists(p)) {
            return None;
        }
        pkgs.sort();
        Some(pkgs)
    }

    /// The catalogue's methods that two packages provide (`method -> "a,b"`), from the same
    /// sidecar as [`Self::catalog_trigger_map`]; read at most once per parse.
    #[cfg(feature = "registry")]
    fn catalog_ambiguous_map(&mut self) -> std::collections::HashMap<String, String> {
        if let Some(m) = &self.auto_use_catalog_ambiguous {
            return m.clone();
        }
        let map: std::collections::HashMap<String, String> =
            crate::registry_index::catalog_ambiguous_map()
                .into_iter()
                .collect();
        self.auto_use_catalog_ambiguous = Some(map.clone());
        map
    }

    #[cfg(not(feature = "registry"))]
    #[allow(clippy::unused_self)]
    fn catalog_ambiguous_map(&mut self) -> std::collections::HashMap<String, String> {
        std::collections::HashMap::new()
    }

    /// Is `f` the source file this parser is currently parsing?
    ///
    /// Compared canonically, because the two paths reach here by different routes —
    /// the lexer's is whatever the caller passed, the candidate's is built from a
    /// probe directory — so `src/x.loft` and an absolute form must compare equal.
    pub(super) fn is_current_source(&self, f: &str) -> bool {
        let canon = |p: &str| crate::file_access::plain_canonical(std::path::Path::new(p));
        let cur = self.lexer.pos().file;
        !cur.is_empty() && canon(cur.as_str()) == canon(f)
    }

    /// The optional import spec after a `use` target: `::*`, a single `::name [as bind]`,
    /// or the grouped `::(a [as x], b, …)`.  `None` when no `::` follows.
    ///
    /// `path` is only for the diagnostic, so it reads back the spelling the author used
    /// (`lib` or `self::module`).
    ///
    /// One grammar for both spellings (loft#949): `use self::<m>::(a, b)` has to accept
    /// exactly what `use <lib>::(a, b)` accepts, and two copies of this loop would drift.
    ///
    /// @PLN22 Phase 4 — multiple names MUST be grouped in parentheses; the flat
    /// top-level comma list (`use lib::a, b`) is dropped (it read poorly — `b` didn't
    /// visually bind to `lib::`).  The names are still bound on that error so the rest
    /// of the file parses cleanly.
    pub(super) fn parse_import_spec(&mut self, path: &str) -> Option<ImportSpec> {
        if !self.lexer.has_token("::") {
            return None;
        }
        if self.lexer.has_token("*") {
            return Some(ImportSpec::Wildcard);
        }
        let grouped = self.lexer.has_token("(");
        let mut names = Vec::new();
        while let Some(name) = self.lexer.has_identifier() {
            // @PLN22 Phase 3 — `Name as Alias` binds the imported name under the bare
            // alias (works inside `(…)` too).
            let bind = if self.lexer.has_token("as") {
                self.lexer.has_identifier().unwrap_or_else(|| name.clone())
            } else {
                name.clone()
            };
            names.push((name, bind));
            if !self.lexer.has_token(",") {
                break;
            }
        }
        if grouped {
            self.lexer.token(")");
        } else if names.len() > 1 {
            // @C76 — imported names are grouped with `()`; a flat comma list is refused.
            diagnostic!(
                self.lexer,
                Level::Error,
                "import multiple names with parentheses: `use {path}::(a, b, …)`"
            );
        }
        if names.is_empty() {
            diagnostic!(
                self.lexer,
                Level::Error,
                "Expected name, '*', or '(' after '::'"
            );
            None
        } else {
            Some(ImportSpec::Names(names))
        }
    }

    /// `use self::<module> [as <alias>] [::<spec>];` — bind the CURRENT package's own
    /// module (loft#949).
    ///
    /// A module's short name is one slot shared by the whole dependency graph, so a
    /// package's own `use catalogue;` binds whichever `catalogue.loft` was registered
    /// first — and building a package reads every file under its `src/`, so a consumer
    /// that merely ADDS `src/catalogue.loft` can take the name before its dependency
    /// asks for it.  The dependency then calls the consumer's function: a published,
    /// versioned, tested package answering differently because of a file downstream.
    ///
    /// `self::` is the spelling that cannot be captured.  It registers the module under
    /// `<package>::<module>`, taken from `[package] name`, so two packages' `catalogue`
    /// modules occupy two different slots and both stay reachable — which is the half
    /// "prefer the local file" could not provide, since the flat `use_names` map has
    /// room for only one `catalogue` however precedence is decided.
    ///
    /// Bare `use <id>;` is untouched, so this is additive: nothing that builds today
    /// changes, and a package opts in where it wants the guarantee.
    ///
    /// Mirrors the bare-`use` protocol exactly, including its two-encounter shape: the
    /// first encounter loads the file and switches the lexer onto it, and the import is
    /// recorded on the second, when this file is re-parsed off `todo_files` and the key
    /// already exists.
    /// Consume the keyword of the next `use` statement, `use` or `pub use`, recording
    /// which in `use_public`.  A `pub` that turns out to open a definition is put back.
    /// A `pub` that does not open a `pub use` opens the file's first definition; it is
    /// left in `pub_taken` for the definitions loop rather than put back, because putting
    /// a token back costs a lexer link on every file (the stdlib's included).
    pub(super) fn use_keyword(&mut self) -> bool {
        self.use_public = self.lexer.has_token("pub");
        if self.lexer.has_token("use") {
            return true;
        }
        if self.use_public {
            self.pub_taken = true;
            self.use_public = false;
        }
        false
    }

    /// `pub use lib;` would pass nothing on: a bare `use` binds only the `lib::`
    /// qualifier, and a qualifier is not a name an importer can receive (@C98).
    pub(super) fn refuse_bare_pub_use(&mut self, target: &str) {
        if self.use_public {
            diagnostic!(
                self.lexer,
                Level::Error,
                "`pub use {target};` passes nothing on — a bare `use` binds only the \
                 `{target}::` qualifier.  Write `pub use {target}::*;` to pass on all its \
                 names, or `pub use {target}::(…);` for some"
            );
        }
    }

    pub(super) fn parse_use_self(&mut self) {
        if !self.lexer.has_token("::") {
            diagnostic!(
                self.lexer,
                Level::Error,
                "`use self` must name a module — write `use self::<module>;`"
            );
            self.lexer.has_token(";");
            return;
        }
        let Some(module) = self.lexer.has_identifier() else {
            diagnostic!(
                self.lexer,
                Level::Error,
                "expected a module name after `use self::`"
            );
            self.lexer.has_token(";");
            return;
        };
        let alias = if self.lexer.has_token("as") {
            self.lexer.has_identifier()
        } else {
            None
        };
        let spec = self.parse_import_spec(&format!("self::{module}"));
        if spec.is_none() && self.use_public {
            self.refuse_bare_pub_use(&format!("self::{module}"));
        } else if spec.is_none() && alias.is_none() {
            // A bare `use` binds only a qualifier (@C98), and a package's own module has
            // none (loft#976: the short qualifier is one slot shared by every package), so
            // this form would bind nothing at all.
            diagnostic!(
                self.lexer,
                Level::Error,
                "`use self::{module};` binds nothing — a bare `use` brings in only a qualifier, \
                 and a package's own module has none.  Write `use self::{module}::*;` for its \
                 names, `use self::{module}::(…);` for some, or `use self::{module} as <alias>;` \
                 for a qualifier"
            );
        }
        let Some(pkg) = self.own_package_name() else {
            diagnostic!(
                self.lexer,
                Level::Error,
                "`use self::{module}` needs a package: no `loft.toml` declaring \
                 `[package] name` was found above this file. Add one, or write \
                 `use {module};` to take the module by its shared name"
            );
            self.lexer.has_token(";");
            return;
        };
        // No fall-through to the wider `lib_path` search when the module is absent.
        // Bare `use` searches outward by design; `self::` must not, or a typo silently
        // binds some other package's file — the exact outcome it exists to prevent.
        let Some(f) = self.own_module_path(&module) else {
            diagnostic!(
                self.lexer,
                Level::Error,
                "package '{pkg}' has no module '{module}' — expected \
                 '{module}.loft' beside this file (or in its `lib/`)"
            );
            self.lexer.has_token(";");
            return;
        };
        self.bind_own_module(&module, &pkg, &f, alias.as_ref(), spec, "self::");
    }

    /// Bind `<pkg>::<module>` to this package's own `<module>.loft` at `f`.
    ///
    /// The body of `use self::<module>`, and — since loft#976 — of a BARE `use
    /// <module>` inside a package that ships one, which is the same request written
    /// the short way.  Keyed by `<pkg>::<module>` rather than the bare name, so no
    /// other package in the graph can take the name from under it.
    pub(super) fn bind_own_module(
        &mut self,
        module: &str,
        pkg: &str,
        f: &str,
        alias: Option<&String>,
        spec: Option<ImportSpec>,
        spelling: &str,
    ) {
        // The SHORT spelling (`use math;`) has always also supplied the `math::` qualifier,
        // and code inside the package writes it. Scoping the module must not take that
        // away, so the bare name is registered as an alias onto the same source. It is a
        // flat map, so two packages both spelling it short still share this ONE qualifier
        // — unchanged from before, and now the only thing they share: each package's own
        // module, and every bare name it exports, is its own.
        let bare_qualifier = spelling.is_empty();
        let bare_use = spec.is_none() && alias.is_none();
        let key = format!("{pkg}::{module}");
        // loft#1080 — the module may already be loaded under a DIFFERENT name.  This key
        // is deliberately `<pkg>::<module>` so no other package can take the name from
        // under it, and that is exactly what lets one FILE arrive here twice: an entry
        // script OUTSIDE the package `use`s the module by its bare name and loads it
        // flat, then a file INSIDE the package `use`s the same module, computes the
        // qualified key, finds it absent — and parses the same file into a SECOND source.
        //
        // Nothing downstream survives that.  `use_alias` below then rebinds the bare
        // name to the second source, so the first source's definitions are unreachable
        // but still present, and native codegen emits every one of them a second time:
        // `disambiguated_fn_ident` distinguishes same-named functions by hashing their
        // defining FILE, on the stated ground that "two same-named fns can only come
        // from different files" — which is precisely the assumption a second parse of
        // one file breaks.
        //
        // `use_paths` (loft#912) already records the canonical file behind every loaded
        // name for exactly this question — "is this the same module" — so ask it, and
        // take the same already-loaded path a repeated `use` of the qualified key takes:
        // alias the key onto the source that exists and do not read the file again.
        // @PLN249 B4 — a module with a fresh header is placed, and then bound below as one
        // already loaded.
        self.place_at(&key, f);
        let existing = if self.data.use_exists(&key) {
            Some(self.data.get_source(&key))
        } else {
            self.source_loaded_from(f)
        };
        if let Some(lib_source) = existing {
            // `@FR-F-Reach` — any spelling of a `use` reaches the module.
            self.data.note_reach_edge(self.data.source, lib_source);
            if bare_use {
                self.data
                    .record_bare_use(self.data.source, module, lib_source);
            }
            if !self.data.use_exists(&key) {
                self.data.use_alias(&key, lib_source);
                self.record_use_path(&key, f);
            }
            let bound = alias
                .map(String::as_str)
                .or(bare_qualifier.then_some(module));
            if let Some(q) = bound {
                self.data.use_alias(q, lib_source);
                if !bare_use {
                    self.data
                        .record_spec_qualifier(self.data.source, q, lib_source);
                }
            }
            // Same rule as a bare `use`: only an explicit `::` spec brings names in
            // unqualified; without one the module is reached through its qualifier
            // (@C98).
            let import_spec = spec.or(Some(ImportSpec::Names(Vec::new())));
            if let Some(import_spec) = import_spec {
                self.pending_imports.push(PendingImport {
                    for_source: self.data.source,
                    lib_source,
                    spec: import_spec,
                    public: self.use_public,
                });
            }
            if !self.lexer.has_token(";") {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Missing ';' after 'use {spelling}{module}' — use statements must end with a semicolon"
                );
            }
            return;
        }
        let cur = self.lexer.pos().file.to_string();
        let into = self.data.source;
        self.todo_files.push((cur, into));
        self.use_add_file(&key, f);
        self.data.note_reach_edge(into, self.data.source);
        if bare_use {
            self.data.record_bare_use(into, module, self.data.source);
        }
        self.record_use_path(&key, f);
        let bound = alias
            .map(String::as_str)
            .or(bare_qualifier.then_some(module));
        if let Some(q) = bound {
            self.data.use_alias(q, self.data.source);
            if !bare_use {
                self.data.record_spec_qualifier(into, q, self.data.source);
            }
        }
        self.switch_to_dep(f);
    }

    /// Bind the `use` just read of library `id`, whose source is already here: the qualifier,
    /// its alias, and the import of the names `spec` asks for; then the statement's `;`.
    ///
    /// A bare `use foo;` binds only the `foo::` qualifier, and so does `use foo as m;` (`m::`):
    /// names come in unqualified only through an explicit `::*` or `::(…)` spec, so a library
    /// growing a name can never collide with the program's own (@C98).  A bare one still brings
    /// the library's operator definitions (`Data::import_operators`), so it queues an empty
    /// name list.
    pub(super) fn bind_loaded_use(
        &mut self,
        id: &str,
        alias: Option<&String>,
        spec: Option<ImportSpec>,
        bare_use: bool,
    ) {
        let lib_source = self.data.get_source(id);
        // `@FR-F-Reach` — any spelling of a `use` reaches the library.
        self.data.note_reach_edge(self.data.source, lib_source);
        if bare_use {
            self.data.record_bare_use(self.data.source, id, lib_source);
        }
        if let Some(alias) = alias {
            self.data.use_alias(alias, lib_source);
            self.data
                .record_spec_qualifier(self.data.source, alias, lib_source);
        }
        self.pending_imports.push(PendingImport {
            for_source: self.data.source,
            lib_source,
            spec: spec.unwrap_or(ImportSpec::Names(Vec::new())),
            public: self.use_public,
        });
        if !self.lexer.has_token(";") {
            diagnostic!(
                self.lexer,
                Level::Error,
                "Missing ';' after 'use {id}' — use statements must end with a semicolon"
            );
        }
    }

    /// Remember which FILE a `use` short-name was loaded from (loft#912).
    ///
    /// Called at every site that pairs `Data::use_add` with a resolved path, so the
    /// name→file mapping cannot drift from the load it describes.  Paths are
    /// canonicalised, because the same file is reached by different spellings (a
    /// relative `../pkg_dep/src/x.loft` here, an absolute one there) and only the
    /// canonical form answers "is this the same module".
    /// The source a file is ALREADY loaded into, or `None` if it has not been read.
    ///
    /// The reverse of [`Self::record_use_path`], over the same canonical paths, and the
    /// answer to "is this the same module" that a name-keyed `use_exists` cannot give:
    /// one file is reachable under more than one name (a bare `use grid;` from outside a
    /// package and the `<pkg>::grid` key from inside it), and parsing it twice puts two
    /// copies of every definition in `Data` (loft#1080).
    /// Is `cur_script` a file inside the registry cache — a package someone else
    /// published, whose manifest is not this project's to fix?  Three diagnostics ask it,
    /// each behind the `registry` feature, as is the cache directory it reads.
    #[cfg(feature = "registry")]
    pub(super) fn script_in_registry_cache(cur_script: &str) -> bool {
        crate::file_access::is_under_canonical(
            crate::file_access::PathText::host(cur_script),
            crate::file_access::PathText::from_os(&crate::registry_index::cache_dir()),
        )
    }

    /// The records a stored reference of another file names (`Data::stored_ref_targets`): a
    /// nullable of one keeps its payload in a record of its own.
    pub(super) fn take_program_ref_targets(&mut self) {
        if let Some(dir) = &self.headers_dir
            && !crate::per_file::unit_ids().is_empty()
        {
            self.data.given_ref_targets =
                crate::program_layouts::given_ref_targets(dir, &self.data);
        }
    }

    /// `@FR-L-Total` — a library process of a per-file build lays its types out from the types
    /// its program links (`program_layouts`).
    pub(super) fn take_program_links(&mut self) {
        if let Some(dir) = &self.headers_dir
            && !crate::per_file::unit_ids().is_empty()
        {
            self.database.links.given =
                crate::program_layouts::given_links(dir, &self.data, &self.database);
        }
    }

    /// @PLN249 B4 — with a [`Parser::headers_dir`], a library whose header there is fresh is
    /// placed from it on pass 1 instead of being parsed (`headers::place`); its `use` then
    /// binds it as it binds any loaded library.  Any reason the header cannot stand for the
    /// file leaves it to be parsed, as without headers; `LOFT_TRACE_HEADERS=1` says why.
    #[cfg(feature = "mmap")]
    pub(super) fn place_from_header(&mut self, id: &str) {
        if self.headers_dir.is_none() || !self.declares() || self.data.use_exists(id) {
            return;
        }
        let f = self.lib_path(id);
        self.place_at(id, &f);
    }

    /// A per-file job's `use per_file_unit_<n>` of a file this pass already loaded under its
    /// own name is that library (loft#1080): the name is aliased onto it, on each pass at the
    /// same `use`, and the file is never read a second time.
    pub(super) fn alias_unit_use(&mut self, id: &str) {
        if self.data.use_exists(id) {
            return;
        }
        let Some(f) = crate::per_file::unit_use(id) else {
            return;
        };
        if let Some(lib) = self.source_loaded_from(&f) {
            self.data.use_alias(id, lib);
            self.record_use_path(id, &f);
        }
    }

    /// [`Parser::place_from_header`] for a library `id` already resolved to file `f`: every
    /// site that would load a used file asks this first, and finds the library loaded when
    /// it was placed.
    #[cfg(feature = "mmap")]
    pub(super) fn place_at(&mut self, id: &str, f: &str) {
        let Some(dir) = self.headers_dir.clone() else {
            return;
        };
        // `@FR-Cap-Deny` — a designation is formed where a function is parsed, and admission
        // judges its body; a placed library has neither.  Under a policy each file is parsed.
        if self.sandbox_is_active() {
            return;
        }
        if !self.declares() || self.data.use_exists(id) || !crate::file_access::exists(f) {
            return;
        }
        // @PLN249 B18 — a job that builds one member of a `use` cycle by itself places its
        // partners, which use the member: their references to the member's functions are bound
        // once its header sweep has declared them (`headers::bind_late`).
        if crate::per_file::lone_member() && self.data.lone_sources.is_empty() {
            self.data.lone_sources = crate::per_file::unit_ids()
                .iter()
                .map(|id| self.data.get_source(id))
                .filter(|&s| s != u16::MAX)
                .collect();
        }
        if let Err(why) = self.place_file(&dir, id, f)
            && std::env::var_os("LOFT_TRACE_HEADERS").is_some()
        {
            eprintln!("[headers] {id} parsed: {why}");
        }
    }

    /// @PLN249 B18 — bind the late marks of the partners a lone job placed before the member's
    /// header sweep declared what they name (`headers::bind_late`): asked when that sweep ends.
    /// A key the member no longer declares refuses the job, and the driver builds the group.
    #[cfg(feature = "mmap")]
    pub(super) fn bind_late_places(&mut self) {
        if let Err(why) = crate::headers::bind_late(
            &mut self.data,
            &self.database,
            &mut self.lexer,
            &self.placed_headers,
        ) {
            diagnostic!(
                self.lexer,
                Level::Fatal,
                "{} a partner names what it no longer declares: {why}",
                crate::per_file::LONE_REFUSED
            );
        }
    }

    /// @PLN249 B18 — a member built alone reads its partners' facts from their headers, which
    /// were computed against the member's old bodies.  Across a call cycle that joins one of
    /// its functions to another file's, those facts are one fixpoint with the member's, so the
    /// old ones may hold up what the new bodies no longer do: the job refuses, and the driver
    /// builds the group.  Asked once the second pass has read the member's bodies; a placed
    /// function's edges are its header's calls (`headers::placed_calls`).
    pub(super) fn refuse_lone_cycles(&mut self) {
        // @PLN253 — `LOFT_PLACE_OVER_PARSED` builds such a member alone: its placed partners'
        // calls close the cycle (`headers::placed_calls`), so the job is not refused.
        if !crate::per_file::lone_member() || std::env::var_os("LOFT_PLACE_OVER_PARSED").is_some() {
            return;
        }
        let members: std::collections::HashSet<u16> = crate::per_file::unit_ids()
            .iter()
            .map(|id| self.data.get_source(id))
            .filter(|&s| s != u16::MAX)
            .collect();
        let calls = crate::parser::work_buffer::static_calls(&self.data);
        let n = self.data.definitions();
        let user = |d: u32| {
            let s = self.data.def(d).source;
            s != crate::data::STD_SOURCE && s != crate::data::MAIN_SOURCE
        };
        for group in crate::parser::work_buffer::callee_first_groups(&calls, n).iter() {
            let Some(&inside) = group
                .iter()
                .find(|&&d| members.contains(&self.data.def(d).source))
            else {
                continue;
            };
            if let Some(&outside) = group
                .iter()
                .find(|&&d| user(d) && !members.contains(&self.data.def(d).source))
            {
                let (a, b) = (
                    self.data.def(inside).name.clone(),
                    self.data.def(outside).name.clone(),
                );
                diagnostic!(
                    self.lexer,
                    Level::Fatal,
                    "{} {a} and {b} of another file call each other",
                    crate::per_file::LONE_REFUSED
                );
                return;
            }
        }
    }

    /// Place library `id`, read from `f`, from its header in `dir`: first each library it
    /// uses that the program has not loaded, then the file.  The headers a `use` reaches form a
    /// graph; its strongly connected groups — files that use each other, or one file — are
    /// placed callees first, a group at a time (`headers::place_group`, README `Q3`).
    ///
    /// A placed file uses placed files only: a group that uses a file the program parsed, or
    /// a group that could not be placed, is parsed, and so is every group that uses it.  A
    /// placed function has no body to follow, and the call-graph questions
    /// (`work_buffer::reaches`: can this callee come back here?) are sound only because no
    /// placed function can reach a parsed one.
    #[cfg(feature = "mmap")]
    fn place_file(&mut self, dir: &str, id: &str, f: &str) -> Result<(), String> {
        // A file already loaded under another name is that library, as a parse binds it
        // (loft#1080): the name is aliased onto it, never placed a second time.
        // Only a PLACED file's second name stays bound across pass 2 (`preload_use`): a placed
        // file is never read again.  A parsed one is read again on pass 2, where the walk must
        // reach it by the name it reached it by on pass 1; bound ahead, its second name made
        // pass 2 skip the file, and every default and body in it kept its pass-1 reading
        // (`@FR-F-Order`, @PLN249's gate: a group job of files that use each other).
        if let Some(lib) = self.source_loaded_from(f) {
            if !self.data.use_exists(id) {
                self.data.use_alias(id, lib);
                let placed = self
                    .placed_files
                    .contains(&crate::file_access::plain_canonical_str(f));
                if placed {
                    self.data.preload_use(id, lib);
                }
                if std::env::var_os("LOFT_TRACE_HEADERS").is_some() {
                    eprintln!(
                        "[headers] {id} names the {} file loaded as source {lib}",
                        if placed { "placed" } else { "parsed" }
                    );
                }
                self.record_use_path(id, f);
            }
            return Ok(());
        }
        if self.data.use_exists(id) {
            return Err(format!("{id} names another loaded library"));
        }
        let mut nodes = self.reachable_headers(dir, id, f);
        let graph: Vec<Vec<u32>> = nodes
            .iter()
            .map(|n| n.uses.iter().map(|&u| u as u32).collect())
            .collect();
        let groups = crate::frame_calls::sccs_of_all(nodes.len() as u32, &|n| &graph[n as usize]);
        let mut failed: std::collections::HashMap<usize, String> = std::collections::HashMap::new();
        for group in groups.iter() {
            let group: Vec<usize> = group.iter().map(|&m| m as usize).collect();
            if let Err(why) = self.place_header_group(dir, &mut nodes, &group, &failed) {
                for &m in &group {
                    failed.insert(m, why.clone());
                }
            }
        }
        match failed.get(&0) {
            Some(why) => Err(why.clone()),
            None => Ok(()),
        }
    }

    /// The files reachable from `f` (library `id`) through the headers in `dir` that the
    /// program has not loaded, `f` first: each by the name the first header to reach it uses,
    /// with its header or why it has none fit to place, and the files it uses or reaches
    /// among them.
    #[cfg(feature = "mmap")]
    fn reachable_headers(&self, dir: &str, id: &str, f: &str) -> Vec<HeaderNode> {
        let std_dir = self.data.source_roots(None).std_dir;
        let mut nodes: Vec<HeaderNode> = Vec::new();
        let mut at: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        let mut todo = vec![(id.to_string(), f.to_string())];
        while let Some((lib, file)) = todo.pop() {
            let canonical = crate::file_access::plain_canonical_str(&file);
            if at.contains_key(&canonical) {
                continue;
            }
            at.insert(canonical, nodes.len());
            let path = crate::headers::header_path(dir, &file, &lib);
            let mut header = crate::headers::fresh(&path, &file, &std_dir);
            if let Ok(h) = &header {
                for (used, used_file) in &h.uses {
                    if self.source_loaded_from(used_file).is_none() {
                        todo.push((used.clone(), used_file.clone()));
                    } else if self.data.lone_sources.is_empty()
                        && !self
                            .placed_files
                            .contains(&crate::file_access::plain_canonical_str(used_file))
                        && std::env::var_os("LOFT_PLACE_OVER_PARSED").is_none()
                    {
                        header = Err(format!("uses {used}, {USES_PARSED}"));
                        break;
                    }
                }
            }
            // A file it reaches without using is placed with it: its declarations name that
            // file's (`S` lists a method another file declares), and so do its bodies, were it
            // parsed instead.
            if let Ok(h) = &header {
                for (reached, reached_file) in &h.reaches {
                    if self.source_loaded_from(reached_file).is_none() {
                        todo.push((reached.clone(), reached_file.clone()));
                    }
                }
            }
            nodes.push(HeaderNode {
                id: lib,
                file,
                header,
                uses: Vec::new(),
            });
        }
        for n in &mut nodes {
            if let Ok(h) = &n.header {
                n.uses = h
                    .uses
                    .iter()
                    .chain(&h.reaches)
                    .filter_map(|(_, uf)| {
                        at.get(&crate::file_access::plain_canonical_str(uf))
                            .copied()
                    })
                    .collect();
            }
        }
        nodes
    }

    /// Place the files `group` of `nodes` names, a strongly connected group whose every
    /// outside use is loaded or in `failed` (callees first): parsed instead, with why, when a
    /// member has no header fit to place or uses a file that could not be placed.
    #[cfg(feature = "mmap")]
    #[expect(
        clippy::too_many_lines,
        reason = "one placement in the order the parser's state needs: headers read, placed, then their instances and bound stubs made"
    )]
    fn place_header_group(
        &mut self,
        dir: &str,
        nodes: &mut [HeaderNode],
        group: &[usize],
        failed: &std::collections::HashMap<usize, String>,
    ) -> Result<(), String> {
        for &m in group {
            if let Err(e) = &nodes[m].header {
                return Err(e.clone());
            }
            if let Some(u) = nodes[m]
                .uses
                .iter()
                .find(|u| !group.contains(u) && failed.contains_key(u))
            {
                return Err(format!("uses {}, {USES_PARSED}", nodes[*u].id));
            }
        }
        let members: Vec<(&crate::headers::Header, &str, &str)> = group
            .iter()
            .filter_map(|&m| {
                let n = &nodes[m];
                n.header
                    .as_ref()
                    .ok()
                    .map(|h| (h, n.file.as_str(), n.id.as_str()))
            })
            .collect();
        // The program's source of each file the group uses outside itself: every one is
        // loaded, by a parse or an earlier group.
        let outside: std::collections::HashMap<String, u16> = members
            .iter()
            .flat_map(|(h, _, _)| h.uses.iter())
            .filter_map(|(_, uf)| Some((uf.clone(), self.source_loaded_from(uf)?)))
            .collect();
        // Each member's `use`s, recorded below as its parse would have recorded them: what a
        // file reaches through a placed library is that library's own `use`s (`@FR-F-Reach`, @C209).
        let member_uses: Vec<(String, Vec<(String, String)>)> = members
            .iter()
            .map(|(h, f, _)| ((*f).to_string(), h.uses.clone()))
            .collect();
        // @PLN253 — a file of a `use` cycle built alone (`LOFT_PLACE_OVER_PARSED`): a peer placed
        // while the file is still parsed names the file's declarations before they exist; each
        // gets the stub a forward reference makes, which the file's own declaration adopts
        // (a type's by `parser::definitions`, a function's by `Data::add_fn`).
        if std::env::var_os("LOFT_PLACE_OVER_PARSED").is_some() {
            let files = crate::headers::FileKeys::new(&self.data);
            let parsing: Vec<(String, u16)> = outside
                .iter()
                .filter(|(uf, _)| {
                    !self
                        .placed_files
                        .contains(&crate::file_access::plain_canonical_str(uf))
                })
                .map(|(_, &src)| (format!("{}::", files.of(&self.data, src)), src))
                .collect();
            let mut wanted: Vec<(u16, String)> = Vec::new();
            for (h, _, _) in &members {
                for m in h.own..h.data.definitions() {
                    let key = &h.data.def(m).name;
                    for (label, src) in &parsing {
                        if let Some(name) = key.strip_prefix(label.as_str())
                            && !name.contains("::")
                            && !name.contains(['<', ' ', '{'])
                            && self.data.source_nr(*src, name) == u32::MAX
                            && !wanted.iter().any(|(s, n)| s == src && n == name)
                        {
                            wanted.push((*src, name.to_string()));
                        }
                    }
                }
            }
            for (src, name) in wanted {
                let saved = self.data.source;
                self.data.source = src;
                let pos = *self.lexer.pos();
                let d = self
                    .data
                    .add_def(&name, &pos, crate::data::DefType::Unknown);
                self.data.source = saved;
                if std::env::var_os("LOFT_TRACE_HEADERS").is_some() {
                    eprintln!("[headers] stub {name} (def {d}) in source {src} for a cycle peer");
                }
            }
        }
        let placement = crate::headers::place_group(
            &mut self.data,
            &self.database,
            &mut self.lexer,
            &members,
            &|uf| outside.get(uf).copied(),
        )?;
        // A placed bound holder's method stubs, made as its file's parse made them
        // (`create_bound_method_stubs`): the header carries the holder and its bounds, and its
        // methods are keyed to the stubs (`Data::method_key`), which an instance made below
        // looks up when it checks a bound the holder stands in for.
        let holders: Vec<(u32, Vec<u32>)> = placement
            .defs
            .iter()
            .flatten()
            .filter(|&&d| self.data.def(d).bound_holder && !self.data.def(d).bounds.is_empty())
            .map(|&d| (d, self.data.def(d).bounds.clone()))
            .collect();
        for (holder, bounds) in holders {
            self.create_bound_method_stubs(holder, &bounds);
        }
        // A body that travels in a header names the generic instances its parse made; the
        // program makes each one it lacks as a call would (`headers::PendingInstance`).
        let mut made = Vec::new();
        for p in &placement.pending {
            let name = self.data.def(p.template).name.clone();
            let d = self.instantiate_template(p.template, &name, &p.types);
            if d == u32::MAX {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "internal: placing {} needs `{name}` at {:?}, which could not be made",
                    nodes[group[p.member]].id,
                    p.types
                );
                continue;
            }
            made.push((p.member, p.mark, d));
        }
        crate::headers::patch_instances(&mut self.data, &placement, &made);
        let mut made_of = placement.made;
        for &(member, mark, d) in &made {
            if let Some(m) = made_of.get_mut(member) {
                m.insert(mark, d);
            }
        }
        for (((&m, defs), made), late_vectors) in group
            .iter()
            .zip(placement.defs)
            .zip(made_of)
            .zip(placement.late_vectors)
        {
            let n = &mut nodes[m];
            if let Ok(header) = std::mem::replace(&mut n.header, Err(String::new())) {
                self.placed_headers.push(crate::headers::PlacedFile {
                    header,
                    defs,
                    keys: placement.keys.clone(),
                    made,
                    late_vectors,
                });
            }
            let n = &nodes[m];
            self.placed_files
                .insert(crate::file_access::plain_canonical_str(&n.file));
            // A placed file is a source of the program as a parsed one is: the key a native
            // run is served from holds its hash.
            if self.track_sources && !self.parsed_sources.contains(&n.file) {
                self.parsed_sources.push(n.file.clone());
            }
            self.record_use_path(&n.id, &n.file);
            // The package a placed file belongs to is registered as a parsed file's is
            // (`probe_cmdline_lib_dirs`): its `[c]` shim is linked into the program, and a
            // file placed only because a placed file uses it is resolved by no `use` here.
            let file = n.file.clone();
            self.register_manifest_in_ancestors(&file);
            // What the file's own parse said, which this program does not repeat
            // (`headers::write_diagnostics`): its warnings reach this run as they reached the
            // run that built its unit.  A file is placed once, on the first pass.
            for e in crate::headers::placed_diagnostics(
                &crate::headers::header_path(dir, &n.file, &n.id),
                &n.file,
            ) {
                self.diagnostics.restore_from_cache(e);
            }
            if std::env::var_os("LOFT_TRACE_HEADERS").is_some() {
                eprintln!(
                    "[headers] {} placed from {}{}",
                    n.id,
                    crate::headers::header_path(dir, &n.file, &n.id),
                    if group.len() > 1 {
                        format!(" (a cycle of {})", group.len())
                    } else {
                        String::new()
                    }
                );
            }
        }
        for (file, uses) in member_uses {
            let Some(into) = self.source_loaded_from(&file) else {
                continue;
            };
            for (label, used_file) in uses {
                if let Some(lib) = self.source_loaded_from(&used_file) {
                    self.data.record_bare_use(into, &label, lib);
                }
            }
        }
        Ok(())
    }

    #[cfg(not(feature = "mmap"))]
    #[allow(clippy::unused_self)] // a header is an image: without `mmap` nothing is placed
    pub(super) fn place_from_header(&mut self, _id: &str) {}

    #[cfg(not(feature = "mmap"))]
    #[allow(clippy::unused_self)] // a header is an image: without `mmap` nothing is placed
    pub(super) fn place_at(&mut self, _id: &str, _f: &str) {}

    /// Load library `id` from file `f` as a parse does (`Data::use_add`): on the second
    /// pass at the number the first gave `f`.  The two passes can reach one file under two
    /// names (a package's own `use opt_length` and an outside `use loft_opt::opt_length`, or a
    /// name a placed file's header binds first), and a second number would make every
    /// definition of the file a second time (the H5 cross-pass check).
    pub(super) fn use_add_file(&mut self, id: &str, f: &str) {
        let at = if self.declares() {
            None
        } else {
            self.file_sources
                .get(&crate::file_access::plain_canonical_str(f))
                .copied()
        };
        self.data.use_add_as(id, at);
        let source = self.data.source;
        self.data.key_source(source, f);
    }

    pub(super) fn record_use_path(&mut self, id: &str, f: &str) {
        let canonical = crate::file_access::plain_canonical_str(f);
        if self.declares() {
            let source = self.data.get_source(id);
            if source != u16::MAX {
                self.file_sources.entry(canonical.clone()).or_insert(source);
            }
        }
        if self.headers_dir.is_some() && std::env::var_os("LOFT_TRACE_HEADERS").is_some() {
            eprintln!(
                "[headers] {id} loaded on pass {}: {}",
                if self.first_pass { 1 } else { 2 },
                if self.placed_files.contains(&canonical) {
                    "placed"
                } else {
                    "parsed"
                }
            );
        }
        self.use_paths.insert(id.to_string(), canonical);
    }

    /// The file the CURRENT file means by `use <id>`, when that is a module of its
    /// own package — `<its dir>/<id>.loft` or `<its dir>/lib/<id>.loft`.
    ///
    /// `None` when no such file exists, or when `id` is a declared dependency of the
    /// enclosing package: a dependency name always wins over a same-named file inside
    /// the declaring package, which is the guard `lib_path` already applies.
    pub(super) fn own_module_file(&mut self, id: &str) -> Option<String> {
        let cur_script = self.lexer.pos().file.replace(other_sep(), sep_str());
        let cur_dir = script_dir(&cur_script).to_string();
        if cur_dir.is_empty() {
            return None;
        }
        if self
            .package_declared_deps(&cur_dir)
            .is_some_and(|(_, deps)| deps.contains(id))
        {
            return None;
        }
        self.own_module_path(id)
    }

    /// Where a module of the CURRENT file's own package would live — `<its
    /// dir>/<id>.loft`, `<its dir>/lib/<id>.loft`, or the package root's
    /// `src/<id>.loft` — never the current file itself, with no view on whether
    /// something else should win the name.
    ///
    /// Split out from [`own_module_file`] because `use self::<id>` (loft#949) wants
    /// exactly this probe and NOT its dependency guard: that guard exists so a bare
    /// `use <id>` prefers a declared dependency over a same-named local file, and
    /// `self::` is the spelling that says the author means the local one.
    pub(super) fn own_module_path(&self, id: &str) -> Option<String> {
        let cur_script = self.lexer.pos().file.replace(other_sep(), sep_str());
        let cur_dir = script_dir(&cur_script).to_string();
        if cur_dir.is_empty() {
            return None;
        }
        let sep = sep_str();
        let mut candidates = vec![
            format!("{cur_dir}{sep}{id}.loft"),
            format!("{cur_dir}{sep}lib{sep}{id}.loft"),
        ];
        // loft#976's home of a package's modules is its root's `src/`: a file outside it
        // (`tests/`) finds the module there.  From inside the package's `tests/` subtree it
        // is asked FIRST: a test file is never a module of the package, so `tests/load.loft`
        // beside `tests/lower.loft` must not stand in for `src/load.loft` — the sibling twin of
        // X12 below, where the test file stood in for itself (X16).  A helper with no module of
        // its name in `src/` is still found beside the test.
        if let Some(root) = crate::resolution_scope::project_root(&cur_script) {
            let in_src = root.join("src").join(format!("{id}.loft"));
            let in_src = in_src.to_string_lossy().into_owned();
            let tests =
                crate::file_access::plain_canonical_str(&root.join("tests").to_string_lossy());
            let here_dir = crate::file_access::plain_canonical_str(&cur_dir);
            if std::path::Path::new(&here_dir).starts_with(&tests) {
                candidates.insert(0, in_src);
            } else {
                candidates.push(in_src);
            }
        }
        // A file is never its own module (X12): from `tests/<id>.loft` the first candidate
        // would be the test file itself.
        let here = crate::file_access::plain_canonical_str(&cur_script);
        candidates.into_iter().find(|c| {
            crate::file_access::exists(c) && crate::file_access::plain_canonical_str(c) != here
        })
    }

    /// The `[package] name` of the package the current file belongs to (loft#949).
    ///
    /// This is the qualifier `use self::<module>` registers under, and it has to be
    /// the manifest NAME rather than the package's path: the key reaches a database
    /// type key, which must be identical on every machine that reads the store.  The
    /// registry already enforces that names are unique, so `<name>::<module>` is a
    /// qualifier nothing else in the graph can spell by accident.
    /// Does the package above this file DECLARE `id` as a dependency?
    ///
    /// A declared dependency beats a local file of the same name — the shadow guard in
    /// `lib_path` settles that on purpose — so the own-module preference (loft#976) must
    /// defer to it, or a package holding `src/<dep>.loft` would stop being able to reach
    /// the `<dep>` it depends on.
    pub(super) fn package_declares_dep(&mut self, id: &str) -> bool {
        let cur_script = self.lexer.pos().file.replace(other_sep(), sep_str());
        let cur_dir = script_dir(&cur_script).to_string();
        self.package_declared_deps(&cur_dir)
            .is_some_and(|(_, deps)| deps.contains(id))
    }

    pub(super) fn own_package_name(&mut self) -> Option<String> {
        let cur_script = self.lexer.pos().file.replace(other_sep(), sep_str());
        let cur_dir = script_dir(&cur_script).to_string();
        let (root, _) = self.package_declared_deps(&cur_dir)?;
        let manifest = std::path::Path::new(&root).join("loft.toml");
        self.read_manifest(&manifest.to_string_lossy())?.name
    }

    /// Report when `use <id>` here names a DIFFERENT file from the one already loaded
    /// under that name, so the import below binds the other package's module.
    ///
    /// The module namespace is flat across the dependency graph while the files are
    /// not.  Adding `src/catalogue.loft` to a package whose dependency already has one
    /// leaves only the first loadable, and the loser's functions are then simply
    /// absent — reported as `Unknown function part_list` at a line inside a package
    /// the consumer never edited and cannot fix, with nothing naming a collision
    /// (loft#912).  This says the collision out loud, and names both files.
    ///
    /// **The cure it names is `use self::<id>`, not a rename** (loft#949).  That
    /// spelling binds the local file under `<package>::<id>`, so both modules stay
    /// reachable and no downstream file can take the name — where a rename churns a
    /// file plus every `use` of it and leaves the next collision just as possible.
    /// This diagnostic is the signpost for that opt-in, so it has to say its name;
    /// the opt-in landing without the signpost naming it is what left "a reason to
    /// know you must" missing.  Keyed on whether the file HAS a package, because
    /// `self::` qualifies with `[package] name` and is refused without one — so a
    /// bare script hears the rename instead of a cure that would error.
    ///
    /// **Never an error, and the resolution is unchanged** — deliberately, on a
    /// measurement.  A hard refusal breaks code that builds today: `graphics` ≤ 0.4.2
    /// and `mesh3d` both ship `math` / `mesh` / `scene`, and this repo's own
    /// `tests/fixtures/libs/graphics` depends on the registry `mesh3d` while carrying
    /// its own copies of all three.  Scoping module names to their package is the fix
    /// this is a signpost for; it waits on two things this cannot reach — `use_add`
    /// deriving a new source id from the SIZE of the name map, and
    /// `qualified_type_name` deriving a DATABASE type key from a module's short name
    /// (a package-qualified key must stay machine-independent, so it cannot carry the
    /// package's path).
    ///
    /// **"Bind the local file first" is not the cheap way round that (loft#949).**  It
    /// reads as a change nobody would notice, and the corpus says otherwise: across 65
    /// packages, four module basenames are shipped by two DIFFERENT packages (`glb`,
    /// `math`, `mesh`, `scene`), and **19 sites in shipped library code** — plus 16 in
    /// tests — are a package `use`-ing a name it also ships.  Every one is the
    /// `graphics` ⟷ `mesh3d` overlap above.  Local-first would rebind all of them, and
    /// it does not avoid the blockers either: two modules called `math` then have to
    /// coexist, which is exactly what the flat `use_names` map cannot express.  So the
    /// design owes an answer for coexistence, not just for precedence.
    pub(super) fn module_name_clash(&mut self, id: &str) {
        let Some(own) = self.own_module_file(id) else {
            return;
        };
        let own_canonical = crate::file_access::plain_canonical_str(&own);
        let Some(loaded) = self.use_paths.get(id) else {
            return;
        };
        if *loaded == own_canonical {
            return;
        }
        let loaded = loaded.clone();
        // Both files in ONE package is not the collision this is about.  The text says it —
        // "shared across the whole dependency graph" — and the case that costs a person a
        // diagnosis is a CONSUMER's new file shadowing a DEPENDENCY's.  Two files inside one
        // package are the author's own, the `use` binds the one they meant, and nothing
        // breaks: `tests/<pkg>.loft` beside `src/<pkg>.loft` is an ordinary layout that two
        // of this repo's own fixtures use, and telling that author to rename a file is
        // advice they should ignore (loft#948).  A diagnostic that fires where there is
        // nothing to fix teaches people to skip the ones where there is.
        if Self::same_package(&own_canonical, &loaded) {
            return;
        }
        if !self.module_clash_reported.insert(id.to_string()) {
            return;
        }
        // loft#949 — WHICH WAY the capture runs decides both the tier and who is being
        // told.  Two shapes reach this line:
        //
        //   (a) a package `use`s a name that another package in the graph also ships and
        //       loaded first.  Both authors can see it in their own builds, and it is
        //       what the corpus is full of — `graphics` ⟷ `mesh3d` over `math` / `mesh` /
        //       `scene`, 19 sites in shipped library code.  Advice.
        //
        //   (b) the ROOT PROJECT added a file whose basename a DEPENDENCY was already
        //       using, so the dependency's own module never loads and its `use` binds the
        //       consumer's file.  The dependency is unchanged, published, and green on its
        //       own; its answer changes because something downstream added a file.  That
        //       is a wrong result — the filed case computed 100 where the package alone
        //       computes 42 — and by the tier rule a diagnostic gates exactly when
        //       ignoring it can produce one.  Warning.
        //
        // The split matters because advice is routinely filtered: the reporting consumer's
        // harness pipes through `grep -viE "^  Warning"` and its build scripts drop
        // `^advice`, so the only sign of a changed answer was being discarded by design.
        // Keeping (a) at advice is what lets (b) gate without failing the CI of every
        // library that ships an overlapping basename today.
        let root_project = crate::resolution_scope::project_root(&self.database.source_dir);
        let inside = |file: &str, root: &std::path::Path| {
            crate::file_access::plain_canonical(std::path::Path::new(file)).starts_with(root)
        };
        let captured_by_root = root_project
            .as_ref()
            .is_some_and(|root| inside(&loaded, root) && !inside(&own_canonical, root));
        if captured_by_root {
            // The reader here is the CONSUMER, and the file they can edit is their own —
            // they cannot add a `use self::` to a dependency they did not write.  Name the
            // durable cure too, because it is the one that ends the class for everyone
            // downstream of that package.
            diagnostic!(
                self.lexer,
                Level::Warning,
                code = "module-name-shadowed",
                "this project's '{loaded}' captured the module name '{id}', which \
                 dependency module '{own_canonical}' was already using — a module's file \
                 name is shared across the whole dependency graph, so that dependency's \
                 own '{id}' never loads and this `use` binds the project's file instead. \
                 The dependency now answers differently than it does on its own. Rename \
                 this project's '{id}.loft'; the dependency's author can end it for every \
                 consumer by writing `use self::{id}`"
            );
            return;
        }
        // Name the cure that KEEPS this package's answer, not just the one that
        // renames around the collision (loft#949).  `use self::<id>` binds the local
        // file under `<package>::<id>`, so both modules stay reachable and no
        // downstream file can capture the name — but it needs a `[package] name` to
        // qualify with, and without one it is refused.  A bare script therefore hears
        // only the cure that works for it.
        let cure = match self.own_package_name() {
            Some(_) => format!("Write `use self::{id}` to bind this package's own file"),
            None => "Rename one file and its `use` if you meant the other".to_string(),
        };
        diagnostic!(
            self.lexer,
            Level::Advice,
            code = "module-name-shadowed",
            "module '{id}' is declared by two files — '{own_canonical}' and '{loaded}' — \
             and a module's file name is shared across the whole dependency graph, so \
             this `use` binds the second one. {cure}"
        );
    }

    /// loft#788 — refuse a bare name that two imports both bind, naming both
    /// packages and what to write instead.
    ///
    /// The binding still happens (first import wins), so this is the ONLY thing
    /// standing between a consumer and a source line whose meaning depends on
    /// the order of the `use` block above it. Both orders compile for a function
    /// or a constant, and they answer differently — the struct case merely
    /// happens to error on a field the author never named.
    ///
    /// Reported at the USE and not at the `use`: two packages may share a name
    /// the program never writes bare, and that program is well-defined and
    /// compiles today (COMPATIBILITY.md — no functioning program breaks).
    ///
    /// Once per NAME, in whichever pass reaches it first. Not pass-2-only: a
    /// first-wins binding to the wrong package's struct raises "Unknown field"
    /// during pass 1 and the parse stops there, so a pass-2 check stays silent
    /// in the case it explains.
    pub(crate) fn refuse_ambiguous_import(&mut self, name: &str, winner: u32) {
        if winner == u32::MAX || self.ambiguity_reported.contains(name) {
            return;
        }
        // loft#826 — an unresolved forward-reference stub is not a declaration.
        //
        // A file that names a type its importer declares registers a `Unknown`
        // stub in its OWN source, and that stub is pub-visible, so it imports
        // back into the importer like any other public name.  With two such
        // files the second stub lands on the first and is recorded here as a
        // rival — and the message then told the author to write `helper::Thing`
        // or `second::Thing` when neither file declares `Thing` at all and the
        // one that does was the line above.  A qualification naming a package
        // that has no such type cannot resolve, so following the advice was a
        // dead end in both directions.
        //
        // Reported at USE (see above), so by the time this runs every stub that
        // was going to resolve has: one still `Unknown` here declares nothing
        // and never will.  Dropping them can only remove a claim that was
        // false; a genuine two-package collision has real defs on both sides.
        //
        // The WINNER can be such a stub too (loft#1766): in pass 1 a use can be reached
        // before `resolve_deferred_unknowns` has run, and a glob import of a file that
        // names a type from its mutual-`use` partner carries that file's stub in first.
        // So count real declarations on both sides; fewer than two is no collision.
        // Asked at every use of an imported name: no rival is the common answer, and it
        // allocates nothing.
        if self.data.ambiguous_with(name).is_empty() {
            return;
        }
        let is_stub = |d: u32| matches!(self.data.def(d).def_type(), DefType::Unknown);
        let candidates = || {
            std::iter::once(winner)
                .chain(self.data.ambiguous_with(name).iter().copied())
                .filter(|&d| !is_stub(d))
        };
        // Counted before anything is collected: a rival that is only a stub is the common
        // case under a mutual `use`, and it must not cost an allocation per use.
        let mut seen = candidates();
        let Some(first) = seen.next() else {
            return;
        };
        if !seen.any(|d| d != first) {
            return;
        }
        let mut real: Vec<u32> = candidates().collect();
        real.dedup();
        let winner = real[0];
        let others: Vec<u32> = real[1..].to_vec();
        self.ambiguity_reported.insert(name.to_string());
        // `n_` is the storage spelling of a function, never the source spelling —
        // a message telling someone to write `pkg::n_shared` names something
        // they cannot type.
        let mut spellings: Vec<String> = std::iter::once(winner)
            .chain(others.iter().copied())
            .map(|d| self.data.qualified_type_name(d).replace("::n_", "::"))
            .collect();
        spellings.sort();
        spellings.dedup();
        let bare = name.strip_prefix("n_").unwrap_or(name);
        // loft#949 — a module taken with `use self::<m>` registers under the
        // package-qualified key `<pkg>::<m>`, so its spelling here reads
        // `pkg::mod::name`: THREE segments, which the expression parser does not
        // accept.  Suggesting it would repeat the mistake the comment above this
        // function records — a cure that cannot be typed is a dead end in both
        // directions — so a scoped rival names the two cures that do work.
        let scoped: Vec<&String> = spellings
            .iter()
            .filter(|s| s.matches("::").count() > 1)
            .collect();
        if scoped.is_empty() {
            diagnostic!(
                self.lexer,
                Level::Error,
                "`{bare}` is declared by more than one package here — write {} to say which",
                spellings.join(" or ")
            );
            return;
        }
        // The module name out of `<pkg>::<module>::<name>`, for the alias example.
        let module = scoped
            .first()
            .and_then(|s| s.split("::").nth(1))
            .unwrap_or("that module");
        diagnostic!(
            self.lexer,
            Level::Error,
            "`{bare}` is declared by more than one module here — {}. A package's own \
             module is scoped to it and has no bare qualifier, so nothing here picks \
             between them: alias yours (`use self::{module} as m;` then `m::{bare}`), \
             or import the other one by name so only one `{bare}` is in scope",
            spellings.join(" and ")
        );
    }

    /// loft#826 — the message for a name that is declared, but by the file that
    /// `use`d this one.
    ///
    /// `use helper;` imports helper's public names into the importer.  It does
    /// not import the importer's names into helper, and helper is parsed BEFORE
    /// the importer reaches its own definitions — so the name genuinely is not
    /// there.  Nothing in "Unknown function make — did you mean 'move'?" says
    /// so, and the author is looking straight at `make` two files away.
    ///
    /// Returns `None` when no importer declares it, so every caller keeps its
    /// existing message for the ordinary case.  The cure is the one that
    /// actually compiles: a third file both `use`, verified end to end by
    /// `tests/package_layout.rs::shared_sibling_carries_types_and_functions`.
    pub(crate) fn importer_boundary_note(&self, storage_name: &str) -> Option<String> {
        let d_nr = self.data.declared_by_importer(storage_name)?;
        let bare = storage_name.strip_prefix("n_").unwrap_or(storage_name);
        let pos = self.data.def(d_nr).position();
        let file = crate::file_access::name_of(pos.file.as_str());
        // When this file ALSO has a bare `use` of that file, the two files already `use`
        // each other, and a mutual import resolves both ways (the p173 cycle): the cure is
        // to import the name, `use errand::*;` or `use errand::(Errand);`, with no file moved.
        let def_source = self.data.def(d_nr).source;
        if let Some(q) = self.data.bare_use_qualifier(self.data.source, def_source) {
            return Some(format!(
                "`{bare}` is declared in {file}:{}, which this file `use`s bare — a bare \
                 `use {q};` brings in only the `{q}::` qualifier.  Import the name: \
                 `use {q}::*;` or `use {q}::({bare});`.",
                pos.line
            ));
        }
        Some(format!(
            "`{bare}` is declared in {file}:{}, which `use`s this file — a `use` \
             imports the used file's names into the file that used it, never the \
             other way round.  Move `{bare}` into a file that BOTH `use`, and \
             `use` it here.",
            pos.line
        ))
    }
}

/// @PLN249 — a file a `use` reaches through the headers, while the parser places it
/// (`Parser::place_file`): the name it is used by, its path, its header or why it has none fit
/// to place, and the files it uses among those reached.
#[cfg(feature = "mmap")]
struct HeaderNode {
    id: String,
    file: String,
    header: Result<crate::headers::Header, String>,
    uses: Vec<usize>,
}
