// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I68 — Native Rust generator: the interpreter adopting a compiled library artifact

//! The interpreter's side of a compiled library artifact: whether one on disk was built for
//! this program (`artifact_matches_layout`), routing a library's calls to the bodies it
//! carries ([`mark_exports`], [`probe_and_mark_exports`]), and the [`HOST_TABLE`] through
//! which the artifact reaches this interpreter (its coroutines and function values).
//! Building an artifact is the C backend's (`c::hosted::build_artifact`); the key both use
//! is `opt::native_key`.

use crate::components::component_fingerprint;
use crate::data::Data;
use crate::database::Stores;
#[cfg(feature = "native-extensions")]
use crate::host_abi::LAYOUT_FP_SYMBOL;
use crate::host_abi::{HOST_ABI, HostTable, LibArg};
use crate::keys::DbRef;
use crate::opt::native_key::{
    artifact_sources, auto_cdylib_stem, contributing_fingerprint, generation_switches,
    library_export_set, mix_fp, platform_cdylib_name, source_newer_than,
};
use std::collections::HashSet;

/// @PLN11 Arc N / N3 — mark a library's functions for native dispatch.  Of the
/// `candidates` (a library's functions — e.g. all functions from a `use`d
/// library's source), the **shared-store-dispatchable** subset has its
/// `def.native` set to the bridge symbol `loft_shared_<name>`.  Returns that
/// subset (the cdylib export set).
///
/// This is the hook that turns a *normal* library function (a body, no
/// hand-written `#native`) into a native-dispatched one: once `def.native` is set,
/// `byte_code` routes every call to it through `OpStaticCall` (codegen.rs), the
/// stub is registered by `register_native_stubs`, and `wire_shared_native_fns`
/// wires the real bridge after the cdylib loads.  **Call before `byte_code`.**
pub fn mark_native_exports(data: &mut Data, candidates: &HashSet<u32>) -> HashSet<u32> {
    let exportable: HashSet<u32> = crate::native_gate::shared_store_dispatchable(data)
        .intersection(candidates)
        .copied()
        .collect();
    mark_exports(data, &exportable);
    exportable
}

/// @PLN11 Arc N / N3 (Step 2) — set `def.native = "loft_shared_<name>"` on each
/// function in `export` (which `byte_code` then routes through `OpStaticCall`).
/// Split out from [`mark_native_exports`] so the **build-before-mark** flow can
/// mark *only after* the cdylib compiles — a build failure simply never marks, so
/// the library interprets (Step 2's invariant: a library that can't compile native
/// silently interprets, no `exit`, no `OpStaticCall` to an unbuilt symbol).
pub fn mark_exports(data: &mut Data, export: &HashSet<u32>) {
    for &d in export {
        let sym = bridge_symbol(data, export, d);
        data.def_mut(d).native = sym;
    }
}

/// The symbol the library artifact built for `export` exports `d`'s bridge under — the same
/// name the cdylib wrapper is written with, or `wire_shared_native_fns`' dlsym misses it.
/// Named over the LIBRARY's export set, not this program's definitions, because the artifact
/// is adopted by programs other than the one that built it (loft#2180).
fn bridge_symbol(data: &Data, export: &HashSet<u32>, d: u32) -> String {
    format!(
        "loft_shared_{}",
        crate::opt::names::library_bridge_ident(data, export, d)
    )
}

/// What proving a built cdylib against the process turned up.
#[derive(Debug, Default, Clone)]
pub struct BridgeProbe {
    /// Functions whose bridge symbol resolved — the ones actually marked.
    pub marked: usize,
    /// Original names of the functions left interpreting, sorted.  Empty when
    /// every export resolved.
    pub unresolved: Vec<String>,
    /// True when the artifact itself could not be `dlopen`ed, so none of its
    /// exports resolve.
    pub not_loaded: bool,
    /// @PLN199 G0b-2 — the key of a type or function the artifact names and this program
    /// does not have: it is refused, and none of its exports is marked.
    pub refused: Option<String>,
}

impl BridgeProbe {
    /// True when the whole export set is dispatching natively — nothing fell
    /// back to the interpreter.
    #[must_use]
    pub fn complete(&self) -> bool {
        !self.not_loaded && self.unresolved.is_empty()
    }
}

/// Load the cdylib at `so`, and mark for native dispatch exactly those functions
/// of `export` whose bridge symbol it really exports.
///
/// [`mark_exports`] marks the whole set on the strength of the BUILD having
/// succeeded.  That is a proxy, and it fails in both directions (loft#831): a
/// cdylib can build cleanly and still not load — linked against a different
/// `libloft.rlib`, missing a system library, or replaced by a concurrent build
/// between the freshness check and the load.  `byte_code` has by then emitted
/// `OpStaticCall` to a symbol that will never be wired, and the panic stub in
/// `compile.rs` takes the program down at the first call — even though the loft
/// body it was compiled from is sitting right there in the same process.
///
/// So ask the question whose answer is the one that matters, at the moment the
/// answer is still actionable: load the artifact and `dlsym` each bridge.  A
/// symbol that does not resolve leaves its function unmarked, which is precisely
/// the documented fallback for a library that cannot compile native — it
/// interprets, byte-identically.  Loading here also PINS the image for the
/// process, so pruning or rebuilding by a concurrent `loft` cannot invalidate
/// the decision after it is made.
pub fn probe_and_mark_exports(
    data: &mut Data,
    stores: &Stores,
    export: &HashSet<u32>,
    so: &std::path::Path,
) -> BridgeProbe {
    let mut probe = BridgeProbe::default();
    let all = |data: &Data| -> Vec<String> {
        let mut v: Vec<String> = export
            .iter()
            .map(|&d| data.def(d).original_name().clone())
            .collect();
        v.sort_unstable();
        v
    };
    if !crate::c_libs::load_cdylib(&so.to_string_lossy()) {
        // `load_cdylib` has already printed the classified dlopen diagnostic.
        probe.not_loaded = true;
        probe.unresolved = all(data);
        return probe;
    }
    // @PLN199 G0b-2 — an artifact names its types and functions by key; one that names a key
    // this program lacks is never marked, so its functions interpret rather than reach a
    // bridge that cannot run.
    let ids = crate::lib_ids::HostIds::new(data, stores);
    if init_one(so, (&raw const ids).cast()) == Some(0) {
        probe.refused = Some(ids.take_missing().unwrap_or_default());
        probe.unresolved = all(data);
        return probe;
    }
    // Named over the WHOLE export set, then marked one by one: `mark_exports` over the
    // resolvable subset would name them over that subset, and a pair one of whose members did
    // not resolve would lose the suffix the artifact was built with.
    let mut resolvable: Vec<(u32, String)> = Vec::new();
    for &d in export {
        let sym = bridge_symbol(data, export, d);
        if crate::c_libs::bridge_symbol_resolves(&sym) {
            resolvable.push((d, sym));
        } else {
            probe.unresolved.push(data.def(d).original_name().clone());
        }
    }
    probe.unresolved.sort_unstable();
    probe.marked = resolvable.len();
    for (d, sym) in resolvable {
        data.def_mut(d).native = sym;
    }
    probe
}

