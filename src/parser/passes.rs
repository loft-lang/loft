// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! The two-pass driver: every way a parse is started (a file, a directory, the standard
//! library, an in-memory source, a REPL statement, a live-reload snippet) and what each pass
//! owes the next — the forward references pass 1 leaves for pass 2, the signature work only
//! pass 2 can finish, and the H5 name-stability contract that checks pass 2 reproduced pass 1.

use super::{
    BTreeSet, BodyStart, Data, DefType, DiagEntry, Function, ImportSpec, Level, Lexer, ParseResult,
    Parser, Type, Value, diagnostic_format, other_sep, registry_type_hint, scopes, sep, sep_str,
};
use std::io::Write;

/// `@FR-O-Borrow-Final` — pass 2 runs at most once more (pass 3).  Pass 2 has all the information
/// a program needs, so anything pass 3 changes is a defect in pass 2: a caller lowered above its
/// callee read a return protocol pass 2 then changed.  Pass 3 is allowed while those defects are
/// fixed, and the census (`scripts/return_drift.py`) counts each program it changes as a
/// ratchet; it is not a cure to extend (plans/233 § Pass 3).
const PASS2_REPEAT_BOUND: usize = 1;

/// `@FR-O-Borrow-Final` — pass 3 is a debugging aid, off by default: `LOFT_PASS2_REPEAT=1` turns
/// it on.  A program whose behaviour changes with it shows a pass-2 defect (DEBUG_STORES.md § the
/// switch table).
fn pass2_may_repeat() -> bool {
    crate::env_once!(std::env::var_os("LOFT_PASS2_REPEAT").is_some())
}

/// `LOFT_PASS2_REPEAT=always` — pass 3 runs on every program, not only after a stale read, so
/// pass 2 can be validated everywhere: with `LOFT_STATE_TRACE=1` the trace after
/// `state pass3-begin` is pass 3's, and with `LOFT_RETURN_DRIFT=1` each diagnostic pass 3 adds
/// or drops is a `return-drift\tdiag` line.  Anything that differs is a pass-2 defect.
fn pass3_always() -> bool {
    crate::env_once!(std::env::var("LOFT_PASS2_REPEAT").is_ok_and(|v| v == "always"))
}

impl Parser {
    /// A parse begins its first pass.  Its own scope pass has not run yet, so a callee placed
    /// from its header answers as its body did when parsed (`Data::scoped`) — the standard
    /// library's files, parsed and scope-checked before it, do not count.
    fn start_first_pass(&mut self) {
        self.first_pass = true;
        self.data.rows.walked.clear();
        self.data.rows.unit_first_def = self.data.definitions.len() as u32;
        self.data.scoped = false;
    }

    /// [`Self::start_first_pass`] of a whole program's parse.  The source each `use`d file
    /// was given (`file_sources`) is a fact of ONE parse: a session parser that compiles a
    /// program again after rolling the last one back gives the file a new source, and a walk
    /// still bound to the old one would read the library into the wrong source.
    fn start_program_parse(&mut self) {
        self.file_sources.clear();
        self.found_libs.clear();
        self.start_first_pass();
    }

    /// # Panics
    /// With filesystem problems.
    pub fn parse(&mut self, filename: &str, default: bool) -> bool {
        if !default {
            self.data.limits = self.data.limits.min(crate::limits::Limits::from_env());
        }
        // A file the page handed the module (wasm), before the real file system.
        #[cfg(feature = "wasm")]
        if let Some(content) = self.lexer.page_file(filename).map(str::to_string) {
            return self.parse_virtual(&content, filename, default);
        }
        self.parse_main(filename, None, default)
    }

    /// loft#925 — parse `content` through the whole-program path of
    /// [`parse`](Self::parse), as if it were the file at `filename`.
    ///
    /// Everything else is identical: `filename` decides the source directory,
    /// the owning package, and therefore how a `use` inside `content` resolves.
    /// The file itself is never read and need not exist.
    ///
    /// This is not [`parse_source`](Self::parse_source), which is the REPL /
    /// `--script` entry and skips the between-pass promotions a program parse
    /// runs (`reserve_late_return_buffers` and the rest) — a base parsed that
    /// way would hand its libraries on in a state no ordinary parse produces.
    pub fn parse_as(&mut self, filename: &str, content: &str, default: bool) -> bool {
        self.parse_main(filename, Some(content), default)
    }

    /// loft#925 — start this parser from `base`, an already-completed parse of
    /// the stdlib plus a set of libraries, so the program parsed next binds
    /// those libraries instead of loading them again.
    ///
    /// What travels is what a `use` of an already-loaded library would otherwise
    /// have produced: the definitions and the database schema (the pair a warm
    /// stdlib load restores), the file each short name was loaded from — which
    /// is what lets a module-name clash still be reported as a clash — and the
    /// native / placed-library registrations a manifest read queued.  Everything
    /// else is per-program and is left at its fresh value, `own_lib` and
    /// `database.source_dir` among them, so the program's own file still decides
    /// them.
    ///
    /// The parse-time side maps (`complexity`, `field_read_counts`, the sandbox
    /// designations) deliberately do NOT travel: they drive diagnostics that the
    /// base parse has already emitted, and copying them would emit each one a
    /// second time.  The caller carries the base's diagnostics instead.
    pub fn seed_from(&mut self, base: &Parser) {
        self.data = base.data.clone();
        self.data.freeze_uses();
        self.database.install_schema(base.database.types.clone());
        self.use_paths.clone_from(&base.use_paths);
        self.pending_native_libs
            .clone_from(&base.pending_native_libs);
        self.native_lib_regs.clone_from(&base.native_lib_regs);
        self.pending_native_compile
            .clone_from(&base.pending_native_compile);
        self.compiled_bridges.clone_from(&base.compiled_bridges);
        self.library_bridges = base.library_bridges;
        self.pending_placed_libs
            .clone_from(&base.pending_placed_libs);
    }

    /// The program's own library name: the manifest's `[package] name` when there is one,
    /// else the file stem — the same answer for a conventional package, whose entry defaults
    /// to `src/<name>.loft`.
    fn own_lib_of(&self, filename: &str) -> Option<String> {
        let path = std::path::Path::new(filename);
        let from_manifest = path
            .parent()
            .and_then(std::path::Path::parent)
            .map(|root| root.join("loft.toml"))
            .filter(|m| crate::file_access::exists(m))
            .and_then(|m| self.read_manifest(&m.to_string_lossy()))
            .and_then(|m| m.name);
        from_manifest.or_else(|| crate::file_access::file_stem(path))
    }

    /// The questions a parse keeps until every body is final: the match guards, the closures a `par`
    /// body runs, the writes a right side makes into the place it is added to, and the writes into a
    /// key.
    fn check_final_bodies(&mut self) {
        self.check_match_guards();
        self.check_par_bodies();
        self.check_compound_writes();
        self.check_key_writes();
    }

    /// What the last program said of its sandboxed functions.
    fn clear_sandbox(&mut self) {
        // @PLN86 1.2 — the def→profile side-map is keyed by def_nr, which
        // `data.reset()` reassigns; clear it so a re-parse re-derives the
        // designation rather than reading a stale entry.
        self.def_sandbox.clear();
        self.sandbox_unbounded_loops.clear();
        self.sandbox_raw_writes.clear();
        self.sandbox_raw_changes.clear();
        self.sandbox_list_writes.clear();
        self.sandbox_links.clear();
        self.sandbox_views.clear();
        self.sandbox_fn_refs.clear();
        self.declared_capabilities.clear();
        self.member_access.clear();
        self.sandbox_field_reads.clear();
        self.sandbox_open_reads.clear();
        self.sandbox_open_fields.clear();
        self.sandbox_item_writes.clear();
        self.upgrades_as_values.clear();
        self.sandbox_lambda_forms.clear();
        self.sandbox_field_updates.clear();
        self.sandbox_field_appends.clear();
        self.last_field_target = None;
        self.param_locks.clear();
        self.sandbox_param_overrides.clear();
        self.pending_param_locks.clear();
    }

    pub(super) fn parse_main(
        &mut self,
        filename: &str,
        content: Option<&str>,
        default: bool,
    ) -> bool {
        // @PLN11 arc E — record the input file for the whole-program cache key.
        if self.track_sources {
            self.parsed_sources.push(filename.to_string());
        }
        // loft#1648 — the H5 report reads this to tell a source that MOVED under the two
        // passes from a genuine cross-pass bug.  Set in `parse_main`, which is the function
        // that drives BOTH passes, so it brackets exactly the window they share.
        self.pass_started = std::time::SystemTime::now().into();
        // loft#1648 — both passes of this parse read each file's bytes once (H5).
        self.lexer.begin_parse();
        // @PLAN49 T1 — set the breadcrumb phase + initial file/line so
        // a watchdog-fired hard-kill localises any parse-time hang.
        crate::timeout::checkpoint_parse(filename, 0);
        self.default = default;
        // #255 / @PLN9: establish `source_dir` (the running program's own
        // directory) once, at the first non-default parse.  This is the single
        // home every execution path inherits — CLI run, `loft --test`, the wrap
        // integration runner, and the wasm/native front-ends all reach this
        // `parse()`.  `data.reset()` below clears `Data` but not `Stores`, so the
        // value survives the two-pass re-parse; the `is_empty()` guard keeps the
        // *first* (main) file winning over later directory/import re-parses.
        // (main.rs additionally sets it for the startup-cache path, which loads a
        // pre-parsed snapshot and never calls `parse()`.)
        // loft#1260 — say who this compilation's lints are addressed to.  Both instances:
        // the lexer's is what the parse writes into, and `p.diagnostics` is what the
        // post-scope lints are handed.  Same place and same entry file as `source_dir`
        // just below, which answers the same shape of question.
        if !default {
            let addressed = crate::per_file::addressed_entry(filename);
            self.lexer.set_lint_scope_for(&addressed);
            self.diagnostics.set_lint_scope_for(&addressed);
            self.note_entry_dir(filename);
            if self.own_lib.is_none() {
                self.own_lib = self.own_lib_of(filename);
            }
        }
        self.vars.logging = false;
        Self::load_main_file(&mut self.lexer, filename, content);
        if !default && self.program_entry.is_none() {
            self.program_entry = Some(self.lexer.pos().file);
        }
        self.main_file = (!default).then(|| self.lexer.pos().file);
        self.start_program_parse();
        crate::diagnostics::set_first_pass(true);
        self.pending_imports.clear();
        self.applied_imports.clear();
        self.deferred_unknown.clear();
        self.deferred_import_misses.clear();
        self.resolutions.clear();
        self.clear_sandbox();
        self.amp_pending = false;
        self.data.reset();
        // @PLN22 Phase 2 — the main program parses under its own source
        // (MAIN_SOURCE), distinct from the stdlib prelude (source 0), so a user
        // definition shadows a prelude name instead of colliding on `(name, 0)`.
        // `reset()` set source to 0; the default stdlib parse stays at 0.
        if !default {
            self.data.source = crate::data::MAIN_SOURCE;
        }
        self.lambda_counters.clear();
        self.fn_lambdas.clear();
        crate::timeout::checkpoint_phase("parse/use-tree");
        self.read_use_tree(filename, content);
        self.first_pass_walks(filename, content);
        self.resolve_deferred_unknowns();
        // H5 — two-pass name-stability contract: snapshot every def's attribute
        // count at the end of pass 1.  `data.reset()` between passes preserves
        // `definitions`, so def numbers are stable and pass 2 must reproduce these
        // counts exactly.  Post-arity-cascade (signatures freeze at declaration)
        // this is an INVARIANT, not an aspiration — a divergence is a real
        // cross-pass bug, asserted below after pass 2.
        // #675 / @PLAN59 — reserve the heap-return buffer for the functions whose
        // return type was not yet KNOWABLE at signature-parse time.
        //
        // The signature-time reservation asks "is the declared return a heap type",
        // and for a type that lives in a dependency the honest pass-1 answer is
        // "no idea": `glb`'s `-> Vec3` reads `Unknown(659)` there, and the stub's def
        // number is LOWER than the real struct's, so the definitions it needs do not
        // exist yet.  The reservation then never fires and `ref_return` grows the
        // attribute in PASS 2 instead — the cross-pass arity growth @PLAN59 exists to
        // prevent, and the one that stopped a published library from compiling once
        // the H5 guard became always-on.
        //
        // Here — after pass 1 and its deferred-unknown resolution, before the H5
        // snapshot and before pass 2 parses a single body — every type IS resolved.
        // So the same question gets a real answer, the attribute lands before any
        // pass-2 caller lowers a call, and pass 2's `ref_return` finds a buffer to
        // RENAME instead of one to grow.  Reserving here rather than at the signature
        // is what makes this cheap: no signature pre-pass, one O(defs) walk.
        // loft#808 — a par worker DECLARED BEFORE its `par(...)` site was still a bare
        // tuple return when pass 1 parsed it, because the set that says "this def is a
        // worker" only fills as pass 1 reaches each par site.  Promote those here, so
        // the boxing lands before `reserve_late_return_buffers` hands the now-heap
        // return its `__retbuf` and before the H5 snapshot counts attributes.
        self.between_passes();
        let pass1_attr_counts: Vec<usize> = (0..self.data.definitions.len())
            .map(|d| self.data.attributes(d as u32))
            .collect();
        let lvl = self.lexer.diagnostics().level();
        if lvl != Level::Error && lvl != Level::Fatal {
            self.first_pass = false;
            crate::diagnostics::set_first_pass(false);
            self.reverse_iterator = false;
            self.iterable_context = false;
            let diagnostics_at_pass2 = self.lexer.diagnostics().mark();
            // Read only by pass 3 and by the drift report: one list per definition, the
            // stdlib's included, so an ordinary compile does not build it.
            let returns_read = if pass2_may_repeat() || crate::keys::return_drift_enabled() {
                self.return_protocols()
            } else {
                Vec::new()
            };
            self.reparse_main(filename, content, default);
            crate::timeout::checkpoint_phase("parse/settle-returns");
            // `@FR-O-Borrow-Final`: a caller typed against a return pass 2 then changed.  The
            // repeats are parses alone; `after_pass2`'s promotions run once, over the final one.
            self.settle_returns(
                filename,
                content,
                default,
                diagnostics_at_pass2,
                returns_read,
            );
            crate::timeout::checkpoint_phase("parse/close-pass2");
            self.close_pass2(&pass1_attr_counts);
        }
        self.backfill_native_symbol_crates();
        // Plan-07 phase 4h — emit `not null` field-reminder hints
        // after the second pass completes (so all reads have been
        // counted).  Silenceable via `LOFT_NO_HINT_NOT_NULL=1`.
        if !self.first_pass && !default {
            crate::timeout::checkpoint_phase("parse/not-null-hints");
            self.emit_not_null_hints();
            // @PLN130 F9 (loft#779) — the whole world is parsed here, so a callee's body can
            // be asked whether it removes from a `&` parameter.
            crate::timeout::checkpoint_phase("parse/match-guards");
            self.check_final_bodies();
            crate::timeout::checkpoint_phase("parse/closure-keeps");
            self.check_closure_keeps();
            crate::timeout::checkpoint_phase("parse/reshape-refusals");
            self.check_reshape_under_reference();
            crate::timeout::checkpoint_phase("parse/drop-cascades");
            self.synth_drop_cascades();
            crate::timeout::checkpoint_phase("parse/layout-baseline");
            self.check_layout_baseline();
            self.check_upgrade_nulls();
            crate::timeout::checkpoint_phase("parse/running-world");
            self.check_running_world();
            self.advise_use_circles();
        }
        // `@FR-E-Assert` (@C202) — a shipped build carries no assertion: after every check that reads
        // them, and before the scope pass lifts a call out of a condition.
        self.strip_ship_assertions(default);
        // The coding standard's census, for a program whose error stops it before the scope pass.
        crate::cs_census::report_refused(&self.data, default, self.lexer.diagnostics().level());
        self.report_sweep();
        self.fill_diagnostics_in_walk_order();
        self.diagnostics.is_empty()
    }

    /// Close pass 2, after its final parse: the sub-rule grammar check (@PLN35 PC3 — a
    /// left-recursive sub-rule grammar is refused at compile time, before it can hang at
    /// runtime), the H5 attribute stability assert, and `after_pass2`'s promotions.  Those
    /// change signatures in place (a text return gains its hidden `&text` buffer) and patch
    /// their own callers, so they run once: a parse after them would read a signature already
    /// promoted, and promote it again.
    fn close_pass2(&mut self, pass1_attr_counts: &[usize]) {
        self.walk_boundary();
        self.check_subrule_wellformedness();
        self.assert_pass2_def_attr_stable(pass1_attr_counts);
        self.after_pass2();
    }

    /// `@FR-O-Borrow-Final` — a caller parsed before its callee read the
    /// callee's return as the pass before left it; where pass 2 changed that return, the
    /// caller's typing is stale (a borrow of a store it owns, a store it does not own read as
    /// its own).  That is a defect in pass 2, which has the information to get it right; until
    /// it is fixed, pass 2 runs once more (pass 3, `PASS2_REPEAT_BOUND`), reading the returns
    /// it settled and reporting only its own diagnostics.  Pass 3 starts every body as pass 2
    /// began it (`pass2_start`), so a body lowers as it did on pass 2 and only a caller reached
    /// before its callee reads something new — the change the census counts as a defect.
    fn settle_returns(
        &mut self,
        filename: &str,
        content: Option<&str>,
        default: bool,
        diagnostics_at_pass2: (usize, Level),
        mut returns_read: Vec<Vec<u16>>,
    ) {
        if !pass2_may_repeat() {
            // Pass 3 is off: report a caller that read a return pass 2 then changed, which is
            // the defect pass 3 would have hidden.  The census counts these programs.
            if crate::keys::return_drift_enabled() && self.stale_return_read(&returns_read) {
                for (caller, callee) in self.stale_reads(&returns_read) {
                    eprintln!(
                        "return-drift\tstale\t{}\t{}\t{:?} -> {:?}",
                        self.data.def(caller).name(),
                        self.data.def(callee).name(),
                        returns_read[callee as usize],
                        self.data.def(callee).returned().depend()
                    );
                }
                eprintln!("return-drift\tunsettled after 0 repeat(s)");
            }
            return;
        }
        self.pass2_repeating = true;
        let mut repeats = 0;
        let mut settled = true;
        // Pass 2's own diagnostics, to compare with pass 3's (`pass3_always`).
        let pass2_diags: Vec<String> = if crate::keys::return_drift_enabled() {
            self.lexer.diagnostics().lines()[diagnostics_at_pass2.0..].to_vec()
        } else {
            Vec::new()
        };
        while self.stale_return_read(&returns_read) || (repeats == 0 && pass3_always()) {
            if repeats == PASS2_REPEAT_BOUND {
                settled = false;
                // Not settled: a caller still reads a return the final parse changed.  The census
                // (`scripts/return_drift.py`) counts these rows; the ratchet holds them at 0.
                if crate::keys::return_drift_enabled() {
                    eprintln!("return-drift\tunsettled after {repeats} repeat(s)");
                }
                break;
            }
            repeats += 1;
            let repeat = repeats;
            if crate::keys::return_drift_enabled() {
                for d in 0..self.data.definitions() {
                    let now = self.data.def(d).returned().depend();
                    if (d as usize) < returns_read.len()
                        && matches!(self.data.def_type(d), DefType::Function)
                        && now != returns_read[d as usize]
                    {
                        eprintln!(
                            "return-drift\trepeat {repeat}\t{}\t{:?} -> {now:?}",
                            self.data.def(d).original_name(),
                            returns_read[d as usize]
                        );
                    }
                }
            }
            returns_read = self.return_protocols();
            self.lexer.rewind_diagnostics(diagnostics_at_pass2);
            // The walks pass 2 recorded are recorded again by the repeat, as its diagnostics are.
            self.loop_walks.clear();
            if self.state_trace_on() {
                eprintln!("state pass3-begin");
                // The `var` point prints what changed since this pass last printed a function;
                // pass 3 is a reading of its own, as pass 2 was.
                self.trace_vars.clear();
            }
            self.reparse_main(filename, content, default);
        }
        if repeats > 0 && crate::keys::return_drift_enabled() {
            // The diagnostics pass 3 raised that pass 2 did not (`+`) and the reverse (`-`).
            let mut after: Vec<String> =
                self.lexer.diagnostics().lines()[diagnostics_at_pass2.0..].to_vec();
            for d in &pass2_diags {
                if let Some(i) = after.iter().position(|a| a == d) {
                    after.remove(i);
                } else {
                    eprintln!("return-drift\tdiag\t-\t{d}");
                }
            }
            for d in after {
                eprintln!("return-drift\tdiag\t+\t{d}");
            }
            // What pass 3 changed of pass 2's protocols: each is a pass-2 defect's footprint.
            for d in 0..self.data.definitions().min(returns_read.len() as u32) {
                let now = self.data.def(d).returned().depend();
                if matches!(self.data.def_type(d), DefType::Function)
                    && now != returns_read[d as usize]
                {
                    eprintln!(
                        "return-drift\tpass3\t{}\t{:?} -> {now:?}",
                        self.data.def(d).name(),
                        returns_read[d as usize]
                    );
                }
            }
        }
        if settled && repeats > 0 && crate::keys::return_drift_enabled() {
            eprintln!("return-drift\tsettled after {repeats} repeat(s)");
        }
        self.pass2_repeating = false;
        self.pass2_start.clear();
    }

