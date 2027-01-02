// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! @PLN91 strand 1b — the loft-written interpreter (`selfhost/`), run through its own
//! `loft test` against a program image this harness emits with `loft --emit-image`.
//!
//! The image is the IR the Rust front end writes; the package reads it as the records
//! `selfhost/src/ir.loft` declares.  The harness hands the image's path to the loft tests in
//! `LOFT_SELFHOST_IMAGE` (and a file that is no image in `LOFT_SELFHOST_NOT_AN_IMAGE`), and an
//! image of every kernel in `selfhost/kernels/` in the directory `LOFT_SELFHOST_KERNELS`.
//!
//! The package runs on the interpreter; `LOFT_SELFHOST_BACKEND=--native-c` (or `--native`) runs
//! the same tests on that backend instead, against the same images.

use loft::file_access as fa;
use std::path::PathBuf;

fn loft() -> PathBuf {
    // Ensure Cargo builds `loft-dap` beside `loft` whenever `selfhost` tests run (`debug_wire_test.loft`).
    let _ = env!("CARGO_BIN_EXE_loft-dap");
    PathBuf::from(env!("CARGO_BIN_EXE_loft"))
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

// One test per file of `selfhost/tests/`: a file that imports whole library packages
// (`use loft_vm;` loads every module of `loft_vm`) compiles them before its tests run.  As separate tests they share the runner's cores the way every other test does; in one
// test, in a row they passed the duration gate, side by side they passed each file's deadline.
macro_rules! selfhost_files {
    ($($name:ident => $file:literal),* $(,)?) => {
        $(
            #[test]
            fn $name() {
                selfhost_file_passes($file);
            }
        )*
        /// Every file the tests above run.
        const SELFHOST_FILES: &[&str] = &[$($file),*];
    };
}

selfhost_files! {
    the_selfhost_api_diff_tests_pass => "api_diff_test.loft",
    the_selfhost_api_surface_tests_pass => "api_surface_test.loft",
    the_selfhost_api_tests_pass => "api_test.loft",
    the_selfhost_auto_install_tests_pass => "auto_install_test.loft",
    the_selfhost_backslash_path_tests_pass => "backslash_path_test.loft",
    the_selfhost_bodies_tests_pass => "bodies.loft",
    the_selfhost_build_times_tests_pass => "build_times_test.loft",
    the_selfhost_call_groups_tests_pass => "call_groups_test.loft",
    the_selfhost_cache_gc_tests_pass => "cache_gc_test.loft",
    the_selfhost_cgen_split_tests_pass => "cgen_split_test.loft",
    the_selfhost_cgen_tail_tests_pass => "cgen_tail_test.loft",
    the_selfhost_cgen_tidy_tests_pass => "cgen_tidy_test.loft",
    the_selfhost_cgen_tls_tests_pass => "cgen_tls_test.loft",
    the_selfhost_cgen_units_directives_tests_pass => "cgen_units_directives_test.loft",
    the_selfhost_cgen_units_tests_pass => "cgen_units_test.loft",
    the_selfhost_cgen_wide_ledger_tests_pass => "cgen_wide_ledger_test.loft",
    the_selfhost_compat_tests_pass => "compat_test.loft",
    the_selfhost_components_tests_pass => "components_test.loft",
    the_selfhost_debug_channel_tests_pass => "debug_channel_test.loft",
    the_selfhost_debug_log_tests_pass => "debug_log_test.loft",
    the_selfhost_debug_reverse_tests_pass => "debug_reverse_test.loft",
    the_selfhost_debug_wire_tests_pass => "debug_wire_test.loft",
    the_selfhost_develop_tests_pass => "develop_test.loft",
    the_selfhost_diagnostics_text_tests_pass => "diagnostics_text_test.loft",
    the_selfhost_fill_tests_pass => "fill_test.loft",
    the_selfhost_fmt_tests_pass => "fmt_test.loft",
    the_selfhost_fold_tests_pass => "fold_test.loft",
    the_selfhost_frame_tests_pass => "frame_test.loft",
    the_selfhost_frame_step_tests_pass => "frame_step_test.loft",
    the_selfhost_governing_lock_tests_pass => "governing_lock_test.loft",
    the_selfhost_host_call_tests_pass => "host_call_test.loft",
    the_selfhost_host_library_tests_pass => "host_library_test.loft",
    the_selfhost_host_format_tests_pass => "host_format_test.loft",
    the_selfhost_integrity_tests_pass => "integrity_test.loft",
    the_selfhost_key_names_tests_pass => "key_names_test.loft",
    the_selfhost_kept_file_tests_pass => "kept_file_test.loft",
    the_selfhost_lang_construct_tests_pass => "lang_construct_test.loft",
    the_selfhost_lang_server_tests_pass => "lang_server_test.loft",
    the_selfhost_layout_change_tests_pass => "layout_change_test.loft",
    the_selfhost_layout_tests_pass => "layout_test.loft",
    the_selfhost_lazy_source_tests_pass => "lazy_source_test.loft",
    the_selfhost_library_origin_tests_pass => "library_origin_test.loft",
    the_selfhost_library_programs_tests_pass => "library_programs_test.loft",
    the_selfhost_library_programs_built_tests_pass => "library_programs_built_test.loft",
    the_selfhost_library_programs_built_2_tests_pass => "library_programs_built_2_test.loft",
    the_selfhost_library_programs_built_3_tests_pass => "library_programs_built_3_test.loft",
    the_selfhost_library_programs_built_4_tests_pass => "library_programs_built_4_test.loft",
    the_selfhost_library_refusals_tests_pass => "library_refusals_test.loft",
    the_selfhost_library_runs_tests_pass => "library_runs_test.loft",
    the_selfhost_library_own_editor_tests_pass => "library_own_editor_test.loft",
    the_selfhost_library_own_map_tests_pass => "library_own_map_test.loft",
    the_selfhost_library_own_mesh_tests_pass => "library_own_mesh_test.loft",
    the_selfhost_library_own_times_tests_pass => "library_own_times_test.loft",
    the_selfhost_library_image_tests_pass => "library_image_test.loft",
    the_selfhost_lifetime_report_tests_pass => "lifetime_report_test.loft",
    the_selfhost_live_reload_tests_pass => "live_reload_test.loft",
    the_selfhost_load_tests_pass => "load_test.loft",
    the_selfhost_loft_version_tests_pass => "loft_version_test.loft",
    the_selfhost_lower_tests_pass => "lower_test.loft",
    the_selfhost_maintain_tests_pass => "maintain_test.loft",
    the_selfhost_manifest_judge_tests_pass => "manifest_judge_test.loft",
    the_selfhost_manifest_read_tests_pass => "manifest_read_test.loft",
    the_selfhost_free_order_tests_pass => "free_order_test.loft",
    the_selfhost_sandbox_policy_tests_pass => "sandbox_policy_test.loft",
    the_selfhost_slot_check_tests_pass => "slot_check_test.loft",
    the_selfhost_exit_tests_pass => "exit_test.loft",
    the_selfhost_release_order_tests_pass => "release_order_test.loft",
    the_selfhost_cgen_reltable_tests_pass => "cgen_reltable_test.loft",
    the_selfhost_fix_choice_tests_pass => "fix_choice_test.loft",
    the_selfhost_type_shape_tests_pass => "type_shape_test.loft",
    the_selfhost_test_target_tests_pass => "test_target_test.loft",
    the_selfhost_kept_build_tests_pass => "kept_build_test.loft",
    the_selfhost_doc_tests_pass => "doc_test.loft",
    the_selfhost_site_tests_pass => "site_test.loft",
    the_selfhost_keygen_tests_pass => "keygen_test.loft",
    the_selfhost_build_plan_tests_pass => "build_plan_test.loft",
    the_selfhost_debug_tests_pass => "debug_test.loft",
    the_selfhost_profile_tests_pass => "profile_test.loft",
    the_selfhost_profile_inproc_tests_pass => "profile_inproc_test.loft",
    the_selfhost_width64_tests_pass => "width64_test.loft",
    the_selfhost_esp_tests_pass => "esp_test.loft",
    the_selfhost_android_tests_pass => "android_test.loft",
    the_selfhost_repl_tests_pass => "repl_test.loft",
    the_selfhost_repository_tests_pass => "repository_test.loft",
    the_selfhost_documents_tests_pass => "documents_test.loft",
    the_selfhost_scripts_tests_pass => "scripts_test.loft",
    the_selfhost_registers_tests_pass => "registers_test.loft",
    the_selfhost_pages_tests_pass => "pages_test.loft",
    the_selfhost_private_cache_tests_pass => "private_cache_test.loft",
    the_selfhost_private_folder_tests_pass => "private_folder_test.loft",
    the_selfhost_catalogue_tests_pass => "catalogue_test.loft",
    the_selfhost_overview_tests_pass => "overview_test.loft",
    the_selfhost_env_key_tests_pass => "env_key_test.loft",
    the_selfhost_replaced_loft_tests_pass => "replaced_loft_test.loft",
    the_selfhost_served_games_tests_pass => "served_games_test.loft",
    the_selfhost_kernel_client_tests_pass => "kernel_client_test.loft",
    the_selfhost_serve_apply_tests_pass => "serve_apply_test.loft",
    the_selfhost_server_component_tests_pass => "server_component_test.loft",
    the_selfhost_crossed_tests_pass => "crossed_test.loft",
    the_selfhost_https_tests_pass => "https_test.loft",
    the_selfhost_https_images_tests_pass => "https_images_test.loft",
    the_selfhost_https_pages_tests_pass => "https_pages_test.loft",
    the_selfhost_https_waits_tests_pass => "https_waits_test.loft",
    the_selfhost_prompt_line_tests_pass => "prompt_line_test.loft",
    the_selfhost_html_tests_pass => "html_test.loft",
    the_selfhost_optional_library_tests_pass => "optional_library_test.loft",
    the_selfhost_started_program_tests_pass => "started_program_test.loft",
    the_selfhost_scope_check_tests_pass => "scope_check_test.loft",
    the_selfhost_store_records_tests_pass => "store_records_test.loft",
    the_selfhost_migrate_long_tests_pass => "migrate_long_test.loft",
    the_selfhost_measured_child_tests_pass => "measured_child_test.loft",
    the_selfhost_isolated_stair_tests_pass => "isolated_stair_test.loft",
    the_selfhost_numbers_apart_tests_pass => "numbers_apart_test.loft",
    the_selfhost_served_programs_tests_pass => "served_programs_test.loft",
    the_selfhost_kernel_swap_tests_pass => "kernel_swap_test.loft",
    the_selfhost_ssh_client_tests_pass => "ssh_client_test.loft",
    the_selfhost_unwritable_place_tests_pass => "unwritable_place_test.loft",
    the_selfhost_stdlib_c_forms_tests_pass => "stdlib_c_forms_test.loft",
    the_selfhost_narrow_tests_pass => "narrow_test.loft",
    the_selfhost_new_tests_pass => "new_test.loft",
    the_selfhost_op_names_tests_pass => "op_names_test.loft",
    the_selfhost_out_libraries_tests_pass => "out_libraries_test.loft",
    the_selfhost_page_handles_tests_pass => "page_handles_test.loft",
    the_selfhost_production_tests_pass => "production_test.loft",
    the_selfhost_program_end_tests_pass => "program_end_test.loft",
    the_selfhost_package_tests_pass => "package_test.loft",
    the_selfhost_publish_tests_pass => "publish_test.loft",
    the_selfhost_registry_cache_tests_pass => "registry_cache_test.loft",
    the_selfhost_registry_cmd_tests_pass => "registry_cmd_test.loft",
    the_selfhost_registry_list_tests_pass => "registry_list_test.loft",
    the_selfhost_release_tests_pass => "release_test.loft",
    the_selfhost_run_tests_pass => "run_test.loft",
    the_selfhost_run_stores_tests_pass => "run_stores_test.loft",
    the_selfhost_sandbox_check_tests_pass => "sandbox_check_test.loft",
    the_selfhost_script_tests_pass => "script_test.loft",
    the_selfhost_search_tests_pass => "search_test.loft",
    the_selfhost_serve_tests_pass => "serve_test.loft",
    the_selfhost_shim_tests_pass => "shim_test.loft",
    the_selfhost_source_files_tests_pass => "source_files_test.loft",
    the_selfhost_source_name_tests_pass => "source_name_test.loft",
    the_selfhost_trigger_map_tests_pass => "trigger_map_test.loft",
    the_selfhost_triggers_tests_pass => "triggers_test.loft",
    the_selfhost_type_deps_tests_pass => "type_deps_test.loft",
    the_selfhost_types_tests_pass => "types_test.loft",
    the_selfhost_verify_self_tests_pass => "verify_self_test.loft",
    the_selfhost_yank_tests_pass => "yank_test.loft",
    the_selfhost_c_args_tests_pass => "c_args_test.loft",
    the_selfhost_c_refusal_tests_pass => "c_refusal_test.loft",
    the_selfhost_file_name_tests_pass => "file_name_test.loft",
    the_selfhost_file_uri_tests_pass => "file_uri_test.loft",
    the_selfhost_leak_report_tests_pass => "leak_report_test.loft",
    the_selfhost_loft_root_tests_pass => "loft_root_test.loft",
    the_selfhost_page_cap_tests_pass => "page_cap_test.loft",
    the_selfhost_placed_library_tests_pass => "placed_library_test.loft",
    the_selfhost_per_file_state_tests_pass => "per_file_state_test.loft",
    the_selfhost_self_update_tests_pass => "self_update_test.loft",
    the_selfhost_type_names_tests_pass => "type_names_test.loft",
    the_selfhost_use_tree_tests_pass => "use_tree_test.loft",
    the_selfhost_warm_run_tests_pass => "warm_run_test.loft",
    the_selfhost_windows_hazards_tests_pass => "windows_hazards_test.loft",
    the_selfhost_written_c_tests_pass => "written_c_test.loft",
    the_selfhost_places_tests_pass => "places_test.loft",
    the_selfhost_help_tests_pass => "help_test.loft",
    the_selfhost_cli_outcomes_tests_pass => "cli_outcomes_test.loft",
    the_selfhost_compact_load_tests_pass => "compact_load_test.loft",
    the_selfhost_kept_image_tests_pass => "kept_image_test.loft",
    the_selfhost_host_paths_tests_pass => "host_paths_test.loft",
    the_selfhost_host_input_tests_pass => "host_input_test.loft",
    the_selfhost_image_sound_tests_pass => "image_sound_test.loft",
    the_selfhost_image_types_tests_pass => "image_types_test.loft",
    the_selfhost_odd_files_tests_pass => "odd_files_test.loft",
    the_selfhost_trace_switches_tests_pass => "trace_switches_test.loft",
    the_selfhost_bash_tests_pass => "bash_test.loft",
    the_selfhost_own_code_advice_tests_pass => "own_code_advice_test.loft",
    the_selfhost_base_names_tests_pass => "base_names_test.loft",
    the_selfhost_store_free_ops_tests_pass => "store_free_ops_test.loft",
    the_selfhost_lazy_facts_tests_pass => "lazy_facts_test.loft",
    the_selfhost_crash_report_tests_pass => "crash_report_test.loft",
    the_selfhost_exposed_write_tests_pass => "exposed_write_test.loft",
    the_selfhost_store_trace_tests_pass => "store_trace_test.loft",
    the_selfhost_soft_halt_tests_pass => "soft_halt_test.loft",
    the_selfhost_store_guard_tests_pass => "store_guard_test.loft",
    the_selfhost_introspect_tests_pass => "introspect_test.loft",
    the_selfhost_line_marks_tests_pass => "line_marks_test.loft",
    the_selfhost_git_tests_pass => "git_test.loft",
    the_selfhost_collection_model_tests_pass => "collection_model_test.loft",
    the_selfhost_swap_tests_pass => "swap_test.loft",
    the_selfhost_images_tests_pass => "images_test.loft",
    the_selfhost_images_more_tests_pass => "images_more_test.loft",
    the_selfhost_image_refusals_tests_pass => "image_refusals_test.loft",
    the_selfhost_image_content_tests_pass => "image_content_test.loft",
    the_selfhost_image_kinds_tests_pass => "image_kinds_test.loft",
    the_selfhost_image_loss_tests_pass => "image_loss_test.loft",
    the_selfhost_image_reload_tests_pass => "image_reload_test.loft",
    the_selfhost_image_reads_tests_pass => "image_reads_test.loft",
    the_selfhost_image_order_tests_pass => "image_order_test.loft",
    the_selfhost_image_layouts_tests_pass => "image_layouts_test.loft",
    the_selfhost_hidden_alias_tests_pass => "hidden_alias_test.loft",
    the_selfhost_said_tests_pass => "said_test.loft",
    the_selfhost_said_expressions_tests_pass => "said_expressions_test.loft",
    the_selfhost_said_expressions_more_tests_pass => "said_expressions_more_test.loft",
    the_selfhost_said_two_wordings_tests_pass => "said_two_wordings_test.loft",
    the_selfhost_said_json_reading_tests_pass => "said_json_reading_test.loft",
    the_selfhost_said_json_reading_more_tests_pass => "said_json_reading_more_test.loft",
    the_selfhost_said_json_values_tests_pass => "said_json_values_test.loft",
    the_selfhost_said_parse_more_tests_pass => "said_parse_more_test.loft",
    the_selfhost_said_issues_tests_pass => "said_issues_test.loft",
    the_selfhost_said_drop_gate_tests_pass => "said_drop_gate_test.loft",
    the_selfhost_said_drop_gate_more_tests_pass => "said_drop_gate_more_test.loft",
    the_selfhost_said_lifetimes_tests_pass => "said_lifetimes_test.loft",
    the_selfhost_said_leaks_tests_pass => "said_leaks_test.loft",
    the_selfhost_said_lints_tests_pass => "said_lints_test.loft",
    the_selfhost_said_nulls_tests_pass => "said_nulls_test.loft",
    the_selfhost_said_halts_tests_pass => "said_halts_test.loft",
    the_selfhost_value_stores_tests_pass => "value_stores_test.loft",
    the_selfhost_lowered_tuples_tests_pass => "lowered_tuples_test.loft",
    the_selfhost_as_given_tests_pass => "as_given_test.loft",
    the_selfhost_stopped_tree_tests_pass => "stopped_tree_test.loft",
    the_selfhost_said_runtime_errors_tests_pass => "said_runtime_errors_test.loft",
    the_selfhost_said_null_arguments_tests_pass => "said_null_arguments_test.loft",
    the_selfhost_said_nullflow_tests_pass => "said_nullflow_test.loft",
    the_selfhost_said_matches_tests_pass => "said_matches_test.loft",
    the_selfhost_said_heap_sound_tests_pass => "said_heap_sound_test.loft",
    the_selfhost_said_heap_sound_more_tests_pass => "said_heap_sound_more_test.loft",
    the_selfhost_said_copy_lease_tests_pass => "said_copy_lease_test.loft",
    the_selfhost_said_copy_lease_more_tests_pass => "said_copy_lease_more_test.loft",
    the_selfhost_said_drop_gate_third_tests_pass => "said_drop_gate_third_test.loft",
    the_selfhost_said_drop_gate_last_tests_pass => "said_drop_gate_last_test.loft",
    the_selfhost_small_programs_tests_pass => "small_programs_test.loft",
    the_selfhost_kernel_serves_tests_pass => "kernel_serves_test.loft",
    the_selfhost_page_kernel_tests_pass => "page_kernel_test.loft",
    the_selfhost_processes_tests_pass => "processes_test.loft",
    the_selfhost_script_twins_tests_pass => "script_twins_test.loft",
    the_selfhost_script_twins_more_tests_pass => "script_twins_more_test.loft",
    the_selfhost_stopped_programs_tests_pass => "stopped_programs_test.loft",
    the_selfhost_release_forms_tests_pass => "release_forms_test.loft",
    the_selfhost_placed_forms_tests_pass => "placed_forms_test.loft",
    the_selfhost_store_exchange_tests_pass => "store_exchange_test.loft",
    the_selfhost_store_rebind_tests_pass => "store_rebind_test.loft",
    the_selfhost_counted_notices_tests_pass => "counted_notices_test.loft",
    the_selfhost_scripts_every_way_tests_pass => "scripts_every_way_test.loft",
    the_selfhost_rule_places_tests_pass => "rule_places_test.loft",
    the_selfhost_fmt_layout_tests_pass => "fmt_layout_test.loft",
    the_selfhost_pipes_tests_pass => "pipes_test.loft",
    the_selfhost_said_issues_more_tests_pass => "said_issues_more_test.loft",
    the_selfhost_said_json_tests_pass => "said_json_test.loft",
    the_selfhost_said_parse_tests_pass => "said_parse_test.loft",
    the_selfhost_every_source_tests_pass => "every_source_test.loft",
    the_selfhost_program_end_words_tests_pass => "program_end_words_test.loft",
    the_selfhost_cert_store_tests_pass => "cert_store_test.loft",
    the_selfhost_header_sweep_tests_pass => "header_sweep_test.loft",
    the_selfhost_no_compiler_tests_pass => "no_compiler_test.loft",
    the_selfhost_test_report_tests_pass => "test_report_test.loft",
    the_selfhost_wrong_programs_tests_pass => "wrong_programs_test.loft",
    the_selfhost_scratch_tests_pass => "scratch_test.loft",
    the_selfhost_paged_computed_default_tests_pass => "paged_computed_default_test.loft",
    the_selfhost_store_compact_load_tests_pass => "store_compact_load_test.loft",
    the_selfhost_upgrade_notice_tests_pass => "upgrade_notice_test.loft",
    the_selfhost_source_parsed_once_tests_pass => "source_parsed_once_test.loft",
}

/// Files the port check (`selfhost/bench/lil_check.py`) runs, on both halves, and this run does not.
/// Four run the loft-written compiler itself (`selfhost/bench/lil_loft.py`), whose three programs
/// take tens of minutes to build.  The `called` files, `pages_run_test` and `slot_matrix_test` run
/// hundreds of programs, longer than the bound of one test on a debug build; the Rust tests they
/// are the loft twin of stand in this run.
const PORT_CHECK_FILES: &[&str] = &[
    "abstract_alias_test.loft",
    "called_test.loft",
    "called_c_test.loft",
    "called_c_forms_test.loft",
    "called_compiled_test.loft",
    "called_again_test.loft",
    "called_bound_test.loft",
    "called_placed_test.loft",
    "called_ends_test.loft",
    "called_stops_test.loft",
    "called_whole_test.loft",
    "called_emitted_test.loft",
    "called_emitted_second_test.loft",
    "called_emitted_third_test.loft",
    "called_emitted_fourth_test.loft",
    "called_lowered_test.loft",
    "called_buffers_test.loft",
    "called_disturb_test.loft",
    "called_guards_test.loft",
    "called_built_test.loft",
    "called_carried_test.loft",
    "oracle_corpus_test.loft",
    "poisoned_claim_test.loft",
    "called_shapes_test.loft",
    "called_trees_test.loft",
    "called_states_test.loft",
    "called_switches_test.loft",
    "called_traces_test.loft",
    "called_uses_test.loft",
    "called_reach_test.loft",
    "called_kept_test.loft",
    "number_taken_test.loft",
    "pooled_buffer_test.loft",
    "called_generators_test.loft",
    "called_layouts_test.loft",
    "called_libraries_test.loft",
    "called_listings_test.loft",
    "called_pages_test.loft",
    "called_programs_test.loft",
    "called_values_test.loft",
    "called_held_test.loft",
    "called_answers_test.loft",
    "called_parsed_once_test.loft",
    "called_prompt_test.loft",
    "env_switches_test.loft",
    "pages_run_test.loft",
    "placement_test.loft",
    "slot_matrix_test.loft",
    "superseded_lib_test.loft",
];

/// A test file added to `selfhost/tests/` runs only once it has its test above, or is one the port
/// check runs.
#[test]
fn every_selfhost_test_file_has_its_test() {
    let mut files: Vec<String> = fa::read_dir(root().join("selfhost/tests"))
        .expect("selfhost/tests")
        .into_iter()
        .map(|entry| entry.os_spelling())
        .filter(|f| fa::extension(f).as_deref() == Some("loft"))
        .filter_map(fa::file_name)
        .collect();
    files.sort();
    let mut listed: Vec<String> = SELFHOST_FILES
        .iter()
        .chain(PORT_CHECK_FILES)
        .map(|f| (*f).to_string())
        .collect();
    listed.sort();
    assert_eq!(
        files, listed,
        "selfhost/tests and the lists in tests/selfhost.rs differ"
    );
    // The port check names the programs it leaves out in `SLOW_PROGRAMS`.
    let check = fa::read_to_string(root().join("selfhost/bench/lil_check.py")).expect("lil_check");
    let slow = check
        .split_once("SLOW_PROGRAMS = {")
        .and_then(|(_, rest)| rest.split_once("\n}"))
        .expect("SLOW_PROGRAMS in lil_check.py")
        .0;
    for file in PORT_CHECK_FILES {
        assert!(
            !slow.contains(file),
            "{file} runs nowhere: the port check leaves it out"
        );
    }
}

/// The `--lib` directories of a file's `// @ARGS:` lines, the ones `lil_check.py` reads too.
fn module_dirs(source: &str) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for line in source.lines() {
        let Some(args) = line.trim().strip_prefix("// @ARGS:") else {
            continue;
        };
        let mut words = args.split_whitespace();
        while let Some(word) = words.next() {
            if word == "--lib" {
                dirs.push(root().join(words.next().expect("a directory after --lib")));
            }
        }
    }
    dirs
}

