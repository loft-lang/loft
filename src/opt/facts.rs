// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I68 — shared by the native Rust and the C99 generators

//! `@FR-Fact-Engine` — the state the cross-call analyses keep while they look into callees:
//! the memos each one reads, owned by one long-lived handle per writer (`@PLN211` D-fact-1),
//! and the cycle guards of each reach scope.
//!
//! [`Facts`] owns every memo slot so no writer keeps a parallel callee-fact map of its own:
//! unit-wide memos (`unit_stores_written`, `unit_writes`, `unit_inputs`), a stack of per-body
//! slots pushed by [`Facts::enter_fn`] and popped by [`Facts::leave_fn`] (nested helper bodies
//! keep their own slot without disturbing an enclosing body), and an ephemeral `WriteCache` for
//! stores-only walks.

use crate::data::{Data, Definition, Value};
use crate::database::Stores;
use crate::opt::hoist::{InputCache, WriteCache};
use std::collections::{HashMap, HashSet};

/// Which `StoresWritten` / `InPlaceOnly` slot the active walk reads and populates.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum StoresSlot {
    /// Unit-wide (`Cx::callee_inputs`, `Cx::call_keeps_stores`, or a standalone [`Facts::fresh`]).
    #[default]
    Unit,
    /// The innermost active `FnWriter`'s hoist / header / window / view-ptr slot.
    Fn,
    /// The innermost active `FnWriter`'s deferred-copy slot (`@FR-R-DeferredCopy`).
    Deferred,
}

#[derive(Default)]
struct FnScope {
    hoist: HashMap<u32, bool>,
    deferred: HashMap<u32, bool>,
}

#[derive(Default)]
struct Memos {
    unit_stores_written: HashMap<u32, bool>,
    fn_scopes: Vec<FnScope>,
    stores_slot: StoresSlot,
    unit_writes: WriteCache,
    ephemeral_writes: WriteCache,
    use_ephemeral_writes: bool,
    unit_inputs: InputCache,
    inputs_enabled: bool,
    inputs_guard: HashSet<u32>,
    buffer_guard: HashSet<u32>,
}

/// The state of the cross-call analyses, owned by one handle per writer or standalone pass.
pub struct Facts<'m> {
    memos: Memos,
    /// The writes family's cycle guard: the functions whose answer is being worked out.  A
    /// question about one of them answers the kind's cycle answer.
    pub(crate) active: HashSet<u32>,
    /// The buffer-only kind's memo, which its policy keeps empty.
    pub(crate) buffer_only: HashMap<u32, bool>,
    /// The unit's schema (`in_place_set` reads a slot's type from it when `use_schema` is set).
    stores: Option<&'m Stores>,
    use_schema: bool,
    /// @PLN249 B10 — in a per-file build, the file of the function each question is asked for
    /// (innermost last; empty in any other build).  A callee outside it and outside the
    /// standard library is answered as unknown, never from its body: a unit built apart has
    /// only that file's header, so the whole build must not see more (`Facts::ask`).
    homes: Vec<Option<String>>,
}

/// The file a question about `d` is asked from, in a per-file build ([`Facts::set_home`]).
fn home_of(data: &Data, d: u32) -> Option<String> {
    (data.per_file && (d as usize) < data.definitions.len())
        .then(|| data.def(d).position.file.to_string())
}

/// Where an answer came from — what a kind's memo policy may tell apart.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Origin {
    /// A function with no loft body, answered from its declaration.
    Native,
    /// A function already under evaluation in the kind's cycle scope.
    Cycle,
    /// The kind's walk of the body.
    Body,
}

/// The cycle guard a kind's questions share (`@FR-Fact-Kind` (g)).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Scope {
    /// `call_writes_store`, `in_place_only_writer`, `callee_writes`: one guard, so a question
    /// about a function another of them is evaluating gets the cycle answer.
    Writes,
    /// `callee_inputs`, alone.
    Inputs,
    /// `callee_writes_only_its_buffer`, alone.
    BufferOnly,
}