/// @PLN199 G0b-2 — hand the library cdylib at `path` this host's table and `ids` (its
/// `loft_shared_init`), and answer what it says: 1 accepted, 0 refused, `None` when it
/// cannot be opened or has no such entry.  Opens it by path — a handle on an image already
/// loaded, which `c_libs::load_cdylib` keeps.
#[cfg(feature = "native-extensions")]
pub(crate) fn init_one(path: &std::path::Path, ids: *const std::ffi::c_void) -> Option<u32> {
    type InitFn = unsafe extern "C" fn(*const HostTable, *const std::ffi::c_void) -> u32;
    let lib = unsafe { crate::c_libs::open_library(&path.to_string_lossy()) }.ok()?;
    let init: libloading::Symbol<InitFn> = unsafe { lib.get(b"loft_shared_init\0") }.ok()?;
    Some(unsafe { init(&raw const HOST_TABLE, ids) })
}

#[cfg(not(feature = "native-extensions"))]
pub(crate) fn init_one(_path: &std::path::Path, _ids: *const std::ffi::c_void) -> Option<u32> {
    None
}

/// @PLN11 Arc N / N3 — mark a `use`d library's **public API** functions native.
///
/// **Invariant:** a dispatch target is a function the consuming script can directly
/// *name and `Call`* — a top-level, user-named, `pub` function owned by the package
/// at `pkg_dir` (by `def.position().file` prefix — the same ownership guard the
/// manifest path uses).  [`mark_native_exports`] then marks the
/// shared-store-dispatchable subset.
///
/// The candidate filter must exclude **synthetic** functions, not just lambdas: a
/// `pub fn`'s parse sprays `pub_visible` over every def it creates (`parser/mod.rs`),
/// so a nested lambda (`__lambda_<fn>_<k>`) is also `pub_visible` — but it is a *fn-ref*
/// target the script cannot name, never a direct-`Call` dispatch target.  The
/// `__`-prefix is the codebase's synthetic-name convention (same marker
/// `native_gate` uses for synthetic params), so excluding it covers the whole class
/// of compiler-generated functions, not the lambda instance.  (Private helpers are
/// already excluded by `pub_visible`; they ride into the cdylib as reachable deps.)
pub fn mark_library_native(data: &mut Data, pkg_dir: &str) -> HashSet<u32> {
    let export = library_export_set(data, pkg_dir);
    mark_exports(data, &export);
    export
}

/// The table this process hands to every library cdylib it loads.
pub static HOST_TABLE: HostTable = HostTable {
    abi: HOST_ABI,
    coroutine_adopt: host_coroutine_adopt,
    coroutines: HOST_COROUTINES,
    call_ref: host_call_ref,
    type_id: crate::lib_ids::host_type_id,
    fn_id: crate::lib_ids::host_fn_id,
    hosted: &HOSTED_TABLE,
};

/// `@PLN206 P4` — the stores a hosted C unit works on are this interpreter's: the table it
/// indexes, and the two acts it leaves to the interpreter.
pub static HOSTED_TABLE: crate::host_abi::HostedTable = crate::host_abi::HostedTable {
    table: hosted_table,
    store_new: hosted_store_new,
    store_free: hosted_store_free,
    store_tail: crate::store::HOST_STORE_TAIL as u32,
    source_dir: hosted_source_dir,
    gen_adopt: hosted_gen_adopt,
    pause: &crate::debugger::INTERRUPT,
    handover: hosted_handover,
    cx_of: hosted_cx_of,
    component: hosted_component,
    walk: hosted_walk,
    walk_peer: hosted_walk_peer,
    log: hosted_log,
    log_on: hosted_log_on,
};

/// The bytes a unit hands over for one call, as text.
///
/// # Safety
/// `p` addresses `len` bytes that live as long as the call; null only with `len` 0.
unsafe fn unit_text<'a>(p: *const u8, len: usize) -> std::borrow::Cow<'a, str> {
    if len == 0 {
        return "".into();
    }
    String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p, len) })
}

/// `HostedTable::log`.
unsafe extern "C" fn hosted_log(
    stores: *mut Stores,
    sev: u32,
    msg: *const u8,
    msg_len: usize,
    file: *const u8,
    file_len: usize,
    line: u32,
) {
    // SAFETY: the `Stores` the bridge call was handed, live for the call, and the unit's texts.
    let (stores, msg, file) = unsafe {
        (
            &mut *stores,
            unit_text(msg, msg_len),
            unit_text(file, file_len),
        )
    };
    let sev = crate::logger::Severity::from_nr(i64::from(sev));
    stores.log(sev, &file, line, &msg);
}

/// `HostedTable::log_on`.
unsafe extern "C" fn hosted_log_on(
    stores: *mut Stores,
    sev: u32,
    file: *const u8,
    file_len: usize,
) -> u32 {
    // SAFETY: as in `hosted_log`.
    let (stores, file) = unsafe { (&*stores, unit_text(file, file_len)) };
    let sev = crate::logger::Severity::from_nr(i64::from(sev));
    u32::from(stores.log_on(sev, &file))
}

