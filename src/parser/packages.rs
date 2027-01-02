// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! Resolving a `use` target to a FILE (PACKAGES.md): the probes in their order — the
//! project's lib, the package's own name, declared path and registry dependencies, siblings,
//! the command-line and `LOFT_LIB` directories, the user's installed packages, the registry
//! cache — the lockfile and floors that govern a version, and the manifest's side effects
//! once a package is placed.

use super::{Level, Parser, Position, diagnostic_format, env, manifest, other_sep, sep, sep_str};

/// Does the file `path` names exist?  An empty name names nothing: `file_access` reads it
/// as `.`, which every resolution probe here would take for a hit.
pub(super) fn file_exists(path: &str) -> bool {
    !path.is_empty() && crate::file_access::exists(path)
}

/// Build the "you probably meant `pkg::name`" hint for an unresolved bare call, or
/// `None` when no published package exports such a free function.
///
/// Bare calls into a library require an import (`pkg::name(…)` or `use pkg::(name);`);
/// when a published package exports `name`, the hint names the package and import spelling.
///
/// `resolved` lists the packages this compilation resolved (loft#789). When `name` is
/// exported by a registry package whose name is already in `resolved` (for example via
/// `--lib`), the two packages share a name without sharing `name`, so the hint reports
/// that mismatch instead of advising a redundant `use`.
#[cfg(feature = "registry")]
pub(super) fn registry_fn_hint(name: &str, resolved: &[String]) -> Option<String> {
    let pkgs = crate::registry_index::packages_exporting_fn(name);
    let first = pkgs.first()?;
    // The useful diagnosis when the name collides: two packages share it, and
    // the one in this build is not the one the index describes.
    if let Some(here) = pkgs.iter().find(|p| resolved.iter().any(|r| &r == p)) {
        return Some(format!(
            "Unknown function {name} — the `{here}` this build resolved does not have it, \
             and the registry's `{here}` does. These are different packages of the same name"
        ));
    }
    let provider = if pkgs.len() == 1 {
        format!("the `{first}` package provides it")
    } else {
        let names: Vec<String> = pkgs.iter().map(|p| format!("`{p}`")).collect();
        format!("the {} packages provide it", names.join(" / "))
    };
    Some(format!(
        "Unknown function {name} — {provider}; call `{first}::{name}(…)`, or add `use {first}::({name});` and call it bare"
    ))
}

/// Registry-less build: no index to consult, so no hint.
#[cfg(not(feature = "registry"))]
pub(super) fn registry_fn_hint(_name: &str, _resolved: &[String]) -> Option<String> {
    None
}

/// Directory portion of a normalised script path, or `""` if the path is bare.
pub(super) fn script_dir(cur_script: &str) -> &str {
    cur_script.rfind(sep()).map_or("", |p| &cur_script[0..p])
}

/// Return the ancestor directory above `/tests/` when `cur_dir` lives inside a
/// `tests/` tree, or `""` otherwise, so scripts under `tests/` can locate the
/// project-root `lib/` directory.
pub(super) fn tests_base_dir(cur_dir: &str) -> &str {
    let tests_infix = format!("{0}tests{0}", sep());
    if let Some(idx) = cur_dir.find(tests_infix.as_str()) {
        &cur_dir[..idx]
    } else {
        ""
    }
}

/// Pure-resolution result from [`Parser::lib_path_manifest_resolve`].
/// Callers decide when to apply manifest side effects (native-lib registration,
/// dependency queueing, etc.): [`Parser::lib_path_manifest`] applies them
/// immediately, while the package-mode driver builds its package graph first
/// and defers side effects until after pass-1 parsing.
pub(super) struct ResolvedPkg {
    pkg_dir: String,
    pub(super) entry: String,
    /// `None` when the package directory exists but has no `loft.toml`
    /// (pure multi-file package without a manifest).
    manifest: Option<manifest::Manifest>,
}

/// Where a `use` name was found (`Parser::lib_path`).
#[derive(Clone)]
pub(super) struct FoundLib {
    file: String,
    from: FoundIn,
}

/// What the search read beside the file, and a second look applies again.
#[derive(Clone, Default)]
pub(super) enum FoundIn {
    /// Nothing: the file stands alone.
    #[default]
    File,
    /// The manifest of a package that lies in this directory.
    Directory(String),
    /// The manifest in this package root.
    Package(std::path::PathBuf),
}

impl Parser {
    /// The entry file of a dependency declared by PATH — `dep = { path = "…" }` relative to
    /// the manifest's directory `d`, or the project's `lib/<dep>` — read from the package's
    /// own manifest and touching nothing else; `None` for a registry dependency.
    pub(super) fn dep_entry_by_path(
        &self,
        d: &std::path::Path,
        dep: &str,
        value: &str,
    ) -> Option<String> {
        let root = match crate::manifest::extract_path_dep(value) {
            Some(path) => d.join(path),
            None => d.join("lib").join(dep),
        };
        let toml = root.join("loft.toml");
        if !crate::file_access::exists(&toml) {
            return None;
        }
        let man = self.read_manifest(&toml.to_string_lossy())?;
        let entry = man.entry.unwrap_or_else(|| format!("src/{dep}.loft"));
        let entry = root.join(entry);
        crate::file_access::exists(&entry).then(|| entry.to_string_lossy().into_owned())
    }

    /// The extracted copy of a REGISTRY dependency `dep` declared as `value` by the manifest
    /// in `d`: the version `d/loft.lock` pins when that copy is in the cache, else the newest
    /// cached copy this loft can load that satisfies the declared range.  A pure read of the
    /// lock and the cache directory — no index, no network, nothing queued; `None` for a
    /// `path =` dependency (those resolve by path) and when nothing is extracted yet (the
    /// install that follows loads the package the ordinary way, and its triggers fire from
    /// the next parse).
    #[cfg(feature = "registry")]
    pub(super) fn registry_dep_root(
        d: &std::path::Path,
        dep: &str,
        value: &str,
    ) -> Option<std::path::PathBuf> {
        if crate::manifest::extract_path_dep(value).is_some() {
            return None;
        }
        if let Some(root) = Self::locked_dep_root(d, dep, value) {
            return Some(root);
        }
        let constraints: Vec<String> = crate::manifest::extract_version_req(value)
            .map(|v| vec![v.to_string()])
            .unwrap_or_default();
        // @C166 — the range of a published release stays in its floor's API line.
        let line = crate::registry_index::is_published_release_dir(d)
            .then(|| {
                constraints
                    .first()
                    .and_then(|c| crate::registry_index::api_line_floor(c))
            })
            .flatten();
        crate::registry_index::newest_cached_loadable_in_line(dep, &constraints, line.as_deref())
            .map(|(_, dir)| dir)
    }

    #[cfg(not(feature = "registry"))]
    pub(super) fn registry_dep_root(
        _d: &std::path::Path,
        _dep: &str,
        _value: &str,
    ) -> Option<std::path::PathBuf> {
        None
    }

    /// `@C173` — the cached copy of registry dependency `dep` that the lock in `d` pins, when
    /// it pins one and the copy is there: what a pinned `use` loads, ahead of a same-named
    /// directory beside the project.  `None` for a path dependency.
    #[cfg(feature = "registry")]
    pub(super) fn locked_dep_root(
        d: &std::path::Path,
        dep: &str,
        value: &str,
    ) -> Option<std::path::PathBuf> {
        if crate::manifest::extract_path_dep(value).is_some() {
            return None;
        }
        let lock = crate::lockfile::read_lockfile(&d.join("loft.lock")).ok()??;
        let pin = lock.packages.iter().find(|p| p.name == dep)?;
        let root = crate::registry_index::cache_dir().join(format!("{dep}-{}", pin.version));
        crate::file_access::exists(root.join("loft.toml")).then_some(root)
    }

    #[cfg(not(feature = "registry"))]
    pub(super) fn locked_dep_root(
        _d: &std::path::Path,
        _dep: &str,
        _value: &str,
    ) -> Option<std::path::PathBuf> {
        None
    }

    /// Read and parse the `loft.toml` at `path` ([`crate::manifest::read_manifest`]), keeping
    /// what its lexer could not read for [`Self::report_manifest_errors`].  A manifest is read
    /// from some twenty places of the parse, most of which can only skip what they cannot
    /// use; reported once the dependencies are resolved, a malformed `loft.toml` reads as
    /// itself rather than as whatever it failed to declare (a type of the dependency whose
    /// path it garbled reading as "Undefined type").
    pub(super) fn read_manifest(&self, path: &str) -> Option<crate::manifest::Manifest> {
        let m = crate::manifest::read_manifest(path)?;
        let mut pending = self.manifest_errors.borrow_mut();
        for e in &m.errors {
            if !pending.contains(e) {
                pending.push(e.clone());
            }
        }
        drop(pending);
        Some(m)
    }

    /// Report the manifests read since the last call that the lexer could not read
    /// ([`Self::read_manifest`]), each once per parse, at the manifest's own line.  Kept, such
    /// a string is a value with `?` where the author's characters were — a Windows path's
    /// `\a` — and the run then fails on what it should have declared.
    pub(super) fn report_manifest_errors(&mut self) {
        self.judge_own_manifest();
        let mut pending = self.manifest_errors.take();
        if let Some(line) = self.sandbox.unread.filter(|_| !self.default) {
            pending.push(crate::manifest::ManifestError {
                file: "loft.toml".to_string(),
                line,
                col: 1,
                message: "this line of the sandbox policy cannot be read: close every bracket and \
                          quote, write a list as `mods = [\"a.loft\", \"b.loft\"]`, a limit as \
                          a whole number and `native_ffi` as `true` or `false`"
                    .to_string(),
            });
        }
        for e in pending {
            if self.reported_manifest_errors.contains(&e) {
                continue;
            }
            let at = Position {
                file: crate::lexer::FileName::from(e.file.as_str()),
                line: e.line,
                pos: e.col,
            };
            self.lexer.pos_diagnostic(Level::Error, &at, &e.message);
            self.reported_manifest_errors.push(e);
        }
    }

    /// The package this parse loads is a library a consumer uses, not the author's own program:
    /// its manifest is not judged.  A worker loads a placed library this way, and a finding
    /// only the library's author can cure must not decide whether the consumer runs.
    pub(crate) fn load_for_a_consumer(&mut self) {
        self.judged_own_manifest = true;
    }

    /// The manifest of the package the program lies in, held against the list of names
    /// ([`crate::manifest_names`]), once.  Its author is the one reader who can change it, so a
    /// package reached by `use` is never judged, and neither is a published release in the
    /// registry cache.  A dependency nothing on this machine answers is held against the
    /// registry's index as it lies here; without an index nothing is said, and nothing is
    /// fetched.
    fn judge_own_manifest(&mut self) {
        if self.default || self.judged_own_manifest {
            return;
        }
        self.judged_own_manifest = true;
        let Some(root) = crate::resolution_scope::project_root(&self.database.source_dir) else {
            return;
        };
        #[cfg(feature = "registry")]
        if crate::registry_index::is_published_release_dir(&root) {
            return;
        }
        let toml = root.join("loft.toml");
        let Ok(content) = crate::file_access::read_to_string(&toml) else {
            return;
        };
        let file = crate::lexer::FileName::from(&*toml.to_string_lossy());
        let judged = crate::manifest_names::judge(&content);
        for f in judged.findings {
            let at = Position {
                file,
                line: f.line,
                pos: f.col,
            };
            self.lexer
                .pos_diagnostic_coded(Level::Error, &at, f.code, &f.message);
        }
        #[cfg(feature = "registry")]
        {
            let open: Vec<_> = judged
                .wanted
                .into_iter()
                .filter(|w| !self.dependency_answered(&root, &w.name))
                .collect();
            if open.is_empty() {
                return;
            }
            let Some(names) = crate::registry_index::package_names() else {
                return;
            };
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            for w in open {
                if names.contains(&w.name.as_str()) {
                    continue;
                }
                let at = Position {
                    file,
                    line: w.line,
                    pos: w.col,
                };
                self.lexer.pos_diagnostic_coded(
                    Level::Error,
                    &at,
                    "unknown-dependency",
                    &crate::manifest_names::unknown_dependency(&w.name, &names),
                );
            }
        }
    }

