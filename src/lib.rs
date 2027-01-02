// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @PLN184 A1: compiler code reaches the file system only through `file_access` (clippy.toml).
#![warn(clippy::disallowed_methods, clippy::disallowed_types)]
#![warn(clippy::pedantic)]
#![allow(
    // Numeric casts: pervasive in the interpreter's hot paths; every
    // stack push/pop goes through an i32/u16/usize conversion and
    // annotating each one kills readability without adding safety.
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    // Style preferences we deliberately keep:
    clippy::match_same_arms,
    clippy::used_underscore_binding,
    clippy::doc_markdown,
    clippy::items_after_statements,
    clippy::implicit_hasher,
    clippy::let_underscore_untyped,
    clippy::must_use_candidate,
    clippy::manual_let_else,
    clippy::type_complexity,
    // Re-emerges in src/fill.rs every time regen_fill_rs runs; the
    // template format is easier to keep stable than a generator fix.
    clippy::semicolon_if_nothing_returned
)]

// HTML export: when loft's own lib is compiled for
// `wasm32-unknown-unknown` without the full `wasm` feature (the target
// used by `loft --html`), the `print` opcode's `#rust` template calls
// `loft_host_print` — a function the browser host is expected to
// provide via the `loft_io` WASM import module.  Declare it here so
// `src/fill.rs` (auto-generated) can reference it unqualified.
// `not(target_os = "wasi")` keeps this browser-only: wasip2 has working
// std stdout, so its `print` branch uses `print!` (matching `src/state/io.rs`);
// native and the full `wasm` feature each take their own branch — so this
// import is declared only where it is used.
#[cfg(all(target_arch = "wasm32", not(target_os = "wasi"), not(feature = "wasm")))]
#[link(wasm_import_module = "loft_io")]
unsafe extern "C" {
    pub(crate) safe fn loft_host_print(ptr: *const u8, len: usize);
    // Input mirror of `loft_host_print`: `host_input()` pulls the bytes the JS
    // host set before `loft_start`.  Two calls because loft must size the buffer
    // before the host fills it — `len` then `copy` (the pattern `web`'s
    // `ws_msg_len`/`ws_msg_copy` bridge already proves).  Used by
    // `Stores::host_input_native`'s browser branch (`src/database/format.rs`).
    pub(crate) safe fn loft_host_input_len() -> usize;
    pub(crate) safe fn loft_host_input_copy(ptr: *mut u8);
    // Output mirror of `host_input` for STRUCTURED host messages (requests to
    // the JS shell — e.g. "fetch this URL"), distinct from user-facing
    // `loft_host_print`.  Used by `Stores::host_output_native`'s browser
    // branch; the page routes it to `globalThis.loftOutput(msg)`.
    pub(crate) safe fn loft_host_output(ptr: *const u8, len: usize);
    // Synchronous-from-loft binary HTTP GET (the browser arm of `net::fetch_bytes`,
    // used by `store_load_url*`).  A browser `fetch()` is async, but this import
    // is in the wasm-opt `--asyncify` allowlist (`asyncify-imports@…loft_io.loft_host_http_get`),
    // so calling it UNWINDS the whole wasm stack back to the JS event loop; the
    // shell's `AsyncifyCtrl` runs `await fetch(url).arrayBuffer()`, then REWINDS
    // with the result — so `store_load_url_trusted(r,url) -> boolean` keeps its
    // synchronous signature and never blocks the page (the same async→sync bridge
    // `loft_web.ws_yield` proves).  Returns the byte length, or `usize::MAX` on a
    // network / non-2xx error.  Then `loft_host_http_get_copy` fills the buffer —
    // the `len`-then-`copy` shape `loft_host_input_len`/`copy` already proves.
    pub(crate) safe fn loft_host_http_get(url_ptr: *const u8, url_len: usize) -> usize;
    pub(crate) safe fn loft_host_http_get_copy(ptr: *mut u8);
    // loft#678 — the RANGE arm of the same bridge, behind the working-set store
    // loaders (`store_load_key(s)` / `store_load_key_text` / `store_load_range`):
    // one `Range: bytes=off-(off+len-1)` GET instead of a whole-file one, so a
    // phone reads the few pages a lookup touches out of a multi-GB hosted block.
    // Suspends exactly like `loft_host_http_get` (it is in the same asyncify
    // allowlist) and returns the byte count fetched, or `usize::MAX` on a network
    // / non-2xx error.  The bytes are then copied out by `loft_host_http_get_copy`
    // — the two share the shell's one response stash, which is safe because a
    // suspend bridges a SYNCHRONOUS loft call: the next request cannot begin until
    // this one has rewound and copied.
    //
    // `off`/`len` cross as `f64` deliberately.  A JS number represents every
    // integer below 2^53 exactly — eight petabytes, so no store offset can lose
    // precision — while `u64` would arrive in JS as a `BigInt` and each of the six
    // headless harnesses that stub these imports would have to return one too; a
    // plain `0` there traps at the call rather than at link, which is the kind of
    // failure that shows up as a wrong answer in one target only.
    pub(crate) safe fn loft_host_http_range(
        url_ptr: *const u8,
        url_len: usize,
        off: f64,
        len: f64,
    ) -> usize;
    // The total size of the resource the LAST `loft_host_http_range` call read,
    // parsed from its `Content-Range: bytes a-b/TOTAL` (or `-1` when the server
    // did not say).  SYNCHRONOUS — it reports what the completed fetch already
    // learned, so it needs no suspend and is not in the asyncify allowlist.  This
    // is how the browser provider answers `PageProvider::size()` without a second
    // round trip: the `bytes=0-0` probe that opens the source carries the total.
    pub(crate) safe fn loft_host_http_range_total() -> f64;
    // #620 — the browser CLOCK bridge.  `--native-wasm` (wasip2) reads a real
    // clock through `std`, whereas this browser target has no `std` clock and
    // delegates `now()`/`ticks()` to the JS host.
    // `f64` because both JS sources are doubles (`Date.now()` is ms since the
    // epoch, well past i32; `performance.now()` is a fractional ms) — crossing
    // as f64 and narrowing on the loft side keeps the full range.
    // `performance.now()` is monotonic and page-relative, which is exactly
    // `ticks()`'s contract, so no start-time subtraction is needed here.
    pub(crate) safe fn loft_host_time_now_ms() -> f64;
    pub(crate) safe fn loft_host_time_ticks_us() -> f64;
    // `deliver(tag, value)`: hand the JS host a self-describing handle to a
    // live loft value with no serialization.  `store_base` is the value's Store buffer base in
    // wasm linear memory (`Store.ptr`); `(rec, pos)` is its `DbRef` within that store.  The reader
    // addresses ANY node as `store_base + rec*8 + pos` (`Store::checked_offset`), so it can FOLLOW
    // child records (a vector field holds a child record-index; strings are interned records at
    // `id*8+8`) — which a pre-computed root address alone could not do.  `desc_ptr/desc_len` is
    // the layout descriptor as JSON (`LayoutDesc::to_json`, memoized host-side by `type_id`).
    // SYNCHRONOUS — unlike `loft_host_http_get` it is NOT in the asyncify allowlist; the borrow
    // ends when this returns, so JS must finish reading (or copy out) before then (§5 borrow).
    pub(crate) safe fn loft_host_deliver(
        tag: i64,
        store_base: usize,
        rec: u32,
        pos: u32,
        type_id: u32,
        desc_ptr: *const u8,
        desc_len: usize,
    );
    // `expose`: a LONG-LIVED `deliver` (same handle), stashed by `tag` and
    // re-read across frames; the value's store is pinned loft-side so the addresses stay stable.
    // `loft_host_release(tag)` tells the host to drop the stash when loft unpins.
    pub(crate) safe fn loft_host_expose(
        tag: i64,
        store_base: usize,
        rec: u32,
        pos: u32,
        type_id: u32,
        desc_ptr: *const u8,
        desc_len: usize,
    );
    pub(crate) safe fn loft_host_release(tag: i64);
    // loft#851 — the page's FILESYSTEM: raw-import twins of the
    // `globalThis.loftHost.fs_*` bridges defined by the wasm-bindgen host
    // (`tests/wasm/host.mjs`), which `--html` cannot reuse because `--html`
    // imports only from `loft_gl` and `loft_io` without wasm-bindgen.
    // `src/wasm.rs` is the one place that picks between the two transports;
    // everything above it calls `host_fs_*` and never learns which one it got.
    //
    // Reads answer a LENGTH and then fill a buffer, the `len`-then-`copy` shape
    // `loft_host_input_len`/`copy` already proves — a raw wasm import cannot
    // return a string.  `usize::MAX` means absent, which is distinct from a
    // length of 0 (an empty file that really exists).  All six readers share ONE
    // host-side stash drained by `loft_host_fs_copy`, and that is safe for the
    // same reason the HTTP bridge's single stash is: each of these is a
    // SYNCHRONOUS loft call, so the next read cannot begin before this one has
    // copied.  Unlike the HTTP bridge none of them suspends, so they are not in
    // the asyncify allowlist.
    pub(crate) safe fn loft_host_fs_read_text(path_ptr: *const u8, path_len: usize) -> usize;
    pub(crate) safe fn loft_host_fs_read_binary(path_ptr: *const u8, path_len: usize) -> usize;
    pub(crate) safe fn loft_host_fs_read_bytes(
        path_ptr: *const u8,
        path_len: usize,
        want: usize,
    ) -> usize;
    // Directory names, `\n`-joined.  A newline cannot occur in a name the host
    // stores, and joining keeps this to one import instead of a count-then-
    // index-then-copy triple.
    pub(crate) safe fn loft_host_fs_list_dir(path_ptr: *const u8, path_len: usize) -> usize;
    pub(crate) safe fn loft_host_fs_cwd() -> usize;
    pub(crate) safe fn loft_host_fs_user_dir() -> usize;
    pub(crate) safe fn loft_host_fs_program_dir() -> usize;
    pub(crate) safe fn loft_host_fs_copy(ptr: *mut u8);
    // Writes and metadata answer directly.  An `i32` result is 0 on success and
    // an errno-shaped code otherwise, matching what `fs_classify` returns on
    // native so a `FileResult` reads the same on every target.
    pub(crate) safe fn loft_host_fs_write_text(
        path_ptr: *const u8,
        path_len: usize,
        data_ptr: *const u8,
        data_len: usize,
    ) -> i32;
    pub(crate) safe fn loft_host_fs_write_binary(
        path_ptr: *const u8,
        path_len: usize,
        data_ptr: *const u8,
        data_len: usize,
    ) -> i32;
    pub(crate) safe fn loft_host_fs_write_bytes(
        path_ptr: *const u8,
        path_len: usize,
        data_ptr: *const u8,
        data_len: usize,
    ) -> i32;
    pub(crate) safe fn loft_host_fs_delete(path_ptr: *const u8, path_len: usize) -> i32;
    pub(crate) safe fn loft_host_fs_move(
        from_ptr: *const u8,
        from_len: usize,
        to_ptr: *const u8,
        to_len: usize,
    ) -> i32;
    pub(crate) safe fn loft_host_fs_mkdir(path_ptr: *const u8, path_len: usize) -> i32;
    pub(crate) safe fn loft_host_fs_mkdir_all(path_ptr: *const u8, path_len: usize) -> i32;
    pub(crate) safe fn loft_host_fs_exists(path_ptr: *const u8, path_len: usize) -> i32;
    pub(crate) safe fn loft_host_fs_is_dir(path_ptr: *const u8, path_len: usize) -> i32;
    pub(crate) safe fn loft_host_fs_is_file(path_ptr: *const u8, path_len: usize) -> i32;
    // No `truncate` import: resizing is `read_binary` → slice → `write_binary`,
    // which the wasm-bindgen path already composes the same way.  Every import
    // here is one more function a page (and each headless stub) must define, so
    // a resize that costs one extra round trip is worth not having a 22nd name.
    //
    // Sizes and cursor positions cross as `f64` for the same reason the HTTP
    // range bridge's offsets do: a JS number is exact to 2^53 (eight petabytes),
    // while a `u64`/`i64` would arrive as a `BigInt` every headless stub would
    // then have to return too — and a plain `0` there traps at the call rather
    // than at link, which is the kind of failure that shows up in one target only.
    // `-1` from `file_size` means absent.
    pub(crate) safe fn loft_host_fs_file_size(path_ptr: *const u8, path_len: usize) -> f64;
    pub(crate) safe fn loft_host_fs_seek(path_ptr: *const u8, path_len: usize, pos: f64);
    pub(crate) safe fn loft_host_fs_get_cursor(path_ptr: *const u8, path_len: usize) -> f64;
}

