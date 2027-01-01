# 253 — A file of a `use` cycle builds alone

**The rules that no step may break: [strict-rules.md](strict-rules.md).**

## Status

Open, [@PLN253](https://github.com/loft-lang/plans/issues/253).  Built in Rust: P0, P2 (behind
`LOFT_PLACE_OVER_PARSED`), P3a and most of P3a′.  With the
numbering by the code and the pinned return class, the default since step 4a, each of the 135 files
of the elaborator's cycle gives its cut alone (census on `7b173d8a74`; § The census is the older one
of 79).  Open: P1, P3b, P3c, P4, P5 and P6, each by its steps below.

**Built after `a0a8774d02`, beside the steps' own rows.**  A file that names a module only its program
loads is built again when that module changes (`0a0276fb8b`); generics, linked groups and closures build
alone (`fa7da1832f`); a library's generics build in every order (`4a6d718d40`); a default that makes a list
or a record leaves the numbers of its caller's unit alone (`7a9c6e8fa7`).

**Overtaken by [the strict rules](strict-rules.md):** steps 6a, 6b and 7, the restarts of P1 and the group job.  They
settle facts around a circle of files, and files do not `use` each other any more (S11).  Their rows stay until the
group job is gone; nothing more is built for them.  § The order of the work says what comes instead.

**What stands between today and one file per edit, in Rust:** that order, with 8b, 5o and 8a in it.
8b comes before 8a: a unit that is stale without a word is worse than a slow build.  8d is the proof over
every file.  5j, 5n, 8c, 4b and the end of 3c do not hold up the switch, only the plan's close.  Loft in
loft needs the same steps except 6a, and 3a, 3b, 3d–3f, the rest of 5a, 5g, 5i, 5l, 5m and 9.

This plan is @PLN249's open item 4 (an edit inside a `use` cycle), taken out of that plan
because it changes what a build concludes, not only how it is scheduled.

### The order of the work

