// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! The sandbox admission walk (@PLN86): which definitions a `[sandbox]` policy designates,
//! what the sandboxed code can reach (definitions, FFI bridges, capability links), and the
//! admission, totality, raw-write and complexity reports a host reads before running it.

use super::{DefType, Parser, Value};
use crate::data::STD_SOURCE;
use std::collections::HashMap;

impl Parser {
    /// @PLN86 step 1.2 — install the host's sandbox policy before parsing.  The
    /// designation is host-controlled; a script can never mark itself sandboxed.
    pub fn set_sandbox_config(&mut self, config: crate::sandbox::SandboxConfig) {
        self.sandbox = config;
    }

    /// @PLN86 — does the loaded `[sandbox]` policy designate any sandboxed source?
    /// The CLI uses this to disable the program warm-cache for a sandboxed program:
    /// a warm load restores the IR without re-parsing, so `def_sandbox` would never
    /// form and admission (+ the force-interpret guard) would be silently bypassed.
    #[must_use]
    pub fn sandbox_is_active(&self) -> bool {
        self.sandbox.is_active()
    }

    /// @PLN86 step 1.2 — the sandbox profile a function was parsed under, or
    /// `None` for unrestricted (trusted) code.  The admission walk reads this to
    /// apply the totality / capability rules only to sandboxed defs.
    #[must_use]
    pub fn def_sandbox_profile(&self, def_nr: u32) -> Option<&str> {
        let def_nr = self.data.twins.origin_of(def_nr);
        self.def_sandbox.get(&def_nr).map(String::as_str)
    }