/// One file of the selfhost package's tests, on images this harness emits: S0.3's loader (a
/// program with `fn twice` and `fn main`, and a file that is no image) and every kernel of
/// `selfhost/kernels/`.
fn selfhost_file_passes(file: &str) {
    let source =
        fa::read_to_string(root().join("selfhost/tests").join(file)).expect("the test file");
    // A file that names the directories of the modules it tests compiles those alone, not the
    // package.  The C shim of `crt` is most of the package's first compile, though, and longer than the
    // bound on a cold Windows runner, so a file that uses it waits for the shared build as well.
    let module_dirs = module_dirs(&source);
    if module_dirs.is_empty() || source.lines().any(|l| l.trim() == "use crt;") {
        warm_libraries();
    }
    if source.contains("\"--native\"")
        || ["use images;", "use changed_images::", "use served;"]
            .iter()
            .any(|u| source.contains(u))
    {
        warm_runtime();
    }
    let tmp = std::env::temp_dir().join(format!("loft_selfhost_{}_{file}", std::process::id()));
    let _ = fa::remove_dir_all(&tmp);
    fa::create_dir_all(&tmp).expect("scratch");
    let program = tmp.join("prog.loft");
    fa::write(
        &program,
        "fn twice(n: integer) -> integer { n * 2 }\nfn main() { println(\"{twice(21)}\"); }\n",
    )
    .expect("program");
    let image = tmp.join("prog.store");
    let not_an_image = tmp.join("not.store");
    fa::write(&not_an_image, b"not a store").expect("not an image");

    let emitted = loft::platform::process::harness_command(loft())
        .arg("--emit-image")
        .arg(&image)
        .arg(&program)
        .env("LOFT_NO_CACHE", "1")
        .output()
        .expect("run loft --emit-image");
    assert!(
        emitted.status.success(),
        "emit-image: {}",
        String::from_utf8_lossy(&emitted.stderr)
    );

    // The kernel images, only for a file that reads them: emitting them is most of the cost.
    let kernels = if source.contains("LOFT_SELFHOST_KERNELS") {
        kernel_images()
    } else {
        tmp.join("no-kernels")
    };

    let tested = loft::platform::process::harness_command(loft())
        .arg("test")
        .args(std::env::var("LOFT_SELFHOST_BACKEND").ok())
        .args(
            module_dirs
                .iter()
                .flat_map(|dir| [PathBuf::from("--lib"), dir.clone()]),
        )
        .arg(format!("tests/{file}"))
        .current_dir(root().join("selfhost"))
        .env("LOFT_SELFHOST_IMAGE", &image)
        .env("LOFT_SELFHOST_KERNELS", &kernels)
        .env("LOFT_SELFHOST_NOT_AN_IMAGE", &not_an_image)
        .env("LOFT_SELFHOST_LOFT", loft())
        .env("LOFT_TIMEOUT", "120")
        .output()
        .expect("run loft test");
    let _ = fa::remove_dir_all(&tmp);
    let out = String::from_utf8_lossy(&tested.stdout);
    let err = String::from_utf8_lossy(&tested.stderr);
    // The run's own result line: a tested command may print `FAILED` where it should.
    assert!(
        tested.status.success() && out.contains("test result: ok. "),
        "selfhost tests/{file}:\n{out}\n{err}"
    );
}

