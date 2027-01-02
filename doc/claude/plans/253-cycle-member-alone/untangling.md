<!--
Copyright (c) 2027 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Untangling the files of loft in loft

How the files that `use` each other are cut apart (rule S11 of [the strict rules](strict-rules.md)).  The groups and
the files that hold them together: `probes/use_groups.py`, with `--cuts` for the second.

## Why it comes early

An edit that changes what a file of a group offers builds the whole group again, where a few files would do.  A tool
that is built whole takes about an hour beside the other work, and every cure waits for its tools.  And a circle of calls between files is the one thing the
compile of a single file cannot carry.

## Who does what

| Group | By | State |
|---|---|---|
| The C writer, about 45 files in `lib/loft_cgen` | `cloud-no-rust` | first |
| The scope pass, about 68 files `scope_*` | `cloud-no-rust` | second, after the open offers that change `scope_*` are joined |
| The parser, 55 files `el_*` | `tuxedo-loft2` | moves that hand nothing down go on; handing a function down waits for the owner ([below](#the-parsers-group)) |

`el_types` is the exception in the last row: it uses only `el_schema` (three functions and a constant) and
`el_ex_substitute` (one function) of the files above it.  Once it uses none, the scope pass can read types from it
without the parser.  `tuxedo-porter` does that with its own offer.

## What holds the two smaller groups together

Taken loose in this order, so that the file uses no other file of its group, or is used by none of them:

- **The C writer**: `cgen_fn` (38 left together), `cgen_hoist` (33), `cgen_ref` (27), `cgen_tables` (23), `cgen_unit`
  (16), `cgen_transient` (6).
- **The scope pass**: `scope_args` (57), `scope_scan` (51), `scope_closure_keep` (43), `scope_phase` (37),
  `scope_wrapper_chains` (23), `scope_capture_builds` (17), `scope_arm_release` (8).

Often one file holds two things: helpers that everybody uses, and work that uses everybody.  `scope_scan` has `get`,
`put`, `set_add` and the type `VarList` beside the scan itself, and `cgen_fn` has `def_name` and `arg` beside `expr`.
The helpers go to a file below, under the names they have.

Files of the scope pass that open work still changes, so they are cut last: for #3752 `scope_check` and the new
`scope_fresh_passes`; for #3740 `scope_buffers` and `scope_stored_refs`; for #3706 and #3636 `scope_call_writes`,
`scope_const_fn`, `scope_lent_answer`, `scope_phase`, `scope_placed_facts`, `scope_told_copies` and `scope_view_walk`.
The others are free once the join that this page comes with is merged.

## The parser's group

What holds it together, what takes it apart and what the owner decides:
[inventory.md](inventory.md#what-holds-the-parsers-files-together).

## Rules for each cut

- **A routine has one home.**  A function that two files need goes below both.  It is never written a second time under
  another name, also when it is short.
- A function that is needed downwards (`expr` in the C writer) is handed down as a value, or its callers move up.  What
  that costs while the program runs is measured once, on the first one.
- A cut is a move: no body changes beside the names of the files in it.  The C of `cgen`, `lil_middle` and `lil_elab`
  is the same before and after, but for those names.
- Files are cut along their subject.  The limit of 5000 lines stays, and a file is not made to fit a build.
- One group is one offer, or a few that follow each other within a day, so that the other offers are disturbed once.
  Each offer says which functions moved and where to, and `probes/use_groups.py` before and after.
- No count goes up again: `probes/use_groups.py` is run before each offer, and the tree of step 4 takes the check over.