    /// Something on this machine answers dependency `name` where the resolution looks: a
    /// package or a file of that name in a library directory, beside the project, or a cached
    /// release.
    #[cfg(feature = "registry")]
    fn dependency_answered(&self, root: &std::path::Path, name: &str) -> bool {
        let mut dirs = vec![root.join("lib")];
        dirs.extend(root.parent().map(std::path::Path::to_path_buf));
        dirs.extend(
            crate::registry_index::cache_dir()
                .parent()
                .map(|d| d.join("lib")),
        );
        dirs.extend(
            self.flag_lib_dirs
                .iter()
                .chain(&self.lib_dirs)
                .map(std::path::PathBuf::from),
        );
        if let Some(v) = env::var_os("LOFT_LIB") {
            dirs.extend(env::split_paths(&v));
        }
        dirs.iter().any(|d| {
            crate::file_access::exists(d.join(name))
                || crate::file_access::exists(d.join(format!("{name}.loft")))
        }) || crate::registry_index::installed_packages()
            .iter()
            .any(|(n, _, _)| n == name)
    }

    /// Whether `path` names an existing file, asked for a `use`: the look is an input of the
    /// resolution ([`crate::resolution_inputs`]), whatever it finds.
    fn holds(&self, path: &str) -> bool {
        self.resolution_inputs.place(path);
        file_exists(path)
    }

    /// [`Self::holds`] for a path built as one.
    fn holds_path(&self, path: impl AsRef<std::path::Path>) -> bool {
        self.holds(&path.as_ref().to_string_lossy())
    }

    /// [`Self::holds`] for a directory.
    fn holds_dir(&self, path: &std::path::Path) -> bool {
        self.resolution_inputs.place(&path.to_string_lossy());
        crate::file_access::is_dir(path)
    }

    /// The file that `use id` names in the file being read.
    ///
    /// `@FR-F-Lookup` — a name of a file is looked up once in a program's parse: the second pass
    /// takes the answer of the first, and only applies the manifest of the package again.
    pub(super) fn lib_path(&mut self, id: &str) -> String {
        let key = (id.to_string(), self.lexer.pos().file);
        if let Some(found) = self.found_libs.get(&key).cloned() {
            match found.from {
                FoundIn::Directory(dir) => {
                    let _ = self.lib_path_manifest(&dir, id);
                }
                FoundIn::Package(root) => {
                    self.register_native_manifest(&root.join("loft.toml"), &root);
                }
                FoundIn::File => {}
            }
            return found.file;
        }
        self.found_in = FoundIn::File;
        let file = self.find_lib(id);
        if self.holds(&file) {
            let from = std::mem::take(&mut self.found_in);
            self.found_libs.insert(
                key,
                FoundLib {
                    file: file.clone(),
                    from,
                },
            );
        }
        file
    }

    fn find_lib(&mut self, id: &str) -> String {
        // @PLN249 B10d — a per-file build's library process names its one file directly; its
        // package's manifest is read as any lookup of the file reads it, so the file's `#c`
        // bindings take the package's libraries (an optional one is resolved when first called).
        if let Some(f) = crate::per_file::unit_use(id) {
            self.register_manifest_in_ancestors(&f);
            return f;
        }
        // Under the `wasm` feature, VIRT_FS wins over filesystem lookups.
        #[cfg(feature = "wasm")]
        if self.lexer.page_file(&format!("{id}.loft")).is_some() {
            return format!("{id}.loft");
        }

        let cur_script = self.lexer.pos().file.replace(other_sep(), sep_str());
        let cur_dir_owned = script_dir(&cur_script).to_string();
        let base_dir_owned = tests_base_dir(&cur_dir_owned).to_string();
        let cur_dir = cur_dir_owned.as_str();
        let base_dir = base_dir_owned.as_str();

        // Try each strategy in order; first one that finds the file wins.
        // `f` starts as the cheapest guess (project-local `lib/<id>.loft` or
        // `<id>.loft`); subsequent strategies overwrite only when `f` does
        // not yet resolve to an existing file.
        // Dep-shadowing guard: a name declared under [dependencies] in the
        // current package's manifest must resolve as a dependency — never to
        // a same-named `.loft` file inside the declaring package.  Without
        // this, `use server` in a package that also contains `server.loft`
        // loads the package file (the package root sits in `lib_dirs` for
        // intra-package `use`), silently shadowing the library: its types
        // vanish and every consumer in the package breaks.
        let shadow_root = self
            .package_declared_deps(cur_dir)
            .filter(|(_, deps)| deps.contains(id))
            .map(|(root, _)| root);
        // `@C173` — which copy a name loads: what this run says, then what the project
        // declares, then what merely lies in a directory.
        //   0. the importing package's own name;
        //   1. a `--lib` directory of this command line — unless the name is a module beside
        //      the importing file, which a flag never rebinds;
        //   2. a `{ path = … }` dependency, a module beside the importing file, the lock's pin;
        //   3. for a name nothing pins, everything else as before: the working directory's
        //      and the script's `lib/`, sibling packages, the import directories, `LOFT_LIB`,
        //      `~/.loft/lib`, the registry.  A pinned name skips them, so a same-named file
        //      in a directory never replaces the version the lock records.
        if self.program_scope.is_none() {
            let entry = self.program_entry.map(crate::lexer::FileName::as_str);
            self.program_scope = Some(crate::resolution_scope::resolution_scope(
                entry.unwrap_or(&cur_script),
            ));
        }
        let scope = self
            .program_scope
            .clone()
            .unwrap_or(crate::resolution_scope::ResolutionScope::Bare);
        let pin = self.pin_for(id, &scope, &cur_script);
        let mut f = String::new();
        self.probe_own_package(id, cur_dir, &mut f);
        let flag_hit = if self.holds(&f) || self.module_beside(id, cur_dir) {
            None
        } else {
            self.flag_lib_hit(id)
        };
        if let Some(hit) = &flag_hit {
            f.clone_from(hit);
            self.lib_flag_overrides(id, &f, cur_dir, pin.as_deref());
        }
        // loft#963 — except where the declaration points INTO the package.  A
        // `{ path = "lib/mylib" }` dep is in-tree by definition, so the guard above
        // matched the very directory the declaration named: `probe_manifest_path_dep`
        // resolved it, the next sweep wiped it, `--lib lib/` resolved it again, and the
        // sweep after that wiped it too.  The declaration was therefore strictly worse
        // than saying nothing — without it `--lib` worked — and the error still read
        // "searched lib/, lib_dirs, and sibling packages" while lib_dirs held the answer.
        //
        // The rule the guard is for is a stray same-named MODULE FILE (`use server` in a
        // package that also has `server.loft`); a nested package the manifest points at
        // is the opposite case, and it is named by exactly the path being exempted here.
        let dep_root = self.declared_path_dep_root(id, cur_dir);
        // `@C173` — what this run's `--lib` answered is never a stray module of the package,
        // wherever the flag's directory lies: under the package root it was read as one, and
        // the pin answered after the advice had said the flag's copy runs (loft#2755).
        let blocked = |candidate: &str| {
            if flag_hit.as_deref() == Some(candidate) {
                return false;
            }
            let cand = std::path::Path::new(candidate);
            let cand = crate::file_access::plain_canonical(cand);
            if dep_root.as_ref().is_some_and(|r| cand.starts_with(r)) {
                return false;
            }
            shadow_root
                .as_deref()
                // Canonicalize so relative candidates (cwd inside the
                // package) and the canonical root compare in one space.
                .is_some_and(|root| cand.starts_with(root))
        };

        self.probe_manifest_path_dep(id, cur_dir, &mut f);
        self.probe_root_path_dep(id, &cur_script, &mut f);
        if blocked(&f) {
            f.clear();
        }
        if pin.is_some() {
            self.resolve_pinned(id, cur_dir, &cur_script, &scope, &mut f, &blocked);
            return f;
        }
        if !self.holds(&f) {
            f = self.probe_project_lib(id);
        }
        self.probe_dir_lib(id, cur_dir, &mut f);
        self.probe_dir_lib(id, base_dir, &mut f);
        if blocked(&f) {
            f.clear();
        }
        self.probe_sibling_package(id, cur_dir, &mut f);
        self.probe_script_sibling_dir(id, &cur_script, &mut f);
        if blocked(&f) {
            f.clear();
        }
        self.probe_cmdline_lib_dirs(id, &mut f);
        if blocked(&f) {
            f.clear();
        }
        self.probe_cmdline_lib_dirs_manifest(id, &mut f);
        self.probe_loft_lib_flat(id, &mut f);
        self.probe_loft_lib_manifest(id, &mut f);
        self.probe_user_installed(id, &mut f);
        // A flat `<id>.loft` in the script's own directory is a file the author put beside
        // the program (PACKAGES.md § Resolution order, step 1), so it is probed before the
        // registry: probed after it, a box that happened to cache a same-named package
        // bound that package instead, and a fixture library beside a test asked the
        // network about its own name on every run.
        self.probe_cur_dir_flat(id, cur_dir, &mut f);
        if blocked(&f) {
            f.clear();
        }
        // loft#968 — everything above resolves from something the project SAYS: a path it
        // declares, a `--lib` directory it was given.  What follows resolves from the
        // registry, which is a property of the BOX.  So this is the one line where the two
        // can be told apart.
        let named_by_the_project = self.holds(&f);
        self.probe_auto_install(id, &mut f, &cur_script, &scope);
        self.probe_cache_newest(id, &mut f, &cur_script, &scope);
        if !named_by_the_project && self.holds(&f) {
            self.undeclared_registry_dep(id, &cur_script);
        }
        self.probe_base_dir_flat(id, base_dir, &mut f);
        if blocked(&f) || f.is_empty() {
            f = format!("{id}.loft");
        }
        f
    }

    /// `@C173` — the rest of [`Self::lib_path`] for a name the lock pins, after the explicit
    /// and path-declared copies: a module beside the importing file, then the pin.  Nothing
    /// that merely lies in a directory answers.
    fn resolve_pinned(
        &mut self,
        id: &str,
        cur_dir: &str,
        cur_script: &str,
        scope: &crate::resolution_scope::ResolutionScope,
        f: &mut String,
        blocked: &dyn Fn(&str) -> bool,
    ) {
        self.probe_cur_dir_flat(id, Self::beside_dir(cur_dir), f);
        if blocked(f) {
            f.clear();
        }
        let named_by_the_project = self.holds(f);
        self.probe_governing_lock(id, f, cur_script, scope);
        self.probe_auto_install(id, f, cur_script, scope);
        self.probe_cache_newest(id, f, cur_script, scope);
        // A sidecar pin is a declaration the author made FOR this script (`loft pin`); a
        // project lock records what the manifest resolved, so a name it pins that the
        // manifest never declares is still the box's, not the project's (loft#968).
        if !named_by_the_project
            && self.holds(f)
            && !matches!(
                scope,
                crate::resolution_scope::ResolutionScope::PinnedScript(_)
            )
        {
            self.undeclared_registry_dep(id, cur_script);
        }
        // Nothing that lies in a directory answers for a pinned name, not even the
        // working directory's `<id>.loft` a not-found path would name.
        if !self.holds(f) {
            f.clear();
        }
    }

    /// `@C173` — the version the governing lock pins `id` to, while no declaration in force
    /// has moved away from it; `None` for a name nothing pins, and always without the
    /// registry (a lock pins a registry version).
    #[cfg(feature = "registry")]
    fn pin_for(
        &mut self,
        id: &str,
        scope: &crate::resolution_scope::ResolutionScope,
        cur_script: &str,
    ) -> Option<String> {
        self.lock_pin_in_force(id, scope, cur_script)
    }

    #[cfg(not(feature = "registry"))]
    #[allow(clippy::unused_self)]
    fn pin_for(
        &mut self,
        _id: &str,
        _scope: &crate::resolution_scope::ResolutionScope,
        _cur_script: &str,
    ) -> Option<String> {
        None
    }

    /// Whether `<cur_dir>/<id>.loft` exists: a module of the importing file's own source,
    /// which a `--lib` directory never rebinds.
    pub(super) fn module_beside(&self, id: &str, cur_dir: &str) -> bool {
        self.holds(&format!(
            "{}{}{id}.loft",
            Self::beside_dir(cur_dir),
            sep_str()
        ))
    }

    /// The importing file's directory, `.` for a file named without one (a script run from
    /// its own directory).
    fn beside_dir(cur_dir: &str) -> &str {
        if cur_dir.is_empty() { "." } else { cur_dir }
    }

    /// `@C173` — the copy a `--lib` directory of this run holds for `id`, if any.
    fn flag_lib_hit(&mut self, id: &str) -> Option<String> {
        let mut f = String::new();
        self.probe_flag_lib_dirs(id, &mut f);
        self.holds(&f).then_some(f)
    }