/// `eprintln!` that a browser page can actually be read from (loft#950).
///
/// On `wasm32-unknown-unknown` std's stderr is the `unsupported` backend: a write succeeds
/// and goes nowhere, and std owns it, so there is nothing to intercept.  A `--html` page
/// therefore ran every diagnostic in this crate into a sink — the switch was armed, the
/// work was done, and the finding was discarded.  That is worse than an unarmed switch,
/// because it reads as the instrument having nothing to say.
///
/// The page already binds `loft_io.loft_host_print`; a panic has reached the console
/// through it since loft#950's first instrument.  This routes the ordinary diagnostics the
/// same way, so `LOFT_STRICT_STORES=1` in a page prints what it prints on a desktop.
///
/// Hosted targets — native, `wasm32-wasip2`, and the `wasm` feature's own bridge — keep
/// `eprintln!` exactly, so nothing about their output moves.
/// Read an environment switch ONCE per process.  `env_once!(expr)` evaluates `expr` (a
/// `bool` over `std::env::var*`) on first use and answers the cached value after — the same
/// `OnceLock` every hand-written `*_enabled()` helper carries, as one spelling.
///
/// A switch is a fact of the invocation, so a process-wide read gives the same answer
/// every time without repeating `getenv` on every token or node; do not wrap a variable
/// the process itself mutates mid-run (`set_var`).  `env_once!(@value T, expr)` caches a
/// non-`bool`.
#[macro_export]
macro_rules! env_once {
    (@value $t:ty, $e:expr) => {{
        static ONCE: ::std::sync::OnceLock<$t> = ::std::sync::OnceLock::new();
        ONCE.get_or_init(|| $e)
    }};
    ($e:expr) => {{
        static ONCE: ::std::sync::OnceLock<bool> = ::std::sync::OnceLock::new();
        *ONCE.get_or_init(|| $e)
    }};
}