/// One kind of fact about a call (`@FR-Fact-Kind`): what it answers and how; [`Facts::ask`]
/// does the rest.  A kind's `body` is its walk of the function, every question about a callee
/// in it asked through `ask` again.
pub(crate) trait Kind {
    type Fact: Clone;
    /// What a question carries beside the function (the emitter's owned buffers, re-aimed at
    /// each callee by the body that asks).
    type Ctx: ?Sized;
    const SCOPE: Scope;
    /// The memo the kind keeps its answers in, and the key a function's answer has there.
    fn memo<'a>(&self, fx: &'a mut Facts<'_>) -> &'a mut HashMap<u32, Self::Fact>;
    fn key(&self, d: u32) -> u32 {
        d
    }
    /// A number that names no definition.
    fn unknown(&self) -> Self::Fact;
    /// A function with no loft body (NATIVES `declared`).
    fn native(&self, def: &Definition) -> Self::Fact;
    /// A function already under evaluation in the kind's scope (CYCLES `cut`).
    fn on_cycle(&self) -> Self::Fact;
    /// The memo policy: whether this answer, from `origin`, asked with `ctx`, is kept.
    fn keep(&self, origin: Origin, fact: &Self::Fact, ctx: Option<&Self::Ctx>) -> bool;
    fn body(&self, fx: &mut Facts<'_>, data: &Data, d: u32, ctx: Option<&Self::Ctx>) -> Self::Fact;
    /// Every answer computed (not one read from the memo): the rewrite census counts here.
    fn observe(&self, _fact: &Self::Fact) {}
}

impl Facts<'static> {
    /// A handle with every memo empty (`@FR-Fact-One`).
    #[must_use]
    pub fn fresh() -> Facts<'static> {
        Facts {
            memos: Memos::default(),
            active: HashSet::new(),
            buffer_only: HashMap::new(),
            stores: None,
            use_schema: false,
            homes: Vec::new(),
        }
    }

    /// Run a unit-wide hoist/callee-inputs query (`unit_stores_written` + `unit_writes` + schema).
    pub fn unit_hoist<'s, R>(
        &mut self,
        inputs: bool,
        stores: &'s Stores,
        f: impl FnOnce(&mut Facts<'s>) -> R,
    ) -> R {
        self.with_stores(Some(stores), |fx| {
            fx.run_scoped(StoresSlot::Unit, false, inputs, true, f)
        })
    }

    /// Run a function-body hoist query (`FnScope::hoist` + `unit_writes` + optional `unit_inputs`
    /// + schema).
    pub fn fn_hoist<'s, R>(
        &mut self,
        inputs: bool,
        stores: &'s Stores,
        f: impl FnOnce(&mut Facts<'s>) -> R,
    ) -> R {
        self.with_stores(Some(stores), |fx| {
            fx.run_scoped(StoresSlot::Fn, false, inputs, true, f)
        })
    }

    fn with_stores<'s, R>(
        &mut self,
        stores: Option<&'s Stores>,
        f: impl FnOnce(&mut Facts<'s>) -> R,
    ) -> R {
        let mut scoped = Facts {
            memos: std::mem::take(&mut self.memos),
            active: std::mem::take(&mut self.active),
            buffer_only: std::mem::take(&mut self.buffer_only),
            stores,
            use_schema: stores.is_some(),
            homes: std::mem::take(&mut self.homes),
        };
        let r = f(&mut scoped);
        self.memos = scoped.memos;
        self.active = scoped.active;
        self.buffer_only = scoped.buffer_only;
        self.homes = scoped.homes;
        r
    }
}

impl<'m> Facts<'m> {
    /// The function `d` the next questions are asked for: in a per-file build their answers
    /// read only its own file's bodies and the standard library's (`Facts::ask`).
    pub fn set_home(&mut self, data: &Data, d: u32) {
        self.homes = vec![home_of(data, d)];
    }

