//! Native function registry: Rust implementations of loft built-ins.
//! Naming: `n_<name>` for globals, `t_<LEN><Type>_<method>` for methods.
// @I73 — native function registry
#![allow(non_snake_case)]
use crate::database::Call;
use crate::database::Stores;
use crate::keys::{DbRef, Str};
use crate::logger::Severity;
// #620 — `wasm32-wasip2` uses the real `SystemTime` clock too, so the import
// follows the same gate as the `n_now` host arm below.
#[cfg(any(not(target_arch = "wasm32"), target_os = "wasi"))]
use std::time::SystemTime;

pub const FUNCTIONS: &[(&str, Call)] = &[
    ("n_assert", n_assert),
    ("n_panic", n_panic),
    ("n_exit", n_exit),
    ("n___ledger", n___ledger),
    ("n___ledger_div", n___ledger_div),
    ("n___log_on", n___log_on),
    ("n_log_info", n_log_info),
    ("n_log_warn", n_log_warn),
    ("n_log_error", n_log_error),
    ("n_log_fatal", n_log_fatal),
    ("n_write_text_raw", n_write_text_raw),
    ("n_env_variables", n_env_variables),
    // Destination-passing `env_variable` (`os_variable` returns an owned `String`).
    ("n_env_variable_dest", n_env_variable_dest),
    // Optional-C-library availability query.
    ("n_c_library_available", n_c_library_available),
    // host_input dest-passing — reads all program input as one text (stdin on
    // native/WASI; the JS host on --html).  Non-null ("" when empty).
    ("n_host_input_dest", n_host_input_dest),
    ("n_host_output", n_host_output),
    ("t_4text_byte_at", t_4text_byte_at),
    ("t_4text_starts_with", t_4text_starts_with),
    ("t_4text_ends_with", t_4text_ends_with),
    ("t_4text_trim", t_4text_trim),
    ("t_4text_trim_start", t_4text_trim_start),
    ("t_4text_trim_end", t_4text_trim_end),
    ("t_4text_find", t_4text_find),
    ("t_4text_rfind", t_4text_rfind),
    ("t_4text_contains", t_4text_contains),
    ("t_4text_replace_dest", t_4text_replace_dest),
    ("t_4text_to_lowercase_dest", t_4text_to_lowercase_dest),
    ("t_4text_to_uppercase_dest", t_4text_to_uppercase_dest),
    // text_from_bytes: owned-text producer (vector<u8> -> text), dest-passing.
    ("n_text_from_bytes_dest", n_text_from_bytes_dest),
    ("n_text_from_byte_range_dest", n_text_from_byte_range_dest),
    // Destination-passing variants for text producers; key is the loft def
    // name + `_dest` (resolved by `gen_text_dest_call` / `try_text_dest_pass`
    // and routed by `is_text_dest_native`).
    // Sets the destination for the next cdylib FFI text return (emitted right
    // before a dest-passed cdylib text call; see `gen_cdylib_text_dest_call`).
    ("n_set_bridge_dest", n_set_bridge_dest),
    ("n_source_dir_dest", n_source_dir_dest),
    ("n_os_temp_dir_dest", n_os_temp_dir_dest),
    ("n_directory_dest", n_directory_dest),
    ("n_user_directory_dest", n_user_directory_dest),
    ("n_program_directory_dest", n_program_directory_dest),
    ("n_os_cache_dir_dest", n_os_cache_dir_dest),
    ("n_json_errors_dest", n_json_errors_dest),
    ("t_9JsonValue_kind_dest", n_kind_dest),
    ("t_9JsonValue_to_json_dest", n_to_json_dest),
    ("t_9JsonValue_to_json_pretty_dest", n_to_json_pretty_dest),
    // Destination-passing `as_text` (null carried via `text_null`).
    ("t_9JsonValue_as_text_dest", n_as_text_dest),
    // Always-non-null `#rust`-template text producers.
    ("n_ymd_days_ago_dest", n_ymd_days_ago_dest),
    ("n_store_memory_dest", n_store_memory_dest),
    // Always-non-null runtime text producers.
    ("n_struct_to_json_dest", n_struct_to_json_dest),
    ("n_struct_to_json_pretty_dest", n_struct_to_json_pretty_dest),
    ("t_9character_is_lowercase", t_9character_is_lowercase),
    ("t_9character_is_uppercase", t_9character_is_uppercase),
    ("t_9character_is_numeric", t_9character_is_numeric),
    ("t_9character_is_alphanumeric", t_9character_is_alphanumeric),
    ("t_9character_is_alphabetic", t_9character_is_alphabetic),
    ("t_9character_is_whitespace", t_9character_is_whitespace),
    ("t_9character_is_control", t_9character_is_control),
    ("n_arguments", n_arguments),
    ("n_mtime", n_mtime),
    ("n_is_dir", n_is_dir),
    ("n_is_symlink", n_is_symlink),
    ("n_is_file", n_is_file),
    ("n_list_dir", n_list_dir),
    ("n_read_bytes", n_read_bytes),
    ("n_file_map", n_file_map),
    ("n_write_bytes", n_write_bytes),
    #[cfg(feature = "mmap")]
    ("n_store_persist_copy", n_store_persist_copy),
    ("n_store_load", n_store_load),
    ("n_store_upgrade_owed_next", n_store_upgrade_owed_next),
    ("n_store_upgrade_owed_record", n_store_upgrade_owed_record),
    ("n_store_upgrade_owed_finish", n_store_upgrade_owed_finish),
    ("n_store_upgrade_owed_old", n_store_upgrade_owed_old),
    ("n_store_upgrade_owed_from", n_store_upgrade_owed_from),
    ("n_store_upgrade_routine", n_store_upgrade_routine),
    ("n_store_verify", n_store_verify),
    ("n_store_reclaim", n_store_reclaim),
    #[cfg(paged_store)]
    ("n_store_bind_lazy", n_store_bind_lazy),
    #[cfg(feature = "native-extensions")]
    ("n_store_lazy_query", n_store_lazy_query),
    #[cfg(feature = "native-extensions")]
    ("n_store_lazy_range", n_store_lazy_range),
    ("n_store_lazy_error_dest", n_store_lazy_error_dest),
    ("n_store_lazy_faults", n_store_lazy_faults),
    ("n_store_lazy_clear", n_store_lazy_clear),
    ("n_store_lazy_fail", n_store_lazy_fail),
    // Each `#[cfg]` gates a single array element, so every `paged_store` entry must carry
    // its own attribute matching its handler's `#[cfg(paged_store)]`.
    #[cfg(paged_store)]
    ("n_store_load_key", n_store_load_key),
    #[cfg(paged_store)]
    ("n_store_load_key_text", n_store_load_key_text),
    #[cfg(paged_store)]
    ("n_store_load_keys", n_store_load_keys),
    #[cfg(paged_store)]
    ("n_store_load_keys_text", n_store_load_keys_text),
    #[cfg(paged_store)]
    ("n_store_load_prefix", n_store_load_prefix),
    #[cfg(paged_store)]
    ("n_store_load_box", n_store_load_box),
    #[cfg(paged_store)]
    ("n_store_load_range", n_store_load_range),
    // Whole-image URL loads, verified and trusted. Both are available on native (`registry`)
    // and the browser (`--html`) target, where the fetch bridges to JS `fetch()` via the
    // asyncify host import and `crate::integrity` runs the SHA-256 check (loft#678).
    #[cfg(any(
        feature = "registry",
        all(target_arch = "wasm32", not(target_os = "wasi"), not(feature = "wasm"))
    ))]
    ("n_store_load_url", n_store_load_url),
    #[cfg(any(
        feature = "registry",
        all(target_arch = "wasm32", not(target_os = "wasi"), not(feature = "wasm"))
    ))]
    ("n_store_load_url_trusted", n_store_load_url_trusted),
    ("n_eprint", n_eprint),
    ("n_get_store_lock", n_get_store_lock),
    ("n_set_store_lock", n_set_store_lock),
    ("n_protect_store_frees", n_protect_store_frees),
    ("n_unprotect_store_frees", n_unprotect_store_frees),
    ("n_yield_frame", n_yield_frame),
    ("n_now", n_now),
    ("n_ticks", n_ticks),
    // Live dispatch flip (no-op under the interpreter).
    ("n_live_flip", crate::live_control::n_live_flip_stack),
    // Background rebuild (env-driven; active on every tier).
    #[cfg(not(target_arch = "wasm32"))]
    (
        "n_rebuild_start",
        crate::live_rebuild::n_rebuild_start_stack,
    ),
    #[cfg(not(target_arch = "wasm32"))]
    (
        "n_rebuild_status",
        crate::live_rebuild::n_rebuild_status_stack,
    ),
    #[cfg(not(target_arch = "wasm32"))]
    (
        "n_kernel_rebuild_artifact_dest",
        crate::live_rebuild::n_kernel_rebuild_artifact_dest,
    ),
    // Native build swap.
    #[cfg(not(target_arch = "wasm32"))]
    ("n_swap_world", crate::engine_host::n_swap_world),
    #[cfg(not(target_arch = "wasm32"))]
    ("n_swap_start", crate::engine_host::n_swap_start),
    #[cfg(not(target_arch = "wasm32"))]
    ("n_kernel_swap_step", crate::engine_host::n_kernel_swap_step),
    #[cfg(not(target_arch = "wasm32"))]
    ("n_swap_retired", crate::engine_host::n_swap_retired),
    // Single native behind `lib/git`.  Native targets only: it spawns `git`,
    // and browser pages have no subprocess support.
    #[cfg(not(target_arch = "wasm32"))]
    ("n_git_query", crate::git_query::n_git_query),
    // `lib/process` command execution.  Native targets only: browser pages have
    // no subprocess support.
    #[cfg(not(target_arch = "wasm32"))]
    ("n_process_run", crate::process_run::n_process_run),
    // Engine-host kernel natives (declared in `lib/engine_host`; native targets only,
    // wasm uses `KERNEL_FUNCTIONS_WASM` below).
    #[cfg(not(target_arch = "wasm32"))]
    ("n_kernel_listen", crate::engine_host::n_kernel_listen),
    #[cfg(not(target_arch = "wasm32"))]
    ("n_kernel_pump", crate::engine_host::n_kernel_pump),
    #[cfg(not(target_arch = "wasm32"))]
    (
        "n_kernel_next_event",
        crate::engine_host::n_kernel_next_event,
    ),
    #[cfg(not(target_arch = "wasm32"))]
    ("n_kernel_event_cid", crate::engine_host::n_kernel_event_cid),
    #[cfg(not(target_arch = "wasm32"))]
    (
        "n_kernel_event_kind",
        crate::engine_host::n_kernel_event_kind,
    ),
    #[cfg(not(target_arch = "wasm32"))]
    (
        "n_kernel_event_payload_dest",
        crate::engine_host::n_kernel_event_payload_dest,
    ),
    #[cfg(not(target_arch = "wasm32"))]
    ("n_kernel_tick_due", crate::engine_host::n_kernel_tick_due),
    #[cfg(not(target_arch = "wasm32"))]
    ("n_kernel_send", crate::engine_host::n_kernel_send),
    #[cfg(not(target_arch = "wasm32"))]
    (
        "n_kernel_http_fetch",
        crate::engine_host::n_kernel_http_fetch,
    ),
    #[cfg(not(target_arch = "wasm32"))]
    (
        "n_kernel_event_status",
        crate::engine_host::n_kernel_event_status,
    ),
    #[cfg(not(target_arch = "wasm32"))]
    (
        "n_kernel_client_event_status",
        crate::engine_host::n_kernel_client_event_status,
    ),
    #[cfg(not(target_arch = "wasm32"))]
    ("n_kernel_broadcast", crate::engine_host::n_kernel_broadcast),
    #[cfg(not(target_arch = "wasm32"))]
    ("n_kernel_idle", crate::engine_host::n_kernel_idle),
    #[cfg(not(target_arch = "wasm32"))]
    ("n_kernel_clients", crate::engine_host::n_kernel_clients),
    // State-sync UDP channel.  (No cookie native: the handshake cookie rides
    // the WS 101 response as an `X-Loft-UDP` header — transport negotiation is
    // kernel-internal, invisible to loft code.)
    #[cfg(not(target_arch = "wasm32"))]
    ("n_kernel_udp_bound", crate::engine_host::n_kernel_udp_bound),
    // Pure (no sockets): registered on EVERY target — the browser kernel
    // reads the same wire-schema table.
    (
        "n_kernel_sync_class",
        crate::engine_host::n_kernel_sync_class,
    ),
    (
        "n_kernel_sync_class_keyed",
        crate::engine_host::n_kernel_sync_class_keyed,
    ),
    #[cfg(not(target_arch = "wasm32"))]
    ("n_kernel_keyframe", crate::engine_host::n_kernel_keyframe),
    #[cfg(not(target_arch = "wasm32"))]
    ("n_kernel_sync_next", crate::engine_host::n_kernel_sync_next),
    #[cfg(not(target_arch = "wasm32"))]
    ("n_kernel_sync_cid", crate::engine_host::n_kernel_sync_cid),
    #[cfg(not(target_arch = "wasm32"))]
    ("n_kernel_sync_seq", crate::engine_host::n_kernel_sync_seq),
    #[cfg(not(target_arch = "wasm32"))]
    (
        "n_kernel_sync_payload_dest",
        crate::engine_host::n_kernel_sync_payload_dest,
    ),
    // Connector role (the client-side kernel).
    #[cfg(not(target_arch = "wasm32"))]
    ("n_kernel_connect", crate::engine_host::n_kernel_connect),
    #[cfg(not(target_arch = "wasm32"))]
    ("n_kernel_local", crate::engine_host::n_kernel_local),
    #[cfg(not(target_arch = "wasm32"))]
    ("n_kernel_post", crate::engine_host::n_kernel_post),
    #[cfg(not(target_arch = "wasm32"))]
    ("n_kernel_alive", crate::engine_host::n_kernel_alive),
    #[cfg(not(target_arch = "wasm32"))]
    ("n_kernel_stop", crate::engine_host::n_kernel_stop),
    ("n_kernel_frame", crate::engine_host::n_kernel_frame),
    #[cfg(not(target_arch = "wasm32"))]
    (
        "n_kernel_client_pump",
        crate::engine_host::n_kernel_client_pump,
    ),
    #[cfg(not(target_arch = "wasm32"))]
    (
        "n_kernel_client_alive",
        crate::engine_host::n_kernel_client_alive,
    ),
    #[cfg(not(target_arch = "wasm32"))]
    (
        "n_kernel_client_stop",
        crate::engine_host::n_kernel_client_stop,
    ),
    #[cfg(not(target_arch = "wasm32"))]
    (
        "n_kernel_client_next_event",
        crate::engine_host::n_kernel_client_next_event,
    ),
    #[cfg(not(target_arch = "wasm32"))]
    (
        "n_kernel_client_event_kind",
        crate::engine_host::n_kernel_client_event_kind,
    ),
    #[cfg(not(target_arch = "wasm32"))]
    (
        "n_kernel_client_event_cid",
        crate::engine_host::n_kernel_client_event_cid,
    ),
    #[cfg(not(target_arch = "wasm32"))]
    (
        "n_kernel_client_event_payload_dest",
        crate::engine_host::n_kernel_client_event_payload_dest,
    ),
    #[cfg(not(target_arch = "wasm32"))]
    (
        "n_kernel_client_tick_due",
        crate::engine_host::n_kernel_client_tick_due,
    ),
    #[cfg(not(target_arch = "wasm32"))]
    (
        "n_kernel_client_idle",
        crate::engine_host::n_kernel_client_idle,
    ),
    #[cfg(not(target_arch = "wasm32"))]
    (
        "n_kernel_client_send",
        crate::engine_host::n_kernel_client_send,
    ),
    #[cfg(not(target_arch = "wasm32"))]
    (
        "n_kernel_client_sync_next",
        crate::engine_host::n_kernel_client_sync_next,
    ),
    #[cfg(not(target_arch = "wasm32"))]
    (
        "n_kernel_client_sync_seq",
        crate::engine_host::n_kernel_client_sync_seq,
    ),
    #[cfg(not(target_arch = "wasm32"))]
    (
        "n_kernel_client_sync_payload_dest",
        crate::engine_host::n_kernel_client_sync_payload_dest,
    ),
    #[cfg(not(target_arch = "wasm32"))]
    (
        "n_kernel_client_udp_bound",
        crate::engine_host::n_kernel_client_udp_bound,
    ),
    #[cfg(not(target_arch = "wasm32"))]
    (
        "n_kernel_client_frame",
        crate::engine_host::n_kernel_client_frame,
    ),
    #[cfg(not(target_arch = "wasm32"))]
    (
        "n_kernel_default_host_dest",
        crate::engine_host::n_kernel_default_host_dest,
    ),
    ("n_stack_trace", n_stack_trace),
    ("n_reflect_type", n_reflect_type),
    ("n_type_named", n_type_named),
    ("n_reflect_field", n_reflect_field),
    ("n_reflect_field_path", n_reflect_field_path),
    ("n_path_sep", n_path_sep),
    ("n_parse_errors_of", n_parse_errors_of),
    ("n_hash_sorted", n_hash_sorted),
    ("n_vector_sum_int", n_vector_sum_int),
    ("n_radix_sorted", n_radix_sorted),
    ("n_spatial_range", n_spatial_range),
    ("n_trie_prefix", n_trie_prefix),
    ("n_hash_unsorted", n_hash_unsorted),
    ("n_keyed_entry_ints", n_keyed_entry_ints),
    ("n_keyed_entry_text", n_keyed_entry_text),
    // Crypto `n_*` symbols live in the `lib/crypto/native/` cdylib and resolve at
    // runtime via `extensions::wire_native_fns` when `loft_crypto` is loaded.
    ("n_json_parse", n_json_parse),
    ("n_json_null", n_json_null),
    ("n_json_bool", n_json_bool),
    ("n_json_number", n_json_number),
    ("n_json_string", n_json_string),
    ("n_json_array", n_json_array),
    ("n_json_object", n_json_object),
    ("n_keys", n_keys),
    ("n_fields", n_fields),
    ("n_has_field", n_has_field),
    ("n_as_number", n_as_number),
    ("n_as_long", n_as_long),
    ("n_as_bool", n_as_bool),
    ("n_field", n_field),
    ("n_item", n_item),
    ("n_len", n_len),
    ("n_struct_from_jsonvalue", n_struct_from_jsonvalue),
    // Method syntax (`v.len()`) resolves to `t_9JsonValue_<method>`.  Register
    // aliases pointing at the same Rust implementations so method calls dispatch
    // directly through `OpStaticCall` rather than an empty-body bytecode stub.
    ("t_9JsonValue_as_number", n_as_number),
    ("t_9JsonValue_as_long", n_as_long),
    ("t_9JsonValue_as_bool", n_as_bool),
    ("t_9JsonValue_field", n_field),
    ("t_9JsonValue_item", n_item),
    ("t_9JsonValue_len", n_len),
    ("t_9JsonValue_keys", n_keys),
    ("t_9JsonValue_fields", n_fields),
    ("t_9JsonValue_has_field", n_has_field),
];

// ── lib/web natives — wasm-pack build only (TTT v3.5) ────────────────────
//
// Native loft loads these from `lib/web/native/`'s cdylib at runtime.
// The wasm-pack interpreter has no dlopen, so we register them
// statically here under `cfg(all(target_arch="wasm32",
// feature="wasm"))`.  Real impls route to JS via `crate::wasm::host_*`;
// stubs (panicking on call) cover the natives v3.5 doesn't need yet
// so the loft program at least PARSES without "native function not
// loaded" tripping during compilation.
//
// Adding a new lib/web native:
//   1. Declare a Rust impl below.  `wasm` arm calls `host_*`; non-wasm
//      arm panics or returns a sensible default.
//   2. Append `(name, impl)` to `WEB_FUNCTIONS_WASM`.
//   3. JS side: extend `doc/loft-rt.js::createHost` with the matching
//      `host_*` method.

#[cfg(all(target_arch = "wasm32", feature = "wasm"))]
pub const WEB_FUNCTIONS_WASM: &[(&str, Call)] = &[
    ("n_ws_connect", n_ws_connect),
    ("n_ws_client_send", n_ws_client_send),
    ("n_ws_client_send_binary", n_ws_client_send_binary),
    ("n_ws_client_recv", n_ws_client_recv),
    ("n_ws_client_message", n_ws_client_message),
    ("n_ws_client_opcode", n_ws_client_opcode),
    ("n_ws_client_close", n_ws_client_close),
    // Non-WS lib/web natives — stubbed so a `use web` program compiles.
    // Real impls land when a v3.5+ feature actually needs them.
    ("n_http_do", n_stub_panic),
    ("n_http_body", n_stub_empty_text),
    ("n_sleep_ms", n_stub_noop),
    ("n_pack_reset", n_pack_reset),
    ("n_pack_u8", n_pack_u8),
    ("n_pack_u16_le", n_pack_u16_le),
    ("n_pack_u32_le", n_pack_u32_le),
    ("n_pack_take", n_pack_take),
    ("n_byte_at", n_byte_at),
];

#[cfg(all(target_arch = "wasm32", feature = "wasm"))]
fn n_stub_panic(_stores: &mut Stores, _stack: &mut DbRef) {
    panic!("native function not implemented in the browser-WASM build (TTT v3.5 stubs only ws_*)");
}

#[cfg(all(target_arch = "wasm32", feature = "wasm"))]
fn n_stub_empty_text(stores: &mut Stores, stack: &mut DbRef) {
    let s = crate::keys::Str::new("");
    stores.put(stack, s);
}

#[cfg(all(target_arch = "wasm32", feature = "wasm"))]
fn n_stub_noop(stores: &mut Stores, stack: &mut DbRef) {
    // Pop the i32 arg and discard (n_sleep_ms takes one integer).
    let _ = stores.get::<i64>(stack);
}

// ── Real ws_* impls (route to JS host bridge via src/wasm.rs) ──────────

#[cfg(all(target_arch = "wasm32", feature = "wasm"))]
fn n_ws_connect(stores: &mut Stores, stack: &mut DbRef) {
    let url = stores.get::<crate::keys::Str>(stack);
    let id = crate::wasm::host_ws_connect(url.str());
    stores.put(stack, i64::from(id));
}

#[cfg(all(target_arch = "wasm32", feature = "wasm"))]
fn n_ws_client_send(stores: &mut Stores, stack: &mut DbRef) {
    let msg = stores.get::<crate::keys::Str>(stack);
    let id = stores.get::<i64>(stack) as i32;
    let ok = crate::wasm::host_ws_send(id, msg.str(), false);
    stores.put(stack, ok);
}

#[cfg(all(target_arch = "wasm32", feature = "wasm"))]
fn n_ws_client_send_binary(stores: &mut Stores, stack: &mut DbRef) {
    let msg = stores.get::<crate::keys::Str>(stack);
    let id = stores.get::<i64>(stack) as i32;
    let ok = crate::wasm::host_ws_send(id, msg.str(), true);
    stores.put(stack, ok);
}

#[cfg(all(target_arch = "wasm32", feature = "wasm"))]
fn n_ws_client_recv(stores: &mut Stores, stack: &mut DbRef) {
    let id = stores.get::<i64>(stack) as i32;
    let ok = crate::wasm::host_ws_recv(id);
    stores.put(stack, ok);
}

/// Write an owned-`String` text result into the cdylib bridge destination.
/// The web library's text producers (`pack_take`, `ws_client_message`) carry
/// `#native` symbols, so `is_cdylib_text_call` routes them through
/// `n_set_bridge_dest` on both backends; in wasm they bind to `WEB_FUNCTIONS_WASM`
/// directly rather than the FFI bridge, so they consume `bridge_text_dest` the
/// same way `bridge_text_result` does — appending into the caller's work buffer
/// and pushing nothing when set.
#[cfg(all(target_arch = "wasm32", feature = "wasm"))]
fn put_owned_text_or_dest(stores: &mut Stores, stack: &mut DbRef, s: String) {
    if let Some(dest) = stores.bridge_text_dest.take() {
        if !s.is_empty() {
            stores
                .store_mut(&dest)
                .addr_mut::<String>(dest.rec, dest.pos)
                .push_str(&s);
        }
        return;
    }
    // See `extensions::bridge_text_result`: missing `bridge_text_dest` indicates an
    // uncovered value position for this `#native` text producer; assert in debug
    // builds and push an empty `Str`.
    let _ = s;
    debug_assert!(
        false,
        "wasm #native text return reached without a dest (uncovered value \
         position) — @PLN10 N2b coverage gap"
    );
    stores.put(stack, crate::keys::Str::new(""));
}

#[cfg(all(target_arch = "wasm32", feature = "wasm"))]
fn n_ws_client_message(stores: &mut Stores, stack: &mut DbRef) {
    let msg = crate::wasm::host_ws_last_message();
    put_owned_text_or_dest(stores, stack, msg);
}

#[cfg(all(target_arch = "wasm32", feature = "wasm"))]
fn n_ws_client_opcode(stores: &mut Stores, stack: &mut DbRef) {
    let op = crate::wasm::host_ws_last_opcode();
    stores.put(stack, i64::from(op));
}

