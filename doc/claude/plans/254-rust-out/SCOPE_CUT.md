<!--
Copyright (c) 2027 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# How the scope pass is cut apart

The cut of the group of 67 files `scope_*` in `selfhost/src` (75106 lines), by the rules of
[untangling.md](../253-cycle-member-alone/untangling.md) and in the way of [C_WRITER_CUT.md](C_WRITER_CUT.md).  Read per
function, only two circles reach over more than one file:

- `scan`, `scan_inner`, `scan_block`, `scan_call` (`scope_scan`), `scan_args` (`scope_args`), `scan_if`
  (`scope_branches`), `convert` (`scope_convert`) and `scan_set` (`scope_scan_set`);
- `hands_on` (`scope_by_value`) with five functions of `scope_variants`.

With `scan` handed down, `hands_on` beside its five, and the moves below, no two files of the group use each other.  The
moves are 361 functions, types and constants, 6730 lines.  The files then stand in 22 layers, `scope_state` the lowest.

## How `scan` is handed down

The state `Scopes`, which each of them takes first, gets one member, `up`, a function value; `scope_phase::new_scopes`,
above all of them, fills it in.  The ten calls of `scope_scan::scan(s, b, n, f)` that stand in `scope_args`,
`scope_branches`, `scope_convert` and `scope_scan_set` become `s.up(s, b, n, f)`.  Nothing else is handed down.