    /// A pass-2 body begins (a function's or a lambda's): record the order the parse reached it
    /// in, and on a repeat start it as pass 2 began it (`BodyStart`).
    ///
    /// `@FR-O-Borrow-Final`: a repeat is pass 2 again with only the callees'
    /// returns settled, so everything else a body reads must be what pass 2 read — and each
    /// run leaves behind what its bodies rewrote.  The return: loft#2660's `f`, declared below
    /// its caller, read its own at its recursive call and flipped `[1]` → `[1, 0]` → `[1]` from
    /// run to run.  The variable table: `strip_carried_deps` keeps the carried lists as pass 1's
    /// lookahead (`viewed_in_pass_one`), and a repeat carried pass 2's, so a record literal
    /// bound to a local a closure captures was built in a temp the closure record then freed a
    /// second time.  The attributes: `ref_return` renames the hidden buffer onto the local it
    /// promotes, and a repeat found it renamed and bound a fresh local of that name instead.
    pub(super) fn begin_final_body(&mut self, d_nr: u32) {
        // The order is read only by pass 3 and by the drift report (`stale_reads`).
        if pass2_may_repeat() || crate::keys::return_drift_enabled() {
            self.body_order.push(d_nr);
        }
        let def = &mut self.data.definitions[d_nr as usize];
        let def_body = &mut self.data.bodies[d_nr as usize];
        if self.pass2_repeating {
            if let Some(start) = self.pass2_start.get(&d_nr) {
                def.returned.clone_from(&start.returned);
                def.attributes.clone_from(&start.attributes);
                def.attr_names.clone_from(&start.attr_names);
                def_body.variables.clone_from(&start.variables);
                def_body.code.clone_from(&start.code);
            }
            // `@FR-B-Scope`: the blocks the last run bound this body's locals in have ended, and
            // pass 2 began the body knowing none of them.  A read before its binding is recorded
            // — a comprehension's filter, `[for b in v if b.x != 0 { … }]` — found the last
            // run's ended block and was refused as `local-out-of-scope`.
            self.bound_in_block
                .retain(|&(first, ctx, _), _| first || ctx != d_nr);
        } else if pass2_may_repeat() {
            self.pass2_start.entry(d_nr).or_insert_with(|| BodyStart {
                returned: def.returned.clone(),
                attributes: def.attributes.clone(),
                attr_names: def.attr_names.clone(),
                variables: def_body.variables.clone(),
                code: def_body.code.clone(),
            });
        }
    }

    /// A body ends (a function's or a lambda's): on pass 1, a call to it reads a settled return
    /// from here on; on both, a list's return names its buffer (`settle_list_return`).
    pub(super) fn body_end(&mut self, d: u32) {
        if self.first_pass && d != u32::MAX {
            // Sized once for every definition so far: grown insert by insert, the set cost a
            // reallocation per doubling over the stdlib's bodies (the front-end allocation pins).
            if self.pass1_ended.capacity() == 0 {
                self.pass1_ended.reserve(self.data.definitions() as usize);
            }
            self.pass1_ended.insert(d);
        }
        if d != u32::MAX {
            self.settle_list_return(d);
            if self.first_pass {
                self.note_answer_flow(d);
            }
        }
        self.state_trace_fn_end(d);
    }

    /// Pass 1 read a call to definition `c` (`u32::MAX`: a name no definition held yet) with
    /// `args` of `types`, which answered `ret`.  Its return is
    /// one nobody settled yet when it is the function being lowered or one not declared yet
    /// (declared below; pass 1 drops that call from the body it builds).  Pass 2 may then
    /// answer otherwise, but only for an argument that is not a parameter: a borrow of a
    /// parameter is added to the return between the passes (`close_late_borrows`), while a
    /// borrow of a local view is copied on pass 2.  Such a call is counted (`unsettled_calls`).
    pub(super) fn note_unsettled_call(
        &mut self,
        c: u32,
        args: &[Value],
        types: &[Type],
        ret: &Type,
    ) {
        // A call pass 1 could not type builds nothing pass 2 will: a bind of its answer is
        // lowered on pass 2 alone (`note_pass1_unresolved`).
        if c == u32::MAX && ret.is_unknown() {
            self.note_pass1_unresolved();
        }
        if !self.first_pass
            || self.context == u32::MAX
            || crate::env_once!(std::env::var_os("LOFT_NO_UNSETTLED_COPY").is_some())
        {
            return;
        }
        // A name no definition held before the call is a function declared below only when the
        // call answered nothing pass 1 could type: `len(b.schemas)` names no `n_len` (it is a
        // method) and answers `integer`.
        let unsettled = (c == u32::MAX && ret.is_unknown())
            || c == self.context
            || (c != u32::MAX
                && !self.pass1_ended.contains(&c)
                && matches!(self.data.def_type(c), DefType::Function | DefType::Unknown)
                && self.data.def(c).native.is_empty()
                && self.data.def(c).rust.is_empty()
                && self.data.def(c).source == self.data.def(self.context).source);
        // A parameter is borrowed the same on both passes (`close_late_borrows`).  One passed in
        // another position
        // (`twin(n, b, a)`) can change WHICH parameter the answer borrows, but copying there
        // turns a borrow the caller relies on into a copy (`pick(b, a, n - 1)`, frame_vars),
        // and no code differs between the passes for it — so it is not counted.
        let attrs = &self.data.def(self.context).attr_names;
        let local_ref = args.iter().zip(types).any(|(a, t)| {
            matches!(
                t.base(),
                Type::Reference(..) | Type::Enum(_, true, _) | Type::Vector(..)
            ) && !matches!(a.unspan(), Value::Var(v)
                    if *v < self.vars.count() && attrs.contains_key(self.vars.name(*v)))
        });
        if unsettled && local_ref {
            self.unsettled_calls += 1;
        }
    }

    /// `@FR-O-Borrow-Final` — pass 1 met a construct it cannot lower because a type is not
    /// declared yet (a call to a function declared below, a `match` over a subject typed by an
    /// enum declared below): what pass 1 builds for it is a placeholder, so a bind of its value
    /// is one pass 2 alone lowers (`pass1_unresolved_binds`).
    pub(super) fn note_pass1_unresolved(&mut self) {
        if self.first_pass {
            self.pass1_unresolved += 1;
        }
    }

    /// `@FR-O-Borrow-Final` — on pass 1, the bind of local `v` read a value pass 1 could not
    /// lower when `pass1_unresolved` moved past `mark` (`pass1_unresolved_binds`).  The local is then never renamed onto
    /// the return buffer on pass 1: the rename rests on every bind building into the buffer in
    /// place, which only pass 2's body can show (loft#2912).  `LOFT_NO_UNRESOLVED_BIND=1`
    /// records none.
    pub(super) fn note_unresolved_bind(&mut self, v: u16, mark: u32) {
        if self.first_pass
            && self.pass1_unresolved > mark
            && self.context != u32::MAX
            && !crate::env_once!(std::env::var_os("LOFT_NO_UNRESOLVED_BIND").is_some())
        {
            self.pass1_unresolved_binds.insert((self.context, v));
        }
    }

    /// `@FR-O-Borrow-Final` — the return site at `at` is about to be delivered; `mark` is
    /// `unsettled_calls` before its value was read.  On pass 1 the site reads through an
    /// unsettled call when the count moved, and is recorded; pass 2 reads the record, so both
    /// passes deliver the site alike.
    pub(super) fn ret_site_reads(&mut self, at: crate::lexer::Position, mark: u32) {
        let key = (self.context, at.line, at.pos);
        self.ret_site_unsettled = if self.first_pass {
            let moved = self.unsettled_calls > mark;
            if moved {
                self.unsettled_sites.insert(key);
            }
            moved
        } else {
            self.unsettled_sites.contains(&key)
        };
    }

    /// Each definition's return protocol — the dependency list of what it returns — as the
    /// next parse's callers will read it.
    fn return_protocols(&self) -> Vec<Vec<u16>> {
        (0..self.data.definitions())
            .map(|d| self.data.def(d).returned().depend())
            .collect()
    }

    /// Did a caller read a return the parse then changed?  A function whose protocol differs
    /// from `read` (what the parse began with), called from a function whose body the parse
    /// reached BEFORE it (`body_order`): that caller typed the call against the old protocol.
    /// A caller reached after it read the new one.  A recursive call reads its own function's
    /// old protocol, which the clean lists already keep from leaking (loft#2660's own
    /// program).  Definition numbers are no order here: a call to a function declared below
    /// mints its definition at the call, numbered before its caller's.
    fn stale_return_read(&self, read: &[Vec<u16>]) -> bool {
        !self.stale_reads(read).is_empty()
    }

    /// Each `(caller, callee)` behind [`Self::stale_return_read`]: the caller's body, reached
    /// before the callee's, calls a callee whose protocol differs from `read`.
    fn stale_reads(&self, read: &[Vec<u16>]) -> Vec<(u32, u32)> {
        let changed: Vec<u32> = (0..read.len().min(self.data.definitions() as usize))
            .filter(|&d| {
                matches!(self.data.def_type(d as u32), DefType::Function)
                    && self.data.def(d as u32).returned().depend() != read[d]
            })
            .map(|d| d as u32)
            .collect();
        let mut out = Vec::new();
        if changed.is_empty() {
            return out;
        }
        let rank = |d: u32| self.body_order.iter().position(|&b| b == d);
        for (at, &c) in self.body_order.iter().enumerate() {
            self.data.body(c).code.any_node(&mut |n| {
                if let Value::Call(d, _) = n
                    && *d != c
                    && changed.contains(d)
                    && rank(*d).is_some_and(|r| r > at)
                    && !out.contains(&(c, *d))
                {
                    out.push((c, *d));
                }
                false
            });
        }
        out
    }

    /// Parse the main file once more over the definitions the pass before left (`data.reset()`
    /// keeps them, so def numbers hold): pass 2, and the @PLN233 phase-2a repeat of it.  The
    /// per-parse tables are cleared here and nowhere else, so the two cannot drift apart.
    fn reparse_main(&mut self, filename: &str, content: Option<&str>, default: bool) {
        self.body_order.clear();
        self.begin_walk();
        // A repeated final walk starts its row record again (@PLN251 R1).
        self.data.rows.walked.retain(|(first, _)| *first);
        // A link's text kind is recorded as each parse binds it (`bind_text_link_kind`); left
        // from the parse before, every first bind read as a second one of the other kind.
        self.text_link_kinds.clear();
        self.bind_spellings.clear();
        // Filled on pass 2 only, as the parse goes, so a parse after it starts them empty too:
        // the `&` links registered so far (a whole-value write to one refills the shared
        // store), and the complexity charged so far (one charge per construct and parse).
        self.amp_vector_locals.clear();
        self.amp_vector_link_partners.clear();
        self.complexity.clear();
        self.cc_deepest.clear();
        // Pass 2's progress, which a parse after it repeats from the start: the referenced
        // locals assigned so far (the next `=` is a reassignment), the literals found reading
        // their destination (`@FR-R-Demote`), the loops walked without positions, and the
        // field reads counted for the `not null` hint.
        self.referenced_assigned.clear();
        // `@FR-B-Scope` — the blocks a parse bound its locals in end with that parse; pass 1's
        // entries are the lookahead a later parse reads, and stay.
        self.bound_in_block.retain(|&(first, _, _), _| first);
        self.demote_declined.clear();
        self.positionless_loops.clear();
        self.field_read_counts.clear();
        self.applied_imports.clear();
        self.deferred_unknown.clear();
        self.deferred_import_misses.clear();
        self.resolutions.clear();
        self.data.reset();
        if !default {
            self.data.source = crate::data::MAIN_SOURCE;
        }
        self.lambda_counters.clear();
        self.fn_lambdas.clear();
        self.store_handoffs.clear();
        Self::load_main_file(&mut self.lexer, filename, content);
        self.parse_file();
        self.resolve_deferred_unknowns();
        // @PLN249 B18 — a lone member in a cross-file call cycle is built with its group; asked
        // after each repeat too, which rewinds the diagnostics to pass 2's start.
        self.refuse_lone_cycles();
    }

    /// Point the lexer at the parse's own entry — the file at `filename`, or
    /// `content` claiming to be that file.  Both passes go through here, so a
    /// caller supplying content gets it on both.
    pub(super) fn load_main_file(lexer: &mut Lexer, filename: &str, content: Option<&str>) {
        match content {
            Some(text) => lexer.parse_string(text, filename),
            None => lexer.switch(filename),
        }
    }

    /// H5 (two-pass name-stability contract): assert pass 2 reproduced pass 1's
    /// per-def attribute counts exactly.  The parser is not re-entrant beyond two
    /// passes (the #339 third-pass experiment segfaulted on half-migrated variable
    /// tables) and pass 2 re-finds synthesized names by position, so a def whose
    /// attribute count changed between passes is a silent contract break.  Post the
    /// @PLAN59 arity cascade (signatures freeze at declaration) this is an
    /// INVARIANT — a firing assert is a real cross-pass bug, not noise.
    ///
    /// Runs in EVERY build, not just `cfg(debug_assertions)`.  Those are switched
    /// off inside this library by `[profile.dev.package.loft]`, so a cfg-gated
    /// check here was dead in `cargo test` AND `target/debug/loft` AND `--release`
    /// alike — live only in the nightly `-C debug-assertions=on` job.  That is how
    /// loft#662 reached a release: the contract broke, nothing said so, and the
    /// failure surfaced two subsystems later as a codegen panic naming a generated
    /// symbol.  The project's convention for a load-bearing invariant is a plain
    /// `assert!` (see `Data::rollback_to`), and this one costs a `Vec<usize>` of
    /// one entry per definition, twice per parse — unmeasurable against a parse.
    ///
    /// The H5 spec's other named residual — work-ref (`__ref_N`) counter equality
    /// per fn — was dissolved by H1 (@PLAN59), but NOT for the reason recorded here
    /// before: `work_refs()` does not "fire zero times across the debug corpus", it
    /// fires ~5500 times (measured, loft#665).  What actually dissolved it is the
    /// signature-time `__retbuf`: the attribute exists before ANY body parses, so
    /// `ref_return`'s promotion no longer re-finds it by work-ref NAME and therefore
    /// no longer depends on `__ref_N` numbering being pass-stable.  A counter-equality
    /// assert would be not vacuous but NOISY — 11 of the 19 `work_refs` call sites are
    /// pass-2-only, so the counters legitimately diverge.
    ///
    /// That is the durable shape for this whole class, and it is why the text side
    /// stayed vulnerable (loft#662): a `text_return` work buffer is discovered FROM
    /// the body, so nothing reserves it at signature time and its numbering must be
    /// kept pass-stable by hand instead (see `Function::work_text_p2`).
    /// #675 / @PLAN59 — give every heap-returning function a `__retbuf` attribute
    /// before pass 2 starts, including the ones whose return type only became
    /// knowable after pass 1 finished.
    ///
    /// Mirrors the signature-time reservation's gate exactly, because the point is
    /// that the two together cover every heap-returning function: a body-carrying,
    /// non-`#rust`, non-lambda plain function whose declared return is a heap type
    /// and which does not already carry a hidden heap buffer. The last condition is
    /// why this reads the ATTRIBUTE SHAPE rather than the name `__retbuf`: pass 1's
    /// `ref_return` RENAMES the reserved attribute to the promoted local, so a
    /// function that already got its buffer no longer has one by that name.
    ///
    /// The variable is created alongside the attribute. `arguments()` yields argument
    /// vars in number order, so appending puts it last — which is where the attribute
    /// is too, and the position the callee's ABI expects.
    /// loft#808 — box the pure-value tuple return of every def pass 1 saw used as a
    /// `par(...)` worker, so pass 2 parses its body against `Reference(__tuple<…>)`.
    ///
    /// Runs between the passes because par-workerhood is only knowable once the whole
    /// file is read: a worker declared above its par site was parsed while the set was
    /// still empty. By pass 2 the set is complete, so `parse_function` computes the
    /// same promoted type and the two passes agree. Idempotent — a worker declared
    /// BELOW its par site was already promoted in pass 1 and is skipped by the
    /// `Type::Tuple` guard.
    /// Wrap `tp` as the reference type a user-written `&` denotes, refusing an element
    /// type a reference tuple cannot address.
    ///
    /// This is the ONE place a `&` in source becomes a `Type::RefVar`, so
    /// [`tuples.md` `T-Ref-El`](../../doc/claude/formal/formal/tuples.md) is asked wherever
    /// the annotation is written — a parameter, an annotated local, or an inferred
    /// `b = &a`.  It used to be asked at the signature only, so the same `&(text, text)`
    /// that a parameter refused reached codegen from a local and died there as an internal
    /// compiler error on both backends (D-tup-2).  Route every new `&` position through
    /// here rather than repeating the check beside it: a second copy of the admitted list
    /// is the shape loft#1006 already was.
    ///
    /// Which representation the `&(…)` names is decided here too (`@FR-T-Ref-Rep`): a
    /// reference to the `__tuple<…>` RECORD — what a `&S` is — for every member list the
    /// record can lay out, so a link to a tuple local, a vector element and a struct field is
    /// one mechanism (loft#1883).  The remaining refusal is for an element the record cannot
    /// spell or lay out as a field.
    pub(crate) fn ref_var_type(&mut self, tp: Type) -> Type {
        // The record form carries every element type a struct field can, which is what the
        // loop variable over a `vector<(…)>` and a heap-tuple RETURN already use.
        if let Type::Tuple(ref elems) = tp
            && crate::data::ref_tuple_is_record(elems)
        {
            let elems = elems.clone();
            let d = self.data.tuple_def(&mut self.lexer, &elems);
            if d != u32::MAX {
                return Type::RefVar(Box::new(Type::Reference(d, crate::data::Deps::none())));
            }
        }
        if !self.first_pass
            && let Type::Tuple(ref elems) = tp
            && let Some(bad) = elems
                .iter()
                .find(|e| !crate::data::ref_tuple_record_element_ok(e))
        {
            let bad_name = bad.source_name(&self.data);
            diagnostic!(
                self.lexer,
                Level::Error,
                "a `&` reference tuple cannot hold a `{bad_name}` element — a nullable, \
                 fn-ref or nested-tuple element has no record form the reference can \
                 address; take the tuple by value and return a new one, or use a struct"
            );
        }
        Type::RefVar(Box::new(tp))
    }