#[cfg(all(target_arch = "wasm32", feature = "wasm"))]
fn n_ws_client_close(stores: &mut Stores, stack: &mut DbRef) {
    let id = stores.get::<i64>(stack) as i32;
    crate::wasm::host_ws_close(id);
}

// ── Pack helpers: the web library's byte helpers, shared by every target (`web_bytes`) ──

#[cfg(all(target_arch = "wasm32", feature = "wasm"))]
fn n_pack_reset(stores: &mut Stores, _stack: &mut DbRef) {
    crate::web_bytes::pack_reset(&mut stores.web);
}

#[cfg(all(target_arch = "wasm32", feature = "wasm"))]
fn n_pack_u8(stores: &mut Stores, stack: &mut DbRef) {
    let b = stores.get::<i64>(stack);
    crate::web_bytes::pack_u8(&mut stores.web, b);
}

#[cfg(all(target_arch = "wasm32", feature = "wasm"))]
fn n_pack_u16_le(stores: &mut Stores, stack: &mut DbRef) {
    let v = stores.get::<i64>(stack);
    crate::web_bytes::pack_u16_le(&mut stores.web, v);
}

#[cfg(all(target_arch = "wasm32", feature = "wasm"))]
fn n_pack_u32_le(stores: &mut Stores, stack: &mut DbRef) {
    let v = stores.get::<i64>(stack);
    crate::web_bytes::pack_u32_le(&mut stores.web, v);
}

#[cfg(all(target_arch = "wasm32", feature = "wasm"))]
fn n_pack_take(stores: &mut Stores, stack: &mut DbRef) {
    let s = crate::web_bytes::pack_take(&mut stores.web);
    put_owned_text_or_dest(stores, stack, s);
}

#[cfg(all(target_arch = "wasm32", feature = "wasm"))]
fn n_byte_at(stores: &mut Stores, stack: &mut DbRef) {
    let t = stores.get::<crate::keys::Str>(stack);
    let idx = stores.get::<i64>(stack);
    let b = crate::web_bytes::byte_at(idx, t.str());
    stores.put(stack, b);
}

/// Browser kernel: the connector role's natives over the browser's own
/// machinery, registered under the same symbols as the native connector so
/// `lib/engine_host` (and every script over it) is shared verbatim.
#[cfg(all(target_arch = "wasm32", feature = "wasm"))]
pub const KERNEL_FUNCTIONS_WASM: &[(&str, Call)] = &[
    (
        "n_kernel_connect",
        crate::engine_host::browser::n_kernel_connect,
    ),
    (
        "n_kernel_local",
        crate::engine_host::browser::n_kernel_local,
    ),
    ("n_kernel_post", crate::engine_host::browser::n_kernel_post),
    (
        "n_kernel_frame",
        crate::engine_host::browser::n_kernel_frame,
    ),
    (
        "n_kernel_client_pump",
        crate::engine_host::browser::n_kernel_client_pump,
    ),
    (
        "n_kernel_client_alive",
        crate::engine_host::browser::n_kernel_client_alive,
    ),
    (
        "n_kernel_client_stop",
        crate::engine_host::browser::n_kernel_client_stop,
    ),
    (
        "n_kernel_client_next_event",
        crate::engine_host::browser::n_kernel_client_next_event,
    ),
    (
        "n_kernel_client_event_kind",
        crate::engine_host::browser::n_kernel_client_event_kind,
    ),
    (
        "n_kernel_client_event_cid",
        crate::engine_host::browser::n_kernel_client_event_cid,
    ),
    (
        "n_kernel_client_event_payload_dest",
        crate::engine_host::browser::n_kernel_client_event_payload_dest,
    ),
    (
        "n_kernel_client_tick_due",
        crate::engine_host::browser::n_kernel_client_tick_due,
    ),
    (
        "n_kernel_client_idle",
        crate::engine_host::browser::n_kernel_client_idle,
    ),
    (
        "n_kernel_client_send",
        crate::engine_host::browser::n_kernel_client_send,
    ),
    (
        "n_kernel_client_sync_next",
        crate::engine_host::browser::n_kernel_client_sync_next,
    ),
    (
        "n_kernel_client_sync_seq",
        crate::engine_host::browser::n_kernel_client_sync_seq,
    ),
    (
        "n_kernel_client_sync_payload_dest",
        crate::engine_host::browser::n_kernel_client_sync_payload_dest,
    ),
    (
        "n_kernel_client_udp_bound",
        crate::engine_host::browser::n_kernel_client_udp_bound,
    ),
    (
        "n_kernel_client_frame",
        crate::engine_host::browser::n_kernel_client_frame,
    ),
    (
        "n_kernel_default_host_dest",
        crate::engine_host::browser::n_kernel_default_host_dest,
    ),
    // Living-page swap (page-driven; see `wasm.rs`).
    ("n_swap_world", crate::engine_host::browser::n_swap_world),
    ("n_swap_start", crate::engine_host::browser::n_swap_start),
    // Called unconditionally by the shared `client_loop` (`kernel_swap_step` on every turn,
    // `swap_retired` on reconnect) even when a page cannot swap (loft#1189).
    (
        "n_kernel_swap_step",
        crate::engine_host::browser::n_kernel_swap_step,
    ),
    (
        "n_swap_retired",
        crate::engine_host::browser::n_swap_retired,
    ),
    // Filled into every `Event` by `client_loop` (loft#1189); guarded against drift by
    // `engine_host_kernel::the_browser_kernel_supplies_every_native_the_client_path_calls`.
    (
        "n_kernel_client_event_status",
        crate::engine_host::browser::n_kernel_client_event_status,
    ),
];

/// `LOFT_TRACE_ASSERTS=<path>` — append `file:line` for every `assert` that executes.
///
/// Diffing this trace against `assert(` sites in source exposes assertions that never
/// run (skipped files, uncalled functions, untaken branches), and verifies the
/// compiler-injected source positions (loft#625).  Generated `--native` binaries call
/// this same helper and append to the same file across processes; when unset, the
/// check costs one `OnceLock` read.
fn trace_assert_site(file: &str, line: i64) {
    use std::io::Write;
    use std::sync::OnceLock;
    static SINK: OnceLock<Option<std::sync::Mutex<std::fs::File>>> = OnceLock::new();
    let sink = SINK.get_or_init(|| {
        std::env::var("LOFT_TRACE_ASSERTS").ok().and_then(|path| {
            crate::file_access::open_with(
                path,
                std::fs::OpenOptions::new().create(true).append(true),
            )
            .ok()
            .map(std::sync::Mutex::new)
        })
    });
    if let Some(m) = sink
        && let Ok(mut f) = m.lock()
    {
        let _ = writeln!(f, "{file}:{line}");
    }
}

fn n_assert(stores: &mut Stores, stack: &mut DbRef) {
    let v_line = stores.get::<i64>(stack);
    let v_file = stores.get::<Str>(stack);
    let v_message = stores.get::<Str>(stack);
    let v_test = stores.get::<bool>(stack);
    trace_assert_site(v_file.str(), v_line);
    if stores.report_asserts {
        stores.assert_results.push((
            v_test,
            v_message.str().to_string(),
            v_file.str().to_string(),
            v_line as u32,
        ));
        if !v_test {
            stores.had_fatal = true;
        }
        return;
    }
    if v_test {
        return;
    }
    // Production mode logs and continues (@C66).  `runtime_error::logged_in_production`
    // is shared with the emitted native body so both backends decide identically (loft#1263).
    {
        let kind = crate::runtime_error::RuntimeErrorKind::AssertionFailed {
            message: v_message.str().to_string(),
        };
        if crate::runtime_error::logged_in_production(stores, &kind, v_file.str(), v_line as u32) {
            return;
        }
    }
    // Record a typed `RuntimeError` on `Stores` so `State::execute_argv` halts
    // cleanly and `main.rs` renders the failure diagnostic.
    stores.raise_runtime_error(Box::new(
        crate::runtime_error::RuntimeError::assertion_failed(
            v_message.str().to_string(),
            v_file.str(),
            v_line as u32,
        ),
    ));
    stores.had_fatal = true;
}

fn n_panic(stores: &mut Stores, stack: &mut DbRef) {
    let v_line = stores.get::<i64>(stack);
    let v_file = stores.get::<Str>(stack);
    let v_message = stores.get::<Str>(stack);
    // Same shared decision as `n_assert` above.
    {
        let kind = crate::runtime_error::RuntimeErrorKind::UserPanic {
            message: v_message.str().to_string(),
        };
        if crate::runtime_error::logged_in_production(stores, &kind, v_file.str(), v_line as u32) {
            return;
        }
    }
    // Record a `UserPanic` runtime error on `Stores`, halting dispatch like `n_assert`.
    stores.raise_runtime_error(Box::new(crate::runtime_error::RuntimeError::user_panic(
        v_message.str().to_string(),
        v_file.str(),
        v_line as u32,
    )));
    stores.had_fatal = true;
}

/// `exit(code)`: halt the dispatch loop through the runtime-error path with an `Exit`
/// kind, which `main.rs` turns into the process status in silence.  Not through
/// `logged_in_production`: ending the program is what was asked for, in every mode.
fn n_exit(stores: &mut Stores, stack: &mut DbRef) {
    let v_code = stores.get::<i64>(stack);
    stores.raise_runtime_error(Box::new(crate::runtime_error::RuntimeError::exit(v_code)));
    stores.had_fatal = true;
}

/// The test ledger's instrumented operator (`loft::ledger::op`).
fn n___ledger(stores: &mut Stores, stack: &mut DbRef) {
    let v_b = stores.get::<i64>(stack);
    let v_a = stores.get::<i64>(stack);
    let v_kind = stores.get::<i64>(stack);
    let v_site = stores.get::<i64>(stack);
    stores.put(stack, crate::ledger::op(v_site, v_kind, v_a, v_b));
}

/// [`n___ledger`] for a division or remainder: a zero divisor reports as `OpDivInt` does.
fn n___ledger_div(stores: &mut Stores, stack: &mut DbRef) {
    let v_b = stores.get::<i64>(stack);
    let v_a = stores.get::<i64>(stack);
    let v_kind = stores.get::<i64>(stack);
    let v_site = stores.get::<i64>(stack);
    if v_b == 0 {
        stores.raise_recoverable_runtime(crate::runtime_error::RuntimeErrorKind::DivideByZero);
    }
    stores.put(stack, crate::ledger::op(v_site, v_kind, v_a, v_b));
}

/// `@FR-R-QuietLog` — would a record of this severity from this file be written?  No logger
/// writes nothing, so the answer is no.
fn n___log_on(stores: &mut Stores, stack: &mut DbRef) {
    let v_file = stores.get::<Str>(stack);
    let v_severity = stores.get::<i64>(stack);
    let sev = match v_severity {
        0 => Severity::Info,
        1 => Severity::Warn,
        2 => Severity::Error,
        _ => Severity::Fatal,
    };
    let on = stores
        .logger
        .as_ref()
        .and_then(|l| l.lock().ok().map(|lg| lg.enabled(sev, v_file.str())));
    stores.put(stack, on.unwrap_or(false));
}

fn n_log_info(stores: &mut Stores, stack: &mut DbRef) {
    let v_line = stores.get::<i64>(stack);
    let v_file = stores.get::<Str>(stack);
    let v_message = stores.get::<Str>(stack);
    if let Some(ref logger) = stores.logger
        && let Ok(mut lg) = logger.lock()
    {
        lg.log(Severity::Info, v_file.str(), v_line as u32, v_message.str());
    }
}

fn n_log_warn(stores: &mut Stores, stack: &mut DbRef) {
    let v_line = stores.get::<i64>(stack);
    let v_file = stores.get::<Str>(stack);
    let v_message = stores.get::<Str>(stack);
    if let Some(ref logger) = stores.logger
        && let Ok(mut lg) = logger.lock()
    {
        lg.log(Severity::Warn, v_file.str(), v_line as u32, v_message.str());
    }
}

fn n_log_error(stores: &mut Stores, stack: &mut DbRef) {
    let v_line = stores.get::<i64>(stack);
    let v_file = stores.get::<Str>(stack);
    let v_message = stores.get::<Str>(stack);
    if let Some(ref logger) = stores.logger
        && let Ok(mut lg) = logger.lock()
    {
        lg.log(
            Severity::Error,
            v_file.str(),
            v_line as u32,
            v_message.str(),
        );
    }
}

fn n_log_fatal(stores: &mut Stores, stack: &mut DbRef) {
    let v_line = stores.get::<i64>(stack);
    let v_file = stores.get::<Str>(stack);
    let v_message = stores.get::<Str>(stack);
    if let Some(ref logger) = stores.logger
        && let Ok(mut lg) = logger.lock()
    {
        lg.log(
            Severity::Fatal,
            v_file.str(),
            v_line as u32,
            v_message.str(),
        );
    }
}

// Interpreter handler for `write_text_raw` — mirrors its `#rust` template.
// `write` (a loft fn) wraps the bool into a FileResult; this pushes the bool.
fn n_write_text_raw(stores: &mut Stores, stack: &mut DbRef) {
    let v_v = stores.get::<Str>(stack);
    let v_file = stores.get::<DbRef>(stack);
    let new_value = stores.write_file(&v_file, v_v.str());
    stores.put(stack, new_value);
}

fn n_env_variables(stores: &mut Stores, stack: &mut DbRef) {
    let new_value = { stores.os_variables() };
    stores.put(stack, new_value);
}

/// Interpreter handler for `c_library_available(soname)`.
///
/// The interpreter half of a query whose `--native` half is the `#rust` body on
/// the same declaration; both call `c_libs::library_available`, so the two
/// backends cannot answer differently about the same library.
///
/// Without the `native-extensions` feature there is no `dlopen` to ask, and the
/// honest answer is false — a build that cannot load a C library certainly
/// cannot call into one.
fn n_c_library_available(stores: &mut Stores, stack: &mut DbRef) {
    let soname = stores.get::<crate::keys::Str>(stack);
    #[cfg(feature = "native-extensions")]
    let ok = crate::c_libs::library_available(soname.str());
    #[cfg(not(feature = "native-extensions"))]
    let ok = {
        let _ = soname;
        false
    };
    stores.put(stack, ok);
}

// Destination-passing variant of `env_variable`: writes the variable's value, or
// null when unset (`text_null::put`).  Routed by `is_text_dest_native`.
fn n_env_variable_dest(stores: &mut Stores, stack: &mut DbRef) {
    let dest = stores.get::<DbRef>(stack);
    let v_name = stores.get::<Str>(stack);
    let value = stores.os_variable(v_name.str());
    crate::text_null::put(
        stores
            .store_mut(&dest)
            .addr_mut::<String>(dest.rec, dest.pos),
        &value,
    );
}

// Reads all program input as one text: stdin on native/WASI, the JS host on
// --html (via the loft_io host-import branch in the #rust template — the
// interpreter never runs under --html, so this dest variant always reads
// stdin).  Non-null ("" when empty), so it writes straight into the caller's
// buffer.  Routed by `is_text_dest_native`.  Sibling of n_env_variable_dest.
fn n_host_output(stores: &mut Stores, stack: &mut DbRef) {
    let msg = stores.get::<Str>(stack).str().to_owned();
    stores.host_output_native(&msg);
}

fn n_host_input_dest(stores: &mut Stores, stack: &mut DbRef) {
    let dest = stores.get::<DbRef>(stack);
    let v_wait_ms = stores.get::<i64>(stack);
    let value = stores.host_input_native(v_wait_ms);
    stores
        .store_mut(&dest)
        .addr_mut::<String>(dest.rec, dest.pos)
        .push_str(&value);
}

fn t_4text_byte_at(stores: &mut Stores, stack: &mut DbRef) {
    let v_i = stores.get::<i64>(stack);
    let v_self = stores.get::<Str>(stack);
    let new_value = Stores::text_byte_at_native(v_self.str(), v_i);
    stores.put(stack, new_value);
}

/// Destination-passing variant of `text_from_bytes` (`is_text_dest_native`).
/// Decodes the `vector<u8>` argument as UTF-8 and appends the result directly
/// into the caller's return buffer.  Invalid UTF-8 leaves the buffer empty
/// (matching `text_from_bytes_native`).
fn n_text_from_bytes_dest(stores: &mut Stores, stack: &mut DbRef) {
    let dest = stores.get::<DbRef>(stack);
    let v_bytes = stores.get::<DbRef>(stack);
    let new_value = stores.text_from_bytes_native(v_bytes);
    stores
        .store_mut(&dest)
        .addr_mut::<String>(dest.rec, dest.pos)
        .push_str(&new_value);
}

/// `text_from_byte_range(bytes, lo, hi)`, destination-passing like `n_text_from_bytes_dest`:
/// the range's text pushed straight into the caller's return buffer, no slice built.
fn n_text_from_byte_range_dest(stores: &mut Stores, stack: &mut DbRef) {
    let dest = stores.get::<DbRef>(stack);
    let v_hi = stores.get::<i64>(stack);
    let v_lo = stores.get::<i64>(stack);
    let v_bytes = stores.get::<DbRef>(stack);
    let new_value = stores.text_from_bytes_range(v_bytes, v_lo, v_hi);
    stores
        .store_mut(&dest)
        .addr_mut::<String>(dest.rec, dest.pos)
        .push_str(&new_value);
}

fn t_4text_starts_with(stores: &mut Stores, stack: &mut DbRef) {
    let v_value = stores.get::<Str>(stack);
    let v_self = stores.get::<Str>(stack);
    let new_value = { v_self.str().starts_with(v_value.str()) };
    stores.put(stack, new_value);
}

fn t_4text_ends_with(stores: &mut Stores, stack: &mut DbRef) {
    let v_value = stores.get::<Str>(stack);
    let v_self = stores.get::<Str>(stack);
    let new_value = { v_self.str().ends_with(v_value.str()) };
    stores.put(stack, new_value);
}

fn t_4text_trim(stores: &mut Stores, stack: &mut DbRef) {
    let v_both = stores.get::<Str>(stack);
    let new_value = { v_both.str().trim() };
    stores.put(stack, new_value);
}

fn t_4text_trim_start(stores: &mut Stores, stack: &mut DbRef) {
    let v_self = stores.get::<Str>(stack);
    let new_value = { v_self.str().trim_start() };
    stores.put(stack, new_value);
}

fn t_4text_trim_end(stores: &mut Stores, stack: &mut DbRef) {
    let v_self = stores.get::<Str>(stack);
    let new_value = { v_self.str().trim_end() };
    stores.put(stack, new_value);
}

fn t_4text_find(stores: &mut Stores, stack: &mut DbRef) {
    let v_value = stores.get::<Str>(stack);
    let v_self = stores.get::<Str>(stack);
    let new_value: i64 = {
        if let Some(v) = v_self.str().find(v_value.str()) {
            v as i64
        } else {
            i64::MIN
        }
    };
    stores.put(stack, new_value);
}

fn t_4text_rfind(stores: &mut Stores, stack: &mut DbRef) {
    let v_value = stores.get::<Str>(stack);
    let v_self = stores.get::<Str>(stack);
    let new_value: i64 = {
        if let Some(v) = v_self.str().rfind(v_value.str()) {
            v as i64
        } else {
            i64::MIN
        }
    };
    stores.put(stack, new_value);
}

fn t_4text_contains(stores: &mut Stores, stack: &mut DbRef) {
    let v_value = stores.get::<Str>(stack);
    let v_self = stores.get::<Str>(stack);
    let new_value = { v_self.str().contains(v_value.str()) };
    stores.put(stack, new_value);
}

fn t_4text_replace_dest(stores: &mut Stores, stack: &mut DbRef) {
    let dest = stores.get::<DbRef>(stack);
    let v_with = stores.get::<Str>(stack);
    let v_value = stores.get::<Str>(stack);
    let v_self = stores.get::<Str>(stack);
    let out = stores
        .store_mut(&dest)
        .addr_mut::<String>(dest.rec, dest.pos);
    // `@FR-E-NullArg` — a null text answers null.
    if v_self.is_null() {
        crate::text_null::set_null(out);
        return;
    }
    out.push_str(&v_self.str().replace(v_value.str(), v_with.str()));
}

fn t_4text_to_lowercase_dest(stores: &mut Stores, stack: &mut DbRef) {
    let dest = stores.get::<DbRef>(stack);
    let v_self = stores.get::<Str>(stack);
    let out = stores
        .store_mut(&dest)
        .addr_mut::<String>(dest.rec, dest.pos);
    // `@FR-E-NullArg` — a null text answers null.
    if v_self.is_null() {
        crate::text_null::set_null(out);
        return;
    }
    out.push_str(&v_self.str().to_lowercase());
}

fn t_4text_to_uppercase_dest(stores: &mut Stores, stack: &mut DbRef) {
    let dest = stores.get::<DbRef>(stack);
    let v_self = stores.get::<Str>(stack);
    let out = stores
        .store_mut(&dest)
        .addr_mut::<String>(dest.rec, dest.pos);
    // `@FR-E-NullArg` — a null text answers null.
    if v_self.is_null() {
        crate::text_null::set_null(out);
        return;
    }
    out.push_str(&v_self.str().to_uppercase());
}

fn t_9character_is_lowercase(stores: &mut Stores, stack: &mut DbRef) {
    let v_self = stores.get::<char>(stack);
    stores.put(stack, v_self.is_lowercase());
}

fn t_9character_is_uppercase(stores: &mut Stores, stack: &mut DbRef) {
    let v_self = stores.get::<char>(stack);
    stores.put(stack, v_self.is_uppercase());
}

fn t_9character_is_numeric(stores: &mut Stores, stack: &mut DbRef) {
    let v_self = stores.get::<char>(stack);
    stores.put(stack, v_self.is_numeric());
}

fn t_9character_is_alphanumeric(stores: &mut Stores, stack: &mut DbRef) {
    let v_self = stores.get::<char>(stack);
    stores.put(stack, v_self.is_alphanumeric());
}

fn t_9character_is_alphabetic(stores: &mut Stores, stack: &mut DbRef) {
    let v_self = stores.get::<char>(stack);
    stores.put(stack, v_self.is_alphabetic());
}

fn t_9character_is_whitespace(stores: &mut Stores, stack: &mut DbRef) {
    let v_self = stores.get::<char>(stack);
    stores.put(stack, v_self.is_whitespace());
}

fn t_9character_is_control(stores: &mut Stores, stack: &mut DbRef) {
    let v_self = stores.get::<char>(stack);
    stores.put(stack, v_self.is_control());
}

fn n_arguments(stores: &mut Stores, stack: &mut DbRef) {
    let new_value = { stores.os_arguments() };
    stores.put(stack, new_value);
}

// Destination-passing variant of `ymd_days_ago`: always non-null, written
// directly into the caller's buffer.  Routed by `is_text_dest_native`.
fn n_ymd_days_ago_dest(stores: &mut Stores, stack: &mut DbRef) {
    let dest = stores.get::<DbRef>(stack);
    let v_days = stores.get::<i64>(stack);
    let s = Stores::ymd_days_ago_native(v_days);
    stores
        .store_mut(&dest)
        .addr_mut::<String>(dest.rec, dest.pos)
        .push_str(&s);
}

// Destination-passing variant of `store_memory`: always non-null, written
// directly into the caller's buffer.  Routed by `is_text_dest_native`.
fn n_store_memory_dest(stores: &mut Stores, stack: &mut DbRef) {
    let dest = stores.get::<DbRef>(stack);
    let report = stores.memory_report();
    stores
        .store_mut(&dest)
        .addr_mut::<String>(dest.rec, dest.pos)
        .push_str(&report);
}

fn n_mtime(stores: &mut Stores, stack: &mut DbRef) {
    let v_path = stores.get::<Str>(stack);
    let result = stores.fs_mtime_at(v_path.str());
    stores.put(stack, result);
}

/// Interpreter handler for `is_dir` — mirrors the `#rust` template in
/// `default/02_files.loft`.  Resolves the path against the program anchor,
/// then stats it.
fn n_is_dir(stores: &mut Stores, stack: &mut DbRef) {
    let v_path = stores.get::<Str>(stack);
    let new_value = stores.fs_is_dir_at(v_path.str());
    stores.put(stack, new_value);
}

/// Interpreter handler for `is_symlink` — mirrors the `#rust` template in
/// `default/02_files.loft`.
fn n_is_symlink(stores: &mut Stores, stack: &mut DbRef) {
    let v_path = stores.get::<Str>(stack);
    let new_value = stores.fs_is_symlink_at(v_path.str());
    stores.put(stack, new_value);
}

/// Interpreter handler for `is_file` — mirrors the `#rust` template in
/// `default/02_files.loft`.
fn n_is_file(stores: &mut Stores, stack: &mut DbRef) {
    let v_path = stores.get::<Str>(stack);
    let new_value = stores.fs_is_file_at(v_path.str());
    stores.put(stack, new_value);
}

/// Interpreter handler for `list_dir` — mirrors the `#rust` template in
/// `default/02_files.loft`.  `fs_list_dir` re-homes the path internally and
/// returns the `vector<text>` of sorted entry names.
fn n_list_dir(stores: &mut Stores, stack: &mut DbRef) {
    let v_path = stores.get::<Str>(stack);
    let new_value = stores.fs_list_dir(v_path.str());
    stores.put(stack, new_value);
}