#[macro_export]
macro_rules! loft_eprintln {
    ($($arg:tt)*) => {{
        #[cfg(all(target_arch = "wasm32", not(target_os = "wasi"), not(feature = "wasm")))]
        {
            $crate::platform::wasm_host_log(&format!("{}\n", format_args!($($arg)*)));
        }
        // Through `host_eprint` rather than `eprintln!`: a diagnostic whose write cannot
        // land must not panic, because a panic whose own message cannot be printed is what
        // turns `prog 2>&1 | head` into a SIGABRT and a crash report (loft#1289).
        #[cfg(not(all(target_arch = "wasm32", not(target_os = "wasi"), not(feature = "wasm"))))]
        {
            $crate::platform::host_eprint(&format!("{}\n", format_args!($($arg)*)));
        }
    }};
}

#[macro_use]
pub mod diagnostics;
pub(crate) mod answer_copies;
pub mod api_diff;
pub mod api_surface;
pub mod arena;
pub mod base64;
pub mod bind_lowering;
pub mod bound_append;
pub mod build_phase;
pub mod byte_copy;
pub mod c;
pub mod c_call;
pub mod c_shim;
pub mod c_signature;
pub mod cache;
pub mod cache_gc;
mod calc;
pub mod call_graph;
pub mod capture_takeover;
pub mod cargo_layout;
mod closure_copy;
mod closure_depth;
mod closure_frame;
pub mod compact;
pub mod const_fn;
pub mod const_off;
pub mod copy_manifest;
pub mod copy_view;
pub mod crash_report;
pub mod cs_census;
pub mod ctor_literal;
pub mod ctor_shape;
pub mod data;
pub mod data_ref;
pub mod data_store;
pub mod database;
pub mod debugger;
pub mod diagnostic_render;
pub mod discharge_into;
pub mod effect_confined;
pub mod empty_slot;
pub mod enum_place;
pub mod exit_code;
pub mod exit_record;
pub mod exit_vector;
pub mod exp_pow;
pub mod fault_log;
pub mod ffi_deliver;
pub mod file_access;
pub mod fix_apply;
pub mod forward_result;
pub mod forward_walk;
pub mod fxhash;
pub mod hash;
pub mod host;
pub mod host_abi;
pub mod host_imports;
pub mod host_result;
pub mod host_store;
/// `[[embed]]` declarations become the page's own filesystem, so a browser
/// page carries the pack it reads.
pub mod html_embed;
/// `[[font]]` declarations become the `<head>` a browser page needs and the
/// await that holds `loft_start` until the fonts have arrived.
pub mod html_fonts;
pub mod in_range;
pub mod ir_node;
pub mod ir_read;
pub mod ir_schema;
pub mod ir_schema_gen;
pub mod ir_store;
pub mod json;
pub mod keys;
pub mod leaf_inline;
pub mod leaf_shape;
pub mod lease;
pub mod ledger;
pub mod lent_answer;
pub mod lent_parts;
mod lexer;
/// Where a library RUNS (in-process or a worker process).  Distinct from
/// [`placement`], which is where a keyed collection puts an entry on disk.
pub mod lib_placement;
pub mod lifetime_check;
pub mod limits;
pub mod literal_append;
pub mod literal_host;
pub mod live_buffer;
pub mod loop_kernel_rewrite;
pub mod loop_kernels;
pub(crate) mod lost_parameter;
pub mod lsp;
pub mod narrow;
pub mod native;
pub(crate) mod net;
pub mod net_profile;
pub mod null_census;
pub mod null_exit;
pub mod op_census;
pub mod ownership_cfg;
#[cfg(paged_store)]
pub mod paged_reader;
pub mod place_result;
pub mod placement;
#[cfg(test)]
mod platform_census;
pub mod pure_reuse;
pub mod rebind_place;
pub mod repeat_run;
pub mod resolution;
pub mod resolution_inputs;
pub mod resolution_scope;
pub mod return_field;
pub mod rewrite_census;
pub(crate) mod rows;
pub mod same_read;
pub mod scope_check;
pub mod scopes;
pub mod self_replace;
pub mod shared_call;
pub mod single_use;
pub mod siphash;
pub mod slice_into;
pub mod slice_text;
pub mod slot_alias;
pub mod spent;
pub mod stack_census;
pub mod stack_verify;
pub mod stdlib_ops;
pub mod store_census;
pub mod store_records;
pub(crate) mod store_trace;
pub mod tail_frame;
pub mod take_local;
mod tells_copy;
pub mod text_len;
pub mod text_run;
pub mod tuple_links;
pub mod twins;
mod unseen_code;
pub mod use_analysis;
pub mod value_record;
mod variables;
pub mod variants;
pub mod vec_copy;
pub mod vector;
pub mod wrapper_inline;
pub mod zero_count;