    /// `@C173` — the `--lib` directories of this command line, both layouts: the flat
    /// `<dir>/<id>.loft` and the packaged `<dir>/<id>/src/<id>.loft`, each directory in the
    /// order given.
    fn probe_flag_lib_dirs(&mut self, id: &str, f: &mut String) {
        let flags = self.flag_lib_dirs.clone();
        for l in &flags {
            let flat = format!("{l}{}{id}.loft", sep_str());
            if self.holds_path(&flat) {
                f.clone_from(&flat);
                self.register_manifest_in_ancestors(&flat);
                return;
            }
            if let Some(entry) = self.lib_path_manifest(l, id) {
                *f = entry;
                return;
            }
        }
    }

    /// `@C173` — a `--lib` directory answered for a name the project pins or declares by
    /// path: say once which copy runs, so a patched library is never mistaken for the
    /// released one.
    ///
    /// `advice`: the program runs the copy it was told to run.  Nothing is said for a name
    /// nothing else would have answered — then the flag replaced nothing.  One note per name;
    /// `LOFT_NO_LIB_OVERRIDE` silences it.
    fn lib_flag_overrides(&mut self, id: &str, used: &str, cur_dir: &str, pin: Option<&str>) {
        let declared = self.declared_path_dep_root(id, cur_dir);
        let instead = match (pin, declared) {
            (Some(v), _) => format!("the pinned {id} {v}"),
            (None, Some(root)) => format!("the declared `{}`", root.display()),
            (None, None) => return,
        };
        if std::env::var_os("LOFT_NO_LIB_OVERRIDE").is_some()
            || !self.lib_override_reported.insert(id.to_string())
        {
            return;
        }
        diagnostic!(
            self.lexer,
            Level::Advice,
            code = "lib-flag-override",
            "`use {id}` runs `{used}` from `--lib`, not {instead}"
        );
    }