Each step is made in both halves, but for what is [built in loft only](strict-rules.md#built-in-loft-only), gives the
same C as before or has each difference explained, and brings its own check into the nightly run or the gate.

**Four lines go side by side (owner)**, for they do not wait for each other:

| Line | By | Steps |
|---|---|---|
| The circle of calls and the facts in a header | `tuxedo-loft2` | 1, 2, 3, then 7 to 10 |
| The tree of files | the agent `tools` of the merger | 4; the driver and the front end ask it for the order, and nothing else of the build changes with it |
| The compiler's own files | `cloud-no-rust` for the C writer and the scope pass, [untangling.md](untangling.md) | 5, without the parser's group |
| A source parsed once, the C not read again, in loft in loft | `tuxedo-porter` | 8 (S3) and S7 |

The parser's group of step 5 is not moved before the trials of step 3 are shown to the owner.

1. The sum of the closures that several files put in one field, and the written places, as they are being finished.
2. [The inventory](inventory.md): for each strict rule, every place that breaks it, in both halves; and each second form of a
   function, as made for speed or for the answer ([strict-rules.md](strict-rules.md) § Under S12).
   The first form that becomes one body with a hidden value (S12) is the item handed with its list: it is the one
   that refuses a program on its second run (loft#3755).
3. Two trials.  One small group of the compiler's own files untangled: the work it takes, and what a function handed
   down as a value costs while the program runs.  And the list of [kept-references.md](kept-references.md) § To show
   before it is built.
4. The tree (S1), with the libraries that load by themselves.  It tells each group of files that `use` each other, as
   advice.
5. The compiler's own files untangled, small groups first.  Counted in the headers of `lil_elab`: 278 of its 509 files
   stand in 11 groups, the largest of 143.  Calls go around in 7 circles over 95 files; five of those fit in one file
   each, and the two large ones (the expressions, the C writer) hang on few functions, such as `expression` and
   `expr`, which are handed down from above.  The limit of 5000 lines stays.
6. The same for the other programs, then the advice becomes an error.  None of the library repositories has such a
   group; dryopea has two in `src`, and the suite holds cells that ask for it today.
   The pair of loft#3757 becomes a cell of that error.
7. The fallback goes (S9), and the programs that need it are cured with it.
8. Libraries from their headers, each file parsed once (S2 to S4), the first build included; then the IR of generics
   and of sandboxed functions from a mapped image.
9. Circles of calls inside one file by one flat sum of the fields they change (S8), which is measured and not built; the walks and the lists of calls go (S5).
10. The IR goes with its function (S6), and the memory is measured again.  The plan closes when every file, in any
    order the tree allows, gives the same C.
   With it the weekly gate runs each suite program that uses another file three times without a change, in a folder of
   its own, and compares the answers (104 programs, about a minute).

### What is open

A line goes only when its proof has run, in Rust and in loft in loft; a step found on the way gets
its line at once; the plan closes when no line is left.  The order may change (owner: the end
result counts, and that no step is forgotten).

The driver (`src/per_file_build.rs`, `build_level`) already builds one dirty member of a cycle
alone.  It builds the whole group where a call cycle crosses the member's file
(`in_call_cycles`), where the lone job fails, and where the member's `@api` moved.  Step 6 lifts
the first of these, step 7 the third.

The first gate is not lifted by removing its test.  An edit of a body in a call cycle can take
away the only support of a fact, and the member then reads that fact back from a partner's
header, which was computed with it (finding 5): the `@api` does not move, and the unit differs
from a fresh whole build's.  A member `m` built alone against its partners' last facts `X` is
exact where its facts do not hang on the cycle: where they are the same with every partner on
its call cycle at the start values of P1 as with `X`.  Then `m`'s facts are at least what the
start values give and at most what `X` gives, so they are `X`'s; and the partners' facts, least
for that value of `m`'s, are `X`'s too.  Where they differ, the group is built, as today.

| step | item | proven by | Rust | loft in loft |
|---|---|---|---|---|
| 1a | recount and census on the present tree | the elaborator's cycle, 135 files on `7b173d8a74`: every one equals its cut | built | step 9 |
| 1b | the same for `lil_middle`, `lil_vm` and `cgen` | a table of every file | open | step 9 |
| 2 | B4, a type's number in a `@type` comment: the wrapper is named by its element's identity | the census of `7b173d8a74`; guard `a_unit_names_a_vectors_wrapper_alike_whichever_type_of_a_name_comes_first` | built | the same name written (`cgen_link`); its census is step 9 |
| 3a | `el_ex_tuple`: the borrows of a callee's return, read before the whole walk has them | equals its cut in the census of `7c012dcf8f`; guard `a_lone_member_types_a_call_of_an_unread_partner_by_its_declaration` | built | open |
| 3b | `el_ex_assign`: a placed callee read later taken as one without a body on pass 2; and a work ref numbered before an argument | equals its cut; the census has no row that differs; guard `a_lone_member_clears_a_borrow_at_a_call_of_a_partner_read_later`; the number: `a_results_buffer_is_the_callers_whatever_the_first_pass_numbered_it` | built, its census open | open |
| 3c | what the elaborator's cycle does not hold: generated pairs of files that use each other (`probes/cycle_member/cycle_pairs.py`, shapes `records`, `values` and `mixed`) | no seed differs over 500 of each shape, on the build that closes the plan | built: the causes cured are 3d–3f; equal so far: `records` 1–40, 101–200 and 400–458, `values` 1–40 and 101–391, `mixed` 1–250 but for 20, 46 and 228, which are `loft#3041`'s and equal with its cure | open |
| 3d | a body moved into its store twin (`f@hs`): the callee it only reads asked as placed, and its calls in the header's `@calls`, without which `in_call_cycles` missed the cycle too | guard `a_lone_member_sees_through_a_body_moved_into_its_store_twin` | built | the first half open; loft in loft splits no body |
| 3e | a frame-result twin called across files (`Cx::body_seen`) | guard `no_unit_calls_a_frame_result_twin_of_another_files_function` | built | open |
| 3f | the borrows the body sweep gave a return, where the final walk drops them: the header line `@swept` | guard `a_lone_member_reads_the_borrows_the_sweep_gave_its_partners_return`; no line where the two agree | built | open |
| 4a | the numbering by the code and the pinned return class on by default (off: `LOFT_NO_RENUMBER_VARS`, `LOFT_NO_PIN_RETURN_CLASS`) | the speed of the compiled programs before and after; every program's C compared, each difference explained: [switch-defaults.md](switch-defaults.md); the suite in both modes; a guard for each that is red without it: `a_results_buffer_is_the_callers_whatever_the_first_pass_numbered_it`, `a_lone_member_reads_the_class_of_a_partners_answer_its_tail_jump_reshaped` | built.  Speed, instructions of the 23 bench programs with `--ship`: 19 equal within 0.01 %, `14_stdlib_vector` −0.13 %, `23_lru` −0.2 %, `18_consumer_crawler` +0.015 %, `16_consumer_shapes` +0.38 % (the numbering: gcc divides the registers of `c_flow` otherwise; accepted by the owner), `08_word_count` varies too much to judge | built, with 5b |
| 4b | both switches removed | no site reads them; NATIVE_SWITCHES.md and the like name neither | open | 5b |
| 5a | the header lines loft in loft lacks, written and read: most `@fact`s, `@value @holders @mentions @declared @closure_params @shared @vector @keyed`, `@components` | the checks and the state of each line: [placed-facts.md](placed-facts.md) | building | building: the open header differences are in [placed-facts.md](placed-facts.md) § Open; `@swept` is step 3f, `@components` comes with native components, and the `par` worker's parameters are open in both ; of 1207 suite programs both halves write the same C for 1046, 160 differ and one is refused (28 December) |
| 5b | the work-buffer pool per call cycle, the numbering and the pinned class | units equal to Rust's on the suite's programs; with the switches on, no program that was equal differs | built, the default (4a) | built, the default; the C that differs from Rust's differs without them too |
| 5c | the lone job's walk order, from `@mentions` | lone units equal to Rust's on the cycle probe: `probes/lil/alone.sh`, each of its three files | built | built |
| 5d | a file with a parse error answers alone as in a whole build | the same diagnostics at the same place and the same exit code (`a_library_that_does_not_parse_answers_alone_as_in_a_whole_build`); a panic seen once (`types.rs`, index 65535, `el_ex_assign_link.loft` with `if … is NdBlock {`, on `a15298cbee`) found and cured, which that edit alone does not give again | the exit code: built; the panic: open | open |
| 5e | loft in loft: a header whose file names a vector of a library's nullable (`vector<r::Row?>`) is placed: its reader makes the tuples, vector wrappers and nullable records a header names, as Rust's does (`el_headers::make_stubs`) | [the programs](probes/lil/library-edits.md) § 5e answer right; then `loft#3041`'s cells for a stored `reference<T>` over a `T?` payload, which are untested in loft in loft | n/a | built; the cells open |
| 5f | loft in loft: the link unit holds the number and the row of each type a stored unit names, one that only a library's body makes included (`link_types::adopt`) | [the program](probes/lil/library-edits.md) § 5f answers right after each edit | n/a | built |
| 5g | a callee's return class read off a body that `(R-TailSelf)` made a loop, where its header holds the class before that rewrite (`mixed` seed 12): settled at the end of the scope pass (`Data::settled_classes`) | guard `a_lone_member_reads_the_class_of_a_partners_answer_its_tail_jump_reshaped`; `mixed` seeds 20 and 46 are `loft#3041`'s and equal with its cure | built | open, with 5b |
| 5h | loft in loft: a body that travels in a header (a generic, a written `&text` parameter) is stored as the parse left it, its type and definition numbers as places in the header's keys (`type_rows`, `headers::map_value`) | [`library_bodies.py`](probes/lil/library_bodies.py) on the executable of `selfhost/front/loft.loft`; [the programs](probes/lil/library-edits.md) § 5h | built | built; the whole `lil_check` open |
| 5i | a constant is its value at every use, whatever its type: loft in loft refused a variant, a null, a tuple and a function; Rust took a variant with fields for a struct and answered null, and did not parse a call of a function constant above its declaration | the suite cells `F-Order/a-constant-of-any-type-is-its-value-at-every-use` and `H-ConstRecord/a-variant-with-fields-is-refused-at-its-declaration`; a library's constant in a whole build and in a per-file one, before and after an edit of the library | built | building |
| 5j | a library's unit is the same text in every program but for two things, neither of which is read wrong: a generator's frame carries its function's number in names only that unit uses (`loft_gen<d>`), and `type_of` reads rows the unit holds beside the numbers it asks them by | `a_librarys_unit_holds_no_number_of_the_program_it_was_built_for` without `unnumbered`, and with a body for `type_of`, red before the cure | open | open |
| 5k | loft in loft: a build from source calls a library function's copy variant (`n_first_cp2`), where Rust's per-file build, from source or from the header, calls the function itself; and what the optimiser answers of a function out of sight (`opt/range.rs`, `opt/facts.rs`: `out_of_sight`) | the consumer's unit of `placed_answers.py`'s second program is the same text from source and from the header, and equal to Rust's | built | open |
| 5l | the per-file driver of loft in loft does what Rust's does: which files it builds again, what a stopped, edited or refused build leaves, what it prints and exits with | [`per_file_tests.py`](probes/lil/per_file_tests.py): Rust's own tests (`tests/per_file_build.rs`) run on the executable of `selfhost/front/loft.loft` all pass | built | building |
| 5m | loft in loft: what a build cost, `times.tsv` beside the headers and the report of `LOFT_BUILD_TIMES`, and `loft --measure`, which starts a program so that its peak memory is its own | `a_timed_build_keeps_the_cost_of_each_file`, `a_child_of_a_large_process_reports_its_own_peak` and `a_per_file_build_keeps_one_row_for_each_file` in `per_file_tests.py` | built | building |
| 5n | a unit holds the body of a function its generic's instance calls, so the instance takes the function's twin (`__wr`) again: a unit built apart sees no other file's body (`Cx::body_seen`) and makes an ordinary call.  The design says which units an edit of that body then builds again.  What it wins, in instructions of a per-file `--native` build: 8.5% where the function also builds a list, 21.7% where the loop does little but the call; `--ship` builds one unit and has the twin | units built alone equal their cut, and both programs are back at the lower count | open | open: loft in loft makes no difference between files here |
| 5o | a closure that captures, written into a record another file declares, is ordinary code, and the per-file build carries it: each header names the closures its file writes, the build adds them up, and every file lays the record out from that sum ([the design](function-rows.md#a-function-field-filled-from-another-file)). `lil_compat::tools_over` keeps the front of loft in loft out of that shape and can go | `a_function_field_holds_the_closures_of_every_file_that_writes_one` and `the_room_for_a_closure_follows_every_edit_of_the_files_that_write_one` in `tests/per_file_carried.rs`: the same answers as the whole build, and after each edit the units of a fresh build | built | built, not run |
| 5q | a written place whose list a function of another file moves (`@FR-E-Place`): the caller's file asks for the form of that place and the owner's file makes it, [on request](#a-list-moved-further-down-gets-its-form-on-request) | guards `a_written_place_is_followed_through_a_function_of_another_file` and `a_place_behind_a_running_key_is_followed_through_a_function_of_another_file`: the lone unit equals its cut | built | built, not run |
| 5s | nothing falls back: a build is whole only where it is asked for (`LOFT_PER_FILE=0`, `--ship`, `--production`), and a file that cannot be built alone stops the build at once with the file, the function and the reason; the test runner likewise | the tests that rest on the fallback today ask for the message; a library with a compile error reads as in a whole build, said once | open | open |
| 5t | a nightly check builds programs of several files three ways (fresh, with each library in a job of its own, whole) and holds them against each other.  It closes this plan: step 13 waits for it to be there and green | no build stops, the units of the first two are the same text, all three print the same; red on the build before `resume_range` was cured; its programs and its time are measured first (the 464 programs of several files in the suite and the libraries take 15 minutes for two of the three ways, five at a time) | open | open |
| 5u | the test files of a package share one state.  A file's header and unit are one and the same for all of them as long as the program's sums (`program.links`, `program.fills`, `program.asks`) agree on its types and forms, so the shared state keeps a unit under those sums, and a test file adds only its own.  A build that leaves no state behind writes no headers, since nothing reads them.  Two runs at once each finish a file under another name and then move it into place, so neither reads half of one | the instructions of `loft test --native` over a package of many test files against `LOFT_PER_FILE=0`; two runs at once give what one gives | open | open |
| 5v | a program under a `[sandbox]` policy is built per file: the program's own job judges every designated function, a library's from the image beside its header ([the design](function-rows.md#a-program-under-a-policy)) | every admission test gives the same refusals, in the same words, per file and whole; a change of the policy builds no library again | open | open |
| 5w | no job opens the source of another file to parse it: a header that is missing or old is brought up to date first, and every user reads headers ([the ways back](function-rows.md#the-ways-back-to-a-librarys-source)) | `LOFT_TRACE_HEADERS=1` names no parsed file other than the job's own, in a fresh build, after an edit and in a `use` circle | open | open |
| 5x | a build first makes the tree of its files, without a header or IR, and then brings each library up to date, lowest first ([the order](function-rows.md#the-order-of-a-build)).  A file is parsed once over the whole build | the tree is the same text from an empty and a full cache, and with one job and eight; `LOFT_TRACE_HEADERS=1` shows each file parsed once; the cost of a first build is measured against today's | open | open |
| 5p | the design [one row per function](function-rows.md): a header holds what a function's own body gives and a term over its callees, and the answers are solved from the headers; validated before 6a, since it would replace 6a and 6b, most of 7 and the audit of 8b | its § What would prove it wrong, claims 1, 2 and 9 first | open | open |
| 5q | a file of a cycle built alone lacks the second form of a function for small numbers (`mk…__rg`, `@FR-R-Range`) that its cut has, where that function calls back into the cycle; the answer is the same, the bytes are not | [the program](probes/range_twin/README.md): `q` alone equals its cut | open | open |
| 5r | the elaborator's files on a circle of calls, each forced alone: 28 of 95 are not their cut, in the four kinds of [what a member of a circle of calls still lacks](#what-a-member-of-a-circle-of-calls-still-lacks) | the census there: every file identical | open | open |
| 6a | how many of the cycle's files have facts that hang on their call cycle, by the condition above | a count over the elaborator's files, with the facts that differ | open | n/a |
| 6b | P4 for an edit of a body: a member whose facts do not hang on the cycle is built alone | a wrapper counts one front end, for a member of a call cycle too; an edit that takes away a fact's only support builds the group, and is red where the condition is not asked; the units equal a fresh whole build's | open | open |
| 7 | P1, and P4 for an edit that moves a header; until then that edit builds its group whole: slower, and exact | the composition matrix, a fact added and a fact removed, from every member; the front ends counted | open | open |
| 8a | `LOFT_PLACE_OVER_PARSED` on by default and removed | the driver's lone jobs run without it | open | open |
| 8b | P3b's rest and P3c: every read of a callee's body | a header line, or a comparison that shows the read does not matter, per site | open | open |
| 8c | each header entry this plan added (`@calls`, `@swept`, `rebind_safe`, `buffer_complete`, `return_class`) is needed | a guard red without it, and its size over `lil_elab`'s headers | open | open |
| 8d | P5: every member of every cycle in loft's tree, from any start and in shuffled order | units equal their cuts; front end, memory and C compile per file against the 2-minute bar | open | step 9 |
| 9 | P6: the elaborator in loft in loft, whole and each file alone | its units equal Rust's; its whole build finishes, with its time (it did not in 50 minutes on 2026-12-24) | n/a | open |
| 10 | the temporary traces `LOFT_TRACE_CLAIMS` and `LOFT_TRACE_WALK_MOVE` removed | no site reads them | open | n/a |
| 11 | § Documentation, every line | `make docs-lint-gate`; each doc read against the code | open | n/a |
| 12 | the feature crossing pass (STABILITY_METHOD.md) | its table, each cell run on both backends | open | open |
| 13 | the plan's close, once 5t is green: the issue's label, `plans/README.md`, @PLN249's open item 4 | the issue closed | open | n/a |

## What a member of a circle of calls still lacks

The driver builds the files of a circle of calls together (`in_call_cycles`, `src/per_file_build.rs`),
so no build of a user meets these. They have to be gone before one member of such a circle is built
alone (6b, 7). The census builds each file alone against the whole build's headers and compares its
unit with its cut:

```bash
probes/census/member_lone.sh LOFT TREE WHOLE OUT FILE [LIB_ARGS…]   # WHOLE: hdr/, u/ and whole.err of one whole build
```

It sets `LOFT_LONE_MEMBER=1` and `LOFT_PLACE_OVER_PARSED=1`; the second lets such a file through
where the compiler refuses it otherwise. Over the 95 files of the elaborator on circles of calls:

| unit against its cut | files |
|---|---|
| identical | 67 |
| differs | 15: `cgen_decode_structure`, `cgen_fn`, `el_dispatch`, `el_ex_append`, `el_ex_binary`, `el_ex_cast`, `el_ex_generic`, `el_ex_link`, `el_ex_loop`, `el_ex_match`, `el_ex_member`, `el_ex_pattern`, `el_ex_place`, `el_ex_slot`, `scope_scan` |
| refused: "a written place whose list a function of another file moves" | 12, below |
| does not compile: "Cannot redefine 'member_read' (already defined at `el_ex_base.loft`)" | 1: `el_ex_tuple`, cured by a new name for one of the two |

The refused files, each with the function its first and only error names. None is a clash of names:

| file | function |
|---|---|
| `el_definitions` | `parse_function` |
| `el_expressions` | `parse_code` |
| `el_ex_assign` | `assignment_inner` |
| `el_ex_base` | `hidden_param` |
| `el_ex_bind` | `is_declared_parameter` |
| `el_ex_closure` | `share_record_cell` |
| `el_ex_instance` | `derive_monomorph_deps` |
| `el_ex_into` | `object_into` |
| `el_ex_key_range` | `key_whole_field` |
| `el_ex_name` | `global_name` |
| `el_ex_return` | `jump_inner` |
| `el_ex_vector` | `keyed_index` |

**Open:**

- **The growth of a callee's own return buffer (`el_ex_binary`).** In `callee_result_borrows` the
  whole build binds the answer of `el::def(…)` to a temp first and copies it, and the file alone does
  not. `src/scopes/link_keep.rs` asks what a call moves: of a callee with a body that includes the
  hidden buffer its answer grows in, of a placed one it is the `@writes` line, which names no hidden
  parameter. The caller reads nothing through that buffer, so the copy is not needed; the cure belongs
  in the reading of the body. No small program shows it yet.
- **The return class of a circle's members (`el_ex_place`).** The classes of a circle are read off
  the bodies as parsed, before the scope pass (`pin_return_classes`, `src/use_analysis.rs`). In the
  whole build a callee off the circle is read as parsed too; a file built alone reads that callee's
  finished class from its header. `fn kept(x: Ex, n: integer) -> Ex { if n > 2 { return ex(Nil, n); } x }`
  may hand on `x` as parsed, and answers a value of its own once the pass has copied `x` out. So
  `g2`, which ends in `r::kept(g3(…), n)`, is `Join` in the whole build and `Owned` alone, and the
  whole build binds its answer with an exchange that is not needed. Generated pairs show it:
  `cycle_pairs.py --shape chains --open chains-open.txt 100 150`, 16 of 51 seeds.
  Tried: the classes of a circle worked out together, as the least answers that agree, each as a
  caller is given it. It closes none of the 16, because the members already agree; what differs is
  the callee outside the circle. Two ways are left, neither tried: pin a circle where the walk, callees
  first, reaches it, so that both builds read finished classes; or carry the class as parsed in the header.
- **The borrows known late (`el_ex_slot`).** It equals its cut with `LOFT_NO_LATE_BORROWS=1` in both
  builds. `el_ex_binary`, `el_ex_generic`, `el_ex_member` and `scope_scan` differ with either switch alone; the
  other nine were not measured with them.

## Goal

A file of a `use` cycle compiles from its own source and its peers' headers into the unit the
whole build cuts for it, byte for byte, so the per-file build's job is one file and every file
of loft's tree meets the 2-minute bar ([PERFORMANCE.md § What makes a slow compile a
bug](../../PERFORMANCE.md#what-makes-a-slow-compile-a-bug)).

## A list moved further down gets its form on request

A form for every function that may move a list, itself or through its calls, is too much C. Over the elaborator's
program:

| which exported functions get a form | functions | share of the C |
|---|---|---|
| those whose own body moves a list of a parameter | 7 | 0.71 % |
| those that move one, themselves or through a call | 309 | 20.5 % |

So a form is made where a caller asks for it. A file notes beside its header (`<file>.hdr.asks`) which place it reaches
through which function of another file, with the type of each key that only the running program knows and the function it
hands on. The function's own file makes the form and notes what the call does to the element. The build goes on until no
file has an ask that is not answered, and a request that no one makes any more takes its form with it
(`src/program_asks.rs`, `src/parser/place_follow/list_forms.rs`).

**Open:** a handed function of a third file that itself moves the list is not followed in any build (#3532).

## Effort + design

- **Effort:** H (P1–P4 are each M; P5 is a census).
- **Design:** ~ — the rule (P1) is stated below and validated on toy cycles; the work-buffer
  reach (P3) is measured, not yet explained.

## Why

A cycle is one job today: every file of it is parsed whenever one is built.  The
self-hosted elaborator is one cycle of 74 files, so an edit of one body reruns the front end
of all of them:

| `el_ex_place` (4997 lines) | wall | user | peak |
|---|---|---|---|
| the whole `lil_elab` emit | 384 s, 419 s | 380 s, 413 s | 2.6 GB |
| today, the file "alone" (its job parses the cycle) | 429 s | 411 s | 1.66 GB |
| prototype: the file parsed, 181 files placed | **43 s** | 41 s | 0.47 GB |

Measured with `LOFT_NO_CACHE=1 LOFT_C_UNITS=1`, load 3–16 on 24 cores, release build.  The
unit's C compile (`cc -O1`) adds 22 s alone and 21 s for the cut, so the file built alone
takes 65 s, under the 2-minute bar.

## What the prototype showed

The probes are in [probes/cycle_member/](probes/cycle_member/): a cycle x → y → z → x where x
declares `Acc` below its `use`, y writes a field of its parameter and z writes it whole.  The
program prints `102 102 4`, and `102 102 5` once z's whole write becomes a field write
(hand-computed; both backends agree).

1. **A cycle member is never built alone today.**  `reachable_headers`
   (`src/parser/imports.rs`) parses every file that uses a parsed file ("uses x, which this
   program parses"), so an "alone" build of a member is the whole cycle, and comparing its unit
   with the cut compares the cut with itself.  `alone.sh LOFT x` shows it: all three files
   parsed, the unit byte-identical.  Every check in this plan traces placement
   (`LOFT_TRACE_HEADERS`) and counts the files parsed.
2. **A peer can be placed over the parsed file.**  With the gate lifted, a placed peer names
   keys of the parsed file that its parse has not reached (`x::Acc`, declared below the `use`).
   Each such key gets the Unknown stub a forward reference makes, and the declaration adopts it.
   With the stubs, x builds with y and z placed, and its `@params` equal the whole build's.
3. **The forced-inline guard cannot see a cycle through a placed body.**  `on_call_cycle`
   (`src/c/mod.rs`) walks bodies through `direct_callees`, and a placed function has none.  The
   frame of `fx` becomes `LOFT_HOT_INLINE` where the cut has `static inline`.  That is the only
   difference in x's unit (`alone.sh LOFT x --place`).  The guard keeps gcc from a miscompile of
   forced inlining around a cycle, so it must see the cycle.
4. **The work-buffer promotion reads bodies too.**  At scale, `el_ex_place` alone with its
   peers placed differs from its cut in 23 functions, each taking MORE hidden work references
   than in the cut (`compound_counted` 7 → 21 parameters, `declaration` 14 → 23).  The trace
   (`LOFT_TRACE_WORK_BUFFER=1`) names the reader: the onward promotion keeps a reference a
   local where "its callee is on a cycle with this function", and in the whole build that
   cycle runs `compound → expression → expression_node → assignment → assignment_inner →
   compound_counted`, through files the alone build placed.  `static_calls`
   (`src/parser/work_buffer.rs`) builds the call graph from bodies, as `on_call_cycle` does,
   so the alone build sees no cycle and promotes the references onward.  Findings 3 and 4
   are one blocker, the call graph read from bodies.
5. **The rounds settle on the whole build's facts only from the bottom.**  After an edit, the
   members are rebuilt one at a time against each other's latest headers (`rounds.sh`):
   - from the stale headers, a fact the edit removed (z's whole write) stays: each member reads
     it from a peer and writes it again, so the cycle keeps a fact nothing supports;
   - when every `@params` and every may-fact (`disturbs`, `whole_ref`: a write or a disturbance
     that might happen) of the cycle restarts at "none", the rounds reach the new whole build's
     facts in three rounds, for an edit that removes the fact and for one that adds it;
   - when the must-facts (`sub_rule_pure`, `appends_only`: a promise that holds) restart at
     "none" as well, they are lost: a must-fact restarts at "holds".
6. **In the toy cycle no parameter fact changes a caller's C**, so its comparisons cannot fail
   through a fact.  [probes/work_buffer/](probes/work_buffer/) is the cell that can:
   `p::sum_sq`'s vector local is a work buffer (`@FR-R-WorkBuffer`) its callers hand it, and
   an edit that gives it a text element removes the buffer and changes `q`'s unit
   (`control.sh`).  It shows two more things.  A header older than its source is never
   placed, even with a newer file time, so a stale fact enters only through a peer whose own
   source did not change: `p` rebuilt against `q`'s header from before the edit takes the
   buffer `q` forwards.  And the rounds keep that buffer however long they run, also with
   every `@params` line dropped: a work buffer is a trailing parameter of the declaration the
   header holds (`headers::declaration`), so restarting a cycle at "none" must drop those
   parameters as well as the key lines.

## The census: every file of the elaborator cycle

`probes/census/member.sh` built each of the 75 files of the elaborator's `use` cycle alone
against the whole build's headers, every other file placed (181 files each time).  The
front ends took 6 to 53 s each (`el_ex_assign` 53 s, `el_ex_place` 43 s), 773 s in all.  With
the unit's C (`cc -O1`: 29 s and 22 s) the two slowest files take 82 s and 65 s, under the
2-minute bar.  A row counts only where the build placed its peers: headers written by another
build of the compiler are not placed, and such a run parses the whole cycle and compares the
cut with itself (`member.sh` prints the count).

| result | files |
|---|---|
| unit byte-identical to its cut | 16 |
| unit differs | 57 |
| refused | 2 (`el_ex_call`, fixed since: B6; `el_types`: B2) |

On @PLN249 B18 (joined from loft#2974's head, e5656729d5), each file built as the driver's
lone job (`probes/census/member_lone.sh`: `LOFT_LONE_MEMBER`, `LOFT_UNIT_USE`, the partners'
mentions in the walk; refusal lifted by `LOFT_PLACE_OVER_PARSED`, 017363710b; a placed
partner the whole walk reads later unread, 93cca15cc8).  These ran on this tree's own
sources.  Earlier rows above ran on `81d204feb3`'s copy of the elaborator.

| file | front end | unit against its cut |
|---|---|---|
| `el_types` | 10 s | identical |
| `el_walk` | 9 s | identical (B5 cured by the join) |
| `el_ex_call` | 11 s | same size; parameter counts equal; 25802 lines differ in variable names (B7); identical with the numbering by the code |
| `el_ex_member` | 18 s | the `__wr` twin gone (B8); 6492 lines differ, names only (B7); identical with the numbering by the code |
| `el_ex_place` | 52 s | 35087 lines differ (276005 built as a plain file alone), names (B7); identical with the numbering by the code |

The whole build on the same tree took 466 s and 2.8 GB.

With the numbering by the code in both builds, all 79 files of the cycle (the SCC of `use`
lines in `selfhost/src` that holds `el_ex_place`) built as lone jobs: every job exits 0 with
the whole build's diagnostics, 7 to 59 s each (`el_ex_assign` 59 s, `el_ex_place` 41 s).  The
whole build took 456 s on the first census and 680 to 730 s on the last two; whether that is
the box's load or the deeper cut of B9 is not measured.

| unit against its cut | files |
|---|---|
| byte-identical | 71, with the return class pinned in both builds (B12, B13); 66 without the pin before B13 |
| a type's number in a `@type` comment only (B4) | 6: `el_buffers`, `el_ex_base`, `el_ex_instance`, `el_ex_match`, `el_headers`, `el_ex_proof` |
| one function's body differs | 2: `el_ex_tuple`, `el_ex_deliver` |

The rows left, with the lines that differ once the name hash is normalised.  Parameter counts and
linkage are equal in every one.  `LOFT_REWRITE_CENSUS_FN` and `LOFT_DECLINE_CENSUS_FN` in
both builds name the rule that fired in one and not the other; neither is diagnosed past what its row says.

| file | lines | function | what differs |
|---|---|---|---|
| `el_ex_tuple` | 4393 | `rewrite_tail_tuple_with_w` | on pass 1 the tail `bt ?? n0` reads as the local `bt` in the cut (`LOFT_TRACE_RETPROMO`: `BlockTail ls=["bt"]`, renamed onto the buffer) and as the call's buffer `__ref_16` alone (bound): alone the placed `boxed_tail_into` already has its hidden buffer on pass 1, in the cut its file is read after this one |
| `el_ex_deliver` | 99832 | `vector_return` | the result clause of `@FR-R-WorkBuffer` promotes 2 work refs in the cut and 1 alone: `admit_result_ref` declines a ref numbered before an argument, and whether a ref was minted in pass 1 or in pass 2 follows which callees were declared (B13) |

What the 57 units and the 2 refusals hold, by blocker:

- **B1a — the call graph read from bodies, closed (fd4f1415ed)** (findings 3 and 4): extra
  hidden work parameters in 380 functions of 47 files, and forced-inline linkage in 26
  functions of 19 files.  A header now carries each function's calls (`@calls`, read
  through `headers::placed_calls` by `static_calls` and the C writer's `direct_callees`; the
  joined form is @PLN249 B18's, which replaced fd4f1415ed's).  Built alone with it,
  `el_ex_place` finds the whole build's call cycles exactly (`LOFT_TRACE_CALL_CYCLES`: one of
  247 functions over 38 files, both builds), and the linkage differences are gone.
- **B1b — the work-buffer pool depends on the round order.**  With the graph equal, the work
  parameters still differed (`compound` 17 in the cut, 9 alone).  Phase B pools a callee's
  work buffers per caller frame by element type (`pooled_work_buffer`), and a pooled ref
  handed to any callee on the caller's call cycle is declined whole.  The whole build gives
  `compound` `builtin_op`'s last ten buffers a round after it promoted the refs it shares with
  `operator_member` and `call_op`; built alone `builtin_op` comes placed with all of them, the
  shared refs meet the cycle at once, and all 26 stay local.  Probe
  ([held/pool-by-cycle.patch](held/pool-by-cycle.patch), `LOFT_POOL_BY_CYCLE=1`): a callee on
  the caller's cycle gets its own pool.  An off-cycle callee sits in an earlier group, final
  before the caller's group runs, so its pool no longer depends on the rounds.  Built as the
  default in 9105765fd9, with a self-call keeping the shared pool (2ce7841697: its buffers are
  the caller's own, and loft#1697's recursion takes the forwarded buffer);
  `LOFT_NO_WORK_BUFFER_POOL_CYCLE=1` shares the one pool again.  With it every
  function of `el_ex_place` and `el_ex_member` takes as many parameters alone as in its cut
  (`compound` 19 and 19).  Splitting a pool only takes sharing away.
- **B7 — the rounds leave residue in the variable table.**  With variables renumbered by first
  use, `el_ex_place` and `el_types` still differ: the cut declares locals the alone unit does
  not, and work-park names carry variable numbers (`loft_wp_n_record_place_write_…_13`
  against `_10`).  Refs a round minted and a later round promoted or retired keep their slots.
  Traced in `el_ex_call`'s `call_args_at` on B18 (`LOFT_VAR_TABLE`): both builds hold the same
  957 variables with the same types, scopes and deps.  Only their order differs, from
  variable 249 on, where the alone build has `__ref_87` before `_elm_39`.  A variable keeps
  the number pass 1 gave it (`Function::work_refs` finds pass 2's `__ref_N` by name), and on
  pass 1 a call to a function the build has not declared yet mints no buffer.  The whole build
  has not declared a callee in a cycle file it parses later; the alone build has declared every
  placed partner from its header.  So pass 1 mints a different count of `__ref`s before each
  site.  The cure is a numbering pass 1 does not decide: renumber a function's variables by
  their pass-2 claims once pass 2 ends, or keep pass 1 from minting a variable pass 2 numbers.
  The first goes for the whole build as well, so every program's C moves (census-diffed).
  Built, the default since step 4a (off: `LOFT_NO_RENUMBER_VARS`; d45091b4b1).  The C writer ranks variables
  by the code (`Cx::c_rank`), and the work refs' head inits and lazy mints stand in pass 2's
  claim order (`Function::work_claim`).  Ranking those by first use in the final body
  instead moved drop hooks in three suite cells that are no cycle members (`@FR-H-Drop`).  With
  the switch on, `el_ex_call` and `el_ex_member` built alone are byte-identical to their cuts.
  The whole suite answers as with it off.  `el_ex_place` needed one rule more.  The whole
  build learns a callee's work buffers in rounds (`patch_callers_in`); built alone, the placed
  partners bring their final signatures and the patch takes fewer rounds.  A pooled buffer an
  earlier round minted for a later site kept that round's claim, so the buffers the patches
  add are claimed where the body first uses each, every round's alike (6b1ec73718).  No small cycle of two files shows B7; the guard is the buffer the number kept
  from the caller (step 4a).
- **B9 — texts and cuts that follow what a build parsed, fixed.**  Found by the 79-file census:
  a file mark whose function the writer dropped left a blank line in the unit
  (`units::by_file`, `el_ex_name`); `Cx::c_rank` ranked the variables a body never reads by
  the type's debug form, which holds definition numbers (`el_diag`); pass 2 found the
  argument pass 1 promoted from a work ref by its name, which differs where pass 1 minted
  fewer refs before the site (`Function::promoted_at_this_site`, under the switch,
  `el_ex_cast`); and a build cut a callee's walk effects at the deepest place it walks
  itself, so a file built alone lost the type of what a callee moves and kept the walk
  table (`build_vector_effect_maps` cuts at `FACT_STEPS` in a build that writes or reads
  headers; `el_ex_for`, `el_ex_generic`).
- **B10 — a rewrite that reads the callee's body, first fact.**  `R-Rebind` declined every
  call of a placed callee (`NO_LOFT_BODY`).  A header now carries `rebind_safe`
  (`rebind_place::rebind_safe_fact`): per parameter, how deep in a chain of callees
  `callee_safe` still answers yes, which `placed_safe` reads back (`el_ex_binary`).  This is
  P3c's class; the rows of the table above are its next sites.
- **B11 — two more answers a callee's body gave.**  `ret_adopt::buffer_complete` (does the
  callee write every field of the buffer it is handed?) is the header fact `buffer_complete`,
  so an element handed to a placed callee as its buffer loses its prefill alone as in the
  whole build (`el_walk_replace`).  And `literal_moves_in` counted a bind from a call as an
  owning one only where the callee's code was read: a callee bodied elsewhere counts too, so
  the literal's buffer hands its store on and no witness is paired (`el_ex_store`).
- **B12 — the promoted locals' order, fixed; a return class that depends on when it is
  asked, open.**  Phase A promoted a function's work-buffer locals in variable-number order,
  and the numbers follow what the build parsed before: under the switch
  `order_promoted` puts them, variables and hidden attributes together, in the order the
  body first names them (`el_ex_if`: 116 lines to 8).
  Open: the scope pass asks a callee's return class (`use_analysis::return_ownership`) of
  the body as it stands at that moment, and the pass goes file by file, so the answer
  follows how many of the callee's own callees the pass has reached.  Measured on the whole
  build of the elaborator, over the 1782 uniquely named callees a bind asks about: 42 were
  answered other than the class the header records at the end of the build, 124 have a class
  as parsed that is not the final one, and about 25 were answered two ways by two callers
  (`compound`: owned 4 times, a join of unknown base 9 times).  One value in a header
  cannot give a file built alone both answers.  `el_ex_into` is this.
  The cure, the default since step 4a (off: `LOFT_NO_PIN_RETURN_CLASS`):
  `use_analysis::pin_return_classes` takes the class of each function on a circle of calls
  through more than one file off its body as the parser left it when the scope pass starts,
  and until the pass ends every ask answers that class; a header carries it as the fact
  `return_class`, which a placed callee answers.  The pass walks callees first, so every
  other callee is done when it is asked, and its settled body gives the better class.
  Such a function keeps that class after the pass; every other body answers again.
  Open: the settled class makes a few more stores than the parsed one in six cells, so a class
  better than both exists: `a-binding-from-a-value-branch-copies-the-arm-it-takes`,
  `a-function-answers-the-value-its-return-or-its-tail-names`,
  `a-returned-branch-binds-each-arm-when-one-arm-is-a-literal-or-a-chain`,
  `3614b-a-fresh-answer-passes-up-a-circle-that-may-lend`,
  `a-returned-arm-borrowing-a-lifted-argument-beside-an-arm-borrowing-a-parameter-is-copied` and
  `a-call-handed-the-callers-own-return-buffer-is-not-adopted`.
  Measured: the census reads 68 identical with the
  pin in both builds (`el_ex_into`, `el_ex_assign`), no row worse, every job exit 0; the
  whole suite in both modes fails the same cells with the pin on and off, and the pin does
  change answers in suite-sized programs (1 of 15 `R-Reuse`/`R-Rebind` cells by
  `LOFT_TRACE_RETOWN`).  Not pinned: a moved variant the pass makes, and what the parser
  asks before the pass.
- **B13 — four orders and tests that followed the variable numbers or a callee's body.**
  Each part of the numbering by the code unless it says otherwise.
  - A work ref pass 2 never claimed stood among the head inits by its number:
    `order_head_work_inits` now places it where the body first names it.
  - Phase A wrote each promoted local's entry stash and witness in promotion order, which
    is number order: `order_entry_stashes` puts the stashes, the witnesses' inits and their
    claims in first-use order (`el_ex_if`).
  - `scopes::check` moved the confined backings' null inits in number order: now latest
    used first.
  - Not under the switch: `@FR-R-Rebind`'s child hand-off read the callee's body
    (`is_loft_fn`, the buffer's type off its variable); a callee placed with
    `FACT_REBIND_SAFE` passes, its buffer type read off the hidden attribute (`el_ex_base`).
  - Not under the switch: the pass-2 rebuild of a local's deps from a call
    (`rebuild_call_deps`) asked whether the callee has a body; a placed callee has, where
    the whole program's walk read it before this body (`read_later`)
    (`el_ex_pattern`, `el_ex_loop`: a local kept a dep, so its null init was hoisted ahead
    of a statement and its release moved).
  `el_ex_deliver`: a local that becomes a buffer takes a new number past the arguments
  (`past_arguments`), in every build, so no number test decides an admission.
- **B8 — a text work buffer and one parameter fewer.**  Built alone, `el_ex_member`'s
  `parse_unfillable` takes a `loft_text *` work buffer its cut does not, and `el_ex_call`'s
  `call_args_at` takes 18 parameters against 19.  `call_args_at`'s half is traced
  (`LOFT_TRACE_RR`, which names the condition that keeps a local off the return buffer).
  Its first tail call, `el_ex_generic::arity_error_result`, is in a peer file the whole
  walk reads after `el_ex_call`.  The whole build answers `unresolved_bind` on pass 1
  (`unread_call_buffers`: the callee's body is unread) and binds the work ref `__ref_3` to
  `__retbuf`.  Alone, the placed callee counts as read, so `__ref_3` is renamed onto the
  buffer and becomes argument 23.  Then the local `call_arg_syn` (variable 7) is "numbered
  before an argument" and keeps its store instead of becoming a caller buffer.  The cure is
  @PLN249 B18's notion: `Parser::body_unread` answers yes as well for a placed function the
  whole walk reads later (`walks_later`), as B18's `row_of` already does.  It lands after
  the join, where that walk exists.
  `parse_unfillable`'s text buffer has a cause of the same kind (`LOFT_TRET_TRACE`).  Its
  tail calls `parse_unfillable_in`, declared below it, and the text return takes a buffer
  only when that callee's row is final.  The whole build walks the two in one group of the
  call cycle, in source order, so the row is late.  Alone, the placed peer brings no
  mentions, so the callee is walked first and its row is final.  `probes/walk_order/run.sh`
  reproduces it in a two-file toy: alone, `pu` takes a `loft_text *a2` its cut does not.
  @PLN249 B18's ae7c220c94 walks a lone job's placed partners from their headers'
  mentions, which is the cure.  Once B18 has joined, the toy becomes a per-file guard.
- **B2 — a function stub is never adopted, closed (fd4f1415ed).**  `el_types` declares `base`
  below its `use`; the Unknown stub `n_base` was not taken over by the `pub fn`, and 26 calls
  failed.  `Data::add_fn` now adopts it in place, as a type declaration does; `el_types`
  builds alone with the whole build's diagnostics.
- **B3 — a variant a caller asks for lands in the callee's unit.**  `el_ex_member`'s cut
  holds `argument_view@cp4`, the copy variant `variants::copy_variant` makes when a caller
  needs the third parameter answered by a copy; built alone, the callers are in placed files
  and nothing asks for it.  The alone unit holds a `__wr` work twin of `parse_unfillable`
  (`c::body::transient::work_twin`) the cut does not: a variant asked for by a call that
  differs, likely through B1.  A per-file build without a cycle keeps a variant out of
  another file's unit: a build that writes or reads headers takes a variant only of a callee
  of the caller's own file (`variants::in_reach`, @PLN249 B16).  A two-file toy
  (`u = a::pick(t, 1)`, a run-time join) checks it: the whole build writing headers and
  each file alone call the shared `n_pick`.  Only a build without headers makes
  `n_pick_cp1`.  So `argument_view@cp4`'s caller is in `el_ex_member` itself, and its
  decision differs alone; that is re-measured once B18's walk is joined.
- **B4 — fixed (step 2): a type's number in its name.**  A comment line names `vector<Group>#10329` in the
  cut and `#12008` alone (`el_buffers`); 14 such names program-wide, and the `main__` type
  comments differ in 20 files.
- **B5 — what the program has once lands in its first unit.**  `el_walk` alone holds the
  ``[c] shim`` comment of the `crt` package, which the cut puts elsewhere.  @PLN249's
  3a5877f104 (branch `firewall02-pln250`, in the join) sends a library's directive comment
  to the shared unit with its directives; re-measured after the join.
- **B6 — fixed: a `dead_at` pair the header leaves out read as live.**  `el_ex_call` alone
  refused three calls the whole build accepts.  The `dead_at` fact names only the places that
  can hold the element, and a caller of a placed callee read a missing pair as a live element.
  This was not about cycles: today's per-file build refused such a program on the run after an
  edit.  Fixed in `param_dead_at_disturbance` and its loft-in-loft twin (e6f4aa33b6); the same
  check lifted an older over-refusal on both backends (the suite cell
  `an-element-live-across-a-callees-growth-of-a-field-that-cannot-hold-it-is-accepted`).
  `el_ex_call` now builds alone, its diagnostics the whole build's.

Facts of the harness, not blockers: a header names the files it uses by absolute path, so a
build that copies the sources reads none of them; a function's C name hashes its file's name
relative to the program's roots, so an alone build's entry file must sit where the program's
does (the driver hands a worker `LOFT_SOURCE_ROOTS`); and the `LOFT_C_UNITS=1` file holds
every unit with its own runtime, so it compiles only unit by unit.

## The rule (P1)

A cycle's facts are the least fixpoint over its members' headers: an edited cycle restarts its
may-facts at "none" and its must-facts at "holds", and its members are rebuilt until no header
line a member read has moved.  The whole build computes the same fixpoint in one walk (the
parameter facts since `7027b3fe66`), so unit == cut holds (`@FR-F-Order`).  A programmer
predicts it with one sentence: a file of a cycle compiles as if the whole cycle were compiled.

## Composition matrix

| axis | cells |
|---|---|
| cycle length | 2, 3, 5 files |
| fact path | across one edge, two edges, and back to the file itself |
| edit | a fact added; a fact removed; a body changed that moves no fact |
| declaration order | a type, a variant, a generic and a method declared below the `use` |
| fact kind | a may-fact (`disturbs`, a parameter write), a must-fact (`appends_only`) |
| entry | the cycle reached from each member in turn |
| backend | interpreter output and C unit, on every cell |

## Sub-arcs

| Item | Source | Verify | Status |
|---|---|---|---|
| **P0** — the probe that can fail | finding 6 | [probes/work_buffer/control.sh](probes/work_buffer/control.sh): `q`'s unit differs between the old and new whole builds; `p` against `q`'s pre-edit header differs from its new cut | Built |
| **P1** — the rule | § The rule | `@FR-F-Order` extended, a `@C` decision with its guard; `rounds.sh LOFT add --bottom-may` and `remove --bottom-may` reach the new whole facts; `--bottom-all` loses the must-facts (the rule's two halves each go red alone); `control.sh` step 4 reaches the new cut once the restart drops the cycle's work-buffer parameters (finding 6) | Open |
| **P2** — a peer placed over a parsed file | findings 1, 2 | `alone.sh LOFT <m> --place` for every member of the probe and of the matrix: no peer parsed, a stub per key named early, `@params`/`@fact` equal the whole build's; a stub left out fails with "no definition of x::Acc"; a function declared below the `use` adopts its stub (B2: `el_types` builds) | Built behind `LOFT_PLACE_OVER_PARSED` (fd4f1415ed) |
| **P3a** — `@calls` | B1a | `direct_callees` and `static_calls` read a placed function's callees from its header: `a_cycle_member_built_alone_finds_the_cycle_of_calls_through_its_placed_peer` (both members' units byte-identical to their cuts; falsified with the calls dropped); `el_ex_place`'s call cycles equal the whole build's | Built (fd4f1415ed) |
| **P3a′** — the pool and the rounds | B1b, B7, B8 | the whole build's work parameters a function of the final call graph and its callees' final buffers: [held/pool-by-cycle.patch](held/pool-by-cycle.patch) made the counts equal; the lone job walks as the whole build does (`a_lone_member_of_a_call_cycle_walks_its_bodies_as_the_whole_build_does`, `a_lone_member_reads_a_partner_the_whole_walk_reads_later_as_unread`); the residue (B7) needs the rounds to leave canonical numbering; every program's C census-diffed before it ships, since the whole build's C moves | Pool built (9105765fd9, 2ce7841697); B8 built (017363710b, 93cca15cc8); B7 open |
| **P3b** — names the program numbers | B3, B4, B5 | a function the compiler makes, a type's name and a program-level comment are the same whatever else the program holds: `el_ex_member`, `el_buffers` and `el_walk` alone equal their cuts | Open |
| **P3c** — every other body reader | — | the scope pass and the C writer audited for reads of a callee's body; each gets a header line or a byte comparison that shows it does not matter | Open |
| **P4** — the driver | @PLN249 B10 | one job per file; an edited cycle reset as in P1, its members queued until no header line read moves; a compiler wrapper counts the front-end runs of a body-only edit (1) and of a fact-moving one (the members that read it) | Open |
| **P5** — every cycle in loft's tree | @PLN249 `unit_alone.py` | every member of every cycle (the elaborator, each library's): placement traced, unit equals cut, front end and C compile timed under load against 2 minutes | Open |
| **P6** — loft-in-loft | CLAUDE.md | loft in loft writes the same C unit as Rust for each single file: `probes/lil/units.sh` (a whole build, file by file) and `probes/lil/alone.sh` (a lone job) on the cycle probe, then on the elaborator; `lil_check` on the programs each port touches | Open: the probe's whole build is identical in its units, its `.hdr.keys` are not; the lone job is not built |

## Phase ordering

P0 first: without a cell that a stale fact turns red, every later comparison of the toy cycle
passes by construction.  P1 and P2 go together, since the rule is checked on placed builds.
P3a before P5 (it is a correctness guard); P3b found by sentinel before it is designed.  P4
once P1–P3 hold on the matrix; P5 is the census; P6 follows each Rust phase.

## Open design questions

1. Is the restart of P1 per cycle, or per strongly connected set of the facts' call graph
   inside it?  The per-cycle reset reruns every member of a 74-file cycle after an edit that
   moves one fact; a finer reset reruns only the members the fact reaches.
2. Does `@calls` carry callees by key only, or also the call kind the forced-inline guard and
   the work-buffer count need?

## Cross-arc dependencies

- **@PLN249** — the per-file build: headers, placement, the driver (B10) and `unit_alone.py`.
  Its B18 (branch `firewall02-pln250`) builds a member of a `use` cycle alone where no call
  cycle crosses files, from a key-based `@calls` line of its own, and builds the files of a
  cross-file call cycle as a group.  Where the two overlap (the `@calls` line,
  `Data::calls_elsewhere`, the driver's lone plan) B18's side is kept; this plan's part is
  the member of a cross-file call cycle built alone.
  Its open item 4 points here.
- **@PLN250** — the header sweep: a member's unit equals its cut only once no body is read
  before every header (`@FR-F-Order`).
- **@PLN251** — the front end in strata: P3's header lines are facts a stratum publishes.
- **@PLN91, @PLN242** — every change also in loft-in-loft (P6).

## Documentation

- `SPLIT_BUILD.md` — "Why a file built apart equals its cut": a cycle member too, and the rule
  of P1.
- `formal/` — `@FR-F-Order` extended to a cycle built a file at a time; the `@C` decision.
- `PERFORMANCE.md` — the elaborator's per-file times against the bar.
- `CHANGELOG.md` — an edit inside a `use` cycle rebuilds one file.
- @PLN249's README — open item 4 closed with a link here.

## See also

- [@PLN249 README](../249-per-file-compile/README.md) — open item 4, B7, B10.
- [SPLIT_BUILD.md](../../SPLIT_BUILD.md) — one unit per file.
- [@PLN253](https://github.com/loft-lang/plans/issues/253) — this plan's issue.
