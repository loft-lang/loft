// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent): the libraries a file without a `use` loads

//! `@FR-Disp-Trigger`, `@FR-F-Reach` (@C209) — a file that writes no `use` loads the libraries
//! its text names: a qualifier `lib::`, a method, a type or a builder a library provides.  Any
//! file of the program, a used one as its first: what a file may name is decided by the file.
//!
//! A file with a `use` of its own says by hand which libraries it has, so nothing is loaded for
//! it.  A file of another package than the program's loads only what that package has: its own
//! modules and the dependencies its manifest declares ([`Parser::undeclared_in`]).

use super::{ImportSpec, Parser, PendingImport, packages::file_exists};

/// The names a file reaches for that a library could answer, none of them its own.
#[derive(Clone)]
pub(super) struct AutoWants {
    /// `lib::x` — the library is named directly.
    qualifiers: Vec<String>,
    methods: Vec<String>,
    types: Vec<String>,
    builders: Vec<String>,
}

impl AutoWants {
    /// Does the file name anything a library could answer?
    pub(super) fn any(&self) -> bool {
        let AutoWants {
            qualifiers,
            methods,
            types,
            builders,
        } = self;
        [qualifiers, methods, types, builders]
            .iter()
            .any(|names| !names.is_empty())
    }
}

impl Parser {
    /// Load what the file under the cursor names and no `use` of it does, before its
    /// definitions are read, as an explicit `use` would.  True when the cursor went to a
    /// library: that file's own `use`s come first, and the file left is read again after it.
    pub(super) fn auto_use(&mut self) -> bool {
        let file = self.lexer.pos().file;
        let file = file.as_str();
        // A library placed from its header (@PLN249) is loaded at once, where a whole build
        // suspends this file until the library is parsed and then reads it again: the names are
        // asked for a second time, so the imports they bring are queued before the file is read.
        for _visit in 0..2 {
            let wants = self.auto_wants(file);
            let to_load = self.auto_names(file, &wants);
            let (placed, switched) = self.auto_load(file, to_load);
            if switched {
                return true;
            }
            if !placed {
                break;
            }
        }
        false
    }

    /// The libraries that answer what `file` names, which are not loaded yet; for a parser that
    /// only reads the `use` lines, all of them.
    pub(super) fn auto_names(&mut self, file: &str, wants: &AutoWants) -> Vec<String> {
        let mut names = Vec::new();
        self.auto_qualifiers(file, &wants.qualifiers, &mut names);
        self.auto_methods(file, &wants.methods, &mut names);
        self.auto_types(file, &wants.types, &mut names);
        self.auto_builders(file, &wants.builders, &mut names);
        names
    }

    /// What `file` names, read from its text once and kept for its later visits.
    pub(super) fn auto_wants(&mut self, file: &str) -> AutoWants {
        if let Some(c) = self.auto_use_scan_cache.get(file) {
            return c.clone();
        }
        let src = self
            .lexer
            .source_text(file)
            .map_or_else(|| self.read_source(file), str::to_string);
        // A type the file DECLARES is its own, never a trigger: a script with its own
        // `struct Path` must not load a package that also has one — nor one with its own variant
        // `Run { … }` a package's `struct Run`.
        let declared = crate::libscan::scan_declared_names(&src);
        // Likewise a function the file DECLARES: its own `fn set` wins over a library's builder
        // of that name, which `pkg::set(…)` still reaches.  Nor is a name the stdlib (or a loaded
        // file) already defines: the scan hands back slices, and only a survivor is allocated —
        // one key buffer serves every lookup (the allocation pins count each `format!`).
        let (bare, fns, methods) = crate::libscan::scan_bare_calls_and_fn_declarations(&src);
        let mut key = String::with_capacity(64);
        let builders: Vec<String> = bare
            .into_iter()
            .filter(|f| !fns.contains(f))
            .filter(|f| {
                key.clear();
                key.push_str("n_");
                key.push_str(f);
                self.written_def(&key) == u32::MAX
            })
            .map(str::to_string)
            .collect();
        // A method the file DECLARES is in reach: a program's own `fn put(self: Cv, …)` must not
        // load a library that exports a `put`.  The scan sees names, not receivers, so a
        // same-named method of another type needs its `use` — which the library's types usually
        // supply through the type half.
        let wants = AutoWants {
            qualifiers: crate::libscan::scan_qualified_lib_refs(&src),
            methods: crate::libscan::scan_method_calls(&src)
                .into_iter()
                .filter(|m| !methods.contains(&m.as_str()))
                .collect(),
            types: crate::libscan::scan_type_refs(&src)
                .into_iter()
                .filter(|t| !declared.contains(t))
                .collect(),
            builders,
        };
        self.auto_use_scan_cache
            .insert(file.to_string(), wants.clone());
        wants
    }