/// `HostedTable::walk` — a move of a vector unit `unit` made, told to this context's walks and
/// every other unit's; for a reorder, 1 when one of them walks the vector (`@FR-C-Own`,
/// loft#2843).
unsafe extern "C" fn hosted_walk(
    stores: *mut Stores,
    unit: *mut std::ffi::c_void,
    call: *const crate::walks::WalkCall,
) -> i64 {
    // SAFETY: the `Stores` the bridge call was handed, live for the call, and the unit's call.
    let (stores, c) = unsafe { (&mut *stores, &*call) };
    i64::from(crate::walks::moved(
        &mut stores.allocations,
        c,
        unit as usize,
    ))
}

/// `HostedTable::walk_peer` — unit `unit`'s walk table joins this context's peers.
unsafe extern "C" fn hosted_walk_peer(
    stores: *mut Stores,
    unit: *mut std::ffi::c_void,
    live: *const u32,
    apply: crate::walks::PeerApply,
) {
    // SAFETY: the `Stores` the bridge call was handed, live for the call.
    let stores = unsafe { &mut *stores };
    crate::walks::add_peer(&mut stores.allocations, unit as usize, live as usize, apply);
}

/// `HostedTable::component` — where this loft finds the component library `file`.  Each answer
/// is kept for the process, so the pointer handed out stays valid: a component does not move
/// under a running program, and there are a handful.
unsafe extern "C" fn hosted_component(
    file: *const u8,
    len: usize,
    out_len: *mut usize,
) -> *const u8 {
    static FOUND: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, Option<&'static str>>>,
    > = std::sync::OnceLock::new();
    // SAFETY: the unit's file name, `len` bytes, valid for this call.
    let name =
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(file, len) }).into_owned();
    let map = FOUND.get_or_init(Default::default);
    let mut map = map
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let found = *map.entry(name.clone()).or_insert_with(|| {
        crate::components::path_of_file(&name).map(|p| &*Box::leak(p.into_boxed_str()))
    });
    match found {
        Some(p) => {
            // SAFETY: the unit's answer slot.
            unsafe { *out_len = p.len() };
            p.as_ptr()
        }
        None => std::ptr::null(),
    }
}

/// `HostedTable::cx_of` — the unit's store context for the `Stores` of the calling thread.
unsafe extern "C" fn hosted_cx_of(
    stores: *mut Stores,
    unit: *const std::ffi::c_void,
    make: unsafe extern "C" fn() -> *mut std::ffi::c_void,
    end: unsafe extern "C" fn(*mut std::ffi::c_void),
) -> *mut std::ffi::c_void {
    // SAFETY: the `Stores` the bridge call was handed, live for the call.
    let stores = unsafe { &mut *stores };
    stores.hosted_cx.of(unit, make, end)
}

/// `HostedTable::handover` — the interpreter running this bridge call takes the routine over.
unsafe extern "C" fn hosted_handover(
    stores: *mut Stores,
    key: *const u8,
    key_len: usize,
    scope: u32,
    entries: *const crate::host_abi::HandoverEntry,
    n: u32,
) -> u32 {
    // SAFETY: the `Stores` the bridge call was handed, live for the call.
    let state = unsafe { stores.as_ref() }.map_or(std::ptr::null_mut(), |s| {
        s.host_state.cast::<crate::state::State>()
    });
    if state.is_null() {
        return 0;
    }
    // SAFETY: the unit's key bytes and its entry array, valid for this call.
    let key = unsafe { std::slice::from_raw_parts(key, key_len) };
    let entries = unsafe { std::slice::from_raw_parts(entries, n as usize) };
    let Ok(key) = std::str::from_utf8(key) else {
        return 0;
    };
    u32::from(unsafe { (*state).accept_handover(key, scope as u16, entries) })
}

/// A generator a hosted unit made, driven by the interpreter (`@PLN206`): each step runs the
/// unit's frame to its next `yield` (`loft_shared_gen_next`), and the handle's release gives the
/// frame back (`loft_shared_gen_free`).
struct HostedGen {
    stores: *mut Stores,
    slot: u32,
    kind: u32,
    next: crate::host_abi::GenNext,
    free: crate::host_abi::GenFree,
    ended: bool,
}

impl HostedGen {
    fn step(&mut self, stores: &mut Stores) -> Option<LibArg> {
        if self.ended {
            return None;
        }
        let mut out = LibArg::ZERO;
        // SAFETY: the unit's own step for its own frame, on the stores it works on.
        if unsafe { (self.next)(stores, self.slot, self.kind, &raw mut out) } == 0 {
            self.ended = true;
            return None;
        }
        Some(out)
    }
}

impl crate::coroutine_host::LoftCoroutine for HostedGen {
    fn next_i64(&mut self, stores: &mut Stores) -> i64 {
        self.step(stores)
            .map_or(crate::coroutine_host::COROUTINE_EXHAUSTED, |a| a.scalar)
    }

    fn next_text(&mut self, stores: &mut Stores) -> String {
        match self.step(stores) {
            Some(a) if a.text_len == crate::host_abi::TEXT_NULL_LEN => {
                crate::text_null::null_string()
            }
            Some(a) if !a.text_ptr.is_null() => {
                // SAFETY: the unit's yielded bytes, valid until its next step.
                let b = unsafe { std::slice::from_raw_parts(a.text_ptr, a.text_len) };
                String::from_utf8_lossy(b).into_owned()
            }
            _ => crate::text_null::null_string(),
        }
    }

    fn next_dbref(&mut self, stores: &mut Stores) -> DbRef {
        self.step(stores).map_or(DbRef::NULL, |a| a.dbref)
    }

    fn done(&self) -> bool {
        self.ended
    }
}

impl Drop for HostedGen {
    fn drop(&mut self) {
        // SAFETY: the interpreter's stores the frame was made on, alive while it runs.
        unsafe { (self.free)(self.stores, self.slot) };
    }
}

