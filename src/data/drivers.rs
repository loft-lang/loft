// Copyright (c) 2022 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I62 — IR data model, C libraries and lazy drivers

//! The functions a program reaches in C libraries, which package owns and ships them, and the
//! functions a lazy store fetches its records through.

use super::{Attribute, CLibrary, Data, DefType, MAIN_SOURCE, Type};

impl Data {
    /// Could this definition be a lazy driver, and must it therefore be checked?
    ///
    /// Two rules, because the two names mean different things:
    ///
    /// - **`lazy_fetch` exactly** is THE driver name. A function called that is
    ///   claiming to be one, so a wrong shape is a mistake worth naming rather
    ///   than a function to walk past.
    /// - **`lazy_fetch_<anything>`** is the namespace that lets a program declare
    ///   more than one (loft refuses a redefinition, so two drivers need two
    ///   names). The suffix is FREE and carries no meaning — what a driver serves
    ///   is read off its collection parameter, never guessed from its name — so
    ///   membership needs a second signal: **the first parameter is a keyed
    ///   collection.**
    ///
    /// That second rule is not fussiness. Anyone writing a driver names its
    /// helpers after it — `lazy_fetch_row`, `lazy_fetch_query` — and under a
    /// name-only rule each of those was read as a malformed driver and poisoned
    /// the whole lazy path, including the perfectly good driver beside it.
    pub(crate) fn is_lazy_driver_candidate(&self, d_nr: u32) -> bool {
        let def = self.def(d_nr);
        if def.def_type != DefType::Function {
            return false;
        }
        if def.name == "n_lazy_fetch" {
            return true;
        }
        if !def.name.starts_with("n_lazy_fetch_") {
            return false;
        }
        def.attributes()
            .iter()
            .find(|a| !a.hidden)
            .is_some_and(|a| Self::collection_element(&a.typedef).is_some())
    }

    /// The element type a keyed-collection type holds, if it is one.
    fn collection_element(t: &Type) -> Option<u32> {
        match t.base() {
            Type::Hash(tp, _, _)
            | Type::Index(tp, _, _)
            | Type::Sorted(tp, _, _)
            | Type::Radix(tp, _, _)
            | Type::Trie(tp, _, _) => Some(*tp),
            _ => None,
        }
    }

    /// @PLN133 S8/S9 — the program's lazy DRIVERS, checked, keyed by what they serve.
    ///
    /// A collection bound to a scheme core has no Rust driver for is fetched by
    /// calling a loft function. Both backends have to agree about which driver a
    /// miss reaches and whether it is usable, so the question has ONE home: the
    /// interpreter pushes arguments in this order and looks the driver up by
    /// element type, and the native generator installs one pointer per driver
    /// under the same key — a disagreement caught in only one of them is how the
    /// two would start answering different things for one lookup.
    ///
    /// Required shape — the collection, its source, and the key in whichever of
    /// two spellings it arrived in:
    ///
    /// ```loft
    /// fn lazy_fetch(coll: hash<Person[id]>, source: text,
    ///               key_int: integer, key_text: text) -> integer
    /// ```
    ///
    /// **The element type is the KEY, and it comes from the parameter.** One
    /// driver per program was not merely a limit: nothing checked that the driver
    /// a miss reached was declared for THAT collection, so a program with two
    /// lazily-bound element types ran the first driver against the second
    /// collection — measured, on both backends, inserting a `Person` into a
    /// `hash<Order[id]>` and reading its `nm` back as an `Order.what`. A wrong
    /// VALUE, silently, which is the class this whole channel exists to keep out.
    ///
    /// Answers each driver as `(element type name, def_nr)`. The name rather than
    /// a number, because the two sides count in different spaces — a parse-time
    /// `Definition` and a runtime `Stores::types` entry — and a name is the one
    /// key both hold without a mapping to keep in step.
    ///
    /// # Errors
    /// When a function in the `lazy_fetch…` namespace has a different shape, or
    /// two of them serve one element type. Refusing beats calling: the arguments
    /// are pushed positionally, so a driver whose shape or subject is wrong reads
    /// someone else's bytes as its own.
    pub fn lazy_fetch_drivers(&self) -> std::result::Result<Vec<(String, u32)>, String> {
        let n = self.definitions.len();
        let mut slot = self
            .lazy_drivers
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((at, cached)) = slot.as_ref()
            && *at == n
        {
            return cached.clone();
        }
        let answer = self.scan_lazy_fetch_drivers();
        *slot = Some((n, answer.clone()));
        answer
    }