/// Interpreter handler for `read_bytes` — mirrors the `#rust` template in
/// `default/02_files.loft`.  Returns the file contents as a `vector<u8>`.
fn n_read_bytes(stores: &mut Stores, stack: &mut DbRef) {
    let v_path = stores.get::<Str>(stack);
    let new_value = stores.fs_read_bytes(v_path.str());
    stores.put(stack, new_value);
}

/// Interpreter handler for `file_map` — mirrors the `#rust` template in
/// `default/02_files.loft`.  Answers the file's bytes as a `vector<u8>` over a foreign
/// store.
fn n_file_map(stores: &mut Stores, stack: &mut DbRef) {
    let v_path = stores.get::<Str>(stack);
    let new_value = stores.fs_file_map(v_path.str());
    stores.put(stack, new_value);
}

/// Interpreter handler for `write_bytes` — mirrors the `#rust` template in
/// `default/02_files.loft`.  Arguments are popped in REVERSE declaration
/// order (last-pushed first), so the `vector<u8>` payload comes off the stack
/// before the path — matching the generated handler convention
/// (`move_file` pops `to` then `from`; `get_dir` pops `result` then `path`).
fn n_write_bytes(stores: &mut Stores, stack: &mut DbRef) {
    let v_bytes = stores.get::<DbRef>(stack);
    let v_path = stores.get::<Str>(stack);
    let new_value = stores.fs_write_bytes(v_path.str(), v_bytes);
    stores.put(stack, new_value);
}

/// Interpreter handler for `store_persist_copy`.  Pops a path (`text`) and a
/// reference (`DbRef`), then writes a rebuilt image of that slot laid out so a
/// paged reader touches few pages, without re-rooting the live slot.  Args pop
/// in reverse: path, then reference.  See `Stores::persist_copy`.
#[cfg(feature = "mmap")]
fn n_store_persist_copy(stores: &mut Stores, stack: &mut DbRef) {
    let v_path = stores.get::<Str>(stack);
    let v_ref = stores.get::<DbRef>(stack);
    let ok = stores.persist_copy(v_ref.store_nr, std::path::Path::new(v_path.str()));
    stores.put(stack, ok);
}

/// Interpreter handler for `store_verify` — structural integrity check of a
/// store-rooted collection's heap graph (every pointer targets a live record).
/// Ungated so all builds can run integrity checks.
fn n_store_verify(stores: &mut Stores, stack: &mut DbRef) {
    let v_ref = stores.get::<DbRef>(stack);
    let ok = stores.verify_graph_ok(&v_ref);
    stores.put(stack, ok);
}

/// Interpreter handler for `store_reclaim` — release the store's free tail and
/// return the reclaimed byte count; mirrors the `#rust` template in
/// `default/02_files.loft`.
fn n_store_reclaim(stores: &mut Stores, stack: &mut DbRef) {
    let v_ref = stores.get::<DbRef>(stack);
    let bytes = stores.reclaim_store(v_ref.store_nr);
    stores.put(stack, bytes);
}

/// Interpreter handler for `store_load` — heap-load a persisted store image
/// into the referenced collection's slot (portable, non-durable).  Ungated:
/// works without the `mmap` feature via an in-memory copy with no live file
/// handle.  See `Stores::load_path` and `default/02_files.loft`.
fn n_store_load(stores: &mut Stores, stack: &mut DbRef) {
    let v_path = stores.get::<Str>(stack);
    let v_ref = stores.get::<DbRef>(stack);
    let ok = stores.load_path(v_ref.store_nr, std::path::Path::new(v_path.str()));
    stores.put(stack, ok);
}

/// Interpreter handlers for the drain after a converting load: the next owed
/// fill's key, its record, and the end of the drain.
fn n_store_upgrade_owed_next(stores: &mut Stores, stack: &mut DbRef) {
    let k = stores.owed_next();
    stores.put(stack, k);
}

fn n_store_upgrade_owed_record(stores: &mut Stores, stack: &mut DbRef) {
    let r = stores.owed_record();
    stores.put(stack, r);
}

fn n_store_upgrade_owed_finish(stores: &mut Stores, stack: &mut DbRef) {
    let ok = stores.owed_finish();
    stores.put(stack, ok);
}

/// The `old` record of the owed routine call, and the release it comes from.
fn n_store_upgrade_owed_old(stores: &mut Stores, stack: &mut DbRef) {
    let r = stores.owed_old();
    stores.put(stack, r);
}

fn n_store_upgrade_owed_from(stores: &mut Stores, stack: &mut DbRef) {
    let r = stores.owed_from();
    stores.put(stack, r);
}

/// Register a record type's `upgrade` routine.  Args pop in reverse: version, old, tp.
fn n_store_upgrade_routine(stores: &mut Stores, stack: &mut DbRef) {
    let version = stores.get::<i64>(stack) as u16;
    let old = stores.get::<i64>(stack) as u16;
    let tp = stores.get::<i64>(stack) as u16;
    stores.upgrade_routine(tp, old, version);
}

/// Interpreter handler for `store_bind_lazy` — bind a collection to a lazy
/// source so a lookup miss fetches that entry instead of answering absent.
/// Args pop in reverse: source, local.
///
/// Gated to match its registry entry above: the fetch a miss performs is the
/// paged reader, so without `paged_store` there is nothing to bind TO.  The two
/// must carry the same `#[cfg]` — an entry without its handler fails the wasm
/// build outright, and a handler without its entry is this silent dead-code
/// warning, visible only in a `--no-default-features` build.
#[cfg(paged_store)]
fn n_store_bind_lazy(stores: &mut Stores, stack: &mut DbRef) {
    let v_source = stores.get::<Str>(stack);
    let v_ref = stores.get::<DbRef>(stack);
    // `bind_lazy` owns the verdict, including the refusal a kind mismatch
    // decides (loft#802) — deriving any part of it here would be the second
    // home for one fact, and the `#rust` body in `02_files.loft` would have to
    // grow the same copy.
    let ok = v_ref.rec != 0 && stores.bind_lazy(&v_ref, v_source.str());
    stores.put(stack, ok);
}

/// Interpreter handler for `store_lazy_query` — run an explicit condition
/// against the bound database source and pull every matching row into the
/// collection; returns how many records it gained.  Args pop in reverse:
/// condition, local.
///
/// Gated on `native-extensions` to match its registry entry: the query is driven
/// through `c_call::resolve`, which is that feature's whole surface.
#[cfg(feature = "native-extensions")]
fn n_store_lazy_query(stores: &mut Stores, stack: &mut DbRef) {
    let v_condition = stores.get::<Str>(stack);
    let coll = stores.get::<DbRef>(stack);
    let added = stores.lazy_query(&coll, v_condition.str());
    stores.put(stack, added);
}

/// Interpreter handler for `store_lazy_range` — pull a whole key range from
/// the bound database source in one query; returns how many records the
/// collection gained.  Args pop in reverse: hi, lo, local.
#[cfg(feature = "native-extensions")]
fn n_store_lazy_range(stores: &mut Stores, stack: &mut DbRef) {
    let v_hi = stores.get::<i64>(stack);
    let v_lo = stores.get::<i64>(stack);
    let coll = stores.get::<DbRef>(stack);
    let added = stores.lazy_range(&coll, v_lo, v_hi);
    stores.put(stack, added);
}

/// Interpreter handler for `store_lazy_error` — reason why the last fetch
/// could not reach the collection's source, or `""` when healthy.
fn n_store_lazy_error_dest(stores: &mut Stores, stack: &mut DbRef) {
    let dest = stores.get::<DbRef>(stack);
    let coll = stores.get::<DbRef>(stack);
    let msg = stores.lazy_error(&coll);
    stores
        .store_mut(&dest)
        .addr_mut::<String>(dest.rec, dest.pos)
        .push_str(&msg);
}

/// Interpreter handler for `store_lazy_faults` — how many fetches could not
/// reach the source (`0` when healthy).
fn n_store_lazy_faults(stores: &mut Stores, stack: &mut DbRef) {
    let coll = stores.get::<DbRef>(stack);
    let n = stores.lazy_faults(&coll);
    stores.put(stack, n);
}

/// Interpreter handler for `store_lazy_clear` — acknowledge and clear sticky
/// lazy-source failures.
fn n_store_lazy_clear(stores: &mut Stores, stack: &mut DbRef) {
    let coll = stores.get::<DbRef>(stack);
    let had = stores.lazy_clear(&coll);
    stores.put(stack, had);
}

/// Interpreter handler for `store_lazy_fail` — record a loft driver's failure
/// to reach its source into the same sticky channel a Rust source uses.  Args
/// pop in reverse: why, local.
///
/// It exists because a driver's third answer does not fit its return value: `1`
/// and `0` are inserted and absent, and "the source is down" carries a reason
/// that a caller must be able to tell apart from "no such key".
fn n_store_lazy_fail(stores: &mut Stores, stack: &mut DbRef) {
    let v_why = stores.get::<Str>(stack);
    let coll = stores.get::<DbRef>(stack);
    stores.lazy_fail(&coll, v_why.str());
}

/// Interpreter handler for `store_load_key` — load one integer-keyed entry from
/// a persisted hash image, fetching only the pages the lookup touches.  Args
/// pop in reverse: key, path, local.
#[cfg(paged_store)]
fn n_store_load_key(stores: &mut Stores, stack: &mut DbRef) {
    let v_key = stores.get::<i64>(stack);
    let v_path = stores.get::<Str>(stack);
    let v_ref = stores.get::<DbRef>(stack);
    let ok = stores.load_key(&v_ref, v_path.str(), v_key);
    stores.put(stack, ok);
}

/// Interpreter handler for `store_load_key_text` — load one text-keyed entry.
/// Args pop in reverse: key, path, local.
#[cfg(paged_store)]
fn n_store_load_key_text(stores: &mut Stores, stack: &mut DbRef) {
    let v_key = stores.get::<Str>(stack);
    let v_path = stores.get::<Str>(stack);
    let v_ref = stores.get::<DbRef>(stack);
    let ok = stores.load_key_text(&v_ref, v_path.str(), v_key.str());
    stores.put(stack, ok);
}

/// Interpreter handler for `store_load_prefix` — load every entry whose text key
/// begins with `pre` from a persisted trie; returns the count.  Args pop in
/// reverse: limit, pre, path, local.
#[cfg(paged_store)]
fn n_store_load_prefix(stores: &mut Stores, stack: &mut DbRef) {
    let v_limit = stores.get::<i64>(stack);
    let v_pre = stores.get::<Str>(stack);
    let v_path = stores.get::<Str>(stack);
    let v_ref = stores.get::<DbRef>(stack);
    let n = stores.load_prefix(&v_ref, v_path.str(), v_pre.str(), v_limit);
    stores.put(stack, n);
}

/// Interpreter handler for `store_load_box` — load every entry inside a bounding
/// box from a persisted spatial image; returns the count.  Args pop in reverse:
/// limit, till, from, path, local.
#[cfg(paged_store)]
fn n_store_load_box(stores: &mut Stores, stack: &mut DbRef) {
    let v_limit = stores.get::<i64>(stack);
    let v_till = stores.get::<DbRef>(stack);
    let v_from = stores.get::<DbRef>(stack);
    let v_path = stores.get::<Str>(stack);
    let v_ref = stores.get::<DbRef>(stack);
    let n = stores.load_box_vec(&v_ref, v_path.str(), &v_from, &v_till, v_limit);
    stores.put(stack, n);
}

/// Interpreter handler for `store_load_range` — load the entries with integer
/// key in `[lo, hi]` from a persisted sorted collection; returns the count.  Args
/// pop in reverse: hi, lo, path, local.
#[cfg(paged_store)]
fn n_store_load_range(stores: &mut Stores, stack: &mut DbRef) {
    let v_hi = stores.get::<i64>(stack);
    let v_lo = stores.get::<i64>(stack);
    let v_path = stores.get::<Str>(stack);
    let v_ref = stores.get::<DbRef>(stack);
    let n = stores.load_range(&v_ref, v_path.str(), v_lo, v_hi);
    stores.put(stack, n);
}

/// Interpreter handler for `store_load_keys` — load the given integer keys'
/// entries from a persisted hash image, fetching only the pages the lookups
/// touch; returns the count found.  Args pop in reverse: keys, path, local.
#[cfg(paged_store)]
fn n_store_load_keys(stores: &mut Stores, stack: &mut DbRef) {
    let v_keys = stores.get::<DbRef>(stack);
    let v_path = stores.get::<Str>(stack);
    let v_ref = stores.get::<DbRef>(stack);
    let n = stores.load_keys_vec(&v_ref, v_path.str(), &v_keys);
    stores.put(stack, n);
}

/// Interpreter handler for `store_load_keys_text` — load the given TEXT keys'
/// entries from a persisted hash or trie image through ONE shared reader, so the
/// bucket-table page is fetched once rather than per key; returns the count found.
/// Args pop in reverse: keys, path, local.  loft#1064.
#[cfg(paged_store)]
fn n_store_load_keys_text(stores: &mut Stores, stack: &mut DbRef) {
    let v_keys = stores.get::<DbRef>(stack);
    let v_path = stores.get::<Str>(stack);
    let v_ref = stores.get::<DbRef>(stack);
    let n = stores.load_keys_text_vec(&v_ref, v_path.str(), &v_keys);
    stores.put(stack, n);
}

/// Interpreter handler for `store_load_url` — fetch a persisted store IMAGE over
/// HTTP(S) (or `file://`) from a TRUSTED source, verify its SHA-256 against the
/// caller-pinned digest, and (only on a match) HEAP-load it into the collection's
/// slot.  A fetch error or hash mismatch refuses (returns false, adopts nothing).
/// Args pop in reverse: schema_sha256 ("" when left out: the sidecar unpinned), sha256, url,
/// local.
#[cfg(any(
    feature = "registry",
    all(target_arch = "wasm32", not(target_os = "wasi"), not(feature = "wasm"))
))]
fn n_store_load_url(stores: &mut Stores, stack: &mut DbRef) {
    let v_schema = stores.get::<Str>(stack);
    let v_sha = stores.get::<Str>(stack);
    let v_url = stores.get::<Str>(stack);
    let v_ref = stores.get::<DbRef>(stack);
    let ok = stores.load_url_verified(v_ref.store_nr, v_url.str(), v_sha.str(), v_schema.str());
    stores.put(stack, ok);
}

/// Interpreter handler for `store_load_url_trusted` — fetch a whole store image
/// over HTTP(S)/`file://` from a trusted source and heap-load it (no SHA check;
/// structurally validated).  Args pop in reverse: url, local.
/// Available on native (`registry`) and the browser (`--html`) target, where the
/// fetch bridges to JS `fetch()` via the asyncify host import (`Stores::load_url`
/// / `net::fetch_bytes`).
#[cfg(any(
    feature = "registry",
    all(target_arch = "wasm32", not(target_os = "wasi"), not(feature = "wasm"))
))]
fn n_store_load_url_trusted(stores: &mut Stores, stack: &mut DbRef) {
    let v_url = stores.get::<Str>(stack);
    let v_ref = stores.get::<DbRef>(stack);
    let ok = stores.load_url(v_ref.store_nr, v_url.str());
    stores.put(stack, ok);
}

/// Write `text` to stderr — companion to `print()` / `println()`, which write
/// to stdout, separating machine-readable stdout output from human-readable
/// status or progress messages.
fn n_eprint(stores: &mut Stores, stack: &mut DbRef) {
    let v = stores.get::<Str>(stack);
    crate::host_print::host_eprint(v.str());
}

// `directory` / `user_directory` / `program_directory` read their path argument
// without mutating it and write the resolved path into the caller's destination buffer.
fn n_directory_dest(stores: &mut Stores, stack: &mut DbRef) {
    let dest = stores.get::<DbRef>(stack);
    let v_v = stores.get::<Str>(stack);
    let new_value = Stores::os_directory_native(v_v.str());
    stores
        .store_mut(&dest)
        .addr_mut::<String>(dest.rec, dest.pos)
        .push_str(&new_value);
}

fn n_user_directory_dest(stores: &mut Stores, stack: &mut DbRef) {
    let dest = stores.get::<DbRef>(stack);
    let v_v = stores.get::<Str>(stack);
    let new_value = Stores::os_home_native(v_v.str());
    stores
        .store_mut(&dest)
        .addr_mut::<String>(dest.rec, dest.pos)
        .push_str(&new_value);
}

fn n_program_directory_dest(stores: &mut Stores, stack: &mut DbRef) {
    let dest = stores.get::<DbRef>(stack);
    let v_v = stores.get::<Str>(stack);
    let new_value = Stores::os_executable_native(v_v.str());
    stores
        .store_mut(&dest)
        .addr_mut::<String>(dest.rec, dest.pos)
        .push_str(&new_value);
}

// Destination-passing variant of `source_dir`: writes directly into the caller's
// buffer.  Routed by `is_text_dest_native`.
fn n_source_dir_dest(stores: &mut Stores, stack: &mut DbRef) {
    let dest = stores.get::<DbRef>(stack);
    // `@FR-Path-Sep` — the directory is given in the portable form.
    let v = crate::file_access::given(&stores.source_dir);
    stores
        .store_mut(&dest)
        .addr_mut::<String>(dest.rec, dest.pos)
        .push_str(&v);
}

// #635 — interpreter backends for the private `os_temp_dir()` / `os_cache_dir()`
// natives the `temp_dir()` / `cache_dir()` wrappers call. Text dest-passing
// (routed by `is_text_dest_native`), always non-null ("" only on a filesystem-less
// target; the loft wrapper maps "" to null).
fn n_os_temp_dir_dest(stores: &mut Stores, stack: &mut DbRef) {
    let dest = stores.get::<DbRef>(stack);
    let v = Stores::os_temp_dir_native();
    stores
        .store_mut(&dest)
        .addr_mut::<String>(dest.rec, dest.pos)
        .push_str(&v);
}

fn n_os_cache_dir_dest(stores: &mut Stores, stack: &mut DbRef) {
    let dest = stores.get::<DbRef>(stack);
    let v = Stores::os_cache_dir_native();
    stores
        .store_mut(&dest)
        .addr_mut::<String>(dest.rec, dest.pos)
        .push_str(&v);
}

/// Set the destination record for the next cdylib FFI text return.
/// `gen_cdylib_text_dest_call` emits an `OpStaticCall` to this immediately before
/// the cdylib's own `OpStaticCall`; it pops the work-buffer `DbRef` off the stack
/// and stores it on `stores` so `bridge_push_str` / `push_loft_str` writes the
/// foreign `LoftStr` into that record.  Pushes nothing.
fn n_set_bridge_dest(stores: &mut Stores, stack: &mut DbRef) {
    let dest = stores.get::<DbRef>(stack);
    stores.bridge_text_dest = Some(dest);
}

/// Read the lock state of the store that owns the record pointed to by `r`.
fn n_get_store_lock(stores: &mut Stores, stack: &mut DbRef) {
    let r = stores.get::<DbRef>(stack);
    let locked = stores.is_store_locked(&r);
    stores.put(stack, locked);
}

/// Lock (or unlock) the store that owns the record pointed to by `r`.
/// From loft, only `d#lock = true` is accepted by the parser; `false` is only
/// reachable here if the variable is not marked `const`.
fn n_set_store_lock(stores: &mut Stores, stack: &mut DbRef) {
    let locked = stores.get::<bool>(stack);
    let r = stores.get::<DbRef>(stack);
    if locked {
        stores.lock_store(&r);
    } else {
        stores.unlock_store(&r);
    }
}

/// Soft "don't free" marker for the fn-call deep-copy bracket.
/// Sets `free_protected = true` so `OpCopyRecord`'s `0x8000` source-free
/// cannot free a caller's argument if the callee returned a borrowed view;
/// writes and claims from the callee remain legal (unlike `lock_store`,
/// which is the hard user-facing `d#lock` tripwire that blocks writes).
fn n_protect_store_frees(stores: &mut Stores, stack: &mut DbRef) {
    let r = stores.get::<DbRef>(stack);
    if r.rec != 0 && (r.store_nr as usize) < stores.allocations.len() {
        // The origin names the bracket in a refusal or a `LOFT_LOG=locks` trace; format
        // it only when tracing is enabled, since this runs on every call with a `const`
        // collection argument.
        let origin: std::borrow::Cow<'static, str> = if crate::log_config::lock_trace_enabled() {
            std::borrow::Cow::Owned(format!(
                "call_bracket(store_nr={}, rec={})",
                r.store_nr, r.rec
            ))
        } else {
            std::borrow::Cow::Borrowed("call_bracket")
        };
        stores.allocations[r.store_nr as usize].set_free_protected(origin);
    }
}

/// Clear the soft free-protection set by `n_protect_store_frees`.
fn n_unprotect_store_frees(stores: &mut Stores, stack: &mut DbRef) {
    let r = stores.get::<DbRef>(stack);
    if r.rec != 0 && (r.store_nr as usize) < stores.allocations.len() {
        stores.allocations[r.store_nr as usize].clear_free_protected();
    }
}

/// Yield control back to the host frame loop.  Sets `frame_yield = true`,
/// which causes `State::execute_argv` to return after the current opcode
/// completes; the host then drives the next frame (browser raf in WASM,
/// `state.resume()` loop in native CLI / tests, etc.).  Mirrors the
/// `gl_swap_buffers` mechanism without requiring a graphics backend, so
/// frame-driven loft programs are testable in pure interpreter mode.
fn n_yield_frame(stores: &mut Stores, _stack: &mut DbRef) {
    stores.frame_yield = true;
}

/// Parse a `LOFT_FAKE_*` env var into an `i64`.  Empty, unset, or unparseable
/// values return `None`, letting the caller fall through to the real clock.
/// Freezes `ticks()` and `now()` for deterministic snapshot tests.
///
/// Only compiled on targets with `std::env` — every one except the browser
/// (`wasm32-unknown-unknown`); `wasm32-wasip2` has it (#620).
#[cfg(any(not(target_arch = "wasm32"), target_os = "wasi"))]
fn fake_clock_env(var: &str) -> Option<i64> {
    // Read once per process: `now()` and `ticks()` sit in hot loops, and an environment
    // lookup plus a parse per call cost more than the clock read itself.
    static NOW: std::sync::OnceLock<Option<i64>> = std::sync::OnceLock::new();
    static TICKS: std::sync::OnceLock<Option<i64>> = std::sync::OnceLock::new();
    let cell = if var == "LOFT_FAKE_NOW_MS" {
        &NOW
    } else {
        &TICKS
    };
    *cell.get_or_init(|| std::env::var(var).ok()?.parse::<i64>().ok())
}

/// Return milliseconds since the Unix epoch (UTC).
/// Returns `i64::MIN` (null) if the system clock reports a time before the epoch.
/// Honours `LOFT_FAKE_NOW_MS` when set (deterministic snapshot tests).
/// #620 — `wasm32-wasip2` (`--native-wasm`) reaches this arm too: WASI exposes a
/// real clock through `wasi:clocks`, which `std`'s `SystemTime` uses.
#[cfg(any(not(target_arch = "wasm32"), target_os = "wasi"))]
fn n_now(stores: &mut Stores, stack: &mut DbRef) {
    if let Some(fake) = fake_clock_env("LOFT_FAKE_NOW_MS") {
        stores.put(stack, fake);
        return;
    }
    let millis = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(i64::MIN, |d| d.as_millis() as i64);
    stores.put(stack, millis);
}

#[cfg(all(target_arch = "wasm32", not(target_os = "wasi"), feature = "wasm"))]
fn n_now(stores: &mut Stores, stack: &mut DbRef) {
    stores.put(stack, crate::wasm::host_time_now());
}

/// #620 — the `--html` build (`wasm32-unknown-unknown`, no `wasm` feature) has
/// no `std` clock, so this reads the host's `Date.now()` through the `loft_io`
/// import bridge.
#[cfg(all(target_arch = "wasm32", not(target_os = "wasi"), not(feature = "wasm")))]
fn n_now(stores: &mut Stores, stack: &mut DbRef) {
    stores.put(stack, crate::loft_host_time_now_ms() as i64);
}

/// Return microseconds elapsed since program start (monotonic clock).
/// Use for frame timing and benchmarks; unaffected by wall-clock adjustments.
/// Honours `LOFT_FAKE_TICKS_US` when set (deterministic snapshot tests).
/// #620 — see `n_now`: `wasm32-wasip2` has a real monotonic clock behind
/// `std::time::Instant`, so it shares the host path.
#[cfg(any(not(target_arch = "wasm32"), target_os = "wasi"))]
fn n_ticks(stores: &mut Stores, stack: &mut DbRef) {
    if let Some(fake) = fake_clock_env("LOFT_FAKE_TICKS_US") {
        stores.put(stack, fake);
        return;
    }
    let micros = stores.start_time.elapsed().as_micros() as i64;
    crate::store_census::at_ticks(micros);
    stores.put(stack, micros);
}

#[cfg(all(target_arch = "wasm32", not(target_os = "wasi"), feature = "wasm"))]
fn n_ticks(stores: &mut Stores, stack: &mut DbRef) {
    let now_ms = crate::wasm::host_time_ticks();
    let elapsed_micros = (now_ms - stores.start_time_ms) * 1000;
    stores.put(stack, elapsed_micros);
}

