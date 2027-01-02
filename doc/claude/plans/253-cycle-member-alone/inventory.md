# What the code does against the strict rules

The open work of [the strict rules](strict-rules.md), read from the code: nothing here is cured yet.  Each place is given
by its routine, since line numbers move.  Rust is `src/`, loft in loft is `selfhost/src/` unless another
directory is named.  **S3, S6 and S7 are built in loft only**, for they change no answer; the Rust column counts them.

## The rules

| # | What breaks the rule | Rust | Loft in loft |
|---|---|---|---|
| S1 | no tree is made first: the driver knows the files from the headers of the last build, and a new library is found while a job parses | `per_file_build.rs`: `ordered_groups`, `in_call_cycles`, `start_over` | `lil_per_file.loft`: the same three |
| S1 | a file without `use` gets its libraries from words met while it is parsed; a word that a loaded file defines is no trigger, so the order of the files may count | `parser/imports.rs`: `trigger_map`; `parser/call_forms.rs`: `written_def` | `el_headers.loft` |
| S2 | the program's own job meets a missing header, and the driver then starts over | `per_file.rs`: `misses_library` | `lil_per_file.loft`: `misses_library` |
| S3 | a file is built again for what another file asks of it, once for each file such a call goes through | `per_file_build.rs`: `open_asks`; `program_asks.rs` | `lil_per_file.loft`: the round in `prepare_libraries`; `program_asks.loft` |
| S3 | a file is built again after the layout of a type moved | `Layouts::Moved`, `run_again(false, false)` of `main.rs` | `lil_per_file.loft`: `layouts_moved` |
| S3 | the program is parsed once more for a whole build | see S9 | see S9 |
| S4 | a library's source is parsed where its header is missing or old, where a policy is set, and where a file it uses is parsed | `parser/imports.rs`: `place_at`, `place_file`, `reachable_headers` | `el_headers.loft`: `try_place_library`, `unfit` |
| S5 | `@calls`: for each function, the functions it calls | `headers.rs`: `written_callees`, `placed_calls`; read by `in_call_cycles`, `work_buffer.rs`, `c/mod.rs` | `header_write.loft`: `written_callees`; read by `lil_per_file.loft` |
| S6 | the IR of every function stays until the process ends | the whole compiler | the same |
| S7 | written C is read again: for linkage and names, for parts, for the tail, for tidying, for line numbers | `c/units.rs`, `split.rs`, `tidy.rs`, `tail.rs`, `link.rs`, and in `c/mod.rs` `strip_safepoints`, `walk_frame`, `resolve_line_resets`, `written_for_program` | `lib/loft_cgen`: `cgen_tidy.loft`, `cgen_text.loft` and their callers |
| S8 | a question to a function is carried on to the functions it calls, also round a circle | `use_analysis.rs`: `hands_to_a_value_call`; `place_follow/list_forms.rs`: `calls_on_to`, `goes_round` | `scope_call_writes.loft`: `hands_to_a_value_call`; `el_place_fixup.loft`: the same two |
| S8 | which functions a closure value runs is followed through the calls it is handed to, for the writes that end a pattern capture (issue #3777); in doubt the capture is copied | `scopes/closure_reach.rs`: `run_by`, `run_inside` | `scope_closure_reach.loft`: the same two |
| S8 | whether a function can take its `&` parameters as places in a store is asked of the functions it hands them to (`no_place_form`); wanted: each function its own fact, and one flat sum for a circle | `c/place_form.rs`: `refuses` | `opt_mixed_link.loft`: `refuses` |
| S8 | files of one circle of calls are built together, and a member built alone is refused | `in_call_cycles`; `parser/imports.rs`: `refuse_lone_cycles` | `in_call_cycles`; `el_headers.loft`: `refuse_lone_cycles` |
| S9 | a library file that names a module or a type only its loader gives, without a `use`, starts the build from an empty state | `per_file_build.rs`: `start_over` after `misses_loader` | `lil_per_file.loft`: the same |
| S9 | a program under a `[sandbox]` policy is built whole | `main.rs`, `test_runner.rs` | `lil_cli.loft`, `lil_native_tests.loft` |
| S10 | nothing known | | |
| S11 | the compiler's own files use each other (278 of the 509 of the elaborator, in 11 groups); a program may do the same | nothing refuses it | the same |
| S11 | a program's own file that its library uses has two names, `main` and its own; the second run of such a pair can fail (loft#3757, whose pair becomes a cell of the refusal) | `headers.rs`: `files_of` | `header_write.loft` |
| S12 | a type's layout follows from the program that uses it, and a library is then built again for it | `Stores::finish`, `Layouts::Moved`, `program_layouts.rs` | `lil_per_file.loft`: `layouts_moved`; `program_layouts.loft` |
| S12 | a function field gets its layout from the closures every file writes into it (`program.fills`) | `program_fills.rs`, `parser/field_fills.rs` | `program_fills.loft`, `el_field_fills.loft` |
| S12 | a second form decides an answer | the table below | the same forms |

The register of answers around a circle ([function-rows.md](function-rows.md#the-register-what-is-assumed-on-a-circle))
holds S8 question by question.

## The second forms of a function

**Made for the answer**: goes, and becomes the one body that takes a hidden value (S12).  **Made for the release**:
which body runs decides who frees a store, so that nothing is asked while the program runs.  The rule does not name this kind;
it is listed apart for the owner.  **Made for speed**: stays, inside its file.

The last column counts the functions that have such a form in the C of the compiler in loft (691 files, 27,297
functions).  It says how much code hangs on a form, not how many programs need it.

### Made for the answer

| Form | What it does | Made by | Across files | Count |
|---|---|---|---|---|
| `<f>@pl_…` | moves the position of a place the caller writes or walks, where `f` moves its list | `place_follow/list_forms.rs` · `el_place_fixup.loft`, `el_place_list_form.loft` | asked of the owner's file, in rounds: **`program_asks.rs` and `program_asks.loft` go with it** | 0 |
| `<f>@pf_…` | the same, for a lambda or an instance in the caller's own file, and for `sort` | `place_follow.rs`, `place_follow/sorts.rs` · `el_place_fixup.loft`, `el_place_sort.loft` | no | 0 |
| `<f>@wf<p>`, `@wfk<p>` | moves the index of a walk of the caller | `walk_follow.rs` · `el_walk_places.loft` | no: a walk over a call into another file copies | 0 |
| `<f>@ix<p>_<n>` | takes an element handed with its list as an index | `scopes/by_index.rs` · `scope_by_index.loft` | **breaks the second build, see below** | 0 |
| `<f>@pl`, `<f>@At` | hands out the positions a `-> &T` answer was found by, and finds it again | `place_links.rs` · `el_place_fixup.loft` | made unasked for each function another file can call | 6 |
| `<f>@st<mask>` | takes a `&text` that lies in a store | `store_text.rs` · `el_store_text.loft` | each file that calls it holds a copy | 0 |
| a group version | takes a member of a linked group as `&` | `group_versions.rs` · `el_group_versions.loft` | each file that calls it holds a copy | not counted |
| `__arm_<n>` | the body of an arm of `parallel` | `arm_bodies.rs` · `scope_arm_bodies.loft` | no: an arm is a part of its function, no second form of one | 0 |

**An element handed with its list to a function of another file.**  `lib::spawn(v[1], v)`, with `&Rec` and a list it
grows, runs right on the first `--native` run and is refused on the second run of the unchanged program (loft#3755):
the form can only be made while the body is there.

### Made for the release

| Form | What it does | Made by | Count |
|---|---|---|---|
| `<f>@mv<mask>` | owns the records it is handed and frees them | `variants.rs` · `scope_variants.loft` | 5 |
| `<f>@cp<mask>` | answers a copy where `f` would answer its parameter | the same | 265 |
| `<f>@vo` and the value bodies | the body a function value calls, which answers in the caller's room | the same | 0 |
| a written answer, a written release | hands a closure written to a `&` parameter to the caller, or frees the one it replaces | `written_answers.rs`, `written_releases.rs` · `scope_written_answers.loft`, `scope_written_releases.loft` | not counted |
| the copy of a factory's closure | makes a closure the caller owns | `closure_copy.rs` · `scope_closure_copy.loft` | not counted |

**`@cp`, counted.**  What the plain body of each of the 265 functions answers.  A script read the written C without
following the paths one by one; the 64 it could not place were read in the source:

| What the plain body answers | Functions |
|---|---|
| (a) a parameter, a part of one, or null on every path | 3: `a_value`, `dest_of`, `find_loop_coll` |
| (b) a parameter on some paths, a new value on others | 260 |
| not settled: `store_temp_type`, `shape` | 2 |

- The usual shape is a rewrite that gives the node back where nothing changed: `return n;` at the top, a new node at
  the end.  The caller cannot know which of the two it got.
- For 38 of them the program holds no plain body at all: every caller takes the copy.
- **A caller in another file never gets `@cp`** (`variants.rs`: `in_reach`).  It calls the plain body, compares while the
  program runs whether the answer lies in the store of its argument, and copies it if so (`t1.store_nr == v0_a.store_nr`).
  The answer is the same; the test is one of the kind [RUNTIME_LIFETIME.md](../../RUNTIME_LIFETIME.md) wants gone.

**One body instead of two, checked by hand.**  The caller always hands in a room that it owns and releases, and a
hidden value that says whether it keeps the answer.  A new value is built in the room.  A parameter is copied into the
room where the caller keeps the answer, and answered as its own place where the caller only reads.  The hidden value
decides a copy, never a release.  Nothing is built; the programs in [`probes/caller_room/`](probes/caller_room/) write
each shape out in loft, beside the form of today, and answer the same on both backends:

| Shape | Result |
|---|---|
| (a) the parameter unchanged, or a new value; a caller that keeps, one that reads | holds |
| (b) recursion, the inner answer is a part of the new value | holds, and the room has to be the slot the part will stand in |
| (c) an answer that may be null | holds; the room says `null` itself |
| (d) a type with a drop hook | holds: a room left empty runs no hook |
| (e) the parameter changes while the answer is still used | the caller has to ask for a copy |

- **(b), whose room.**  A chain of 1,600 nodes, `--native`: 522 ms today, 802 ms when each inner call gets a room of its
  own (every level copies twice), 1 ms when the inner call builds in the slot.  A rewrite that answers its parameter when
  no part changed learns that only after the parts are made.  Its parts stand in a list of its own first, and that list is
  handed to the new node whole.
- **(d), counted.**  Without a copy hook the type cannot be answered from a parameter at all: `copy-of-droppable` refuses
  it.  With one, a caller that keeps runs the hooks of today.  A caller that only reads runs one copy and one drop fewer,
  so the count would change for a program that watches them.  **Default: a type with a drop hook always gets the copy**,
  and the count stays.
- **(e).**  "Only reads" is a statement about the whole time the answer is used, not about the call.  **Default: it counts only
  where the compiler can show that the parameter does not change while the answer is used; else the caller asks for the
  copy.**
- **The price**, per call, `--native`: a caller that reads an answered parameter 85 ns today and 5 ns with the room; one that
  keeps it 90 and 88.  A new value is 30 and 94, because the hand-written form copies the new value into the room; the
  compiler would build it there.  That number has to be measured before this is built.  An unused room is `null` and makes no store.
- **Not known:** the cost on the largest of the 265.  In a check of `el_ir.loft` by the port their own code is 0.02% of the
  time.  The copies of the whole program are about half of it, and the profile does not say who asked for them.

The others, by the same question:

- `@mv`: the parameter comes back on some paths, or never; the caller's old record has to be freed in both cases.  (b).
- Value bodies: (b), and the caller does not know which function it calls.
- A written answer: neither.  The function answers nothing; the form hands out what it wrote, so that the caller sees it.
- A written release: neither.  Whether the write happens is known only while the program runs, and only the callee is there.
- The copy of a factory's closure: (b), for a function that answers its closure on one path and its own on another.

### Made for where an argument lies

| Form | What it does | Made by |
|---|---|---|
| `_pl<mask>` in C | takes a `&` parameter of a plain value as a store place, where the caller hands a field or an element | `c/place_form.rs` · `cgen_place.loft` |

It decides no answer: the same body writes the same variable, and only the C type of the address differs, as a `&`
parameter is a C pointer and a field may move while the callee runs.  Within a file each call asks for the parameters
it needs.  Between files there is one such form, every `&` parameter of a plain value a store place, and the
function's own file writes it, asked or not.  A variable handed over beside a field lies in a record of the caller's
for that call, which the caller releases.

### Made for speed

| Form | Rule | Count |
|---|---|---|
| `<f>@ln<mask>`, `<f>@lp<mask>` | `@FR-R-LentAnswer` | 5 |
| `__given_<f>` | `@FR-R-PureReuse` | 2 |
| `<f>@hs` | `@FR-R-HostStore` | 3 |
| `_tuple`, and `_in` beside it | `@FR-R-ValueRecord`, `@FR-R-Escape` | 45, 311 |
| `__inv`, `__nk`, `__kh` | `@FR-R-Inputs`, `@FR-R-HandOver`, `@FR-R-Header` | 160, 0, 2 |
| `__nn`, `__rg` | `@FR-R-NonSentinelParam`, `@FR-R-RangedCall` | 57, 45 |
| `__ap`, `__d` | `@FR-R-AppendTwin`, `@FR-R-Destination` | 118, 0 |
| `__dv` | `@FR-R-DecodeView` | 881 |
| `__apr`, `__apv`, `__vf` | `@FR-R-Apart`, `@FR-R-Version` | 0, 0, 0 |

The IR forms of this table are made from a body, so one whose function stands in another file is not made there.  The C forms
are static functions of the unit that calls them.

## Switches

`LOFT_NO_CALLEE_DISTURB` still decides answers, but two programs it used to change are now also held by the walk that
follows its element (`LOFT_NO_WALK_CALL_FOLLOW`); each fails only with both set.  It is not one that can go.

## What holds the parser's files together

61 files of the parser (108,000 lines) reach each other by their `use` lines; 89 before the moves of closed sets, 146
before the first move.  370 functions, 46,600 lines, call each other around through several files.  All else can move.
Counted from the text by `probes/call_circles.py` (`--list` names the functions); a function held in a value or called
as a method is not seen.

**To decide: may four functions be handed down?**  The lower file then gets the function as a value and no longer names
the file it is in.  With these four, every circle that is left is under 3,100 lines and fits in one file, so moves can do
the rest and the group is gone.  With none of them, the 46,600 lines stay one group, however the files are cut.

| Function | The question it answers | Named by | The largest circles left, in lines |
|---|---|---|---|
| none | | | 46,500 |
| `expression` | what does the expression inside this one mean | 120 functions | 11,400 and 5,200 |
| and `call_args` | does each argument fit its parameter | 24 | 7,800 and 5,200 |
| and `fields_at` | what fills each field of this record | 9 | 5,200 and 3,000 |
| and `assignment_inner` | what does this write do to its place | 3 | 3,000 and 2,200 |

The price of one call, measured on the trial: 52 instructions become 136 with `--native`, 17 become 24 with `--ship`.
What that adds to a whole build is not measured: it needs `expression` handed down once.

**No decision needed, by moves:**

| Kind | Functions | What takes it out |
|---|---|---|
| Which file does this name come from (`use` lines, libraries) | 9 in 3 files, 460 lines | one file |
| Is this value there, and does it fit (`stored`, `convert_store`, `presence`) | 7 in 5 files, 520 lines | one file |
| What does a tag read (`tag_leaves`, `read_through_tag`) | 2 in 2 files, 120 lines | one file |
| Files that hold no function of a circle | `el_headers`, `el_def_types`, `el_ex_place_record`, `el_ex_record_answers`, `el_ex_instance_rewrite`, `el_held_args` | what they need goes below them |
| Files with a few such functions beside much other work (`el_dispatch`, `el_ex_link`, `el_convert`, `el_definitions`) | 1 or 2 each | the other work goes to a file below |

These go on now.  By estimate they take about ten files out, and fewer lines are built together.

**After the decision, by moves:** patterns (16 functions, 2,200 lines) in one file, statements and blocks (4) in one file,
and the defaults and discharges (pairs) each beside their caller.

**A fact asked once and stored** takes none of them out: each of the four answers for one place in the source, with
the variables known at that place.