/// One kernel's artefacts in `kernels`: its image, the Rust compiler's bytecode, the Rust
/// interpreter's frame, and the C generator's type table and default images.
/// The `loft` binary's identity, for keying what it builds: its path, length and time.
fn binary_key(h: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    let bin = loft();
    bin.hash(h);
    fa::metadata(&bin).map(|m| m.len()).ok().hash(h);
    fa::modified(&bin).ok().hash(h);
}

/// `dir`, built by `build` once for every test of this file that asks: a cross-process lock lets
/// one test build it while the others wait, and a `READY` mark says it is whole.
fn built_once(dir: PathBuf, build: impl FnOnce(&std::path::Path)) -> PathBuf {
    let lock = fa::open_with(
        fa::with_extension(&dir, "lock"),
        std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false),
    )
    .expect("a shared directory's lock");
    lock.lock().expect("take a shared directory's lock");
    if !fa::exists(dir.join("READY")) {
        let _ = fa::remove_dir_all(&dir);
        fa::create_dir_all(&dir).expect("a shared directory");
        build(&dir);
        fa::write(dir.join("READY"), b"").expect("a shared directory's mark");
    }
    let _ = lock.unlock();
    dir
}

/// The C runtime and the standard library's unit, compiled once before any test's `loft test`
/// starts its bound.  A program compiled with `--native` links a runtime that every program like it
/// shares, so the test that ran first paid for all.  The runtime is built apart for a program with no
/// store image, for one that has, and for one that binds a collection to a file (`c_driver::unit_cache`).
fn warm_runtime() {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    binary_key(&mut h);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("selfhost-runtime-{:016x}", h.finish()));
    built_once(dir, |dir| {
        let plain = dir.join("plain.loft");
        fa::write(&plain, "fn main() { println(\"warm\"); }\n").expect("the warm-up program");
        let scripts = root().join("tests/scripts");
        for program in [
            plain,
            scripts.join("store_load_smoke.loft"),
            scripts.join("129-lazy-bind.loft"),
        ] {
            // A mode no program knows: it is compiled, and writes nothing.
            let run = loft::platform::process::harness_command(loft())
                .args(["--no-warnings", "--native"])
                .arg(&program)
                .env("LOFT_PERSIST_TEST_PATH", dir.join("none.store"))
                .env("LOFT_PERSIST_TEST_MODE", "none")
                .env("LOFT_LAZY_MODE", "none")
                .output()
                .expect("run loft --native");
            assert!(
                run.status.success(),
                "{}: {}",
                program.display(),
                String::from_utf8_lossy(&run.stderr)
            );
        }
    });
}

