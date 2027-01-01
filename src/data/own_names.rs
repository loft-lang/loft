// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! @I62 — `@FR-F-Hide` (@C98): a file's own function, type or constant wins over the name that
//! `use lib::*` brings in.  The names a file declares are known before its `use`s are applied
//! ([`Data::claim_own_names`]), so the wildcard leaves them out wherever the file's calls stand,
//! and the order in which files are read decides nothing.

use super::{Data, DefType, KeyKind, STD_SOURCE, Type};
use std::collections::HashSet;

/// One name that a wildcard import left out, because the importing file declares it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HiddenImport {
    pub into_source: u16,
    pub name: String,
    pub lib_source: u16,
}

impl Data {
    /// `names` are what the file of `source` declares: a wildcard import leaves them out from
    /// here on, and one that was applied before (an earlier line of a session) gives them back.
    pub fn claim_own_names(&mut self, source: u16, names: &[&str]) {
        for &name in names {
            for key in [name.to_string(), format!("n_{name}")] {
                let Some(d) = self.def_names.get(&key, source) else {
                    continue;
                };
                let def = &self.definitions[d as usize];
                // (An overload set is joined or hidden by the parameters of the own function:
                // `hide_overload_set`.)
                if def.source == source
                    || matches!(def.def_type, DefType::Unknown | DefType::Dynamic)
                {
                    continue;
                }
                let Some(lib) = self.wildcard_of(source, name, &key, d) else {
                    continue;
                };
                self.def_names.remove(&key, source);
                if let Some(keys) = self.private_imports.get_mut(&source) {
                    keys.remove(&key);
                }
                self.note_hidden(source, name, lib);
            }
        }
        self.own_names
            .insert(source, names.iter().map(ToString::to_string).collect());
    }

    /// Does `source` have a wildcard import, applied before this file was read?
    #[must_use]
    pub fn has_wildcard(&self, source: u16) -> bool {
        self.applied
            .iter()
            .any(|i| i.into_source == source && i.name.is_none())
    }

    /// The library whose wildcard bound `key` in `source`; `None` when the file imports `name`
    /// by itself, against which its own definition is refused.
    fn wildcard_of(&self, source: u16, name: &str, key: &str, d: u32) -> Option<u16> {
        let into = || self.applied.iter().filter(|i| i.into_source == source);
        if into().any(|i| i.name.as_ref().is_some_and(|(_, bind)| bind == name)) {
            return None;
        }
        into()
            .filter(|i| i.name.is_none())
            .map(|i| i.lib_source)
            .find(|&lib| self.def_names.get(key, lib) == Some(d))
    }