/// `HostedTable::gen_adopt`.
unsafe extern "C" fn hosted_gen_adopt(
    stores: *mut Stores,
    slot: u32,
    kind: u32,
    next: crate::host_abi::GenNext,
    free: crate::host_abi::GenFree,
    ret: *mut LibArg,
) {
    let coro: Box<dyn crate::coroutine_host::LoftCoroutine> = Box::new(HostedGen {
        stores,
        slot,
        kind,
        next,
        free,
        ended: false,
    });
    // SAFETY: as `hosted_table`; `Stores` is the `UnsafeCell`'s only field.
    let cell = unsafe { &*(stores.cast::<std::cell::UnsafeCell<Stores>>()) };
    let handle = crate::coroutine_host::alloc_coroutine_held(cell, coro);
    // SAFETY: the bridge's answer slot.
    unsafe { (*ret).dbref = handle };
    let stores = unsafe { &mut *stores };
    stores.hosted_view = crate::host_abi::TableView::of(stores);
}

/// The program's directory, for a hosted unit's `source_dir()` and its relative paths.
unsafe extern "C" fn hosted_source_dir(
    stores: *mut Stores,
    len: *mut usize,
    relative: *mut u32,
) -> *const u8 {
    // SAFETY: as `hosted_table`.
    let stores = unsafe { &*stores };
    unsafe {
        *len = stores.source_dir.len();
        *relative = u32::from(stores.program_relative);
    }
    stores.source_dir.as_ptr()
}

/// The table's address and length, and the store counter, for a hosted unit's `loft_stores`.
unsafe extern "C" fn hosted_table(stores: *mut Stores, n: *mut u32, serial: *mut u64) -> *mut u8 {
    // SAFETY: the unit calls this only inside a bridge call, with the `Stores` it was handed.
    let stores = unsafe { &mut *stores };
    unsafe {
        *n = stores.allocations.len() as u32;
        *serial = stores.stores_allocated;
    }
    stores.allocations.as_mut_ptr().cast()
}

/// A store for the unit's `loft_store_make`: live, counted, no record yet.
unsafe extern "C" fn hosted_store_new(stores: *mut Stores) -> u32 {
    // SAFETY: as `hosted_table`.
    let stores = unsafe { &mut *stores };
    let nr = u32::from(stores.null_named("__hosted").store_nr);
    stores.hosted_view = crate::host_abi::TableView::of(stores);
    nr
}

/// The unit's `loft_free_ref`, past its own checks: the interpreter's release.
unsafe extern "C" fn hosted_store_free(stores: *mut Stores, nr: u32) {
    // SAFETY: as `hosted_table`.
    let stores = unsafe { &mut *stores };
    let r = DbRef {
        store_nr: nr as u16,
        rec: 0,
        pos: 0,
    };
    stores.free_named(&r, "__hosted");
    stores.hosted_view = crate::host_abi::TableView::of(stores);
}

/// @PLN199 D2 / D3 — the host's coroutine table as a library cdylib sees it: the runtime's
/// own (`CoroutineHost::HERE`) for a compiled generator, and the interpreter running this
/// thread's bridge call for one of the interpreter's (`COROUTINE_STORE`), which a library is
/// handed only through such a call.
pub(crate) const HOST_COROUTINES: crate::coroutine_host::CoroutineHost =
    crate::coroutine_host::CoroutineHost {
        alloc_held: crate::coroutine_host::alloc_coroutine_held,
        alloc: crate::coroutine_host::alloc_coroutine,
        retain: host_coroutine_retain,
        free: host_coroutine_free,
        next_i64: host_coroutine_next_i64,
        next_into: crate::coroutine_host::coroutine_next_into,
        next_dbref: host_coroutine_next_dbref,
        next_text: host_coroutine_next_text,
        exhausted: host_coroutine_exhausted,
    };

/// The interpreter an interpreted generator handle belongs to, or `None` for a compiled one.
pub(crate) fn interpreter_for(
    gen_ref: DbRef,
    stores: &Stores,
) -> Option<&'static mut crate::state::State> {
    if gen_ref.store_nr != crate::database::COROUTINE_STORE {
        return None;
    }
    let state = stores.host_state.cast::<crate::state::State>();
    assert!(
        !state.is_null(),
        "an interpreted generator was advanced from compiled code outside a call from the \
         interpreter"
    );
    Some(unsafe { &mut *state })
}

pub(crate) fn host_coroutine_next_i64(gen_ref: DbRef, stores: &mut Stores) -> i64 {
    let Some(st) = interpreter_for(gen_ref, stores) else {
        return crate::coroutine_host::coroutine_next_i64(gen_ref, stores);
    };
    // A one-byte yield is a boolean's storage byte; anything else an `i64` image.
    let yielded = st.advance_for_native(gen_ref);
    let v = yielded.as_slice();
    match v.len() {
        0 => crate::coroutine_host::COROUTINE_EXHAUSTED,
        1 => i64::from(v[0]),
        _ => i64::from_ne_bytes(v[..8].try_into().unwrap_or_default()),
    }
}

pub(crate) fn host_coroutine_next_dbref(gen_ref: DbRef, stores: &mut Stores) -> DbRef {
    let Some(st) = interpreter_for(gen_ref, stores) else {
        return crate::coroutine_host::coroutine_next_dbref(gen_ref, stores);
    };
    let yielded = st.advance_for_native(gen_ref);
    let v = yielded.as_slice();
    if v.len() < std::mem::size_of::<DbRef>() {
        DbRef::NULL
    } else {
        unsafe { std::ptr::read_unaligned(v.as_ptr().cast::<DbRef>()) }
    }
}

pub(crate) fn host_coroutine_next_text(gen_ref: DbRef, stores: &mut Stores) -> String {
    let Some(st) = interpreter_for(gen_ref, stores) else {
        return crate::coroutine_host::coroutine_next_text(gen_ref, stores);
    };
    // The interpreter yields a `Str` into its own memory; the compiled consumer owns a copy.
    let yielded = st.advance_for_native(gen_ref);
    let v = yielded.as_slice();
    if v.len() < std::mem::size_of::<crate::keys::Str>() {
        return crate::text_null::null_string();
    }
    let s = unsafe { std::ptr::read_unaligned(v.as_ptr().cast::<crate::keys::Str>()) };
    crate::text_null::own(s.str())
}

