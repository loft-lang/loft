// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent): which file of a program uses which

//! The files of a program and which of them uses which, read before the program is parsed.
//!
//! One pass over the `use` lines, which stand above all definitions; a file without any is read
//! as text for the libraries it loads by itself (`auto_use.rs`), and the dependencies a package's
//! manifest names are edges too.  Every line is looked up for the file it stands in
//! (`@FR-F-Lookup`), so no answer depends on what was read before it.  The pass declares nothing
//! and says nothing: what is wrong with a line is said by the parse, which comes to it later.
//!
//! What it gives the parse: the `use` lines no library answers for the file they stand in, and
//! the files that `use` each other, told as advice ([`Parser::advise_use_circles`]).

use super::{Level, Parser, packages::file_exists};
use std::collections::{HashMap, HashSet, VecDeque};

/// `to` is used by the file the edge belongs to.
struct Edge {
    to: usize,
    /// The line of the `use`; 0 for a library the file loads without one.
    line: u32,
    col: u32,
}

#[derive(Default)]
pub(super) struct UseTree {
    /// Each file by the name it is read under; the program's own is the first.
    files: Vec<String>,
    /// By file, in the order of its `use` lines, each used file once.
    edges: Vec<Vec<Edge>>,
    /// A file (by canonical path) and a name it `use`s that no library answers for it.
    unfound: HashSet<(String, String)>,
}

impl UseTree {
    /// Does no library answer `use id` in the file `f`, whatever another file loaded?
    pub(super) fn unfound(&self, f: &str, id: &str) -> bool {
        !self.unfound.is_empty()
            && self
                .unfound
                .contains(&(crate::file_access::plain_canonical_str(f), id.to_string()))
    }

    /// The files in the order they can be built, lowest first: each group of files that use each
    /// other, which is one file where there is no circle, after the groups it uses.  Files that do
    /// not depend on each other stand by their name, so the order is the same for every run.
    fn groups(&self) -> Vec<Vec<usize>> {
        let group_of = self.group_of();
        let count = group_of.iter().max().map_or(0, |m| m + 1);
        let mut members: Vec<Vec<usize>> = vec![Vec::new(); count];
        for (f, g) in group_of.iter().enumerate() {
            members[*g].push(f);
        }
        for m in &mut members {
            m.sort_by(|a, b| self.files[*a].cmp(&self.files[*b]));
        }
        let mut waits_for: Vec<HashSet<usize>> = vec![HashSet::new(); count];
        let mut used_by: Vec<Vec<usize>> = vec![Vec::new(); count];
        for (f, edges) in self.edges.iter().enumerate() {
            for e in edges {
                let (from, to) = (group_of[f], group_of[e.to]);
                if from != to && waits_for[from].insert(to) {
                    used_by[to].push(from);
                }
            }
        }
        let name = |g: usize| (self.files[members[g][0]].as_str(), g);
        let mut ready: std::collections::BTreeSet<(&str, usize)> = (0..count)
            .filter(|g| waits_for[*g].is_empty())
            .map(name)
            .collect();
        let mut order = Vec::with_capacity(count);
        while let Some((_, g)) = ready.pop_first() {
            order.push(g);
            for u in &used_by[g] {
                waits_for[*u].remove(&g);
                if waits_for[*u].is_empty() {
                    ready.insert(name(*u));
                }
            }
        }
        order.iter().map(|g| members[*g].clone()).collect()
    }

    /// The number of the group each file is in: two files are in one when each reaches the other.
    /// Tarjan's walk, with its own stack: a tree is as deep as its author made it.
    fn group_of(&self) -> Vec<usize> {
        const NONE: usize = usize::MAX;
        let n = self.files.len();
        let (mut seen, mut low) = (vec![NONE; n], vec![0; n]);
        let mut group = vec![NONE; n];
        let (mut next, mut groups) = (0, 0);
        let mut open: Vec<usize> = Vec::new();
        for root in 0..n {
            if seen[root] != NONE {
                continue;
            }
            let mut walk = vec![(root, 0)];
            while let Some((f, at)) = walk.pop() {
                if at == 0 {
                    seen[f] = next;
                    low[f] = next;
                    next += 1;
                    open.push(f);
                }
                if let Some(e) = self.edges[f].get(at) {
                    walk.push((f, at + 1));
                    if seen[e.to] == NONE {
                        walk.push((e.to, 0));
                    } else if group[e.to] == NONE {
                        low[f] = low[f].min(seen[e.to]);
                    }
                    continue;
                }
                if low[f] == seen[f] {
                    while let Some(member) = open.pop() {
                        group[member] = groups;
                        if member == f {
                            break;
                        }
                    }
                    groups += 1;
                }
                if let Some((user, _)) = walk.last() {
                    low[*user] = low[*user].min(low[f]);
                }
            }
        }
        group
    }