pub mod trace;

pub mod btree;
pub mod c_libs;
pub mod call_frames;
pub mod const_literal;
pub mod coroutine_host;
pub mod cursor_plain;
pub mod fnref;
pub mod frame_calls;
pub mod gen_facts;
pub mod gen_inline;
pub mod host_print;
pub mod ir_shape;
pub mod loop_shape;
pub mod native_bind;
// Prebuilt parts loft ships beside its binary (`[native] component`).
pub mod components;
pub mod fixpoint;
#[cfg(feature = "mmap")]
pub mod mmap_file;
pub mod native_build;
pub mod op_layout;
pub mod op_sets;
pub mod ops;
pub mod opt;
#[cfg(test)]
mod page_metrics;
pub mod parser;
#[cfg(feature = "png")]
mod png_store;
pub mod profiler;
pub mod radix_db;
mod radix_tree;
pub mod rust_spelling;
mod spatial;
pub mod store;
pub mod store_budget;
pub mod text_calls;
pub mod text_null;
pub mod trie_db;
pub mod type_schema;
mod typedef;
pub mod ws_handshake;

pub mod const_eval;
pub mod coroutine_layout;
pub mod create;
pub mod fill;
pub mod fs_ops;
pub mod par_facts;
pub mod par_pool;
pub mod parallel;
pub mod parallel_natives;
pub mod platform;
pub mod state;