/// #620 — browser arm; `wasm32-wasip2` uses the real clock above.  Reads the
/// host's `performance.now()`, which is already monotonic and page-relative
/// (exactly `ticks()`'s contract), so it needs no start-time subtraction.
#[cfg(all(target_arch = "wasm32", not(target_os = "wasi"), not(feature = "wasm")))]
fn n_ticks(stores: &mut Stores, stack: &mut DbRef) {
    stores.put(stack, crate::loft_host_time_ticks_us() as i64);
}

/// Build `vector<StackFrame>` from `stores.call_stack_snapshot` (populated by
/// `State::static_call` on entry).
fn n_stack_trace(stores: &mut Stores, stack: &mut DbRef) {
    let snapshot = std::mem::take(&mut stores.call_stack_snapshot);
    let vars_snapshot = std::mem::take(&mut stores.variables_snapshot);
    let sf_elm = stores.name("StackFrame");
    let sf_size = u32::from(stores.size(sf_elm));
    let var_elm = stores.name("VarInfo");
    let var_size = u32::from(stores.size(var_elm));
    let arg_size = u32::from(stores.size(stores.name("ArgInfo")));
    // look up every field position from the schema instead of hard-coding
    // byte offsets.  If a future edit to `default/04_stacktrace.loft` reorders
    // fields, renames them, or changes their type sizes, the lookups update
    // automatically — no silent garbage at runtime.  A missing field name
    // panics with a clear message in both debug and release.
    let lookup = |field: &str| {
        let p = stores.position(sf_elm, field);
        assert_ne!(
            p,
            u16::MAX,
            "StackFrame schema is missing field '{field}' — \
             default/04_stacktrace.loft has drifted from src/native.rs::n_stack_trace"
        );
        u32::from(p)
    };
    let function_pos = lookup("function");
    let file_pos = lookup("file");
    let line_pos = lookup("line");
    let line_bytes = stores.field_bytes(sf_elm, "line");
    let arguments_pos = lookup("arguments");
    let vars_field_pos = lookup("variables");
    let vec = stores.database(sf_size);
    stores.store_mut(&vec).set_u32_raw(vec.rec, vec.pos, 0);

    for (frame_idx, (fn_name, file, line)) in snapshot.iter().enumerate() {
        let elm = crate::vector::vector_append(&vec, sf_size, &mut stores.allocations);
        let fn_str = stores.store_mut(&vec).set_str(fn_name.as_str());
        stores
            .store_mut(&vec)
            .set_u32_raw(elm.rec, elm.pos + function_pos, fn_str);
        let file_str = stores.store_mut(&vec).set_str(file.as_str());
        stores
            .store_mut(&vec)
            .set_u32_raw(elm.rec, elm.pos + file_pos, file_str);
        stores.store_mut(&vec).set_int_sized(
            elm.rec,
            elm.pos + line_pos,
            line_bytes,
            i64::from(*line),
        );
        // Explicitly zero arguments and variables so that reused (non-zeroed) store
        // blocks don't leave garbage data that looks like a valid first_block_rec.
        stores
            .store_mut(&vec)
            .set_u32_raw(elm.rec, elm.pos + arguments_pos, 0);
        stores
            .store_mut(&vec)
            .set_u32_raw(elm.rec, elm.pos + vars_field_pos, 0);

        // Build vector<VarInfo> for this frame from the snapshot, and the frame's
        // PARAMETERS as `arguments` (loft#1806): the same snapshot entries, and `ArgInfo` is
        // `VarInfo`'s layout (name, type_name, value), so one writer serves both.  Native
        // frames carry no snapshot, so both stay empty there (STACKTRACE.md ST-6).
        if let Some(frame_vars) = vars_snapshot.get(frame_idx) {
            let params: Vec<crate::database::VarSnapshot> = frame_vars
                .iter()
                .filter(|v| v.is_argument)
                .cloned()
                .collect();
            populate_frame_variables(
                stores,
                &vec,
                elm.rec,
                elm.pos + arguments_pos,
                arg_size,
                &params,
                "ArgInfo",
            );
            populate_frame_variables(
                stores,
                &vec,
                elm.rec,
                elm.pos + vars_field_pos,
                var_size,
                frame_vars,
                "VarInfo",
            );
        }
        crate::vector::vector_finish(&vec, &mut stores.allocations);
    }
    stores.put(stack, vec);
}

/// Build a `TypeInfo` for one type id.
///
/// Reads from [`crate::database::LayoutDesc`] rather than walking `Parts`
/// directly. That descriptor is pinned byte-for-byte against the persisted
/// layout dump and shared with the browser bridge, so reflection cannot drift
/// into a second description of the same layout.
///
/// Field positions come from the schema (`stores.position`) exactly as
/// `n_stack_trace` does: a rename in `default/07_reflect.loft` then panics with a
/// clear message instead of writing silent garbage at byte 65535.
fn n_reflect_type(stores: &mut Stores, stack: &mut DbRef) {
    let kt = stores.get::<i64>(stack) as u16;
    let result = reflect_type_into(stores, kt);
    stores.put(stack, result);
}

/// `type_named(name)` — reflection by type name without a value in hand.
///
/// `Stores::name` returns `u16::MAX` when the program has no type with that
/// name, so an unknown name answers `DbRef::NULL` rather than minting a type.
/// `--native` replays type registrations (including names) in `init()`, so
/// runtime lookups resolve identically on both backends.
fn n_type_named(stores: &mut Stores, stack: &mut DbRef) {
    let raw = stores.get::<Str>(stack);
    let result = type_named_in(stores, raw.str());
    stores.put(stack, result);
}

/// `field_value(x, position)` — read the value at a reflected byte position.
///
/// Arguments come off the stack in reverse, so the parse-time type id (pushed
/// last by the lowering in `src/parser/control.rs`) is read first.
fn n_reflect_field(stores: &mut Stores, stack: &mut DbRef) {
    let kt = stores.get::<i64>(stack) as u16;
    let position = stores.get::<i64>(stack);
    let value = stores.get::<DbRef>(stack);
    let result = reflect_field_into(stores, &value, position, kt);
    stores.put(stack, result);
}

/// `field_value(x, path)` — read the value at the end of a chain of
/// inline record fields.
fn n_reflect_field_path(stores: &mut Stores, stack: &mut DbRef) {
    let raw = stores.get::<i64>(stack);
    let kt = raw as u16;
    let stride = ((raw >> 16) & 0xFF) as u16;
    let path = stores.get::<DbRef>(stack);
    let value = stores.get::<DbRef>(stack);
    let result = reflect_field_path_with_stride(stores, &value, &path, kt, stride);
    stores.put(stack, result);
}

/// Shared by both backends: the named type's shape, or a null `DbRef`.
pub fn type_named_in(stores: &mut Stores, name: &str) -> DbRef {
    let kt = stores.name(name);
    if kt == u16::MAX {
        return DbRef::NULL;
    }
    reflect_type_into(stores, kt)
}

/// `field_value(x, position)`: read what the record holds
/// there, shared by both backends.
///
/// The VALUE half of reflection, and it reads through the SAME `LayoutDesc`
/// [`reflect_type_into`] reports positions from.  One descriptor means a
/// position reflection hands out is a position this can read, with no second
/// account of the layout to drift against.
///
/// **The position is checked, never trusted.**  Only a field the descriptor says
/// BEGINS at `position` — and that [`LayoutField::is_data`] admits — is read.  A
/// hand-made offset, a position belonging to a different type, the interior of a
/// wider field, or a `#`-prefixed synthetic field all answer `OtherKind`
/// with no read at all, so there is no argument a caller can pass that addresses
/// bytes the layout did not name.
///
/// A null record answers `OtherKind` for the same reason a bad position does:
/// there is no field there to read.
///
/// # Panics
/// When `default/07_reflect.loft` has drifted from the field names read here —
/// deliberately loud, exactly as [`reflect_type_into`] is.
pub fn reflect_field_into(stores: &mut Stores, value: &DbRef, position: i64, kt: u16) -> DbRef {
    reflect_field_at(stores, value, value.pos, kt, position)
}

/// `field_value(x, path)`: read a field reached through a chain
/// of inline record fields.
///
/// `type_of` reports a nested record's fields at positions relative to THAT
/// record, so a single number cannot name `origin.x`; and the offsets must not
/// simply be added by the caller, because the check that makes this ordinary
/// loft rather than a pointer is *"a field the descriptor says BEGINS at
/// `position`"* — and `8 + 0` begins nothing in `Doc`.  So the walk happens
/// here, one descriptor step per element, and each step is checked exactly as
/// the single-position read is.
///
/// Every step but the last must land on an INLINE record — `Record` or an
/// `EnumValue` variant — whose bytes sit inside the owner at `pos + position`
/// (the layout `ffi_deliver` walks the same way).  A step onto a scalar, a
/// vector, a keyed collection or a stored `DbRef` answers `OtherKind` with no
/// read: a `Ref` is a record with its own identity, and following it would make
/// this a pointer chase rather than a field read.
///
/// An EMPTY path answers `OtherKind` too — there is no field named by nothing,
/// and answering the record itself would be a different operation wearing this
/// one's name.
pub fn reflect_field_path_into(stores: &mut Stores, value: &DbRef, path: &DbRef, kt: u16) -> DbRef {
    reflect_field_path_with_stride(stores, value, path, kt, 0)
}

fn reflect_field_path_with_stride(
    stores: &mut Stores,
    value: &DbRef,
    path: &DbRef,
    kt: u16,
    stride: u16,
) -> DbRef {
    use crate::database::LayoutNode;

    let length = crate::vector::length_vector(path, &stores.allocations);
    if length == 0 {
        return reflect_field_at(stores, value, value.pos, kt, -1);
    }
    let elem_bytes = if stride == 0 {
        stores.field_bytes(stores.name("FieldInfo"), "position")
    } else {
        stride
    };
    let inner = stores.store(path).get_u32_raw(path.rec, path.pos);
    let steps: Vec<i64> = (0..length)
        .map(|i| {
            let off = 8 + i * u32::from(elem_bytes);
            match elem_bytes {
                1 => i64::from(stores.store(path).get_byte(inner, off, 0)),
                2 => i64::from(stores.store(path).get_short(inner, off, 0)),
                4 => stores.store(path).get_int_sized(inner, off, 4),
                _ => stores.store(path).get_int(inner, off),
            }
        })
        .collect();

    // Walk every step but the last, descending into inline records. `cur_kt`
    // and `cur_pos` move together, because a position only means anything
    // against the descriptor node it was reported from.
    let mut cur_kt = kt;
    let mut cur_pos = value.pos;
    for step in &steps[..steps.len() - 1] {
        let desc = stores.layout_descriptor(&[cur_kt]);
        let found = u16::try_from(*step)
            .ok()
            .and_then(|p| match desc.nodes.get(&cur_kt) {
                Some(LayoutNode::Record(fields) | LayoutNode::EnumValue(_, fields)) => fields
                    .iter()
                    .find(|f| f.is_data() && f.position == p)
                    .cloned(),
                _ => None,
            });
        let Some(field) = found else {
            return reflect_field_at(stores, value, cur_pos, cur_kt, -1);
        };
        // Only an INLINE record can be descended into. Anything else answers
        // `OtherKind` through the ordinary path, so the refusal is the same
        // answer a bad position gives and there is no second way to say no.
        match desc.nodes.get(&field.content) {
            Some(LayoutNode::Record(_) | LayoutNode::EnumValue(_, _)) => {}
            _ => return reflect_field_at(stores, value, cur_pos, cur_kt, -1),
        }
        cur_pos += u32::from(field.position);
        cur_kt = field.content;
    }
    reflect_field_at(stores, value, cur_pos, cur_kt, steps[steps.len() - 1])
}

/// The one reading, against the record that begins at `base_pos` and is
/// described by `kt`.
///
/// Split out of [`reflect_field_into`] so the PATH form reaches the identical
/// scalar reading rather than a copy of it: every kind's null sentinel is
/// spelled once here, and a second account of them is exactly the drift
/// reflection exists to prevent.
#[expect(clippy::too_many_lines, reason = "inherited")]
fn reflect_field_at(
    stores: &mut Stores,
    value: &DbRef,
    base_pos: u32,
    kt: u16,
    position: i64,
) -> DbRef {
    use crate::database::{BaseKind, LayoutNode};

    let fv_tp = stores.name("ValueInfo");
    let lookup = |stores: &Stores, field: &str| {
        let p = stores.position(fv_tp, field);
        assert_ne!(
            p,
            u16::MAX,
            "ValueInfo schema is missing field '{field}' — \
             default/07_reflect.loft has drifted from src/native.rs::reflect_field_into"
        );
        u32::from(p)
    };
    let fv_kind = lookup(stores, "kind");
    let fv_null = lookup(stores, "is_null");
    let fv_i = lookup(stores, "i");
    let fv_f = lookup(stores, "f");
    let fv_t = lookup(stores, "t");
    let i_bytes = stores.field_bytes(fv_tp, "i");
    let float_bytes = stores.field_bytes(fv_tp, "f");

    // Resolve the field BEFORE allocating, so a refusal costs nothing and the
    // descriptor borrow ends before the answer record is claimed.
    let desc = stores.layout_descriptor(&[kt]);
    let found = u16::try_from(position).ok().and_then(|p| {
        match desc.nodes.get(&kt) {
            Some(LayoutNode::Record(fields) | LayoutNode::EnumValue(_, fields)) => fields
                .iter()
                .find(|f| f.is_data() && f.position == p)
                .cloned(),
            // Only a record and a struct-enum variant have fields. Every other
            // kind has no position to begin with.
            _ => None,
        }
    });
    let content = found.as_ref().map(|f| f.content);
    // A second descriptor walk is not needed: the field's own type node is in
    // the same descriptor, because `layout_descriptor` closes over what `kt`
    // reaches.
    let field_node = content.and_then(|c| desc.nodes.get(&c)).cloned();
    let kind = match &field_node {
        // `reflect_kind` is the ONE kind derivation — the same one `type_of`
        // reported this field's kind with, so the two answers cannot disagree.
        Some(_) if value.rec != 0 => reflect_kind(field_node.as_ref()),
        // No field there, or nothing to read it out of. `OtherKind`.
        _ => 14,
    };

    let fv_bytes = u32::from(stores.size(fv_tp));
    let out = stores.database(fv_bytes.div_ceil(8) + 1);
    // Stamp the record's own type id, for the reason `reflect_type_into` does:
    // a typeless record reads as `kt=65535 ?` in a leak report.
    stores
        .store_mut(&out)
        .set_u32_raw(out.rec, 4, u32::from(fv_tp));
    stores
        .store_mut(&out)
        .set_byte(out.rec, out.pos + fv_kind, 0, kind);
    // Every payload starts neutral, so a kind that carries none leaves no bytes
    // from a reused block looking like an answer.
    stores
        .store_mut(&out)
        .set_int_sized(out.rec, out.pos + fv_i, i_bytes, 0);
    stores
        .store_mut(&out)
        .set_float_sized(out.rec, out.pos + fv_f, float_bytes, 0.0);
    stores
        .store_mut(&out)
        .set_u32_raw(out.rec, out.pos + fv_t, 0);

    // Three different answers, kept apart: `OtherKind` means nothing begins
    // there, a non-scalar kind means there is nothing to read out, and
    // `is_null` means the SCALAR that is there holds loft's null. Folding any
    // two together would make a caller unable to tell a missing field from a
    // null one.
    let mut is_null = false;
    if kind != 14 {
        let at = base_pos + u32::from(found.map_or(0, |f| f.position));
        let store = stores.store(value);
        // Each arm reads exactly the way `read_via_descriptor` reads that kind,
        // and spells null with that kind's OWN sentinel — a narrow integer's is
        // the minimum of its storage width, not `i64::MIN`.
        let (i_val, f_val, t_ref, null) = match &field_node {
            Some(LayoutNode::Base(BaseKind::Integer)) => {
                let v = store.get_int(value.rec, at);
                (v, 0.0, 0, v == i64::MIN)
            }
            Some(LayoutNode::Base(BaseKind::Long)) => {
                let v = store.get_long(value.rec, at);
                (v, 0.0, 0, v == i64::MIN)
            }
            Some(LayoutNode::Base(BaseKind::Float)) => {
                let v = store.get_float(value.rec, at);
                (0, v, 0, v.is_nan())
            }
            Some(LayoutNode::Base(BaseKind::Single)) => {
                let v = store.get_single(value.rec, at);
                (0, f64::from(v), 0, v.is_nan())
            }
            Some(LayoutNode::Base(BaseKind::Boolean)) => {
                // Three-state boolean: the byte reads 255 for null, and
                // `get_byte` hands that back as 255 rather than as a truth.
                let v = store.get_byte(value.rec, at, 0);
                (i64::from(v & 1), 0.0, 0, v == 255 || v == i32::MIN)
            }
            Some(LayoutNode::Base(BaseKind::Character)) => {
                // A `character`'s null is **0**, not a high sentinel: text
                // iteration stops at a NUL, so 0 could never be a character a
                // loop reads back, and the language spends it as the absent
                // value instead (STDLIB.md § chr).
                let v = store.get_u32_raw(value.rec, at);
                (i64::from(v), 0.0, 0, v == 0)
            }
            Some(LayoutNode::Base(BaseKind::Text)) => {
                // @FR-L-Null-Text — `Store::text_is_null` is the stored null's one home (the
                // unset handle, and a NUL record in an image from before sidecar v3).  Telling
                // `null` from `""` is the distinction this reading exists for.
                let r = store.get_u32_raw(value.rec, at);
                let null = store.text_is_null(value.rec, at);
                (0, 0.0, if null { 0 } else { r }, null)
            }
            // A narrow integer reports `IntegerKind`, so its width and its null
            // live here rather than in the kind the caller sees.
            Some(LayoutNode::Byte { start, nullable }) => {
                // @FR-L-Narrow-Decode — the stored byte is `value - start`, so the reading adds
                // it back; the node carries `start` for exactly this, as `ShortRaw` below does.
                //
                // 255 is the null CODE only where the field reserves one: a not-null `u8`
                // spends it on the value 255 and a not-null `i8` on 127, so the sentinel test
                // asks `nullable` rather than the byte alone.  Read raw for that test — a
                // biased decode moves the sentinel off 255 and it would never match.
                let raw = store.get_byte(value.rec, at, 0);
                let null = raw == i32::MIN || (*nullable && raw == 255);
                let v = if null { i32::MIN } else { raw + *start };
                (i64::from(v), 0.0, 0, null)
            }
            Some(LayoutNode::Short { start, .. }) => {
                // `get_short` decodes its own reserved raw `0` to `i32::MIN`, so unlike the
                // byte above this arm needs no separate sentinel test — only the bias.
                let v = store.get_short(value.rec, at, *start);
                (i64::from(v), 0.0, 0, v == i32::MIN)
            }
            Some(LayoutNode::ShortRaw { start, .. }) => {
                let v = store.get_i16_raw(value.rec, at, *start);
                (i64::from(v), 0.0, 0, v == i32::from(i16::MIN))
            }
            Some(LayoutNode::Int { .. }) => {
                let v = store.get_i32_raw(value.rec, at);
                (i64::from(v), 0.0, 0, v == i32::MIN)
            }
            // A record, a vector, a keyed collection or a stored reference has
            // no scalar reading — `kind` already said so, and reporting it null
            // as well would claim something that was never looked at.
            _ => (0, 0.0, 0, false),
        };
        is_null = null;
        if !is_null {
            stores
                .store_mut(&out)
                .set_int_sized(out.rec, out.pos + fv_i, i_bytes, i_val);
            stores
                .store_mut(&out)
                .set_float_sized(out.rec, out.pos + fv_f, float_bytes, f_val);
            if t_ref != 0 {
                // Copied into the ANSWER's store rather than pointed at: the
                // caller owns the `FieldValue` and may outlive the record it
                // was read from.
                let s = crate::text_null::own(stores.store(value).get_str(t_ref));
                let copy = stores.store_mut(&out).set_str(&s);
                stores
                    .store_mut(&out)
                    .set_u32_raw(out.rec, out.pos + fv_t, copy);
            }
        }
    }
    stores
        .store_mut(&out)
        .set_byte(out.rec, out.pos + fv_null, 0, i32::from(is_null));
    out
}

/// The `TypeKind` discriminant for a descriptor node — 1-indexed, matching the
/// variant order in `default/07_reflect.loft`.
pub(crate) fn reflect_kind(node: Option<&crate::database::LayoutNode>) -> i32 {
    use crate::database::{BaseKind, LayoutNode};
    match node {
        Some(LayoutNode::Base(b)) => match b {
            BaseKind::Integer => 1,
            BaseKind::Long => 2,
            BaseKind::Single => 3,
            BaseKind::Float => 4,
            BaseKind::Boolean => 5,
            BaseKind::Text => 6,
            BaseKind::Character => 7,
        },
        // A narrow scalar is an INTEGER that happens to be stored small. The
        // declared width shows up in `size`, so reporting a separate kind would
        // make a caller match twice on one fact.
        Some(
            LayoutNode::Byte { .. }
            | LayoutNode::Short { .. }
            | LayoutNode::Int { .. }
            | LayoutNode::ShortRaw { .. },
        ) => 1,
        Some(LayoutNode::Record(_)) => 8,
        Some(LayoutNode::Choices(_)) => 9,
        Some(LayoutNode::EnumValue(_, _)) => 10,
        Some(LayoutNode::Vector(_) | LayoutNode::Array(_) | LayoutNode::FlatArray { .. }) => 11,
        Some(LayoutNode::Iterated(_)) => 12,
        Some(LayoutNode::Ref | LayoutNode::ChildRec(_)) => 13,
        // A kind this loft version has no name for is reported as such, never
        // guessed at: a wrong kind is worse than an unknown one, because a
        // caller can branch on unknown and cannot detect a lie.
        _ => 14,
    }
}

/// The `CollectionKind` discriminant for a descriptor node — 1-indexed, matching
/// the variant order in `default/07_reflect.loft`.
///
/// Spelled out per kind rather than closed with a catch-all inside the match on
/// [`Iterated`], so a kind added to the descriptor fails to compile here instead
/// of silently reporting one of the others
/// ([DATABASE.md § Adding or changing a collection kind](../doc/claude/DATABASE.md)).
fn reflect_collection(node: Option<&crate::database::LayoutNode>) -> i32 {
    use crate::database::{Iterated, LayoutNode};
    match node {
        Some(LayoutNode::Iterated(it)) => match it {
            Iterated::Hash { .. } => 2,
            Iterated::Index { .. } => 3,
            Iterated::Sorted { .. } => 4,
            Iterated::Ordered { .. } => 5,
            Iterated::Radix { .. } => 6,
            Iterated::Trie { .. } => 7,
        },
        _ => 1,
    }
}

/// The key fields of a keyed collection as `(field index, ascending)`, in key
/// order.
///
/// A kind with no order of its own answers `true` for every key: there is no
/// descending sense in which a hash bucket is arranged, and inventing a
/// direction would be a fact the descriptor does not hold.
fn reflect_keys(it: &crate::database::Iterated) -> Vec<(u16, bool)> {
    use crate::database::Iterated;
    match it {
        Iterated::Hash { keys, .. } | Iterated::Radix { keys, .. } => {
            keys.iter().map(|k| (*k, true)).collect()
        }
        // A trie DOES order its one key — ascending byte order — which is what
        // makes its prefix slice answerable.
        Iterated::Trie { key, .. } => vec![(*key, true)],
        Iterated::Sorted { keys, .. }
        | Iterated::Ordered { keys, .. }
        | Iterated::Index { keys, .. } => keys.clone(),
    }
}