/// The libraries the selfhost tests use, compiled once before any test's `loft test` starts its
/// 120 s bound.  The first compile after a new `loft` binary pays for what later runs reuse (the
/// package's native shim, the caches keyed by the binary): about 18 s here, several times that on
/// a slower runner, and paid inside whichever test came first, or waited for inside the others.
fn warm_libraries() {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    binary_key(&mut h);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("selfhost-warm-{:016x}", h.finish()));
    built_once(dir, |dir| {
        let warm = dir.join("warm.loft");
        fa::write(
            &warm,
            "use loft_ir;\nuse loft_opt;\nuse loft_bgen;\nuse loft_vm;\nuse loft_cgen;\nuse crt;\n\nfn main() {}\n",
        )
        .expect("the warm-up program");
        let checked = loft::platform::process::harness_command(loft())
            .arg("--lib")
            .arg(root().join("lib"))
            .arg("--lib")
            .arg(root().join("selfhost"))
            .arg("--check")
            .arg(&warm)
            .current_dir(root().join("selfhost"))
            .output()
            .expect("run loft --check");
        assert!(
            checked.status.success(),
            "the selfhost libraries: {}",
            String::from_utf8_lossy(&checked.stderr)
        );
    });
}

/// The images of every kernel of `selfhost/kernels/` (`emit_kernel`), emitted once for all the
/// tests of this file that read them (`built_once`), in a directory keyed by the `loft` binary
/// and by the sources an image is made from (the kernels and the standard library).  Each test
/// emitting its own set ran the same 35 kernels five ways ten times over, side by side, which
/// is what put the slower files past their deadline on a four-core runner.
fn kernel_images() -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    binary_key(&mut h);
    for dir in ["selfhost/kernels", "default"] {
        let mut files: Vec<PathBuf> = fa::read_dir(root().join(dir))
            .expect(dir)
            .into_iter()
            .map(|entry| entry.os_spelling())
            .filter(|f| fa::extension(f).as_deref() == Some("loft"))
            .collect();
        files.sort();
        for f in files {
            f.hash(&mut h);
            fa::read(&f).ok().hash(&mut h);
        }
    }
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("selfhost-kernels-{:016x}", h.finish()));
    built_once(dir, |dir| {
        // Only the kernels: a run beside them leaves a `.loft/` cache directory there.
        let sources: Vec<(PathBuf, String)> = fa::read_dir(root().join("selfhost/kernels"))
            .expect("selfhost/kernels")
            .into_iter()
            .map(|entry| entry.os_spelling())
            .filter(|source| fa::extension(source).as_deref() == Some("loft"))
            .filter_map(|source| fa::file_stem(&source).map(|stem| (source, stem)))
            .collect();
        // Five `loft` runs a kernel, each independent of every other kernel's: side by side.
        let next = std::sync::atomic::AtomicUsize::new(0);
        let workers = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 8));
        std::thread::scope(|s| {
            for _ in 0..workers {
                s.spawn(|| {
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some((source, stem)) = sources.get(i) else {
                            break;
                        };
                        emit_kernel(source, stem, dir);
                    }
                });
            }
        });
    })
}