    fn scan_lazy_fetch_drivers(&self) -> std::result::Result<Vec<(String, u32)>, String> {
        let mut found: Vec<(String, u32)> = Vec::new();
        for d_nr in 0..self.definitions() {
            if !self.is_lazy_driver_candidate(d_nr) {
                continue;
            }
            let elem = self.lazy_driver_subject(d_nr)?;
            if let Some((_, other)) = found.iter().find(|(e, _)| *e == elem) {
                return Err(format!(
                    "`{}` and `{}` are both lazy drivers for {elem}; one collection type \
                     has one driver",
                    self.def(*other).original_name(),
                    self.def(d_nr).original_name()
                ));
            }
            found.push((elem, d_nr));
        }
        Ok(found)
    }

    /// The element type one driver serves, or why it is not a driver at all.
    fn lazy_driver_subject(&self, d_nr: u32) -> std::result::Result<String, String> {
        let def = self.def(d_nr);
        let nm = def.original_name();
        let visible: Vec<&Attribute> = def.attributes().iter().filter(|a| !a.hidden).collect();
        let wanted = "fn lazy_fetch…(coll: <a keyed collection>, source: text, \
                      key_int: integer, key_text: text) -> integer";
        if visible.len() != 4 {
            return Err(format!(
                "`{nm}` takes {} parameter(s); a lazy driver is `{wanted}`",
                visible.len()
            ));
        }
        let is_text = |t: &Type| matches!(t.base(), Type::Text(_));
        let is_int = |t: &Type| matches!(t.base(), Type::Integer(_));
        let Some(tp) = Self::collection_element(&visible[0].typedef) else {
            return Err(format!(
                "`{nm}`'s first parameter must be the keyed COLLECTION it fills; \
                 a lazy driver is `{wanted}`"
            ));
        };
        let element = self.def(tp).name.clone();
        if !is_text(&visible[1].typedef)
            || !is_int(&visible[2].typedef)
            || !is_text(&visible[3].typedef)
        {
            return Err(format!(
                "`{nm}`'s parameters after the collection must be \
                 `source: text, key_int: integer, key_text: text`; a lazy driver is `{wanted}`"
            ));
        }
        if !is_int(def.returned()) {
            return Err(format!(
                "`{nm}` must answer an integer — 1 inserted, 0 absent; \
                 a lazy driver is `{wanted}`"
            ));
        }
        Ok(element)
    }

    /// The driver that serves `element`, if the program declares one.
    ///
    /// # Errors
    /// Whatever [`Data::lazy_fetch_drivers`] refuses — a malformed driver is
    /// reported even to a miss on a collection it was not for, because a program
    /// carrying one is a program whose next lookup could reach it.
    pub fn lazy_fetch_driver_for(&self, element: &str) -> std::result::Result<Option<u32>, String> {
        Ok(self
            .lazy_fetch_drivers()?
            .into_iter()
            .find(|(e, _)| e == element)
            .map(|(_, d)| d))
    }