pub(crate) fn host_coroutine_exhausted(gen_ref: DbRef, stores: &Stores) -> bool {
    match interpreter_for(gen_ref, stores) {
        Some(st) => st.coroutine_exhausted(&gen_ref),
        None => crate::coroutine_host::coroutine_is_exhausted(gen_ref, stores),
    }
}

pub(crate) fn host_coroutine_retain(gen_ref: DbRef, stores: &mut Stores) -> DbRef {
    match interpreter_for(gen_ref, stores) {
        Some(st) => st.coroutine_retain(gen_ref),
        None => crate::coroutine_host::coroutine_retain(gen_ref, stores),
    }
}

pub(crate) fn host_coroutine_free(gen_ref: DbRef, stores: &mut Stores) {
    match interpreter_for(gen_ref, stores) {
        Some(st) => st.free_coroutine(&gen_ref),
        None => crate::coroutine_host::free_native_coroutine(gen_ref, stores),
    }
}

/// [`HostTable::call_ref`] — the interpreter is the one `State::invoke_native` recorded for
/// this thread's bridge call, or, on a compiled library's own worker thread, one made over
/// that worker's stores (`parallel::with_worker_state`).
pub(crate) unsafe extern "C" fn host_call_ref(
    stores: *mut Stores,
    d_nr: u32,
    closure: *const LibArg,
    args: *const LibArg,
    n: usize,
    ret: *mut LibArg,
) {
    let args = unsafe { std::slice::from_raw_parts(args, n) };
    let closure = unsafe { (*closure).dbref };
    // SAFETY: the `Stores` the bridge call was handed, or null on a worker of the library.
    let state = unsafe { stores.as_ref() }.map_or(std::ptr::null_mut(), |s| {
        s.host_state.cast::<crate::state::State>()
    });
    // A halt the call makes (a reorder under a walk, `@FR-I-Position`) is a panic, which must
    // not unwind into the unit's C frames: the hook has printed it, and the run ends with the
    // status an uncaught panic gives, as the same program in one unit does.
    let call = std::panic::AssertUnwindSafe(|| {
        if state.is_null() {
            // A compiled library's own `par` worker: no interpreter runs on this thread, so
            // one is made over the worker's stores for the call.
            crate::parallel::with_worker_state(unsafe { &mut *stores }, |st| {
                st.call_back(d_nr, closure, args)
            })
        } else {
            unsafe { (*state).call_back(d_nr, closure, args) }
        }
    });
    let Ok(result) = std::panic::catch_unwind(call) else {
        std::process::exit(101);
    };
    // The call made and freed stores: a hosted unit reads the table again from this view
    // (`loft_host_sync`), which only the interpreter keeps current.
    let stores = unsafe { &mut *stores };
    stores.hosted_view = crate::host_abi::TableView::of(stores);
    unsafe { *ret = result };
}

/// [`HostTable::coroutine_adopt`] — the generator's frame takes holds on its argument stores
/// in the host's table (`@FR-G-Arg-Rebind`), exactly as a `--native` caller's
/// `alloc_coroutine_held` does in its own.  The box was allocated in the cdylib by the same
/// system allocator this process frees with.
pub(crate) unsafe extern "C" fn host_coroutine_adopt(
    stores: *mut Stores,
    coro: *mut std::ffi::c_void,
    ret: *mut LibArg,
) {
    let coro: Box<Box<dyn crate::coroutine_host::LoftCoroutine>> =
        unsafe { Box::from_raw(coro.cast()) };
    let cell = unsafe { &*(stores.cast::<std::cell::UnsafeCell<Stores>>()) };
    let handle = crate::coroutine_host::alloc_coroutine_held(cell, *coro);
    unsafe { (*ret).dbref = handle };
}

/// #461 — a digest of the type-table LAYOUT a cdylib would be built against:
/// the index → (name, size, align) mapping, in order.  Two contexts with the
/// same digest assign every type the same index, so a cdylib's hardcoded
/// `db_tp` indices stay valid when reused across them; a different digest means
/// the indices would resolve to the wrong type and the cdylib must be rebuilt.
/// The type layout an already-built artifact declares, or `None` when it does not
/// say (a hand-written `#native` cdylib, or one generated before loft#717).
///
/// Opening the library to ask is safe in a way that USING it is not: the symbol is
/// a constant-returning `extern "C" fn() -> u64`, so nothing resolves a type index
/// or touches a store. An artifact that cannot be opened answers `None` and is
/// treated as unusable by the caller, which rebuilds — the same outcome dlopen
/// failure would have produced later, minus the corruption in between.
///
/// `None` for an artifact with no symbol deliberately does NOT reject it: a
/// hand-written cdylib is not generated against a type table and has nothing to
/// declare. Only a generated artifact is held to the check, and every generated
/// artifact now carries the symbol.
///
/// **Give this a RELOCATED path, never an artifact's own** — that is the whole of
/// the name.  Loading a path this process may republish later is what loft#777 and
/// loft#999 both were; [`layout_fp_off_path`] is the only caller and exists to
/// guarantee it.
#[cfg(feature = "native-extensions")]
pub(crate) fn layout_fp_of_relocated(so: &std::path::Path) -> LayoutProbe {
    unsafe {
        let Ok(lib) = crate::file_access::load_library(so) else {
            return LayoutProbe::Unopenable;
        };
        let sym = format!("{LAYOUT_FP_SYMBOL}\0");
        match lib.get::<unsafe extern "C" fn() -> u64>(sym.as_bytes()) {
            Ok(f) => LayoutProbe::Declares(f()),
            Err(_) => LayoutProbe::Undeclared,
        }
    }
}

#[cfg(not(feature = "native-extensions"))]
pub(crate) fn layout_fp_of_relocated(_so: &std::path::Path) -> LayoutProbe {
    // No loader in this build, so nothing can be asked — the same answer a
    // hand-written cdylib gives, which is what the caller already tolerates.
    LayoutProbe::Undeclared
}