What it may cost is known from the C writer: a node that gets a name in a function that also takes a record with a
function in it is copied where it was not (loft-lang/loft#3171).  The copies in the C of `cgen` and `lil_middle` are
counted before and after.

## In what order

1. `scope_state` and `scope_ask`, with their users' names.  Nothing is handed down, and `scope_scan` is no longer what 23
   files read for `Scopes` and `get`.
2. The three files of the captures: `scope_capture_names`, `scope_capture_life`, `scope_capture_leave`.
3. `scan` handed down, and the other moves.

Each is one offer.  A name changes in every file that calls a moved function, so also in the files that open work still
changes; of those only `scope_phase` gives functions away (eight, to `scope_ask`) or takes one.  Files with open work
are changed last in each offer, after a merge.

## The new files

- **`scope_state`**, the state of the pass with the records in it, its lists and maps, and what reads and sets them
  (1476 lines moved in):
  - from `scope_backings`: `member_backing`
  - from `scope_capture_builds`: `CaptureBuilds`, `ExitHand`, `PassHost`
  - from `scope_closure_keep`: `ClosureKeep`, `record_moved`
  - from `scope_copy_events`: `Facts`, `no_facts`
  - from `scope_inline_returns`: `with_deps`
  - from `scope_link_reaim`: `SeenCallee`
  - from `scope_scan`: `FrameRecords`, `LeafAt`, `Ops`, `ParUnreached`, `Scopes`, `TMap`, `VarList`, `alloc_lift_var`,
    `any_closure_drop`, `attach_pending_join_witness`, `binds_of`, `copy_ints`, `defs`, `drop_bearing_source`,
    `drop_hooks`, `freed_var`, `get`, `held_by_a_name`, `hooks_a_local`, `in_scope`, `insert_node`, `is_drop_hook`,
    `is_emptying`, `is_fnref_bound`, `is_free_op`, `list_add`, `list_has_key`, `list_of`, `mapped`,
    `materialise_buffer`, `new_buffer_var`, `new_lift_var`, `ops_of`, `oracle_guard`, `ownership`, `position`, `put`,
    `put_if_absent`, `put_scope`, `reaches_stale`, `refuse`, `register_binding`, `remove_at`, `remove_node`,
    `retain_same`, `scope_free_op_var`, `set_add`, `set_remove`, `set_scope_of`, `snapshot_witness_for`, `tmap_at`,
    `tmap_copy`, `tmap_drop`, `tmap_eq`, `tmap_get`, `tmap_put`, `tmap_retain_same`, `tmap_set`, `tmap_unput`,
    `tuple_leaf_at`, `tuple_member_backing`, `unput`, `variables`, `vec_cascades`, `vlist_copy`, `vlist_drop`,
    `vlist_restore`, `vlist_retain_same`, `vlist_set`, `vp_census_copy`, `vp_census_row`, `vp_census_view`
- **`scope_ask`**, questions on the tree that need no state: what a tail answers, what an arm gives, which call
  releases (1122 lines moved in):
  - from `scope_args`: `Wrapper`, `accessor_root_var`, `arm_source_outlives_loop`, `built_value_type`, `def_name`,
    `heap_call_return`, `is_discharge_hoist`, `is_value_branch`, `is_vector_mutator`, `loop_depth_at`,
    `source_outlives_loop`, `vector_type_key`, `wrapper_of`
  - from `scope_backings`: `answered_local`, `block_tail_var`, `construction_work_ref`, `delivered_by_call`,
    `delivered_by_tail`, `delivered_work_ref`, `other_return`, `tail_call`, `work_ref_name`
  - from `scope_by_value`: `Called`, `called`, `handed_local`, `handed_locals`, `hands`, `is_handed`, `reads_function`
  - from `scope_capture_builds`: `adopted_work_refs`, `answered_op`, `answers_only`, `answers_temp`, `filled_capture`,
    `handed_on_subject`, `inline_literal_work_ref`, `is_release`, `tail_answers_only`
  - from `scope_convert`: `answers_ncc_text`, `collect_answered_ncc_text`, `collect_consumed_ncc_text`,
    `is_staged_text_temp`
  - from `scope_displaced_closure`: `takes_closure`
  - from `scope_free_vars`: `collect_return_sources`, `expr_ends_in_return`, `is_cleanup`, `is_distinct_op`,
    `is_value_return_type`, `last_non_free_result`, `last_result`, `tail`
  - from `scope_phase`: `assigned_in`, `count_set`, `count_sets`, `hidden_return_buffer_var`, `mentions_into`,
    `multi_assigned_in`, `named`, `var_mentions_in`
  - from `scope_scan`: `block_tail`, `lift_store_leaves`
  - from `scope_scan_set`: `branch_tail_vars`, `tail_walk`
- **`scope_capture_names`**, the name, the slot and the definition of a capture (346 lines moved in):
  - from `scope_capture_builds`: `adoption_build_is_conditional`, `attr`, `backing_chain`, `capture_name`,
    `capture_slot`, `captured_local`, `captured_local_of_type`, `frame_ids`, `frame_local_name`,
    `goes_by`, `is_build_snapshot`, `is_record_local`, `local_slot`, `reference_def`, `viewed_without_a_backing`
  - from `scope_get_free_vars`: `Named`, `closure_leaf`
  - from `scope_mixed_names`: `releases_its_closure`
  - from `scope_scan`: `record_slot_pos`
- **`scope_capture_life`**, how long a captured record lives, and who is handed it meanwhile (961 lines moved in):
  - from `scope_capture_adoption`: `Adopters`, `HandedBuild`, `HostOps`, `Lifetimes`, `Moment`, `base_var`,
    `build_leaves_out`, `builds_are_mutually_exclusive`, `builds_exclusive`, `built_in_a_loop`, `built_records`,
    `captured_by`, `captured_slots`, `carried_locals`, `drop_returned_copies`, `first_fill`, `follow_back`,
    `follow_on`, `frame_host_borrows`, `frame_owns_capture_store`, `gives_value`, `group_is_pairwise_exclusive`,
    `handed_host_builds`, `handed_walk`, `holds_a_copy_in_a_loop`, `holds_a_store`, `holds_whole`, `is_drop_def`,
    `join_arm_holders`, `keep_one_slot`, `keeps_its_value`, `lifetimes_of`, `literal_records`, `loop_makes`,
    `note_moment`, `outlived_captures`, `owner_slot_takes`, `pass_hosts`, `reaches`, `read_lifetimes`,
    `rebuilt_in_a_loop`, `record_adopts_capture`, `return_sources_walk`, `set_latest`, `shared_blocks`,
    `subtree_builds_record`, `values_given`, `views_a_struct`
- **`scope_capture_leave`**, who keeps a captured record when the frame is left (1306 lines moved in):
  - from `scope_arm_release`: `HeldClosure`, `Holding`, `LAST`, `add_tails`, `adoption_owners`, `built_in_a_loop`,
    `captured_record`, `follow`, `has_loop`, `held_closures`, `one_in_each`, `possible_records`, `records_reaching`,
    `tail_of`
  - from `scope_capture_adoption`: `AdopterSets`, `a_name_decides_the_leaver`, `adopted_store_key`,
    `adoption_owner_index`, `arm_value_delivers_record`, `captors_walk`, `capture_attr_is_cascade_relevant`,
    `capture_store_adopters`, `claimed_into_delivered`, `claimed_walk`, `closure_records_of_source`,
    `delivered_records`, `fnref_records`, `group_every_record_leaves`, `group_leaver_is_per_run`, `hoisted_walk`,
    `holding_walk`, `is_fn_link`, `leaving_captors`, `link_walk`, `link_written_closure_records`, `names_a_member`,
    `owning_record_locals`, `per_run_walk`, `record_leaves_frame`, `record_leaves_frame_at`,
    `record_store_leaves_frame`, `records_holding`, `records_of_link_write`, `records_of_mirror`, `releases_writes`,
    `returned_closure_records`, `returned_leaves`, `returned_records_by_arm`, `returned_walk`, `shared_owner_slot`,
    `slot_takes_store_of`, `yield_to_owner_slot`
  - from `scope_capture_builds`: `may_take_backing`, `owner_slot_capture`
  - from `scope_staying_closures`: `stays_beside_a_leaver`
  - from `scope_view_places`: `int_arg`

## What moves between the files that are there

`MAX_BIT`, `NONE` and `bit` stand in both `scope_by_value` and `scope_variants` today, letter for letter; one of each stays.

- **`scope_args`** (218 lines moved in):
  - from `scope_scan`: `lift_set`, `prologue_reservations`, `writes_of`
  - from `scope_scan_set`: `is_movable_lift`, `is_movable_record`, `lift_moves_into`, `note_lift_viewers`,
    `owns_what_moves_in`, `pair_call_buffers`, `scope_of`
- **`scope_arm_release`** (41 lines moved in):
  - from `scope_get_free_vars`: `closure_sources`, `frame_releases_capture`, `frame_releases_closure`
- **`scope_by_value`** (90 lines moved in):
  - from `scope_variants`: `rewrite_program`
- **`scope_capture_builds`** (57 lines moved in):
  - from `scope_capture_adoption`: `borrowed_beside_its_own`, `is_a_store`, `never_built_records`, `type_borrows`
- **`scope_closure_keep`** (526 lines moved in):
  - from `scope_called_closures`: `given_builds`, `takers`, `waits`
  - from `scope_capture_adoption`: `handed_host_records`, `outlive`, `record_type`, `staying_records`, `type_stays`,
    `viewed_temp_holders`
  - from `scope_capture_binds`: `LENT`, `is_lent`, `lending_records`, `lending_walk`
  - from `scope_displaced_closure`: `unread`
  - from `scope_mixed_names`: `Name`, `beside_a_call`, `frame_builds`, `is_record_of`, `names_a_closure`,
    `note_other`, `note_value`, `read_names`, `under_a_wrapper`
  - from `scope_scan`: `OwnerHolders`, `owner_slot_give_back`, `owner_slot_handoff`
  - from `scope_wrapped_builds`: `Handed`, `handed`, `moved`, `note_handed`, `off`
- **`scope_exit_lifts`** (6 lines moved in):
  - from `scope_free_vars`: `no_delivery`
- **`scope_get_free_vars`** (26 lines moved in):
  - from `scope_free_vars`: `Delivered`, `unless_moved`
- **`scope_held_places`** (162 lines moved in):
  - from `scope_link_keep`: `by_place`, `holder`, `link_holder`, `may_hold`, `moves_the_room`, `moves_through_a_name`,
    `moves_through_in`, `parameters_of`, `root`, `variables_of`
- **`scope_inline_returns`** (102 lines moved in):
  - from `scope_displaced_closure`: `answers_a_function`, `answers_own_closure`, `may_carry`, `members_may`,
    `value_may_carry`
  - from `scope_variants`: `value_call_answers_owned`
- **`scope_kept_closure`** (16 lines moved in):
  - from `scope_wrapper_chains`: `kept_under_a_wrapper`
- **`scope_phase`** (9 lines moved in):
  - from `scope_witness`: `witnessed_mix_locals`
- **`scope_reshape_refusals`** (42 lines moved in):
  - from `scope_link_keep`: `hands_a_held_link`, `held_holders`, `parameter_by_place`
- **`scope_scan_set`** (116 lines moved in):
  - from `scope_scan`: `ncc_in_binding_turn`, `ncc_in_rebind_turn`, `ncc_tail_blocks`, `ncc_turn_block`
- **`scope_staying_closures`** (7 lines moved in):
  - from `scope_unnamed_vectors`: `PROJECTIONS`, `answers_a_place`
- **`scope_value_names`** (11 lines moved in):
  - from `scope_wrapped_builds`: `wrapped_params`
- **`scope_variants`** (50 lines moved in):
  - from `scope_by_value`: `MAX_BIT`, `NONE`, `bit`, `hands_on`, `off`
- **`scope_wrapper_chains`** (40 lines moved in):
  - from `scope_kept_closure`: `Bind`, `Body`, `Capture`, `Choice`, `Leave`, `first_bind`, `made_here`

## The two small groups beside it

- `scope_construct_elide`, `scope_move_elide`, `scope_move_reach`, `scope_move_seen`: `Dest`, `MoveOps`, `dest_of`,
  `base_var_of`, `mentions_var`, `collect_move_disturbed` and `disturbed_scan` with its helpers go from `scope_move_elide` to `scope_move_seen`, the lowest.
- `scope_text_append`, `scope_text_replace`: `owner_of` goes from `scope_text_replace` to `scope_text_append`.

## What is not known yet

The lists come from a reading of the text: a name counts where it is called, or where it is a type or a constant.  A
function that is handed on as a value, or a name that a local hides, is seen only by the type check of each offer.