    /// The shortest circle of `use` lines in `group`, as the files in turn with the edge each
    /// takes to the next; of two as short, the one that starts at the first name.
    fn shortest_circle(&self, group: &[usize]) -> Vec<(usize, &Edge)> {
        let inside: HashSet<usize> = group.iter().copied().collect();
        let mut best: Vec<(usize, &Edge)> = Vec::new();
        for start in group {
            let mut came: HashMap<usize, (usize, &Edge)> = HashMap::new();
            let mut queue = VecDeque::from([*start]);
            while let Some(f) = queue.pop_front() {
                for e in self.edges[f].iter().filter(|e| inside.contains(&e.to)) {
                    if let std::collections::hash_map::Entry::Vacant(slot) = came.entry(e.to) {
                        slot.insert((f, e));
                        queue.push_back(e.to);
                    }
                }
                if came.contains_key(start) {
                    break;
                }
            }
            let mut circle = Vec::new();
            let mut at = *start;
            while let Some((from, e)) = came.get(&at) {
                circle.push((*from, *e));
                at = *from;
                if at == *start {
                    break;
                }
            }
            circle.reverse();
            if best.is_empty() || circle.len() < best.len() {
                best = circle;
            }
        }
        best
    }
}

impl Parser {
    /// Read the tree of the program `filename`, whose text is `content` where it is not on disk.
    ///
    /// The lookups are those of the parse, made by a parser of their own: what a lookup finds
    /// wrong is said once, by the parse.  What the two share travels both ways: the text of each
    /// file, and what was asked of the registry, so nothing is read or fetched twice.
    pub(super) fn read_use_tree(&mut self, filename: &str, content: Option<&str>) {
        self.use_tree = UseTree::default();
        // A job of a per-file build compiles the one file it was given.
        if self.default || !crate::per_file::unit_ids().is_empty() {
            return;
        }
        let entry = self.lexer.pos().file;
        if !self.names_a_library(entry.as_str()) {
            return;
        }
        let mut scout = Parser::new();
        scout.scouting = true;
        scout.default = false;
        scout.lib_dirs.clone_from(&self.lib_dirs);
        scout.flag_lib_dirs.clone_from(&self.flag_lib_dirs);
        scout
            .database
            .source_dir
            .clone_from(&self.database.source_dir);
        scout.program_entry = self.program_entry;
        scout.main_file = self.main_file;
        scout.looks_only = self.looks_only;
        scout.governed = self.governed;
        self.share_with(&mut scout);
        Self::load_main_file(&mut scout.lexer, filename, content);
        scout.walk_uses(entry.as_str(), &mut self.data);
        self.share_with(&mut scout);
        self.use_tree = std::mem::take(&mut scout.use_tree);
        if std::env::var_os("LOFT_LIB_ORDER").is_some() {
            self.print_use_tree();
        }
    }

    /// Does the program's file name a library at all?  A small program does not, and is then the
    /// whole tree.
    fn names_a_library(&mut self, file: &str) -> bool {
        let src = self.lexer.source_text(file).unwrap_or_default();
        if src.lines().any(|l| {
            let l = l.trim_start();
            l.starts_with("use ") || l.starts_with("pub use ")
        }) {
            return true;
        }
        self.auto_wants(file).any()
    }