/// What asking an artifact for its layout produced.
///
/// Distinguishes an artifact that declares no layout (a hand-written cdylib, which is
/// safe to adopt) from one that could not be opened at all (e.g. removed concurrently by
/// `prune_artifacts` while the fresh fast path probes without taking the build lock,
/// which must not be adopted).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
// A build without the loader has nothing that can OPEN an artifact, so its
// `layout_fp_of_relocated` answers `Undeclared` unconditionally and these two are
// never constructed there.  They are still matched by every reader, so the
// variants stay — the outcome set is the type's contract, not a per-build fact.
#[cfg_attr(not(feature = "native-extensions"), allow(dead_code))]
pub(crate) enum LayoutProbe {
    /// Could not be opened — torn, half-written, or deleted between the existence
    /// check and the load.  Never adopt; rebuilding is always available.
    Unopenable,
    /// Opened, and names no layout: a hand-written cdylib, generated against no
    /// type table and with nothing to declare.
    Undeclared,
    /// Opened, and names the layout it was generated for.
    Declares(u64),
}

/// May the artifact at `so` be adopted by a context whose type layout is
/// `layout_fp`?
///
/// True when it declares `layout_fp`, or declares nothing at all (a hand-written
/// cdylib — see [`layout_fp_of_relocated`]).  False when it declares a DIFFERENT
/// layout, and false when it cannot be opened at all — an artifact this process
/// cannot load is not one it can adopt, which lets `prune_artifacts` delete
/// concurrently.
///
/// The value compared is the key the filename carries (`cached_or_build_shared_cdylib`),
/// so a file that reached the name another way — copied, or built for another program by a
/// literal build — is refused for what it is, not for what its name says.
///
/// The question is always asked through [`layout_fp_off_path`], never at `so`
/// itself, because a caller that hears "no" REBUILDS at that very path — see
/// there for what a load of the real path costs on macOS.  There is deliberately
/// no second entry point that probes in place (loft#999).
pub(crate) fn artifact_matches_layout(so: &std::path::Path, layout_fp: u64) -> bool {
    match layout_fp_off_path(so) {
        LayoutProbe::Undeclared => true,
        LayoutProbe::Declares(found) => found == layout_fp,
        LayoutProbe::Unopenable => false,
    }
}

/// Read an artifact's layout fingerprint WITHOUT handing its own path to
/// `dlopen`: link (or copy) it to a throwaway name, ask that, and leave the real
/// path untouched.
///
/// The path matters because a caller that hears "this artifact does not match"
/// rebuilds at exactly that path, and macOS dyld caches a loaded image BY PATH
/// for the life of the process while its `dlclose` is a no-op.  Loading an old
/// artifact at its canonical path leaves dyld serving that stale cached image
/// even after a fresh build replaces the file at the same path (loft#777).  Linux
/// keys `dlopen` on `(dev, inode)` and loads the new file, whereas macOS keys on path.
///
/// Skipping the probe is also unsound (loft#717): branch 3's edit-loop arm answers
/// `Ok(None)` and leaves the artifact in place without rebuilding, so a foreign-layout
/// cdylib must still be detected and rejected here
/// (`n3_use_native::a_foreign_context_artifact_is_rejected_not_adopted`).
///
/// **A relocation that fails answers `Unopenable`, never an in-place probe** (loft#999).
/// `Unopenable` means "do not adopt", so a transient failure (disk full, exhausted
/// file descriptors, or a concurrent prune) triggers a clean rebuild rather than
/// poisoning dyld's path cache.
///
/// Tries a HARD LINK first and falls back to a byte copy only if linking fails:
/// the link is O(1) and consumes no space, keeping the probe cheap enough for the
/// fresh fast path.  Sharing the artifact's inode is safe on both keying schemes:
/// a rebuild publishes a NEW inode by rename, and when the caller adopts instead,
/// the bytes are identical.
pub(crate) fn layout_fp_off_path(so: &std::path::Path) -> LayoutProbe {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);

    let (Some(dir), Some(name)) = (so.parent(), crate::file_access::file_name(so)) else {
        return LayoutProbe::Unopenable;
    };
    // A SUBDIRECTORY rather than a sibling file, and the relocated artifact keeps
    // its own file NAME inside it.  `native-auto/` is enumerated by extension
    // elsewhere — the parity tests count `so`/`dylib`/`dll` to assert how many
    // artifacts a context built — so a probe beside the real one would be counted
    // as a second artifact.  A dot-prefixed directory has no such extension, and
    // the name inside stays the one `LoadLibrary` wants on Windows.
    let probe_dir = dir.join(format!(
        ".layout-probe-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    if let Err(e) = crate::file_access::create_dir_all(&probe_dir) {
        report_unprobeable(so, &format!("create {e}"));
        return LayoutProbe::Unopenable;
    }
    let probe = probe_dir.join(name);
    let fp = match relocate_for_probe(so, &probe) {
        Ok(()) => layout_fp_of_relocated(&probe),
        Err(e) => {
            report_unprobeable(so, &e);
            LayoutProbe::Unopenable
        }
    };
    // The probe has been read; the process may keep the image mapped (dlclose is a
    // no-op on macOS), and unlinking a mapped file is fine on both unixes.
    let _ = crate::file_access::remove_dir_all(&probe_dir);
    fp
}

/// Put the artifact at `so` under the throwaway name `probe`: a hard link, or a
/// byte copy where linking is not available (a filesystem without links, or a
/// `probe` that somehow lands on another device).
///
/// `LOFT_FORCE_PROBE_RELOCATE_FAIL` forces both legs to fail so tests can exercise
/// the `Unopenable` path directly.
pub(crate) fn relocate_for_probe(
    so: &std::path::Path,
    probe: &std::path::Path,
) -> Result<(), String> {
    if std::env::var_os("LOFT_FORCE_PROBE_RELOCATE_FAIL").is_some() {
        return Err("LOFT_FORCE_PROBE_RELOCATE_FAIL".to_string());
    }
    if crate::file_access::hard_link(so, probe).is_err() {
        crate::file_access::copy(so, probe)
            .map_err(|e| format!("link and copy both failed: {e}"))?;
    }
    relocate_imports_beside(so, probe);
    Ok(())
}

