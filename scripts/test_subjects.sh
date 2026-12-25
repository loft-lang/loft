#!/usr/bin/env bash
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
#
# Which tests a run selects, and why.  Sourced by scripts/find_problems.sh.
#
# ── The shape of the curation, and the reason for it ────────────────────────
#
# Curated by EXCLUSION, not by inclusion.  An additive map ("you touched the
# parser, so run these four suites") keeps 4 binaries of 177 and drops 173 — and
# it demonstrably misses real regressions: an over-broad change to the parser's
# `null()` was caught by `binary_io_matrix`, which no additive map would ever have
# selected for a parser edit.  Curation by inclusion has to predict which suite
# will catch a bug, which is exactly the thing nobody can do in advance.
#
# Excluding instead makes the miss set small, named and reviewable.  The cost is
# concentrated enough that this is nearly free: EIGHT binaries of 177 (4.5%) hold
# 57% of the work, because each is slow AND has very few tests.  Dropping those
# eight runs 3733 of 3833 tests in 67s instead of 367s.
#
#   measured 2026-08-07: full 3833 tests / 367s;  curated 3733 tests / 67s (5.5x)
#
# So the only way the default misses something is one of the eight below — and
# CI's `Test (ubuntu-latest)` job runs the suite UNSHARDED and is a required
# check, so nothing reaches main without them.  Re-measure the split with:
#   cargo nextest run --release --status-level pass | <sum per binary>
# when these numbers look stale.

# ── The excluded heavy binaries ──────────────────────────────────────────────
# Each is slow-and-few: minutes of wall time for a handful of tests.  Kept OUT of
# the default and pulled back IN automatically when a change touches what they
# cover (see `subject_paths`).  `--full` always runs them.
HEAVY_BINARIES=(
  deliver_wasm         # 1011s /  17 tests — cross-target delivery matrix
  ir_schema_roundtrip  #  360s /   8 tests — IR codec over every tests/scripts file + the language suite
  exit_codes           #  210s /  26 tests — spawns a process per case
  codegen_emitter      #  187s /  21 tests — rustc per case
  multiplayer_v5       #  126s /   5 tests — networked, serialised
  engine_host_audience #   93s /   1 test  — one long host session
  html_wasm            #  114s /  20 tests — wasm-pack per case
  # measured 2026-11-11 under the full suite's contention (find_problems' slowest-binaries
  # block): the page builders beside html_wasm, each a wasm build of a whole page per test.
  html_embed           #  585s /   8 tests — a page with its declared pack, per case
  html_page_store      #  278s /   2 tests — a page reading a store from its filesystem
  html_asyncify        #  151s /   2 tests — an asyncified page run to completion
  html_fonts           #  140s /   6 tests — a page with its fonts, per case
  paged_browser        #  480s /   3 tests — a store paged into a real browser page
)

# ── Subjects: a name, and the binary-name PATTERNS it selects ───────────────
# Patterns, not lists.  A hand-written list is incomplete the day it is written
# and gets worse: the first draft of this file listed binaries by hand and left
# 91 of 177 unreachable.  `~` is nextest's substring match, so a subject is a
# RULE and a new binary joins the subject whose name it already matches.
#
# Subjects are a convenience for tight loops, NOT the safety mechanism — the
# default run is subtractive, so a gap here costs seconds, never coverage.  That
# is the whole reason it is safe to keep them approximate.
# Every test binary must match at least one pattern — `tests/doc_hygiene.rs::
# every_test_binary_matches_a_subject` asks `unmatched_binaries` below and goes red on
# a name it reports (@PLN159 phase H).  A binary no subject reaches never runs in the
# seconds-long loop (`--subject`, `--changed`) that exists to catch a regression while
# the edit is warm; it still runs in the curated and full sets, so this is a guard on
# the LOOP's reach, never on coverage.  Adding a binary: name it so an existing pattern
# picks it up, or add the pattern here in the same commit.
# `~stem` matches a binary whose name CONTAINS the stem; `=name` matches the whole
# name.  Read each subject's list once after editing a pattern
# (`--list-subjects` prints the counts; `subject_filter <name>` the names): a bare
# stem over-matches as easily as it under-matches — `~par` (for par_*/parallel)
# also took `group_apart_lint`, `~own` took `viewer_markd*own*`, and `~import`
# took the browser test `html_gl_imports`, which made `--subject packages` run a
# browser suite it never meant to.  The doc_hygiene guard below catches an UNMATCHED
# binary, never a wrongly matched one; only reading the list does.
pattern_matches() {
  local p="$1" b="$2"
  case "$p" in
    =*) [[ "$b" == "${p#=}" ]] ;;
    *)  [[ "$b" == *"${p#\~}"* ]] ;;
  esac
}

