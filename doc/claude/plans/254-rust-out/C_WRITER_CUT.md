<!--
Copyright (c) 2027 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# How the C writer is cut apart

The cut of the one group of 45 files in `lib/loft_cgen`, by the rules of
[untangling.md](../253-cycle-member-alone/untangling.md).  A circle of files is mostly two files that share a name; the
circles of *functions* are much smaller.  Seen per function, seven hold everything together: with those seven handed
down and the functions below moved, no two files of `lib/loft_cgen` use each other.

## How `expr` is handed down

The context `Cx`, which every function of the writer already takes first, gets one member more, `up: Writers`.
`Writers` holds the seven functions as values, and the file that makes the context (`cgen_unit`, above all of them) fills
it in once.  A file below writes `x.up.expr(x, w, v, ind)` where it wrote `cgen_fn::expr(x, w, v, ind)`; the files above
call the function itself.

| Handed down | Home | Files below that call it |
|---|---|---|
| `expr` | `cgen_fn` | 28 |
| `stmt` | `cgen_fn` | 14 |
| `assign` | `cgen_fn` | 4 |
| `op_call` | `cgen_fn` | 3 |
| `ref_operator` | `cgen_refop` | 2 |
| `write_transient_body` | `cgen_fn` | 1 |
| `plain_call` | `cgen_fn` | 1 |

What it costs: the call itself is as cheap as a direct one.  What can cost is a part of the tree that gets a name before
it is handed on.  Measured on a tree of 65536 leaves, compiled, the whole walk:

| How the part is handed to the member | Time |
|---|---|
| `x.up.expr(x, w, args[0]!, ind)`, the place as it stands | 10 ms (16 ms by a direct call) |
| a loop variable: `for a in args { x.up.expr(x, w, a, ind) }` | 100 ms |
| a capture that is a node itself: `Add { l, r } => x.up.expr(x, w, l, ind)` | 130 ms |

The named part is a copy of itself and of all below it, at each level.  That is by rule (`@FR-B-View`): a name is its own
value, and the copy is left out only where nothing may write the original meanwhile.  A function value may have captured
the tree, so `const` in its type does not say that it leaves the tree alone.

Counted in the C of `cgen`, the copies fall with the seven handed down: 1957 places where there were 3638, and 67 MB of
C where there were 77.  Most functions of the circle had a second body, which the compiler no longer makes.  In 25
functions one or two copies come in: a node that gets a name in a function that also takes `Cx`, which now holds
functions.  None is rewritten to get round the compiler; loft-lang/loft#3171 holds the two forms.

Three plans of the whole program were the answer of a function (`cgen_vr::plan`, `cgen_apart::plan`, `value_plan`) and
would have been copied at each call.  They are asked for by `ask_plan` and `ask_value_plan` now, and read where they lie.
A link held over a call that reaches a writer above is named anew behind it (`@FR-B-Ref-Repoint`).

The other way, moving the callers up, was looked at first: 27 files call `expr`, so they would all have to become one.

## In what order

`cgen_cx`, `cgen_seen` and `cgen_ask` (with `cgen_typedefs`, which keeps `cgen_tables` below it) need nothing handed
down and go first, each in an offer of its own.  The rest goes with the seven.

## Which functions go to which file

From low to high.  A file above uses the ones below it, never the other way.

- **`cgen_cx`**, what every function is written under: the program's context `Cx`, the function's state `W` and the
  records it holds, the type tables, and the names the context gives (types, constants, sources) (828 lines moved in):
  - from `cgen`: `Cx`, `FileName`, `type_ident`, `type_number`, `table_suffix`, `table_order`, `source_name`,
    `const_ident`, `request_twin`, `is_lazy_native`, `parse_number`, `c_string`, `on_call_cycle`, `LINE_RESET`
  - from `cgen_w`: `W`, `Temp`, `StepPair`, `ArmCopy`, `Memo`, `PsClosure`, `PsIndexedWalk`, `ArmFn`, `ChainFrame`,
    `ColdArm`, `FileHold`, `GridFact`, `Header`, `HeldScalar`, `InRange`, `LoopWindow`, `MemoFrame`, `PsBody`,
    `PushHead`, `RangeLen`, `RecPtr`, `Seed`, `Staged`, `Sum`, `TextWindow`, `Window`
  - from `cgen_tables`: `Tables`, `new_tables`
  - from `cgen_transient`: `TrFn`, `has_roots`
  - from `cgen_deferred`: `DcVar`