    /// `@FR-T-Ref-Rep` — a tuple LOCAL handed to a record-backed `&(…)` parameter is built as the
    /// `__tuple<…>` record, and the bind that builds it comes before the call.  Pass 1 records
    /// the local at the call (`ref_linked_tuple_locals`), which it can only do when the
    /// callee's signature is already known; a callee declared BELOW its caller was refused on
    /// pass 2 as "a variable this function did not declare" (loft#1883).  Pass 1 leaves no IR
    /// for a call to a name it cannot see yet, so the call site records each tuple-local
    /// argument (`pending_tuple_args`) and every signature is known here to judge them.
    pub(super) fn record_forward_ref_tuple_links(&mut self) {
        let pending = std::mem::take(&mut self.pending_tuple_args);
        for (context, callee, index, local) in pending {
            let d = self.data.def_nr_seen_by(context, &callee);
            // (A name with several definitions: one that links the argument is enough, since the
            // choice between them may be made at run time, loft#3259.)
            let callees = if d == u32::MAX {
                self.data.overload_routines_seen_by(
                    context,
                    callee.strip_prefix("n_").unwrap_or(&callee),
                )
            } else {
                vec![d]
            };
            let Some(param) = callees
                .iter()
                .filter_map(|&c| self.data.def(c).attributes().get(index))
                .find(|p| d != u32::MAX || matches!(p.typedef.base(), Type::RefVar(_)))
            else {
                continue;
            };
            let mut record_elems = None;
            let record_param = match param.typedef.base() {
                Type::RefVar(inner) => match inner.base() {
                    Type::Reference(t, _) => {
                        if self.data.def(*t).name().starts_with("__tuple<") {
                            true
                        } else if self.data.is_type_var_placeholder(*t)
                            && let Some(elems) = self.local_record_tuple_elems(context, &local)
                        {
                            record_elems = Some(elems);
                            true
                        } else {
                            false
                        }
                    }
                    Type::Tuple(elems) => crate::data::ref_tuple_is_record(elems),
                    _ => false,
                },
                _ => false,
            };
            if let Some(elems) = record_elems {
                let _ = self.data.tuple_def(&mut self.lexer, &elems);
            }
            if record_param {
                self.ref_linked_tuple_locals.insert((context, local));
            }
        }
    }

    fn local_record_tuple_elems(&self, context: u32, local: &str) -> Option<Vec<Type>> {
        let vars = &self.data.body(context).variables;
        let v = vars.var(crate::variables::VarName::written(local));
        if v == u16::MAX {
            return None;
        }
        match vars.tp(v).base() {
            Type::Tuple(elems) if crate::data::ref_tuple_is_record(elems) => Some(elems.clone()),
            _ => None,
        }
    }

    /// `@FR-F-Order` (@C168) — a tuple RETURN naming a type declared below its function gets
    /// the signature it gets with the type declared above.
    ///
    /// A heap-carrying tuple return is BOXED into `Reference(__tuple<…>)` and given a hidden
    /// `__retbuf`; `parse_function` decides that with [`Parser::boxed_tuple_return`], by asking
    /// whether a member carries a lifetime concern, and stores the return on pass 1 ONLY.  A
    /// member declared below is still `Unknown(stub)` there, carries no concern, and the
    /// return stays a bare tuple.  Every declaration is seen here, so the members are
    /// resolved and the same question is asked again.  The record it mints is laid out at
    /// once ([`crate::typedef::lay_out_late`]): pass 2 reads its store type while parsing
    /// the bodies, and a record minted after pass 1's `fill_all` has none (the `OpDatabase(…,
    /// 65535)` loft#944 measured when only the signature was promoted).  Runs before
    /// `reserve_late_return_buffers`, which gives the boxed return its `__retbuf` — the order
    /// `resolve_forward_generic_returns` keeps for a forward generic return, the same problem.
    /// A return with no adopted member is untouched, so a program without forward references
    /// compiles exactly as before.
    pub(super) fn promote_forward_tuple_returns(&mut self, adopted: &[(u32, Type)]) {
        if adopted.is_empty() {
            return;
        }
        for d in 0..self.data.definitions.len() as u32 {
            let generic = match self.data.def_type(d) {
                DefType::Function => false,
                DefType::Generic => true,
                _ => continue,
            };
            let ret = self.data.def(d).returned().clone();
            // A nullable tuple return stays as declared: `boxed_tuple_return` boxes the plain
            // tuple only, so `(…)?` is not promoted here either (a nullability question,
            // spelled — @FR-N-Shape).
            if ret.peel_optional().1 || !matches!(ret.base(), Type::Tuple(_)) {
                continue;
            }
            let mut resolved = ret;
            let mut named_late = false;
            for (stub, target) in adopted {
                if let Some(t) = Data::rewrite_type_opt(&resolved, *stub, target) {
                    resolved = t;
                    named_late = true;
                }
            }
            if !named_late || Data::type_has_unresolved(&resolved) {
                continue;
            }
            // A generic template whose return SHAPE depends on its type variable keeps the
            // bare tuple and each instance is boxed on its own (`tuple_return_rewrite`), the
            // decision `parse_function` makes; it still needs its members resolved, or every
            // instance would ask `tuple_def` about a stub.
            let promoted = if generic && self.return_shape_depends_on_type_var_of(d, &resolved) {
                resolved
            } else {
                self.boxed_tuple_return(resolved)
            };
            if let Type::Reference(t, _) = promoted.base() {
                crate::typedef::lay_out_late(&mut self.data, &mut self.database, *t);
            }
            self.data.definitions[d as usize].returned = promoted;
        }
    }

    /// `@FR-F-Order`, `@FR-T-Ref-Rep` — a `&(…)` PARAMETER naming a type declared below its
    /// function gets the record form it gets with the type declared above.
    ///
    /// [`Parser::ref_var_type`] links a `&(…)` with a heap member to the `__tuple<…>` RECORD,
    /// but cannot mint that record while a member is a stub, so on pass 1 the parameter kept
    /// the bare `RefVar(Tuple(…))`.  `resolve_adopted_stubs` has resolved the members by now;
    /// asking `ref_var_type` again gives the record form, and the parameter's attribute and
    /// its variable — the frame its callers push, and the slot its body reads — take it before
    /// pass 2 parses either.  The record is laid out at once, as for a return.
    pub(super) fn promote_forward_ref_tuple_params(&mut self, adopted: &[(u32, Type)]) {
        if adopted.is_empty() {
            return;
        }
        for d in 0..self.data.definitions.len() as u32 {
            if !matches!(self.data.def_type(d), crate::data::DefType::Function) {
                continue;
            }
            for a in 0..self.data.def(d).attributes().len() {
                let attr = &self.data.def(d).attributes()[a];
                let Type::RefVar(inner) = &attr.typedef else {
                    continue;
                };
                let Type::Tuple(elems) = &**inner else {
                    continue;
                };
                if !crate::data::ref_tuple_is_record(elems)
                    || elems.iter().any(Data::type_has_unresolved)
                {
                    continue;
                }
                let (name, kind, elems) = (attr.name.clone(), attr.name_kind(), elems.clone());
                let linked = self.ref_var_type(Type::Tuple(elems));
                let Type::RefVar(target) = &linked else {
                    continue;
                };
                let Type::Reference(t, _) = &**target else {
                    continue;
                };
                crate::typedef::lay_out_late(&mut self.data, &mut self.database, *t);
                self.data.definitions[d as usize].attributes[a].typedef = linked.clone();
                let vars = &mut self.data.bodies[d as usize].variables;
                let v = vars.var(crate::variables::VarName::new(&name, kind));
                if v != u16::MAX {
                    vars.set_type(v, linked);
                }
            }
        }
    }

    /// `@FR-F-Order`, `@FR-F-ParamValue` (@C198) — a VALUE-STRUCT parameter naming a struct
    /// declared below its function gets the shadow it gets with the struct declared above.
    ///
    /// `parse_function` gives a plain value-struct parameter its own `__tp_<name>` local on
    /// pass 1, so the body writes the callee's copy and never the caller's value; it cannot
    /// tell a value struct while the type is a stub, and pass 2 adds no shadow of its own.
    /// Every struct is declared by now, so the shadow pass 1 would have made is made here,
    /// with the flags it would have carried; pass 2 then binds the name to it and seeds it
    /// with the copy, as for any shadow (`promoted_text_args`).
    pub(super) fn promote_forward_value_params(&mut self) {
        if crate::env_once!(std::env::var_os("LOFT_NO_TUPLE_PARAM_COPY").is_some()) {
            return;
        }
        for d in 0..self.data.definitions.len() {
            if !matches!(self.data.definitions[d].def_type, DefType::Function) {
                continue;
            }
            // The DECLARED parameters only, as pass 1 had them: a local the return rewrite
            // has since made the hidden result buffer is an argument too, and keeps its name.
            // Only the parameters that want a shadow are collected, by number: this runs over
            // every definition, the stdlib's included, and nearly none qualifies.
            let def = &self.data.definitions[d];
            let def_body = &self.data.bodies[d];
            let vars = &def_body.variables;
            let count = vars.count();
            let wanting: Vec<u16> = def
                .attributes
                .iter()
                .filter(|a| !a.hidden)
                .filter_map(|a| {
                    let v = vars.var(crate::variables::VarName::new(&a.name, a.name_kind()));
                    (v != u16::MAX
                        && vars.is_argument(v)
                        && !vars.label(v).starts_with("__")
                        && !matches!(vars.tp(v).base(), Type::RefVar(_))
                        && self.is_value_param(vars.tp(v))
                        // `@FR-Op-Hook`: the `self` of a hook is the value it acts on, never a
                        // copy.
                        && !(a.name == "self" && crate::data::Data::is_hook_key(&def.name))
                        && !(0..count).any(|s| vars.promoted_from(s) == v))
                    .then_some(v)
                })
                .collect();
            for v in wanting {
                let vars = &self.data.bodies[d].variables;
                let (name, tp) = (vars.name(v).to_string(), vars.tp(v).clone());
                let (value_const, const_binding) =
                    (vars.is_value_const(v), vars.is_const_binding(v));
                let vars = &mut self.data.bodies[d].variables;
                let shadow = vars.add_temp_var(&format!("__tp_{name}"), &tp);
                vars.set_promoted_from(shadow, v);
                if value_const {
                    vars.set_value_const(shadow);
                }
                if const_binding {
                    vars.set_const_binding(shadow);
                }
                vars.defined(shadow);
            }
        }
    }

    /// What pass 2 owes the program, in one place — the signature work that can only be
    /// judged on the lowered IR, and so grows a definition's attribute list AFTER every
    /// call to it was lowered:
    ///
    /// @PLN104 P2 — the oracle pass flags every frame-local text return the interpreter would
    /// orphan (#568) into `force_tret` (default-on; opt out with `LOFT_NO_TRET_FIX`); P3 — the
    /// targeted promotion gives each flagged def a `__tret` retbuf IN PLACE on the pass-2 IR
    /// and patches only its direct callers to push the buffer.  The set is decided BEFORE the
    /// promotion, so every caller — forward- or backward-ref — gets the retbuf without an
    /// ABI-growth crash; post-H5, so the extra attrs never trip the pass1==pass2 contract.
    /// This replaced a whole-file re-parse ("third pass") whose non-idempotent re-lowering
    /// corrupted unrelated defs; touching only the promoted defs + their callers removes that
    /// collateral class by construction — `plans/104-tret-promotion/targeted-promotion-design.md`.
    ///
    /// Like [`between_passes`](Self::between_passes), every two-pass entry runs it: a
    /// definition promoted here in the running program and NOT in a shadow session's parse
    /// of the same file has one more parameter in the running program than the shadow
    /// believes, and a body generated from the shadow reads its buffer off the wrong slot
    /// (@PLN162 step 14 — the synthesised dispatcher, an owned text return, was promoted by
    /// `parse` and not by `parse_str`).  `force_tret` is cleared first: the set is narrowed
    /// to the promoted defs and never drained, and promoting a def twice would give it two
    /// buffers.
    pub(crate) fn after_pass2(&mut self) {
        // `@FR-F-Reach` — the `use` graph is whole now.
        self.check_qualifier_reach();
        self.advise_hidden_imports();
        // `@FR-Col-Group` — first: a version is a function as any other to all that follows.
        self.mint_group_versions();
        crate::typedef::fold_late_defaults(&self.data, &mut self.database);
        // Before the first question of who may call a function (`Data::callable_elsewhere`).
        self.data.note_copied_callees();
        // `@FR-F-Ends` — first: the recorded bodies are pass 2's, so a call's arguments and
        // its callee's parameters are read before any promotion renumbers them.
        crate::timeout::checkpoint_phase("parse/loop-walks");
        self.decide_loop_walks();
        crate::timeout::checkpoint_phase("parse/tret-promotion");
        self.force_tret.clear();
        self.report_tret_promotions(None);
        let mut promoted = crate::fxhash::FxHashSet::default();
        let mut round = 0;
        while !self.force_tret.is_empty() || !self.data.withheld_text.is_empty() {
            round += 1;
            // A function that answers a call to one just promoted now answers a text of its own
            // frame: its callers are asked again, until nothing gains a buffer (loft#3144).
            let callers = self.targeted_tret_promotion(round);
            promoted.extend(self.force_tret.drain());
            self.report_tret_promotions(Some(&callers));
        }
        self.force_tret = promoted;
        // `@FR-R-WorkBuffer` — after the text promotion, whose `a == v` renumbering settles
        // the argument order this reads, and before the store-text instances below clone
        // their function's final signature.
        crate::timeout::checkpoint_phase("parse/work-buffers");
        self.promote_work_buffers();
        // After the promotion: a store instance clones its function's FINAL signature, and a
        // call it retargets already carries any buffer the promotion added.
        crate::timeout::checkpoint_phase("parse/store-text-instances");
        self.mint_store_text_instances();
        // `@FR-I-Replace` — isolate walk and cursor sources replaced by `=` (inline, via `&` or
        // holder callees declared above or below, or via `CallRef`).
        crate::timeout::checkpoint_phase("parse/replace-walk-sources");
        self.isolate_replaced_walk_sources();
        self.report_chain_callback_writes();
        // `@FR-R-GenInline`, the vector clause — after a replaced source has its copy and
        // before the walks are decided, so the generator's walk is judged with the body of
        // the loop it now stands in.
        crate::gen_inline::rewrite_program_early(&mut self.data);
        // `@FR-R-CursorPlain` — a cursor that stays one notes its position and its removal
        // only for a receiver whose type keeps them.
        crate::cursor_plain::rewrite_program(&mut self.data);
        // `@FR-I-Position`, `@FR-R-WalkPlain` — refuse visible vector reorders under an active
        // walk and register only vector/slice walks that an element move, `CallRef`, or `yield`
        // can reach.
        crate::timeout::checkpoint_phase("parse/moved-vector-walks");
        self.register_moved_vector_walks();
        self.report_return_drift();
    }

    /// `LOFT_RETURN_DRIFT=1` — each function whose return dependencies differ between pass 1 and
    /// pass 2, one line on stderr:
    /// `return-drift <name> <file>:<line> pass1=[…] pass2=[…] harmful|late|benign`.  HARMFUL is pass 1
    /// recording a borrow of a VISIBLE parameter that pass 2 dropped: a caller pass 2 reads
    /// BEFORE the callee's own pass-2 body (a callee declared below it) still types the call
    /// with pass 1's borrow, reads its owned result as a view, and never frees it (loft#2660's
    /// class; `@FR-O-Borrow-Final` keeps no list across the passes, and settling the return
    /// itself is @PLN233's).  LATE is pass 2 adding a borrow of a visible parameter: such a
    /// caller takes a view of its own record for a fresh one, and frees it (loft#3582).
    fn report_return_drift(&mut self) {
        if self.pass1_returns.is_empty() {
            return;
        }
        let snapshot = std::mem::take(&mut self.pass1_returns);
        for (d, before) in snapshot.iter().enumerate() {
            let d = d as u32;
            if d >= self.data.definitions() || !matches!(self.data.def_type(d), DefType::Function) {
                continue;
            }
            let after = self.data.def(d).returned().depend();
            if *before == after {
                continue;
            }
            let attrs = self.data.attributes(d);
            let harmful = before.iter().any(|&j| {
                (j as usize) < attrs
                    && !self.data.attr_label(d, j as usize).starts_with("__")
                    && !after.contains(&j)
            });
            let late = after.iter().any(|&j| {
                (j as usize) < attrs
                    && !self.data.attr_label(d, j as usize).starts_with("__")
                    && !before.contains(&j)
            });
            let def = self.data.def(d);
            eprintln!(
                "return-drift\t{}\t{}:{}\tpass1={:?}\tpass2={:?}\t{}",
                def.original_name(),
                def.position.file,
                def.position.line,
                before,
                after,
                match (harmful, late) {
                    (true, _) => "harmful",
                    (_, true) => "late",
                    _ => "benign",
                }
            );
        }
    }

    /// What pass 1 owes pass 2, in one place: every declaration has been seen, so the
    /// signatures pass 2 will call through are completed here — a par worker's tuple return
    /// boxed, a forward-referenced stub adopted and the tuple returns it held back judged, a
    /// bound-method stub's hidden parameters re-derived (@PLN125), a late text tail's buffer
    /// promoted to a hidden parameter, and a heap return's `__retbuf` reserved.  Every
    /// two-pass entry runs it — `parse`, `parse_source`, `parse_virtual` AND `parse_snippet` —
    /// because the ATTRIBUTE LIST of a definition is the frame its callers push, and two
    /// parses of one program that disagree on it disagree on every call between them.
    /// Measured (@PLN162 step 14): the live-reload shadow session loaded the program through
    /// `parse_source`, which ran three of these six, so a text-returning definition had one
    /// hidden buffer there and two in the running program; a body generated from the shadow
    /// and called from the running program's sites read its return buffer off the wrong slot
    /// and faulted at the first `OpAppendText`.
    /// loft#2763, `@FR-L-Escape` — record each capturing lambda pass 1 met in a literal of a
    /// type declared further down on the field it was written into, as `set_field` records one
    /// for a type already declared: the field's split layout (`typedef::fill_database`) and the
    /// union of several lambdas' records (`unite_field_closure_records`) read it.
    fn record_deferred_lambda_fields(&mut self) {
        for (d_nr, field, lambda) in std::mem::take(&mut self.deferred_lambda_fields) {
            if !matches!(
                self.data.def_type(d_nr),
                DefType::Struct | DefType::EnumValue
            ) {
                continue;
            }
            let f_nr = self.data.attr(d_nr, &field);
            if f_nr == usize::MAX
                || !matches!(self.data.attr_type(d_nr, f_nr).base(), Type::Function(..))
            {
                continue;
            }
            let prev = self.data.def(d_nr).attributes()[f_nr].assigned_lambda_d_nr;
            if prev == u32::MAX {
                self.data.definitions[d_nr as usize].attributes[f_nr].assigned_lambda_d_nr = lambda;
            } else if prev != lambda {
                self.unite_field_closure_records(prev, lambda);
            }
        }
    }