SUBJECT_NAMES='parser scopes codegen runtime store wasm packages lsp sql docs host winrules c headers testrun'

# Spelled as a case-function, not `declare -A`: macOS ships bash 3.2 as BOTH /bin/sh and
# /bin/bash, which has no associative arrays — the array form made every `--subject` run on a
# Mac die with `parser: unbound variable` while the same script worked on every Linux box.
# Same data, portable spelling.
subject_patterns() {
  case "$1" in
    (parser)    echo '=state_trace ~pars ~keyless_sorted ~expression ~error_messages ~suggestion ~strings ~spans ~tuple ~qq_null ~dn4 ~nullflow ~steer ~lint ~match ~const_ ~diagnostic ~main_signature ~plan25 ~pln25 ~nullable ~variant_field ~template ~fault_position ~pln14 ~in_place_literal ~format_append ~frontend ~slice_copy ~limits ~tail_call_caret ~later_call ~narrowing ~walk_order' ;;
    (scopes)    echo '~slot ~leak ~ownership ~use_analysis ~uaf ~frame_vars ~closure ~callarg ~alias ~borrow ~branch_join ~join_witness ~join_arm ~copy_advice ~double_move ~loop_binding ~own_ ~owns_ ~ref_param ~redundant_free ~returned_text ~value_struct ~text_buffer ~text_return ~early_text ~nullable_ret ~generic_discharged ~link_ ~callee_disturb ~buffer_is_place ~compact =lease_refuse =copy_lease =heap_sound =read_after_move ~byte_copy ~vec_copy ~repeat_run ~text_run ~rebind_own_buffer ~work_buffer =dump_determinism ~copy_view =bound_append =compile_is_bounded' ;;
    (codegen)   echo '~codegen ~leaf_inline ~ctor_literal ~fresh_text_hold ~text_set_header ~versioned_text_walk ~tested_text_borrow ~call_text_borrow ~forward_walk ~stream_fusion ~value_record_args ~counter_split ~null_select ~quiet_log ~same_read ~self_replace ~in_range ~discharge_into ~single_use ~range_end_header ~copy_fresh_dest ~inplace_callee_hoist ~fused_append ~scalar_hoist ~mint_hoist ~record_push ~move_append ~retbuf_adopt ~selfread_literal ~literal_hoist ~discharge_set ~literal_walk ~complete_write ~element_first ~view_header ~wrapper_op ~callee_inputs ~push_hoist ~next_counter ~leaf_chain ~lazy_buffer ~nested_in_place ~emission_audit ~native ~n2_ ~n3_ ~g2_ ~ir_ ~introspect ~slots ~entry_signature ~differential ~hoist ~vector_base ~loop_buffer ~push_fill ~lazy_split ~invariant_arith ~bounded_nest ~repeat_fill ~twin_base ~record_ptr ~loop_record ~lift_reuse ~vector_wrapper ~group_push ~range_arith ~guarded_chain ~release_pass ~e1_ ~n0_ ~behavior_golden ~compile_scaling ~windows ~append_in_place ~retbuf ~view_elision ~adopt_first_bind ~adopt_buffer_reuse ~answer_guards ~lift_adopt ~return_field ~fn_header ~one_of_several_args ~literal_exit_buffer ~place_result ~view_field ~field_mint ~iteration_base ~nested_field ~mint_window ~copy_in_place ~leaving_free ~enum_record ~push_window ~join_read ~bounded_sum ~text_borrow ~char_walk ~split_table ~table_handle ~prealloc_stride ~heap_discharge ~walk_accumulator ~record_window ~scalar_file_read ~compiled_stdlib ~prealloc_elide ~loop_layout ~start_step ~swap_rebind ~refill_buffer ~refill_text ~rebind_buffer ~pure_reuse ~apart_headers ~apart_param ~apart_at_calls ~file_hold ~apart_value ~apart_mint ~decode_view ~decode_structure ~field_append ~index_recptr ~stream_walk ~decline_census ~decline_reasons ~apart_records ~hand_over_rotate ~kept_header ~literal_host =trace_switches ~ranged_call_vars ~while_counter ~c_emit =width32' ;;
    (runtime)   echo '~wrap ~issues ~thread ~par_ ~parallel ~parity ~coroutine ~runtime ~dispatch ~code_base ~fast_table ~frame_headroom ~panic ~exit_codes ~crash ~error_path ~soft_halt ~log ~math ~format_width ~profiling ~sandbox ~script_mode ~self_append ~timeout ~json_corpus =json_ref_read ~test ~env_ ~fs_ ~frame_readers ~ledger' ;;
    (store)     echo '=keyed_same_name ~store ~database ~data_ ~paged ~lazy ~field_without ~layout ~watermark ~binary_io ~heap_free ~clear_release ~reset_capacity ~poison_claim ~value_record ~foreign_store ~locked_writes ~constant_writes ~dropped_writes ~prefill_image ~pooled_buffer ~keyed_fast ~siphash ~data_structures ~btree =concurrent_warm_start =vector_capacity' ;;
    (wasm)      echo '~wasm ~html ~deliver ~browser ~gl_ ~android' ;;
    (packages)  echo '~registry ~package =imports =pub_visibility ~api_ ~compat ~manifest ~extract ~resolution ~cache ~self_update ~install ~lib_ ~library ~module_name ~path_flag ~placement ~stdlib_target ~undeclared ~dep_ ~transitive =tls_trust =builder_trigger =selfhost =crt_bodies =loft_develop ~thirdparty' ;;
    (lsp)       echo '~lsp ~dap ~debugger ~repl' ;;
    (sql)       echo '~lazy_sql ~sql' ;;
    (docs)      echo '~compiled_stdlib ~doc ~features ~index_hygiene ~comment ~viewer ~check_line ~expectation ~function_coverage ~typst' ;;
    (host)      echo '~engine_host ~host_ ~multiplayer ~serve ~rpc ~mock ~audio ~crystal ~live_world =web_natives =server_natives =ssh_natives' ;;
    # @PLN184 Track W — the platform-sensitive set: `windows_rules` runs the file scripts under
    # the emulated Windows host itself; the rest are the file, directory and process families.
    (winrules)  echo '=windows_rules =fs_symlink =binary_io_matrix =scalar_file_read =lib_process =process_tree =windows_probe =sweep_ignored =sweep_scratch =path_inside' ;;
    # @PLN203 C8 — the C backend's own guards.  Its corpus reading is `scripts/c_sweep.py`
    # (`make c-sweep`), which no test binary runs.
    (c)         echo '=c_emit =c_alloc_order =store_diff =hosted_unit =hosted_coverage =c_split =per_file_build =per_file_layouts =bind_census =c_tail =c_https =c_runtime_edges =web_natives =server_natives =ssh_natives =crt_bodies' ;;
    # A used file placed from its header: the per-file build, and the image form a header is
    # written in with the list of fields it renumbers.
    (headers)   echo '=per_file_build =per_file_layouts =ir_schema_roundtrip' ;;
    # The binaries that run a program's tests (`loft test`, `--tests`): discovery, the
    # annotations, verdicts and exit codes, on both backends.
    (testrun)   echo '=wrap =native =testing =c_emit =test_base_equivalence =test_command_targets =test_discovery_rule =expectation_credit =exit_codes =dep_test_walk =diagnostic_reach =function_coverage =post_scope_lints_under_tests =native_ext =native_loader =ffi_c_library =own_package_resolution =path_dependency_resolution =registry_e2e =leak =ledger =log_config =store_memory_limit =timeout_breadcrumb =suggestions =profiling =windows_rules =no_main_test_runner' ;;
    (*)        return 1 ;;
  esac
}