/// Fill a `TypeInfo` record for `kt` and return it.
#[expect(
    clippy::too_many_lines,
    reason = "one schema-driven writer; splitting it hides the field map"
)]
/// # Panics
/// When `default/07_reflect.loft` has drifted from the field names read here —
/// deliberately loud, because the alternative is a silent write to byte 65535.
pub fn reflect_type_into(stores: &mut Stores, kt: u16) -> DbRef {
    use crate::database::LayoutNode;
    let desc = stores.layout_descriptor(&[kt]);
    let node = desc.nodes.get(&kt).cloned();
    let type_name = desc
        .names
        .get(&kt)
        .cloned()
        .unwrap_or_else(|| format!("#{kt}"));
    let size = desc.sizes.get(&kt).copied().unwrap_or(0);

    let ti_tp = stores.name("TypeInfo");
    let fi_tp = stores.name("FieldInfo");
    let vi_tp = stores.name("VariantInfo");
    let ki_tp = stores.name("KeyInfo");
    let lookup = |stores: &Stores, tp: u16, ty: &str, field: &str| {
        let p = stores.position(tp, field);
        assert_ne!(
            p,
            u16::MAX,
            "{ty} schema is missing field '{field}' — \
             default/07_reflect.loft has drifted from src/native.rs::reflect_type_into"
        );
        u32::from(p)
    };
    let ti_name = lookup(stores, ti_tp, "TypeInfo", "name");
    let ti_kind = lookup(stores, ti_tp, "TypeInfo", "kind");
    let ti_size = lookup(stores, ti_tp, "TypeInfo", "size");
    let ti_fields = lookup(stores, ti_tp, "TypeInfo", "fields");
    let ti_variants = lookup(stores, ti_tp, "TypeInfo", "variants");
    let ti_element = lookup(stores, ti_tp, "TypeInfo", "element");
    let fi_name = lookup(stores, fi_tp, "FieldInfo", "name");
    let fi_type = lookup(stores, fi_tp, "FieldInfo", "type_name");
    let fi_pos = lookup(stores, fi_tp, "FieldInfo", "position");
    let fi_kind = lookup(stores, fi_tp, "FieldInfo", "kind");
    let fi_null = lookup(stores, fi_tp, "FieldInfo", "nullable");
    let vi_name = lookup(stores, vi_tp, "VariantInfo", "name");
    let vi_tag = lookup(stores, vi_tp, "VariantInfo", "tag");
    let ti_collection = lookup(stores, ti_tp, "TypeInfo", "collection");
    let ti_keys = lookup(stores, ti_tp, "TypeInfo", "keys");
    let ki_name = lookup(stores, ki_tp, "KeyInfo", "name");
    let ki_pos = lookup(stores, ki_tp, "KeyInfo", "position");
    let ki_asc = lookup(stores, ki_tp, "KeyInfo", "ascending");
    let ti_size_w = stores.field_bytes(ti_tp, "size");
    let fi_pos_w = stores.field_bytes(fi_tp, "position");
    let vi_tag_w = stores.field_bytes(vi_tp, "tag");
    let ki_pos_w = stores.field_bytes(ki_tp, "position");

    let ti_bytes = u32::from(stores.size(ti_tp));
    let out = stores.database(ti_bytes.div_ceil(8) + 1);
    // Stamp the record's own type id. Without it the record is typeless, which
    // reads as `kt=65535 ?` in a leak report and leaves anything that walks the
    // value by schema with nothing to walk.
    stores
        .store_mut(&out)
        .set_u32_raw(out.rec, 4, u32::from(ti_tp));
    let name_str = stores.store_mut(&out).set_str(&type_name);
    stores
        .store_mut(&out)
        .set_u32_raw(out.rec, out.pos + ti_name, name_str);
    stores
        .store_mut(&out)
        .set_byte(out.rec, out.pos + ti_kind, 0, reflect_kind(node.as_ref()));
    stores
        .store_mut(&out)
        .set_int_sized(out.rec, out.pos + ti_size, ti_size_w, i64::from(size));
    // Zero the two vector headers: a reused store block would otherwise leave
    // bytes that read as a valid first record.
    stores
        .store_mut(&out)
        .set_u32_raw(out.rec, out.pos + ti_fields, 0);
    stores
        .store_mut(&out)
        .set_u32_raw(out.rec, out.pos + ti_variants, 0);
    stores
        .store_mut(&out)
        .set_u32_raw(out.rec, out.pos + ti_keys, 0);
    stores.store_mut(&out).set_byte(
        out.rec,
        out.pos + ti_collection,
        0,
        reflect_collection(node.as_ref()),
    );

    // The element type, for the two kinds that hold one.
    let elem = match &node {
        Some(LayoutNode::Vector(e) | LayoutNode::Array(e) | LayoutNode::ChildRec(e)) => Some(*e),
        Some(LayoutNode::FlatArray { elem, .. }) => Some(*elem),
        Some(LayoutNode::Iterated(it)) => Some(it.elem()),
        _ => None,
    };
    let elem_name = elem.map_or_else(String::new, |e| {
        desc.names
            .get(&e)
            .cloned()
            .unwrap_or_else(|| format!("#{e}"))
    });
    let elem_str = stores.store_mut(&out).set_str(&elem_name);
    stores
        .store_mut(&out)
        .set_u32_raw(out.rec, out.pos + ti_element, elem_str);

    // Fields — a record and a struct-enum variant both have them, and they are
    // the same list, so they are written by one path.
    if let Some(LayoutNode::Record(fields) | LayoutNode::EnumValue(_, fields)) = &node {
        let fi_bytes = u32::from(stores.size(fi_tp));
        let words = ((fields.len() as u32) * fi_bytes + 15) / 8 + 1;
        let vec_rec = stores.store_mut(&out).claim(words.max(1));
        stores
            .store_mut(&out)
            .set_u32_raw(vec_rec, 4, fields.len() as u32);
        stores
            .store_mut(&out)
            .set_u32_raw(out.rec, out.pos + ti_fields, vec_rec);
        for (i, f) in fields.iter().enumerate() {
            let at = 8 + (i as u32) * fi_bytes;
            let fld = stores.store_mut(&out).set_str(&f.name);
            stores
                .store_mut(&out)
                .set_u32_raw(vec_rec, at + fi_name, fld);
            let f_ty = desc
                .names
                .get(&f.content)
                .cloned()
                .unwrap_or_else(|| format!("#{}", f.content));
            let f_ty_str = stores.store_mut(&out).set_str(&f_ty);
            stores
                .store_mut(&out)
                .set_u32_raw(vec_rec, at + fi_type, f_ty_str);
            stores.store_mut(&out).set_int_sized(
                vec_rec,
                at + fi_pos,
                fi_pos_w,
                i64::from(f.position),
            );
            let k = reflect_kind(desc.nodes.get(&f.content));
            stores.store_mut(&out).set_byte(vec_rec, at + fi_kind, 0, k);
            stores
                .store_mut(&out)
                .set_byte(vec_rec, at + fi_null, 0, i32::from(f.nullable));
        }
    }

    // Variants — an enum only.
    if let Some(LayoutNode::Choices(vals)) = &node {
        let vi_bytes = u32::from(stores.size(vi_tp));
        let words = ((vals.len() as u32) * vi_bytes + 15) / 8 + 1;
        let vec_rec = stores.store_mut(&out).claim(words.max(1));
        stores
            .store_mut(&out)
            .set_u32_raw(vec_rec, 4, vals.len() as u32);
        stores
            .store_mut(&out)
            .set_u32_raw(out.rec, out.pos + ti_variants, vec_rec);
        for (i, (_tp, name)) in vals.iter().enumerate() {
            let at = 8 + (i as u32) * vi_bytes;
            let n = stores.store_mut(&out).set_str(name);
            stores.store_mut(&out).set_u32_raw(vec_rec, at + vi_name, n);
            // 1-indexed: the store spells "absent" as 0, so a real variant is
            // never 0 and a caller can test for it.
            stores
                .store_mut(&out)
                .set_int_sized(vec_rec, at + vi_tag, vi_tag_w, i as i64 + 1);
        }
    }

    // Keys — a keyed collection only. The descriptor holds them as INDICES into
    // the element record's field list, so they are resolved here rather than
    // published raw: an index is meaningless to a caller that also has to skip
    // the `#`-prefixed synthetic fields, and the byte position is the
    // one number that identifies a field in both lists.
    if let Some(LayoutNode::Iterated(it)) = &node {
        let keys = reflect_keys(it);
        let elem_fields = match elem.and_then(|e| desc.nodes.get(&e)) {
            Some(LayoutNode::Record(f) | LayoutNode::EnumValue(_, f)) => f.clone(),
            // A `__nullable<S>` element keys through its `Some` payload, which is
            // not this node. No field list here means no keys, which is what the
            // doc comment promises.
            _ => Vec::new(),
        };
        // Whole or nothing: half a composite key derives a query that reads the
        // wrong rows, so an unresolvable key drops the list rather than the key.
        let resolved: Option<Vec<(String, u16, bool)>> = keys
            .iter()
            .map(|(k, asc)| {
                elem_fields
                    .get(*k as usize)
                    .map(|f| (f.name.clone(), f.position, *asc))
            })
            .collect();
        if let Some(resolved) = resolved.filter(|r| !r.is_empty()) {
            let ki_bytes = u32::from(stores.size(ki_tp));
            let words = ((resolved.len() as u32) * ki_bytes + 15) / 8 + 1;
            let vec_rec = stores.store_mut(&out).claim(words.max(1));
            stores
                .store_mut(&out)
                .set_u32_raw(vec_rec, 4, resolved.len() as u32);
            stores
                .store_mut(&out)
                .set_u32_raw(out.rec, out.pos + ti_keys, vec_rec);
            for (i, (name, position, asc)) in resolved.iter().enumerate() {
                let at = 8 + (i as u32) * ki_bytes;
                let n = stores.store_mut(&out).set_str(name);
                stores.store_mut(&out).set_u32_raw(vec_rec, at + ki_name, n);
                stores.store_mut(&out).set_int_sized(
                    vec_rec,
                    at + ki_pos,
                    ki_pos_w,
                    i64::from(*position),
                );
                stores
                    .store_mut(&out)
                    .set_byte(vec_rec, at + ki_asc, 0, i32::from(*asc));
            }
        }
    }
    out
}

/// Append a `vector<VarInfo>` to the StackFrame at the given offset.
/// Each VarInfo gets `name`, `type_name` (text fields) and `value` (ArgValue
/// struct-enum) populated from the runtime snapshot captured by static_call.
///
/// ArgValue is a loft struct-enum.  The discriminant is a 1-indexed byte at
/// offset 0 (0 = null, 1 = first variant, ...).  Variant data lives at
/// offsets resolved via `stores.position(<variant_type>, <field>)`.
#[allow(clippy::similar_names)]
#[expect(clippy::too_many_lines, reason = "inherited")]
fn populate_frame_variables(
    stores: &mut Stores,
    sf_vec: &DbRef,
    parent_rec: u32,
    vars_field_abs: u32,
    var_elm_size: u32,
    frame_vars: &[crate::database::VarSnapshot],
    elem: &str,
) {
    if frame_vars.is_empty() {
        return;
    }
    // `VarInfo` for `variables`, `ArgInfo` for `arguments` — the same three fields.
    let var_elm = stores.name(elem);
    // Allocate the inner vector record for this frame's variables.
    let vec_words = ((frame_vars.len() as u32) * var_elm_size + 15) / 8 + 1;
    let inner_rec = stores.store_mut(sf_vec).claim(vec_words.max(1));
    // Header: count
    stores
        .store_mut(sf_vec)
        .set_u32_raw(inner_rec, 4, frame_vars.len() as u32);
    // Link from the StackFrame.variables field to this inner record.
    stores
        .store_mut(sf_vec)
        .set_u32_raw(parent_rec, vars_field_abs, inner_rec);

    // schema-driven field position lookup.  A typo or rename in
    // default/04_stacktrace.loft surfaces as a clear panic instead of a
    // silent write to byte 65535.
    let lookup = |tp: u16, ty_name: &str, field: &str| {
        let p = stores.position(tp, field);
        assert_ne!(
            p,
            u16::MAX,
            "{ty_name} schema is missing field '{field}' — \
             default/04_stacktrace.loft has drifted from src/native.rs"
        );
        p
    };
    let name_pos = lookup(var_elm, elem, "name");
    let type_pos = lookup(var_elm, elem, "type_name");
    let val_pos = lookup(var_elm, elem, "value");

    // ArgValue variant types (resolve once).
    let bool_tp = stores.name("BoolVal");
    let int_tp = stores.name("IntVal");
    let long_tp = stores.name("LongVal");
    let float_tp = stores.name("FloatVal");
    let single_tp = stores.name("SingleVal");
    let char_tp = stores.name("CharVal");
    let text_tp = stores.name("TextVal");
    let ref_tp = stores.name("RefVal");
    let other_tp = stores.name("OtherVal");

    let bool_b_pos = lookup(bool_tp, "BoolVal", "b");
    let int_n_pos = lookup(int_tp, "IntVal", "n");
    let int_n_w = stores.field_bytes(int_tp, "n");
    let long_n_pos = lookup(long_tp, "LongVal", "n");
    let float_f_pos = lookup(float_tp, "FloatVal", "f");
    let single_f_pos = lookup(single_tp, "SingleVal", "f");
    let char_c_pos = lookup(char_tp, "CharVal", "c");
    let text_t_pos = lookup(text_tp, "TextVal", "t");
    let ref_store_pos = lookup(ref_tp, "RefVal", "store");
    let ref_rec_pos = lookup(ref_tp, "RefVal", "rec");
    let ref_pos_pos = lookup(ref_tp, "RefVal", "pos");
    let other_desc_pos = lookup(other_tp, "OtherVal", "description");

    for (i, vs) in frame_vars.iter().enumerate() {
        let inline_pos = 8 + (i as u32) * var_elm_size;
        // Write name
        let name_str = stores.store_mut(sf_vec).set_str(&vs.name);
        stores
            .store_mut(sf_vec)
            .set_u32_raw(inner_rec, inline_pos + u32::from(name_pos), name_str);
        // Write type_name
        let type_str = stores.store_mut(sf_vec).set_str(&vs.type_name);
        stores
            .store_mut(sf_vec)
            .set_u32_raw(inner_rec, inline_pos + u32::from(type_pos), type_str);
        // Write ArgValue: discriminant byte at av_abs (1-indexed),
        // variant data at av_abs + position(variant_tp, field_name).
        let av_abs = inline_pos + u32::from(val_pos);
        let store_mut = stores.store_mut(sf_vec);
        match &vs.value {
            crate::database::VarValueSnapshot::Null => {
                store_mut.set_byte(inner_rec, av_abs, 0, 1);
            }
            crate::database::VarValueSnapshot::Bool(b) => {
                store_mut.set_byte(inner_rec, av_abs, 0, 2);
                store_mut.set_byte(inner_rec, av_abs + u32::from(bool_b_pos), 0, i32::from(*b));
            }
            crate::database::VarValueSnapshot::Int(n) => {
                store_mut.set_byte(inner_rec, av_abs, 0, 3);
                store_mut.set_int_sized(
                    inner_rec,
                    av_abs + u32::from(int_n_pos),
                    int_n_w,
                    i64::from(*n),
                );
            }
            crate::database::VarValueSnapshot::Long(n) => {
                store_mut.set_byte(inner_rec, av_abs, 0, 4);
                store_mut.set_long(inner_rec, av_abs + u32::from(long_n_pos), *n);
            }
            crate::database::VarValueSnapshot::Float(f) => {
                store_mut.set_byte(inner_rec, av_abs, 0, 5);
                store_mut.set_float(inner_rec, av_abs + u32::from(float_f_pos), *f);
            }
            crate::database::VarValueSnapshot::Single(f) => {
                store_mut.set_byte(inner_rec, av_abs, 0, 6);
                store_mut.set_single(inner_rec, av_abs + u32::from(single_f_pos), *f);
            }
            crate::database::VarValueSnapshot::Char(c) => {
                store_mut.set_byte(inner_rec, av_abs, 0, 7);
                store_mut.set_u32_raw(inner_rec, av_abs + u32::from(char_c_pos), *c as u32);
            }
            crate::database::VarValueSnapshot::Text(s) => {
                store_mut.set_byte(inner_rec, av_abs, 0, 8);
                let txt = store_mut.set_str(s);
                store_mut.set_u32_raw(inner_rec, av_abs + u32::from(text_t_pos), txt);
            }
            crate::database::VarValueSnapshot::Ref { store, rec, pos } => {
                store_mut.set_byte(inner_rec, av_abs, 0, 9);
                store_mut.set_u32_raw(inner_rec, av_abs + u32::from(ref_store_pos), *store as u32);
                store_mut.set_u32_raw(inner_rec, av_abs + u32::from(ref_rec_pos), *rec as u32);
                store_mut.set_u32_raw(inner_rec, av_abs + u32::from(ref_pos_pos), *pos as u32);
            }
            crate::database::VarValueSnapshot::Other(desc) => {
                store_mut.set_byte(inner_rec, av_abs, 0, 11);
                let txt = store_mut.set_str(desc);
                store_mut.set_u32_raw(inner_rec, av_abs + u32::from(other_desc_pos), txt);
            }
        }
    }
}

/// The separator of a loft path, as a loft `character`: `'/'` on every platform
/// (`@FR-Path-Sep`).
fn n_path_sep(stores: &mut Stores, stack: &mut DbRef) {
    stores.put(stack, '/');
}

/// `record#errors`: the errors of the parse that built the record, as a fresh
/// `vector<text>`; mirrors the `#rust` template in `default/06_json.loft`.
fn n_parse_errors_of(stores: &mut Stores, stack: &mut DbRef) {
    let v_r = stores.get::<DbRef>(stack);
    let new_value = stores.parse_errors_vector(&v_r);
    stores.put(stack, new_value);
}

/// `vector_sum_int(v, acc)` — the loop kernel (`loop_kernels::vector_sum_int`), one
/// `OpStaticCall` for the whole sum.  Its C twin is `loft_vector_sum_int`.
fn n_vector_sum_int(stores: &mut Stores, stack: &mut DbRef) {
    let acc = stores.get::<i64>(stack);
    let v = stores.get::<DbRef>(stack);
    let result = crate::loop_kernels::vector_sum_int(&stores.allocations, &v, acc);
    stores.put(stack, result);
}

/// Iterate a hash in ascending key order (C60).
/// Wraps `Stores::build_hash_sorted_vec` (src/database/allocation.rs).
///
/// Call shape in loft:
///
/// ```loft
/// pub fn hash_sorted(h: reference, tp: integer) -> reference;
/// ```
///
/// Returns a fresh `vector<reference<T>>` whose elements are refs
/// into the hash's original store, one per live record, sorted
/// ascending by the hash's key field(s).  Callers pass the hash's
/// type id (`tp`) explicitly — the parser-desugared `for e in h`
/// path emits it as a compile-time constant; direct callers must
/// use `sizeof(hash<T[…]>)`-style type introspection to obtain it.
fn n_hash_sorted(stores: &mut Stores, stack: &mut DbRef) {
    let v_tp = stores.get::<i64>(stack) as u16;
    let v_h = stores.get::<DbRef>(stack);
    let result = stores.build_hash_sorted_vec(&v_h, v_tp);
    stores.put(stack, result);
}

/// Slot-order sibling of `n_hash_sorted` for `for e in h par(...)` and
/// `for e in unordered(h)` — skips the key sort (`@FR-Col-Unordered`).
fn n_hash_unsorted(stores: &mut Stores, stack: &mut DbRef) {
    let v_tp = stores.get::<i64>(stack) as u16;
    let v_h = stores.get::<DbRef>(stack);
    let result = stores.build_hash_unsorted_vec(&v_h, v_tp);
    stores.put(stack, result);
}

/// `@FR-R-KeyedEntry` — `keyed_entry_ints(data, parent_tp, fld, k1, k2, k3, k4)`: the entry
/// under the key, found or filed (`Stores::keyed_entry`).  Args pop in reverse order.
fn n_keyed_entry_ints(stores: &mut Stores, stack: &mut DbRef) {
    let k4 = stores.get::<i64>(stack);
    let k3 = stores.get::<i64>(stack);
    let k2 = stores.get::<i64>(stack);
    let k1 = stores.get::<i64>(stack);
    let fld = stores.get::<i64>(stack) as u16;
    let tp = stores.get::<i64>(stack) as u16;
    let data = stores.get::<DbRef>(stack);
    let rec = stores.keyed_entry(&data, tp, fld, &[k1, k2, k3, k4]);
    stores.put(stack, rec);
}

/// `@FR-R-KeyedEntry`'s text clause — `keyed_entry_text(data, parent_tp, fld, key)`.
fn n_keyed_entry_text(stores: &mut Stores, stack: &mut DbRef) {
    let key = stores.get::<Str>(stack);
    let fld = stores.get::<i64>(stack) as u16;
    let tp = stores.get::<i64>(stack) as u16;
    let data = stores.get::<DbRef>(stack);
    let rec = stores.keyed_entry_text(&data, tp, fld, key.str());
    stores.put(stack, rec);
}

/// Iterate a `spatial`/`radix` collection in natural key order.  Wraps
/// `Stores::build_radix_sorted_vec`; no sort — the tree walk is already ordered.
fn n_radix_sorted(stores: &mut Stores, stack: &mut DbRef) {
    let v_tp = stores.get::<i64>(stack) as u16;
    let v_r = stores.get::<DbRef>(stack);
    let result = stores.build_radix_sorted_vec(&v_r, v_tp);
    stores.put(stack, result);
}

/// A spatial range slice.  Args pop in reverse declaration order.
fn n_spatial_range(stores: &mut Stores, stack: &mut DbRef) {
    let limit = stores.get::<i64>(stack);
    let tz = stores.get::<i64>(stack);
    let ty = stores.get::<i64>(stack);
    let tx = stores.get::<i64>(stack);
    let has_till = stores.get::<i64>(stack);
    let fz = stores.get::<i64>(stack);
    let fy = stores.get::<i64>(stack);
    let fx = stores.get::<i64>(stack);
    let tp = stores.get::<i64>(stack) as u16;
    let coll = stores.get::<DbRef>(stack);
    let result = stores.build_radix_range_vec(&coll, tp, fx, fy, fz, has_till, tx, ty, tz, limit);
    stores.put(stack, result);
}

/// A trie prefix slice.  Args pop in reverse declaration order.
fn n_trie_prefix(stores: &mut Stores, stack: &mut DbRef) {
    let limit = stores.get::<i64>(stack);
    let pre = stores.get::<Str>(stack);
    let tp = stores.get::<i64>(stack) as u16;
    let coll = stores.get::<DbRef>(stack);
    let result = stores.build_trie_prefix_vec(&coll, tp, pre.str(), limit);
    stores.put(stack, result);
}

// ── JsonValue native bindings ──────────────────────────────────────────
//
// `default/06_json.loft` declares the JsonValue struct-enum.  Variant
// discriminants are 1-indexed in declaration order:
//   1 = JNull, 2 = JBool, 3 = JNumber, 4 = JString,
//   5 = JArray, 6 = JObject, 7 = JInteger.
//
// Allocation pattern (matches `populate_frame_variables`):
//   stores.database(words) creates a fresh store + claims a record;
//   the returned DbRef has rec=<claimed>, pos=8 (struct body start).
//   When the loft variable holding the DbRef goes out of scope,
//   OpFreeRef on it frees the entire store — single ownership, no
//   ref-count puzzles.

// JsonValue variant discriminants — `pub(crate)` so the store's other
// JsonValue writers (`database::structures`) use the same byte values.
pub(crate) const JV_DISCR_NULL: i32 = 1;
pub(crate) const JV_DISCR_BOOL: i32 = 2;
pub(crate) const JV_DISCR_NUMBER: i32 = 3;
pub(crate) const JV_DISCR_STRING: i32 = 4;
pub(crate) const JV_DISCR_ARRAY: i32 = 5;
pub(crate) const JV_DISCR_OBJECT: i32 = 6;
// Integer-shaped JSON numbers preserve their exact i64.  The
// `JInteger` variant is declared LAST in `JsonValue` (06_json.loft) so the
// existing discriminants 1–6 stay stable; this must match its position.
pub(crate) const JV_DISCR_INT: i32 = 7;

/// Allocate a fresh `JsonValue` record in its own store and return
/// the DbRef.  Caller writes the discriminant byte at pos+0 and any
/// variant payload at pos + position(variant_tp, field_name).  `@FR-H-Claim`: the payload is
/// WRITTEN all-zero first — the empty value of every variant field a caller leaves
/// (an empty `JArray`'s items, an empty `JObject`'s fields): a claimed record is not
/// zero by any promise.
pub(crate) fn jv_alloc(stores: &mut Stores) -> DbRef {
    let jv_tp = stores.name("JsonValue");
    let size_bytes = u32::from(stores.size(jv_tp));
    // database(n) → claim(n) which expects 8-byte words; round up
    // and add 1 word for the record header.
    let words = size_bytes.div_ceil(8) + 1;
    let r = stores.database(words.max(2));
    stores.store_mut(&r).zero_range(r.rec, r.pos, size_bytes);
    r
}

/// Shared `JsonValue::JNull` sentinel used by `n_field` / `n_item` fallback
/// paths — those natives have `dep=[0]` (borrow from self), so any freshly
/// allocated record is a leak.  Instead, they all return this single record.
/// Lazily allocated on first call; its store is `lock()`ed so future writes
/// panic (guaranteeing the sentinel stays JNull) and `check_store_leaks`
/// ignores it for the process lifetime.
/// `pub(crate)` so every JSON reader in the crate returns the same sentinel.
pub(crate) fn jv_null_sentinel(stores: &mut Stores) -> DbRef {
    if let Some(r) = stores.jnull_sentinel {
        return r;
    }
    let r = jv_alloc(stores);
    stores
        .store_mut(&r)
        .set_byte(r.rec, r.pos, 0, JV_DISCR_NULL);
    if (r.store_nr as usize) < stores.allocations.len() {
        stores.allocations[r.store_nr as usize]
            .lock_with_origin("native.rs::ensure_jnull_sentinel");
    }
    stores.jnull_sentinel = Some(r);
    r
}

// (Note: the `materialise_primitive_into` rustdoc lives directly
// above its `fn` declaration further down — the helper between
// here and there is `dbref_to_parsed`, which has its own rustdoc.)