    /// @PLN102 arc C — is `source` the compilation's OWNED entry project (vs a
    /// resolved dependency or the stdlib)?  loft numbers sources `STD_SOURCE` (0)
    /// = stdlib, `MAIN_SOURCE` (1) = the entry being compiled, `2..` = imported
    /// dependencies — so a source is owned exactly when it is the entry.  This is
    /// RELATIVE to what is being built: a library's own source is owned when its
    /// author compiles it, and a dependency when a consumer imports it (the
    /// consumer re-parses the library at a `2..` source, never `MAIN_SOURCE`).
    /// The arc-C steer gate (a later step) reads this so a `#superseded` warning
    /// reaches only whoever can act on it.
    ///
    /// Boundary: loft's entry is a single `MAIN_SOURCE` file plus `use`d
    /// libraries; were an entry package ever spread across several sources this
    /// would need the package-path-prefix map, but until then owned == the entry.
    #[must_use]
    pub fn source_is_owned(&self, source: u16) -> bool {
        source == MAIN_SOURCE
    }

    /// @PLN24 arc G — the package that owns `file`, among those that declared C
    /// libraries: the longest declared `pkg_dir` that is a prefix of it.
    ///
    /// The longest-prefix rule is the one the repo already uses to attribute a
    /// definition to its package (`native_symbol_crates`), so a nested package
    /// wins over the parent that contains it.
    #[must_use]
    pub fn c_owner_pkg(&self, file: &str) -> Option<&str> {
        self.c_libraries
            .iter()
            .filter(|c| !c.pkg_dir.is_empty() && file.starts_with(c.pkg_dir.as_str()))
            .max_by_key(|c| c.pkg_dir.len())
            .map(|c| c.pkg_dir.as_str())
    }

    /// Every REQUIRED C library a package ships itself — its `[c] shim`, which
    /// loft built, or a file beside its `loft.toml` — with the file it resolves to on this
    /// host.  These are the C libraries a native program must carry with it: linked into a
    /// static binary, found through `loft::native_bind`'s search order by a dynamic one,
    /// copied by `--out`.  A bare soname is absent here — it is the system's to find — and so
    /// is an optional library, which is opened only when a call needs it.
    #[must_use]
    pub fn shipped_c_libraries(&self) -> Vec<(&CLibrary, std::path::PathBuf)> {
        self.c_libraries
            .iter()
            .filter(|c| !c.optional)
            .filter_map(|c| {
                let dir = std::path::Path::new(&c.pkg_dir);
                let found = crate::platform::existing_lib_beside(
                    dir,
                    &c.name,
                    crate::platform::host_lib_os(),
                )?;
                Some((c, dir.join(found)))
            })
            .collect()
    }

    /// @PLN24 arc G — must a `#c` symbol declared in `file` be resolved at RUN
    /// time rather than linked?
    ///
    /// True when its owning package declares any `[c] optional-libs` entry. The
    /// question is answered per PACKAGE and not per symbol because **a `#c`
    /// declaration does not name the library it comes from** — nothing in the
    /// source says which of a package's libraries exports a given symbol, and
    /// guessing from a name prefix would be a second source of truth of exactly
    /// the kind this plan's invariant refuses.
    ///
    /// The consequence is deliberate and worth stating: a package that declares
    /// only required libraries emits what arc C emitted, byte for byte, so the
    /// lazy path cannot regress a library that never asked for it.
    #[must_use]
    pub fn c_symbol_is_lazy(&self, file: &str) -> bool {
        let Some(pkg) = self.c_owner_pkg(file) else {
            return false;
        };
        self.c_libraries
            .iter()
            .any(|c| c.pkg_dir == pkg && c.optional)
    }

    /// @PLN102 arc C — is the source CURRENTLY being compiled owned (see
    /// [`Data::source_is_owned`])?  This is the caller-provenance fact the steer
    /// gate reads at a call site: `self.source` is the source of the code doing
    /// the call, so a steer fires only when the caller is the entry project,
    /// never when the call sits in a re-parsed dependency's or the stdlib's source.
    #[must_use]
    pub fn caller_source_is_owned(&self) -> bool {
        self.source_is_owned(self.source)
    }
}