# ── Which subjects a changed PATH belongs to ────────────────────────────────
# Used by `--changed` to add the subjects a diff's SOURCE files belong to, and by the default
# run to pull an excluded heavyweight back in.
#
# The map is deliberately PARTIAL, and the fallback is what makes partial safe: a `src/` path
# no row claims widens the whole run to the curated set rather than letting the diff's other
# paths narrow it.  Measured 2026-09-12 over the last 400 commits — 264 touch `src/*.rs`, and
# 84 of those (32%) are claimed end to end and get a targeted run; the other 68% take the
# honest fallback.  `src/main.rs` stays with everything: nearly every binary spawns the program
# it builds.  That is the whole trade: the rows cover the hot core (parser, scopes,
# codegen, runtime, store), and a file nobody has mapped costs breadth, never a false green.
#
# ⚠ An alternative naming a path that does not exist matches nothing and costs the subject
# silently — three had drifted when `changed_filter` was first wired to read this map
# (loft#1520): `^src/lsp/` (the source is `src/lsp.rs`, a FILE), `^src/deliver` (moved to
# `src/ffi_deliver.rs`) and `^lib/graphics/` (that library lives in its own repo).  The map
# read plausibly and claimed nothing.  `doc_hygiene::every_subject_claims_the_paths_it_names`
# pins one existing representative per subject, and asserts the file exists before matching —
# a cell pointed at a deleted path stops measuring the pattern instead of failing.
subject_paths() {
  case "$1" in
    (parser)   echo '^src/parser/|^src/lexer\.rs|^src/typedef\.rs|^src/variables/|^src/limits\.rs' ;;
    (scopes)   echo '^src/scopes\.rs|^src/scopes/|^src/store_records|^src/use_analysis\.rs|^src/ownership_cfg\.rs|^src/copy_manifest\.rs|^src/const_fn\.rs|^src/compact\.rs|^src/repeat_run\.rs|^src/byte_copy\.rs|^src/vec_copy\.rs|^src/text_run\.rs|^src/pure_reuse\.rs|^src/shared_call\.rs|^src/bound_append\.rs|^src/forward_result\.rs|^src/literal_append\.rs' ;;
    (codegen)  echo '^src/opt/|^src/compile\.rs|^src/value_record\.rs|^src/leaf_inline\.rs|^src/ctor_literal\.rs|^src/forward_walk\.rs|^src/same_read\.rs|^src/self_replace\.rs|^src/in_range\.rs|^src/single_use\.rs|^src/discharge_into\.rs|^src/state/codegen\.rs|^src/fill\.rs|^src/stack\.rs|^src/slot_alias\.rs' ;;
    (runtime)  echo '^src/state/|^src/parallel\.rs|^src/fill\.rs|^src/timeout\.rs|^src/native\.rs|^src/crash_report\.rs|^src/ledger\.rs' ;;
    (store)    echo '^src/store\.rs|^src/vector\.rs|^src/store_budget\.rs|^src/database/|^src/keys\.rs|^src/hash\.rs|^src/btree\.rs|^src/placement\.rs|^src/siphash\.rs|^src/paged_reader\.rs' ;;
    (wasm)     echo '^src/wasm|^src/html|^src/ffi_deliver\.rs' ;;
    (packages) echo '^src/manifest\.rs|^src/develop\.rs|^src/registry|^src/cache\.rs|^src/api_|^src/tls\.rs|^src/process_run\.rs|^lib/process/|^src/triggers\.rs|^src/libscan\.rs' ;;
    (lsp)      echo '^src/lsp\.rs|^src/lsp/|^src/bin/loft-lsp\.rs' ;;
    (sql)      echo '^src/database/sql_|^src/database/lazy\.rs' ;;
    (docs)     echo '^doc/|^default/.*\.loft$|\.md$' ;;
    (host)     echo '^src/engine_host\.rs|^src/host\.rs|^src/rpc\.rs|^src/serve\.rs|^src/c/components/|^src/c/loft_web\.h|^src/c/loft_server\.h' ;;
    (winrules) echo '^src/file_access/|^src/platform\.rs|^src/database/io\.rs|^src/database/loft_file\.rs|^src/state/io\.rs|^src/png_store\.rs' ;;
    (c)        echo '^src/c/|^src/c_driver\.rs|^scripts/c_sweep\.py|^src/headers\.rs' ;;
    (headers)  echo '^src/headers\.rs' ;;
    (testrun)  echo '^src/test_runner\.rs' ;;
    (*)        return 1 ;;
  esac
}