    fn auto_qualifiers(&mut self, file: &str, names: &[String], to_load: &mut Vec<String>) {
        for name in names {
            if self.data.use_exists(name) && !self.scouting {
                // `@FR-F-Reach` — loaded for this file's qualifier (on the first pass, or by
                // another file first): this file reaches it, where its package has it.
                if !self.loads_by_itself(file, name) {
                    continue;
                }
                let lib = self.data.get_source(name);
                self.data.note_reach_edge(self.data.source, lib);
            } else if self.data.def_nr(name) == u32::MAX && !to_load.contains(name) {
                to_load.push(name.clone());
            }
        }
    }

    /// `obj.method(…)` — the package whose surface has the method: the file's own package and
    /// the dependencies it declares, then the catalogue, read only where those have none.
    fn auto_methods(&mut self, file: &str, methods: &[String], to_load: &mut Vec<String>) {
        if methods.is_empty() {
            return;
        }
        let map = self.trigger_map(file);
        let mut catalog: Option<std::collections::HashMap<String, String>> = None;
        for m in methods {
            let pkg = map.get(m).cloned().or_else(|| {
                catalog
                    .get_or_insert_with(|| self.catalog_trigger_map())
                    .get(m)
                    .cloned()
            });
            if let Some(pkg) = pkg
                && (self.scouting || !self.data.use_exists(&pkg))
                && !to_load.contains(&pkg)
            {
                to_load.push(pkg);
            }
        }
    }

    /// `c: Command = …` names a type a trigger-enabled dependency declares.  Never the
    /// catalogue's: a type neither the file nor a declared package has stays the ordinary
    /// "Undefined type".
    fn auto_types(&mut self, file: &str, types: &[String], to_load: &mut Vec<String>) {
        if types.is_empty() {
            return;
        }
        let _ = self.trigger_map(file);
        for t in types {
            if let Some(pkg) = self.auto_use_type_map.get(t).cloned() {
                self.auto_import(file, &pkg, t, to_load);
            }
        }
    }

    /// A bare `set(words)` names a function a trigger-enabled package DECLARES as a builder
    /// (`[triggers] builders`): the declared packages' first, then the catalogue's.
    fn auto_builders(&mut self, file: &str, builders: &[String], to_load: &mut Vec<String>) {
        if builders.is_empty() {
            return;
        }
        let _ = self.trigger_map(file);
        let mut catalog: Option<std::collections::HashMap<String, String>> = None;
        // No second look at whether the name is defined: the scan filtered the stdlib's and the
        // loaded files' names when this file was FIRST read, and its cache is what every later
        // visit reads.  A look here sees the builder's own definition — on the visit after the
        // load, and on all of pass 2, which then never loaded the package, so the builder was
        // called with its pass-1 body (@PLN236 D7).
        for f in builders {
            let pkg = self.auto_use_builder_map.get(f).cloned().or_else(|| {
                catalog
                    .get_or_insert_with(|| self.catalog_builder_map())
                    .get(f)
                    .cloned()
            });
            if let Some(pkg) = pkg {
                self.auto_import(file, &pkg, f, to_load);
            }
        }
    }

    /// The type or builder `name` of `pkg`, imported as `use pkg::(name);` would: a loaded
    /// package binds only its `pkg::` qualifier (@C98), and the file reached for one name, never
    /// the whole library.  Queued once the package is loaded: the file is then read again from
    /// its start, the same two visits an explicit `use` makes.
    fn auto_import(&mut self, file: &str, pkg: &str, name: &str, to_load: &mut Vec<String>) {
        if self.scouting || !self.data.use_exists(pkg) {
            if !to_load.iter().any(|p| p == pkg) {
                to_load.push(pkg.to_string());
            }
            return;
        }
        if !self.loads_by_itself(file, pkg) {
            return;
        }
        let lib_source = self.data.get_source(pkg);
        let cur = self.data.source;
        if !self.data.import_name(lib_source, cur, name, name, false)
            && !self.pending_imports.iter().any(|pi| {
                pi.for_source == cur
                    && matches!(&pi.spec, ImportSpec::Names(n) if n.iter().any(|(a, _)| a == name))
            })
        {
            self.pending_imports.push(PendingImport {
                for_source: cur,
                lib_source,
                spec: ImportSpec::Names(vec![(name.to_string(), name.to_string())]),
                public: false,
            });
        }
    }