/// Walk a JsonValue tree (rooted at `src`) and materialise it as
/// a `crate::json::Parsed` value tree.  Symmetric inverse of
/// `materialise_primitive_into` — together they let
/// `n_json_array` / `n_json_object` accept caller-built trees
/// (in some other store) and reconstruct them in the new arena.
///
/// Read-only access to `stores`; safe to interleave with the
/// read-paths used by `n_to_json` etc.  Recurses through
/// containers; allocates `Vec` / `String` for the Parsed
/// representation but never touches DbRef ownership.
pub(crate) fn dbref_to_parsed(stores: &Stores, src: &DbRef) -> crate::json::Parsed {
    let discr = stores.store(src).get_byte(src.rec, src.pos, 0);
    match discr {
        JV_DISCR_NULL => crate::json::Parsed::Null,
        JV_DISCR_BOOL => {
            let bool_tp = stores.name("JBool");
            let val_pos = u32::from(stores.position(bool_tp, "value"));
            let b = stores.store(src).get_byte(src.rec, src.pos + val_pos, 0) != 0;
            crate::json::Parsed::Bool(b)
        }
        JV_DISCR_NUMBER => {
            let num_tp = stores.name("JNumber");
            let val_pos = u32::from(stores.position(num_tp, "value"));
            let n = stores.store(src).get_float(src.rec, src.pos + val_pos);
            crate::json::Parsed::Number(n)
        }
        JV_DISCR_INT => {
            let int_tp = stores.name("JInteger");
            let val_pos = u32::from(stores.position(int_tp, "value"));
            let n = stores.store(src).get_int(src.rec, src.pos + val_pos);
            crate::json::Parsed::Int(n)
        }
        JV_DISCR_STRING => {
            let str_tp = stores.name("JString");
            let val_pos = u32::from(stores.position(str_tp, "value"));
            let s_rec = stores.store(src).get_u32_raw(src.rec, src.pos + val_pos);
            let s = stores.store(src).get_str(s_rec).to_owned();
            crate::json::Parsed::Str(s)
        }
        JV_DISCR_ARRAY => {
            let array_tp = stores.name("JArray");
            let items_pos = u32::from(stores.position(array_tp, "items")) + src.pos;
            let items_rec = stores.store(src).get_i32_raw(src.rec, items_pos);
            let mut children = Vec::new();
            if items_rec > 0 {
                let length = i64::from(stores.store(src).get_u32_raw(items_rec as u32, 4));
                let jv_tp = stores.name("JsonValue");
                let jv_size = u32::from(stores.size(jv_tp));
                for i in 0..length {
                    let elem_offset =
                        8u32 + u32::try_from(i).expect("non-negative length") * jv_size;
                    let src_elm = DbRef {
                        store_nr: src.store_nr,
                        rec: items_rec as u32,
                        pos: elem_offset,
                    };
                    children.push(dbref_to_parsed(stores, &src_elm));
                }
            }
            crate::json::Parsed::Array(children)
        }
        JV_DISCR_OBJECT => {
            let obj_tp = stores.name("JObject");
            let fields_pos = u32::from(stores.position(obj_tp, "fields")) + src.pos;
            let fields_rec = stores.store(src).get_i32_raw(src.rec, fields_pos);
            let mut entries = Vec::new();
            if fields_rec > 0 {
                let length = i64::from(stores.store(src).get_u32_raw(fields_rec as u32, 4));
                let jf_tp = stores.name("JsonField");
                let jf_size = u32::from(stores.size(jf_tp));
                let name_field_pos = u32::from(stores.position(jf_tp, "name"));
                let value_field_pos = u32::from(stores.position(jf_tp, "value"));
                for i in 0..length {
                    let elem_offset =
                        8u32 + u32::try_from(i).expect("non-negative length") * jf_size;
                    let name_rec = stores
                        .store(src)
                        .get_u32_raw(fields_rec as u32, elem_offset + name_field_pos);
                    let name = stores.store(src).get_str(name_rec).to_owned();
                    let value_slot = DbRef {
                        store_nr: src.store_nr,
                        rec: fields_rec as u32,
                        pos: elem_offset + value_field_pos,
                    };
                    entries.push((name, 0usize, dbref_to_parsed(stores, &value_slot)));
                }
            }
            crate::json::Parsed::Object(entries)
        }
        _ => crate::json::Parsed::Null,
    }
}

pub(crate) fn materialise_primitive_into(
    stores: &mut Stores,
    slot: &DbRef,
    child: &crate::json::Parsed,
) {
    match child {
        crate::json::Parsed::Null => {
            stores
                .store_mut(slot)
                .set_byte(slot.rec, slot.pos, 0, JV_DISCR_NULL);
        }
        crate::json::Parsed::Bool(b) => {
            let bool_tp = stores.name("JBool");
            let val_pos = u32::from(stores.position(bool_tp, "value")) + slot.pos;
            let sm = stores.store_mut(slot);
            sm.set_byte(slot.rec, slot.pos, 0, JV_DISCR_BOOL);
            sm.set_byte(slot.rec, val_pos, 0, i32::from(*b));
        }
        crate::json::Parsed::Number(n) => {
            let num_tp = stores.name("JNumber");
            let val_pos = u32::from(stores.position(num_tp, "value")) + slot.pos;
            let sm = stores.store_mut(slot);
            sm.set_byte(slot.rec, slot.pos, 0, JV_DISCR_NUMBER);
            sm.set_float(slot.rec, val_pos, *n);
        }
        // Integer-shaped numbers materialise as `JInteger`, holding
        // the exact i64; `as_long`/`as_integer` read it without f64 rounding.
        crate::json::Parsed::Int(n) => {
            let int_tp = stores.name("JInteger");
            let val_pos = u32::from(stores.position(int_tp, "value")) + slot.pos;
            let sm = stores.store_mut(slot);
            sm.set_byte(slot.rec, slot.pos, 0, JV_DISCR_INT);
            sm.set_int(slot.rec, val_pos, *n);
        }
        // Both `Str` and `Ident` materialise the same way — a
        // `JString` JsonValue.  `Ident` only arises under
        // `Dialect::Lenient`, which `n_json_parse` does not use
        // today; handling it here keeps the dispatcher exhaustive
        // without panicking if a future caller passes lenient
        // output through.
        crate::json::Parsed::Str(s) | crate::json::Parsed::Ident(s) => {
            let str_tp = stores.name("JString");
            let val_pos = u32::from(stores.position(str_tp, "value")) + slot.pos;
            let s_rec = stores.store_mut(slot).set_str(s);
            let sm = stores.store_mut(slot);
            sm.set_byte(slot.rec, slot.pos, 0, JV_DISCR_STRING);
            sm.set_u32_raw(slot.rec, val_pos, s_rec);
        }
        crate::json::Parsed::Array(v) => {
            // Recurse into nested arrays.  The items vector lives in the
            // slot's own store (arena-in-store), so the whole sub-tree frees
            // with the root.
            let array_tp = stores.name("JArray");
            let items_field_pos = u32::from(stores.position(array_tp, "items"));
            let items_abs_pos = slot.pos + items_field_pos;
            let items_db = DbRef {
                store_nr: slot.store_nr,
                rec: slot.rec,
                pos: items_abs_pos,
            };
            let jv_tp = stores.name("JsonValue");
            let jv_size = u32::from(stores.size(jv_tp));
            let sm = stores.store_mut(slot);
            sm.set_byte(slot.rec, slot.pos, 0, JV_DISCR_ARRAY);
            sm.set_u32_raw(slot.rec, items_abs_pos, 0);
            for inner in v {
                let elm = crate::vector::vector_append(&items_db, jv_size, &mut stores.allocations);
                materialise_primitive_into(stores, &elm, inner);
                crate::vector::vector_finish(&items_db, &mut stores.allocations);
            }
        }
        crate::json::Parsed::Object(v) => {
            // Recurse into nested objects, mirroring the top-level object
            // branch in `json_parse_into_stores`.
            let obj_tp = stores.name("JObject");
            let fields_field_pos = u32::from(stores.position(obj_tp, "fields"));
            let fields_abs_pos = slot.pos + fields_field_pos;
            let fields_db = DbRef {
                store_nr: slot.store_nr,
                rec: slot.rec,
                pos: fields_abs_pos,
            };
            let jf_tp = stores.name("JsonField");
            let jf_size = u32::from(stores.size(jf_tp));
            let name_field_pos = u32::from(stores.position(jf_tp, "name"));
            let value_field_pos = u32::from(stores.position(jf_tp, "value"));
            let sm = stores.store_mut(slot);
            sm.set_byte(slot.rec, slot.pos, 0, JV_DISCR_OBJECT);
            sm.set_u32_raw(slot.rec, fields_abs_pos, 0);
            for (key, _key_at, inner) in v {
                let elm =
                    crate::vector::vector_append(&fields_db, jf_size, &mut stores.allocations);
                let name_rec = stores.store_mut(&elm).set_str(key);
                stores
                    .store_mut(&elm)
                    .set_u32_raw(elm.rec, elm.pos + name_field_pos, name_rec);
                let value_slot = DbRef {
                    store_nr: elm.store_nr,
                    rec: elm.rec,
                    pos: elm.pos + value_field_pos,
                };
                materialise_primitive_into(stores, &value_slot, inner);
                crate::vector::vector_finish(&fields_db, &mut stores.allocations);
            }
        }
        // `Constructor` (`Tag{…}`) is Lenient-only; the Strict `json_parse`
        // path never produces it.  Materialise as the equivalent single-field
        // `JObject` `{tag: body}` so the dispatcher stays exhaustive and a future
        // lenient caller degrades sensibly rather than panicking.
        crate::json::Parsed::Constructor(tag, tag_at, body) => {
            let synthetic =
                crate::json::Parsed::Object(vec![(tag.clone(), *tag_at, (**body).clone())]);
            materialise_primitive_into(stores, slot, &synthetic);
        }
    }
}

fn n_json_parse(stores: &mut Stores, stack: &mut DbRef) {
    let v_raw = stores.get::<Str>(stack);
    let result = json_parse_into_stores(stores, v_raw.str());
    stores.put(stack, result);
}

/// Materialise `raw` into a `JsonValue` record without the bytecode VM's
/// `(stores, stack)` calling convention (called directly by engine-host
/// natives as well as `n_json_parse`).  Returns the allocated `JsonValue`
/// `DbRef` and updates `stores.last_json_errors`.
#[expect(clippy::too_many_lines, reason = "inherited")]
pub fn json_parse_into_stores(stores: &mut Stores, raw: &str) -> DbRef {
    let parsed = crate::json::parse(raw);
    let result = jv_alloc(stores);
    let pos = result.pos;
    match parsed {
        Ok(crate::json::Parsed::Null) => {
            stores
                .store_mut(&result)
                .set_byte(result.rec, pos, 0, JV_DISCR_NULL);
            stores.last_json_errors.clear();
        }
        Ok(crate::json::Parsed::Bool(b)) => {
            let bool_tp = stores.name("JBool");
            let value_pos = u32::from(stores.position(bool_tp, "value")) + pos;
            let store_mut = stores.store_mut(&result);
            store_mut.set_byte(result.rec, pos, 0, JV_DISCR_BOOL);
            store_mut.set_byte(result.rec, value_pos, 0, i32::from(b));
            stores.last_json_errors.clear();
        }
        Ok(crate::json::Parsed::Number(n)) => {
            let num_tp = stores.name("JNumber");
            let value_pos = u32::from(stores.position(num_tp, "value")) + pos;
            let store_mut = stores.store_mut(&result);
            store_mut.set_byte(result.rec, pos, 0, JV_DISCR_NUMBER);
            store_mut.set_float(result.rec, value_pos, n);
            stores.last_json_errors.clear();
        }
        // Integer-shaped top-level number → `JInteger` (exact i64).
        Ok(crate::json::Parsed::Int(n)) => {
            let int_tp = stores.name("JInteger");
            let value_pos = u32::from(stores.position(int_tp, "value")) + pos;
            let store_mut = stores.store_mut(&result);
            store_mut.set_byte(result.rec, pos, 0, JV_DISCR_INT);
            store_mut.set_int(result.rec, value_pos, n);
            stores.last_json_errors.clear();
        }
        // `Ident` is only emitted under `Dialect::Lenient`; the
        // call above uses `parse` (Strict) so this arm is
        // structurally unreachable today but kept for exhaustive
        // coverage, rendering `Ident(x)` as the same JString as a
        // quoted `"x"` would.
        Ok(crate::json::Parsed::Str(s) | crate::json::Parsed::Ident(s)) => {
            let str_tp = stores.name("JString");
            let value_pos = u32::from(stores.position(str_tp, "value")) + pos;
            let s_rec = stores.store_mut(&result).set_str(&s);
            let store_mut = stores.store_mut(&result);
            store_mut.set_byte(result.rec, pos, 0, JV_DISCR_STRING);
            store_mut.set_u32_raw(result.rec, value_pos, s_rec);
            stores.last_json_errors.clear();
        }
        Ok(crate::json::Parsed::Array(v)) if v.is_empty() => {
            // Empty array: set the JArray discriminant and zero the
            // items-vector handle so `item(i)` and `len` never read stale
            // bytes from a recycled store record.
            let array_tp = stores.name("JArray");
            let items_abs_pos = pos + u32::from(stores.position(array_tp, "items"));
            let store_mut = stores.store_mut(&result);
            store_mut.set_byte(result.rec, pos, 0, JV_DISCR_ARRAY);
            store_mut.set_u32_raw(result.rec, items_abs_pos, 0);
            stores.last_json_errors.clear();
        }
        Ok(crate::json::Parsed::Object(v)) if v.is_empty() => {
            // Empty object: set the JObject discriminant and zero the
            // fields-vector handle.
            let obj_tp = stores.name("JObject");
            let fields_abs_pos = pos + u32::from(stores.position(obj_tp, "fields"));
            let store_mut = stores.store_mut(&result);
            store_mut.set_byte(result.rec, pos, 0, JV_DISCR_OBJECT);
            store_mut.set_u32_raw(result.rec, fields_abs_pos, 0);
            stores.last_json_errors.clear();
        }
        Ok(crate::json::Parsed::Array(ref v)) => {
            // Non-empty array: append elements into a sub-record inside the
            // root `JsonValue`'s store (arena-in-store), recursing through
            // `materialise_primitive_into` for nested containers.
            let array_tp = stores.name("JArray");
            let items_field_pos = u32::from(stores.position(array_tp, "items"));
            let items_abs_pos = pos + items_field_pos;
            let items_db = DbRef {
                store_nr: result.store_nr,
                rec: result.rec,
                pos: items_abs_pos,
            };
            let jv_tp = stores.name("JsonValue");
            let jv_size = u32::from(stores.size(jv_tp));
            let store_mut = stores.store_mut(&result);
            store_mut.set_byte(result.rec, pos, 0, JV_DISCR_ARRAY);
            // Zero the items-vector handle (record #) so vector_append
            // claims a fresh vector record on the first iteration.
            store_mut.set_u32_raw(result.rec, items_abs_pos, 0);
            for child in v {
                let elm = crate::vector::vector_append(&items_db, jv_size, &mut stores.allocations);
                materialise_primitive_into(stores, &elm, child);
                crate::vector::vector_finish(&items_db, &mut stores.allocations);
            }
            stores.last_json_errors.clear();
        }
        Ok(crate::json::Parsed::Object(ref v)) => {
            // Non-empty object: each `(name, value)` pair becomes a
            // `JsonField` element in the fields vector inside the root's
            // store, recursing via `materialise_primitive_into` for values.
            let obj_tp = stores.name("JObject");
            let fields_field_pos = u32::from(stores.position(obj_tp, "fields"));
            let fields_abs_pos = pos + fields_field_pos;
            let fields_db = DbRef {
                store_nr: result.store_nr,
                rec: result.rec,
                pos: fields_abs_pos,
            };
            let jf_tp = stores.name("JsonField");
            let jf_size = u32::from(stores.size(jf_tp));
            let name_field_pos = u32::from(stores.position(jf_tp, "name"));
            let value_field_pos = u32::from(stores.position(jf_tp, "value"));
            let store_mut = stores.store_mut(&result);
            store_mut.set_byte(result.rec, pos, 0, JV_DISCR_OBJECT);
            store_mut.set_u32_raw(result.rec, fields_abs_pos, 0);
            for (key, _key_at, child) in v {
                let elm =
                    crate::vector::vector_append(&fields_db, jf_size, &mut stores.allocations);
                // Write name: set_str claims a sub-record for the
                // key bytes; store its record-nr in the name field.
                let name_rec = stores.store_mut(&elm).set_str(key);
                stores
                    .store_mut(&elm)
                    .set_u32_raw(elm.rec, elm.pos + name_field_pos, name_rec);
                // Write value: inline JsonValue at the value-field
                // offset within the JsonField slot.
                let value_slot = DbRef {
                    store_nr: elm.store_nr,
                    rec: elm.rec,
                    pos: elm.pos + value_field_pos,
                };
                materialise_primitive_into(stores, &value_slot, child);
                crate::vector::vector_finish(&fields_db, &mut stores.allocations);
            }
            stores.last_json_errors.clear();
        }
        // `Constructor` (`Tag{…}`) is Lenient-only; this Strict path never emits
        // it.  Materialise via the shared helper (which renders it as the
        // equivalent single-field object) so the match stays exhaustive.
        Ok(c @ crate::json::Parsed::Constructor(..)) => {
            materialise_primitive_into(stores, &result, &c);
            stores.last_json_errors.clear();
        }
        Err(err) => {
            stores
                .store_mut(&result)
                .set_byte(result.rec, pos, 0, JV_DISCR_NULL);
            stores.last_json_errors.clear();
            stores
                .last_json_errors
                .push(crate::json::format_error(raw, &err, 2, 1));
        }
    }
    result
}

// Destination-passing variant of `json_errors`.
fn n_json_errors_dest(stores: &mut Stores, stack: &mut DbRef) {
    let dest = stores.get::<DbRef>(stack);
    let msg = stores.last_json_errors.join("|");
    stores
        .store_mut(&dest)
        .addr_mut::<String>(dest.rec, dest.pos)
        .push_str(&msg);
}

// The destination-passing variant of `n_as_text`: a `JString`'s value, null for
// any other variant; the dest carries the null as the null text (`text_null::put`).  Each call
// has its own dest, so two sibling calls never share one scratch text.
fn n_as_text_dest(stores: &mut Stores, stack: &mut DbRef) {
    let dest = stores.get::<DbRef>(stack);
    let v = stores.get::<DbRef>(stack);
    let discr = stores.store(&v).get_byte(v.rec, v.pos, 0);
    let out: String = if discr == JV_DISCR_STRING {
        let str_tp = stores.name("JString");
        let value_pos = u32::from(stores.position(str_tp, "value")) + v.pos;
        let s_rec = stores.store(&v).get_u32_raw(v.rec, value_pos);
        crate::text_null::own(stores.store(&v).get_str(s_rec))
    } else {
        crate::text_null::null_string()
    };
    crate::text_null::put(
        stores
            .store_mut(&dest)
            .addr_mut::<String>(dest.rec, dest.pos),
        &out,
    );
}

fn n_as_number(stores: &mut Stores, stack: &mut DbRef) {
    let v = stores.get::<DbRef>(stack);
    let discr = stores.store(&v).get_byte(v.rec, v.pos, 0);
    // `JInteger` widens to f64; `JNumber` reads as-is; anything else answers NaN.
    #[allow(clippy::cast_precision_loss)]
    let n = if discr == JV_DISCR_NUMBER {
        let num_tp = stores.name("JNumber");
        let value_pos = u32::from(stores.position(num_tp, "value")) + v.pos;
        stores.store(&v).get_float(v.rec, value_pos)
    } else if discr == JV_DISCR_INT {
        let int_tp = stores.name("JInteger");
        let value_pos = u32::from(stores.position(int_tp, "value")) + v.pos;
        stores.store(&v).get_int(v.rec, value_pos) as f64
    } else {
        f64::NAN
    };
    stores.put(stack, n);
}

fn n_as_long(stores: &mut Stores, stack: &mut DbRef) {
    let v = stores.get::<DbRef>(stack);
    let discr = stores.store(&v).get_byte(v.rec, v.pos, 0);
    // `JInteger` reads its exact i64; `JNumber` truncates; anything else answers `i64::MIN`.
    let n = if discr == JV_DISCR_INT {
        let int_tp = stores.name("JInteger");
        let value_pos = u32::from(stores.position(int_tp, "value")) + v.pos;
        stores.store(&v).get_int(v.rec, value_pos)
    } else if discr == JV_DISCR_NUMBER {
        let num_tp = stores.name("JNumber");
        let value_pos = u32::from(stores.position(num_tp, "value")) + v.pos;
        stores.store(&v).get_float(v.rec, value_pos).trunc() as i64
    } else {
        i64::MIN
    };
    stores.put(stack, n);
}

fn n_as_bool(stores: &mut Stores, stack: &mut DbRef) {
    let v = stores.get::<DbRef>(stack);
    let discr = stores.store(&v).get_byte(v.rec, v.pos, 0);
    if discr == JV_DISCR_BOOL {
        let bool_tp = stores.name("JBool");
        let value_pos = u32::from(stores.position(bool_tp, "value")) + v.pos;
        let b = u8::from(stores.store(&v).get_byte(v.rec, value_pos, 0) != 0);
        stores.put(stack, b);
    } else {
        // The tri-state null byte (@C73) the `boolean?` declaration promises — not
        // `false`, which a caller cannot tell from a field that really says false.
        stores.put(stack, 255u8);
    }
}

/// JObject indexer.  Dispatches on the discriminant: for a real
/// JObject, linear-scans the arena `fields` vector by name and
/// returns a borrowed DbRef into the matching value slot.  For
/// any other variant or a missing key, returns a fresh `JNull`
/// so chained access stays safe (every intermediate failure
/// produces `JNull`, never a trap).
fn n_field(stores: &mut Stores, stack: &mut DbRef) {
    let name = stores.get::<Str>(stack);
    let self_ref = stores.get::<DbRef>(stack);
    let discr = stores
        .store(&self_ref)
        .get_byte(self_ref.rec, self_ref.pos, 0);
    if discr != JV_DISCR_OBJECT {
        let r = jv_null_sentinel(stores);
        stores.put(stack, r);
        return;
    }
    let obj_tp = stores.name("JObject");
    let fields_pos = u32::from(stores.position(obj_tp, "fields")) + self_ref.pos;
    let fields_rec = stores
        .store(&self_ref)
        .get_i32_raw(self_ref.rec, fields_pos);
    if fields_rec <= 0 {
        let r = jv_null_sentinel(stores);
        stores.put(stack, r);
        return;
    }
    let length = i64::from(stores.store(&self_ref).get_u32_raw(fields_rec as u32, 4));
    let jf_tp = stores.name("JsonField");
    let jf_size = u32::from(stores.size(jf_tp));
    let name_field_pos = u32::from(stores.position(jf_tp, "name"));
    let value_field_pos = u32::from(stores.position(jf_tp, "value"));
    let lookup = name.str().to_owned();
    for i in 0..length {
        let elm_offset = 8u32 + u32::try_from(i).expect("non-negative length") * jf_size;
        let name_rec = stores
            .store(&self_ref)
            .get_u32_raw(fields_rec as u32, elm_offset + name_field_pos);
        let stored_name = stores.store(&self_ref).get_str(name_rec).to_owned();
        if stored_name == lookup {
            let value_ref = DbRef {
                store_nr: self_ref.store_nr,
                rec: fields_rec as u32,
                pos: elm_offset + value_field_pos,
            };
            stores.put(stack, value_ref);
            return;
        }
    }
    let r = jv_null_sentinel(stores);
    stores.put(stack, r);
}

/// JArray indexer.  For a `JArray`, reads the arena sub-record at
/// `8 + index * sizeof(JsonValue)` and returns a `DbRef` to the
/// element.  Out-of-range indices, non-`JArray` receivers, and
/// empty arrays return the shared `JNull` sentinel.
///
/// The returned DbRef points INTO the parent's store (not a
/// fresh one) — it's a borrowed view that lives as long as the
/// parent's store does.  Matches the file-pattern arena contract.
fn n_item(stores: &mut Stores, stack: &mut DbRef) {
    let index = stores.get::<i64>(stack) as i32;
    let self_ref = stores.get::<DbRef>(stack);
    let discr = stores
        .store(&self_ref)
        .get_byte(self_ref.rec, self_ref.pos, 0);
    if discr != JV_DISCR_ARRAY || index < 0 {
        let r = jv_null_sentinel(stores);
        stores.put(stack, r);
        return;
    }
    let array_tp = stores.name("JArray");
    let items_pos = u32::from(stores.position(array_tp, "items")) + self_ref.pos;
    let items_rec = stores.store(&self_ref).get_i32_raw(self_ref.rec, items_pos);
    if items_rec <= 0 {
        let r = jv_null_sentinel(stores);
        stores.put(stack, r);
        return;
    }
    let length = stores.store(&self_ref).get_u32_raw(items_rec as u32, 4) as i32;
    if index >= length {
        let r = jv_null_sentinel(stores);
        stores.put(stack, r);
        return;
    }
    let jv_tp = stores.name("JsonValue");
    let jv_size = u32::from(stores.size(jv_tp));
    let elm_offset =
        8u32 + u32::try_from(index).expect("non-negative index checked above") * jv_size;
    let elm_ref = DbRef {
        store_nr: self_ref.store_nr,
        rec: items_rec as u32,
        pos: elm_offset,
    };
    stores.put(stack, elm_ref);
}