fn emit_kernel(source: &std::path::Path, stem: &str, kernels: &std::path::Path) {
    let emitted = loft::platform::process::harness_command(loft())
        .arg("--emit-image")
        .arg(kernels.join(format!("{stem}.store")))
        .arg(source)
        .env("LOFT_NO_CACHE", "1")
        .output()
        .expect("run loft --emit-image");
    assert!(
        emitted.status.success(),
        "emit-image {stem}: {}",
        String::from_utf8_lossy(&emitted.stderr)
    );
    // The Rust compiler's bytecode for the same program, which the generated operator table
    // runs (`selfhost/tests/fill.loft`, @PLN91 1b-fill-port.md).
    let run_image = loft::platform::process::harness_command(loft())
        .arg("--emit-run-image")
        .arg(kernels.join(format!("{stem}.run")))
        .arg(source)
        .env("LOFT_NO_CACHE", "1")
        .output()
        .expect("run loft --emit-run-image");
    assert!(
        run_image.status.success(),
        "emit-run-image {stem}: {}",
        String::from_utf8_lossy(&run_image.stderr)
    );
    // The Rust interpreter's frame for the same program — every variable's slot as the
    // compiler laid it out: the oracle `selfhost/tests/frame.loft` compares with (@PLN91
    // F-1 probe PF1).
    let slots = loft::platform::process::harness_command(loft())
        .arg("introspect")
        .arg("--show-slots")
        .arg("--slots-out")
        .arg(kernels.join(format!("{stem}.slots")))
        .arg(source)
        .env("LOFT_NO_CACHE", "1")
        .output()
        .expect("run loft introspect");
    assert!(
        slots.status.success(),
        "introspect {stem}: {}",
        String::from_utf8_lossy(&slots.stderr)
    );
    // The C generator's type table for the same program: the oracle the loft-derived
    // table is compared with (@PLN91 S3, `selfhost/tests/types.loft`).
    // Kept beside the image: the units are also what the loft-written generator's passes
    // are checked on (`selfhost/tests/cgen_tidy.loft`).
    let c = kernels.join(format!("{stem}.c"));
    // `LOFT_NO_COMPLETE_WRITE` (values unchanged, (R-Switch)) makes the C generator fill
    // every appended record from its default image, so each element type's image is
    // there for P6 to compare.
    let emitted_c = loft::platform::process::harness_command(loft())
        .arg("--emit-c")
        .arg(&c)
        .arg(source)
        .env("LOFT_NO_CACHE", "1")
        .env("LOFT_NO_COMPLETE_WRITE", "1")
        .output()
        .expect("run loft --emit-c");
    assert!(
        emitted_c.status.success(),
        "emit-c {stem}: {}",
        String::from_utf8_lossy(&emitted_c.stderr)
    );
    // `<stem>.ctypes`, and the default images (P6) in `<stem>.cdflt`: what `OpNewRecord` fills an
    // element with.
    let tables = loft::platform::process::harness_command("python3")
        .arg(root().join("selfhost/bench/c_tables.py"))
        .arg(&c)
        .output()
        .expect("cannot run selfhost/bench/c_tables.py");
    assert!(
        tables.status.success(),
        "c_tables {stem}: {}",
        String::from_utf8_lossy(&tables.stderr)
    );
}

/// The loft C generator's table of which C runtime function implements a native
/// (`lib/loft_opt/src/cgen_natives.loft`) is written from the Rust generator's
/// (`src/c/mod.rs`) by `selfhost/bench/cgen_natives_gen.py`.  The table has one home, the
/// Rust one, so the loft copy is checked to follow it: a native the Rust side drops and the
/// copy keeps is C the loft generator writes and the Rust one no longer does.
#[test]
fn the_loft_c_generators_native_table_follows_the_rust_one() {
    let out = loft::platform::process::harness_command("python3")
        .args(["selfhost/bench/cgen_natives_gen.py", "--check"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("cannot run selfhost/bench/cgen_natives_gen.py");
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