    /// Load `names` for `file`: whether one was placed from its header, and whether the cursor
    /// went to one.  Every path is looked up before a switch changes the file the lookup starts
    /// at.  A name that is no library is left to the ordinary "unknown" errors.
    fn auto_load(&mut self, file: &str, names: Vec<String>) -> (bool, bool) {
        let mut resolved: Vec<(String, String)> = Vec::new();
        for n in names {
            if self.data.use_exists(&n) || !self.loads_by_itself(file, &n) {
                continue;
            }
            let f = self.lib_path(&n);
            // A library is never loaded from the file being parsed: a package that qualifies a
            // call with its own name (`graphics::color_r(..)` inside `src/graphics.loft`) is that
            // file, and parsing it a second time re-registers every definition (loft#656).
            if self.is_current_source(&f) {
                self.use_add_file(&n, &f);
                self.record_use_path(&n, &f);
            } else if file_exists(&f) {
                resolved.push((n, f));
            }
        }
        let (mut placed, mut switched) = (false, false);
        for (name, f) in resolved {
            // @PLN249 B4 — placed from a fresh header, the library is loaded.
            self.place_at(&name, &f);
            if self.data.use_exists(&name) {
                placed = true;
                continue;
            }
            let cur = self.lexer.pos().file.to_string();
            self.todo_files.push((cur, self.data.source));
            self.use_add_file(&name, &f);
            self.record_use_path(&name, &f);
            self.switch_to_dep(&f);
            switched = true;
        }
        (placed, switched)
    }

    /// May `file` load the library `name` without a `use`?  A file of no package, or of the
    /// program's own, may.  One of another package may only where that package has it, so that
    /// using a package never brings in a library its manifest does not say.
    pub(super) fn loads_by_itself(&mut self, file: &str, name: &str) -> bool {
        self.undeclared_in(file, name).is_none()
    }

    /// The directory of `file`'s package when that is another package than the program's and it
    /// has no library `name`: neither its own name, nor a module beside the file, nor a
    /// dependency its manifest declares.
    fn undeclared_in(&mut self, file: &str, name: &str) -> Option<String> {
        let dir = super::packages::script_dir(file).to_string();
        let (root, declared) = self.package_declared_deps(&dir)?;
        if declared.contains(name) || self.module_beside(name, &dir) {
            return None;
        }
        let program = self.main_file.or(self.program_entry);
        let of_program = program.is_some_and(|m| {
            let dir = super::packages::script_dir(m.as_str()).to_string();
            self.package_declared_deps(&dir)
                .is_some_and(|(r, _)| r == root)
        });
        if of_program || self.name_of_package(&root) == name {
            return None;
        }
        Some(root)
    }

    /// The name the manifest in `root` gives its package.
    fn name_of_package(&mut self, root: &str) -> String {
        let toml = std::path::Path::new(root).join("loft.toml");
        self.read_manifest(&toml.to_string_lossy())
            .and_then(|m| m.name)
            .unwrap_or_default()
    }

    /// What a `use name;` of the file being read needs where no library answers it: the entry its
    /// package's manifest lacks.  Empty for a file of no package, or one that declares it.
    pub(super) fn declare_here(&mut self, name: &str) -> String {
        let file = self.lexer.pos().file.to_string();
        let dir = super::packages::script_dir(&file).to_string();
        let Some((root, declared)) = self.package_declared_deps(&dir) else {
            return String::new();
        };
        if declared.contains(name) {
            return String::new();
        }
        // A file of a package this one depends on is that package's own (`@FR-F-Lookup`).
        let mut deps: Vec<String> = declared.iter().cloned().collect();
        deps.sort();
        for dep in deps {
            let entry = self.lib_path(&dep);
            let beside = format!("{}/{name}.loft", super::packages::script_dir(&entry));
            if file_exists(&entry) && file_exists(&beside) {
                return format!(
                    "; `{name}.loft` is a file of `{dep}`: let `{dep}` hand its names on \
                     (`pub use {name}::*;`), and write `use {dep};` here"
                );
            }
        }
        let package = self.name_of_package(&root);
        format!("; declare `{name}` under `[dependencies]` in the `loft.toml` of `{package}`")
    }

    /// What the author of `file` does beside writing `use name;`: a package that does not
    /// declare the library declares it.  Empty where nothing is left to do.
    pub(super) fn declare_too(&mut self, file: &str, name: &str) -> String {
        let Some(root) = self.undeclared_in(file, name) else {
            return String::new();
        };
        let package = self.name_of_package(&root);
        format!(", and declare `{name}` under `[dependencies]` in the `loft.toml` of `{package}`")
    }
}