    /// loft#968 — `use <pkg>` resolved a registry package the project's manifest never
    /// declares.
    ///
    /// The resolution is deliberate and stays: a qualified `lib::fn()` auto-loads, and
    /// self-healing `loft.lock` is a convenience worth keeping.  The silence is the
    /// defect. Nothing in the project distinguished *"we depend on this"* from *"this
    /// happens to be installed on the box that built it"*, so a consumer could delete a
    /// `[dependencies]` line and every test still passed — measured on a 33 000-line
    /// project with ten declared dependencies. The negative gate they wanted (*drop the
    /// dependency and the tests must stop compiling*) could not be written, and a
    /// dependency deleted by accident was invisible to every gate.
    ///
    /// `advice`, not `warning`: the program computes exactly what the language promises,
    /// on this box, today.  What is wrong is that the manifest does not describe the
    /// project — a build-reproducibility fact, not a wrong answer.
    ///
    /// Silent in the two places where there is nothing to declare **into**: a bare script
    /// with no `loft.toml` above it (that is the `pip install` story working), and a
    /// package being parsed out of the registry cache — that manifest belongs to someone
    /// else, and its author is the only one who can act on it.
    #[cfg(feature = "registry")]
    pub(super) fn undeclared_registry_dep(&mut self, id: &str, cur_script: &str) {
        if std::env::var_os("LOFT_NO_UNDECLARED_DEP").is_some() {
            return;
        }
        if Self::script_in_registry_cache(cur_script) {
            return;
        }
        let Some(root) = crate::resolution_scope::project_root(cur_script) else {
            return;
        };
        let manifest_path = root.join("loft.toml");
        let Some(manifest) = self.read_manifest(&manifest_path.to_string_lossy()) else {
            return;
        };
        if manifest.dependencies.iter().any(|(name, _)| name == id) {
            return;
        }
        if !self.undeclared_reported.insert(id.to_string()) {
            return;
        }
        diagnostic!(
            self.lexer,
            Level::Advice,
            code = "undeclared-dependency",
            "`{id}` resolved from the registry, but `{}` does not declare it — so nothing \
             here says whether the project depends on `{id}` or merely runs on a box that \
             has it installed",
            manifest_path.display()
        );
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Mechanical,
            title: format!("run `loft install {id}` to record it under `[dependencies]`"),
            condition: None,
            edit: None,
            concept: "packages",
            concept_ref: "@F55",
        });
    }

    /// No registry, no registry-resolved package to report (loft#968).
    #[cfg(not(feature = "registry"))]
    #[allow(clippy::unused_self)]
    pub(super) fn undeclared_registry_dep(&mut self, _id: &str, _cur_script: &str) {}

    /// Do these two files belong to the same package — the same nearest `loft.toml`?
    ///
    /// Answered by walking up from each, which is the same rule `package_declared_deps` uses
    /// to decide what package a directory is in. A path with no manifest above it (a bare
    /// script) is in no package and so shares one with nothing.
    pub(super) fn same_package(a: &str, b: &str) -> bool {
        let root = |p: &str| -> Option<std::path::PathBuf> {
            let mut dir = crate::file_access::try_plain_canonical(std::path::Path::new(p))?;
            if crate::file_access::is_file(&dir) {
                dir = dir.parent()?.to_path_buf();
            }
            loop {
                if crate::file_access::exists(dir.join("loft.toml")) {
                    return Some(dir);
                }
                dir = dir.parent()?.to_path_buf();
            }
        };
        match (root(a), root(b)) {
            (Some(x), Some(y)) => x == y,
            _ => false,
        }
    }

    /// The package context owning `cur_dir`: the nearest ancestor directory
    /// holding a `loft.toml`, plus that manifest's declared dependency names.
    /// Cached per directory (manifests don't change mid-parse).
    pub(super) fn package_declared_deps(
        &mut self,
        cur_dir: &str,
    ) -> Option<(String, std::collections::HashSet<String>)> {
        if let Some(cached) = self.pkg_dep_cache.get(cur_dir) {
            return cached.clone();
        }
        let mut found = None;
        let start = if cur_dir.is_empty() { "." } else { cur_dir };
        let mut search = crate::file_access::try_plain_canonical(std::path::Path::new(start));
        while let Some(dir) = search {
            let manifest_path = dir.join("loft.toml");
            if crate::file_access::exists(&manifest_path) {
                if let Some(manifest) = self.read_manifest(&manifest_path.to_string_lossy()) {
                    let deps: std::collections::HashSet<String> = manifest
                        .dependencies
                        .iter()
                        .map(|(name, _)| name.clone())
                        .collect();
                    found = Some((dir.to_string_lossy().to_string(), deps));
                }
                break;
            }
            search = dir.parent().map(std::path::Path::to_path_buf);
        }
        self.pkg_dep_cache
            .insert(cur_dir.to_string(), found.clone());
        found
    }

    /// The root project's declared version constraint for dependency `id`, if
    /// any — read once (cached) from the main script's nearest-ancestor
    /// `loft.toml` via `source_dir`.  Threaded into source-level auto-installs
    /// so a root pin overrides the default "resolve newest", including for a
    /// package pulled transitively by a lib that didn't pin it itself.  This is
    /// what makes `glb = "=0.1.0"` (exact) — or any range — an honoured option.
    ///
    /// The REQUIREMENT, never the raw value: an inline table (`{ version = "=0.1.0" }`) is
    /// read through [`crate::manifest::extract_version_req`] here, once, so no caller
    /// compares a version against the table's text.
    #[cfg(feature = "registry")]
    pub(super) fn root_dep_constraint(&mut self, id: &str) -> Option<String> {
        if self.root_dep_pins.is_none() {
            let mut map = std::collections::HashMap::new();
            if let Some(root) = crate::resolution_scope::project_root(&self.database.source_dir) {
                let manifest_path = root.join("loft.toml");
                if let Some(manifest) = self.read_manifest(&manifest_path.to_string_lossy()) {
                    for (name, value) in manifest.dependencies {
                        if let Some(req) = crate::manifest::extract_version_req(&value) {
                            map.insert(name, req.to_string());
                        }
                    }
                }
            }
            self.root_dep_pins = Some(map);
        }
        self.root_dep_pins.as_ref().and_then(|m| m.get(id).cloned())
    }

    /// Initial guess: the project-supplied `lib/<id>.loft`, falling back to
    /// `<id>.loft` in the current working directory.
    pub(super) fn probe_project_lib(&self, id: &str) -> String {
        let f = format!("lib{0}{id}.loft", sep_str());
        if self.holds(&f) {
            f
        } else {
            format!("{id}.loft")
        }
    }

    /// Resolve `use <id>` against the enclosing package's own `[package] name` first (loft#2010).
    ///
    /// A package is identified by its manifest's name, regardless of the checkout directory's
    /// name, so `tests/` inside a package always resolves `use <id>` to its own entry rather
    /// than falling through to a sibling directory or an installed registry copy.
    ///
    /// Only the package's own name resolves here, not other modules under its `src/`: binding
    /// internal modules local-first would alter cross-package module precedence (loft#949; see
    /// [`Self::module_name_clash`]).
    pub(super) fn probe_own_package(&mut self, id: &str, cur_dir: &str, f: &mut String) {
        let Some((root, _)) = self.package_declared_deps(cur_dir) else {
            return;
        };
        let root = std::path::PathBuf::from(root);
        let manifest_path = root.join("loft.toml");
        let Some(m) = self.read_manifest(&manifest_path.to_string_lossy()) else {
            return;
        };
        if m.name.as_deref() != Some(id) {
            return;
        }
        let Some(candidate) = m
            .entry_or_default()
            .map(|e| root.join(e))
            .filter(|c| crate::file_access::is_file(c))
        else {
            return;
        };
        *f = candidate.to_string_lossy().into_owned();
        self.register_native_manifest(&manifest_path, &root);
    }

    /// `<dir>/lib/<id>.loft` — a `lib/` directory relative to `dir`
    /// (called for the script's own dir, then for the base dir when the
    /// script lives inside a `/tests/` tree).
    pub(super) fn probe_dir_lib(&self, id: &str, dir: &str, f: &mut String) {
        if !dir.is_empty() && !self.holds(f) {
            *f = format!("{dir}{0}lib{0}{id}.loft", sep_str());
        }
    }

    /// #337 / PACKAGES.md resolution step 2 — `[dependencies] <id> =
    /// { path = "…" }` in the consuming package's `loft.toml`.  Walk up
    /// from `cur_dir` to the owning manifest; if it declares `id` as a
    /// path dependency, resolve the path relative to the manifest's
    /// directory and locate the dep package's entry file (its own
    /// `[library] entry`, defaulting to `src/<id>.loft`).  Registers the
    /// dep's manifest so its `#native` symbols resolve, mirroring
    /// `probe_sibling_package`.
    /// Where the nearest enclosing manifest says dependency `id` lives, when it declares
    /// it as a `{ path = … }` dep — canonicalized, or `None` for a registry dep or no
    /// declaration at all.
    ///
    /// Read by the dep-shadowing guard in [`Self::lib_path`], which otherwise treats an
    /// in-tree path dep as a file shadowing the dependency it IS (loft#963).  Walks to
    /// the same manifest [`Self::probe_manifest_path_dep`] resolves against, so the
    /// exemption and the resolution cannot name different directories.
    pub(super) fn declared_path_dep_root(
        &self,
        id: &str,
        cur_dir: &str,
    ) -> Option<std::path::PathBuf> {
        if cur_dir.is_empty() {
            return None;
        }
        let mut search_dir = std::path::Path::new(cur_dir).to_path_buf();
        loop {
            let manifest_path = search_dir.join("loft.toml");
            if crate::file_access::exists(&manifest_path) {
                let rel = self
                    .read_manifest(&manifest_path.to_string_lossy())
                    .and_then(|m| {
                        m.dependencies.iter().find_map(|(name, value)| {
                            (name == id)
                                .then(|| crate::manifest::extract_path_dep(value))
                                .flatten()
                                .map(str::to_string)
                        })
                    })?;
                let root = search_dir.join(rel);
                return Some(crate::file_access::plain_canonical(&root));
            }
            search_dir = search_dir.parent()?.to_path_buf();
        }
    }

    pub(super) fn probe_manifest_path_dep(&mut self, id: &str, cur_dir: &str, f: &mut String) {
        if self.holds(f) || cur_dir.is_empty() {
            return;
        }
        let mut search_dir = std::path::Path::new(cur_dir).to_path_buf();
        loop {
            let manifest_path = search_dir.join("loft.toml");
            if crate::file_access::exists(&manifest_path) {
                let dep_rel = self
                    .read_manifest(&manifest_path.to_string_lossy())
                    .and_then(|m| {
                        m.dependencies.iter().find_map(|(name, value)| {
                            (name == id)
                                .then(|| crate::manifest::extract_path_dep(value))
                                .flatten()
                                .map(str::to_string)
                        })
                    });
                if let Some(rel) = dep_rel {
                    let pkg_root = search_dir.join(rel);
                    let dep_manifest = pkg_root.join("loft.toml");
                    let entry = crate::file_access::exists(&dep_manifest)
                        .then(|| self.read_manifest(&dep_manifest.to_string_lossy()))
                        .flatten()
                        .and_then(|m| m.entry)
                        .unwrap_or_else(|| format!("src{}{id}.loft", sep_str()));
                    let file = pkg_root.join(entry);
                    if self.holds_path(&file) {
                        *f = file.to_string_lossy().to_string();
                        if crate::file_access::exists(&dep_manifest) {
                            self.register_native_manifest(&dep_manifest, &pkg_root);
                        }
                    }
                }
                break;
            }
            let Some(p) = search_dir.parent() else {
                break;
            };
            search_dir = p.to_path_buf();
        }
    }

    /// loft#1849 — the ROOT project's `{ path = … }` declaration of `id` answers a `use id`
    /// anywhere in the program, not only in the root's own files.
    ///
    /// PACKAGES.md: "The root project's declared constraints pin the whole tree, including
    /// packages pulled in transitively by a `use` inside a dependency", and a package loads
    /// once.  Every other project-side probe looks from the IMPORTING file's directory, so a
    /// `use graphics` inside a path dependency `input` never saw the root's declaration: it
    /// fell to the registry, and that copy — being loaded first — became the program's,
    /// whatever the root said.  Which copy a program compiled against depended on the order
    /// of its `use` lines.
    ///
    /// The importing package's own range must still hold for the copy the root names; when
    /// it does not, the two declarations disagree and the program is refused, naming both
    /// ([`Self::loaded_copy_meets_declaring_range`]).
    pub(super) fn probe_root_path_dep(&mut self, id: &str, cur_script: &str, f: &mut String) {
        if self.holds(f) {
            return;
        }
        let Some(root) = crate::resolution_scope::project_root(&self.database.source_dir) else {
            return;
        };
        let root_dir = root.to_string_lossy().to_string();
        self.probe_manifest_path_dep(id, &root_dir, f);
        if self.holds(f)
            && let Some(pkg_root) = self.declared_path_dep_root(id, &root_dir)
        {
            self.loaded_copy_meets_declaring_range(id, cur_script, &pkg_root);
        }
    }

    /// The version of the copy of `id` this program loads (the package at `pkg_root`) against
    /// the range the package whose file says `use id` names for it — refused when it falls
    /// outside, because a copy the importer excludes is the silent mismatch loft#1849 is.
    /// Asked where the copy is chosen ([`Self::probe_root_path_dep`]) AND where a later
    /// `use` finds it already loaded, so the verdict cannot depend on which `use` came first.
    #[cfg(feature = "registry")]
    pub(super) fn loaded_copy_meets_declaring_range(
        &mut self,
        id: &str,
        cur_script: &str,
        pkg_root: &std::path::Path,
    ) {
        let Some(range) = self.declaring_range(cur_script, id) else {
            return;
        };
        let Some(version) = self
            .read_manifest(&pkg_root.join("loft.toml").to_string_lossy())
            .and_then(|m| m.version)
        else {
            return;
        };
        if crate::registry_index::satisfies(&version, &range) {
            return;
        }
        let importer = crate::resolution_scope::project_root(cur_script)
            .and_then(|r| self.read_manifest(&r.join("loft.toml").to_string_lossy()))
            .and_then(|m| m.name)
            .unwrap_or_else(|| cur_script.to_string());
        diagnostic!(
            self.lexer,
            Level::Error,
            "`{importer}` needs `{id} {range}`, and the copy of `{id}` this program loads ({}) \
             is {version} — the two declarations disagree, so neither copy can stand in for \
             the other",
            pkg_root.display()
        );
    }

    #[cfg(not(feature = "registry"))]
    #[allow(clippy::unused_self)]
    pub(super) fn loaded_copy_meets_declaring_range(
        &mut self,
        _id: &str,
        _cur_script: &str,
        _pkg_root: &std::path::Path,
    ) {
    }

    /// `@FR-F-Lookup` — the copy of `id` this program loads (the package at `loaded`) against the
    /// path the package whose file says `use id` declares for it: another directory is another
    /// copy, also where both hold one version, and is refused.  A `--lib` directory of this run
    /// answers for every file (`@C173`).
    pub(super) fn loaded_copy_is_the_declared_one(
        &mut self,
        id: &str,
        cur_script: &str,
        loaded: &std::path::Path,
    ) {
        let loaded = crate::file_access::plain_canonical(loaded);
        let Some(declared) = self.declared_path_dep_root(id, script_dir(cur_script)) else {
            return;
        };
        if declared == loaded
            || self
                .flag_lib_dirs
                .iter()
                .any(|d| loaded.starts_with(std::path::Path::new(d)))
        {
            return;
        }
        let here = self.package_name_of(cur_script);
        let mut users: Vec<String> = self
            .use_paths
            .values()
            .cloned()
            .chain(self.program_entry.map(|f| f.to_string()))
            .filter(|file| {
                self.declared_path_dep_root(id, script_dir(file)).as_ref() == Some(&loaded)
            })
            .collect();
        users.sort();
        let other = match users.first() {
            Some(file) => format!("the one `{}` declares", self.package_name_of(file)),
            None => "the one it found first".to_string(),
        };
        diagnostic!(
            self.lexer,
            Level::Error,
            "`{here}` declares `{id}` at {}, and this program loads {other}, at {} — a program \
             holds one copy of a library, and a path names one directory, whatever version lies \
             there.\n  fix: give both the same path, or choose the copy for this run with \
             `--lib {}`",
            declared.display(),
            loaded.display(),
            loaded.display()
        );
    }

    /// The name of the package `file` belongs to, or `file` where it belongs to none.
    fn package_name_of(&self, file: &str) -> String {
        crate::resolution_scope::project_root(file)
            .and_then(|r| self.read_manifest(&r.join("loft.toml").to_string_lossy()))
            .and_then(|m| m.name)
            .unwrap_or_else(|| file.to_string())
    }

    /// Walk up from `cur_dir` looking for a `loft.toml`; on hit, the package's
    /// parent directory may contain sibling packages.  When the sibling is
    /// found directly (not via `lib_path_manifest`), the sibling's own
    /// `loft.toml` must be registered so its `#native` symbols resolve.
    pub(super) fn probe_sibling_package(&mut self, id: &str, cur_dir: &str, f: &mut String) {
        if self.holds(f) || cur_dir.is_empty() {
            return;
        }
        let mut search_dir = std::path::Path::new(cur_dir).to_path_buf();
        loop {
            if crate::file_access::exists(search_dir.join("loft.toml")) {
                if let Some(parent) = search_dir.parent()
                    && let Some(path) = self.find_sibling_file(parent, id)
                {
                    *f = path.to_string_lossy().to_string();
                    let pkg_root = parent.join(id);
                    let manifest = pkg_root.join("loft.toml");
                    if crate::file_access::exists(&manifest) {
                        self.register_native_manifest(&manifest, &pkg_root);
                    }
                }
                break;
            }
            let Some(p) = search_dir.parent() else {
                break;
            };
            search_dir = p.to_path_buf();
        }
    }

    /// Sibling lookup: prefer `<parent>/<id>/src/<id>.loft`, fall back to
    /// flat `<parent>/<id>.loft`.
    pub(super) fn find_sibling_file(
        &self,
        parent: &std::path::Path,
        id: &str,
    ) -> Option<std::path::PathBuf> {
        let nested = parent.join(id).join("src").join(format!("{id}.loft"));
        if self.holds_path(&nested) {
            return Some(nested);
        }
        let flat = parent.join(format!("{id}.loft"));
        self.holds_path(&flat).then_some(flat)
    }

    /// A directory named after the current script (minus the `.loft` suffix).
    pub(super) fn probe_script_sibling_dir(&self, id: &str, cur_script: &str, f: &mut String) {
        if !self.holds(f) && cur_script.len() >= 5 {
            *f = format!(
                "{}{}{id}.loft",
                &cur_script[0..cur_script.len() - 5],
                sep_str()
            );
        }
    }

    /// The directories searched for what `file` names: those of the command line and the program,
    /// then those the manifest of `file`'s own package adds.  What another package's manifest adds
    /// is no answer here, so which packages were read before decides nothing (`@FR-F-Lookup`).
    pub(super) fn search_dirs(&mut self, file: &str) -> Vec<String> {
        let mut dirs = self.lib_dirs.clone();
        if let Some((root, _)) = self.package_declared_deps(script_dir(file)) {
            for (of, dir) in &self.package_dirs {
                if *of == root && !dirs.contains(dir) {
                    dirs.push(dir.clone());
                }
            }
        }
        dirs
    }

    /// `--lib` / `--project` command-line flag directories, flat layout.
    /// Registers any discovered `loft.toml` in the file's ancestry.
    pub(super) fn probe_cmdline_lib_dirs(&mut self, id: &str, f: &mut String) {
        if self.holds(f) {
            return;
        }
        let here = self.lexer.pos().file;
        let lib_dirs = self.search_dirs(here.as_str());
        for l in &lib_dirs {
            let candidate = format!("{l}{}{id}.loft", sep_str());
            if self.holds_path(&candidate) {
                f.clone_from(&candidate);
                self.register_manifest_in_ancestors(&candidate);
                break;
            }
        }
    }

    /// Scan ancestor directories for a `loft.toml` and register the first one
    /// found.  Called when a file was resolved directly (not through
    /// `lib_path_manifest`), so its owning package's native crate would
    /// otherwise never be registered.
    pub(super) fn register_manifest_in_ancestors(&mut self, candidate: &str) {
        let mut search = std::path::Path::new(candidate)
            .parent()
            .map(std::path::Path::to_path_buf);
        while let Some(dir) = search {
            let manifest = dir.join("loft.toml");
            if crate::file_access::exists(&manifest) {
                self.register_native_manifest(&manifest, &dir);
                return;
            }
            search = dir.parent().map(std::path::Path::to_path_buf);
        }
    }

    /// `--lib` / `--project` directories, packaged layout
    /// (`<dir>/<id>/src/<id>.loft`).
    pub(super) fn probe_cmdline_lib_dirs_manifest(&mut self, id: &str, f: &mut String) {
        if self.holds(f) {
            return;
        }
        let here = self.lexer.pos().file;
        let lib_dirs = self.search_dirs(here.as_str());
        for l in &lib_dirs {
            if let Some(entry) = self.lib_path_manifest(l, id) {
                *f = entry;
                return;
            }
        }
    }

    /// `LOFT_LIB` env var, flat layout (`<dir>/<id>.loft`).
    pub(super) fn probe_loft_lib_flat(&self, id: &str, f: &mut String) {
        if self.holds(f) {
            return;
        }
        let Some(v) = env::var_os("LOFT_LIB") else {
            return;
        };
        for l in env::split_paths(&v) {
            let candidate = l.join(format!("{id}.loft"));
            if self.holds_path(&candidate) {
                *f = candidate.to_string_lossy().replace(other_sep(), sep_str());
                return;
            }
        }
    }

    /// `LOFT_LIB` env var, packaged layout (via `lib_path_manifest`).
    pub(super) fn probe_loft_lib_manifest(&mut self, id: &str, f: &mut String) {
        if self.holds(f) {
            return;
        }
        let Some(v) = env::var_os("LOFT_LIB") else {
            return;
        };
        for l in env::split_paths(&v) {
            let l = l.to_string_lossy().replace(other_sep(), sep_str());
            if let Some(entry) = self.lib_path_manifest(&l, id) {
                *f = entry;
                return;
            }
        }
    }

    /// `~/.loft/lib/<id>/src/<id>.loft` — packages installed via `loft install`.
    pub(super) fn probe_user_installed(&mut self, id: &str, f: &mut String) {
        if self.holds(f) {
            return;
        }
        let home = env::var("HOME")
            .or_else(|_| env::var("USERPROFILE"))
            .unwrap_or_default();
        if home.is_empty() {
            return;
        }
        let user_lib = format!("{home}/.loft/lib");
        if let Some(entry) = self.lib_path_manifest(&user_lib, id) {
            *f = entry;
        }
    }

    /// @C167 — what the advisory feed says about a registry package this program loads, from
    /// [`crate::registry_advisories::assess`] (the one verdict the install reads too): a
    /// `security_critical` advisory refuses the build with a compile error naming the advisory
    /// and the fixed release, unless `LOFT_SECURITY_OVERRIDE` lists it; `security_high` warns
    /// (and refuses under `LOFT_STRICT_SECURITY=1`); `security_low`, `bug` and `deprecated`
    /// print one line.  Only a VERIFIED cached feed counts, read once per process and never
    /// fetched mid-parse (the install and a shipped build refresh it), unless the caller
    /// supplied its own (`advisory_feed`).  Once per (package, release), however many `use`
    /// paths reach it.
    #[cfg(feature = "registry")]
    pub(super) fn check_advisory(&mut self, name: &str, version: &str) {
        let key = (name.to_string(), version.to_string());
        if !self.advisory_checked.insert(key) {
            return;
        }
        self.resolution_inputs
            .stamped(&crate::registry_advisories::advisories_paths().0);
        let Some(feed) = self
            .advisory_feed
            .as_ref()
            .or_else(|| crate::registry_advisories::verified_cached_feed())
        else {
            return;
        };
        let verdict = crate::registry_advisories::assess(name, version, feed);
        for line in &verdict.lines {
            eprintln!("{line}");
        }
        if let Some(why) = verdict.refusal {
            diagnostic!(self.lexer, Level::Error, "{why}");
        }
    }

    /// No-op when registry feature is off.
    #[cfg(not(feature = "registry"))]
    #[allow(clippy::unused_self, dead_code)]
    pub(super) fn check_advisory(&mut self, _name: &str, _version: &str) {}

    /// Resolve `id` against the single lockfile governing this program.
    ///
    /// [`crate::resolution_scope::resolution_scope`] determines which lockfile governs:
    /// a package's root `loft.lock`, `<script>.loft.lock` beside a pinned script, or none
    /// in `Bare` scope (the working directory's `loft.lock` is never consulted).
    ///
    /// Returns `true` when this probe resolved `id`, letting callers distinguish an
    /// author-declared pin from an unpinned local install (loft#968).
    #[cfg(feature = "registry")]
    pub(super) fn probe_governing_lock(
        &mut self,
        id: &str,
        f: &mut String,
        cur_script: &str,
        scope: &crate::resolution_scope::ResolutionScope,
    ) -> bool {
        if self.holds(f) {
            return false;
        }
        // `None` means `Bare` scope or a superseded lock entry: no active pin governs `id`.
        let Some(version) = self.lock_pin_in_force(id, scope, cur_script) else {
            return false;
        };
        self.resolve_registry_installed(id, &version, f);
        if self.holds(f) {
            self.pin_behind_notice(id, &version, cur_script, scope);
            return true;
        }
        false
    }

    /// No-op when the registry feature is off — a lockfile pins a REGISTRY version, and
    /// without the registry machinery there is nothing for it to name.
    #[cfg(not(feature = "registry"))]
    #[allow(clippy::unused_self)]
    pub(super) fn probe_governing_lock(
        &mut self,
        _id: &str,
        _f: &mut String,
        _cur_script: &str,
        _scope: &crate::resolution_scope::ResolutionScope,
    ) -> bool {
        false
    }

    /// The governing lock's version for `id`, when no declaration in force has since
    /// excluded it: the root `loft.toml`'s, and that of the package whose file says
    /// `use id` (`cur_script`).
    ///
    /// [`crate::install::constraint_for`] owns that rule: a lock records how the manifest
    /// was last resolved, so when a manifest constraint excludes the locked version, the
    /// manifest constraint wins.
    #[cfg(feature = "registry")]
    pub(super) fn lock_pin_in_force(
        &mut self,
        id: &str,
        scope: &crate::resolution_scope::ResolutionScope,
        cur_script: &str,
    ) -> Option<String> {
        let pinned = scope.pinned_version(id)?;
        let stands = |declared: Option<String>| {
            crate::install::constraint_for(Some(&pinned), declared.as_deref()).as_deref()
                == Some(pinned.as_str())
        };
        (stands(self.root_dep_constraint(id)) && stands(self.declaring_range(cur_script, id)))
            .then_some(pinned.clone())
    }

    /// Point `f` at an installed registry package's extracted source, given the
    /// resolved `version`. The shared tail of every registry resolve path
    /// (`extract_dir` → `lib_path_manifest`). Separated (#634) so a transitive
    /// dep can be resolved straight from the install REPORT — a cache-internal
    /// auto-install writes no lockfile (it must not mutate the immutable cache),
    /// so a resolver that could only learn the version by reading a lockfile back
    /// would leave `use <dep>` unresolved even though the package is installed.
    #[cfg(feature = "registry")]
    pub(super) fn resolve_registry_installed(&mut self, id: &str, version: &str, f: &mut String) {
        if !f.is_empty() && self.holds(f) {
            return;
        }
        let install_dir = crate::registry_index::extract_dir(id, version);
        let Some(parent) = install_dir.parent().and_then(std::path::Path::to_str) else {
            return;
        };
        let parent = parent.to_string();
        let Some(versioned_name) = crate::file_access::file_name(&install_dir) else {
            return;
        };
        if let Some(entry) = self.lib_path_manifest(&parent, &versioned_name) {
            self.check_advisory(id, version);
            *f = entry;
        }
    }

    /// How a `use` of this parse asks the registry.  A parse that only looks is governed by the
    /// project's lock as a run is, and records nothing in it.
    #[cfg(feature = "registry")]
    fn use_options(
        &self,
        scope: &crate::resolution_scope::ResolutionScope,
        in_registry_cache: bool,
    ) -> crate::install::InstallOptions {
        let mut opts = crate::install::options_for_use(
            scope,
            in_registry_cache,
            std::env::var_os("LOFT_OFFLINE").is_some(),
        );
        opts.skip_lockfile |= self.looks_only;
        opts
    }

    /// Auto-install `id` from the registry on `use` when prior local and lockfile probes
    /// leave it unresolved and `id` is a known package in the registry catalog.
    ///
    /// Fetches, extracts, and updates the governing lockfile (when applicable), then
    /// resolves `f` to the installed package's entry.
    ///
    /// Suppressed when `LOFT_OFFLINE` or `LOFT_NO_AUTO_INSTALL` is set. Cold installs
    /// print `[registry] ...` progress lines; cache hits resolved earlier by
    /// [`Self::probe_governing_lock`] stay silent.
    #[cfg(feature = "registry")]
    pub(super) fn probe_auto_install(
        &mut self,
        id: &str,
        f: &mut String,
        cur_script: &str,
        scope: &crate::resolution_scope::ResolutionScope,
    ) {
        // A governed parse resolves what its program installed (`Parser::govern_by`).
        if self.governed || self.holds(f) {
            return;
        }
        // Off-switches.
        if std::env::var("LOFT_OFFLINE").is_ok() {
            return;
        }
        if std::env::var("LOFT_NO_AUTO_INSTALL").is_ok() {
            return;
        }
        self.resolution_inputs
            .stamped(&crate::registry_index::index_paths().0);
        // Already decided this run: resolve to the SAME version rather than asking the
        // registry a second time.  Both parse passes walk this path, and a second
        // decision could answer differently — a run whose two passes read two different
        // files is a worse failure than the one this probe exists to prevent.
        if self.install_failed.contains(id) {
            return;
        }
        if let Some(known) = self.auto_installed.get(id).cloned() {
            if let Some(version) = known {
                self.resolve_registry_installed(id, &version, f);
            }
            return;
        }
        // A transitive dep discovered while parsing an ALREADY-CACHED package
        // (`~/.loft/registry/<pkg>/src/...`) has no consumer project: the only
        // `loft.toml` the walk-up finds is the cached dep's own, so recording there
        // would mutate the immutable cache — a harmless stray file on Unix, but an
        // ENOENT that aborts the whole resolution on Windows (nightly
        // `moros_glb_cli_end_to_end`).  Install without recording.
        let in_registry_cache = Self::script_in_registry_cache(cur_script);
        // Governing lock, writable lock target, and mandatory signature verification come
        // from one shared helper (`options_for_use`).
        let mut opts = self.use_options(scope, in_registry_cache);
        // Honour every declaration in force: the governing lock's exact version, the root
        // project's `[dependencies]` range (including transitive imports), and the range
        // declared by the package whose file contains `use id` (loft#1849).
        let pinned = self.lock_pin_in_force(id, scope, cur_script);
        let pin = crate::install::use_constraint(
            pinned.as_deref(),
            self.root_dep_constraint(id).as_deref(),
            self.declaring_range(cur_script, id).as_deref(),
        );
        let line = self.library_api_line(id, cur_script, scope);
        // @C166 — a `use` inside a published library the project did not pin lands on the
        // version the library's declared ranges resolve to together (`library_set`), so
        // `use gpu_gl` takes the gpu_gl that builds against the gpu its sibling `use gpu` was
        // held on (loft#2866).
        let set_pin = if line.is_some() {
            self.library_set(cur_script, &opts)
                .and_then(|set| set.get(id).cloned())
        } else {
            None
        };
        // A published library tested as its own project has no lock.  A package its tests `use`
        // and it does not declare joins the versions its declared ranges resolve to
        // (loft#3022).
        if line.is_none()
            && in_registry_cache
            && crate::resolution_scope::project_root(cur_script)
                == crate::resolution_scope::project_root(&self.database.source_dir)
            && let Some(set) = self.library_set(cur_script, &opts)
        {
            opts.beside = set;
        }
        let (pin, line) = match set_pin {
            Some(exact) => (Some(exact), None),
            None => (pin, line),
        };
        match crate::install::auto_install_for_run(
            id,
            pin.as_deref(),
            &opts,
            line.as_deref(),
            &mut self.auto_install_run,
        ) {
            Ok(Some(report)) => {
                // Resolve `f` straight from the install report's version — no
                // lockfile round-trip (#634): a cache-internal install writes no
                // lockfile, so the lockfile-based probes below would leave a
                // freshly-installed transitive dep unresolved (`use <dep>` → "not
                // found") even though it is on disk. The report carries the exact
                // version, whether newly installed or already cached.
                let resolved = report
                    .installed
                    .iter()
                    .chain(report.skipped_cached.iter())
                    .find(|(n, _)| n == id)
                    .map(|(_, v)| v.clone());
                if let Some(ref version) = resolved {
                    self.resolve_registry_installed(id, version, f);
                }
                self.auto_installed.insert(id.to_string(), resolved);
                // Fallback for a normal (non-cache) install that DID write a lockfile:
                // read back the lock this run just recorded the new entry in.
                self.probe_governing_lock(id, f, cur_script, scope);
            }
            Ok(None) => {
                // `id` is not a registry package; let the remaining
                // resolution strategies handle it (or fail with
                // the standard "library not found" diagnostic).  Recorded so the second
                // parse pass does not re-read the index to be told the same thing.
                self.auto_installed.insert(id.to_string(), None);
            }
            Err(e) => {
                // Network failure, sig mismatch, or similar.
                // Print a notice but let resolution fall through —
                // the user may have a path-dep or sibling that
                // resolves anyway, or they may want the standard
                // error.
                eprintln!("[registry] auto-install failed for {id}: {}", e.message);
                self.install_failed.insert(id.to_string());
                if e.registry_answered {
                    self.registry_refused.insert(id.to_string());
                }
            }
        }
    }

    /// No-op when registry feature is off.
    #[cfg(not(feature = "registry"))]
    #[allow(clippy::unused_self)]
    pub(super) fn probe_auto_install(
        &mut self,
        _id: &str,
        _f: &mut String,
        _cur_script: &str,
        _scope: &crate::resolution_scope::ResolutionScope,
    ) {
    }

    /// Resolve every `use` as the program `entry` does — by its lock pins and its root
    /// project's path dependencies (`probe_root_path_dep`) — where a parse with another entry
    /// (a library parsed alone, `native_artifact::parse_library_alone`) would otherwise not.
    pub fn govern_by(&mut self, entry: &str) {
        self.program_scope = Some(crate::resolution_scope::resolution_scope(entry));
        self.governed = true;
        if let Some(dir) = std::path::Path::new(entry).parent() {
            self.database.source_dir = dir.to_string_lossy().to_string();
        }
    }

    /// Emit a one-time notice when a locked or pinned dependency has a newer registry release.
    ///
    /// Because `loft.lock` has no expiry, a pin holds indefinitely unless noticed:
    ///
    /// - **No fetch.** Compares against the cached registry index only; silent when no
    ///   cached index is present.
    /// - **Once per package per run**, and only for packages `use`d by the root program
    ///   rather than transitive dependencies.
    /// - **Silent under `LOFT_OFFLINE`** or `LOFT_NO_UPGRADE_NOTICE`.
    /// - **Silent where nothing is pinned** (`Bare` scope re-resolves on each run).
    ///
    /// Names the matching update command: `loft install <pkg>` for a package manifest, or
    /// `loft pin <script>` for a sidecar-pinned script.
    #[cfg(feature = "registry")]
    pub(super) fn pin_behind_notice(
        &mut self,
        id: &str,
        version: &str,
        cur_script: &str,
        scope: &crate::resolution_scope::ResolutionScope,
    ) {
        if self.governed
            || std::env::var_os("LOFT_NO_UPGRADE_NOTICE").is_some()
            || std::env::var_os("LOFT_OFFLINE").is_some()
        {
            return;
        }
        // A `use` inside an already-cached package is the dependency's own; its pins are
        // its author's business, and the consumer cannot act on them.
        if Self::script_in_registry_cache(cur_script) {
            return;
        }
        if !self.pin_behind_reported.insert(id.to_string()) {
            return;
        }
        let newest = self
            .newest_releases
            .get_or_insert_with(crate::install::newest_cached_releases);
        let Some(newest) = newest.get(id) else {
            return;
        };
        if crate::registry_index::compare_semver(newest, version) != std::cmp::Ordering::Greater {
            return;
        }
        let cure = match scope {
            crate::resolution_scope::ResolutionScope::PinnedScript(_) => {
                format!("loft pin {cur_script}")
            }
            _ => format!("loft install {id}"),
        };
        eprintln!(
            "[registry] {id} {version} is pinned; {newest} is the newest release — run: {cure}"
        );
    }

    /// A script falls back to the newest version already in the cache
    /// that the declaration governing it allows.
    ///
    /// The failure path this exists for: offline (or a registry that cannot be reached),
    /// and the package sitting right there under `~/.loft/registry/`.  That answered
    /// *"Library 'x' not found — searched lib/, lib_dirs, and sibling packages"* in a
    /// directory holding five extracted copies of it, which is the least true message
    /// available.
    ///
    /// **The fallback never answers past a declaration.**  A `Bare` scope declares nothing,
    /// so it takes the newest loadable copy.  A declared scope — a package, a pinned script,
    /// and every library parsed out of the cache, whose own manifest governs its `use`s —
    /// takes the newest loadable copy that satisfies the SAME constraint the online path
    /// resolves under (the governing lock's pin against the root project's range,
    /// [`crate::install::constraint_for`]) AND the range the declaring package itself names
    /// for `id` (PKG_REGISTRY.md § failure path 5: a transitive dep is resolved by the
    /// library's own manifest constraint).  Until loft#1687 a declared scope did not fall
    /// back at all, so `use graphics;` failed offline on `use mesh3d;` inside graphics with
    /// `mesh3d 0.1.1` cached and graphics asking `>=0.1.1`.  Where the cache holds copies and
    /// none satisfies, the constraint and the copies are recorded for the "not found"
    /// message, which then names what was unmet.
    ///
    /// Runs after `probe_auto_install`, so an online run still resolves the newest
    /// RELEASE; the cache only answers when the registry could not.
    #[cfg(feature = "registry")]
    pub(super) fn probe_cache_newest(
        &mut self,
        id: &str,
        f: &mut String,
        cur_script: &str,
        scope: &crate::resolution_scope::ResolutionScope,
    ) {
        if self.holds(f) {
            return;
        }
        let mut constraints: Vec<String> =
            if *scope == crate::resolution_scope::ResolutionScope::Bare {
                Vec::new()
            } else {
                let pinned = self.lock_pin_in_force(id, scope, cur_script);
                let root = self.root_dep_constraint(id);
                crate::install::constraint_for(pinned.as_deref(), root.as_deref())
                    .into_iter()
                    .collect()
            };
        // The package whose file says `use id` declared a range for it, and that holds in
        // every scope: a cached library used from a bare script is bound by its own
        // `[dependencies]` all the same (loft#1687).
        if let Some(own) = self.declaring_range(cur_script, id)
            && !constraints.contains(&own)
        {
            constraints.push(own);
        }
        // @C166 — a published library's range stays in its floor's API line.
        let line = self.library_api_line(id, cur_script, scope);
        if let Some((version, _)) =
            crate::registry_index::newest_cached_loadable_in_line(id, &constraints, line.as_deref())
        {
            self.resolve_registry_installed(id, &version, f);
            return;
        }
        let cached = crate::registry_index::cached_versions(id);
        if !constraints.is_empty() && !cached.is_empty() {
            // An online auto-install already asked (and refreshed its index first), so the
            // registry was not unreachable: it has nothing in range, and its reason is the
            // `[registry]` line above.
            let registry = if self.registry_refused.contains(id) {
                "the registry has no version in range"
            } else {
                "the registry could not be asked"
            };
            self.cache_unmet.insert(
                id.to_string(),
                format!(
                    "{registry}, and no cached copy satisfies `{}` (cached: {})",
                    constraints.join("`, `"),
                    cached.join(", ")
                ),
            );
        }
    }

    /// No-op when the registry feature is off — there is no registry cache to fall back
    /// to.
    #[cfg(not(feature = "registry"))]
    #[allow(clippy::unused_self)]
    pub(super) fn probe_cache_newest(
        &mut self,
        _id: &str,
        _f: &mut String,
        _cur_script: &str,
        _scope: &crate::resolution_scope::ResolutionScope,
    ) {
    }

    /// @C166 — the API line a `use id` in `cur_script` must stay in: the floor of the range
    /// the declaring package names for `id`, when that package is a published release (its
    /// root is in the registry cache, as a library parsed from the cache or tested as its own
    /// project is) and the project neither pins nor declares `id` itself.  `None` otherwise:
    /// a project's own choice resolves to the newest as before.  The one decision both the
    /// auto-install and the cache lookup read.
    #[cfg(feature = "registry")]
    pub(super) fn library_api_line(
        &mut self,
        id: &str,
        cur_script: &str,
        scope: &crate::resolution_scope::ResolutionScope,
    ) -> Option<String> {
        let published = crate::resolution_scope::project_root(cur_script)
            .is_some_and(|dir| crate::registry_index::is_published_release_dir(&dir));
        if !published {
            return None;
        }
        // A lock pin is always a choice.  A declaration is one unless the project IS a
        // published release (a library tested as its own project, as registry validation
        // tests it): then its declarations are the library's floors.
        let root_is_release = crate::resolution_scope::project_root(&self.database.source_dir)
            .is_some_and(|dir| crate::registry_index::is_published_release_dir(&dir));
        let project_chose = *scope != crate::resolution_scope::ResolutionScope::Bare
            && (self.lock_pin_in_force(id, scope, cur_script).is_some()
                || (!root_is_release && self.root_dep_constraint(id).is_some()));
        if project_chose {
            return None;
        }
        self.declaring_range(cur_script, id)
            .and_then(|range| crate::registry_index::api_line_floor(&range))
    }

    /// The versions the published library holding `cur_script` resolves its declared ranges to
    /// (`install::declared_set`), computed once per library.
    /// `None` when the library's manifest names no version or the set does not resolve: the
    /// `use` is then resolved on its own, in its API line.
    #[cfg(feature = "registry")]
    fn library_set(
        &mut self,
        cur_script: &str,
        opts: &crate::install::InstallOptions,
    ) -> Option<std::collections::BTreeMap<String, String>> {
        let root = crate::resolution_scope::project_root(cur_script)?;
        let m = self.read_manifest(&root.join("loft.toml").to_string_lossy())?;
        let name = m.name.clone()?;
        let version = m.version.clone()?;
        let key = format!("{name}@{version}");
        if !self.declared_sets.contains_key(&key) {
            let set = crate::install::declared_set(&name, &version, opts).ok();
            self.declared_sets.insert(key.clone(), set);
        }
        self.declared_sets.get(&key)?.clone()
    }

    /// The version range the package declaring `cur_script` names for `id` in its own
    /// `[dependencies]` — `None` when there is no such package, no such entry, or the entry
    /// is a pure path dependency (resolved by path, never from the registry cache).
    #[cfg(feature = "registry")]
    pub(super) fn declaring_range(&self, cur_script: &str, id: &str) -> Option<String> {
        let root = crate::resolution_scope::project_root(cur_script)?;
        let m = self.read_manifest(&root.join("loft.toml").to_string_lossy())?;
        let (_, value) = m.dependencies.iter().find(|(n, _)| n == id)?;
        crate::manifest::extract_version_req(value).map(str::to_string)
    }

    /// Final fallback: beside the parsed file itself.
    pub(super) fn probe_cur_dir_flat(&self, id: &str, cur_dir: &str, f: &mut String) {
        if !cur_dir.is_empty() && !self.holds(f) {
            *f = format!("{cur_dir}{0}{id}.loft", sep_str());
        }
    }

    /// Final fallback for scripts inside a `/tests/` tree.
    pub(super) fn probe_base_dir_flat(&self, id: &str, base_dir: &str, f: &mut String) {
        if !base_dir.is_empty() && !self.holds(f) {
            *f = format!("{base_dir}{0}{id}.loft", sep_str());
        }
    }

    /// Record the `[[font]]` families and `[[embed]]` files this package's `--html` page
    /// carries. Both manifest-registration paths call this helper so libraries reached via
    /// any resolution path preserve their browser declarations; duplicate entries collapse.
    pub(super) fn register_page_declarations(&mut self, m: &manifest::Manifest) {
        for f in &m.fonts {
            if !self.data.declared_fonts.contains(f) {
                self.data.declared_fonts.push(f.clone());
            }
        }
        // Each embed entry records the manifest directory its `source` is relative to, so
        // consumer builds resolve the library's own file.
        for e in &m.embeds {
            if !self.data.declared_embeds.contains(e) {
                self.data.declared_embeds.push(e.clone());
            }
        }
    }

    /// A package its manifest refuses to this loft: said once, though a package is looked for from
    /// more than one place (its header first, then its text), and remembered, so that no later
    /// search adds that it was not found.
    fn refuse_package(&mut self, id: &str, why: &str) {
        self.refused_packages.insert(id.to_string());
        let said = self.lexer.diagnostics().entries();
        if !said.iter().any(|e| e.message == why) {
            diagnostic!(self.lexer, Level::Fatal, "{why}");
        }
    }

    /// Check whether this loft binary satisfies `m.loft_version` (`loft = ">=…"`).
    /// Checked on every path that adopts a manifest (`--lib`, sibling packages, and
    /// ancestor walks) so `use` order cannot bypass a package's runtime floor; an
    /// unsatisfied or malformed requirement emits a fatal diagnostic.
    pub(super) fn loft_floor_holds(&mut self, id: &str, m: &manifest::Manifest) -> bool {
        let Some(ref req) = m.loft_version else {
            return true;
        };
        let current = crate::manifest::LOFT_RUNNING_VERSION;
        match manifest::check_version(req, current) {
            manifest::VersionCheck::Satisfied => true,
            manifest::VersionCheck::Unsatisfied => {
                self.refuse_package(
                    id,
                    &format!("Package '{id}' requires loft {req} but interpreter is {current}"),
                );
                false
            }
            // Reject unparseable version constraints instead of treating them as unconstrained.
            manifest::VersionCheck::Malformed(why) => {
                self.refuse_package(
                    id,
                    &format!(
                        "Package '{id}' has an invalid loft version requirement '{req}': {why}"
                    ),
                );
                false
            }
        }
    }

    /// Register native crate, C library, and browser-bridge metadata from `manifest_path`
    /// when a `.loft` file is resolved directly rather than through [`Self::lib_path_manifest`].
    pub(super) fn register_native_manifest(
        &mut self,
        manifest_path: &std::path::Path,
        pkg_dir: &std::path::Path,
    ) {
        let Some(m) = self.read_manifest(manifest_path.to_str().unwrap_or("")) else {
            return;
        };
        let id = m
            .name
            .clone()
            .unwrap_or_else(|| crate::file_access::file_name(pkg_dir).unwrap_or_default());
        if !self.loft_floor_holds(&id, &m) {
            return;
        }
        self.found_in = FoundIn::Package(pkg_dir.to_path_buf());
        if self.scouting {
            return;
        }
        let pkg_dir = pkg_dir.to_string_lossy().to_string();
        // Register the dlopen-side native lib path (interpreter mode).  The
        // `[library] native = "..."` form registers the cdylib for dlopen;
        // the separate `[native] crate = "..."` block (handled below)
        // registers the rlib for the native-compile path.  Both must run
        // here for sibling-package and ancestor-walk paths, otherwise
        // packages depended on by a no-native parent (e.g. an examples
        // package that uses `lib/server`) lose their native bindings in
        // interpreter mode.
        if let Some(ref stem) = m.native
            && let Some(path) = crate::native_build::host_native_lib(&pkg_dir, stem)
            && !self.pending_native_libs.contains(&path)
        {
            self.pending_native_libs.push(path);
            self.native_lib_regs.push((stem.clone(), pkg_dir.clone()));
        }
        // Mirror `apply_manifest_side_effects`: record normal loft libraries reached via
        // direct, sibling, or ancestor-walk resolution as native-compile candidates so
        // transitive or deduplicated `use` paths still compile their loft functions.
        // Libraries with a hand-written cdylib (`[library] native`) also compile their loft
        // functions when they declare `[native] crate` and C-ABI linking is active.
        if (m.native.is_none() || Self::links_its_native_crate(&m))
            && !self.pending_native_compile.iter().any(|d| d == &pkg_dir)
        {
            self.pending_native_compile.push(pkg_dir.clone());
        }
        self.record_placement(&m, &pkg_dir);
        self.register_c_libraries(&m, &pkg_dir);
        self.register_native_crate(&m, &pkg_dir);
        // Register `[wasm.bridge]` crate, routes, and `host_js` outside the `m.native_crate`
        // guard so browser-only bridge libraries with no `[native]` section still wire their
        // routes in `--html` builds (#453), matching `apply_manifest_side_effects`.
        if let Some(ref bridge_crate) = m.wasm_bridge_crate {
            if !self
                .data
                .wasm_bridge_packages
                .iter()
                .any(|(c, _)| c == bridge_crate)
            {
                self.data
                    .wasm_bridge_packages
                    .push((bridge_crate.clone(), pkg_dir.clone()));
            }
            for (loft_sym, bridge_fn) in &m.wasm_bridge_routes {
                self.data
                    .wasm_bridge_routes
                    .insert(loft_sym.clone(), (bridge_crate.clone(), bridge_fn.clone()));
            }
        }
        if let Some(ref host_js_rel) = m.wasm_bridge_host_js {
            let abs = std::path::Path::new(&pkg_dir).join(host_js_rel);
            let abs_str = abs.to_string_lossy().to_string();
            if !self.data.wasm_bridge_host_js_files.contains(&abs_str) {
                self.data.wasm_bridge_host_js_files.push(abs_str);
            }
        }
        self.register_page_declarations(&m);
    }

    /// Check whether `<dir>/<id>` contains a valid loft package layout.
    /// Reads `loft.toml` when present and validates the interpreter version
    /// requirement.  Emits a fatal diagnostic on version mismatch.
    /// Returns `Some(entry_path)` when the layout exists and the version passes,
    /// `None` otherwise.
    ///
    /// Delegates pure resolution to [`Self::lib_path_manifest_resolve`] and immediately
    /// applies [`Self::apply_manifest_side_effects`]; the package-mode driver calls
    /// `lib_path_manifest_resolve` directly to build the package graph before applying
    /// side effects.
    pub(super) fn lib_path_manifest(&mut self, dir: &str, id: &str) -> Option<String> {
        let resolved = self.lib_path_manifest_resolve(dir, id)?;
        self.found_in = FoundIn::File;
        if let Some(m) = resolved.manifest.as_ref() {
            self.apply_manifest_side_effects(dir, &resolved.pkg_dir, m);
            self.found_in = FoundIn::Directory(dir.to_string());
        }
        Some(resolved.entry)
    }

    /// Pure resolution of `<dir>/<id>` against disk + manifest.  No side
    /// effects on `self.data` / `self.lib_dirs` / `self.pending_*`; the only
    /// state touched is `self.lexer.diagnostics` on a version-mismatch fatal.
    ///
    /// Used by the package-mode driver to enumerate files and package edges
    /// before pass-1 parsing begins without mutating symbol tables prematurely.
    pub(super) fn lib_path_manifest_resolve(&mut self, dir: &str, id: &str) -> Option<ResolvedPkg> {
        // Build package paths with `Path::join` so Windows `--lib` paths keep consistent
        // platform separators rather than mixing `\` and `/`.
        // Accept `--lib` pointing directly at the package directory (when its basename
        // matches `id` and it contains `loft.toml`) as well as at its parent directory
        // (#408), preventing `--lib path/to/pkg` from falling through to a cached copy.
        let dir_pb = std::path::Path::new(dir);
        let pkg_dir_pb = if crate::file_access::file_name(dir_pb).as_deref() == Some(id)
            && crate::file_access::is_file(dir_pb.join("loft.toml"))
        {
            dir_pb.to_path_buf()
        } else {
            dir_pb.join(id)
        };
        if !self.holds_dir(&pkg_dir_pb) {
            return None;
        }
        let pkg_dir = pkg_dir_pb.to_string_lossy().into_owned();
        let manifest_pb = pkg_dir_pb.join("loft.toml");
        let nested_entry = || {
            pkg_dir_pb
                .join("src")
                .join(format!("{id}.loft"))
                .to_string_lossy()
                .into_owned()
        };
        let (entry, manifest) = if crate::file_access::exists(&manifest_pb) {
            let manifest_path = manifest_pb.to_string_lossy().into_owned();
            let m = self.read_manifest(&manifest_path)?;
            if !self.loft_floor_holds(id, &m) {
                return None;
            }
            // Check the semantic compatibility `contract` integer (incremented on breaking
            // semantics changes, independent of the calendar release version). Requiring a
            // newer contract is a fatal error; lagging behind the current contract warns and
            // continues loading.
            if let Some(ref creq) = m.contract {
                let cur = manifest::CONTRACT_VERSION;
                match manifest::check_contract(creq, cur) {
                    manifest::ContractCheck::Ok => {}
                    manifest::ContractCheck::TooOld { required_min } => {
                        self.refuse_package(id, &format!("Package '{id}' requires loft contract >= {required_min} but this loft is contract {cur}"));
                        return None;
                    }
                    manifest::ContractCheck::Drifted { tested_max } => {
                        diagnostic!(
                            self.lexer,
                            Level::Warning,
                            code = "package-contract-drifted",
                            "Package '{id}' was tested against loft contract <= {tested_max} \
                             but this loft is contract {cur} — a breaking change since then \
                             may make it misbehave"
                        );
                        self.lexer.fix_last(crate::diagnostics::Fix {
                            kind: crate::diagnostics::FixKind::Conditional,
                            title: format!(
                                "ask its author to republish `{id}` against contract {cur}"
                            ),
                            condition: Some(
                                "you depend on behaviour a contract bump could have changed"
                                    .to_string(),
                            ),
                            edit: None,
                            concept: "package management",
                            concept_ref: "@F55",
                        });
                    }
                    manifest::ContractCheck::Malformed(why) => {
                        self.refuse_package(id, &format!("Package '{id}' has an invalid loft contract requirement '{creq}': {why}"));
                        return None;
                    }
                }
            }
            let entry = m.entry.as_ref().map_or_else(nested_entry, |e| {
                pkg_dir_pb.join(e).to_string_lossy().into_owned()
            });
            (entry, Some(m))
        } else {
            (nested_entry(), None)
        };
        if self.holds(&entry) {
            Some(ResolvedPkg {
                pkg_dir,
                entry,
                manifest,
            })
        } else {
            None
        }
    }

    /// Record a library whose `[library] placement` requests out-of-process execution.
    ///
    /// An unrecognised `placement` value emits an error rather than falling back to
    /// in-process execution, because both placements have identical functional behaviour
    /// and a silent fallback would hide the missing isolation.
    pub(super) fn record_placement(&mut self, m: &manifest::Manifest, pkg_dir: &str) {
        let Some(ref spelled) = m.placement else {
            return;
        };
        match crate::manifest::Placement::parse(spelled) {
            Ok(p) if p.is_out_of_process() => {
                let name = m
                    .name
                    .clone()
                    .unwrap_or_else(|| crate::file_access::name_of(pkg_dir));
                if !self
                    .pending_placed_libs
                    .iter()
                    .any(|(_, d, _)| d == pkg_dir)
                {
                    self.pending_placed_libs
                        .push((name, pkg_dir.to_string(), p));
                }
            }
            Ok(_) => {}
            Err(why) => self.lexer.diagnostic(
                Level::Error,
                &format!("`[library] placement` for `{pkg_dir}`: {why}"),
            ),
        }
    }

    /// Whether a library with a hand-written cdylib (`[library] native`) also compiles its
    /// loft functions: true when it declares `[native] crate` and C-ABI linking is active
    /// (`rlib` linking under `LOFT_NATIVE_CABI=0` cannot link that crate into a library cdylib).
    fn links_its_native_crate(m: &manifest::Manifest) -> bool {
        m.native_crate.is_some() && crate::platform::native_cabi_link()
    }

    /// @C165 — the headers of `wanted` (dependencies the shim of the package at `pkg_dir`
    /// includes a header of), declared to the shim builder from the copies this parse
    /// registered.  False while one of them is not registered yet.
    fn declare_shim_headers(&self, pkg_dir: &str, wanted: &[String]) -> bool {
        let mut deps = Vec::new();
        for dep in wanted {
            let Some((_, _, dirs)) = self.c_header_dirs.iter().find(|(name, _, _)| name == dep)
            else {
                return false;
            };
            deps.push((dep.clone(), dirs.clone()));
        }
        crate::c_shim::declare_dep_headers(pkg_dir, deps);
        true
    }

    /// Build the shim of the package at `pkg_dir` and answer its `[c]` library entry: the
    /// built library, with the sources it was built from.
    fn built_shim(&mut self, pkg_dir: &str, sources: &[String]) -> Option<(String, Vec<String>)> {
        match crate::c_shim::build(pkg_dir, sources) {
            // The built library, with the sources it was built from: the C backend
            // compiles those into the unit it writes instead of linking the library.
            // Recorded ABSOLUTE: every reader resolves a library's name against its
            // package (`pkg_dir.join(name)`), and the built path already starts with
            // `pkg_dir`, so a relative one doubled it — the loader then found the shim
            // only by a fallback relative to the cwd, which a test run moves (loft#2234).
            Ok(so) => Some((
                crate::file_access::plain_canonical(&so)
                    .to_string_lossy()
                    .into_owned(),
                sources
                    .iter()
                    .map(|s| {
                        std::path::Path::new(pkg_dir)
                            .join(s)
                            .to_string_lossy()
                            .into_owned()
                    })
                    .collect(),
            )),
            // Reported, not swallowed: without the shim its symbols are
            // absent, and the failure the author would otherwise meet is
            // "`#c` symbol not found" at the call — which names neither the
            // shim nor the compiler that could not build it.
            Err(why) => {
                self.lexer
                    .diagnostic(Level::Error, &format!("`[c] shim` for `{pkg_dir}`: {why}"));
                None
            }
        }
    }

    /// Record a package's C library, once.
    fn push_c_library(&mut self, lib: String, pkg_dir: &str, shim: Vec<String>, optional: bool) {
        if !self
            .data
            .c_libraries
            .iter()
            .any(|c| c.name == lib && crate::file_access::same_path(&c.pkg_dir, pkg_dir))
        {
            self.data.c_libraries.push(crate::data::CLibrary {
                name: lib,
                pkg_dir: pkg_dir.to_string(),
                optional,
                shim,
            });
        }
    }

    /// @C165 — build the shims that waited for a dependency's headers.  With `every` false,
    /// those whose dependencies are all registered now: called as each package registers.
    /// With `every` true, also one whose package owns the file being read, whatever is still
    /// missing: called on the second pass, when every package that loads has registered, so
    /// a dependency that never loaded leaves its header absent and the compiler says which
    /// include found nothing.
    pub(super) fn build_pending_shims(&mut self, every: bool) {
        let here = self.lexer.pos().file.to_string();
        if every {
            self.find_shim_dependencies(&here);
        }
        let mut i = 0;
        while i < self.pending_shims.len() {
            let (pkg_dir, _, wanted) = &self.pending_shims[i];
            let ready = wanted
                .iter()
                .all(|dep| self.c_header_dirs.iter().any(|(name, _, _)| name == dep));
            let forced = every && crate::file_access::is_under(&here, pkg_dir);
            if !ready && !forced {
                i += 1;
                continue;
            }
            let (pkg_dir, sources, wanted) = self.pending_shims.remove(i);
            if !self.declare_shim_headers(&pkg_dir, &wanted) {
                let missing: Vec<String> = wanted
                    .iter()
                    .filter(|dep| !self.c_header_dirs.iter().any(|(name, _, _)| name == *dep))
                    .map(|dep| format!("`{dep}`"))
                    .collect();
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "`[c] shim` for `{pkg_dir}`: it includes a header of {}, a dependency this \
                     program did not load",
                    missing.join(" and ")
                );
                continue;
            }
            if let Some((lib, shim)) = self.built_shim(&pkg_dir, &sources) {
                self.push_c_library(lib, &pkg_dir, shim, false);
            }
        }
    }

    /// @C165 — register the dependencies the waiting shim of the package holding file `here`
    /// includes a header of and no `use` has loaded.  A per-file job opens its library by its
    /// path, which queues no manifest dependency, and a library may name one for its headers
    /// alone.
    fn find_shim_dependencies(&mut self, here: &str) {
        let missing: Vec<String> = self
            .pending_shims
            .iter()
            .filter(|(pkg_dir, _, _)| crate::file_access::is_under(here, pkg_dir))
            .flat_map(|(_, _, wanted)| wanted.iter())
            .filter(|dep| !self.c_header_dirs.iter().any(|(name, _, _)| name == *dep))
            .cloned()
            .collect();
        for dep in missing {
            // Resolving a package registers its headers, and builds the shims that waited for
            // them.
            let _ = self.lib_path(&dep);
        }
    }

    /// Register a package's declared C libraries (`[c] libs`) and source shim (`[c] shim`,
    /// compiled via `cc`).
    ///
    /// Both manifest-loading paths call this helper so `#c` bindings resolve external C
    /// libraries and built shims identically across the interpreter's `dlopen`, `--native`
    /// linking, and symbol resolution.
    pub(super) fn register_c_libraries(&mut self, m: &manifest::Manifest, pkg_dir: &str) {
        let mut entries: Vec<(String, Vec<String>)> =
            m.c_libs.iter().map(|l| (l.clone(), Vec::new())).collect();
        // @C165 — where a dependant's shim finds this package's headers: beside its own shim
        // sources.
        let name = m.name.clone().unwrap_or_else(|| {
            crate::file_access::file_name(pkg_dir).unwrap_or_else(|| pkg_dir.to_string())
        });
        if !self.c_header_dirs.iter().any(|(n, _, _)| *n == name) {
            let mut dirs: Vec<String> = Vec::new();
            for s in &m.c_shim {
                let dir = std::path::Path::new(pkg_dir).join(s);
                let dir = dir
                    .parent()
                    .map_or_else(|| pkg_dir.to_string(), |d| d.to_string_lossy().into_owned());
                if !dirs.contains(&dir) {
                    dirs.push(dir);
                }
            }
            self.c_header_dirs.push((name, pkg_dir.to_string(), dirs));
        }
        // A shim that waited for this package's headers can be built now.
        self.build_pending_shims(false);
        if !m.c_shim.is_empty() {
            let deps: Vec<String> = m.dependencies.iter().map(|(d, _)| d.clone()).collect();
            let wanted = crate::c_shim::wanted_deps(pkg_dir, &m.c_shim, &deps);
            if !wanted.is_empty() && !self.declare_shim_headers(pkg_dir, &wanted) {
                // A dependency it includes a header of is not registered yet: the shim is
                // built when this package's own file has resolved its `use`s.
                if !self
                    .pending_shims
                    .iter()
                    .any(|(dir, _, _)| crate::file_access::same_path(dir, pkg_dir))
                {
                    self.pending_shims
                        .push((pkg_dir.to_string(), m.c_shim.clone(), wanted));
                }
            } else if let Some(entry) = self.built_shim(pkg_dir, &m.c_shim) {
                entries.push(entry);
            }
        }
        // Append `[c] optional_libs` flagged as optional. Built shims are never optional:
        // the package ships their source, so a missing shim is already a build error.
        let entries = entries.into_iter().map(|(l, shim)| (l, shim, false)).chain(
            m.c_optional_libs
                .iter()
                .map(|l| (l.clone(), Vec::new(), true)),
        );
        for (lib, shim, optional) in entries {
            self.push_c_library(lib, pkg_dir, shim, optional);
        }
    }

    /// The Rust crate a package is linked against, and which of its functions it holds: for the
    /// C this build writes and for the calls the interpreter makes.
    fn register_native_crate(&mut self, m: &manifest::Manifest, pkg_dir: &str) {
        let Some(crate_name) = &m.native_crate else {
            return;
        };
        let rust_crate = crate_name.replace('-', "_");
        // Two packages may stand on one crate (a component loft ships): each is an owner of the
        // functions in its own directory.
        let owner = (crate_name.clone(), pkg_dir.to_string());
        if !self.data.native_packages.contains(&owner) {
            self.data.native_packages.push(owner);
        }
        for (loft_name, rust_symbol) in &m.native_functions {
            self.data
                .native_symbols
                .insert(loft_name.clone(), rust_symbol.clone());
        }
        // Make `[native.functions]` manifest entries equivalent to `#native "symbol"`
        // annotations by populating `def.native` on matching definitions inside `pkg_dir`,
        // so interpreter native wiring and bytecode dispatch resolve them alongside native
        // codegen's `native_symbols` table.
        for (loft_name, rust_symbol) in &m.native_functions {
            let candidates = [format!("n_{loft_name}"), loft_name.clone()];
            for d_nr in 0..self.data.definitions() {
                let def = self.data.def(d_nr);
                if !def.native().is_empty() {
                    continue;
                }
                if !candidates.iter().any(|c| c == def.name()) {
                    continue;
                }
                if !crate::file_access::is_under(def.position().file.as_str(), pkg_dir) {
                    continue;
                }
                rust_symbol.clone_into(&mut self.data.definitions[d_nr as usize].native);
            }
        }
        // Map only `#native` symbols whose definition lives inside `pkg_dir` so
        // manifest registration order cannot assign one package's symbols to another's
        // Rust crate.
        for d_nr in 0..self.data.definitions() {
            let def = self.data.def(d_nr);
            let sym = def.native();
            if sym.is_empty() {
                continue;
            }
            if !crate::file_access::is_under(def.position().file.as_str(), pkg_dir) {
                continue;
            }
            if self.data.native_symbol_crates.contains_key(sym) {
                continue;
            }
            self.data
                .native_symbol_crates
                .insert(sym.to_string(), rust_crate.clone());
        }
    }

    /// Apply parser-state side effects for a resolved package: native-library and C-library
    /// registration, native-symbol and wasm-bridge bookkeeping, dependency search directories
    /// (`lib_dirs`), and queued transitive package loads (`pending_pkg_deps`).
    pub(super) fn apply_manifest_side_effects(
        &mut self,
        dir: &str,
        pkg_dir: &str,
        m: &manifest::Manifest,
    ) {
        if self.scouting {
            self.queue_dependencies(dir, pkg_dir, m);
            return;
        }
        // register native shared library path for loading after byte_code().
        // Pre-built location first, then auto-build from source (one home:
        // `extensions::resolve_native_lib`, shared with the warm-cache load).
        if let Some(ref stem) = m.native
            && let Some(path) = crate::native_build::host_native_lib(pkg_dir, stem)
            && !self.pending_native_libs.contains(&path)
        {
            self.pending_native_libs.push(path);
            self.native_lib_regs
                .push((stem.clone(), pkg_dir.to_string()));
        }
        // Default-native: record every normal `use`d loft library as a native-compile
        // candidate for the driver to build and load after scope analysis (`pending_native_compile`).
        //   - Libraries with `[library] native` compile their loft functions too when they
        //     declare `[native] crate` under C-ABI linking.
        //   - `LOFT_NO_NATIVE_LIBS=1` clears `pending_native_compile` in the driver to force
        //     interpretation.
        //   - Build failures fall back to interpretation in the driver.
        //   - `[library] compile = "native"` is an accepted no-op since native compilation is
        //     already the default.
        if (m.native.is_none() || Self::links_its_native_crate(m))
            && !self.pending_native_compile.iter().any(|d| d == pkg_dir)
        {
            self.pending_native_compile.push(pkg_dir.to_string());
        }
        // `LOFT_TRACE_NATIVE_GATE=1` — the one library the partition trace never reaches: a
        // hand-written native cdylib with no `[native] crate` to link against, so its LOFT
        // functions (the wrappers around its natives) all run interpreted.
        if let Some(stem) = &m.native
            && !Self::links_its_native_crate(m)
            && std::env::var_os("LOFT_TRACE_NATIVE_GATE").is_some()
        {
            let pkg = crate::file_access::file_name(pkg_dir).unwrap_or_else(|| pkg_dir.to_string());
            eprintln!(
                "[native-gate] {pkg}: its loft functions are interpreted — the library ships a \
                 native crate (`{stem}`), which takes the place of compiling it"
            );
        }
        self.record_placement(m, pkg_dir);
        // PKG.4: register native function symbols and package crate info.
        self.register_c_libraries(m, pkg_dir);
        self.register_native_crate(m, pkg_dir);
        // Register the WASM bridge crate and symbol routes for `--html` builds.
        if let Some(ref bridge_crate) = m.wasm_bridge_crate {
            if !self
                .data
                .wasm_bridge_packages
                .iter()
                .any(|(c, _)| c == bridge_crate)
            {
                self.data
                    .wasm_bridge_packages
                    .push((bridge_crate.clone(), pkg_dir.to_string()));
            }
            for (loft_sym, bridge_fn) in &m.wasm_bridge_routes {
                self.data
                    .wasm_bridge_routes
                    .insert(loft_sym.clone(), (bridge_crate.clone(), bridge_fn.clone()));
            }
        }
        // Resolve `[wasm.bridge].host_js` relative to `pkg_dir` and register its path so
        // the `--html` driver includes it in the HTML preamble.
        if let Some(ref host_js_rel) = m.wasm_bridge_host_js {
            let abs = std::path::Path::new(pkg_dir).join(host_js_rel);
            let abs_str = abs.to_string_lossy().to_string();
            if !self.data.wasm_bridge_host_js_files.contains(&abs_str) {
                self.data.wasm_bridge_host_js_files.push(abs_str);
            }
        }
        self.register_page_declarations(m);
        self.queue_dependencies(dir, pkg_dir, m);
    }

    /// Register the directories the dependencies of a package are searched in, and queue the
    /// ones not loaded yet.
    fn queue_dependencies(&mut self, dir: &str, pkg_dir: &str, m: &manifest::Manifest) {
        // Plain version dependencies (`foo = "0.1"`) register this package's parent `dir`
        // for sibling lookup (`<dir>/<dep_name>`); path dependencies (`foo = { path = "…" }`)
        // resolve relative to `pkg_dir` and register the resolved path's parent directory.
        let root = crate::file_access::plain_canonical_str(pkg_dir);
        for (dep_name, dep_value) in &m.dependencies {
            let resolved_parent = if let Some(path) = manifest::extract_path_dep(dep_value) {
                let dep_pkg_path = std::path::Path::new(pkg_dir).join(path);
                dep_pkg_path
                    .parent()
                    .map_or_else(|| dir.to_string(), |p| p.to_string_lossy().into_owned())
            } else {
                dir.to_string()
            };
            let serves = (root.clone(), resolved_parent.clone());
            if !self.package_dirs.contains(&serves) {
                self.package_dirs.push(serves);
            }
            if self.scouting || !self.data.use_exists(dep_name) {
                let from = self.lexer.pos().file.to_string();
                self.pending_pkg_deps
                    .push((dep_name.clone(), resolved_parent, from));
            }
        }
    }
}

#[cfg(all(test, feature = "registry"))]
mod look_only_tests {
    use crate::parser::Parser;
    use crate::resolution_scope::ResolutionScope;
    use std::path::PathBuf;

    /// A look at a project reads its lock and leaves it; a run of it records there (loft#3228).
    #[test]
    fn a_look_is_governed_by_the_lock_it_does_not_write() {
        let scope = ResolutionScope::Package(PathBuf::from("/proj"));
        let lock = Some(PathBuf::from("/proj/loft.lock"));
        let mut p = Parser::new();
        let run = p.use_options(&scope, false);
        assert_eq!((run.lock_path, run.skip_lockfile), (lock.clone(), false));
        p.looks_only = true;
        let seen = p.use_options(&scope, false);
        assert_eq!((seen.lock_path, seen.skip_lockfile), (lock, true));
    }
}
