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
| The parser, 89 files `el_*` | `tuxedo-loft2` | moves that hand nothing down go on; handing a function down waits for the owner ([below](#the-parsers-group)) |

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

Counted by `probes/call_circles.py` (`--list` names every function, `--cuts` the order below).  370 functions in 59
of the 89 files call around through another file.  The other 30 files hold none of them: moves alone can take those
out.  A file that holds only one or two of them leaves as well once those go up to their caller.  What moves cannot
take apart is the 370 functions themselves: about 46,600 of the group's 143,700 lines.

The large circle is 352 functions in 54 files.  They answer these questions:

| Question | Files |
|---|---|
| What does this expression mean (names, members, calls, operators, slices, casts, formats) | `el_ex_name`, `el_ex_member`, `el_ex_call`, `el_ex_operator`, `el_ex_binary`, `el_ex_vector`, `el_ex_key_range`, `el_ex_null`, `el_ex_cast`, `el_ex_format`, `el_ex_tuple`, `el_ex_builtin`, `el_ex_named`, `el_ex_is_fields`, `el_ex_absent`, `el_compare` |
| What does a literal build, and in which place | `el_ex_literal`, `el_ex_into`, `el_ex_object`, `el_ex_append`, `el_ex_place_literal`, `el_ex_slot`, `el_held_defaults`, `el_def_fields` |
| What does a write do to its place | `el_ex_assign`, `el_ex_assign_link`, `el_ex_place`, `el_ex_place_compound`, `el_ex_bind`, `el_ex_declare`, `el_ex_link`, `el_left_values`, `el_cell`, `el_group`, `el_ex_proof` |
| What runs, and how often (blocks, conditions, loops, jumps) | `el_ex_store`, `el_ex_if`, `el_ex_for`, `el_ex_loop`, `el_ex_chain`, `el_ex_iter_attr`, `el_ex_return`, `el_par`, `el_ex_parallel` |
| Does this value fit this pattern | `el_ex_match`, `el_ex_pattern`, `el_ex_subpattern` |
| Which function is meant, and is there one for these types | `el_dispatch`, `el_ex_generic`, `el_ex_instance`, `el_fitted_functions`, `el_ex_closure`, `el_definitions`, `el_expressions` |

Each of them asks one question of the others again and again: what does the expression inside this one mean.  120 of
the 352 functions call `expression`.  Once no file calls these ten by name, no function of the large circle calls
around; each row counts what is left after it and the rows above:

| Handed down | Answers | Callers | Left of 352 |
|---|---|---|---|
| `el_ex_assign::expression` | the value and type of any expression | 120 | 116 |
| `el_ex_instance::fill_instance` | the body of a generic for these types | 2 | 87 |
| `el_ex_call::call_args` | the arguments of a call, each fitted to its parameter | 6 | 61 |
| `el_ex_subpattern::sub_pattern` | what one part of a pattern tests and binds | 6 | 45 |
| `el_ex_assign::assignment_inner` | the write of a value to any kind of place | 3 | 30 |
| `el_ex_into::fields_at` | the writes that fill a record's fields | 5 | 16 |
| `el_compare::elem` | one part of two tuples compared by its own type | 1 | 8 |
| `el_ex_assign::block_body` | the statements of a block | 1 | 4 |
| `el_def_fields::hoisted_default` | a field's default as a function of its own | 1 | 2 |
| `el_ex_null::compound_discharge` | `x? op= y` | 1 | 0 |

The callers are counted among the functions that still stand in a circle at that row.  The three small circles (9, 7
and 2 functions) each need one function less: `el_def_package::load_library_labeled`, `el_convert::convert_store` and
`el_ex_return::tag_leaves`.

What the count does not say: files are only free of each other once their `use` lines go too, so functions around the
ten move as well.  The price of one call of a handed function was measured on the trial: 52 instructions become 136
in a `--native` build and 17 become 24 in a `--ship` build; `expression` is the one that is called most.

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