    /// Does the file of `into` hide `key`, which a wildcard of `lib_source` offers as `d`?
    /// An overload set of the library's is joined by an own definition with parameters of other
    /// types, and hidden by one with the same.  A method belongs to its type: it is hidden with
    /// the type, never by a function's name (`@FR-F-OneBody`).
    pub(super) fn hides(&mut self, key: &str, into: u16, lib_source: u16, d: u32) -> bool {
        // (A stub is a name the library's file only mentions: the importer's own definition fills it.)
        if into == STD_SOURCE || matches!(self.definitions[d as usize].def_type, DefType::Unknown) {
            return false;
        }
        let name = match Self::split_key(key) {
            Some(k) if matches!(k.kind, KeyKind::Method | KeyKind::Instance) => {
                return self.spells_an_own(into, k.spelling);
            }
            Some(k) => k.rest,
            None => key.strip_prefix("n_").unwrap_or(key),
        };
        // A made type (`vector<Rec>`) has no declaration of its own.
        if !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
            return self.spells_an_own(into, name);
        }
        if !self.declares(into, name) {
            return false;
        }
        let set = match self.def_names.get(name, lib_source) {
            Some(s) if self.definitions[s as usize].def_type == DefType::Dynamic => Some(s),
            _ => None,
        };
        if set.is_some_and(|s| !self.own_spelling_in(into, name, s)) {
            return false;
        }
        let name = name.to_string();
        if self.definitions[d as usize].source != into {
            self.note_hidden(into, &name, lib_source);
        }
        true
    }

    /// Is a name in the type `spelling` (`vector<Rec>`) one that the file of `source` declares?  The
    /// library's type of that spelling is another one.
    fn spells_an_own(&self, source: u16, spelling: &str) -> bool {
        spelling
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .any(|word| !word.is_empty() && self.declares(source, word))
    }

    /// Does the file of `source` declare `name` as a function, a type or a constant?
    fn declares(&self, source: u16, name: &str) -> bool {
        if self
            .own_names
            .get(&source)
            .is_some_and(|names| names.contains(name))
        {
            return true;
        }
        if name.starts_with("__") {
            return false;
        }
        // A file placed from its header has its definitions and was not read.
        let own = |key: &str| {
            self.def_names.get(key, source).is_some_and(|d| {
                let def = &self.definitions[d as usize];
                def.source == source
                    && match def.def_type {
                        DefType::Unknown | DefType::EnumValue => false,
                        DefType::Dynamic => self.free_members(d).next().is_some(),
                        _ => true,
                    }
            })
        };
        own(name) || own(&format!("n_{name}"))
    }

    /// The free definitions of overload set `set`: its members that are no methods.
    fn free_members(&self, set: u32) -> impl Iterator<Item = u32> + '_ {
        self.definitions[set as usize]
            .attributes
            .iter()
            .filter_map(|a| match a.typedef.base() {
                Type::Routine(r) => Some(*r),
                _ => None,
            })
            .filter(|&r| {
                Self::split_key(&self.definitions[r as usize].name)
                    .is_none_or(|k| k.kind != KeyKind::Method)
            })
    }

    /// Has the library's overload set `set` a free member with the parameters of the file's own
    /// function `name`?
    fn own_spelling_in(&self, source: u16, name: &str, set: u32) -> bool {
        let Some(own) = self.def_names.get(&format!("n_{name}"), source) else {
            return false;
        };
        if self.definitions[own as usize].source != source {
            return false;
        }
        let Some(full) = self.def_full_spelling(own) else {
            return false;
        };
        self.free_members(set)
            .any(|m| self.def_full_spelling(m).as_ref() == Some(&full))
    }

    /// An own function `name` whose parameters are `full` meets the library's overload set under
    /// that name: with a member of the same parameters the whole set is hidden in this file.
    /// Answers the file's own definitions that had joined it: they want a set of their own.
    pub(super) fn hide_overload_set(&mut self, name: &str, full: &str) -> Vec<u32> {
        let into = self.source;
        let Some(set) = self.def_names.get(name, into) else {
            return Vec::new();
        };
        let def = &self.definitions[set as usize];
        if def.def_type != DefType::Dynamic
            || def.source == into
            || !self.free_members(set).any(|m| {
                self.definitions[m as usize].source != into
                    && self.def_full_spelling(m).as_deref() == Some(full)
            })
        {
            return Vec::new();
        }
        let Some(lib) = self.wildcard_of(into, name, name, set) else {
            return Vec::new();
        };
        let (own, members): (Vec<u32>, Vec<u32>) = self
            .free_members(set)
            .partition(|&m| self.definitions[m as usize].source == into);
        let members: HashSet<u32> = members.into_iter().collect();
        let keys: Vec<String> = self
            .def_names
            .iter()
            .filter(|&(_, src, d)| src == into && (d == set || members.contains(&d)))
            .map(|(key, _, _)| key.to_string())
            .collect();
        for key in keys {
            self.def_names.remove(&key, into);
            if let Some(private) = self.private_imports.get_mut(&into) {
                private.remove(&key);
            }
        }
        self.note_hidden(into, name, lib);
        own
    }

    fn note_hidden(&mut self, into_source: u16, name: &str, lib_source: u16) {
        let hidden = HiddenImport {
            into_source,
            name: name.to_string(),
            lib_source,
        };
        if !self.hidden_imports.contains(&hidden) {
            self.hidden_imports.push(hidden);
        }
    }

    /// What the wildcards left out, one entry for each file and name: the place of the file's
    /// own definition, the name, and the qualifiers of the libraries — `None` for a module of
    /// the file's own package, which has no qualifier to write.
    #[must_use]
    pub fn hidden_by_file(&self) -> Vec<(u32, String, Vec<(String, bool)>)> {
        let mut found: Vec<(u32, String, Vec<(String, bool)>)> = Vec::new();
        for h in &self.hidden_imports {
            let own = |key: &str| {
                self.def_names
                    .get(key, h.into_source)
                    .filter(|&d| self.definitions[d as usize].source == h.into_source)
            };
            let Some(mut d) = own(&h.name).or_else(|| own(&format!("n_{}", h.name))) else {
                continue;
            };
            if self.definitions[d as usize].def_type == DefType::Dynamic
                && let Some(first) = self.free_members(d).min()
            {
                d = first;
            }
            let label = self
                .qualifier_of(h.lib_source)
                .unwrap_or_else(|| self.source_label(h.lib_source));
            let short = label.rsplit("::").next().unwrap_or(&label).to_string();
            let writable = !label.contains("::") && self.get_source(&short) == h.lib_source;
            match found.iter_mut().find(|f| f.0 == d) {
                Some(f) => f.2.push((short, writable)),
                None => found.push((d, h.name.clone(), vec![(short, writable)])),
            }
        }
        for f in &mut found {
            f.2.sort();
        }
        found.sort_by_key(|f| f.0);
        found
    }
}