    /// Is `d`'s body out of sight of the function the question is asked for?  A function placed
    /// from a header has its body in another unit; in a per-file build, so does one of another
    /// file, whose unit is compiled apart (@PLN249 B10).
    fn out_of_sight(&self, data: &Data, d: u32) -> bool {
        if data.bodied_elsewhere.contains(&d) {
            return true;
        }
        let Some(Some(home)) = self.homes.last() else {
            return false;
        };
        let def = data.def(d);
        !def.is_stdlib() && def.position.file.as_str() != home.as_str()
    }
    /// Push a fresh per-body memo frame when entering a function writer.
    pub fn enter_fn(&mut self, data: &Data, d: u32) {
        self.memos.fn_scopes.push(FnScope::default());
        self.homes.push(home_of(data, d));
    }

    /// Pop the innermost per-body memo frame when leaving a function writer.
    pub fn leave_fn(&mut self) {
        let popped = self.memos.fn_scopes.pop();
        self.homes.pop();
        debug_assert!(
            popped.is_some(),
            "Facts::leave_fn without matching enter_fn"
        );
    }

    fn run_scoped<R>(
        &mut self,
        slot: StoresSlot,
        ephemeral_writes: bool,
        inputs: bool,
        schema: bool,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let prev_slot = self.memos.stores_slot;
        let prev_ephemeral = self.memos.use_ephemeral_writes;
        let prev_inputs = self.memos.inputs_enabled;
        let prev_schema = self.use_schema;
        let saved_active = std::mem::take(&mut self.active);
        let saved_inputs = std::mem::take(&mut self.memos.inputs_guard);
        let saved_buffer = std::mem::take(&mut self.memos.buffer_guard);
        let saved_bo = std::mem::take(&mut self.buffer_only);
        let saved_ew = if ephemeral_writes {
            std::mem::take(&mut self.memos.ephemeral_writes)
        } else {
            WriteCache::default()
        };
        self.memos.stores_slot = slot;
        self.memos.use_ephemeral_writes = ephemeral_writes;
        self.memos.inputs_enabled = inputs;
        self.use_schema = schema;
        let r = f(self);
        if ephemeral_writes {
            self.memos.ephemeral_writes = saved_ew;
        }
        self.buffer_only = saved_bo;
        self.memos.buffer_guard = saved_buffer;
        self.memos.inputs_guard = saved_inputs;
        self.active = saved_active;
        self.use_schema = prev_schema;
        self.memos.inputs_enabled = prev_inputs;
        self.memos.use_ephemeral_writes = prev_ephemeral;
        self.memos.stores_slot = prev_slot;
        r
    }