    /// Exchange what two parsers of one program read and asked: the files, the triggers and the
    /// registry's answers.
    fn share_with(&mut self, other: &mut Parser) {
        use std::mem::swap;
        self.lexer.swap_read_files(&mut other.lexer);
        swap(
            &mut self.auto_use_scan_cache,
            &mut other.auto_use_scan_cache,
        );
        swap(
            &mut self.auto_use_trigger_map,
            &mut other.auto_use_trigger_map,
        );
        swap(&mut self.auto_use_type_map, &mut other.auto_use_type_map);
        swap(
            &mut self.auto_use_builder_map,
            &mut other.auto_use_builder_map,
        );
        swap(&mut self.auto_use_ambiguous, &mut other.auto_use_ambiguous);
        swap(&mut self.auto_use_maps_of, &mut other.auto_use_maps_of);
        swap(&mut self.auto_use_maps_kept, &mut other.auto_use_maps_kept);
        swap(&mut self.resolution_inputs, &mut other.resolution_inputs);
        // (A manifest that is read once says once what is wrong with it.)
        swap(&mut self.manifest_errors, &mut other.manifest_errors);
        #[cfg(feature = "registry")]
        {
            swap(&mut self.auto_installed, &mut other.auto_installed);
            swap(&mut self.auto_install_run, &mut other.auto_install_run);
            swap(&mut self.install_failed, &mut other.install_failed);
            swap(&mut self.registry_refused, &mut other.registry_refused);
            swap(&mut self.declared_sets, &mut other.declared_sets);
            swap(
                &mut self.pin_behind_reported,
                &mut other.pin_behind_reported,
            );
            swap(&mut self.newest_releases, &mut other.newest_releases);
        }
    }

    /// The scout's work: read each file the program reaches, from the program's own on.
    fn walk_uses(&mut self, entry: &str, known: &mut crate::data::Data) {
        let mut number: HashMap<String, usize> = HashMap::new();
        number.insert(crate::file_access::plain_canonical_str(entry), 0);
        self.use_tree.files.push(entry.to_string());
        let mut at = 0;
        while at < self.use_tree.files.len() {
            let file = self.use_tree.files[at].clone();
            if at > 0 {
                self.lexer.switch(&file);
            }
            let mut edges: Vec<Edge> = Vec::new();
            for (f, line, col) in self.used_by_this_file(&file, at == 0, known) {
                let key = crate::file_access::plain_canonical_str(&f);
                let to = *number.entry(key).or_insert_with(|| {
                    self.use_tree.files.push(f);
                    self.use_tree.files.len() - 1
                });
                // A file that names itself (`graphics::rgb` inside `graphics.loft`) uses nothing.
                if to != at && !edges.iter().any(|e| e.to == to) {
                    edges.push(Edge { to, line, col });
                }
            }
            self.use_tree.edges.push(edges);
            at += 1;
        }
    }

    /// The files that the file under the cursor uses, each with the place of its `use` line.
    /// `known` holds the definitions of the standard library, which a file without a `use` loads
    /// nothing for.
    fn used_by_this_file(
        &mut self,
        file: &str,
        entry: bool,
        known: &mut crate::data::Data,
    ) -> Vec<(String, u32, u32)> {
        let mut used = Vec::new();
        let mut explicit = false;
        self.parse_file_directives(entry);
        while self.use_keyword() {
            let at = *self.lexer.peek_pos();
            let Some(id) = self.lexer.has_identifier() else {
                break;
            };
            explicit = true;
            let own = id == "self";
            let id = if own {
                if !self.lexer.has_token("::") {
                    break;
                }
                let Some(module) = self.lexer.has_identifier() else {
                    break;
                };
                module
            } else {
                id
            };
            if self.lexer.has_token("as") {
                self.lexer.has_identifier();
            }
            let _ = self.parse_import_spec(&id);
            self.lexer.has_token(";");
            let found = if own {
                self.own_module_path(&id)
            } else {
                let found = self.file_of_use(&id);
                if found.is_none() {
                    let here = crate::file_access::plain_canonical_str(file);
                    self.use_tree.unfound.insert((here, id));
                }
                found
            };
            used.extend(found.map(|f| (f, at.line, at.pos)));
        }
        self.manifest_dependencies(&mut used);
        if !explicit {
            std::mem::swap(&mut self.data, known);
            let wants = self.auto_wants(file);
            for name in self.auto_names(file, &wants) {
                if self.loads_by_itself(file, &name) {
                    let f = self.lib_path(&name);
                    used.extend(file_exists(&f).then_some((f, 0, 0)));
                }
            }
            self.manifest_dependencies(&mut used);
            std::mem::swap(&mut self.data, known);
        }
        used
    }