/// Windows finds a library's imports beside the library (`file_access::load_library`), and
/// where else a run path points elsewhere: a hosted unit imports its package's `[c] shim` from
/// the `native-auto/` it lies in.  Moved aside alone, the probe found no shim, did not open,
/// and a unit that was current was rebuilt — or, with no compiler, not adopted at all.  So each
/// library beside the artifact whose file name the artifact carries (an import names its
/// library by file name) goes aside with it.  A link that fails leaves the probe as it was.
fn relocate_imports_beside(so: &std::path::Path, probe: &std::path::Path) {
    if !crate::platform::stages_dlls_beside_binary() {
        return;
    }
    let (Some(dir), Some(to), Ok(bytes)) =
        (so.parent(), probe.parent(), crate::file_access::read(so))
    else {
        return;
    };
    let own = crate::file_access::file_name(so).unwrap_or_default();
    let suffix = format!(".{}", crate::platform::dll_extension());
    for entry in crate::file_access::read_dir(dir).unwrap_or_default() {
        let Some(name) = crate::file_access::file_name(&entry) else {
            continue;
        };
        let name = name.as_str();
        if name == own || !name.to_ascii_lowercase().ends_with(&suffix) {
            continue;
        }
        if bytes
            .windows(name.len())
            .any(|w| w.eq_ignore_ascii_case(name.as_bytes()))
        {
            let at = to.join(name);
            if crate::file_access::hard_link(&entry, &at).is_err() {
                let _ = crate::file_access::copy(&entry, &at);
            }
        }
    }
}

/// Say once that an artifact could not be moved off its path to be asked about
/// its type layout, so it was rebuilt rather than adopted.
///
/// Once per process, because the condition is a property of the machine (space,
/// descriptors, permissions) rather than of one library: repeating it per library
/// per run would bury the one line that matters.  It is worth saying at all
/// because the alternative is what loft#999 was — an unexplained rebuild is
/// noticeable and recoverable, an unexplained STALE ANSWER is neither.
pub(crate) fn report_unprobeable(so: &std::path::Path, why: &str) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static SAID: AtomicBool = AtomicBool::new(false);
    if SAID.swap(true, Ordering::Relaxed) {
        return;
    }
    eprintln!(
        "loft: cannot copy {} aside to read its type layout ({why}); rebuilding it \
         instead of reusing it.  Check free space and the open-file limit if builds \
         stay slow.",
        so.display()
    );
}

/// What a run does with a library's compiled artifact.
pub enum Adopt {
    /// An artifact built for this program and this loft: dispatch to it.
    Fresh(std::path::PathBuf),
    /// No artifact this program can adopt: build one under this key.
    Build(ArtifactKey),
}

/// Where a library's artifact is to be built and under which name.  It holds the package's
/// build lock, so the build that follows is serialised with every other process's.
pub struct ArtifactKey {
    /// The package's `native-auto/` directory.
    pub out_dir: std::path::PathBuf,
    /// The artifact's file stem, which carries `fp`.
    pub stem: String,
    /// The fingerprint the artifact is built for and records.
    pub fp: u64,
    /// The build lock, released when the key drops.
    _lock: crate::file_access::File,
}

/// What a run finds when it looks for a library's unit and builds none ([`find_unit`]).
pub struct FoundUnit {
    /// Where this run's unit for the library is, or would be.
    pub path: std::path::PathBuf,
    /// Whether it is there, built from the sources as they are now.
    pub fresh: bool,
}

/// The unit of the library at `pkg_dir` that serves this run, looked for and never built: a
/// program that is interpreted starts at once, on the unit when there is a fresh one and on the
/// library's bytecode otherwise.  Writes nothing into the package.
#[must_use]
pub fn find_unit(
    data: &Data,
    export_set: &HashSet<u32>,
    pkg_dir: &str,
    pending: &[String],
) -> FoundUnit {
    let contributing = &artifact_sources(data, pkg_dir, pending, export_set)[..];
    let (stem, fp) = unit_key(pkg_dir, contributing);
    let path = std::path::Path::new(pkg_dir)
        .join("native-auto")
        .join(platform_cdylib_name(&stem));
    let mut fresh = crate::file_access::exists(&path) && !source_newer_than(contributing, &path);
    if fresh {
        // The layout probe OPENS the artifact, so whatever it links must be loadable first.
        crate::opt::native_key::load_linked_packages(data, export_set);
        fresh = artifact_matches_layout(&path, fp);
    }
    FoundUnit { path, fresh }
}