pub mod compile;
pub mod complete_writes;
pub mod debug_token;
pub mod engine_host;
pub mod extensions;
pub mod git_query;
pub mod live_control;
pub mod live_dispatch;
#[cfg(not(target_arch = "wasm32"))]
pub mod live_rebuild;
#[cfg(not(target_arch = "wasm32"))]
pub mod live_reload;
pub mod process_run;
pub mod repl;
pub mod repl_doc;
pub mod rpc;
pub mod script;
pub mod serve;
pub mod startup_cache;
#[cfg(any(feature = "registry", feature = "remote-store"))]
pub(crate) mod tls;
#[cfg(any(feature = "registry", feature = "remote-store"))]
pub use tls::provider as tls_provider;
pub mod wasm_debug;
// The natives behind the web library in a browser page, and the byte helpers it shares with the
// in-browser interpreter; on a host they are the `net` component (`src/c/components/net.c`).
#[cfg(all(target_arch = "wasm32", not(target_os = "wasi"), not(feature = "wasm")))]
pub mod web_browser;
pub mod web_bytes;
// Re-export `extensions::native_call` at the crate root so generated native
// code can write `use loft::native_call;` without coupling to the extensions
// module.  Present in every build, including one without `native-extensions`:
// a `wasm32-wasip2` binary links its `[native] crate` statically and still
// needs the store handle (loft#967).
pub use extensions::native_call;
/// The nearest existing sibling of a mistyped `.loft` path, which the CLI names when the
/// program file it was given is not there (@C200).
pub use lexer::suggest_sibling_file;
/// C23-R7 — whose a variable name is, for code that looks a variable up by name.
pub use variables::{NameKind, VarName};
pub mod compiled_stdlib;
pub mod develop;
#[cfg(any(test, feature = "fuzzing"))]
pub mod fuzz_keyed;
#[cfg(any(test, feature = "fuzzing"))]
pub mod fuzz_oracle;
pub mod headers;
#[cfg(feature = "registry")]
pub mod install;
pub mod integrity;
pub mod interp;
pub mod introspect;
pub mod layout_schema;
pub mod lib_ids;
#[cfg(feature = "registry")]
pub mod library_origin;
pub mod libscan;
pub mod lockfile;
pub mod log_config;
pub mod logger;
pub mod lower;
pub mod manifest;
pub mod manifest_names;
pub mod native_adopt;
pub mod native_artifact;
pub mod native_gate;
#[cfg(feature = "registry")]
pub mod package;
pub mod package_layout;
pub mod per_file;
pub mod program_asks;
pub mod program_fills;
pub mod program_layouts;
#[cfg(feature = "registry")]
pub mod registry;
#[cfg(feature = "registry")]
pub mod registry_advisories;
#[cfg(feature = "registry")]
pub mod registry_cache;
#[cfg(feature = "registry")]
pub mod registry_index;
pub mod registry_keys;
#[cfg(feature = "registry")]
pub mod registry_signing;
pub mod runtime_error;
/// @PLN86 — sandbox policy model (capability-group allow-lists + the loft.toml parser).
pub mod sandbox;
pub mod sandbox_library;
/// @PLN97 Phase D — the schema-description sidecar (a store's self-describing layout identity).
pub mod schema_sidecar;
#[cfg(feature = "registry")]
pub mod self_update;
/// Whether this process writes shipped artefacts (`--ship`): read by the parser and the C writer.
pub mod ship_tier;
/// @PLN229 — the name a source file is printed and written under (reproducible builds).
pub mod source_name;
pub mod source_scan;
mod stack;
pub mod store_guard;
pub mod timeout;
pub mod triggers;
mod upgrade_names;
pub mod verify_self;
pub mod vp_census;
pub mod walks;

pub mod doc_catalogue;
pub mod doc_construct;
pub mod doc_render;
pub mod doc_site;
pub mod documentation;
pub mod migrate_long;
pub mod stdlib_sources;

// `host_fs`, not `feature = "wasm"`: `--html` reaches the same host bridges
// over raw `loft_io` imports, and this module is where the two transports are
// told apart (loft#851).  Its wasm-bindgen half stays behind the feature.
#[cfg(host_fs)]
pub mod wasm;
pub mod wasm_assets;
#[cfg(host_fs)]
pub mod wasm_entry;
pub mod wasm_gl;
// @PLN117 — the browser thread pool.  Browser-only by nature (it exists because
// wasm has no `thread::spawn`), so it is not compiled for the host: type-checking
// it is the wasm build's job, via `make check-wasm-threads`.
#[cfg(all(feature = "wasm-native-threads", target_arch = "wasm32"))]
pub mod wasm_threads;