# The nextest filterset for the DEFAULT run: everything except the heavy binaries and the
# nightly-only tests.  The nightly clause is CI's own (`ci_test_filter.py nightly`): a test whose
# subject is the Rust writer lives in a `mod rust_writer` and runs on neither per-change gate.
curated_filter() {
  local parts=() b d
  for b in "${HEAVY_BINARIES[@]}"; do parts+=("binary($b)"); done
  local joined
  joined=$(IFS='+'; echo "${parts[*]}")
  d="${BASH_SOURCE[0]%/*}"
  [[ "$d" == "${BASH_SOURCE[0]}" ]] && d=.
  echo "not ( ${joined//+/ + } ) and $(python3 "$d/ci_test_filter.py" nightly)"
}

# Every test binary this repo actually has.
# Fork-free on purpose: the list is asked for inside loops, and a `basename` per test file is
# ~360 processes per call — cheap on Linux, and minutes under Git Bash on Windows, where one
# `changed_filter` spent ~7 min forking (`doc_hygiene::changed_selects_subjects_by_path` killed
# at 600 s, twice).  Parameter expansion answers the same names without a process.
all_binaries() {
  local d f
  d="${BASH_SOURCE[0]%/*}"
  [[ "$d" == "${BASH_SOURCE[0]}" ]] && d=.
  for f in "$d/../tests"/*.rs; do
    f="${f##*/}"
    echo "${f%.rs}"
  done
}