    /// Run a unit-wide stores-written query (`unit_stores_written` alone).
    pub fn unit_stores<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        self.run_scoped(StoresSlot::Unit, true, false, false, f)
    }

    /// Run a function-body stores-written query (`FnScope::hoist` alone).
    pub fn fn_stores<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        self.run_scoped(StoresSlot::Fn, true, false, false, f)
    }

    /// Run a deferred-copy stores-written query (`FnScope::deferred` alone).
    pub fn deferred_stores<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        self.run_scoped(StoresSlot::Deferred, true, false, false, f)
    }

    /// Run `f` with the schema suppressed (`stores == None`) and restore it afterwards.
    pub(crate) fn without_schema<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        let prev = self.use_schema;
        self.use_schema = false;
        let r = f(self);
        self.use_schema = prev;
        r
    }

    /// The active `StoresWritten` / `InPlaceOnly` memo slot.
    pub(crate) fn stores_written_mut(&mut self) -> &mut HashMap<u32, bool> {
        match self.memos.stores_slot {
            StoresSlot::Unit => &mut self.memos.unit_stores_written,
            StoresSlot::Fn => {
                &mut self
                    .memos
                    .fn_scopes
                    .last_mut()
                    .expect("Facts::Fn slot asked outside enter_fn")
                    .hoist
            }
            StoresSlot::Deferred => {
                &mut self
                    .memos
                    .fn_scopes
                    .last_mut()
                    .expect("Facts::Deferred slot asked outside enter_fn")
                    .deferred
            }
        }
    }

    /// The active `Writes` memo slot.
    pub(crate) fn writes_mut(&mut self) -> &mut WriteCache {
        if self.memos.use_ephemeral_writes {
            &mut self.memos.ephemeral_writes
        } else {
            &mut self.memos.unit_writes
        }
    }

    /// Whether callee-inputs queries are enabled for this walk.
    #[must_use]
    pub(crate) fn has_inputs(&self) -> bool {
        self.memos.inputs_enabled
    }

    /// The callee-inputs memo of a walk that keeps one (`hoistable` asks only when it does).
    pub(crate) fn inputs(&mut self) -> &mut InputCache {
        assert!(
            self.memos.inputs_enabled,
            "callee inputs asked of a walk that keeps none"
        );
        &mut self.memos.unit_inputs
    }

    /// The schema of the active walk, when enabled.
    #[must_use]
    pub(crate) fn schema(&self) -> Option<&'m Stores> {
        self.use_schema.then_some(self.stores).flatten()
    }

    /// `@FR-Fact-Engine` — kind `k`'s answer for function `d`: the memo's when it has one;
    /// otherwise the kind's unknown, native or cycle answer, or its walk of the body under the
    /// kind's cycle guard — counted (`Kind::observe`) and kept as the kind's policy says.
    pub(crate) fn ask<K: Kind>(
        &mut self,
        k: &K,
        data: &Data,
        d: u32,
        ctx: Option<&K::Ctx>,
    ) -> K::Fact {
        if (d as usize) >= data.definitions.len() || self.out_of_sight(data, d) {
            if std::env::var_os("LOFT_PROBE_ASK").is_some() && (d as usize) < data.definitions.len() {
                eprintln!("ask {} {} OutOfSight file={}", std::any::type_name::<K>().rsplit("::").next().unwrap_or(""), data.def(d).name, data.def(d).position.file);
            }
            return k.unknown();
        }
        if let Some(f) = k.memo(self).get(&k.key(d)) {
            return f.clone();
        }
        let def = data.def(d);
        let (origin, fact) = if matches!(def.code(), Value::Null) {
            (Origin::Native, k.native(def))
        } else if !self.guard(K::SCOPE).insert(d) {
            (Origin::Cycle, k.on_cycle())
        } else {
            let f = k.body(self, data, d, ctx);
            self.guard(K::SCOPE).remove(&d);
            (Origin::Body, f)
        };
        k.observe(&fact);
        if std::env::var_os("LOFT_PROBE_ASK").is_some() {
            eprintln!("ask {} {} {:?} file={}", std::any::type_name::<K>().rsplit("::").next().unwrap_or(""), def.name, origin, def.position.file);
        }
        if k.keep(origin, &fact, ctx) {
            k.memo(self).insert(k.key(d), fact.clone());
        }
        fact
    }

    fn guard(&mut self, s: Scope) -> &mut HashSet<u32> {
        match s {
            Scope::Writes => &mut self.active,
            Scope::Inputs => &mut self.memos.inputs_guard,
            Scope::BufferOnly => &mut self.memos.buffer_guard,
        }
    }

    /// Run `f` with an EMPTY cycle guard and put the current one back after: the walks that
    /// start a guard of their own (a top-level question asked from inside another walk) keep
    /// doing so.
    pub(crate) fn fresh_guard<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        let saved = std::mem::take(&mut self.active);
        let r = f(self);
        self.active = saved;
        r
    }
}

/// The whole-program fixpoint every `solve` kind runs on (a core module, so the core-layer
/// analyses reach it too).
pub(crate) use crate::fixpoint::{Fixpoint, solve};