    /// The designations the admission walk judges by: the parser's `def_sandbox`, plus every
    /// compiler-made variant of a designated function under that function's profile.
    /// (Cap-Trusted) reads `restricted` as "inside a sandbox-designated def", and a variant
    /// IS such a def's code — made after parsing (`@FR-R-PureReuse`'s shared-call clause), so
    /// the parse never saw it to designate (loft#2158).  Read as an undesignated helper, it
    /// was refused, or, behind an allowed library, would have escaped the walk.
    ///
    /// `@FR-G-Mono`, `@FR-Disp-Trigger` — so are an instance of a designated template, and the
    /// dispatcher the compiler writes over functions that are ALL designated: a policy names
    /// what the author wrote.  A form with a source that is not designated stays outside.
    fn designations(&self) -> std::borrow::Cow<'_, HashMap<u32, String>> {
        if self.def_sandbox.is_empty() {
            return std::borrow::Cow::Borrowed(&self.def_sandbox);
        }
        let mut all = self.def_sandbox.clone();
        let mut dispatchers: Vec<u32> = (0..self.data.definitions.len() as u32)
            .filter(|&d| self.data.is_written_dispatcher(d))
            .collect();
        // A dispatcher may lead to an instance, a variant be one of either, and an instance come
        // from a variant: each round adopts what the last one made known.
        loop {
            let known = all.len();
            for (&d, (origin, _)) in self
                .instance_origins
                .iter()
                .chain(&self.sandbox_lambda_forms)
            {
                if let Some(p) = all.get(origin).cloned() {
                    all.entry(d).or_insert(p);
                }
            }
            for (v, o) in self.data.twins.ir_origins() {
                if let Some(p) = all.get(&o).cloned() {
                    all.insert(v, p);
                }
            }
            dispatchers.retain(|&d| {
                let leads_to = crate::sandbox::dispatched_to(&self.data, d);
                let Some(first) = leads_to.first().and_then(|f| all.get(f)).cloned() else {
                    return true;
                };
                let whole = leads_to.iter().all(|f| all.contains_key(f));
                if whole {
                    all.entry(d).or_insert(first);
                }
                !whole
            });
            if all.len() == known {
                return std::borrow::Cow::Owned(all);
            }
        }
    }

    /// Record the sandbox profile of the function being parsed, whose author calls it `name`, so
    /// the admission walk and the nesting guard know it is restricted; its body is parsed
    /// restricted from here on.  The host decides, by `fn:<name>` or a path selector matching the
    /// source file (#631), never the source: a script cannot mark itself.  Derived anew on every
    /// pass (`def_sandbox` is cleared at parse start).
    pub(super) fn designate(&mut self, name: &str) {
        let file = self.data.def(self.context).position().file;
        let profile = (self.sandbox.designation_for(name, file.as_str())).map(str::to_string);
        // What a library's function does is noted as well, for a mark that is not taken on its word.
        self.in_sandbox = profile.is_some()
            || (self.sandbox.is_active() && self.data.def(self.context).source != STD_SOURCE);
        if let Some(profile) = profile {
            self.def_sandbox.insert(self.context, profile);
        }
    }

    /// `@FR-Cap-Read` — the sandboxed reads of a `#read` field: those recorded where they stand,
    /// and those of a whole value a template types by a variable, which are known per instance
    /// ([`Parser::sandbox_open_reads`]).
    fn all_field_reads(
        &self,
        counts: &dyn Fn(u32) -> bool,
    ) -> HashMap<u32, Vec<(String, crate::lexer::Position)>> {
        let mut all = self.sandbox_field_reads.clone();
        for (d, (origin, bindings)) in self
            .instance_origins
            .iter()
            .chain(&self.sandbox_lambda_forms)
        {
            if !counts(*d) {
                continue;
            }
            if let Some(members) = self.sandbox_open_fields.get(origin)
                && bindings
                    .iter()
                    .any(|(_, bound)| super::fields::hands_a_function(bound))
            {
                all.entry(*d).or_default().extend(members.iter().cloned());
            }
            let Some(places) = self.sandbox_open_reads.get(origin) else {
                continue;
            };
            let (mut seen, mut links) = (std::collections::HashSet::new(), Vec::new());
            for (_, bound) in bindings {
                self.collect_read_links(bound, &mut seen, &mut links);
            }
            let reads = all.entry(*d).or_default();
            // Filling the instance read the value at its type too, at the place of the call.
            reads.retain(|(t, _)| !links.contains(t));
            for at in places {
                reads.extend(links.iter().map(|t| (t.clone(), *at)));
            }
        }
        all
    }

    /// @PLN86 step 1.3 — the sandbox-reachable set: every def reachable from the
    /// sandboxed entries via calls + fn-ref literals, descending only into
    /// sandboxed defs (trusted symbols are leaves).  Step 2.3 capability-checks
    /// the non-sandboxed members.  Call after parsing, when bodies are resolved.
    #[must_use]
    pub fn sandbox_reachable_set(&self) -> std::collections::HashSet<u32> {
        crate::sandbox::reachable_set(&self.data, &self.designations(), &self.sandbox_fn_refs)
    }

    /// @PLN86 step 1.4 — external `[native]` cdylib bridges reachable from the
    /// sandboxed entries.  Empty unless a sandboxed def reaches an external FFI
    /// symbol; admission rejects a non-empty result when the profile forbids
    /// native FFI (RCE by construction).  Backend force-interpret + the
    /// no-default-features cdylib removal are the remaining 1.4 work.
    #[must_use]
    pub fn sandbox_ffi_bridges(&self) -> Vec<u32> {
        crate::sandbox::reachable_ffi_bridges(&self.data, &self.sandbox_reachable_set())
    }

    /// @PLN86 — the `group#right` call-gate link a def declares (in its signature),
    /// or `None` if unlinked.  Admission gates each trusted symbol in the reachable
    /// set against the profile via `SandboxConfig::allows`.
    #[must_use]
    pub fn def_cap_group(&self, def_nr: u32) -> Option<&str> {
        let cap = self.data.def(def_nr).cap();
        (!cap.is_empty()).then_some(cap)
    }

    /// @PLN86 step 2.3 — the capability-admission walk: every trusted symbol a
    /// sandboxed def reaches must carry a `group#right` call-gate link its profile
    /// grants (or be `native_ffi`-allowed).  An empty result means the sandboxed code is
    /// admitted; otherwise each `CapViolation` names the offending reference for
    /// a diagnostic.  Run after parsing.
    #[must_use]
    pub fn sandbox_admit(&self) -> Vec<crate::sandbox::CapViolation> {
        crate::sandbox::admit_capabilities(
            &self.data,
            &self.sandbox,
            &self.designations(),
            &self.sandbox_fn_refs,
        )
    }

    /// @PLN86 step 2.2 — the capability-coverage lint: public functions lacking a
    /// `group#right` call-gate link.  The host runs this over the stdlib + libraries to find the
    /// surface still to tag; an empty result is full coverage (L3-cap).
    #[must_use]
    pub fn untagged_public_symbols(&self) -> Vec<u32> {
        crate::sandbox::untagged_public_symbols(&self.data)
    }

    /// @PLN86 — the library a def belongs to (derived from its source), the
    /// wholesale-admission key for a profile's `allow_libs`.  `None` for a
    /// synthetic / sourceless def.
    #[must_use]
    pub fn def_library(&self, def_nr: u32) -> Option<String> {
        crate::sandbox::def_library(&self.data, def_nr)
    }

    /// @PLN86 step P3 — totality violations: the sandboxed script is rejected if
    /// it cannot be proven to terminate (an unbounded `while`, or a recursion
    /// cycle).  Empty for a provably-total script.
    #[must_use]
    pub fn sandbox_totality(&self) -> Vec<crate::sandbox::TotalityViolation> {
        crate::sandbox::admit_totality(
            &self.data,
            &self.designations(),
            &self.sandbox_unbounded_loops,
            &self.sandbox_fn_refs,
        )
    }

    /// @PLN86 step 2.4 — no-raw-write violations: sandboxed defs that directly
    /// mutate heap data (`x.field = v` / `v[i] = v`).  Empty when every mutation
    /// goes through an allow-listed `*.write` op.
    #[must_use]
    pub fn sandbox_raw_writes(&self) -> Vec<crate::sandbox::RawWriteViolation> {
        let mut writes = self.sandbox_raw_writes.clone();
        for (&routine, at) in &self.sandbox_item_writes {
            if self.upgrades_as_values.contains(&routine)
                || crate::sandbox::called_beside_a_load(&self.data, routine)
            {
                writes.entry(routine).or_insert(*at);
            }
        }
        crate::sandbox::raw_write_violations(&self.designations(), &writes)
    }

    /// `@FR-Cap-Own`, `@FR-L-Upgrade-Routine` — the new record of the `upgrade` routine being
    /// read, its parameter `item`: the load makes that record for the routine to fill, as a
    /// function makes one of its own.  `None` in any other function, and for a record that holds a
    /// `reference<T>`: what that names is not the routine's, and no load converts such a record.
    pub(crate) fn upgrade_item(&self) -> Option<u16> {
        if !self.in_sandbox || self.context == u32::MAX {
            return None;
        }
        let def = self.data.def(self.context);
        if def.source_name() != "upgrade"
            || !Self::upgrade_routine_defs(&self.data)
                .iter()
                .any(|r| r.routine == self.context)
        {
            return None;
        }
        let item = def.attributes.get(2)?;
        if crate::data::type_holds_stored_ref(&self.data, &item.typedef) {
            return None;
        }
        self.vars
            .arguments()
            .into_iter()
            .find(|&v| self.vars.name(v) == item.name)
    }

    /// Remember that the `upgrade` routine being read writes `place`, where that lies in the
    /// record it fills ([`Parser::sandbox_item_writes`]).
    pub(crate) fn note_item_write(&mut self, place: &Value) {
        if let Some(item) = self.upgrade_item()
            && self.place_lies_in(place, &[item])
        {
            let pos = *self.lexer.peek_pos();
            self.sandbox_item_writes.entry(self.context).or_insert(pos);
        }
    }

    /// @PLN86 P6.1 — true iff `group` (the part before `#` in a `group#right`
    /// capability link) is covered by a declared `capability`: either declared
    /// exactly, or a sub-namespace of one (a `capability game` declaration covers a
    /// `game.entity#read` link, matching the grant-side namespacing).  A link to an
    /// uncovered group is a load error; admission resolves links against the declared
    /// set once every declaration is registered (parsing complete), so forward +
    /// cross-file references are fine.
    #[must_use]
    pub fn cap_is_declared(&self, group: &str) -> bool {
        self.declared_capabilities
            .iter()
            .any(|d| crate::sandbox::cap_prefix_match(d, group))
    }

    /// @PLN86 P6.8 (F8) — every capability link in the **main program** whose group is
    /// NOT covered by a declared `capability` (a typo'd / forgotten declaration).  Scans
    /// the three link homes: a function call gate (`Definition.cap`), a struct-field link
    /// (`member_access`), and a parameter `#default` lock (`param_locks`).  An uncovered
    /// group can never match a grant, so today it denies SILENTLY — this turns it into a
    /// clean, named load error.  Reported once per distinct group.
    ///
    /// Scoped to `MAIN_SOURCE` — the program the author is iterating on (the §6 modder
    /// feedback loop), which is always parsed fresh so its declarations are present in
    /// the registry.  The stdlib + installed libraries (other sources) are TRUSTED: their
    /// links were validated when authored as a main program, and they may be loaded from
    /// the IR cache (where the parser-side `capability` registry is not restored), so
    /// re-checking them here would falsely reject a clean program.  Registry IR
    /// persistence — needed to widen this to cached library links — is a later step.
    #[must_use]
    pub fn sandbox_undeclared_links(&self) -> Vec<String> {
        let mut undeclared: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        let mut check = |token: &str| {
            if let Some((group, _)) = token.split_once('#')
                && !group.is_empty()
                && !self.cap_is_declared(group)
            {
                undeclared.insert(group.to_string());
            }
        };
        let is_main = |d_nr: u32| {
            (d_nr as usize) < self.data.definitions.len()
                && self.data.definitions[d_nr as usize].source == crate::data::MAIN_SOURCE
        };
        for d in &self.data.definitions {
            if !d.cap.is_empty() && d.source == crate::data::MAIN_SOURCE {
                check(&d.cap);
            }
        }
        for ((struct_nr, _), tokens) in &self.member_access {
            if is_main(*struct_nr) {
                for t in tokens {
                    check(t);
                }
            }
        }
        for ((fn_nr, _), t) in &self.param_locks {
            if is_main(*fn_nr) {
                check(t);
            }
        }
        undeclared
            .into_iter()
            .map(|g| {
                format!(
                    "undeclared capability `{g}` — a `group#right` link references it but no \
                     matching `capability` is declared.\n  fix: add `capability {g}` at top \
                     level, or correct the link."
                )
            })
            .collect()
    }

    /// `@FR-Cap-Trusted`, `@FR-Cap-Call` — the calls of a library function that does more than its mark
    /// says, or than the profile allows where it has none.
    fn beyond_their_rights(&self, asked: &LibraryQuestions) -> Vec<String> {
        let noted = crate::sandbox_library::Noted {
            fn_refs: &self.sandbox_fn_refs,
            raw_writes: &self.sandbox_raw_writes,
            raw_changes: &self.sandbox_raw_changes,
            list_writes: &self.sandbox_list_writes,
            field_reads: &self.all_field_reads(&|_| true),
            field_updates: &self.sandbox_field_updates,
            field_appends: &self.sandbox_field_appends,
            unbounded_loops: &self.sandbox_unbounded_loops,
        };
        let mut found = crate::sandbox_library::beyond_their_rights(
            &self.data,
            &self.sandbox,
            &self.designations(),
            &noted,
            asked,
        );
        found.sort_by_cached_key(|(at, _)| (at.file.to_string(), at.line, at.pos));
        found.into_iter().map(|(_, said)| said).collect()
    }

    /// @PLN86 P6.4 — record a `group#right` capability link on a struct field
    /// (`struct def_nr`, field name).  Called as each field's links are parsed.
    pub(crate) fn record_member_link(&mut self, struct_nr: u32, field: &str, token: String) {
        self.member_access
            .entry((struct_nr, field.to_string()))
            .or_default()
            .push(token);
    }

    /// @PLN86 P6.4 — the `group#right` capability links on the field `field` of the record
    /// `struct_nr`, or empty if it carries none (read-allow / no-update / no-append by default).
    /// `@FR-Cap-Read`, `@FR-Cap-Write` — every question about a field's links is asked here: they
    /// are kept under the declaration that wrote the field ([`Parser::declares_fields_of`]).
    #[must_use]
    pub fn member_links(&self, struct_nr: u32, field: &str) -> &[String] {
        self.member_access
            .get(&(self.declares_fields_of(struct_nr), field.to_string()))
            .map_or(&[], Vec::as_slice)
    }

    /// The definition whose text declares the fields of `d_nr`: the template of an instance of a
    /// generic struct (`@FR-G-Type`), the template's variant of that name for a variant of an
    /// instance of a generic enum, and `d_nr` itself otherwise.
    pub(crate) fn declares_fields_of(&self, d_nr: u32) -> u32 {
        let Some(def) = self.data.definitions.get(d_nr as usize) else {
            return d_nr;
        };
        if def.def_type != DefType::EnumValue {
            return self.data.method_family(d_nr);
        }
        let family = self.data.method_family(def.parent);
        if family == def.parent {
            return d_nr;
        }
        self.data
            .children_of(family)
            .find(|&v| self.data.def(v).name() == def.name())
            .unwrap_or(d_nr)
    }

    /// @PLN86 step 2.5 — ALL sandbox admission errors (capability + totality +
    /// no-raw-write), each rendered as a correct, specific, actionable message
    /// (position + the rule + the fix).  Empty when the script is admitted.  This
    /// is the host's primary surface — the contract a modder iterates against.
    #[must_use]
    pub fn sandbox_admission_errors(&self) -> Vec<String> {
        // In source order, not definition order: a lambda is defined when its body is read,
        // after every header, and the report must not depend on that (`@FR-F-Order`).
        let asked = LibraryQuestions {
            parser: self,
            #[cfg(feature = "registry")]
            origins: std::cell::RefCell::default(),
        };
        let mut admit = self.sandbox_admit();
        admit.retain(|v| {
            !matches!(v, crate::sandbox::CapViolation::UntaggedSymbol { symbol, .. }
                if crate::sandbox_library::judged_unmarked(&self.data, &asked, *symbol))
        });
        admit.sort_by_cached_key(|v| {
            let at = crate::sandbox::reference_position(&self.data, v.from(), v.symbol())
                .unwrap_or_else(|| *self.data.def(v.from()).position());
            (at.file.to_string(), at.line, at.pos)
        });
        let caps = admit.into_iter().map(|v| {
            crate::sandbox::describe_violation(&self.data, &self.sandbox, &self.designations(), &v)
        });
        let totality = self
            .sandbox_totality()
            .into_iter()
            .map(|v| crate::sandbox::describe_totality_violation(&self.data, &v));
        let raw_writes = self
            .sandbox_raw_writes()
            .into_iter()
            .map(|v| crate::sandbox::describe_raw_write_violation(&self.data, &v));
        let list_writes =
            crate::sandbox::list_write_violations(&self.designations(), &self.sandbox_list_writes)
                .into_iter()
                .map(|(def, callee, at)| {
                    crate::sandbox::describe_list_write_violation(&self.data, def, &callee, &at)
                });
        let designated = self.designations();
        let field_reads = crate::sandbox::field_read_violations(
            &self.sandbox,
            &designated,
            &self.all_field_reads(&|d| designated.contains_key(&d)),
        )
        .into_iter()
        .map(|v| crate::sandbox::describe_field_read_violation(&self.data, &v));
        let field_updates = crate::sandbox::field_update_violations(
            &self.sandbox,
            &self.designations(),
            |sd, field| self.member_links(sd, field),
            &self.sandbox_field_updates,
        )
        .into_iter()
        .map(|v| crate::sandbox::describe_field_update_violation(&self.data, &v));
        let field_appends = crate::sandbox::field_append_violations(
            &self.sandbox,
            &self.designations(),
            |sd, field| self.member_links(sd, field),
            &self.sandbox_field_appends,
        )
        .into_iter()
        .map(|v| crate::sandbox::describe_field_append_violation(&self.data, &v));
        let param_locks = crate::sandbox::param_lock_violations(
            &self.sandbox,
            &self.designations(),
            &self.sandbox_param_overrides,
        )
        .into_iter()
        .map(|v| crate::sandbox::describe_param_lock_violation(&self.data, &v));
        // @PLN86 P6.8 (F8) — an authoring error in the host's OWN links: a `group#right`
        // referencing a capability that was never declared.  Surfaced alongside the
        // grant violations so the host fixes its contract before a modder iterates.
        let undeclared = self.sandbox_undeclared_links();
        // @PLN86 §8 (F11) — the data envelope: the proven peak-heap footprint must fit
        // the profile's declared data_budget (or be provable at all).
        let data_env = crate::sandbox::data_envelope_violations(
            &self.data,
            &self.sandbox,
            &self.designations(),
        )
        .into_iter()
        .map(|v| crate::sandbox::describe_data_violation(&v));
        // #631 — a profile that allow-lists the library its own sandboxed code lives
        // in.  Listed FIRST: it disables the checks that produce the other findings,
        // so any verdict computed under it is unsound and fixing it comes before
        // anything else the walk reports.
        let self_allow = crate::sandbox::self_allow_list_violations(
            &self.data,
            &self.sandbox,
            &self.designations(),
        )
        .into_iter()
        .map(|v| crate::sandbox::describe_self_allow_list_violation(&self.data, &v));
        let beyond = self.beyond_their_rights(&asked);
        // What a template does, each of its instances does at the same place: it is said once.
        let mut said = std::collections::HashSet::new();
        self_allow
            .chain(caps)
            .chain(beyond)
            .chain(totality)
            .chain(raw_writes)
            .chain(list_writes)
            .chain(field_reads)
            .chain(field_updates)
            .chain(field_appends)
            .chain(param_locks)
            .chain(undeclared)
            .chain(data_env)
            .filter(|e| said.insert(e.clone()))
            .collect()
    }

    /// @PLN86 — does this program designate ANY sandboxed def?  True gates the
    /// load-time admission walk (`sandbox_admission_errors`), which is **backend-
    /// agnostic**: an admitted script is total and fault-free on the interpreter AND
    /// on `--native` (bounded loops + an acyclic call graph + partial ops that yield
    /// null on both backends — div/mod-zero, OOB, overflow), so the host keeps its
    /// choice of backend.  (The earlier forced interpret-only was dropped: it rested
    /// on a false "native traps where the interpreter is total" premise — verified
    /// untrue.  A deployment that wants to forbid host-side `rustc` on mod-derived
    /// input can reintroduce it as a per-profile opt-in; the cdylib-FFI surface stays
    /// gated by `native_ffi`.)
    #[must_use]
    pub fn has_sandboxed_defs(&self) -> bool {
        !self.def_sandbox.is_empty()
    }

    /// @PLN86 step 3.4 — the worst-case complexity DEGREE of the sandboxed code:
    /// its step count is `O(n^degree)` in the largest input size.  An admitted
    /// script is total, so this is finite; the host reads it to bound the inputs
    /// so no single frame stalls (L5).
    #[must_use]
    pub fn sandbox_complexity_degree(&self) -> u32 {
        crate::sandbox::sandbox_complexity_degree(&self.data, &self.designations())
    }

    /// @PLN86 space budget — the worst-case SPACE (peak-heap) degree of the
    /// sandboxed code: `O(n^degree)` memory in the largest input.  The host bounds
    /// inputs against it so a bounded loop building a structure cannot OOM.
    #[must_use]
    pub fn sandbox_space_degree(&self) -> u32 {
        crate::sandbox::sandbox_space_degree(&self.data, &self.designations())
    }

    /// @PLN86 P7.1 (F9) — the worst-case peak-heap footprint `(degree, coeff)`: peak
    /// heap is bounded by `coeff · n^degree` bytes in the largest input `n`.  The
    /// coefficient is `Σ record_size` over the accumulating allocation sites; F11
    /// compares `coeff · max_input_n^degree` against the profile's `data_budget`.
    #[must_use]
    pub fn sandbox_space_footprint(&self) -> (u32, u32) {
        crate::sandbox::sandbox_space_footprint(&self.data, &self.designations())
    }

    /// @PLN86 prevention #3 — host capabilities that are NOT total: every
    /// `#cap`-tagged function whose call tree can reach an abort op.  A host-side
    /// lint (the mirror of the script-side 3.3 exclusion); an empty result means the
    /// loft-bodied capability surface cannot fault the host on a script value.
    #[must_use]
    pub fn sandbox_capability_totality_violations(
        &self,
    ) -> Vec<crate::sandbox::CapTotalityViolation> {
        crate::sandbox::capability_totality_violations(&self.data, &self.sandbox_fn_refs)
    }

    /// @PLN86 — the human-readable worst-case complexity report (time + space).
    #[must_use]
    pub fn sandbox_complexity_report(&self) -> String {
        crate::sandbox::complexity_report(
            self.sandbox_complexity_degree(),
            self.sandbox_space_degree(),
        )
    }

    /// @PLN86 L4 — record that the current def references `fn_d_nr` as a fn-ref
    /// VALUE (a function name used as a value).  No-op outside sandboxed code.
    /// Called at the fn-ref creation site so every flow is caught.
    pub(crate) fn record_sandbox_fn_ref(&mut self, fn_d_nr: u32) {
        if self.data.def(fn_d_nr).source_name() == "upgrade" {
            self.upgrades_as_values.insert(fn_d_nr);
        }
        if self.in_sandbox {
            self.sandbox_fn_refs
                .entry(self.context)
                .or_default()
                .insert(fn_d_nr);
        }
    }

    /// @PLN86 §7.2 (F7) — record, for a sandboxed call to `d_nr`, each argument that
    /// OVERRIDES a `…#default`-locked parameter.  A parameter is overridden when its slot
    /// was supplied explicitly (`actual[i]` present and non-`Null` — defaults have not
    /// filled the gaps yet at the call site) AND the value DIFFERS from the parameter's
    /// declared default; an argument equal to the default is exactly what the lock pins
    /// to, so it is free.  Admission (`param_lock_violations`) then rejects an override
    /// whose lock token the calling profile does not grant.
    /// `@FR-Cap-Set` — is an argument the locked parameter's default?  It is when it FOLDS at
    /// compile time to the default's value: `1`, `2 - 1`, a named constant.  A
    /// local or a parameter is not, whatever it holds — the proof belongs to
    /// the expression written at the call, as a narrowing's does (`@FR-N-Arith`).
    fn is_the_default(&self, arg: &Value, default: &Value) -> bool {
        if arg.unspan() == default.unspan() {
            return true;
        }
        if let (Some(a), Some(d)) = (self.const_int(arg), self.const_int(default)) {
            return a == d;
        }
        match (
            crate::const_eval::const_eval(arg, &self.data),
            crate::const_eval::const_eval(default, &self.data),
        ) {
            (Some(Value::Float(a)), Some(Value::Float(d))) => a.to_bits() == d.to_bits(),
            (Some(Value::Single(a)), Some(Value::Single(d))) => a.to_bits() == d.to_bits(),
            (Some(Value::Boolean(a)), Some(Value::Boolean(d))) => a == d,
            _ => false,
        }
    }

    pub(super) fn record_param_lock_overrides(&mut self, d_nr: u32, actual: &[Value]) {
        if self.param_locks.is_empty() {
            return;
        }
        for i in 0..self.data.attributes(d_nr) {
            let Some(token) = self.param_locks.get(&(d_nr, i as u32)) else {
                continue;
            };
            let token = token.clone();
            let Some(arg) = actual.get(i) else { continue };
            if matches!(arg.unspan(), Value::Null) {
                continue; // not supplied → keeps its default, free
            }
            if self.is_the_default(arg, &self.data.def(d_nr).attributes()[i].value) {
                continue; // explicitly the default → not an override
            }
            let pos = *self.lexer.peek_pos();
            self.sandbox_param_overrides
                .entry(self.context)
                .or_default()
                .push((token, pos));
        }
    }
}