    /// The file `use id` means in the file under the cursor: a module of its own package, else
    /// what the lookup finds.
    fn file_of_use(&mut self, id: &str) -> Option<String> {
        if !self.package_declares_dep(id)
            && self.own_package_name().is_some_and(|pkg| pkg != id)
            && let Some(f) = self.own_module_path(id)
        {
            return Some(f);
        }
        let f = self.lib_path(id);
        (file_exists(&f) || self.lexer.page_file(&f).is_some()).then_some(f)
    }

    /// The dependencies that the manifests read for this file name, which are loaded with it.
    fn manifest_dependencies(&mut self, used: &mut Vec<(String, u32, u32)>) {
        let mut asked: HashSet<String> = HashSet::new();
        while let Some((dep, dir, _)) = self.pending_pkg_deps.pop() {
            if !asked.insert(dep.clone()) {
                continue;
            }
            let f = match self.lib_path_manifest(&dir, &dep) {
                Some(entry) => entry,
                None => self.lib_path(&dep),
            };
            if file_exists(&f) {
                used.push((f, 0, 0));
            }
        }
    }

    /// Advise on each group of files that `use` each other: how many they are and the shortest
    /// circle, with the line of each `use` in it.  A library's circle is its author's, and is not
    /// told to who uses the library (`Diagnostics::add_at_coded`).
    pub(super) fn advise_use_circles(&mut self) {
        let tree = std::mem::take(&mut self.use_tree);
        for group in tree.groups().iter().filter(|g| g.len() > 1) {
            let circle = tree.shortest_circle(group);
            let Some((first, edge)) = circle.first() else {
                continue;
            };
            let short = |f: usize| tree.files[f].rsplit(['/', '\\']).next().unwrap_or("");
            let steps: Vec<String> = circle
                .iter()
                .map(|(from, e)| match e.line {
                    0 => format!("`{}` loads `{}`", short(*from), short(e.to)),
                    line => format!("`{}` uses `{}` (line {line})", short(*from), short(e.to)),
                })
                .collect();
            let rest: Vec<usize> = (group.iter().copied())
                .filter(|f| circle.iter().all(|(c, _)| c != f))
                .collect();
            let others = if rest.is_empty() {
                String::new()
            } else if group.len() <= 8 {
                let names: Vec<String> = rest.iter().map(|f| format!("`{}`", short(*f))).collect();
                format!("; with them {}", names.join(", "))
            } else {
                "; that is the shortest circle among them".to_string()
            };
            let message = format!(
                "{} files use each other, so none of them stands on its own: {}{others}.\n  \
                 fix: move what they share to a file that uses none of them, and `use` that one",
                group.len(),
                steps.join(", "),
            );
            let at = crate::lexer::Position {
                file: crate::lexer::intern_file(&tree.files[*first]),
                line: edge.line.max(1),
                pos: edge.col,
            };
            self.lexer
                .pos_diagnostic_coded(Level::Advice, &at, "use-circle", &message);
        }
        self.use_tree = tree;
    }

    /// `LOFT_LIB_ORDER` — the tree, one line per edge, then the files in build order.
    fn print_use_tree(&self) {
        let tree = &self.use_tree;
        for (f, edges) in tree.edges.iter().enumerate() {
            for e in edges {
                let (from, to) = (&tree.files[f], &tree.files[e.to]);
                eprintln!("[liborder] tree {from}:{} -> {to}", e.line);
            }
        }
        let mut unfound: Vec<_> = tree.unfound.iter().collect();
        unfound.sort();
        for (f, id) in unfound {
            eprintln!("[liborder] unfound {id} in {f}");
        }
        for group in tree.groups() {
            let names: Vec<&str> = group.iter().map(|f| tree.files[*f].as_str()).collect();
            eprintln!("[liborder] build {}", names.join(" "));
        }
    }
}