- **`cgen_seen`**, which body a call site sees: its own unit's, a copy, or another file's (32 lines moved in):
  - from `cgen_unit`: `copied`, `split_file`, `from_declaration`
  - from `cgen`: `body_seen`
- **`cgen_ask`**, questions on the IR and short answers in C that need no writer: names, ranks, order, literals, zero
  defaults (1014 lines moved in):
  - from `cgen_fn`: `def_name`, `identifier`, `may_write`, `c_ranks`, `ranks_by_code`, `c_order`, `trimmed_name`,
    `element_at_counter`, `null_default`, `shape_of`, `answers`, `answers_work`, `tail_capture`, `last_before`,
    `yields_nothing`, `unwritten_vars`, `count_mentions`, `fnref_only_texts`, `is_null_text`, `is_takeover`,
    `may_write_var`, `construct`, `stack_target`, `arg_is_store_place_in`, `call_returns_store_place_in`, `link_kind`,
    `typed_nulls`, `call_ref_kept`, `names_var`
  - from `cgen_cold`: `text_free`
  - from `cgen_scalar`: `op_shape`, `literal`, `int_literal`
  - from `cgen_transient`: `is_tr_shape`, `lean`
  - from `cgen_deferred`: `root`, `has_int`
  - from `cgen_ref`: `enum_parent_size`, `default_is_zero_registered`, `default_is_zero`, `stack_var`, `mint_complete`
  - from `cgen_loop`: `nested_counted_loops`, `Nested`, `sole_set`, `walk_all`
  - from `cgen_version`: `access`
  - from `cgen_bind`: `swap_safe`, `fields_swap_safe`
- **`cgen_arg`**, arguments, held answers and the line a site is told by (275 lines moved in):
  - from `cgen_fn`: `site`, `arg`, `arg_with`, `ret_held`, `copy_member`, `null_into`, `place_arg`, `link_arg`,
    `frame_push`, `copy_tuple_members`
- **`cgen_epilogue`**, the releases at each way out of a body, filled in once the body stands (86 lines moved in):
  - from `cgen_text`: `expand_epilogues`, `expand_epilogues_in`, `held_texts`, `tested_roots`
- **`cgen_seq`**, a run of statements (176 lines moved in):
  - from `cgen_fn`: `ops_stmt`, `stmts`, `stmts_upto`
  - from `cgen_loop`: `peel_seeds`
- **`cgen_refop`**, the operators on records and collections, and the file reads and writes they end in (1886 lines
  moved in):
  - from `cgen_ref`: `ref_operator`, `ref_ops_0`, `ref_ops_1`, `ref_ops_2`, `ref_ops_3`, `ref_ops_4`, `ref_ops_5`,
    `ref_ops_6`, `ref_ops_7`, `ref_ops_8`, `ref_ops_9`, `read_call`, `read_file`, `write_file`, `reserve_push_run`
- **`cgen_typedefs`**, the type definitions at the head of a unit (109 lines moved in):
  - from `cgen_tables`: `typedefs`, `deliver_code`
- **`cgen_fn`**, (stays the writer of a function; takes in what wraps one) (172 lines moved in):
  - from `cgen_apart`: `av_return`
  - from `cgen_decode_structure`: `function`, `functions`
  - from `cgen_unit`: `wrapper`, `body_storage`, `arg_names`
- **`cgen_unit`**, (stays the assembly of a unit; makes the context) (80 lines moved in):
  - from `cgen`: `new_cx_with_placed`, `new_cx`

## What stays the same

No body changes but for the names of the files in it and the calls through `up`.  The C of `cgen`, `lil_middle` and
`lil_elab` is compared before and after; the names of the moved functions and the calls through the member are the only
differences.