# The nextest filterset for one subject.
#
# Patterns are EXPANDED against the real binary list rather than handed to
# nextest as `binary(~pat)`.  Two reasons, and the first is not optional:
# nextest treats a pattern matching nothing as a filterset PARSE ERROR, so one
# stale pattern takes the whole selection down — and `~database` is exactly that,
# a lib module with no binary of its own.  Expanding also makes a selection
# auditable: `--subject store --dry-run` prints the binaries, not a rule.
subject_filter() {
  local name="$1" parts=() p b pats
  pats=$(subject_patterns "$name") || return 1
  local seen=" " bins
  bins=$(all_binaries)  # once per subject, not once per pattern
  for p in $pats; do
    for b in $bins; do
      case "$seen" in (*" $b "*) continue ;; esac
      pattern_matches "$p" "$b" && { seen="$seen$b "; parts+=("binary($b)"); }
    done
  done
  [[ ${#parts[@]} -gt 0 ]] || return 1
  local joined
  joined=$(IFS='+'; echo "${parts[*]}")
  echo "${joined//+/ + }"
}

subject_names() { printf '%s\n' $SUBJECT_NAMES | sort; }

# Test binaries no subject pattern matches.
#
# Advisory, deliberately: the default run is subtractive, so an unmatched binary
# still runs by default and the only cost is that `--subject` cannot single it
# out.  Reported so the patterns can be widened when the list grows, not gated —
# a gate here would push someone to invent a subject rather than admit the
# binary belongs to none.
unmatched_binaries() {
  local pats=" " n p
  for n in $SUBJECT_NAMES; do pats+="$(subject_patterns "$n") "; done
  local f b hit
  for f in "$(dirname "${BASH_SOURCE[0]}")/../tests"/*.rs; do
    b=$(basename "$f" .rs); hit=""
    for p in $pats; do
      pattern_matches "$p" "$b" && { hit=1; break; }
    done
    [[ -n "$hit" ]] || echo "$b"
  done
}

# @PLN159 phase D — the subjects a DIFF touches, read off the `subject_paths` map above.
#
# `changed_paths [ref]` lists what differs from `ref` (default HEAD: the uncommitted
# edits, untracked files included).  `changed_filter [ref]` maps them to a nextest
# filterset: a path under a subject's pattern selects that subject's binaries, an edited
# `tests/<name>.rs` selects its own binary, an edited corpus file selects the three corpus
# runners.  An empty diff answers exit 2: there is nothing to select.  It REFUSES (exit 1,
# reason on stderr) when the diff touches something every
# binary depends on — the shared test harness, Cargo.toml, build.rs, loft-ffi — because
# the honest selection is then the curated run, not a guess.  This is the ITERATION
# loop's selection; `make ci` still runs everything, it only runs these first.
# The paths whose change can move a store-lifetime finding.  The compile-time check over every
# corpus program (`ownership_oracle::records_lifetime_ratchet`, the CI `leak-scan` job) is an
# ignored test no subject filter selects, so `--changed` runs it as a pass of its own when the
# diff touches one of these (~2.5 min): the scope pass, the store records, both value-record
# passes, the two checks, the ownership oracle, and the parser's `??` and return delivery.
LIFETIME_PATHS='^src/scopes\.rs|^src/scopes/|^src/store_records|^src/value_record\.rs|^src/opt/value_records/|^src/lifetime_check\.rs|^src/scope_check\.rs|^src/use_analysis\.rs|^src/parser/control\.rs|^src/parser/operators\.rs|^selfhost/front/cells/'
lifetime_check_due() {
  changed_paths "${1:-HEAD}" | grep -qE "$LIFETIME_PATHS"
}

changed_paths() {
  local ref="${1:-HEAD}"
  { git diff --name-only "$ref" -- ; git ls-files --others --exclude-standard; } | sort -u
}

changed_filter() {
  local ref="${1:-HEAD}" paths p n b pat
  paths=$(changed_paths "$ref")
  [[ -n "$paths" ]] || { echo "changed: nothing differs from $ref" >&2; return 2; }
  # Space-delimited membership strings, not `declare -A`.  This function is the one place the
  # associative form outlived the bash-3.2 fix above, so `--changed` still died on a Mac with
  # `seen: bad array subscript` long after `--subject` was portable there.  Same reason, same
  # spelling as SUBJECT_NAMES; the string also gives the subject list a deterministic order,
  # which the hash did not.
  local seen=" " subs=" "
  local -a parts=()
  local wide="" unclaimed=""
  while IFS= read -r p; do
    [[ -n "$p" ]] || continue
    case "$p" in
      tests/common/*|Cargo.toml|Cargo.lock|build.rs|.config/nextest.toml|loft-ffi/*|loft-ffi-*/*)
        wide="$p" ;;
      tests/scripts/*.loft|tests/docs/*.loft)
        # Run the interpreter (`wrap`) and C (`native`) corpus suites.  `ir_schema_roundtrip`
        # is a 360 s `HEAVY_BINARIES` member that checks IR codec stability; an edit to the
        # codec (`src/ir_store.rs`, `src/ir_read.rs`, `tests/ir_schema_roundtrip.rs`) still
        # selects it, while adding a `.loft` regression script does not pay 6 min for it.
        for b in wrap native; do
          [[ "$seen" == *" $b "* ]] || { seen="$seen$b "; parts+=("binary($b)"); }
        done ;;
      selfhost/*|lib/loft_*)
        # Only `selfhost`, `crt_bodies` and `doc_hygiene` read `selfhost/` and `lib/loft_*`
        # (`ownership_oracle` sweeps `selfhost/front/cells/` via `LIFETIME_PATHS` above).
        for b in selfhost crt_bodies doc_hygiene; do
          [[ "$seen" == *" $b "* ]] || { seen="$seen$b "; parts+=("binary($b)"); }
        done ;;
      src/c/*.h)
        # The self-host port's C shim (`selfhost/crt/shim/crt.c`) compiles the shared C runtime,
        # and its own code still calls into it (the protect count it raises): a runtime header
        # change reaches the port, which only `selfhost` and `crt_bodies` run.  The header's own
        # subject is still selected below.
        for b in selfhost crt_bodies; do
          [[ "$seen" == *" $b "* ]] || { seen="$seen$b "; parts+=("binary($b)"); }
        done ;;
      tests/*.rs)
        b=$(basename "$p" .rs)
        if [[ -f "tests/$b.rs" && "$seen" != *" $b "* ]]; then
          seen="$seen$b "; parts+=("binary($b)")
        fi ;;
    esac
    # loft#1520 — this loop asked `${!SUBJECT_PATHS[@]}`, an array NOTHING ever assigned, so it
    # ran zero times and `--changed` never selected a subject by path: editing
    # `src/parser/mod.rs` did not select `parser`.  The map was not missing, only unreachable —
    # `subject_paths` above carries it, complete, and was called by nobody.  Read it by NAME,
    # the spelling every other caller of the map already uses.
    local matched=""
    for n in $SUBJECT_NAMES; do
      pat=$(subject_paths "$n") || continue
      if [[ "$p" =~ $pat ]]; then
        matched=1
        [[ "$subs" == *" $n "* ]] || subs="$subs$n "
      fi
    done
    # The fail-safe the map's own header asks for, and the false green the issue named: a SOURCE
    # path no subject claims would otherwise ride along in silence while the selection was
    # driven by some OTHER path in the same diff — `tests/scripts/x.loft` plus an unmapped
    # `src/` edit selected the corpus runners alone and reported a targeted run.  Widening is
    # the safe direction; `host` has no path row at all, so this is a live arm, not a
    # hypothetical one.
    [[ -z "$matched" && "$p" == src/* ]] && unclaimed="$p"
  done <<<"$paths"
  if [[ -n "$wide" ]]; then
    echo "changed: the diff touches $wide, which every binary depends on — running the curated set" >&2
    return 1
  fi
  if [[ -n "$unclaimed" ]]; then
    echo "changed: no subject claims $unclaimed — running the curated set" >&2
    return 1
  fi
  local f
  for n in $subs; do
    f=$(subject_filter "$n") || continue
    parts+=("$f")
  done
  [[ ${#parts[@]} -gt 0 ]] || { echo "changed: nothing in the diff maps to a subject — running the curated set" >&2; return 1; }
  [[ -n "${subs// /}" ]] && echo "changed: subjects${subs% }" >&2
  local joined d
  joined=$(IFS='+'; echo "${parts[*]}")
  d="${BASH_SOURCE[0]%/*}"
  [[ "$d" == "${BASH_SOURCE[0]}" ]] && d=.
  # Keep the per-change exclusions `curated_filter` and `ci_test_filter.py` share:
  # nightly-only `mod rust_writer` tests and the two dedicated-leg whole-stdlib round-trips
  # (each ~136 s isolated; the cheap `tests_scripts_round_trip` canary still runs whenever
  # `ir_schema_roundtrip` is selected).
  local extra="and $(python3 "$d/ci_test_filter.py" nightly)"
  if [[ "$seen" != *" ir_schema_roundtrip "* ]]; then
    extra="$extra and not test(stdlib_load_compares_equal_to_fresh) and not test(stdlib_whole_data_round_trip)"
  fi
  echo "( ${joined//+/ + } ) $extra"
}