/// What the admission of a library's functions asks the parser.
struct LibraryQuestions<'a> {
    parser: &'a Parser,
    #[cfg(feature = "registry")]
    origins: std::cell::RefCell<crate::library_origin::Origins>,
}

impl crate::sandbox_library::Asked for LibraryQuestions<'_> {
    fn taken(&self, d: u32) -> crate::sandbox_library::Taken {
        use crate::sandbox_library::Taken;
        const ELSEWHERE: &str =
            "A library is taken at its marks when it was installed from the registry.";
        let file = self.parser.data.def(d).position().file;
        // The program's own package: the host's word.  A policy read from no file has no library.
        let Some(home) = &self.parser.sandbox.home else {
            return Taken::Own;
        };
        if is_of_package(home, file.as_str()) {
            return Taken::Own;
        }
        #[cfg(feature = "registry")]
        match self.origins.borrow_mut().of(file.as_str()) {
            crate::library_origin::Origin::Registry => return Taken::AtItsMark,
            crate::library_origin::Origin::Unproven(why) => {
                return Taken::Judged(format!("It is judged by what it does, as {why}."));
            }
            crate::library_origin::Origin::Elsewhere => {}
        }
        Taken::Judged(ELSEWHERE.to_string())
    }

    fn template(&self, d: u32) -> Option<u32> {
        let p = self.parser;
        p.instance_origins
            .get(&d)
            .or_else(|| p.sandbox_lambda_forms.get(&d))
            .map(|(t, _)| *t)
    }

    fn links(&self, struct_nr: u32, field: &str) -> &[String] {
        self.parser.member_links(struct_nr, field)
    }
}

/// Is `file` one of the package at `home`: below it, outside its folder of libraries, with no package
/// of its own between?
fn is_of_package(home: &std::path::Path, file: &str) -> bool {
    let plain = crate::file_access::plain_canonical;
    let (home, file) = (plain(home), plain(std::path::Path::new(file)));
    file.starts_with(&home)
        && !file.starts_with(home.join("lib"))
        && file
            .ancestors()
            .skip(1)
            .take_while(|d| *d != home)
            .all(|d| !crate::file_access::exists(d.join("loft.toml")))
}