/// The name (without the platform's affixes) and the fingerprint of the unit this loft builds
/// from `contributing`, the sources of the library at `pkg_dir` (`@FR-Art-Key`, `@FR-Art-Name`).
fn unit_key(pkg_dir: &str, contributing: &[String]) -> (String, u64) {
    // #461 — type-table INDICES shift with which libraries are loaded (an `i32` write is
    // `db_tp=64` standalone, `67` once `hex_grid` is parsed), and a cdylib that hardcoded
    // them, reused by a consumer whose table differs, read the WRONG type and corrupted
    // (the moros GLB header wrote 8-byte fields for `as i32` → version 0).  A literal build
    // still folds the caller's layout into its key for that reason.
    // A hosted C unit (`@PLN206 P5`) names types by the numbers of the program that generated it
    // and translates them by key where they cross into the stores (`loft_tp_out`, `loft_tp_in`),
    // so it runs in any program: neither the program's type table nor its function numbering is
    // part of what it is built for, only the loft that built it and the sources it carries.  A
    // unit built with the verify's switches or without its safepoints (`LOFT_NO_HANDOVER`) is
    // another artifact: its own key, and so is one built with `@FR-R-ExpPow` off
    // (`LOFT_NO_EXP_POW`), whose answers move in their last bit.
    let program_fp = 1
        | (u64::from(crate::keys::poison_claim()) << 1)
        | (u64::from(crate::keys::hosted_planted()) << 2)
        | (u64::from(crate::keys::no_handover()) << 3)
        | (u64::from(!crate::keys::exp_pow_enabled()) << 4);
    // And WHICH packages were compiled in.  The artifact carries the code of every library
    // it reaches, a dependency's included, so two runs that resolved `use probepkg` to
    // different versions build different libraries — with the SAME layout when the versions
    // declare the same types.  Keyed on layout alone, the second run adopted the first
    // one's artifact and ran the other version's code without a word (a registry package's
    // `native-auto/` is shared by every consumer on the box).  `contributing` is the set
    // `source_newer_than` already reads as this artifact's sources, so one set answers both
    // "is it current" and "is it this build"; a version is a different directory.
    // …and WHICH loft executable: the artifact is this binary's generated code, called through
    // this binary's store layout, so a different binary must rebuild rather than adopt it —
    // the rlib's hash alone stays the same when an installed `loft` is upgraded without it
    // (loft#1776).  A release bundle's binary names its build by itself: the release builds
    // its artifacts beside an rlib that ships nowhere, and a user's copy has none to hash.
    let loft_fp = if crate::cache::release_bundle() {
        crate::cache::loft_exe_identity()
    } else {
        mix_fp(
            crate::cache::loft_build_fingerprint(),
            crate::cache::loft_exe_identity(),
        )
    };
    // …and the components its C binds: installed or not, and which library (@PLN205), and every
    // switch in force that can change the code it is generated with.  `@FR-Art-Key`: everything a
    // unit is built from is in its key.
    let fp = mix_fp(
        mix_fp(
            mix_fp(
                mix_fp(loft_fp, program_fp),
                contributing_fingerprint(contributing),
            ),
            component_fingerprint(contributing),
        ),
        generation_switches(),
    );
    // loft#715 — and put that key in the artifact's NAME, so two contexts can
    // never name the same file.  The fingerprint alone was not enough: the fast
    // path below reads `so.exists()` and the sidecar WITHOUT the build lock, so a
    // process whose context still matched the stamped fp could take the path
    // while another process, mid-build for a DIFFERENT table, renamed its own
    // artifact over it.  The publish is atomic, so the reader never saw a torn
    // file — it saw a COMPLETE library built for someone else's type indices, and
    // a garbage index reaching `Stores::add` aborts the process with "Cannot add
    // to none-structure" (a non-unwinding panic: the whole run dies).  It needed
    // two overlapping processes to show, which is why it read as 1 start in 12.
    //
    // Content-addressing removes the class rather than narrowing the window: a
    // context only ever opens its own file, lock or no lock.  `@FR-Art-Name`.
    (format!("{}_{fp:016x}", auto_cdylib_stem(pkg_dir)), fp)
}

/// The adopting half of `native_artifact::cached_or_build_shared_cdylib`: the artifact's key, whether one on
/// disk serves it, and — under the build lock — the build when none does.
///
/// # Errors
/// When the package's `native-auto/` directory or its build lock cannot be made.
pub fn adopt_shared_cdylib(
    data: &Data,
    export_set: &HashSet<u32>,
    pkg_dir: &str,
    pending: &[String],
) -> Result<Adopt, String> {
    let out_dir = std::path::Path::new(pkg_dir).join("native-auto");
    let contributing = &artifact_sources(data, pkg_dir, pending, export_set)[..];
    let (stem, fp) = unit_key(pkg_dir, contributing);
    let so = out_dir.join(platform_cdylib_name(&stem));

    // 1. Fresh artifact → native, no hashing.  The FILENAME carries `fp`, so its
    // existence is the fingerprint match — the shared `.loft-build-fp` sidecar is
    // per-DIRECTORY and two contexts would otherwise invalidate each other's
    // stamp on every run, rebuilding forever (loft#715).  The sidecar is still
    // written below for the readers that report it.
    // loft#717 — and ASK the artifact what layout it was built for, rather than
    // inferring it from the name.  Content-addressing (#715) makes a collision
    // unreachable by construction, but "by construction" is an argument, not a
    // check: it holds only while the fingerprint keeps covering every layout
    // difference and while nothing else can put a file at this path.  When it
    // does not hold the failure is silent corruption, so the cheap verification
    // is worth more than the argument.  A mismatch falls through to REBUILD,
    // which is the same thing a name miss already does — and REBUILD is why this
    // probe, too, must not load `so` itself (loft#999).  `@FR-Art-Name`; and `@FR-Art-Stale`: a
    // unit older than an edit to a source it carries is not adopted (`source_newer_than`).
    // The probe OPENS the artifact, so whatever it links must be loadable first.
    crate::opt::native_key::load_linked_packages(data, export_set);
    if crate::file_access::exists(&so)
        && !source_newer_than(contributing, &so)
        && artifact_matches_layout(&so, fp)
    {
        return Ok(Adopt::Fresh(so));
    }

    // Concurrent `loft` processes (parallel tests are the common case)
    // routinely load the same library at once; an unserialized double-build
    // rewrites the generated `.rs` under a running rustc and tears the `.so`
    // (mixed-object "dangerous relocation" link errors, "file too short" on
    // load).  Take an exclusive advisory lock for the check+build, then
    // RE-CHECK freshness: the waiter adopts the winner's artifact instead of
    // rebuilding over it.  Released when `lock` drops, on every return path.
    crate::file_access::create_dir_all(&out_dir).map_err(|e| format!("create {e}"))?;
    let lock_path = out_dir.join(".build.lock");
    let lock = crate::file_access::create(&lock_path).map_err(|e| format!("create {e}"))?;
    lock.lock()
        .map_err(|e| format!("lock {}: {e}", lock_path.display()))?;
    if crate::file_access::exists(&so)
        && !source_newer_than(contributing, &so)
        && artifact_matches_layout(&so, fp)
    {
        return Ok(Adopt::Fresh(so));
    }
    // None, one built for a DIFFERENT type layout (loft#717), or one older than an edit to a
    // source it carries: build.  The probe never touched this path — see [`layout_fp_off_path`]:
    // the build REPLACES the file, and on macOS dyld caches a loaded image by PATH for the
    // process, so probing here and rebuilding at the same path made the later load return the
    // stale image (loft#777, and loft#999 for the one-unlucky-`copy` route back into it).
    Ok(Adopt::Build(ArtifactKey {
        out_dir,
        stem,
        fp,
        _lock: lock,
    }))
}