    /// @PLN249 — every placed file's declaration values read again now that the program has
    /// a type for each (`headers::read_values_again`).
    #[cfg_attr(
        not(feature = "mmap"),
        expect(
            clippy::unused_self,
            reason = "without `mmap` no file is placed from its header, so there is nothing to read again"
        )
    )]
    fn read_placed_values_again(&mut self) {
        #[cfg(feature = "mmap")]
        for p in std::mem::take(&mut self.placed_headers) {
            if let Err(why) = crate::headers::read_values_again(&mut self.data, &self.database, &p)
            {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "Could not place a library from its header: {why}"
                );
            }
        }
    }

    pub(super) fn between_passes(&mut self) {
        crate::timeout::checkpoint_phase("parse/between-passes");
        self.close_late_borrows();
        // `@FR-Op-Const` (@C205) — every operand type is known now: an operator's read-only
        // operands are `const` in its signature before any call to it is checked.
        self.data.mark_const_operands();
        // @FR-L-Escape (loft#2749) — the layout pass 1 deferred, now that every file's
        // assignments into a fn field are recorded (`Parser::lay_out_types`).
        if self.data.per_file {
            self.settle_field_fills();
        } else {
            self.record_deferred_lambda_fields();
            self.share_variant_closures();
        }
        self.add_field_exit_slots();
        if let Some(start) = self.deferred_layout_from.take() {
            self.lay_out_types(start);
        }
        self.read_placed_values_again();
        self.close_cursor_breaks();
        self.promote_par_worker_tuple_returns();
        // loft#944 — every declaration has now been seen, so a forward reference the parser
        // left as a stub has been adopted.  Point the stored `Type::Unknown(stub)` values at
        // the real type, then promote the tuple RETURNS that could not be judged while a
        // member was unresolved — both before `reserve_late_return_buffers` below, so a
        // newly-heap return gets its `__retbuf` in the same breath.
        self.resolve_forward_generic_returns(true);
        self.forward_generic_returns.clear();
        self.forward_generic_fields.clear();
        let adopted = self.data.resolve_adopted_stubs(&mut self.lexer);
        for d in 0..self.data.definitions.len() {
            let def = &self.data.definitions[d];
            if def.synthetic == Some("enum_dispatcher")
                && def.returned_ref
                && !matches!(def.returned.base(), Type::Tuple(_))
            {
                let p_attr = if def.returned_ref_param == u16::MAX {
                    0
                } else {
                    def.returned_ref_param
                };
                let updated = def
                    .returned
                    .clone()
                    .rewrap_deps(&crate::data::Deps::attrs(vec![p_attr]));
                self.data.definitions[d].returned = updated;
            }
        }
        self.settle_named_defaults();
        self.declare_tagged_place_returns();
        self.promote_forward_tuple_returns(&adopted);
        self.promote_forward_ref_tuple_params(&adopted);
        self.promote_forward_value_params();
        self.record_forward_ref_tuple_links();
        // @PLN125 — the same class, one step earlier in the chain: a bound-method stub's
        // hidden parameters are decided from the INTERFACE method's return type, which on
        // pass 1 can still be an unresolved forward reference.  Re-derive here, before the
        // buffers below and before the H5 snapshot.
        self.refresh_bound_method_stubs();
        self.promote_late_text_buffers();
        self.unrename_block_locals();
        self.resolve_late_lambda_returns();
        self.reserve_late_return_buffers();
        self.settle_list_returns();
        self.settle_circle_returns();
        // `settle_circle_returns` is the last step here that changes what a return borrows (the two
        // below widen locals and report), so this is what the final walk reads.
        self.data.note_swept_borrows();
        self.widen_late_call_joins();
        self.refuse_variant_mentions();
        // Last: every definition pass 1 parsed now exists, and those numbered from here on
        // first exist on pass 2 (`text_return`'s pass-2 promotion gate reads it).
        self.pass1_defs = self.data.definitions.len() as u32;
        if crate::keys::return_drift_enabled() {
            self.pass1_returns = (0..self.pass1_defs)
                .map(|d| self.data.def(d).returned().depend())
                .collect();
        }
    }

    /// `@FR-N-Join` — an inferred local is the join of every value bound to it, optional iff
    /// one is.  A bind from a callee declared further down had no type on pass 1, so a `τ?`
    /// answer left the local dense there, and pass 2 read the uses before that bind against
    /// the dense type: `return r.n` warned only when the callee was declared above (loft#2478).
    /// Every signature is known here, so the local is widened before pass 2 reads it.
    pub(super) fn widen_late_call_joins(&mut self) {
        for (f, v, callee, line) in std::mem::take(&mut self.late_call_joins) {
            let callee = self.data.def_nr(&callee);
            if callee == u32::MAX {
                continue;
            }
            let Type::Optional(inner) = self.data.def(callee).returned().clone() else {
                continue;
            };
            let vars = &mut self.data.bodies[f as usize].variables;
            if !vars.exists(v) || vars.is_declared(v) {
                continue;
            }
            // The arm `change_var_type` widens with on a bind (@FR-N-Join's nullable half), and
            // nothing wider: a link (`RefVar` — a text local's pass-1 `&text`) keeps its own
            // peel, and the callee's `τ` must be the local's own, so `o_t = fwd() -> text?`
            // over a `&text` local stays for pass 2 to join (attic 918).
            let cur = vars.tp(v).clone();
            if matches!(cur, Type::Optional(_) | Type::Null | Type::RefVar(_))
                || cur.is_unknown()
                || !inner.is_equal(&cur)
            {
                continue;
            }
            let wider = matches!((&cur, &*inner), (Type::Integer(c), Type::Integer(n))
                if n.byte_width(true) > c.byte_width(true));
            vars.set_type(
                v,
                Type::optional(if wider { (*inner).clone() } else { cur }),
            );
            vars.note_nullable_line(v, line);
        }
    }

    /// @PLN165 D7 — a return type naming a generic struct declared below was a stub on pass
    /// 1 (`note_forward_return`).  Every declaration is seen now: the return becomes the
    /// instance its arguments name, laid out here, before `reserve_late_return_buffers` gives
    /// the record return the `__retbuf` its callers push on pass 2.  The end of the header sweep
    /// runs it without the layouts (`lay_out` false), so that a body reading a call sees its type.
    pub(super) fn resolve_forward_generic_returns(&mut self, lay_out: bool) {
        self.resolve_forward_generic_fields();
        let mut known: Vec<(u32, u32, Type)> = Vec::new();
        for (f, stub, mut args) in self.forward_generic_returns.clone() {
            Self::settle_forward_args(&known, f, &mut args);
            let Some(target) = self.forward_instance(stub, &args, lay_out) else {
                continue;
            };
            self.settle_forward_return(f, stub, &target);
            known.push((f, stub, target));
        }
    }

    /// The arguments of a forward reference in the signature or type `of` may name another one
    /// (`Box<Pair<T>>`), read before it: what that one turned out to be takes its place.
    fn settle_forward_args(known: &[(u32, u32, Type)], of: u32, args: &mut [Type]) {
        for (_, stub, target) in known.iter().filter(|(d, _, _)| *d == of) {
            for arg in &mut *args {
                if let Some(t) = Data::rewrite_type_opt(arg, *stub, target) {
                    *arg = t;
                }
            }
        }
    }

    /// The instance the forward reference `stub` names at `args`, now that its struct is
    /// declared.
    fn forward_instance(&mut self, stub: u32, args: &[Type], lay_out: bool) -> Option<Type> {
        if self.data.def_type(stub) != DefType::TypeTemplate
            || args.iter().any(|a| self.data.names_unresolved(a))
        {
            return None;
        }
        let inst = self.data.instance_def(&mut self.lexer, stub, args);
        if inst == u32::MAX {
            return None;
        }
        if lay_out {
            crate::typedef::lay_out_late(&mut self.data, &mut self.database, inst);
            crate::typedef::lay_out_late_enum(&mut self.data, &mut self.database, inst);
        }
        // An enum instance is spelled as its enum is (@PLN165 D8), as a type position
        // spells it: named as a record, the body's variant was refused against it
        // (loft#2547, `fn mk() -> B<integer> { Bc { .. } }` above `enum B<T>`).
        Some(match self.data.def(inst).returned().base() {
            Type::Enum(e, mixed, _) => Type::Enum(*e, *mixed, crate::data::Deps::none()),
            _ => Type::Reference(inst, crate::data::Deps::none()),
        })
    }

    /// A field whose type named a generic struct declared below is of the instance it names, in
    /// every instance of its own type too, and so is what its default's function answers.
    fn resolve_forward_generic_fields(&mut self) {
        let mut known: Vec<(u32, u32, Type)> = Vec::new();
        for (d, a_name, stub, mut args) in self.forward_generic_fields.clone() {
            Self::settle_forward_args(&known, d, &mut args);
            let Some(target) = self.forward_instance(stub, &args, false) else {
                continue;
            };
            known.push((d, stub, target.clone()));
            let a = self.data.attr(d, &a_name);
            if a == usize::MAX {
                continue;
            }
            if let Some(t) = Data::rewrite_type_opt(&self.data.attr_type(d, a), stub, &target) {
                self.data.definitions[d as usize].attributes[a].typedef = t;
            }
            let made = format!("n_{}", self.field_default_fn_name(d, &a_name));
            let f = self.data.made_nr(&made);
            if f != u32::MAX {
                self.settle_forward_return(f, stub, &target);
            }
            let template = if self.data.def_type(d) == DefType::EnumValue {
                self.data.def(d).parent
            } else {
                d
            };
            if template != u32::MAX && self.data.def_type(template) == DefType::TypeTemplate {
                self.data.refresh_instances(&mut self.lexer, template);
            }
        }
    }

    /// Function `f` answers `target` where its signature named the stub.
    fn settle_forward_return(&mut self, f: u32, stub: u32, target: &Type) {
        let ret = self.data.def(f).returned().clone();
        if let Some(t) = Data::rewrite_type_opt(&ret, stub, target) {
            self.data.definitions[f as usize].returned = t;
        }
        // The buffer the signature reserved for that return is the same type: a caller makes
        // the store it hands in by it.
        let buf = self.data.attr(f, "__retbuf");
        if buf != usize::MAX
            && let Some(t) = Data::rewrite_type_opt(&self.data.attr_type(f, buf), stub, target)
        {
            self.data.definitions[f as usize].attributes[buf].typedef = t;
        }
    }

    pub(super) fn promote_par_worker_tuple_returns(&mut self) {
        let mut workers: Vec<u32> = self.par_worker_defs.iter().copied().collect();
        workers.sort_unstable(); // deterministic `__tuple<…>` def order across runs
        for d in workers {
            if d as usize >= self.data.definitions.len() {
                continue;
            }
            let Type::Tuple(elems) = self.data.def(d).returned().clone() else {
                continue;
            };
            // Mirror `parse_function`'s size-driven arm exactly; the lifetime-bearing
            // arm already promoted at signature time whether or not this is a worker.
            if u32::from(crate::variables::size(
                &Type::Tuple(elems.clone()),
                &crate::data::Context::Argument,
            )) <= 8
                || elems.iter().any(|e| matches!(e, Type::Function(..)))
            {
                continue;
            }
            let synthetic_d_nr = self.data.tuple_def(&mut self.lexer, &elems);
            // Assigned directly, not via `set_returned` — that one asserts the slot is
            // still UNKNOWN (it guards the signature-time write), and pass 1 has
            // already filled it with the bare tuple this promotion replaces.
            self.data.definitions[d as usize].returned =
                Type::Reference(synthetic_d_nr, crate::data::Deps::none());
        }
    }

    /// @PLN125 — re-derive every bound-method stub's signature now that all types resolve.
    ///
    /// A stub stands in for the concrete method `re_resolve_call` will substitute, so its
    /// ABI has to equal that method's ABI. The hidden parameters in that ABI are decided
    /// from the interface method's RETURN TYPE, and on pass 1 that type can still be an
    /// unresolved forward reference — an interface method returning a struct declared later
    /// in the file reads as `Unknown` there, so the `__retbuf` arm never fired. The
    /// monomorph then gained a `__ref_N` to match the concrete method's arity, with no
    /// scope and no initialiser, and codegen met a variable that never got a stack slot:
    /// *"Incorrect var `__ref_2[65535]`"*, an internal compiler error on both backends.
    ///
    /// The cure is the one #675 already found for the same question asked of a function's
    /// own return: ask it HERE, between the passes, where every type IS resolved — never in
    /// pass 2, which would grow an attribute after pass 1 counted them and break the H5
    /// two-pass contract. Idempotent wherever the two passes already agreed, which is what
    /// keeps `bytecode-comparisons/bound-stubs-corpus.loft` byte-identical.
    pub(super) fn refresh_bound_method_stubs(&mut self) {
        // `@FR-G-Iface` — wire forward-declared superinterfaces recorded on pass 1 before
        // refreshing and minting any inherited bound-method stubs for type-variable holders.
        let iface_supers: Vec<(u32, Vec<String>)> = self
            .iface_super_names
            .iter()
            .map(|(&i, names)| (i, names.iter().map(|(n, _)| n.clone()).collect()))
            .collect();
        for (iface_nr, names) in iface_supers {
            let mut resolved = Vec::new();
            for b in names {
                let b_nr = self.data.def_nr_seen_by(iface_nr, &b);
                if b_nr != u32::MAX
                    && matches!(self.data.def_type(b_nr), DefType::Interface)
                    && b_nr != iface_nr
                    && !self.data.interface_extends(b_nr, iface_nr)
                    && !resolved.contains(&b_nr)
                {
                    resolved.push(b_nr);
                }
            }
            self.data.definitions[iface_nr as usize].bounds = resolved;
        }
        let assoc_bounds: Vec<(u32, Vec<String>)> = self
            .assoc_bound_names
            .iter()
            .map(|(&a, names)| (a, names.clone()))
            .collect();
        for (a_nr, names) in assoc_bounds {
            let mut resolved = Vec::new();
            for b in names {
                let b_nr = self.data.def_nr_seen_by(a_nr, &b);
                if b_nr != u32::MAX
                    && matches!(self.data.def_type(b_nr), DefType::Interface)
                    && !resolved.contains(&b_nr)
                {
                    resolved.push(b_nr);
                }
            }
            self.data.definitions[a_nr as usize].bounds = resolved;
        }
        let holders: Vec<(u32, Vec<u32>)> = (0..self.data.definitions.len() as u32)
            .filter(|&d| {
                self.data.def(d).bound_holder
                    && !self.data.definitions[d as usize].bounds.is_empty()
            })
            .map(|d| (d, self.data.definitions[d as usize].bounds.clone()))
            .collect();
        for (holder_nr, bounds) in holders {
            // (A stub belongs to the file of its holder: pass 2 looks for it there.)
            let home = self.data.def(holder_nr).source;
            let here = std::mem::replace(&mut self.data.source, home);
            self.create_bound_method_stubs(holder_nr, &bounds);
            self.data.source = here;
        }
        for (stub_nr, child_nr, holder_nr) in std::mem::take(&mut self.bound_method_stubs) {
            self.set_bound_stub_signature(stub_nr, child_nr, holder_nr);
        }
    }

    /// loft#918 — give a text-returning function the hidden work buffer its returned
    /// local needs, for the locals whose type pass 1 could not know.
    ///
    /// `text_return` promotes a returned text local into a hidden `&text` out-param, and
    /// it decides that from the local's TYPE.  A local bound to a call declared lower in
    /// the file has no type in pass 1 — the callee is not registered yet — so the
    /// promotion happened on pass 2 alone: the signature grew one argument after pass 2
    /// had already lowered calls against the old one.  With the caller below the callee
    /// that is "only" the H5 divergence; with the caller above it, the call really does
    /// pass one argument too few.
    ///
    /// Here, between the passes, every declaration exists, so the same promotion lands
    /// before any caller is lowered — and pass 2 finds the attribute already there and
    /// takes `classify_text_dep`'s `Attr` branch, which is exactly the state a pass-1
    /// promotion leaves behind.  `reserve_late_return_buffers` settles the heap return
    /// buffer (#675) in this slot for the same reason.
    pub(super) fn promote_late_text_buffers(&mut self) {
        let buf_tp = Type::RefVar(Box::new(Type::Text(crate::data::Deps::none())));
        for (d, v) in std::mem::take(&mut self.late_text_tails) {
            let def = self.data.def(d);
            let def_body = self.data.body(d);
            if !matches!(self.data.def_type(d), DefType::Function)
                || *def_body.code() == Value::Null
                || def.returned_ref
                || def.is_operator()
                || !def.rust().is_empty()
                || !def.native().is_empty()
                || def.label().starts_with("n___lambda_")
            {
                continue;
            }
            // The declared return had to stay text for the promotion to apply, and the
            // local had to stay a local: a name that resolved to a parameter, or one an
            // earlier candidate already promoted, is served by its own attribute.
            if !matches!(def.returned().base(), Type::Text(_)) {
                continue;
            }
            let vars = def_body.variables();
            if !vars.exists(v) || vars.is_argument(v) {
                continue;
            }
            let name = vars.name(v).to_string();
            let name_made = vars.made(v);
            if def.attr_names.contains_key(&name) {
                continue;
            }
            let a = self
                .data
                .add_attribute(&mut self.lexer, d, &name, buf_tp.clone());
            self.data.definitions[d as usize].attributes[a].hidden = true;
            self.data.definitions[d as usize].attributes[a].name_made = name_made;
            let f = &mut self.data.bodies[d as usize].variables;
            f.mark_nullable_text_buffer(v);
            f.set_type(v, buf_tp.clone());
            f.become_argument(v);
            f.mark_used(v);
        }
    }

    pub(super) fn resolve_late_lambda_returns(&mut self) {
        for (lambda_d, callee, set_param0) in std::mem::take(&mut self.late_lambda_returns) {
            let callee_d = self.data.def_nr(&callee);
            if callee_d == u32::MAX || (lambda_d as usize) >= self.data.definitions.len() {
                continue;
            }
            let raw = self
                .data
                .def(callee_d)
                .returned()
                .unrewritten()
                .without_deps();
            if raw.is_unknown() || matches!(raw.base(), Type::Void | Type::Never) {
                continue;
            }
            if set_param0
                && !self.data.definitions[lambda_d as usize]
                    .attributes
                    .is_empty()
                && self.data.definitions[lambda_d as usize].attributes[0]
                    .typedef
                    .is_unknown()
            {
                self.data.definitions[lambda_d as usize].attributes[0].typedef = raw.clone();
            }
            if matches!(self.data.def(lambda_d).returned().base(), Type::Void) {
                let boxed = self.boxed_tuple_return(raw);
                self.data.definitions[lambda_d as usize].returned = boxed;
                self.adopted_ret_defs.insert(lambda_d);
            }
        }
    }

    /// `@FR-I-Break` — the inferred half of `c#break`: a function that hands its cursor
    /// parameter `c` on to a function that breaks it, outside any loop of its own over `c`,
    /// breaks it too, and takes its own hidden `__brk_<c>` — closed to a fixpoint over pass 1's
    /// edges, now that every body has been read once, so declaration order does not matter
    /// (`(F-Order)`).  A `pub` function or a lambda takes none: pass 2 refuses the call there.
    pub(super) fn close_cursor_breaks(&mut self) {
        let edges = std::mem::take(&mut self.cursor_param_edges);
        let breaks = |data: &Data, d: u32, param: &str| {
            data.attr(d, &format!("__brk_{param}")) != usize::MAX
        };
        loop {
            let mut grown = false;
            for (caller, param, callee_name, j) in &edges {
                let callee = self.data.def_nr_seen_by(*caller, callee_name);
                if callee == u32::MAX || *j >= self.data.attributes(callee) {
                    continue;
                }
                let callee_param = self.data.attr_name(callee, *j);
                if !breaks(&self.data, callee, &callee_param) || breaks(&self.data, *caller, param)
                {
                    continue;
                }
                let def = self.data.def(*caller);
                if def.pub_visible || def.label().starts_with("n___lambda_") {
                    continue;
                }
                let flag_name = format!("__brk_{param}");
                let flag_tp = Type::RefVar(Box::new(Type::Boolean));
                let a =
                    self.data
                        .add_attribute(&mut self.lexer, *caller, &flag_name, flag_tp.clone());
                self.data.definitions[*caller as usize].attributes[a].hidden = true;
                self.data.definitions[*caller as usize].attributes[a].name_made = true;
                let f = &mut self.data.bodies[*caller as usize].variables;
                let v = f.add_temp_var(&flag_name, &flag_tp);
                if v != u16::MAX {
                    f.become_argument(v);
                    f.mark_used(v);
                }
                grown = true;
            }
            if !grown {
                break;
            }
        }
        for (value, call) in std::mem::take(&mut self.may_leave) {
            let callee = self.data.def_nr_seen_by(value.0, &call.callee);
            if callee != u32::MAX
                && call.arg < self.data.attributes(callee)
                && breaks(&self.data, callee, &self.data.attr_name(callee, call.arg))
            {
                *self.left_values.entry(value).or_default() |= call.stands;
            }
        }
    }

    pub(super) fn reserve_late_return_buffers(&mut self) {
        for d in 0..self.data.definitions.len() as u32 {
            let def = self.data.def(d);
            let def_body = self.data.body(d);
            let is_promotable_generic = self.data.def_type(d) == DefType::Generic
                && !self.return_shape_depends_on_type_var_of(d, def.returned());
            if (!matches!(self.data.def_type(d), DefType::Function) && !is_promotable_generic)
                || *def_body.code() == Value::Null
                || def.returned_ref
                || def.is_operator()
                || !def.rust().is_empty()
                || !def.native().is_empty()
            {
                continue;
            }
            // loft#945 — a LAMBDA is included when, and only when, its return type was read
            // off its own body (`Parser::adopted_ret_defs`).  That is the case nothing could
            // reserve for at signature time, and without a buffer pass 2's `ref_return` GREW
            // the attribute instead of renaming onto it, so `xs.map(|x| { [x, x + 1] })` died
            // on the H5 two-pass contract.
            //
            // A lambda that DECLARED its return (`fn(i: integer) -> S { … }`) keeps the old
            // skip, and the narrowness is load-bearing rather than conservative: the
            // signature-time path already served it, and a second buffer is one store leaked
            // per closure — `717-closure-struct-return.loft` caught exactly that.
            //
            // loft#1177 / loft#1178 — a DECLARED `-> vector<…>` is included too, and the
            // sentence above needed correcting to say so: the signature-time path does not
            // serve a lambda at all (it excludes them by name, *"separate parse path, no
            // earlier callers"*), so *"already served"* was only ever true of the returns
            // that need no buffer.  A struct and a record-enum are those — a declared
            // `-> P` lambda carries no hidden attribute and answers correctly — while a
            // VECTOR is delivered through a backing store the caller supplies, so pass 2
            // GREW `__vdb_1` and `fn(v: integer) -> vector<integer> { [v] }` aborted the
            // compiler on the H5 contract.  `Vector` because that is the former measured to
            // grow one; a second buffer on the others is the leak per closure that
            // `717-closure-struct-return.loft` pins.
            //
            // Every declared-collection LAMBDA is reserved for, and the two things that
            // stopped that from shipping are closed: `State::fn_return` releases the buffer a
            // callee did not hand back (loft#1179) and the native dispatch now asks the same
            // question of the value that came back, so a reservation nobody fills costs
            // nothing on either backend.  Predicting which bodies fill it cannot work — the
            // pass-1 tail of `{ xs = [1, 2]; xs.map(…) }` is `Var(xs)`, the exact spelling of
            // the bodies that need no buffer, and pass 2 lowers the `map` into a fresh store
            // (loft#1178).  The two passes are not looking at the same tail.
            //
            // A CAPTURE tail was carved out here as *"a fact rather than a prediction"*, and it
            // is neither: it is the same pass-1 read this sweep exists to stop trusting.  Pass 1
            // does not desugar a comprehension, so `{ cap.v.map(…) }` leaves the very tail
            // `{ cap.xs }` leaves — a projection off the capture — while pass 2 lowers it into a
            // fresh store and grows the attribute.  Reserving for the capture tail as well costs
            // nothing: `classify_ret_promotion` still answers `SkipCaptured` for a body that
            // really does hand back the capture, so the buffer stays unfilled and out of the
            // return deps, which is what lets `State::fn_return` (loft#1179) and the native
            // dispatch's same value-question release it.  loft#1182's guard measures that.
            let delivers_a_collection =
                matches!(def.returned().ret_promo_base(), Type::Vector(_, _));
            // loft#1188 — a declared `-> S` / record-enum lambda is reserved for too, and for
            // the reason #675 gave: what pass 1 can classify is not a property of the
            // SPELLING but of what was RESOLVED when it read the body.  `fn(v: integer) -> P
            // { q.p }` reserves nothing while `Q.p` is a forward reference — pass 1 types the
            // tail `Unknown`, so the #306 view materialisation never fires — and pass 2, which
            // has the resolved field, mints `__ref_1` and grows the arity.  Declaration order
            // is free in loft, so the two orderings have to compile the same; and the type is
            // resolved HERE, between the passes, which is the whole reason this sweep exists.
            //
            // A record tail rooted in a CAPTURE is included, where the collection one above is
            // not, and the difference is a fact about the two legs rather than an omission: a
            // `-> S` return DELIVERS a copy (#306 materialises the view into the buffer), while
            // `-> vector<…> { q.xs }` hands back the capture's own store and has nothing to
            // place (loft#1182, `formal/closures-history.md` D-clo-14).
            //
            // A lambda pass 1 already served carries a hidden heap attribute and is skipped by
            // the guard below, so this cannot mint a second buffer.
            let delivers_a_record = matches!(
                def.returned().ret_promo_base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            );
            if def.label().starts_with("n___lambda_")
                && !self.adopted_ret_defs.contains(&d)
                && !delivers_a_collection
                && !delivers_a_record
            {
                continue;
            }
            // Through `ret_promo_base`, which is the same read the two `delivers_a_*`
            // questions above are asked with.  Asking this one on the RAW type made the
            // sweep contradict itself on a nullable collection: `-> vector<τ>?` answered
            // "delivers a collection" and was then rejected here, so no buffer was
            // reserved — while the peel had already admitted it to the promotion pass,
            // which then GREW the attribute in pass 2 and aborted the compiler on the H5
            // two-pass contract.  One question, one spelling.
            //
            // The buffer's own type is the BASE, matching the signature-time reservation
            // in `definitions.rs`: the buffer is storage, and storage is never absent —
            // the `?` belongs to the RETURN, which is a value the caller reads.
            let ret = def.returned().ret_promo_base().clone();
            // The signature's own question (`Type::takes_ret_buffer`): a record takes none.
            if !def.returned().takes_ret_buffer() {
                continue;
            }
            // Already served — either the signature-time reservation fired, or pass 1
            // promoted a local into the buffer and renamed the attribute to it.
            if def.attributes().iter().any(|a| {
                a.hidden
                    && matches!(
                        a.typedef,
                        Type::Reference(_, _) | Type::Vector(_, _) | Type::Enum(_, true, _)
                    )
            }) {
                continue;
            }
            // A first pass that calls a parameter's default gives it no buffer, for there is none
            // yet.  Its file's header says so, or a caller that places the file numbers the
            // buffer's variable elsewhere than one that reads it (`add_defaults_to`).
            if self.data.def(d).label().contains("___dflt_") {
                let n = u16::try_from(self.data.attributes(d)).unwrap_or(u16::MAX);
                self.data.declared_attrs.insert(d, n);
            }
            let a = self
                .data
                .add_attribute(&mut self.lexer, d, "__retbuf", ret.clone());
            self.data.definitions[d as usize].attributes[a].hidden = true;
            self.data.definitions[d as usize].attributes[a].name_made = true;
            let f = &mut self.data.bodies[d as usize].variables;
            let v = f.add_temp_var("__retbuf", &ret);
            if v != u16::MAX {
                f.become_argument(v);
                f.mark_used(v);
            }
        }
    }

    pub(super) fn assert_pass2_def_attr_stable(&self, pass1_attr_counts: &[usize]) {
        // Pass-2 def GROWTH has exactly one legal form (the fuzzer's F1 catch):
        // the reduce/map/filter builtin family desugars on pass 2 only — pass 1
        // early-returns the result type because unresolved lambda/forward types
        // make the full desugar impossible there — and the desugar machinery
        // lazily mints synthetic vector wrapper defs (`vector<T>` +
        // `main_vector<T>`, `Data::vector_def`) that pass 1 never reached.  For
        // `map` the OUTPUT element wrapper is unknowable in pass 1 (the lambda's
        // return type), so symmetric pass-1 minting is structurally impossible.
        // These mints are name-keyed, idempotent APPENDS: every pass-1 def
        // number is untouched, so the numbering contract H5 protects holds.
        // Anything else appearing only in pass 2 is a real cross-pass bug.
        // The second legal append: a GENERIC INSTANTIATION.  Instantiation is
        // pass-2-only BY DESIGN (`parse_call`: pass 1 only predicts the return
        // type — instantiating there would capture the template's still-being-
        // built body IR), so the monomorphised `t_<LEN><Type>_<fn>` def first
        // exists in pass 2.  Recognized precisely: the mangled tail must name
        // an existing `n_<fn>` template of `DefType::Generic`.
        for d in pass1_attr_counts.len()..self.data.definitions.len() {
            let name = self.data.def(d as u32).name();
            let dt = self.data.def_type(d as u32);
            let lazy_wrapper = (matches!(dt, DefType::Vector) && name.starts_with("vector<"))
                || (matches!(dt, DefType::Struct) && name.starts_with("main_vector<"));
            let lazy_instantiation =
                matches!(dt, DefType::Function) && self.h5_names_a_generic_template(name);
            // loft#763 — the third legal append: a parametric BOUND STUB. A generic's
            // body calling a bound method (`d.db_exec(…)`) mints `t_<LEN><T>_<m>` for
            // the TYPE VARIABLE rather than for a concrete type, and like an
            // instantiation that is pass-2-only by design — pass 1 only predicts.
            let lazy_bound_stub =
                matches!(dt, DefType::Function) && self.h5_names_a_bound_stub(name);
            // loft#944 — the fourth legal append: a synthetic TUPLE struct whose member was
            // a forward reference.  `tuple_def` derives both the def NAME and the frozen
            // element layout from the members' spellings, so it refuses to mint one while a
            // member is still `Type::Unknown` — an unresolved member spells `"unknown"` and
            // sizes as ZERO WIDTH, and the early-return on the name lookup means neither is
            // ever revisited.  That makes the mint pass-2-only for exactly the same reason
            // `map`'s output wrapper is: the input the name is derived from does not exist
            // in pass 1.  Same append shape too — name-keyed, idempotent, at the end, so
            // every pass-1 def number is untouched and the numbering contract H5 protects
            // holds.
            let lazy_tuple = matches!(dt, DefType::Struct) && name.starts_with("__tuple<");
            // @PLN162 — the fifth legal append: a synthesised DYNAMIC DISPATCHER
            // (`parser::dispatch::dynamic_dispatcher`).  Pass-2-only by design for the
            // reason an instantiation is: the overload set it enumerates is complete only
            // after pass 1, so pass 1 keeps the static selection and never emits it.  The
            // same append shape too — name-keyed, idempotent, at the end.
            let lazy_dispatcher = matches!(dt, DefType::Function)
                && self.data.def(d as u32).synthetic() == Some("dynamic_dispatcher");
            // The sixth: a template LAMBDA's instance and its closure record, minted with the
            // instance that owns them — pass-2-only for the reason an instantiation is.
            let lazy_lambda_instance = matches!(
                self.data.def(d as u32).synthetic(),
                Some("lambda_instance" | "closure_instance")
            );
            // The seventh: an instance of a generic struct (@PLN165 D3/D4) whose argument
            // was a forward reference on pass 1 — `Box { v: later() }` with `later` declared
            // below, `x: Box<Q>` above `struct Q`.  `instance_def` refuses an unresolved
            // argument for `tuple_def`'s two reasons (the name and the layout are both
            // derived from it) and has its append shape: name-keyed, idempotent, at the end.
            // …and of a generic ENUM, with the variants minted beside it: an instance named
            // above its template's declaration is a forward stub on pass 1 (loft#2547), as the
            // struct's is.
            let def = self.data.def(d as u32);
            let lazy_struct_instance = (matches!(dt, DefType::Struct | DefType::Enum)
                && def.instance_of != u32::MAX)
                || (matches!(dt, DefType::EnumValue)
                    && def.parent != u32::MAX
                    && def.parent as usize >= pass1_attr_counts.len()
                    && self.data.def(def.parent).instance_of != u32::MAX);
            // The eighth: a DESTRUCTURING `par` loop's worker wrapper,
            // `__par_destructure_w_<line>_<col>_<worker>` — pass-2-only by design (pass 1
            // answers with the user's worker; `parse_destructure_par_worker` mints the wrapper
            // once the tuple's element types and offsets are final), minted once per loop site
            // and appended at the end.  Unrecognised, every `for (a, b) in v par(…)` stopped
            // the compiler with this assertion on both backends, while the `code!` harness,
            // which does not run H5, kept its tests green (loft#1802's matrix).
            let label = self.data.def(d as u32).label();
            let lazy_par_wrapper = matches!(dt, DefType::Function)
                && (label.starts_with("__par_destructure_w_")
                    || label.starts_with("__par_nullable_w_")
                    || label.starts_with("__par_linked_w_")
                    || label.starts_with("__par_narrow_w_"));
            // The ninth: a function VALUE's twin (`Parser::fn_value_def`) — of an out-of-line
            // place return (`__pv_<fn>`), the value body of a borrowing return (`__vb_<fn>`), or the
            // small function that leaves parameters to their defaults (`__fit<n>_<fn>`).
            // Pass-2-only by design: whether the callee hands back a child's slot, or borrows a
            // parameter, is decided where its body is parsed, which pass 1 may not have reached
            // at the value's site.  Name-keyed, idempotent, at the end.
            let lazy_place_value_twin = matches!(dt, DefType::Function)
                && matches!(
                    self.data.def(d as u32).synthetic(),
                    Some("place_value_twin" | "value_body" | "fitted_function")
                );
            // The tenth: the tagged `__nullable<τ>` of a struct INSTANCE (and its variants) —
            // minted where the instance's `τ?` fields are laid out (`@C182`: a recursive
            // instance links one), which is pass 2 for an instance that is itself lazy.
            let nullable_of = |e: u32| {
                self.data.def(e).name.starts_with("__nullable<")
                    && self
                        .nullable_payload_struct(e)
                        .is_some_and(|s| self.data.def(s).instance_of != u32::MAX)
            };
            let lazy_instance_nullable = (matches!(dt, DefType::Enum) && nullable_of(d as u32))
                || (matches!(dt, DefType::EnumValue)
                    && def.parent != u32::MAX
                    && nullable_of(def.parent));
            assert!(
                lazy_wrapper
                    || lazy_instance_nullable
                    || lazy_place_value_twin
                    || lazy_instantiation
                    || lazy_bound_stub
                    || lazy_tuple
                    || lazy_dispatcher
                    || lazy_lambda_instance
                    || lazy_struct_instance
                    || lazy_par_wrapper,
                "H5: pass-2-only definition `{name}` (#{d}, {dt:?}) is not a lazy vector \
                 wrapper or generic instantiation — a real cross-pass divergence \
                 (pass1={}, pass2={})\n{}",
                pass1_attr_counts.len(),
                self.data.definitions.len(),
                self.h5_divergence_report(pass1_attr_counts.len()),
            );
        }
        for (d, &c1) in pass1_attr_counts.iter().enumerate() {
            let c2 = self.data.attributes(d as u32);
            // The attr-level lazy appends (both PROVEN identical on origin/main,
            // i.e. long-latent, when the DA calibration first checked them):
            // `__closure` — the capture hidden-arg is positioned in pass 2 from
            // pass 1's closure record (`parse_lambda*`: captures are only known
            // after the body parses); `__work_N` — a text-return work-buffer
            // promotion the pass-1 classify could not yet see.  Both are
            // name-keyed TRAILING appends: every pass-1 attr keeps its index.
            // Anything else — notably `__ref_N` / `__retbuf` growth, the
            // ref_return drift class this assert was built for — stays fatal.
            if c2 > c1 {
                for a in c1..c2 {
                    let n = self.data.attr_name(d as u32, a);
                    let label = self.data.attr_label(d as u32, a);
                    // A heap RETURN buffer is NOT on this list, and #675 is why it does
                    // not need to be: `__ref_N` / `__retbuf` growth in pass 2 was a real
                    // divergence (`glb`'s `-> Vec3` is `Unknown` at pass-1 signature time,
                    // so @PLAN59's reservation never fired), and it is now fixed at the
                    // source — `reserve_late_return_buffers` reserves the buffer between
                    // the passes, where every type IS resolved.  This assert stayed strict
                    // through that fix, which is what proves the fix rather than a hole.
                    assert!(
                        label == "__closure" || label.starts_with("__work_"),
                        "H5 two-pass contract: def `{}` (#{d}) grew a pass-2-only \
                         attribute `{n}` (pass1={c1}, pass2={c2}) that is not a \
                         documented lazy append — a real cross-pass divergence",
                        self.data.def(d as u32).name(),
                    );
                    // The `__work_` exemption is only safe while NO call has been
                    // lowered against the old arity.  loft#662 was exactly this
                    // append on a SELF-recursive function: its own body had already
                    // emitted a call, so growing the signature left that call one
                    // argument short — and the exemption waved it through, which is
                    // why this assert never caught the bug it was built for.  A
                    // caller is already lowered iff it is this def itself or a def
                    // parsed before it, so that is the condition to reject.
                    assert!(
                        !label.starts_with("__work_") || !self.h5_has_lowered_caller(d as u32),
                        "H5 two-pass contract: def `{}` (#{d}) grew a pass-2-only \
                         work buffer `{n}` (pass1={c1}, pass2={c2}) AFTER a call to it \
                         had already been lowered — the call now passes {c1} arguments \
                         to a {c2}-argument signature (loft#662's class).  The buffer's \
                         name counter is not pass-stable for this def.",
                        self.data.def(d as u32).name(),
                    );
                }
                continue;
            }
            debug_assert_eq!(
                c1,
                c2,
                "H5 two-pass contract: def `{}` (#{d}) attribute count diverged across \
                 passes (pass1={c1}, pass2={c2})",
                self.data.def(d as u32).name(),
            );
        }
    }

    /// H5 helper: is there already-lowered code calling `d`?
    ///
    /// Pass 2 lowers defs in source order, so every def numbered at or below `d`
    /// has emitted its calls by the time `d`'s body finishes and its return
    /// promotion runs.  A signature that grows at that point leaves those calls
    /// short an argument.  Only scanned when a def actually grew a pass-2-only
    /// work buffer — rare (once across the whole test corpus), so the walk costs
    /// nothing in the common case.
    pub(super) fn h5_has_lowered_caller(&self, d: u32) -> bool {
        fn calls(node: &Value, target: u32) -> bool {
            // Direct calls only.  A `CallRef` goes through the fn-ref dispatch,
            // which allocates hidden buffers at runtime rather than baking the
            // arity into the call site, so it is not committed to the old
            // signature the way a lowered direct call is.
            let hit = matches!(node.unspan(), Value::Call(op, _) if *op == target);
            if hit {
                return true;
            }
            let mut found = false;
            node.for_each_child(&mut |c| {
                if !found && calls(c, target) {
                    found = true;
                }
            });
            found
        }
        (0..=d).any(|e| calls(&self.data.body(e).code, d))
    }

    /// H5 helper: does `name` carry the instantiation mangling
    /// `t_<LEN><SafeType>_<fn>` (see `try_generic_instantiation`) AND does the
    /// `n_<fn>` template exist as a `DefType::Generic`?  Only such defs are
    /// legal pass-2-only appends of the Function kind — a source-declared
    /// method parses in pass 1 and can never appear as a trailing pass-2 def.
    ///
    /// A METHOD template (`fn head<T>(self: vector<T>)`) is stored under its receiver's key,
    /// `t_6vector_head`, rather than as `n_head`, and instantiates on pass 2 the same way
    /// (loft#1539) — so a template of either spelling makes the name legal.
    pub(super) fn h5_names_a_generic_template(&self, name: &str) -> bool {
        // `D-Key` — an instance's key names its template outright.
        if let Some(key) =
            Data::split_key(name).filter(|k| k.kind == crate::data::KeyKind::Instance)
        {
            // The template may live only under its library's source: a qualified call
            // (`lib::f(…)`) instantiates it without the caller importing the name (@C98).
            let g = self.data.def_nr(key.rest);
            return (g != u32::MAX && matches!(self.data.def_type(g), DefType::Generic))
                || (0..self.data.definitions()).any(|d| {
                    matches!(self.data.def_type(d), DefType::Generic)
                        && self.data.def(d).name() == key.rest
                });
        }
        let Some((_, fn_name)) = Self::h5_split_mangled(name) else {
            return false;
        };
        let g_nr = self.called_def(u16::MAX, fn_name);
        if g_nr != u32::MAX && matches!(self.data.def_type(g_nr), DefType::Generic) {
            return true;
        }
        (0..self.data.definitions()).any(|d| {
            matches!(self.data.def_type(d), DefType::Generic)
                && Self::h5_split_mangled(self.data.def(d).name())
                    .is_some_and(|(_, method)| method == fn_name)
        })
    }

    /// Split `t_<LEN><Type>_<fn>` into its type name and function name.
    pub(super) fn h5_split_mangled(name: &str) -> Option<(&str, &str)> {
        Data::split_key(name)
            .filter(|k| k.kind == crate::data::KeyKind::Method)
            .map(|k| (k.spelling, k.rest))
    }

    /// loft#763 — does `name` mangle a method on a generic's TYPE VARIABLE?
    ///
    /// `fn helper <D: SqlDb> (d: D, …) { d.db_exec(…) }` resolves `db_exec` against the
    /// bound and mints `t_1D_db_exec` — a stub keyed on the type PARAMETER, not on any
    /// concrete type, so `h5_names_a_generic_template` does not know it (there is no
    /// `n_db_exec` template; `db_exec` is an interface method). It is minted in pass 2
    /// for the same reason an instantiation is: pass 1 only predicts.
    ///
    /// Recognised precisely — the type part has to be the type variable of some generic
    /// template in THIS program, so an ordinary `t_<Type>_<fn>` appearing only in pass 2
    /// stays the fatal divergence the guard was built for.
    pub(super) fn h5_names_a_bound_stub(&self, name: &str) -> bool {
        // loft#1153 — EXACT, by the marker `Data::bound_stub_name` mints, rather than inferred
        // from the shape of whatever def the type name happens to resolve to.  A stub whose
        // holder has a FORWARD-REFERENCED bound is legitimately pass-2-only (`SqlDb.Both` gains
        // two of its three stubs on pass 2), and the inferential test below could only reach
        // that by looking the holder up — which the marked name defeats and no longer needs.
        if crate::data::Data::is_bound_stub_name(name) {
            return true;
        }
        let Some((type_name, _)) = Self::h5_split_mangled(name) else {
            return false;
        };
        let type_nr = self.data.def_nr(type_name);
        if type_nr == u32::MAX {
            return false;
        }
        // @PLN125 — the other holder of bound stubs is an interface's ASSOCIATED TYPE,
        // whose stubs are equally pass-2-only when the interface it is bounded by is
        // declared further down the file. Recognised the same way the rest of the parser
        // recognises one: a `Struct` child of an `Interface`.
        let parent = self.data.def(type_nr).parent();
        if matches!(self.data.def_type(type_nr), DefType::Struct)
            && parent != u32::MAX
            && matches!(self.data.def_type(parent), DefType::Interface)
        {
            return true;
        }
        (0..self.data.definitions()).any(|g| {
            matches!(self.data.def_type(g), DefType::Generic)
                && Self::template_vars(&self.data, g).contains(&type_nr)
        })
    }

    /// Plan-07 phase 4h — walk user struct definitions and emit
    /// `Level::Warning` for each non-`not_null` field whose read
    /// count exceeds `HINT_NOT_NULL_THRESHOLD` AND whose
    /// `defended_field_reads` set is empty.  The hint suggests
    /// adding `not null` at the field declaration so the
    /// constructor enforces non-null at write-time, eliminating
    /// the entire class of fault sites for that field.
    ///
    /// Threshold is conservative (10 reads) to keep the hint
    /// from firing on small / illustrative struct definitions.
    /// Lower thresholds + smarter defended-detection are slice 2.
    ///
    /// Stdlib (`self.default == true`) is exempt — its struct
    /// definitions are language-internal and the suggestion target
    /// is user code, not the host library.
    pub(super) fn emit_not_null_hints(&mut self) {
        const HINT_NOT_NULL_THRESHOLD: u32 = 10;
        // @PLN25 DN1/F2: the `not null` hint is RETIRED. Under the dense model a plain scalar is
        // NON-null by default (nullability rides `?`/`Optional`), so `not null` is redundant (and
        // being retired), and the only nullable form left is `τ?` — for which suggesting
        // `not null` is contradictory. Superseded like the div/index fault warnings. (Also, under
        // F2 a heavily-read plain field is non-null → never accrues, so the hint would only ever
        // fire on a `?` field.)
        if crate::keys::pln25_dn1_enabled()
            || crate::env_once!(
                std::env::var("LOFT_NO_HINT_NOT_NULL").is_ok_and(|v| v == "1" || v == "true")
            )
        {
            self.field_read_counts.clear();
            self.defended_field_reads.clear();
            return;
        }
        // Snapshot the keys so we can borrow `self.lexer` mutably
        // while iterating.
        let counts: Vec<((u32, u32), u32)> = self
            .field_read_counts
            .iter()
            .map(|(k, v)| (*k, *v))
            .collect();
        for ((d_nr, attr_idx), count) in counts {
            if count < HINT_NOT_NULL_THRESHOLD {
                continue;
            }
            if self.defended_field_reads.contains(&(d_nr, attr_idx)) {
                continue;
            }
            // Re-check `nullable` at emission time — definition
            // mutations between count + emit are unlikely but not
            // forbidden.
            let attrs = self.data.def(d_nr).attributes();
            if attr_idx as usize >= attrs.len() {
                continue;
            }
            let attr = &attrs[attr_idx as usize];
            if !attr.nullable {
                continue;
            }
            let struct_name = self.data.def(d_nr).name().to_string();
            let field_name = attr.name.clone();
            let pos = *self.data.def(d_nr).position();
            self.lexer.pos_diagnostic(
                Level::Warning,
                &pos,
                &format!(
                    "field `{struct_name}.{field_name}` is read {count} times and never \
                     defended with `??` or `if x.{field_name} != null` — consider \
                     marking it `not null` so the constructor enforces non-null at \
                     write-time"
                ),
            );
        }
        self.field_read_counts.clear();
        self.defended_field_reads.clear();
    }

    /// after `parse_file` has run (and all `todo_files` have drained,
    /// so every file in the recursion has had its definitions registered),
    /// reconcile any `DefType::Unknown` stubs that `actual_types_deferred`
    /// collected during parsing.
    ///
    /// The cyclic `use` case: file B references a type `Player` defined in
    /// file A, but B's `use A;` fires while A is suspended mid-parse — so
    /// B's body parsed with `Player` as a stub.  After the full recursion
    /// returns, A's `Player` is registered; Phase C re-applies imports with
    /// overwrite semantics (replacing B's stub binding with A's real def),
    /// then rewrites every `Type::Unknown(stub_nr)` occurrence to the real
    /// resolved type.
    ///
    /// Stubs that remain unresolved after this reconciliation surface as
    /// the original "Undefined type" error at the stored `Position`.
    pub(super) fn resolve_deferred_unknowns(&mut self) {
        crate::timeout::checkpoint_phase("parse/deferred-unknowns");
        // loft#1023 — every template body now exists for this pass, so any monomorph
        // derived from a PASS-1 body can be derived again from the real one.  Empty (and
        // so a no-op) on the first pass, which records nothing.
        self.rebuild_stale_monomorphs();
        // Step 1: re-apply all previously-applied imports with overwrite
        // semantics.  This replaces any target-source `Unknown` stub with
        // the now-registered real def in the library source.
        let applied = std::mem::take(&mut self.applied_imports);
        for pi in &applied {
            self.data.import_operators(pi.lib_source, pi.for_source);
            match &pi.spec {
                ImportSpec::Wildcard => {
                    self.data
                        .import_all_overwrite(pi.lib_source, pi.for_source, pi.public);
                }
                ImportSpec::Names(names) => {
                    for (name, bind) in names {
                        self.data.import_name_overwrite(
                            pi.lib_source,
                            pi.for_source,
                            name,
                            bind,
                            pi.public,
                        );
                    }
                }
            }
        }
        // Keep them on the list for any later pass (pass 2 re-populates).
        self.applied_imports = applied;
        // A by-name import deferred because its library was suspended: every file has
        // registered now, so a name still missing really is missing.
        for (lib, into, name, bind, public, pos) in std::mem::take(&mut self.deferred_import_misses)
        {
            if !self.data.import_name(lib, into, &name, &bind, public) {
                // `@FR-F-Surface` — kept is not missing (as at the import's own site).
                let msg = self
                    .data
                    .import_refusal(lib, &name, &pos.file)
                    .unwrap_or_else(|| format!("Name '{name}' not found in library"));
                self.lexer.pos_diagnostic(Level::Error, &pos, &msg);
            }
        }

        // Step 2: for each deferred stub, resolve via the post-import
        // def binding.  Three outcomes per stub:
        //
        //  (a) The stub def got UPGRADED in-place to a real type (most
        //      common — `parse_struct` does this when it finds an
        //      existing stub by name).  `def(stub_nr).def_type` is no
        //      longer `Unknown`; call `rewrite_unknown_refs(stub, stub)`
        //      so that `Type::Unknown(stub)` references resolve to
        //      `def(stub).returned`.
        //
        //  (b) The stub's source has a DIFFERENT real def (e.g. when
        //      `import_all_overwrite` just routed the source-level
        //      binding to a real def from another source).  Rewrite
        //      Unknown references to point at that real def.
        //
        //  (c) Still unresolved — emit the "Undefined type" error at
        //      the stored `Position`.
        let deferred = std::mem::take(&mut self.deferred_unknown);
        let echoed = crate::typedef::files_stopped_early(&self.lexer);
        for (source, stub_nr, pos) in deferred {
            let stub_name = self.data.def(stub_nr).name().to_string();
            // Case (a): stub upgraded in place
            if !matches!(self.data.def(stub_nr).def_type(), DefType::Unknown) {
                self.data.rewrite_unknown_refs(stub_nr, stub_nr);
                continue;
            }
            // Case (b): lookup via post-import source binding
            let resolved_nr = self.data.source_nr(source, &stub_name);
            if resolved_nr != u32::MAX
                && resolved_nr != stub_nr
                && !matches!(self.data.def(resolved_nr).def_type(), DefType::Unknown)
            {
                self.data.rewrite_unknown_refs(stub_nr, resolved_nr);
                continue;
            }
            // A stub pass 1 registered on SPECULATION, from a `Name { … }` construction
            // alone, is not evidence that the author wrote a type name: the same shape is
            // what a typo makes.  It has served its purpose either way — a real
            // declaration would have adopted it in case (a) — so an unadopted one is left
            // to the construction site, which reports in pass 2 with the author's own
            // spelling and a suggestion.  Reporting here as well is one typo, two errors.
            if self.speculative_type_refs.contains(&stub_nr) {
                continue;
            }
            // A parse a FATAL halted (`loft missing.loft`: no such file) never reached the
            // declarations its stubs wait for, so every one of them reads as undefined — seven
            // errors about the standard library's own reflection types after the one about the
            // file.  The fatal is the whole story.
            if self.lexer.diagnostics().level() == Level::Fatal {
                continue;
            }
            // …and a syntax error stopped the parse of the stub's own file short of its declaration.
            if echoed.contains(pos.file.as_str()) {
                continue;
            }
            // Case (c): emit the deferred error.  `string` used to be special-cased
            // here (and in `typedef.rs`); it is now one row of the cross-language
            // alias table `suggest_type_name` consults, so both deferred and direct
            // sites word it identically from one home.
            // loft#826 — same boundary as the unknown-function case, reached the
            // other way.  A type the importer declares resolves here only for
            // whichever used file's stub the importer's declaration happened to
            // adopt; a second used file naming the same type is left with a stub
            // nothing upgrades, and "Undefined type Thing" about a type declared
            // one file away reads as a compiler fault rather than a scope rule.
            //
            // `self.data.source` drives `declared_by_importer`, and the stub's
            // own source is the file that asked — not necessarily the one the
            // parser rests on once every file has drained.
            let saved_source = self.data.source;
            self.data.source = source;
            let boundary = self.importer_boundary_note(&stub_name);
            self.data.source = saved_source;
            let msg = if let Some(q) = self.qualified_stubs.get(&stub_nr) {
                format!("Undefined type {q}::{stub_name} — `{q}` declares no type `{stub_name}`")
            } else if let Some(note) = boundary {
                note
            } else if let Some(msg) = self.data.import_cure("Undefined type", &stub_name, source) {
                msg
            } else if let Some(msg) = registry_type_hint(
                "Undefined type",
                &stub_name,
                &self.data.resolved_libraries(),
            ) {
                msg
            } else if self.data.is_type_var_spelling(&stub_name) {
                // `D-Scope` / @FR-G-Gen-Scope — a header's variable holds no name, so a
                // spelling outside every header that declares it reaches here as undefined.
                Self::type_var_out_of_scope(&stub_name)
            } else if let Some(s) = self.data.suggest_type_name(&stub_name) {
                format!("Undefined type {stub_name} — did you mean '{s}'?")
            } else {
                format!("Undefined type {stub_name}")
            };
            self.lexer.pos_diagnostic(Level::Error, &pos, &msg);
        }
    }

    /// After both parse passes, every `#native "<sym>"` annotation should map
    /// to its owning native package crate in `native_symbol_crates`.  If the
    /// manifest was registered before the .loft source that declared the
    /// native symbol was parsed, the original mapping pass in
    /// `lib_path_manifest` / `register_native_manifest` saw no definitions
    /// and left the symbol unmapped — which later surfaces as a `todo!()`
    /// stub in the `--native` output and a runtime panic.
    ///
    /// Walk every definition once more and bind each `#native` symbol still
    /// missing from the map to the native package that OWNS its definition:
    /// the registered package whose directory is a prefix of the def's source
    /// file (longest prefix wins, for nested packages).  Ownership-by-path is
    /// the same invariant the per-manifest pass enforces, run once at the end
    /// when every def exists, so it covers ANY number of native packages.
    /// (The earlier `len() == 1` shortcut silently skipped programs using two
    /// native packages — e.g. `graphics` + `random` — leaving BOTH unmapped:
    /// the interpreter still dispatched them via `def.native` + dlopen, but
    /// `--native` rejected the first reachable call with a P269 compile error.)
    pub(crate) fn backfill_native_symbol_crates(&mut self) {
        if self.data.native_packages.is_empty() {
            return;
        }
        let mut binds: Vec<(String, String)> = Vec::new();
        for d_nr in 0..self.data.definitions() {
            let def = self.data.def(d_nr);
            let sym = def.native();
            if sym.is_empty() || self.data.native_symbol_crates.contains_key(sym) {
                continue;
            }
            let sym = sym.to_string();
            let file = def.position().file;
            // Owner = the registered native package whose dir is the longest
            // prefix of this def's source file.
            if let Some((crate_name, _)) = self
                .data
                .native_packages
                .iter()
                .filter(|(_, pkg_dir)| crate::file_access::is_under(file.as_str(), pkg_dir))
                .max_by_key(|(_, pkg_dir)| pkg_dir.len())
            {
                binds.push((sym, crate_name.replace('-', "_")));
            }
        }
        for (sym, rust_crate) in binds {
            self.data.native_symbol_crates.insert(sym, rust_crate);
        }
    }

    /// Parse in-memory `content` as if it were the file at `filename` — the
    /// filesystem-free twin of [`parse`](Self::parse), available on every target
    /// (unlike the wasm-only `parse_virtual`).  `@PLN98` P3.1 uses it to bootstrap
    /// the live interpreter from EMBEDDED stdlib + program blobs (no `default/`
    /// dir, no `LOFT_LIVE_SRC` file) — the delivery a browser build needs.  Mirrors
    /// `parse`'s two-pass + `MAIN_SOURCE` assignment (a non-default file shadows a
    /// prelude name rather than colliding on `(name, 0)`), so an embedded bootstrap
    /// parks the SAME world the fs path does.  Returns `true` when the parse is
    /// diagnostic-clean.
    pub fn parse_source(&mut self, content: &str, filename: &str, default: bool) -> bool {
        // @PLN13 — establish `source_dir` from `filename` (like `parse`) so a `--script`
        // run resolves `use` imports + relative I/O against the script's own directory.
        // loft#1260 — say who this compilation's lints are addressed to.  Both instances:
        // the lexer's is what the parse writes into, and `p.diagnostics` is what the
        // post-scope lints are handed.  Same place and same entry file as `source_dir`
        // just below, which answers the same shape of question.
        if !default {
            self.lexer.set_lint_scope_for(filename);
            self.diagnostics.set_lint_scope_for(filename);
        }
        if !default {
            self.note_entry_dir(filename);
        }
        if !default && self.own_lib.is_none() {
            // The manifest's `[package] name` when there is one, else the file
            // stem — the same answer for a conventional package, whose entry
            // defaults to `src/<name>.loft`.
            let path = std::path::Path::new(filename);
            let from_manifest = path
                .parent()
                .and_then(std::path::Path::parent)
                .map(|root| root.join("loft.toml"))
                .filter(|m| crate::file_access::exists(m))
                .and_then(|m| self.read_manifest(&m.to_string_lossy()))
                .and_then(|m| m.name);
            self.own_lib = from_manifest.or_else(|| crate::file_access::file_stem(path));
        }
        self.default = default;
        self.vars.logging = false;
        self.start_program_parse();
        crate::diagnostics::set_first_pass(true);
        self.pending_imports.clear();
        self.applied_imports.clear();
        self.deferred_unknown.clear();
        self.deferred_import_misses.clear();
        self.resolutions.clear();
        self.data.reset();
        // @PLN22 — the main program parses under MAIN_SOURCE (not the prelude's
        // source 0), matching `parse`; `reset()` left source at STD_SOURCE.
        if !default {
            self.data.source = crate::data::MAIN_SOURCE;
        }
        self.lambda_counters.clear();
        self.fn_lambdas.clear();
        self.lexer.parse_string(content, filename);
        if !default && self.program_entry.is_none() {
            self.program_entry = Some(self.lexer.pos().file);
        }
        self.main_file = (!default).then(|| self.lexer.pos().file);
        self.first_pass_walks(filename, Some(content));
        self.resolve_deferred_unknowns();
        self.between_passes();
        let lvl = self.lexer.diagnostics().level();
        if lvl != Level::Error && lvl != Level::Fatal {
            self.first_pass = false;
            crate::diagnostics::set_first_pass(false);
            self.begin_walk();
            self.applied_imports.clear();
            self.deferred_unknown.clear();
            self.deferred_import_misses.clear();
            self.resolutions.clear();
            self.data.reset();
            if !default {
                self.data.source = crate::data::MAIN_SOURCE;
            }
            self.lambda_counters.clear();
            self.fn_lambdas.clear();
            self.lexer.parse_string(content, filename);
            self.parse_file();
            self.resolve_deferred_unknowns();
            // @PLN130 F9 (loft#779) — see `parse`.
            self.check_subrule_wellformedness();
            self.after_pass2();
            if !default {
                self.check_final_bodies();
                self.check_closure_keeps();
                self.check_reshape_under_reference();
                self.synth_drop_cascades();
            }
        }
        self.diagnostics.fill(self.lexer.diagnostics());
        self.diagnostics.is_empty()
    }

    /// Parse `content` as if it were the file at `filename`.
    /// Used by the WASM virtual-FS path to bypass real filesystem access.
    #[cfg(feature = "wasm")]
    pub(super) fn parse_virtual(&mut self, content: &str, filename: &str, default: bool) -> bool {
        // @PLN11 arc E — record the input file for the whole-program cache key.
        if self.track_sources {
            self.parsed_sources.push(filename.to_string());
        }
        self.default = default;
        self.vars.logging = false;
        self.start_program_parse();
        crate::diagnostics::set_first_pass(true);
        self.pending_imports.clear();
        self.applied_imports.clear();
        self.deferred_unknown.clear();
        self.deferred_import_misses.clear();
        self.resolutions.clear();
        self.data.reset();
        self.lambda_counters.clear();
        self.fn_lambdas.clear();
        self.lexer.parse_string(content, filename);
        self.read_use_tree(filename, Some(content));
        self.first_pass_walks(filename, Some(content));
        self.resolve_deferred_unknowns();
        self.between_passes();
        let lvl = self.lexer.diagnostics().level();
        if lvl != Level::Error && lvl != Level::Fatal {
            self.first_pass = false;
            crate::diagnostics::set_first_pass(false);
            self.begin_walk();
            self.applied_imports.clear();
            self.deferred_unknown.clear();
            self.deferred_import_misses.clear();
            self.resolutions.clear();
            self.data.reset();
            self.lambda_counters.clear();
            self.fn_lambdas.clear();
            self.lexer.parse_string(content, filename);
            self.parse_file();
            self.resolve_deferred_unknowns();
            // @PLN130 F9 (loft#779) — see `parse`.
            self.check_subrule_wellformedness();
            self.after_pass2();
            if !default {
                self.check_final_bodies();
                self.check_closure_keeps();
                self.check_reshape_under_reference();
                self.advise_use_circles();
                self.synth_drop_cascades();
            }
        }
        self.diagnostics.fill(self.lexer.diagnostics());
        self.diagnostics.is_empty()
    }

    /// Parse all .loft files found in a directory tree in alphabetical ordering.
    /// # Errors
    /// With filesystem problems.
    pub fn parse_dir(&mut self, dir: &str, default: bool, debug: bool) -> std::io::Result<()> {
        self.parse_dir_inner(dir, default, debug)?;
        // The stdlib is checked ONCE, here at the top-level call and never inside the
        // recursion below, where the list is still being filled: its operator declarations
        // must be, slot for slot, the ones this binary's dispatch table was generated from,
        // or the refusal is the ONLY thing standing between the run and a corrupt
        // reference (`stdlib_ops`).
        if default && let Err(msg) = crate::stdlib_ops::verify(&self.data, dir) {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, msg));
        }
        Ok(())
    }

    /// A parser ready for a whole program to be loaded into it: the standard library from
    /// `stdlib_dir` parsed, `lib_dirs` as the `use` search path, and the world OPEN — it is
    /// parsed against again after compiling, so no whole-program signature rewrite.  The one
    /// way the REPL session and the live-reload shadow start a program parse.
    /// # Errors
    /// As [`Self::parse_stdlib`].
    pub fn open_program(stdlib_dir: &str, lib_dirs: &[String]) -> std::io::Result<Parser> {
        let mut parser = Parser::new();
        parser.data.open_world = true;
        parser.lib_dirs = lib_dirs.to_vec();
        parser.parse_stdlib(stdlib_dir)?;
        Ok(parser)
    }

    /// Load the standard library from `dir`, or — when there is no such directory — from
    /// the sources this binary embeds (loft#1801).  A binary copied onto the PATH or
    /// installed by `cargo install` has no `default/` beside it, but it carries the stdlib
    /// it was built from (`stdlib_sources`, the same text the browser build and `loft
    /// search` read), and that text cannot mismatch its dispatch table.  A directory that
    /// exists is read and checked exactly as [`Self::parse_dir`] does.
    /// # Errors
    /// As [`Self::parse_dir`]; and `InvalidData` if the embedded stdlib does not parse.
    pub fn parse_stdlib(&mut self, dir: &str) -> std::io::Result<()> {
        // An empty name names nothing (`file_access` would answer for `.`).
        if !dir.is_empty() && crate::file_access::is_dir(dir) {
            return self.parse_dir(dir, true, false);
        }
        for (name, content) in crate::stdlib_sources::STDLIB_SOURCES {
            if !self.parse_source(content, name, true) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("the embedded standard library `{name}` does not parse"),
                ));
            }
        }
        Ok(())
    }

    /// [`Self::parse_dir`] WITHOUT the stdlib check, for the one caller that must read a
    /// `default/` the dispatch table does not match yet: the `src/fill.rs` generator, whose
    /// job is to repair exactly that mismatch.  Checked, it refused the parse and the cure
    /// the refusal names (`make fill`) could not run — found joining two branches that each
    /// changed the operator list.  Every program load goes through [`Self::parse_dir`].
    /// # Errors
    /// With filesystem problems.
    pub fn parse_dir_unchecked(
        &mut self,
        dir: &str,
        default: bool,
        debug: bool,
    ) -> std::io::Result<()> {
        self.parse_dir_inner(dir, default, debug)
    }

    pub(super) fn parse_dir_inner(
        &mut self,
        dir: &str,
        default: bool,
        debug: bool,
    ) -> std::io::Result<()> {
        let paths = crate::file_access::read_dir(dir)?;
        let mut files: BTreeSet<String> = BTreeSet::new();
        for p in &paths {
            let name = p.file_name().unwrap_or_default();
            // A hidden entry is no part of the library: `.loft/` is the cache and log a run
            // writes beside its sources, `.git/` a checkout's history.  Walking one would make
            // what a load reads — and what it costs — depend on what earlier runs left in the
            // directory (loft#1761).
            if name.starts_with('.') {
                continue;
            }
            let own_file = p
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("loft"));
            // Spelled as `dir` was given (`./lib/x.loft` stays `./lib/x.loft`): it becomes the
            // source position every diagnostic names.
            let file_name = std::path::Path::new(dir)
                .join(name)
                .to_string_lossy()
                .to_string();
            let data = crate::file_access::metadata(&file_name)?;
            if own_file || data.is_dir() {
                files.insert(file_name);
            }
        }
        for f in files {
            let types = self.database.types.len();
            let from = self.data.definitions();
            let data = crate::file_access::metadata(&f)?;
            if data.is_dir() {
                self.parse_dir_inner(&f, default, debug)?;
            } else {
                self.parse(&f, default);
                // Errors stop the load; warnings and advice do not.  `parse`
                // answers the narrower question "was anything at all reported",
                // so gating on it refuses a directory over a deprecation notice
                // — against loft's own tier rule, which is that a diagnostic
                // gates if and only if ignoring it can produce a wrong result.
                //
                // The refusal was not academic.  This is the path a
                // process-placed library's worker loads through (@PLN119), so
                // one `never-read` warning in a library made its consumer exit
                // 1 under `placement = "process"` and 0 in-process — placement
                // deciding whether the program ran at all, which is exactly the
                // invariant it must not touch.
                if self.diagnostics.level() >= Level::Error {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!("{}", self.diagnostics),
                    ));
                }
            }
            scopes::check(&mut self.data, &mut self.database);
            if debug {
                self.output(&f, types, from)?;
            }
        }
        Ok(())
    }

    pub(super) fn output(&mut self, f: &str, types: usize, from: u32) -> std::io::Result<()> {
        let f_norm = f.replace(other_sep(), sep_str());
        let file = f_norm.rsplit(sep()).next().unwrap_or(f);
        let to = format!("tests/dumps/{file}.txt");
        let _ = crate::file_access::create_dir_all("tests/dumps");
        if let Ok(mut w) = crate::file_access::create(&to) {
            let to = self.database.types.len();
            for tp in types..to {
                writeln!(w, "Type {tp}:{}", self.database.show_type(tp as u16, true))?;
            }
            for d_nr in from..self.data.definitions() {
                if *self.data.body(d_nr).code() == Value::Null {
                    continue;
                }
                write!(w, "{} ", self.data.def(d_nr).header(&self.data, d_nr))?;
                let mut vars = Function::copy(self.data.body(d_nr).variables());
                self.data
                    .show_code(&mut w, &mut vars, self.data.body(d_nr).code(), 0, false)?;
                writeln!(w, "\n")?;
            }
        } else {
            diagnostic!(self.lexer, Level::Error, "Could not write: {to}");
        }
        Ok(())
    }

    /// The entry program's directory (`source_dir`, unless the caller set one) and the release
    /// its `loft.toml` declares (@PLN196 step 9), which every store the program writes records.
    /// Set whether or not the caller chose the directory: a release read only when the parser
    /// chose it left the native build of a program run from its own directory without one.
    fn note_entry_dir(&mut self, filename: &str) {
        if self.database.source_dir.is_empty() {
            self.database.source_dir = std::path::Path::new(filename)
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
        }
        if self.database.release.get().is_none() {
            let _ = self
                .database
                .release
                .set(crate::manifest::release_of(&self.database.source_dir));
        }
    }

    /// `Data::surviving`: the types whose values outlive this program.  Seeds are the types
    /// the store and swap calls hand over (`store_handoffs`) and every `pub` struct or enum
    /// the project's own sources declare — a library's user may store any of them; the set is
    /// closed over what each one holds, through fields, collections and enum variants.  A
    /// call whose argument names no concrete type (`r: reference`) leaves it `None`: every
    /// user type counts.
    ///
    /// Run only where a baseline is read or written: an ordinary compile with no
    /// `layout.lock` pays nothing for it.
    pub fn compute_surviving(&mut self, project: &std::path::Path) {
        let mut todo: Vec<u32> = Vec::new();
        for t in &self.store_handoffs {
            if !type_defs(&self.data, t, &mut todo) {
                self.data.surviving = None;
                return;
            }
        }
        let root = crate::file_access::plain_canonical(project);
        // One canonical path per source file, not per definition.
        let mut owned: std::collections::HashMap<&str, bool> = std::collections::HashMap::new();
        for d_nr in 0..self.data.definitions() {
            let def = self.data.def(d_nr);
            if !matches!(def.def_type, DefType::Struct | DefType::Enum)
                || !def.pub_visible
                || def.name.starts_with("__")
                || def.name.contains('<')
            {
                continue;
            }
            let file = def.position.file.as_str();
            let mine = *owned.entry(file).or_insert_with(|| {
                !crate::file_access::is_stdlib_source(file)
                    && crate::file_access::plain_canonical(std::path::Path::new(file))
                        .starts_with(&root)
            });
            if mine {
                todo.push(d_nr);
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        while let Some(d_nr) = todo.pop() {
            if d_nr == u32::MAX || !seen.insert(d_nr) {
                continue;
            }
            let def = self.data.def(d_nr);
            for a in &def.attributes {
                // A field of no concrete type has nothing stored to follow.
                let _ = type_defs(&self.data, &a.typedef, &mut todo);
            }
            if def.def_type == DefType::Enum {
                todo.extend((0..self.data.definitions()).filter(|&v| {
                    self.data.def(v).parent == d_nr && self.data.def_type(v) == DefType::EnumValue
                }));
            }
        }
        seen.retain(|&d| matches!(self.data.def_type(d), DefType::Struct | DefType::Enum));
        self.data.surviving = Some(seen);
    }

    /// `layout-upgrade-refused` — a change to a stored type that a store written by the
    /// project's last release could not be upgraded across: the baseline `layout.lock` beside
    /// `loft.toml` (recorded by `loft package`) against this program's types, the same answer
    /// `loft layout check` gives (`@FR-L-Upgrade-Source`, `@FR-L-Upgrade-Routine`).  A
    /// warning, at the stored type's declaration: the program still runs while a refactor is
    /// half done, a library's CI denies warnings, and `loft package` refuses to release over
    /// one.  The baseline is a source of this compile, so editing it is a program-cache miss.
    fn check_layout_baseline(&mut self) {
        // Every compile asks, and almost none has a lock: one path buffer serves both
        // candidates (`schema_sidecar::baseline_path`, then the earlier `.loft/layout.lock`),
        // sized up front so the ask costs one allocation (`tests/frontend_counts.rs`).
        let Some(dir) = self.diagnostics.lint_project() else {
            return;
        };
        let mut lock = std::path::PathBuf::with_capacity(dir.as_os_str().len() + 24);
        lock.push(dir);
        lock.push("layout.lock");
        if !crate::file_access::is_file(&lock) {
            lock.pop();
            lock.push(".loft");
            lock.push("layout.lock");
            if !crate::file_access::is_file(&lock) {
                return;
            }
        }
        let project = dir.to_path_buf();
        let project = project.as_path();
        if self.track_sources {
            self.parsed_sources
                .push(lock.to_string_lossy().into_owned());
        }
        self.compute_surviving(project);
        let routines = Self::upgrade_routines(&self.data);
        let report = crate::layout_schema::baseline_report(
            project,
            &self.database,
            &self.data,
            self.database.release(),
            &routines,
        );
        let refused = match report {
            Ok(Some(r)) => r.refused,
            Ok(None) => return,
            Err(e) => {
                diagnostic!(
                    self.lexer,
                    Level::Warning,
                    code = "layout-upgrade-refused",
                    "{}: {e}",
                    lock.display()
                );
                return;
            }
        };
        for r in refused {
            let ty =
                r.at.split(['.', '['])
                    .next()
                    .unwrap_or_default()
                    .to_string();
            self.warn_upgrade_refused(
                &r.at,
                &format!(
                    "a store written by the last release cannot be upgraded to this build: {}",
                    r.text
                ),
                format!(
                    "write `fn upgrade(from: Release, old: <the old fields>, item: {ty})`, or \
                     raise `data_compatible_with` in loft.toml past the releases it cannot read"
                ),
                "stores the earlier releases wrote must still open",
            );
        }
    }

    /// `upgrade-null-dropped` — an `upgrade` routine that declares a stored field with its `?` in
    /// `old` and never writes the field of that name in `item`, which has no `?`: a stored null
    /// becomes the default there, and nothing says so (`@FR-L-Upgrade-Null`).  Quiet where the
    /// routine uses `item` whole, as a call it makes may write any field.
    fn check_upgrade_nulls(&mut self) {
        for r in Self::upgrade_routine_defs(&self.data) {
            let Some(written) =
                crate::use_analysis::parameter_fields_written(&self.data, r.routine, 2)
            else {
                continue;
            };
            let kt = self.data.def(r.item).known_type();
            let item = self.data.def(r.routine).attributes()[2].name.clone();
            let old = self.data.def(r.routine).attributes()[1].name.clone();
            for a in self.data.def(r.item).attributes() {
                let stored_null = self
                    .data
                    .def(r.old)
                    .attributes()
                    .iter()
                    .any(|o| o.name == a.name && o.nullable);
                if !stored_null || a.nullable {
                    continue;
                }
                let at = self.database.position(kt, &a.name);
                if at == u16::MAX || written.contains(&i32::from(at)) {
                    continue;
                }
                let pos = *self.data.def(r.routine).position();
                let field = &a.name;
                self.diagnostics.add_at_coded(
                    Level::Warning,
                    Some("upgrade-null-dropped"),
                    &format!(
                        "`{field}` lost its `?`, and this routine does not give it a value: a stored \
                         null becomes its default"
                    ),
                    pos.file.as_str(),
                    pos.line,
                    pos.pos,
                );
                self.diagnostics.fix_last(crate::diagnostics::Fix {
                    kind: crate::diagnostics::FixKind::Conditional,
                    title: format!("write `{item}.{field} = {old}.{field} ?? <value>`"),
                    condition: Some("an old record without a value needs one".to_string()),
                    edit: None,
                    concept: "null coalescing",
                    concept_ref: "@F2",
                });
            }
        }
    }

    /// The running game's world against this program (`running_world`, set by `loft --serve`
    /// while it runs one): a change the next build could not carry the world across is a
    /// `layout-upgrade-refused` warning at the world's type, shown on save, before any rebuild
    /// and while the old build keeps running.  The same decision the live rebuild takes
    /// (`Stores::world_upgrade`), so the editor and the rebuild cannot disagree.
    fn check_running_world(&mut self) {
        let Some(world) = self.running_world.take() else {
            return;
        };
        let routines = Self::upgrade_routines(&self.data);
        match self.database.world_upgrade(&world, &routines) {
            Ok(up) => {
                for r in up.refusals {
                    self.warn_upgrade_refused(
                        &r.path,
                        &format!(
                            "the running world cannot be carried into this build: {} — {}",
                            r.path, r.reason
                        ),
                        "keep the old definition until the game has moved to this build, or \
                         stop the game and start it again: a new game starts a new world"
                            .to_string(),
                        "the running game keeps its world",
                    );
                }
            }
            Err(e) => {
                diagnostic!(
                    self.lexer,
                    Level::Warning,
                    code = "layout-upgrade-refused",
                    "the running world cannot be carried into this build: {e}"
                );
            }
        }
        self.running_world = Some(world);
    }

    /// One `layout-upgrade-refused` warning, at the definition of the type the field path `at`
    /// starts from (a field path names no source line of its own), with its cure.
    fn warn_upgrade_refused(&mut self, at: &str, message: &str, cure: String, condition: &str) {
        let ty = at.split(['.', '[']).next().unwrap_or_default();
        let d_nr = self.data.def_nr(ty);
        let pos = if d_nr == u32::MAX {
            *self.lexer.pos()
        } else {
            *self.data.def(d_nr).position()
        };
        self.lexer
            .pos_diagnostic_coded(Level::Warning, &pos, "layout-upgrade-refused", message);
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: crate::diagnostics::FixKind::Conditional,
            title: cure,
            condition: Some(condition.to_string()),
            edit: None,
            concept: "packages",
            concept_ref: "@F55",
        });
    }

    /// Only parse a specific string, only useful for parser tests.
    #[allow(dead_code)]
    pub fn parse_str(&mut self, text: &str, filename: &str, logging: bool) {
        self.parse_text(text, filename, logging, crate::data::STD_SOURCE);
    }

    /// `@FR-F-Std` — an input of a session (the prompt, the debugger, a program loaded into
    /// either): [`Self::parse_str`] in the scope a program file has.  So a declaration at the
    /// prompt may take a name of the standard library where the same declaration in a file may
    /// (loft#3516), and every later input finds it under that scope.
    pub fn parse_input(&mut self, text: &str, filename: &str) {
        self.parse_text(text, filename, false, crate::data::MAIN_SOURCE);
    }

    fn parse_text(&mut self, text: &str, filename: &str, logging: bool, source: u16) {
        self.data.limits = self.data.limits.min(crate::limits::Limits::from_env());
        // Start each standalone parse on a fresh lexer.  `restart` resets the
        // cursor but not the diagnostics or format-mode flags, and
        // `Diagnostics::level` is monotonic — so reusing the lexer would leak a
        // prior parse's errors into this one (poisoning REPL re-entrancy: a typo
        // would make every later input mis-parse).  A new lexer is fully clean.
        self.lexer = Lexer::default();
        self.start_program_parse();
        crate::diagnostics::set_first_pass(true);
        self.default = false;
        self.vars.logging = logging;
        self.lexer.parse_string(text, filename);
        self.applied_imports.clear();
        self.deferred_unknown.clear();
        self.deferred_import_misses.clear();
        self.resolutions.clear();
        self.data.reset();
        self.data.source = source;
        // A REPL input reuses its virtual file name with new text.
        self.declared_fn_names.clear();
        // Under `parse_str` the source stays the stdlib's, 0, where a definition colliding with
        // a stdlib one is a collision of ONE key.  A gate that asks "is this the reader's
        // code?" therefore reads the definition's FILE, not this id.
        //
        // The lambda counter CONTINUES where the session left it, and only the two passes of
        // THIS input share a start (`lambda_base` below).  Reset to 0 here, a second REPL
        // input carrying a lambda minted `__lambda_0` again while the first input's
        // definition was still in the session: *"Cannot redefine '__lambda_0'"*, so a session
        // could hold one lambda and no more.
        let lambda_base = self.lambda_counters.clone();
        self.fn_lambdas.clear();
        self.declared_capabilities.clear();
        self.member_access.clear();
        self.sandbox_field_reads.clear();
        self.sandbox_open_reads.clear();
        self.sandbox_open_fields.clear();
        self.sandbox_item_writes.clear();
        self.upgrades_as_values.clear();
        self.sandbox_lambda_forms.clear();
        self.sandbox_field_updates.clear();
        self.sandbox_field_appends.clear();
        self.last_field_target = None;
        self.param_locks.clear();
        self.sandbox_param_overrides.clear();
        self.pending_param_locks.clear();
        self.sweep_walks(|p| p.lexer.parse_string(text, filename));
        self.resolve_deferred_unknowns();
        self.between_passes();
        let lvl = self.lexer.diagnostics().level();
        if lvl == Level::Error || lvl == Level::Fatal {
            self.diagnostics.fill(self.lexer.diagnostics());
            return;
        }
        self.applied_imports.clear();
        self.deferred_unknown.clear();
        self.deferred_import_misses.clear();
        self.resolutions.clear();
        self.data.reset();
        self.data.source = source;
        // Pass 2 mints the same names pass 1 did, so it starts where pass 1 started.
        self.lambda_counters = lambda_base;
        self.fn_lambdas.clear();
        self.lexer.parse_string(text, filename);
        self.first_pass = false;
        crate::diagnostics::set_first_pass(false);
        self.begin_walk();
        self.parse_file();
        self.resolve_deferred_unknowns();
        // @PLN35 PC3 — reject a left-recursive sub-rule grammar (see `check_subrule_termination`).
        self.check_subrule_wellformedness();
        self.after_pass2();
        // @PLN130 F9 (loft#779) — see `parse`.
        self.check_final_bodies();
        self.check_closure_keeps();
        self.check_reshape_under_reference();
        self.synth_drop_cascades();
        // An editor's compile of a save (`loft --serve`) against the game it runs.
        self.check_running_world();
        self.diagnostics.fill(self.lexer.diagnostics());
    }

    /// Did this parse reach the SECOND pass?
    ///
    /// `parse_source` returns early when pass 1 produced an `Error`/`Fatal`, so every
    /// pass-2 diagnostic — casts, shifts, and most semantic lints — is structurally absent
    /// from a parse that stopped there. A caller comparing two parses has to know that, or
    /// it reads an UNMASKED diagnostic as one the change caused (@PLN131).
    #[must_use]
    pub fn reached_second_pass(&self) -> bool {
        !self.first_pass
    }

    /// Session-scope snippet parse (#350, live-reload): like
    /// [`parse_str`](Self::parse_str) but KEEPS the session's import scoping —
    /// `use_names` and the applied imports survive, and both passes run under
    /// `source` (the def-source of the fn being replaced) — so the snippet
    /// resolves the same library names its original file did.  `parse_str`'s
    /// `data.reset()` exists for whole-program loads, where each pass re-runs
    /// the `use` statements and re-registers scoping in order; a snippet has
    /// no `use` lines, so the reset left it with no library scope at all
    /// ("Unknown library" on every lib-qualified name).  No library loading
    /// happens here: every `use` the program needs already ran at install.
    pub fn parse_snippet(&mut self, text: &str, filename: &str, source: u16) {
        self.lexer = Lexer::default();
        self.start_first_pass();
        crate::diagnostics::set_first_pass(true);
        self.default = false;
        self.vars.logging = false;
        self.lexer.parse_string(text, filename);
        self.deferred_unknown.clear();
        self.deferred_import_misses.clear();
        self.resolutions.clear();
        // The counter continues, as `parse_str`'s does and for the same reason: the session
        // still holds the definitions the previous input minted.
        let lambda_base = self.lambda_counters.clone();
        self.fn_lambdas.clear();
        self.data.source = source;
        self.parse_file();
        self.resolve_deferred_unknowns();
        self.between_passes();
        let lvl = self.lexer.diagnostics().level();
        if lvl == Level::Error || lvl == Level::Fatal {
            self.diagnostics.fill(self.lexer.diagnostics());
            return;
        }
        self.deferred_unknown.clear();
        self.deferred_import_misses.clear();
        self.resolutions.clear();
        self.lambda_counters = lambda_base;
        self.fn_lambdas.clear();
        self.lexer.parse_string(text, filename);
        self.first_pass = false;
        crate::diagnostics::set_first_pass(false);
        self.begin_walk();
        self.data.source = source;
        self.parse_file();
        self.resolve_deferred_unknowns();
        self.after_pass2();
        // @PLN130 F9 (loft#779) — see `parse`.
        self.check_final_bodies();
        self.check_closure_keeps();
        self.check_reshape_under_reference();
        self.synth_drop_cascades();
        self.diagnostics.fill(self.lexer.diagnostics());
    }

    /// @PLN12 phase 02 — parse one REPL input against the live session.
    ///
    /// Reuses the parser's accumulated `data` + `database`, so a definition
    /// from an earlier call is visible to this one.  This works because
    /// `data.reset()` (which `parse_str` calls between its two passes) clears
    /// only import scoping, never `definitions` — so `parse_str` *appends* the
    /// input's new definitions to the existing stdlib + session.
    ///
    /// Returns [`ParseResult::NeedMore`] for input that ends mid-construct,
    /// [`ParseResult::Error`] (with `data` rolled back) on a parse error, or
    /// [`ParseResult::Ready`] with the new definition's number on success.
    ///
    /// A top-level definition (`struct`/`enum`/`fn`/`type`/…) is parsed as-is.
    /// Any other input (an expression, a call, an assignment) is wrapped in a
    /// synthetic runnable `fn repl_<n>()` so it parses and can be executed;
    /// `entry_def_nr` then points at that wrapper.  Locals declared in such a
    /// statement do NOT yet persist across inputs — the `__repl_session`
    /// local-persistence path is the remaining increment, paired with phase 03's
    /// runtime that keeps the session instance alive.
    pub fn parse_statement(&mut self, input: &str) -> ParseResult {
        // A `Data` that takes statements is parsed against again after it compiles, which is
        // what `open_world` names: whole-program rewrites (`@FR-R-ValueRecord`,
        // `@FR-R-InlineLeaf`) leave its signatures and calls as written.
        self.data.open_world = true;
        if crate::source_scan::statement_incomplete(input) {
            return ParseResult::NeedMore;
        }
        let pre_defs = self.data.definitions();
        let pre_diag = self.diagnostics.entries().len();
        let is_def = Self::starts_top_level_def(input);
        // The wrapper's name is keyed on the pre-call def count, which is
        // monotonic across successful statements (each commit adds ≥1 def), so
        // it never collides; a rolled-back attempt truncates `definitions` back
        // to `pre_defs`, freeing the number for the next statement.
        let wrapper = format!("n_repl_{pre_defs}");
        if is_def {
            self.parse_input(input, "<repl>");
        } else {
            let src = format!("fn repl_{pre_defs}() {{\n{input}\n}}");
            self.parse_input(&src, "<repl>");
        }
        // Only diagnostics this statement produced — `Diagnostics::level` is
        // monotonic, so a prior error would otherwise mask a now-clean parse.
        let produced: Vec<DiagEntry> = self.diagnostics.entries()[pre_diag..].to_vec();
        if produced.iter().any(|e| e.level >= Level::Error) {
            self.data.rollback_to(pre_defs);
            return ParseResult::Error(produced);
        }
        // A definition isn't executed (nothing to run); a wrapped expression
        // returns its synthetic fn, resolved by name so a lambda appended inside
        // the body can't be mistaken for the entry point.
        let entry_def_nr = if is_def {
            u32::MAX
        } else {
            self.data.def_nr(&wrapper)
        };
        ParseResult::Ready { entry_def_nr }
    }

    /// True if `input` opens with a top-level definition keyword, so it can be
    /// parsed directly rather than wrapped in a synthetic REPL fn.
    pub(crate) fn starts_top_level_def(input: &str) -> bool {
        let word: String = input
            .trim_start()
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        matches!(
            word.as_str(),
            "struct"
                | "enum"
                | "fn"
                | "operator"
                | "type"
                | "pub"
                | "use"
                | "interface"
                | "typedef"
                | "const"
                | "capability"
        )
    }

    /// loft#1648 — everything a reader needs to attribute an H5 divergence, gathered where it
    /// fires.
    ///
    /// The assert names ONE definition and two counts, which says that something diverged and
    /// not why.  That gap is the whole cost of the flake it was written for: it reproduces
    /// about one suite start in eight, on a consumer's tree, so the run that fails is rarely
    /// the run anyone is watching, and by the time it is reported the only evidence is a
    /// sentence naming a struct nobody can place.  Two reports and ~53 starts produced no
    /// reproduction; what was missing each time was not persistence but PROVENANCE.
    ///
    /// So report the population and where it came from:
    ///
    ///   * the WHOLE pass-2-only range, each def with the facts the legality test reads.  The
    ///     first illegal def is not the informative one — in loft#1648 `#2708 Coord` is first
    ///     while `#2706` and `#2707` were legal lazy appends, and a group minted together
    ///     names its own origin.
    ///   * each def's SOURCE resolved to the FILE it was loaded from, and the whole id -> file
    ///     table.  A divergence is nearly always a file pass 2 read and pass 1 did not.
    ///   * any source whose mtime has MOVED since this parse began.  Both passes read every
    ///     file from disk independently, so a file rewritten under them is parsed from
    ///     different bytes and diverges for a reason that is not a compiler bug at all.  That
    ///     case is indistinguishable from a real one in today's message, and it is the one a
    ///     fresh checkout resolving its dependencies can actually produce.
    ///
    /// Costs nothing until it runs: the assert has already decided to panic.
    pub(super) fn h5_divergence_report(&self, pass1_defs: usize) -> String {
        use std::fmt::Write as _;
        // source id -> the file it was loaded from, inverted from `use_paths` (id -> path)
        // through `get_source`.  Built here rather than kept: this is the only reader, and a
        // map maintained for a panic would rot unnoticed.
        let mut files: std::collections::BTreeMap<u16, &str> = std::collections::BTreeMap::new();
        for (id, path) in &self.use_paths {
            let src = self.data.get_source(id);
            if src != u16::MAX {
                files.insert(src, path.as_str());
            }
        }
        let mut out =
            String::from("  pass-2-only definitions (the population, not just the first):\n");
        for d in pass1_defs..self.data.definitions.len() {
            let def = self.data.def(d as u32);
            let src = def.source;
            let _ = writeln!(
                out,
                "    #{d:<6} {:<34} {:?}  source={src}{}{}{}",
                def.name(),
                self.data.def_type(d as u32),
                files.get(&src).map_or_else(
                    // Not a `use`d library: the two sources every program has.  Left blank
                    // these read as "unknown", which sends the reader looking for a file
                    // that was never missing.
                    || match src {
                        0 => " (stdlib)".to_string(),
                        s if s == crate::data::MAIN_SOURCE =>
                            " (the program's own file)".to_string(),
                        _ => String::new(),
                    },
                    |f| format!(" ({f})")
                ),
                def.synthetic()
                    .map_or(String::new(), |s| format!(" synthetic={s}")),
                if def.instance_of == u32::MAX {
                    String::new()
                } else {
                    format!(" instance_of=#{}", def.instance_of)
                },
            );
        }
        let _ = writeln!(out, "  sources loaded, id -> file:");
        for (src, f) in &files {
            let _ = writeln!(out, "    {src:<4} {f}");
        }
        let moved = self.sources_changed_during_parse(files.values().copied());
        if files.is_empty() {
            // Say what was CHECKED, not what was found.  An empty table means no `use`d
            // library file was loaded, so nothing was re-stat'd — reporting that as "nothing
            // changed" would be the same overstatement this report exists to remove, and it
            // would point the reader at the compiler on no evidence.
            let _ = writeln!(
                out,
                "  no `use`d library file was loaded, so nothing could be re-stat'd — the \
                 divergence is in the stdlib or in the program's own file, and the source \
                 column above says which."
            );
        } else if moved.is_empty() {
            let _ = writeln!(
                out,
                "  none of the {} loaded source(s) above changed during this parse, so the \
                 two passes read the same bytes — this is a compiler-side divergence.",
                files.len()
            );
        } else {
            let _ = writeln!(
                out,
                "  ⚠ {} SOURCE(S) CHANGED DURING THIS PARSE — the two passes did not read the \
                 same bytes, so this is very likely not a compiler bug:",
                moved.len()
            );
            for f in &moved {
                let _ = writeln!(out, "    {f}");
            }
        }
        out
    }

    /// Which of `files` have been written since this parse began?
    ///
    /// Split out from the report so the question has one home and can be exercised without
    /// racing a parse: the report is only reachable by making two passes disagree, which is
    /// the very thing nobody can do on demand here.
    pub(super) fn sources_changed_during_parse<'a>(
        &self,
        files: impl Iterator<Item = &'a str>,
    ) -> Vec<String> {
        let Some(started) = self.pass_started else {
            return Vec::new();
        };
        files
            .filter(|f| {
                // An empty name names nothing (`file_access` would answer for `.`).
                !f.is_empty()
                    && crate::file_access::metadata(f)
                        .and_then(|m| m.modified())
                        // A clock that cannot answer is not evidence of a change: say no.
                        .is_ok_and(|m| m > started)
            })
            .map(str::to_string)
            .collect()
    }

    /// Is `f` the program's own file, by its canonical path?  No `use` loads that file, so no
    /// name of `use_paths` answers for it.
    pub(super) fn is_main_file(&self, f: &str) -> bool {
        self.main_file.is_some_and(|m| {
            !m.is_empty()
                && crate::file_access::plain_canonical_str(m.as_str())
                    == crate::file_access::plain_canonical_str(f)
        })
    }

    pub(super) fn source_loaded_from(&self, f: &str) -> Option<u16> {
        if self.is_main_file(f) {
            return Some(crate::data::MAIN_SOURCE);
        }
        let canonical = crate::file_access::plain_canonical_str(f);
        // Every id that names this file, not just one of them: `use_paths` outlives a
        // single pass (it is the parser's, while `use_names` is reset between the two),
        // so it holds names from the previous pass that this pass has not re-bound yet.
        // Taking the FIRST match out of a `HashMap` and giving up when it happened to be
        // one of those made the answer depend on hash order — the two passes then loaded
        // different files and tripped the H5 cross-pass divergence guard.
        self.use_paths
            .iter()
            .filter(|(_, loaded)| **loaded == canonical)
            .map(|(id, _)| self.data.get_source(id))
            .find(|src| *src != u16::MAX)
    }
}