/// JArray / JObject length.  Primitive variants return the integer
/// null sentinel (`i32::MIN`) — "no length defined".  Both
/// container variants read the arena sub-vector's length word at
/// offset 4 of the vector record; empty containers (no record
/// allocated) return 0.
fn n_len(stores: &mut Stores, stack: &mut DbRef) {
    let v = stores.get::<DbRef>(stack);
    let discr = stores.store(&v).get_byte(v.rec, v.pos, 0);
    let len: i64 = match discr {
        JV_DISCR_ARRAY => {
            let array_tp = stores.name("JArray");
            let items_pos = u32::from(stores.position(array_tp, "items")) + v.pos;
            let items_rec = stores.store(&v).get_i32_raw(v.rec, items_pos);
            if items_rec <= 0 {
                0
            } else {
                i64::from(stores.store(&v).get_u32_raw(items_rec as u32, 4))
            }
        }
        JV_DISCR_OBJECT => {
            let obj_tp = stores.name("JObject");
            let fields_pos = u32::from(stores.position(obj_tp, "fields")) + v.pos;
            let fields_rec = stores.store(&v).get_i32_raw(v.rec, fields_pos);
            if fields_rec <= 0 {
                0
            } else {
                i64::from(stores.store(&v).get_u32_raw(fields_rec as u32, 4))
            }
        }
        _ => i64::MIN,
    };
    stores.put(stack, len);
}

// ─────────────── single-walker `Struct.parse(JsonValue)` ──────────────────
//
// `n_struct_from_jsonvalue` is the single source of truth for unwrapping
// a `JsonValue` into a struct.  The compile-time `parse_type_parse`
// emits exactly one call to this function regardless of struct shape.
// The walker uses `stores.types[struct_kt].parts` to enumerate fields
// at runtime and dispatches on each field's declared type:
//
//   primitive (text/long/integer/float/boolean) → unwrap with Q1 schema-
//                                                 side type-mismatch check
//   `Type::Reference(struct_d, _)`              → recurse on the embedded
//                                                 sub-struct (no
//                                                 separate alloc — the
//                                                 nested struct's bytes
//                                                 live inline at the
//                                                 field's position)
//   `Type::Enum(jv_d, true, _)` (JsonValue)     → byte-copy the field's
//                                                 JsonValue bytes
//   `Type::Vector(inner, _)`                    → iterate the JArray and
//                                                 append per element via
//                                                 `vector_append`,
//                                                 recursing into the
//                                                 walker for struct
//                                                 elements

/// Walker entry point — pops `(src: DbRef, struct_kt: i32)` from the
/// stack, allocates a struct of `struct_kt`, populates its fields from
/// `src`, and pushes the result DbRef.  The compile-time codegen calls
/// this for every `Struct.parse(JsonValue)` invocation.
fn n_struct_from_jsonvalue(stores: &mut Stores, stack: &mut DbRef) {
    let struct_kt_arg = stores.get::<i64>(stack) as i32;
    let src = stores.get::<DbRef>(stack);
    let struct_kt = struct_kt_arg as u16;
    // `stores.size` returns the struct's size in bytes; `database`
    // wants words (8 bytes each).  Round up + 1 word for the record
    // header (matches `jv_alloc`); without the `+1`, struct fields at
    // offset >= (words*8 - 8) would land past the record's tail —
    // `populate_struct_from_jsonvalue` panicked at the second field
    // of `WithPayload { name: text, info: JsonValue }` because name
    // ended up at struct-relative offset 16 in a record whose data
    // area was only 16 bytes.  See `p54_struct_parse_captures_jsonvalue_field_verbatim`.
    let bytes = u32::from(stores.size(struct_kt));
    let words = bytes.div_ceil(8) + 1;
    let result = stores.database(words.max(2));
    // @C148 — the walk's mismatches are this value's `#errors`, as the text form's are
    // (loft#2028); `json_errors()` keeps them too.
    let seen = stores.last_json_errors.len();
    populate_struct_from_jsonvalue(stores, &result, struct_kt, &src);
    let errs = stores.last_json_errors[seen..].to_vec();
    stores.set_parse_errors(&result, struct_kt, errs);
    stores.put(stack, result);
}

/// Internal helper: populate the struct at `dest` (already allocated,
/// `dest.pos = 8`) from the JsonValue at `src`.  Walks every declared
/// field via `Stores::types[struct_kt].parts`, looks up each field by
/// name in `src` (which must be a `JObject` for any field lookup to
/// succeed — wrong-kind sources leave every field absent), and
/// dispatches on the field's declared type.
#[expect(clippy::too_many_lines, reason = "inherited")]
pub(crate) fn populate_struct_from_jsonvalue(
    stores: &mut Stores,
    dest: &DbRef,
    struct_kt: u16,
    src: &DbRef,
) {
    use crate::database::Parts;
    // Cache the well-known type known_types so per-field dispatch is an
    // integer compare, not a name compare.
    let kt_long = stores.name("long");
    let kt_int = stores.name("integer");
    let kt_float = stores.name("float");
    let kt_bool = stores.name("boolean");
    let kt_text = stores.name("text");
    let kt_char = stores.name("character");
    // Parts::Struct(_) iteration: clone the field list because we need
    // a long-lived borrow on `stores` for the writes below.
    let fields = match &stores.types[struct_kt as usize].parts {
        Parts::Struct(f) => f.clone(),
        _ => return,
    };
    let struct_name = stores.types[struct_kt as usize].name.clone();
    for (f_nr, field) in fields.iter().enumerate() {
        let content_kt = field.content;
        let dest_field_pos = dest.pos + u32::from(field.position);
        let slot = DbRef {
            store_nr: dest.store_nr,
            rec: dest.rec,
            pos: dest_field_pos,
        };
        let field_nr = u16::try_from(f_nr).unwrap_or(u16::MAX);
        let sub_jv = lookup_jobject_field(stores, src, &field.name);
        let item_discr = match &sub_jv {
            Some(s) => stores.store(s).get_byte(s.rec, s.pos, 0),
            None => JV_DISCR_NULL,
        };
        // An omitted key and an explicit `null` are the same question, and the
        // DECLARATION answers it — a declared default, else the type's absent value.
        // Deciding it once here is what keeps this walker's answer identical to the
        // `text`-side one's; while each type arm below answered for itself, a declared
        // default was ignored, a non-null field took a null sentinel, and a one-byte
        // width took its zero code (`u8?` read back `0`, `boolean?` read back `false`).
        if sub_jv.is_none() || item_discr == JV_DISCR_NULL {
            stores.write_absent_value(content_kt, struct_kt, field_nr, &slot);
            continue;
        }
        let sub = sub_jv.expect("present — the absent case continued above");
        // Dispatch on the field's declared content type.  For
        // primitive types we cache-compare via known_type.  For
        // nested struct, vector, and JsonValue passthrough we look
        // at the content type's `Parts` variant.  A source the field's
        // type cannot hold is reported and then treated as absent, so
        // one field never answers a mismatch two different ways.
        if content_kt == kt_long {
            match unwrap_long(stores, &sub, item_discr, &struct_name, &field.name) {
                Some(v) => {
                    stores.store_mut(dest).set_long(dest.rec, dest_field_pos, v);
                }
                None => stores.write_absent_value(content_kt, struct_kt, field_nr, &slot),
            }
        } else if content_kt == kt_int {
            match unwrap_int(stores, &sub, item_discr, &struct_name, &field.name) {
                Some(v) => {
                    stores.store_mut(dest).set_int(dest.rec, dest_field_pos, v);
                }
                None => stores.write_absent_value(content_kt, struct_kt, field_nr, &slot),
            }
        } else if content_kt == kt_float {
            match unwrap_float(stores, &sub, item_discr, &struct_name, &field.name) {
                Some(v) => {
                    stores
                        .store_mut(dest)
                        .set_float(dest.rec, dest_field_pos, v);
                }
                None => stores.write_absent_value(content_kt, struct_kt, field_nr, &slot),
            }
        } else if content_kt == kt_bool {
            match unwrap_bool(stores, &sub, item_discr, &struct_name, &field.name) {
                Some(v) => {
                    stores
                        .store_mut(dest)
                        .set_byte(dest.rec, dest_field_pos, 0, v);
                }
                None => stores.write_absent_value(content_kt, struct_kt, field_nr, &slot),
            }
        } else if content_kt == kt_text {
            match unwrap_text(stores, &sub, item_discr, &struct_name, &field.name) {
                Some(text_val) => {
                    let new_s_rec = stores.store_mut(dest).set_str(&text_val);
                    stores
                        .store_mut(dest)
                        .set_u32_raw(dest.rec, dest_field_pos, new_s_rec);
                }
                None => stores.write_absent_value(content_kt, struct_kt, field_nr, &slot),
            }
        } else if content_kt == kt_char {
            // `character` is a 4-byte codepoint whose in-band null is codepoint 0
            // (`formal/types.md`).  It is `Parts::Base`, not a narrow `Parts`, so the
            // arm below does not catch it and it fell to the catch-all: every character
            // field the `JsonValue` walker was handed kept its zero-init bytes, so
            // `T.parse(json_parse(t))` answered NUL for one the document spelled.
            match unwrap_char(stores, &sub, item_discr, &struct_name, &field.name) {
                Some(cp) => {
                    stores
                        .store_mut(dest)
                        .set_i32_raw(dest.rec, dest_field_pos, cp);
                }
                None => stores.write_absent_value(content_kt, struct_kt, field_nr, &slot),
            }
        } else if matches!(
            stores.types[content_kt as usize].parts,
            Parts::Byte(_, _)
                | Parts::Short(_, _)
                | Parts::ShortRaw(_, _)
                | Parts::Int(_, _)
                | Parts::IntRaw(_, _)
        ) {
            // A narrow-integer field.  @FR-L-Narrow is the authority on which widths
            // belong in this set, and `write_narrow_value` owns their encodings.
            //
            // ⚠ Keep this set in step with that rule.  A width missing from it falls to
            // the catch-all below, which leaves the field's zero-init bytes in place — so
            // the value the document supplied is dropped with no error at all (`u8?` 42
            // reads back `0`, `u16?` 300 reads back `null`).  The failure here is always
            // silent, which is why the set is spelled out rather than defaulted.
            match unwrap_long(stores, &sub, item_discr, &struct_name, &field.name) {
                Some(n) => {
                    stores.write_narrow_value(content_kt, n, &slot);
                }
                None => stores.write_absent_value(content_kt, struct_kt, field_nr, &slot),
            }
        } else {
            // Look at the field type's Parts to decide what to do.
            match stores.types[content_kt as usize].parts.clone() {
                Parts::Struct(_) => {
                    // Nested struct: the sub-struct's bytes live inline
                    // at the field's position.  Recurse into the walker
                    // with a DbRef pointing at the embedded slot.  A
                    // wrong-kind / absent source still gets recursed —
                    // the inner walker's `lookup_jobject_field` will
                    // return None for every field and the inner
                    // primitives all land at their null sentinels via
                    // the same JNull-synthesis path used here.
                    let nested_dest = DbRef {
                        store_nr: dest.store_nr,
                        rec: dest.rec,
                        pos: dest_field_pos,
                    };
                    populate_struct_from_jsonvalue(stores, &nested_dest, content_kt, &sub);
                }
                Parts::EnumValue(_, _) | Parts::Enum(_) => {
                    // Mixed struct-enum field — only `JsonValue`
                    // passthrough is supported today.
                    let inner_name = stores.types[content_kt as usize].name.clone();
                    if inner_name == "JsonValue" {
                        // The value is copied whole into the record's store: a string, an
                        // array or an object holds the record number of its text or its
                        // items in the SOURCE store, which names nothing here (loft#2187).
                        let value = dbref_to_parsed(stores, &sub);
                        materialise_primitive_into(stores, &slot, &value);
                    } else {
                        // Any other enum keeps the all-zero value it always answered — WRITTEN
                        // here: a claimed record's bytes are not zero by any promise.
                        let size = u32::from(stores.size(content_kt));
                        stores
                            .store_mut(dest)
                            .zero_range(dest.rec, dest_field_pos, size);
                    }
                }
                Parts::Vector(elem_kt) => {
                    // Vector field: the handle is a 4-byte rec-nr at
                    // `dest_field_pos`.  Iterate the JArray items and
                    // append per element via the existing
                    // `vector_append` machinery — into an EMPTY vector, written first: the
                    // claimed record holds no handle until this field writes one, and a source
                    // that is not an array leaves it empty.
                    stores
                        .store_mut(dest)
                        .set_u32_raw(dest.rec, dest_field_pos, 0);
                    populate_vector_from_jarray(stores, &slot, elem_kt, &sub);
                }
                _ => {
                    // Hash, Sorted, Index, Radix, Array and Base fields have no JSON form here
                    // yet, so the field is the EMPTY collection — written, not inherited from
                    // the claim.  None of them can be spelled in a JSON document at all, so
                    // nothing is dropped silently (a narrow integer can be, and takes its own
                    // arm above).
                    let size = u32::from(stores.size(content_kt));
                    stores
                        .store_mut(dest)
                        .zero_range(dest.rec, dest_field_pos, size);
                }
            }
        }
    }
}

/// Find a field by name in a JObject's fields vector.  Returns a DbRef
/// pointing at the field's value slot (suitable for further dispatch)
/// or None if the source isn't a JObject or the name isn't present.
fn lookup_jobject_field(stores: &Stores, src: &DbRef, name: &str) -> Option<DbRef> {
    let src_discr = stores.store(src).get_byte(src.rec, src.pos, 0);
    if src_discr != JV_DISCR_OBJECT {
        return None;
    }
    let obj_tp = stores.name("JObject");
    let fields_pos = u32::from(stores.position(obj_tp, "fields")) + src.pos;
    let fields_rec = stores.store(src).get_i32_raw(src.rec, fields_pos);
    if fields_rec <= 0 {
        return None;
    }
    let length = i64::from(stores.store(src).get_u32_raw(fields_rec as u32, 4));
    let jf_tp = stores.name("JsonField");
    let jf_size = u32::from(stores.size(jf_tp));
    let name_field_pos = u32::from(stores.position(jf_tp, "name"));
    let value_field_pos = u32::from(stores.position(jf_tp, "value"));
    for i in 0..length {
        let elm_off = 8u32 + u32::try_from(i).expect("non-negative") * jf_size;
        let name_rec = stores
            .store(src)
            .get_u32_raw(fields_rec as u32, elm_off + name_field_pos);
        if stores.store(src).get_str(name_rec) == name {
            return Some(DbRef {
                store_nr: src.store_nr,
                rec: fields_rec as u32,
                pos: elm_off + value_field_pos,
            });
        }
    }
    None
}

/// Q1 schema-side: push a path-qualified diagnostic when a field's
/// JsonValue has the wrong discriminant.  Absent fields (JNull) pass
/// silently — only a non-null wrong kind triggers the diagnostic.
fn push_kind_mismatch(
    stores: &mut Stores,
    actual_discr: i32,
    expected_discr: i32,
    struct_name: &str,
    field_name: &str,
) {
    if actual_discr == JV_DISCR_NULL || actual_discr == expected_discr {
        return;
    }
    let actual_name = match actual_discr {
        JV_DISCR_NULL => "JNull",
        JV_DISCR_BOOL => "JBool",
        JV_DISCR_NUMBER => "JNumber",
        JV_DISCR_STRING => "JString",
        JV_DISCR_ARRAY => "JArray",
        JV_DISCR_OBJECT => "JObject",
        JV_DISCR_INT => "JInteger",
        _ => "JUnknown",
    };
    let expected_name = match expected_discr {
        JV_DISCR_BOOL => "JBool",
        JV_DISCR_NUMBER => "JNumber",
        JV_DISCR_STRING => "JString",
        JV_DISCR_ARRAY => "JArray",
        JV_DISCR_OBJECT => "JObject",
        _ => "?",
    };
    stores.last_json_errors.push(format!(
        "{struct_name}.{field_name}: expected {expected_name}, got {actual_name}"
    ));
}

/// Read the exact `i64` out of a `JInteger` store value, or `None` if
/// `item_discr` is not `JV_DISCR_INT`.  Integer-shaped JSON numbers materialise
/// as `JInteger`, so `unwrap_long` and `unwrap_int` read them without `f64`
/// rounding while `unwrap_float` widens them.
fn jinteger_value(stores: &Stores, sub: &DbRef, item_discr: i32) -> Option<i64> {
    if item_discr != JV_DISCR_INT {
        return None;
    }
    let int_tp = stores.name("JInteger");
    let value_pos = u32::from(stores.position(int_tp, "value")) + sub.pos;
    Some(stores.store(sub).get_int(sub.rec, value_pos))
}

/// `None` means the source held no value this field can take — a `JNull`, or a kind the
/// field's type cannot hold (reported by then).  The caller writes the DECLARATION's
/// absent value rather than a zero of its own choosing; see `Stores::write_absent_value`.
fn unwrap_long(
    stores: &mut Stores,
    sub: &DbRef,
    item_discr: i32,
    struct_name: &str,
    field_name: &str,
) -> Option<i64> {
    if let Some(n) = jinteger_value(stores, sub, item_discr) {
        return Some(n);
    }
    push_kind_mismatch(stores, item_discr, JV_DISCR_NUMBER, struct_name, field_name);
    if item_discr != JV_DISCR_NUMBER {
        return None;
    }
    let num_tp = stores.name("JNumber");
    let value_pos = u32::from(stores.position(num_tp, "value")) + sub.pos;
    let f = stores.store(sub).get_float(sub.rec, value_pos);
    if f.is_finite() { Some(f as i64) } else { None }
}

/// `None` as in [`unwrap_long`] — the field takes its declared absent value.
fn unwrap_int(
    stores: &mut Stores,
    sub: &DbRef,
    item_discr: i32,
    struct_name: &str,
    field_name: &str,
) -> Option<i64> {
    if let Some(n) = jinteger_value(stores, sub, item_discr) {
        return Some(n);
    }
    push_kind_mismatch(stores, item_discr, JV_DISCR_NUMBER, struct_name, field_name);
    if item_discr != JV_DISCR_NUMBER {
        return None;
    }
    let num_tp = stores.name("JNumber");
    let value_pos = u32::from(stores.position(num_tp, "value")) + sub.pos;
    let f = stores.store(sub).get_float(sub.rec, value_pos);
    if !f.is_finite() {
        return None;
    }
    Some(f as i64)
}

/// `None` as in [`unwrap_long`] — the field takes its declared absent value.
fn unwrap_float(
    stores: &mut Stores,
    sub: &DbRef,
    item_discr: i32,
    struct_name: &str,
    field_name: &str,
) -> Option<f64> {
    // A JInteger fed to a float field widens to f64 (no mismatch).
    #[allow(clippy::cast_precision_loss)]
    if let Some(n) = jinteger_value(stores, sub, item_discr) {
        return Some(n as f64);
    }
    push_kind_mismatch(stores, item_discr, JV_DISCR_NUMBER, struct_name, field_name);
    if item_discr != JV_DISCR_NUMBER {
        return None;
    }
    let num_tp = stores.name("JNumber");
    let value_pos = u32::from(stores.position(num_tp, "value")) + sub.pos;
    Some(stores.store(sub).get_float(sub.rec, value_pos))
}

/// `None` as in [`unwrap_long`].  A boolean stores tri-state with `255` as its
/// null sentinel (@C73), and only the field declaration knows whether this slot
/// is nullable or defaults to `false`.
fn unwrap_bool(
    stores: &mut Stores,
    sub: &DbRef,
    item_discr: i32,
    struct_name: &str,
    field_name: &str,
) -> Option<i32> {
    push_kind_mismatch(stores, item_discr, JV_DISCR_BOOL, struct_name, field_name);
    if item_discr != JV_DISCR_BOOL {
        return None;
    }
    let bool_tp = stores.name("JBool");
    let value_pos = u32::from(stores.position(bool_tp, "value")) + sub.pos;
    Some(stores.store(sub).get_byte(sub.rec, value_pos, 0))
}

/// A `character` off the wire: the one-character STRING `to_json` writes, or a NUMBER
/// read as its codepoint (the form that pre-dates the string spelling).  `None` as in
/// [`unwrap_long`] — the field takes its declared absent value.
fn unwrap_char(
    stores: &mut Stores,
    sub: &DbRef,
    item_discr: i32,
    struct_name: &str,
    field_name: &str,
) -> Option<i32> {
    if item_discr == JV_DISCR_STRING {
        let str_tp = stores.name("JString");
        let value_pos = u32::from(stores.position(str_tp, "value")) + sub.pos;
        let s_rec = stores.store(sub).get_u32_raw(sub.rec, value_pos);
        let text = stores.store(sub).get_str(s_rec).to_owned();
        let mut cs = text.chars();
        if let (Some(c), None) = (cs.next(), cs.next()) {
            return i32::try_from(u32::from(c)).ok();
        }
        // A string that is not exactly one character cannot be a codepoint; report it
        // the way every other wrong-kind source is reported.
        push_kind_mismatch(stores, item_discr, JV_DISCR_STRING, struct_name, field_name);
        return None;
    }
    let n = unwrap_long(stores, sub, item_discr, struct_name, field_name)?;
    i32::try_from(n).ok()
}

/// `None` as in [`unwrap_long`].  An empty `String` would not do: `""` is a PRESENT text
/// and a nullable text's absence is the handle `0`, so the two cannot share a spelling.
fn unwrap_text(
    stores: &mut Stores,
    sub: &DbRef,
    item_discr: i32,
    struct_name: &str,
    field_name: &str,
) -> Option<String> {
    push_kind_mismatch(stores, item_discr, JV_DISCR_STRING, struct_name, field_name);
    if item_discr != JV_DISCR_STRING {
        return None;
    }
    let str_tp = stores.name("JString");
    let value_pos = u32::from(stores.position(str_tp, "value")) + sub.pos;
    let s_rec = stores.store(sub).get_u32_raw(sub.rec, value_pos);
    Some(stores.store(sub).get_str(s_rec).to_owned())
}

/// Populate a `vector<T>` field embedded in a struct from a JArray.
/// The dest handle is at `dest_handle` (a 4-byte rec-nr slot inside
/// the parent struct).  Iterates the JArray's items and for each one
/// appends to the vector via `vector_append`, dispatching on the
/// element type's `Parts`.
#[expect(clippy::too_many_lines, reason = "inherited")]
fn populate_vector_from_jarray(
    stores: &mut Stores,
    dest_handle: &DbRef,
    elem_kt: u16,
    src_arr: &DbRef,
) {
    use crate::database::Parts;
    let arr_discr = stores.store(src_arr).get_byte(src_arr.rec, src_arr.pos, 0);
    if arr_discr != JV_DISCR_ARRAY {
        return;
    }
    let array_tp = stores.name("JArray");
    let items_pos = u32::from(stores.position(array_tp, "items")) + src_arr.pos;
    let items_rec = stores.store(src_arr).get_i32_raw(src_arr.rec, items_pos);
    if items_rec <= 0 {
        return;
    }
    let length = i64::from(stores.store(src_arr).get_u32_raw(items_rec as u32, 4));
    let jv_tp = stores.name("JsonValue");
    let jv_size = u32::from(stores.size(jv_tp));
    let elem_size = u32::from(stores.size(elem_kt));
    let kt_long = stores.name("long");
    let kt_int = stores.name("integer");
    let kt_float = stores.name("float");
    let kt_bool = stores.name("boolean");
    let kt_text = stores.name("text");
    let kt_char = stores.name("character");
    let elem_parts = stores.types[elem_kt as usize].parts.clone();
    let elem_name = stores.types[elem_kt as usize].name.clone();
    for i in 0..length {
        let elm_offset = 8u32 + u32::try_from(i).expect("non-negative") * jv_size;
        let item = DbRef {
            store_nr: src_arr.store_nr,
            rec: items_rec as u32,
            pos: elm_offset,
        };
        let item_discr = stores
            .store(src_arr)
            .get_byte(items_rec as u32, elm_offset, 0);
        let elm = crate::vector::vector_append(dest_handle, elem_size, &mut stores.allocations);
        // An element the type cannot hold — a `null`, or the wrong kind — takes the
        // element type's absent value.  An element has no declaration of its own to
        // consult, which `u16::MAX` says.
        let absent =
            |stores: &mut Stores| stores.write_absent_value(elem_kt, u16::MAX, u16::MAX, &elm);
        if elem_kt == kt_long {
            match unwrap_long(stores, &item, item_discr, "vector", &elem_name) {
                Some(v) => {
                    stores.store_mut(&elm).set_long(elm.rec, elm.pos, v);
                }
                None => absent(stores),
            }
        } else if elem_kt == kt_int {
            match unwrap_int(stores, &item, item_discr, "vector", &elem_name) {
                Some(v) => {
                    stores.store_mut(&elm).set_int(elm.rec, elm.pos, v);
                }
                None => absent(stores),
            }
        } else if elem_kt == kt_float {
            match unwrap_float(stores, &item, item_discr, "vector", &elem_name) {
                Some(v) => {
                    stores.store_mut(&elm).set_float(elm.rec, elm.pos, v);
                }
                None => absent(stores),
            }
        } else if elem_kt == kt_bool {
            match unwrap_bool(stores, &item, item_discr, "vector", &elem_name) {
                Some(v) => {
                    stores.store_mut(&elm).set_byte(elm.rec, elm.pos, 0, v);
                }
                None => absent(stores),
            }
        } else if elem_kt == kt_text {
            match unwrap_text(stores, &item, item_discr, "vector", &elem_name) {
                Some(s) => {
                    let new_s_rec = stores.store_mut(&elm).set_str(&s);
                    stores
                        .store_mut(&elm)
                        .set_u32_raw(elm.rec, elm.pos, new_s_rec);
                }
                None => absent(stores),
            }
        } else if elem_kt == kt_char {
            // A 4-byte codepoint element — see the struct walker's character arm.
            match unwrap_char(stores, &item, item_discr, "vector", &elem_name) {
                Some(cp) => {
                    stores.store_mut(&elm).set_i32_raw(elm.rec, elm.pos, cp);
                }
                None => absent(stores),
            }
        } else if matches!(
            elem_parts,
            Parts::Byte(_, _)
                | Parts::Short(_, _)
                | Parts::ShortRaw(_, _)
                | Parts::Int(_, _)
                | Parts::IntRaw(_, _)
        ) {
            // A narrow-integer element — the element twin of the field arm above, and
            // @FR-L-Narrow is the authority on the width set for both.
            //
            // ⚠ Same silent-loss hazard, one level down: a width missing here leaves the
            // freshly-appended zero bytes, so `vector<u8?>` `[1,null,3]` reads back
            // `[0,0,0]` without an error.
            match unwrap_long(stores, &item, item_discr, "vector", &elem_name) {
                Some(n) => {
                    stores.write_narrow_value(elem_kt, n, &elm);
                }
                None => absent(stores),
            }
        } else if elem_name == "JsonValue" {
            // A `vector<JsonValue>` element: the item copied whole, as a `JsonValue` field is.
            let value = dbref_to_parsed(stores, &item);
            materialise_primitive_into(stores, &elm, &value);
        } else if matches!(elem_parts, Parts::Struct(_)) {
            // Struct element — recurse into the walker writing into
            // the freshly-appended embedded element slot.
            populate_struct_from_jsonvalue(stores, &elm, elem_kt, &item);
        }
        crate::vector::vector_finish(dest_handle, &mut stores.allocations);
    }
}

// ───────────────────────────────────────────────────────────────────────
// `T.to_json()` / `T.to_json_pretty()` for any user struct — serialise
// counterpart of `n_struct_from_jsonvalue`.  The compile-time fallback in
// `src/parser/fields.rs::field()` lowers `instance.to_json()` to a
// single call to `n_struct_to_json(instance, struct_kt)` regardless
// of struct shape; the actual rendering is delegated to the
// existing `Stores::show_json` (in `src/database/format.rs`), which
// already walks every declared field via `Parts::Struct` /
// `Parts::Vector` / etc. and produces canonical JSON when its
// `json: true` flag is set.

// Destination-passing variants of `struct_to_json` / `struct_to_json_pretty`.
// Always non-null (canonical JSON text).  Routed by `is_text_dest_native`.
fn n_struct_to_json_dest(stores: &mut Stores, stack: &mut DbRef) {
    struct_to_json_dispatch_dest(stores, stack, false);
}

fn n_struct_to_json_pretty_dest(stores: &mut Stores, stack: &mut DbRef) {
    struct_to_json_dispatch_dest(stores, stack, true);
}

fn struct_to_json_dispatch_dest(stores: &mut Stores, stack: &mut DbRef, pretty: bool) {
    let dest = stores.get::<DbRef>(stack);
    let struct_kt_arg = stores.get::<i64>(stack) as i32;
    let src = stores.get::<DbRef>(stack);
    let struct_kt = struct_kt_arg as u16;
    let mut out = String::new();
    stores.show_json(&mut out, &src, struct_kt, pretty);
    stores
        .store_mut(&dest)
        .addr_mut::<String>(dest.rec, dest.pos)
        .push_str(&out);
}

/// Allocate a JsonValue set to the `JNull` variant and return a
/// DbRef to it.  No arena needed (JNull has no payload).  Useful
/// for test fixtures that want to construct a known-null JsonValue
/// without going through `json_parse("null")`.
fn n_json_null(stores: &mut Stores, stack: &mut DbRef) {
    let result = jv_alloc(stores);
    stores
        .store_mut(&result)
        .set_byte(result.rec, result.pos, 0, JV_DISCR_NULL);
    stores.last_json_errors.clear();
    stores.put(stack, result);
}

/// Q4 primitive constructor — allocate a JsonValue set to the
/// `JBool` variant with the supplied boolean payload.
fn n_json_bool(stores: &mut Stores, stack: &mut DbRef) {
    let v = stores.get::<bool>(stack);
    let result = jv_alloc(stores);
    let pos = result.pos;
    let bool_tp = stores.name("JBool");
    let value_pos = u32::from(stores.position(bool_tp, "value")) + pos;
    let store_mut = stores.store_mut(&result);
    store_mut.set_byte(result.rec, pos, 0, JV_DISCR_BOOL);
    store_mut.set_byte(result.rec, value_pos, 0, i32::from(v));
    stores.last_json_errors.clear();
    stores.put(stack, result);
}

/// Q4 primitive constructor — allocate a JsonValue set to the
/// `JNumber` variant with the supplied float payload.  Rejects
/// non-finite inputs (NaN / ±Inf) by storing `JNull` + appending a
/// diagnostic to `json_errors()`, matching the spec'd
/// `to_json_pretty` behaviour for non-finite floats.
fn n_json_number(stores: &mut Stores, stack: &mut DbRef) {
    let n = stores.get::<f64>(stack);
    let result = jv_alloc(stores);
    let pos = result.pos;
    if n.is_finite() {
        let num_tp = stores.name("JNumber");
        let value_pos = u32::from(stores.position(num_tp, "value")) + pos;
        let store_mut = stores.store_mut(&result);
        store_mut.set_byte(result.rec, pos, 0, JV_DISCR_NUMBER);
        store_mut.set_float(result.rec, value_pos, n);
        stores.last_json_errors.clear();
    } else {
        stores
            .store_mut(&result)
            .set_byte(result.rec, pos, 0, JV_DISCR_NULL);
        stores.last_json_errors.clear();
        stores
            .last_json_errors
            .push(format!("json_number: non-finite value {n} stored as JNull"));
    }
    stores.put(stack, result);
}

/// Q4 primitive constructor — allocate a JsonValue set to the
/// `JString` variant with the supplied text payload.  The string
/// is copied into the JsonValue's own store (same pattern as
/// `n_json_parse` primitives), so the returned DbRef owns the
/// text independently of the input's lifetime.
fn n_json_string(stores: &mut Stores, stack: &mut DbRef) {
    let v = stores.get::<Str>(stack);
    let s_owned = crate::text_null::own(v.str());
    let result = jv_alloc(stores);
    let pos = result.pos;
    let str_tp = stores.name("JString");
    let value_pos = u32::from(stores.position(str_tp, "value")) + pos;
    let s_rec = stores.store_mut(&result).set_str(&s_owned);
    let store_mut = stores.store_mut(&result);
    store_mut.set_byte(result.rec, pos, 0, JV_DISCR_STRING);
    store_mut.set_u32_raw(result.rec, value_pos, s_rec);
    stores.last_json_errors.clear();
    stores.put(stack, result);
}

/// Q4 container constructor — `json_array(items: vector<JsonValue>)`
/// builds a `JArray` JsonValue carrying a deep-copy of the input
/// vector's elements in the new arena.  Each input element is
/// converted to `Parsed` via `dbref_to_parsed` (recursive read of
/// the source tree) and then written into the result arena via
/// the same `materialise_primitive_into` path `n_json_parse`
/// uses.  Result arena is independent of the caller's input; the
/// returned tree frees as one unit when the root DbRef leaves
/// scope.  Empty input still produces an empty JArray.
fn n_json_array(stores: &mut Stores, stack: &mut DbRef) {
    let items = stores.get::<DbRef>(stack);
    let length = crate::vector::length_vector(&items, &stores.allocations);
    let result = jv_alloc(stores);
    if length == 0 {
        stores
            .store_mut(&result)
            .set_byte(result.rec, result.pos, 0, JV_DISCR_ARRAY);
        stores.last_json_errors.clear();
    } else {
        // Read the input vector's inner record and walk each slot
        // into a Parsed snapshot.  Done in two passes — read the
        // source under `&Stores`, then write into the dest under
        // `&mut Stores` — so the borrow checker stays happy.
        let input_inner_rec = stores.store(&items).get_u32_raw(items.rec, items.pos);
        let jv_tp = stores.name("JsonValue");
        let jv_size = u32::from(stores.size(jv_tp));
        let mut children = Vec::with_capacity(length as usize);
        for i in 0..length {
            let elem_offset = 8u32 + i * jv_size;
            let src_elm = DbRef {
                store_nr: items.store_nr,
                rec: input_inner_rec,
                pos: elem_offset,
            };
            children.push(dbref_to_parsed(stores, &src_elm));
        }
        materialise_primitive_into(stores, &result, &crate::json::Parsed::Array(children));
        stores.last_json_errors.clear();
    }
    stores.put(stack, result);
}

/// Q4 container constructor — `json_object(fields: vector<JsonField>)`
/// mirrors `json_array`: deep-copies each (name, value) pair from
/// the input arena into the new arena via `dbref_to_parsed` →
/// `materialise_primitive_into`.  Empty input still produces an
/// empty JObject.
fn n_json_object(stores: &mut Stores, stack: &mut DbRef) {
    let fields = stores.get::<DbRef>(stack);
    let length = crate::vector::length_vector(&fields, &stores.allocations);
    let result = jv_alloc(stores);
    if length == 0 {
        stores
            .store_mut(&result)
            .set_byte(result.rec, result.pos, 0, JV_DISCR_OBJECT);
        stores.last_json_errors.clear();
    } else {
        let input_inner_rec = stores.store(&fields).get_u32_raw(fields.rec, fields.pos);
        let jf_tp = stores.name("JsonField");
        let jf_size = u32::from(stores.size(jf_tp));
        let name_field_pos = u32::from(stores.position(jf_tp, "name"));
        let value_field_pos = u32::from(stores.position(jf_tp, "value"));
        let mut entries: Vec<(String, usize, crate::json::Parsed)> =
            Vec::with_capacity(length as usize);
        for i in 0..length {
            let elem_offset = 8u32 + i * jf_size;
            let name_rec = stores
                .store(&fields)
                .get_u32_raw(input_inner_rec, elem_offset + name_field_pos);
            let name = stores.store(&fields).get_str(name_rec).to_owned();
            let value_slot = DbRef {
                store_nr: fields.store_nr,
                rec: input_inner_rec,
                pos: elem_offset + value_field_pos,
            };
            entries.push((name, 0usize, dbref_to_parsed(stores, &value_slot)));
        }
        materialise_primitive_into(stores, &result, &crate::json::Parsed::Object(entries));
        stores.last_json_errors.clear();
    }
    stores.put(stack, result);
}

/// Q2 — `has_field(self: JsonValue, name: text) -> boolean` checks
/// whether a JObject contains a key.  Primitive variants always
/// return false — they have no notion of fields — so users can
/// safely call `v.has_field("name")` on any JsonValue without
/// first pattern-matching the variant.
///
/// For a real JObject, walks the arena `fields` vector and
/// returns `true` iff the name matches an entry.  Distinguishes
/// "absent" from "present-but-null" — a field whose value is
/// `JNull` still returns `true`.
fn n_has_field(stores: &mut Stores, stack: &mut DbRef) {
    let name = stores.get::<Str>(stack);
    let v = stores.get::<DbRef>(stack);
    let discr = stores.store(&v).get_byte(v.rec, v.pos, 0);
    if discr != JV_DISCR_OBJECT {
        stores.put(stack, false);
        return;
    }
    let obj_tp = stores.name("JObject");
    let fields_pos = u32::from(stores.position(obj_tp, "fields")) + v.pos;
    let fields_rec = stores.store(&v).get_i32_raw(v.rec, fields_pos);
    if fields_rec <= 0 {
        stores.put(stack, false);
        return;
    }
    let length = i64::from(stores.store(&v).get_u32_raw(fields_rec as u32, 4));
    let jf_tp = stores.name("JsonField");
    let jf_size = u32::from(stores.size(jf_tp));
    let name_field_pos = u32::from(stores.position(jf_tp, "name"));
    let lookup = name.str().to_owned();
    for i in 0..length {
        let elm_offset = 8u32 + u32::try_from(i).expect("non-negative length") * jf_size;
        let name_rec = stores
            .store(&v)
            .get_u32_raw(fields_rec as u32, elm_offset + name_field_pos);
        let stored_name = stores.store(&v).get_str(name_rec).to_owned();
        if stored_name == lookup {
            stores.put(stack, true);
            return;
        }
    }
    stores.put(stack, false);
}

/// Q2 — `keys(self: JsonValue) -> vector<text>` returns the list
/// of declared field names of a `JObject` in insertion order.
/// Any other variant returns an empty vector — same forward-
/// compatible shape as `has_field` so callers can write
/// `for k in v.keys() { ... }` on any JsonValue without first
/// destructuring.
fn n_keys(stores: &mut Stores, stack: &mut DbRef) {
    let v = stores.get::<DbRef>(stack);
    let discr = stores.store(&v).get_byte(v.rec, v.pos, 0);
    let text_tp = stores.name("text");
    let text_size = u32::from(stores.size(text_tp));
    // Allocate the vector handle in a fresh store; element size
    // matches `stores.size("text")` (4 bytes for the record-nr
    // pointing into the same store's string area).
    let vec = stores.database(text_size.max(1));
    stores.store_mut(&vec).set_u32_raw(vec.rec, vec.pos, 0);
    if discr != JV_DISCR_OBJECT {
        stores.put(stack, vec);
        return;
    }
    let obj_tp = stores.name("JObject");
    let fields_pos = u32::from(stores.position(obj_tp, "fields")) + v.pos;
    let fields_rec = stores.store(&v).get_i32_raw(v.rec, fields_pos);
    if fields_rec <= 0 {
        stores.put(stack, vec);
        return;
    }
    let length = i64::from(stores.store(&v).get_u32_raw(fields_rec as u32, 4));
    let jf_tp = stores.name("JsonField");
    let jf_size = u32::from(stores.size(jf_tp));
    let name_field_pos = u32::from(stores.position(jf_tp, "name"));
    for i in 0..length {
        let elm_offset = 8u32 + u32::try_from(i).expect("non-negative length") * jf_size;
        let name_rec_in_jobject = stores
            .store(&v)
            .get_u32_raw(fields_rec as u32, elm_offset + name_field_pos);
        let name_str = stores.store(&v).get_str(name_rec_in_jobject).to_owned();
        let elm = crate::vector::vector_append(&vec, text_size, &mut stores.allocations);
        let new_name_rec = stores.store_mut(&elm).set_str(&name_str);
        stores
            .store_mut(&elm)
            .set_u32_raw(elm.rec, elm.pos, new_name_rec);
        crate::vector::vector_finish(&vec, &mut stores.allocations);
    }
    stores.put(stack, vec);
}

/// `fields(self: JsonValue) -> vector<JsonField>` returns
/// the `(name, value)` entries of a `JObject` in insertion order
/// so callers can iterate `for entry in fields(v) { … }`.  Any other
/// variant returns an empty vector, matching `keys` and `has_field`.
///
/// For each `JsonField`, copies the name into the result store and uses
/// `dbref_to_parsed` + `materialise_primitive_into` to deep-copy the value
/// (including nested containers) into the result arena so the caller's input
/// arena can be freed independently.
fn n_fields(stores: &mut Stores, stack: &mut DbRef) {
    let v = stores.get::<DbRef>(stack);
    let discr = stores.store(&v).get_byte(v.rec, v.pos, 0);
    let jf_tp = stores.name("JsonField");
    let jf_size = u32::from(stores.size(jf_tp));
    let vec = stores.database(jf_size.max(1));
    stores.store_mut(&vec).set_u32_raw(vec.rec, vec.pos, 0);
    if discr != JV_DISCR_OBJECT {
        stores.put(stack, vec);
        return;
    }
    let obj_tp = stores.name("JObject");
    let fields_pos = u32::from(stores.position(obj_tp, "fields")) + v.pos;
    let fields_rec = stores.store(&v).get_i32_raw(v.rec, fields_pos);
    if fields_rec <= 0 {
        stores.put(stack, vec);
        return;
    }
    let length = i64::from(stores.store(&v).get_u32_raw(fields_rec as u32, 4));
    let name_field_pos = u32::from(stores.position(jf_tp, "name"));
    let value_field_pos = u32::from(stores.position(jf_tp, "value"));
    // Read each input field's name + value (recursive Parsed
    // snapshot) before writing — keeps the borrow checker happy
    // and lets `materialise_primitive_into` reuse its existing
    // recursion shape.
    let mut entries: Vec<(String, crate::json::Parsed)> = Vec::with_capacity(length as usize);
    for i in 0..length {
        let elm_offset = 8u32 + u32::try_from(i).expect("non-negative length") * jf_size;
        let name_rec = stores
            .store(&v)
            .get_u32_raw(fields_rec as u32, elm_offset + name_field_pos);
        let name = stores.store(&v).get_str(name_rec).to_owned();
        let value_slot = DbRef {
            store_nr: v.store_nr,
            rec: fields_rec as u32,
            pos: elm_offset + value_field_pos,
        };
        entries.push((name, dbref_to_parsed(stores, &value_slot)));
    }
    for (name, value) in entries {
        let elm = crate::vector::vector_append(&vec, jf_size, &mut stores.allocations);
        let new_name_rec = stores.store_mut(&elm).set_str(&name);
        stores
            .store_mut(&elm)
            .set_u32_raw(elm.rec, elm.pos + name_field_pos, new_name_rec);
        let value_slot = DbRef {
            store_nr: elm.store_nr,
            rec: elm.rec,
            pos: elm.pos + value_field_pos,
        };
        materialise_primitive_into(stores, &value_slot, &value);
        crate::vector::vector_finish(&vec, &mut stores.allocations);
    }
    stores.put(stack, vec);
}

// Destination-passing variant of `kind`.
fn n_kind_dest(stores: &mut Stores, stack: &mut DbRef) {
    let dest = stores.get::<DbRef>(stack);
    let v = stores.get::<DbRef>(stack);
    let discr = stores.store(&v).get_byte(v.rec, v.pos, 0);
    let name = match discr {
        JV_DISCR_NULL => "JNull",
        JV_DISCR_BOOL => "JBool",
        JV_DISCR_NUMBER => "JNumber",
        JV_DISCR_STRING => "JString",
        JV_DISCR_ARRAY => "JArray",
        JV_DISCR_OBJECT => "JObject",
        JV_DISCR_INT => "JInteger",
        _ => "JUnknown",
    };
    stores
        .store_mut(&dest)
        .addr_mut::<String>(dest.rec, dest.pos)
        .push_str(name);
}

/// Render a JsonValue to RFC 8259 JSON text.  The `pretty` flag
/// controls indent emission in container arms: when `true`,
/// non-empty `JArray` / `JObject` emit `\n` + 2-space indent per
/// element/field and dedent the closing bracket to the parent's
/// depth.  Empty containers stay `[]` / `{}` regardless.
/// Primitives are byte-identical in both modes.
pub(crate) fn json_to_text(stores: &Stores, v: &DbRef, pretty: bool) -> String {
    json_to_text_at(stores, v, pretty, 0)
}

fn write_indent(out: &mut String, depth: usize) {
    for _ in 0..depth {
        out.push_str("  ");
    }
}

fn write_json_string(out: &mut String, raw: &str) {
    out.push('"');
    for ch in raw.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[expect(clippy::too_many_lines, reason = "inherited")]
fn json_to_text_at(stores: &Stores, v: &DbRef, pretty: bool, depth: usize) -> String {
    let discr = stores.store(v).get_byte(v.rec, v.pos, 0);
    match discr {
        JV_DISCR_NULL => "null".to_string(),
        JV_DISCR_BOOL => {
            let bool_tp = stores.name("JBool");
            let value_pos = u32::from(stores.position(bool_tp, "value")) + v.pos;
            let b = stores.store(v).get_byte(v.rec, value_pos, 0);
            if b != 0 {
                "true".to_string()
            } else {
                "false".to_string()
            }
        }
        JV_DISCR_NUMBER => {
            let num_tp = stores.name("JNumber");
            let value_pos = u32::from(stores.position(num_tp, "value")) + v.pos;
            let n = stores.store(v).get_float(v.rec, value_pos);
            if n.is_finite() {
                format!("{n}")
            } else {
                "null".to_string()
            }
        }
        // `JInteger` serialises as its exact integer (no `.0`).
        JV_DISCR_INT => {
            let int_tp = stores.name("JInteger");
            let value_pos = u32::from(stores.position(int_tp, "value")) + v.pos;
            format!("{}", stores.store(v).get_int(v.rec, value_pos))
        }
        JV_DISCR_STRING => {
            let str_tp = stores.name("JString");
            let value_pos = u32::from(stores.position(str_tp, "value")) + v.pos;
            let s_rec = stores.store(v).get_u32_raw(v.rec, value_pos);
            let raw = stores.store(v).get_str(s_rec).to_string();
            let mut out = String::with_capacity(raw.len() + 2);
            write_json_string(&mut out, &raw);
            out
        }
        JV_DISCR_ARRAY => {
            let array_tp = stores.name("JArray");
            let items_pos = u32::from(stores.position(array_tp, "items")) + v.pos;
            let items_rec = stores.store(v).get_i32_raw(v.rec, items_pos);
            if items_rec <= 0 {
                return "[]".to_string();
            }
            let length = i64::from(stores.store(v).get_u32_raw(items_rec as u32, 4));
            if length <= 0 {
                return "[]".to_string();
            }
            let jv_tp = stores.name("JsonValue");
            let jv_size = u32::from(stores.size(jv_tp));
            let mut out = String::with_capacity(length as usize * 4 + 2);
            out.push('[');
            for i in 0..length {
                if i > 0 {
                    out.push(',');
                }
                if pretty {
                    out.push('\n');
                    write_indent(&mut out, depth + 1);
                }
                let elm_offset = 8u32 + u32::try_from(i).expect("non-negative length") * jv_size;
                let elm_ref = DbRef {
                    store_nr: v.store_nr,
                    rec: items_rec as u32,
                    pos: elm_offset,
                };
                out.push_str(&json_to_text_at(stores, &elm_ref, pretty, depth + 1));
            }
            if pretty {
                out.push('\n');
                write_indent(&mut out, depth);
            }
            out.push(']');
            out
        }
        JV_DISCR_OBJECT => {
            let obj_tp = stores.name("JObject");
            let fields_pos = u32::from(stores.position(obj_tp, "fields")) + v.pos;
            let fields_rec = stores.store(v).get_i32_raw(v.rec, fields_pos);
            if fields_rec <= 0 {
                return "{}".to_string();
            }
            let length = i64::from(stores.store(v).get_u32_raw(fields_rec as u32, 4));
            if length <= 0 {
                return "{}".to_string();
            }
            let jf_tp = stores.name("JsonField");
            let jf_size = u32::from(stores.size(jf_tp));
            let name_field_pos = u32::from(stores.position(jf_tp, "name"));
            let value_field_pos = u32::from(stores.position(jf_tp, "value"));
            let mut out = String::with_capacity(length as usize * 8 + 2);
            out.push('{');
            for i in 0..length {
                if i > 0 {
                    out.push(',');
                }
                if pretty {
                    out.push('\n');
                    write_indent(&mut out, depth + 1);
                }
                let elm_offset = 8u32 + u32::try_from(i).expect("non-negative length") * jf_size;
                let name_rec = stores
                    .store(v)
                    .get_u32_raw(fields_rec as u32, elm_offset + name_field_pos);
                let raw = stores.store(v).get_str(name_rec).to_string();
                write_json_string(&mut out, &raw);
                out.push(':');
                if pretty {
                    out.push(' ');
                }
                let value_ref = DbRef {
                    store_nr: v.store_nr,
                    rec: fields_rec as u32,
                    pos: elm_offset + value_field_pos,
                };
                out.push_str(&json_to_text_at(stores, &value_ref, pretty, depth + 1));
            }
            if pretty {
                out.push('\n');
                write_indent(&mut out, depth);
            }
            out.push('}');
            out
        }
        _ => "null".to_string(),
    }
}

// Destination-passing variant of `to_json`.
fn n_to_json_dest(stores: &mut Stores, stack: &mut DbRef) {
    let dest = stores.get::<DbRef>(stack);
    let v = stores.get::<DbRef>(stack);
    let out = json_to_text(stores, &v, false);
    stores
        .store_mut(&dest)
        .addr_mut::<String>(dest.rec, dest.pos)
        .push_str(&out);
}

// Destination-passing variant of `to_json_pretty`.
fn n_to_json_pretty_dest(stores: &mut Stores, stack: &mut DbRef) {
    let dest = stores.get::<DbRef>(stack);
    let v = stores.get::<DbRef>(stack);
    let out = json_to_text(stores, &v, true);
    stores
        .store_mut(&dest)
        .addr_mut::<String>(dest.rec, dest.pos)
        .push_str(&out);
}