/// The struct, enum and variant definitions type `t` stores, pushed onto `out`; `false` when
/// it names no concrete type (an untyped `reference`, an unresolved type).
fn type_defs(data: &crate::data::Data, t: &Type, out: &mut Vec<u32>) -> bool {
    match t {
        Type::Reference(d, _) => {
            let known = matches!(
                data.def_type(*d),
                DefType::Struct | DefType::Enum | DefType::EnumValue
            );
            if known {
                out.push(*d);
            }
            known
        }
        Type::Enum(d, _, _)
        | Type::Sorted(d, _, _)
        | Type::Index(d, _, _)
        | Type::Radix(d, _, _)
        | Type::Trie(d, _, _)
        | Type::Hash(d, _, _) => {
            out.push(*d);
            true
        }
        Type::Vector(inner, _)
        | Type::Optional(inner)
        | Type::RefVar(inner)
        | Type::Rewritten(inner) => type_defs(data, inner, out),
        Type::Tuple(items) => items.iter().all(|i| type_defs(data, i, out)),
        Type::Unknown(_) => false,
        _ => true,
    }
}

/// The context of `@FR-F-ParamTuple`'s copy elision: the shadow `p` of a by-value tuple
/// parameter, the bodies pass 2 has read (`done`), and whether the
/// function answers a tuple that could carry a member out (`ret_holds_ref`).
pub(super) struct MemberWalk<'a> {
    pub data: &'a crate::data::Data,
    pub p: u16,
    pub done: &'a std::collections::HashSet<u32>,
    /// The standard library is finished: the walk reads a program's body, not `default/`'s
    /// own.  Its functions are then read as written whether this parser read them or a
    /// cached image supplied them (`done` holds only what this parser's pass 2 read).
    pub stdlib_done: bool,
    pub ret_holds_ref: bool,
}

impl MemberWalk<'_> {
    /// `@FR-F-ParamTuple`'s copy elision: can no program tell the shadow `p` of a by-value tuple
    /// parameter from the caller's tuple — does the finished body `ops` only READ it?  Then the
    /// shadow is seeded as an alias of the parameter and nothing is copied.
    ///
    /// It may not, when any of these holds — each one either writes through a heap member or lets
    /// a member outlive the call:
    /// - a write op, a `&` argument, or a user callee that writes its parameter
    ///   (`callee_param_writes`) takes a place inside a member: `TupleGet(p, _)`, or a local
    ///   bound from one (`x = t.0`, a loop variable over `t.0`), to a fixed point;
    /// - a callee whose body pass 2 has not read yet (`done` lacks it) takes such a place: its
    ///   pass-1 body is not the whole truth, so it is taken to write;
    /// - `p` or such a local is yielded, or returned by a function that answers a tuple with a heap
    ///   member (`ret_holds_ref`) — a returned record or collection is the caller's join to judge
    ///   (`@FR-O-Oracle` copies an answer in an argument's store), a tuple has no such join;
    /// - the body builds a closure, or calls through a fn-ref: a capture is a place this walk does
    ///   not follow.
    ///
    /// A whole rebind (`t = …`) and a member rebind (`t.1 = …`) write the shadow's own slots and
    /// are no reason to copy.  Every unknown errs toward copying: a wrong `true` lets a write reach
    /// the caller, a wrong `false` costs one copy.
    pub(super) fn only_read(&self, ops: &[Value]) -> bool {
        let mut aliases = crate::fxhash::FxHashSet::default();
        loop {
            let before = aliases.len();
            for op in ops {
                collect_member_aliases(op, self.p, &mut aliases);
            }
            if aliases.len() == before {
                break;
            }
        }
        let mut cache = crate::fxhash::FxHashMap::default();
        !ops.iter().any(|op| self.writes(op, &aliases, &mut cache))
    }

    fn writes(
        &self,
        code: &Value,
        aliases: &crate::fxhash::FxHashSet<u16>,
        cache: &mut crate::fxhash::FxHashMap<u32, Vec<bool>>,
    ) -> bool {
        let p = self.p;
        let hit = match code.unspan() {
            Value::Call(fn_nr, args) => {
                let def = self.data.def(*fn_nr);
                let def_body = self.data.body(*fn_nr);
                if def.label().starts_with("n___lambda_") {
                    return true;
                }
                let attrs = def.attributes();
                let first = super::op_writes_first_arg(def.name());
                let second = matches!(def.name(), "OpCopyRecord" | "OpRemove");
                // @PLN249 — a function placed from its header is a user function whose writes
                // are known (its header's), as a finished one's are.
                let placed = self.data.bodied_elsewhere.contains(fn_nr);
                let user = *def_body.code() != Value::Null || placed;
                let finished =
                    self.done.contains(fn_nr) || placed || (self.stdlib_done && def.is_stdlib());
                let callee_writes = if user && finished {
                    super::callee_param_writes(*fn_nr, self.data, cache)
                } else if user {
                    vec![true; args.len()]
                } else {
                    Vec::new()
                };
                args.iter().enumerate().any(|(i, a)| {
                    let by_ref = attrs
                        .get(i)
                        .is_some_and(|at| matches!(at.typedef, Type::RefVar(_)));
                    (by_ref && reaches_member(a, p, aliases, true))
                        || (((i == 0 && first) || (i == 1 && second))
                            && reaches_member(a, p, aliases, false))
                        || (callee_writes.get(i).copied().unwrap_or(false)
                            && reaches_member(a, p, aliases, false))
                })
            }
            Value::CallRef(..) | Value::FnRef(..) | Value::FnRefDnr(_) => true,
            Value::Return(v) => self.ret_holds_ref && reaches_member(v, p, aliases, true),
            Value::Yield(v) => reaches_member(v, p, aliases, true),
            _ => false,
        };
        if hit {
            return true;
        }
        let mut any = false;
        code.unspan().for_each_child(&mut |c| {
            any = any || self.writes(c, aliases, cache);
        });
        any
    }
}

/// Does `v` name a place inside `p`'s members — a `TupleGet(p, _)`, or a local bound from one
/// — or, with `whole`, `p` itself?
fn reaches_member(v: &Value, p: u16, aliases: &crate::fxhash::FxHashSet<u16>, whole: bool) -> bool {
    match v.unspan() {
        Value::TupleGet(t, _) if *t == p => true,
        Value::Var(x) => (*x == p && whole) || aliases.contains(x),
        other => {
            let mut hit = false;
            other.for_each_child(&mut |c| hit |= reaches_member(c, p, aliases, whole));
            hit
        }
    }
}

fn collect_member_aliases(code: &Value, p: u16, aliases: &mut crate::fxhash::FxHashSet<u16>) {
    if let Value::Set(x, val) = code.unspan()
        && *x != p
        && reaches_member(val, p, aliases, true)
    {
        aliases.insert(*x);
    }
    code.unspan()
        .for_each_child(&mut |c| collect_member_aliases(c, p, aliases));
}
