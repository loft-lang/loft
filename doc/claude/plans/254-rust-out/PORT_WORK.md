# The port's next work, in order

One list for whoever works on the port, so a part can be taken at once.  A part is done when it
is pushed; take the parts in this order, and inside a part the rows in theirs.  Remove a row in
the commit that ends it.  The goal behind all of it is [README § The switch](README.md).

**Before you start, and before each new part: move to the current base.**

```bash
git status --short                         # commit your own work first; nothing may be left open
git fetch origin
python3 scripts/integration.py update      # merges origin/integration-ready, moves the suite to its pin
```

- It is a merge, never a rebase: the receipts of the tests name commits (`@falsified-at`), and a rebase
  gives those other names.  A branch without commits of its own simply moves forward.
- The base is `integration-ready` as it stands when you fetch it.
- Before you cure a shape, look whether `origin/tuxedo-merger` has it already:
  `git log --oneline HEAD..origin/tuxedo-merger -- <the files you will change>`.
- The same command fetches loft and the check tools of that base ready built (Linux x86_64).  Build none
  of them for the base; a tool is built only once you have changed what it is made of.
- At a conflict it stops with the list: solve those, `git add` them and run it again.  Not `main`: that
  branch is behind this one.

Where this file is newer on the branch `tuxedo-merger`, that one counts:
`git show origin/tuxedo-merger:doc/claude/plans/254-rust-out/PORT_WORK.md`.  How to read the results of
the checks: [LOFT_IN_LOFT_WORKFLOW.md](../../LOFT_IN_LOFT_WORKFLOW.md).

**This is the highest priority of the project (owner): [the list before the Rust can go](README.md#the-list-before-the-rust-can-go).**
Work fully on L3 of it, then L4; L2 is with the speed work.  The rows below stand in that order: what keeps the port from building itself and its wrong answers, then the
same C, then the rest.  Claim no other issue; one you find is filed and left free.

## Who takes what

Two hands work from this file, so each part has one name (`cloud-no-rust` has its order in
[its own file](../../work/cloud-no-rust.md)).  A part without your name is not yours, also
when it looks free; an issue is claimed first (`scripts/claim.py take <n>`), and one that is claimed is left.

**Your first step of row 3b is joined**, with its cell.  On `tuxedo-merger` many functions of the parser stand in other files, with
bodies unchanged: `body_tail` is `el_ir_ask::body_tail` there.  The new files are `el_ir_ask`, `el_layout_ask`, `el_walk_ask`, `el_overloads`, `el_closure_slots`,
`el_captures`, `el_field_places`, `el_field_read`, `el_field_write`, `el_group_ask`, `el_deliver_ask`, `el_return_buffer`, `el_tuple_copy` and
`el_arm_owner`.  So offer a change in `el_*` small and soon, and after a merge call a moved function by its new file.

| Order for `tuxedo-porter` | Work | Done when |
|---|---|---|
| 0, before anything else | **Build your tools again after you merge `integration-ready`.**  A loft of an earlier state of the line lost the items of a list inside an element, as in `s = [Ins { items: [w(e), w(e)] }]`, so a tool it built answers wrong without a word; the cure is in `integration-ready`.  **Your offer that takes the other stages out of `lil_middle` (275 modules in place of 526) is wanted, and does not join yet: it writes about fifteen routines a second time.**  `rh_deps` and `ka_deps` are `el_types::deps`, `rh_peel_link`, `rh_is_pointer` and `rh_projection_op` stand in `el_types` and `el_ex_base`, and nine routines of `el_buffer_exits` stand in `scope_buffer_exits` as well.  A routine has one home (owner).  So: (1) make `el_types` a file at the bottom.  Above it, it uses only `lay_out_late`, `lay_out_late_enum`, `lay_out_open_instance` and `NO_TYPE` of `el_schema` and `linked_record` of `el_ex_substitute`; the functions that need those move up to them.  Then a `scope_*` file uses `el_types` itself and the copies go.  `projection_op` goes to a file below both.  (2) The nine of the buffer exits stand once, in `scope_buffer_exits`: what the elaborator knows more (which rows are not final) it hands in, as your `not_final` does, and `el_buffer_exits` keeps only what asks the rows.  The loop you saw growing in `el_loop_walk::decide` is a fault of the runtime, #3752, and is being cured there: do not write around it. How files are cut: [untangling.md](../253-cycle-member-alone/untangling.md) | no routine stands twice, the modules of each tool counted before and after, and the same C |
| 1a, directly after row 0 | **Your first step, each source parsed once, is joined.**  One thing of it is owed first: `test_lil_elab_parses_cycle_and_own_companion_once` returns without a word where `LOFT_SELFHOST_ELAB` names no program, and nothing sets that name, so the proof of S3 runs nowhere.  Let it run where the port's tools are built, as `called_test.loft` does, listed in `PORT_CHECK_FILES` of `tests/selfhost.rs`, and fail where the tool is missing there.  Each new file in `selfhost/tests` needs its line in one of the two lists of that file.  Next are the libraries from their headers, and the C that is not read again.  (Rules S3, S4 and S7 of [the strict rules](../253-cycle-member-alone/strict-rules.md), which bind all work on this page.  New among them: S11, so no file gets a `use` that closes a circle of files; and S12.)  **Libraries come from their headers and the C from the IR; no pass reads a source or the written C again (owner: "All those passes: libraries and C code should be done with the headers and IR only"; "We should elliminate that completely").**  This comes ahead of any other saving of memory, since it takes the cause away in place of its size.  **The source.**  `el_def_package::load_library_labeled` lexes and parses each library again in every sweep, and copies `Syntax` and the lines three times at each change of file (`keep_p`, `e.p = p`, `e.p = keep_p`); `el_own_files::enter` and `leave` do the same.  Wanted: only the file that is compiled is lexed and parsed, once; a library it uses is read from its header, and its source is not opened.  `projects` builds the headers (@PLN253), so what a header lacks is told there and not worked around here; your part is the file that is compiled, and the builds that take a whole program together: there too a file is lexed once, its tree stands once, and a change of file copies nothing.  Find out as well why the contents that `e.p = …` replaces are not released: where that is the compiler or the runtime, it is a defect of its own, with a small program, and not something to write around here.  **The C.**  `cgen_tidy` (`tidy`, `tidy_unit`, `ref_params_copied`, `drop_unnamed_keeping`), `cgen_unit::resolve_hot`, `cgen_units::into_units_exporting` and `cgen_wide_ledger` each take the finished text apart into lines and look for names in it; `drop_unnamed_keeping` does so up to eight times over the whole program.  All of it is known from the IR before a line is written: which locals a body reads, which loops are left early, which functions and tables it names, which helper is hot and which unit a function belongs to.  Wanted: those are decided on the IR, what nothing names is found with one walk over the functions, and each unit is written as its own piece.  A name that only the C has (a label, a temporary) is decided where the writer makes it.  The facts go when the file is done; none of them goes into a header.  The C stays the same, byte for byte, and that is the proof at each step: the Rust keeps its own way until it goes | no stage takes its own output apart again, and no library is lexed where it has a header: a count per file in the build's report says 1 for the file that is compiled and 0 for the others; the memory and the time of `cgen`, `lil_middle` and `lil_elab` before and after.  Offer it in steps: the source first, then `drop_unnamed_keeping`, then the others |
| 1, after row 1a: line L3 of the list | **The same proof for `lil_vm`, then `lil_middle`, then `lil_elab`.**  Yours for `cgen` is joined: `make self-compile ARGS="cgen --self"`, and a part of the nightly run.  The join changed two conditions: the part is not run again for a commit that has its answer, and the choice by hand to leave `--self` out works (an absent input equals `false` there, and an empty text never wins).  The script takes the other three names already; run each, cure what differs, and add it to the nightly part when it ends right, with its time and memory.  `lil_vm` needs no more memory than `cgen`; the other two as far as row 2 lets them end.  In your numbers `lil_middle --close` over `cgen` is the largest of all: 928 seconds and 6,973 MiB, where writing its C takes 470 seconds.  So begin row 2 there.  The lines with `// loft#3665` stay as they are until that issue is cured in the Rust; it has an owner | the command is green for each tool with `--self`, one offer per tool |
| 2, next: line L3 of the list | **The memory of loft in loft on its own sources.**  Measured on your machine: `cgen --ship` over `lil_elab` stood at 9.2 GB after 15 minutes.  The Rust ships that tool in 16 units (row 62 of this page is the port's half), so for a proof of self compiling take the semantics build, without `--ship`, until row 62 is there.  Run it under the cap of 8 GB.  `lil_middle` and `lil_elab` reach the memory cap in the front end and in the C writer.  Name what holds the memory at the cap, per stage, and cure the largest.  In the elaborator's whole build by the Rust the bodies and variables were at least 340 MB of a peak of 4.1 GB, and what the other 3 GB are is not known: so begin with that question, per stage.  Your cure of the `Node` records brought the elaborator over `cgen` from 5,406 to 2,919 MiB, and from 1,109 to 461 seconds.  In your proof the largest is now `lil_middle --close` over `cgen`: 8,894 MiB, where the elaborator took 4,223 MiB (2,919 MiB shipped).  So begin with `lil_middle`, and measure the peak of each stage again on the new base, for `lil_middle` and `lil_elab` as the program that is compiled; the record of what each stage holds comes before the next cure.  The answers, the messages and the C stay the same.  Two things stay with the speed work: the copying of whole definitions (row 4) and the growth of `scope_call_writes::fill_hand_ons`.  Your finding on the second, that the time goes into the collecting per function, has been passed on | `lil_middle` and `lil_elab` reach the end under 8 GB, or the table says what holds the rest |
| 3, with row 1 | Done but for one look: the five suite cells the port had wrong (`H-Move/a-local-bound-to-an-owned-coalesce…`, `O-Owner/3643-…`, `P-Cap-Ty/a-pattern-capture-takes-the-type-…`, `F-Visible/3620-…`, `P-Rep-Scalar/a-typed-capture-binds-its-element`) answer as the Rust does, interpreted and compiled.  Left: `selfhost/tests/rule_places_test.loft`, compiled by the port, once got a wrong `i64` from `tests/scripts/a-file-read-loop-holds-its-cursor.loft` with `LOFT_POISON=1`; that program alone is right, and it writes a file, so two runs at a time may share it | that test right beside another one |
| 3b | The port refuses about one in five generated programs of functions that call each other and answer their argument: "a `return` of a record that is not a literal: block ncr".  Smallest: `enum N { Leaf { v: integer }, Pair { w: integer } }  fn f1(p: N, k: integer) -> N { return f2(p, k)!; }  fn f2(p: N, k: integer) -> N? { if k == 3 { return null; } p }`.  Beside it one program where the port releases a store twice, and one where it leaves a store: the programs are in `doc/claude/plans/253-cycle-member-alone/probes/port_gaps/` | first the double release; then the returns are carried, with a cell for each form, right in both halves |
| 3c, ahead of row 1 | A short look with your built tools: a drop hook or other code that runs as a record is released inside a sandboxed function is judged in `lil_test_run.loft`, and only a product tool runs that pass.  Run a program whose sandboxed function releases a record with an `operator drop` that calls a function the profile does not grant, and its twin that is granted. | loft in loft refuses the first and admits the second, as the Rust does; tell a difference in the commit text in general words only |
| 3d | Two places where loft in loft judges a program otherwise than the Rust.  Issue #3785: a type that a library does not publish is accepted inside another literal.  `&q.c == &h.w.c` inside a lambda that captures `h` is refused as a temporary (`B-Copy/3706`, the cell that ends in `wherever-the-test-stands`) | the port refuses the first and accepts the second, each with its cell |
| 4 | S6, the time of loft in loft against the Rust, is in another hand (the speed work), and issue #3142 with it: leave both, and tell what you see on the way in a commit text.  The slow tests named below stay yours.  You measured more than five hours for building `lil_elab` again, file by file, after one edit.  GitHub builds all of it file by file in under half an hour, so such a time is a fault: stop a build that passes an hour, and put the file you edited and the command in a commit text.  You found the cause of a part of it: a unit is refused (`n_resume_range`) and the build falls back to the whole program.  `projects` has it: a fresh build accepts that function and the file's own job after an edit refuses it, because the job cannot see that a function of another file only reads.  The cure is being written in both halves; your `unit.c.refused` is not needed any more.  Until then build that one tool with `LOFT_PER_FILE=0`; GitHub checks the offer file by file | |
| 5 | The emitted C once more, on a wider sample: 60 cells of the language suite picked by `emit_compare.py` over the chapters, sorted by cause as in the last row, each cause cured once.  The type numbers and `loft_tnames` belong to @PLN253.  Two small ones to begin with: `fn first(x: integer, y: integer) -> integer { v: vector<(integer, integer)> = [(x, y)]; v[0]!.0 }` writes `loft_vec_get_at` where the Rust writes `loft_vec_get`; and with `fn pair<T>(x: T, y: T) -> (T, T) { (x, y) }`, a generic that ends in `pair(x, w ?? y).0` makes two temporaries in another order | the sample answers `same`, or a difference has its line in `C_DIFFERENCES.md` |
| 6 | `v += [R { n: f() }]` on a `&vector` parameter: the port builds the element in a list of its own and appends that, the Rust builds it in place | the emitted C of both is the same |
| 7 | A local that is answered at two places after two `+=`, or as `T?` by `if c { t } else { null }`, is copied out by the port where the Rust builds it in the answer.  So a program whose record holds a reference into itself is refused by the port and taken by the Rust (seen with issue #3491) | both forms are built in the answer, with a cell right in both halves and the same C |
| 8 | Three programs the port got wrong when they were found; run each on the current base first and cure what is still wrong: a lambda that answers a copy of its record parameter (`fn(h: S) -> S { y = h; y }`) leaves a store; a generic that answers `vector<U>`, or a struct that holds one, with a variant given for `U`, is refused; `v.by_k[11] = E { … }` on a struct with two keyed members is taken where the Rust refuses it | a cell for each, right in both halves |
| 9 | Three things the port accepts or refuses otherwise than the Rust: `&x[i].es` and `&x[0]!.es` are accepted; an append to a captured list whose items are no plain scalars is refused; a list written into a link to an optional hash (`b = &x.q.by_k; b = g`) is accepted | a cell for each, the same answer on both |
| 9b | Four writes below a call, with `fn mk() -> H { H { t: [(1, [1]), (2, [2])], u: [(1, 1)], r: [(1, R { n: 1 })] } }`.  The port refuses `mk().t[0]!.1 = [9]`, `mk().u[0]!.1 += 9` and `mk().r[0]!.1 = R { n: 9 }`, which the Rust takes; it takes `mk().w[0] = tx()` on a `w: vector<text>`, which the Rust refuses | a cell for each, the same answer on both |
| 9c | The list "For tuxedo-porter" at the end of the last offer of `cloud-no-rust`: `git log -1 --grep='For tuxedo-porter' origin/tuxedo-merger`. First the wrong answers: a write into a constant that lands, a tuple literal over a member with a drop that releases it twice, a store of an older program whose groups are filled again from the whole list. Then the programs that are refused, then the switches that are not there | each has a cell or a test, the same on both, or a line that says why not |
| 9d | A file read into an optional narrow type, `f#read(1) as u8?`: the port refuses it ("a file read of this type: TyOptional"), the Rust reads it | the port reads it, with its cell; the cell of issue #3707 reads `as u8` until then |
| 10 | A generic record inside a generic record: in an instance the port keeps the rows of the template. `struct In<T> { xs: vector<T>, m: integer }  struct Out<T> { b: In<T>, bs: vector<In<T>>, v: T }`: in a generic, `"{o.b}"` prints `{}`, `o.bs[0]!` reads garbage, and a function that takes `o: Out<T>` can end with signal 11 | both programs answer as the Rust does, with `T` a number, a text and a record; a cell for each |
| 11 | S4 of [README § The switch](README.md#the-switch--loft-in-loft-decides-the-rust-runs-beside-it): a test that names a `LOFT_*` switch on its `ARMED` line must fail with that switch on, through both halves of the port.  A list first: which switches work, which are named nowhere in the port; then the missing ones, each beside the cure it turns off | every such test fails with its switch on, or its line says why the port has nothing to turn off |
| 12 | One red of `main` first: `selfhost/tests/serve_apply_test.loft` runs into its limit of 120 seconds on macOS, each time (job 164655323647); see with the macOS probe which of its steps waits.  Then [Every debugging feature on every platform](#11-every-debugging-feature-on-every-platform): the runs on Windows and macOS that are open there | as that section says |
| 13 | Part 8, row 18: `LOFT_LIVE_FLIP` | a function is handed over while the program runs, both ways |

Push each part as soon as it is finished, also one row or one step of a row: only what is pushed can be joined, and the
next pass shows what it does on GitHub.  The January release runs beside this work and does not change the order here.
`cloud-no-rust` cuts the files of the scope pass (`selfhost/src/scope_*`) now: leave them alone, and push at once what you still have in them.

The rows have no order among themselves but this one: when a row waits for something, take the next and say so in
the offer.  When fewer than three are left, say that too.

`cloud-no-rust` has the rest of Parts 5 to 8: the package tool, the sandbox, the C runtime and the safeguards, with
the ledger of the tests inside `src/` ([Part 13, 12](#12-the-ledger-says-what-is-there-today)).  Parts 0, 2, 4 and 9 are done but for what they name.

### The corpus of the base

The corpus jobs on `integration-ready` name these; the next pull request is cut from there.  Run each on
the current base first, since some may be right by then, and take the groups in this order.  Offer each
group by itself as soon as it passes: a small offer is joined the same evening.

- **Joined**: the places beside a value that moves its list (`scope_acting_links.loft`, the group writes, a value that
  moves elements), and the early return of a generic's list.  Your base has it once you have moved (row 1a).  Another
  hand had written the same step, unknown to either: push your branch at each step that compiles, also when it is not
  finished, so that others see what you are at.
- **The ordinary programs**: all of them are reached, about four in a thousand are wrong, and none of those is yours
  now: your cure of a list that may be absent, answered from inside a block, is joined.
- **Joined**: the shorter module lists of `base_names_test`, `places_test` and `bodies`, and the page checks in batches.
- **Yours, the tests that still take too long**: `lower_test` (315 s for both halves), `registry_cmd_test` (254 s),
  `slot_matrix_test` (236 s), `loft_ir_test` (234 s), `bash_test` (214 s), `op_names_test` (209 s), `compat_test`
  (201 s), `self_update_test` (176 s), `images_test` (164 s), `placed_forms_test` (148 s) and `rule_places_test` (143 s);
  and of the round before, `host_call_test`, `run_test`, `free_order_test` and `store_records_test`: measure those first.
  Two more come near the 600 s of the corpus job: `profile_inproc_test` (567 s) and `lib/loft_ir/tests/c_signature_test` (over 355 s).
  `called_test` is in the hands of `cloud-no-rust`: leave it.
- `selfhost/src/el_ex_place.loft` is six files now: merge the newest base before you touch it.

## Part 0 — The check says "pass" for a program the port refuses

`selfhost/bench/lil_check.py` treats a plain program of the older homes (`tests/scripts` and the suite's
`attic/`: a `main`, no `fn test_…`) in another way than the rest: `_is_legacy_plain`.  Its compiled half
starts from the image of the Rust front end, so its "pass" says nothing of `lil_elab` and `lil_middle`.
1,394 programs go that way (S3 in [README § The switch](README.md#the-switch--loft-in-loft-decides-the-rust-runs-beside-it)).

Done.  `_is_legacy_plain` is gone from `selfhost/bench/lil_check.py`: every plain `main` program now
elaborates and closes through `lil_elab` and `lil_middle` in the existing 24-file warm-up batches, runs
on both `lil_vm` and `cgen`, and compares its printed text and diagnostics with Rust's.

Running all 4,880 defined and attic programs through that path exposed no wrong printed answer, two
lifetime leaks, and seventeen refusals or diagnostic mismatches — all cured with cells under their rules:

- **Leaks**: short lambdas with hinted heap-carrying tuple returns (`reduce` over `(integer, text)` in
  `I-Map`, 6 text buffers) and cooperative `par_block` arm work stores (`C-Arms`, 3 stores).
- **Runtime / VM marshaling**: `store_load` sidecar `rekey` (`,order=1`) and `LOFT_UPGRADE` converting
  loads (`L-Sound`: `2237`, `golden-images-whole`).
- **Front-end refusals**: loop variable over a `const` scalar or text list (`Const-Value`); diverging
  `panic(…)` tail and mid-body `return` inside a diverging tail branch of a vector function (`F-Ret`,
  `C-Never`); null fallback of text `??` on pass 1 (`N-Coalesce`); constant tuple-literal destructuring
  into place targets (`T-Destruct`); function-value and `vector<fn(…)>` type arguments in generic
  monomorphs (`G-Mono`); `tuple_hint_type` unwrapping `__nullable<S>` on boxed tuple returns (`F-Ret`);
  value-comprehension constant-fill folding into the constant store (`H-ConstRecord`); and indexed
  element check before copy-of-droppable on generator vectors.
- **Diagnostic parity**: read-only `&tuple` advice and spare scalar `-> &T`; local view of a
  `?`-discharged call member; `const` parameter bits preserved across `if`/`match` arm joins; closure
  write to a loop view of a `const` record collection (`Const-Value`); suppressing duplicate `map`
  callback-writes error after `const-to-plain-parameter` (`Const-Value`); and continuing to
  `@FR-C-ParInput` after a `par` worker element-type mismatch (`C-ParInput`).

## Part 1 — The same C as Rust, byte for byte

Done for the checked (`emit-c` and `--form run`) C units: rows 1 to 5 of [C_DIFFERENCES.md](C_DIFFERENCES.md)
and the corpus causes outside the excluded list below now emit byte-for-byte identical C in both forms,
and every program that showed a cause passes both halves of the port (`lil_vm` and `cgen`) with the
same answer:

- **Row 1** (items 14, 13, 1, 11): `__lift_N` return-value variable numbering (`2957`), unparked text
  working temporaries inside `parallel` arms (`C-Arms`), whole-struct-enum update literals built in their
  own work-ref (`2728`), and `LOFT_UNPARK_AT_RETURN` on `ValueRecord` returns (`1993`).
- **Row 2**: linked-element slice-pattern rests read through `OpVectorRefNullable` (`loft_array_get`)
  instead of `OpGetVectorNullable` (`H-Stride`).
- **Row 3**: compound non-droppable vector literals in tuple literals take their owned `_tupcopy_N` copy
  (including boxed tuple tails before `tuple_member_copy_source` unwrapping), and tuple member copies run
  in a post-element loop after all tuple elements are elaborated (`153-p4`, `a-tuple-member`, `a-chain-exit`).
- **Row 4**: keyed collection formatting skips `keyed_type` layout on pass 1 so `__nullable<S>` numbers
  in schema order, and return-buffer `OpDatabase` reuse is gated on `record_fully_written_by_literal` (`2949`).
- **Row 5**: struct literals assigned to an ended loop or scalar binding elaborate apart (`dest = None`)
  before splitting the binding, and `cgen` registers `"vector"` in `b.types` when any compiled function
  reads a keyed collection local (`OpVarVector`, `C-Arms`).
- **Corpus (`3139c`)**: `elem_stride` and `vector_store` avoid pass-1 `content_type` struct layout on
  nested vectors, and `hold_member_of_temp` wraps non-record projections off `"Object"` literals in an
  `inline ref` work-ref (`L-CapOwn`).

Not part of this: item 8 (the table of type names, with the type numbers of @PLN253), items 9
and 10 (speed).  Item 7 (`--ship`) is built; it stays listed until the comparison has run in
that form.

**The intermediate form of every program of `tests/scripts`** (618, `loft introspect` of both on the state of
`d955780d5`, numbers left out): 499 are the same.  Of the 119 that differ most list a library's functions that the
Rust leaves out, or write the same absence another way.  These are owed; each program answers the same on both:

| # | Where the port does more work than the Rust | Seen in |
|---|---|---|
| a | `d = f(d)` gets a buffer of its own where the callee's inner call, its out-of-line children or a view it switches fill `d` (`@FR-R-Rebind`: `compose`, `hand_children`, the switched views of `src/rebind_place.rs`).  `LOFT_NO_REBIND_PLACE` is not read | `tests/fixtures/rebind-view-across-call.loft`, `1017b`, `return-borrow-of-mutated-arg` |
| b | `x.f += [value]` whose value reads `x.f` or calls a function of `x` is built in a list apart; the Rust pushes one plain value in place | `1092`, `1259`, `1340`, `an-appending-leaf-is-inlined…` |
| c | `[value; n]` with `n` no constant is a loop of pushes; the Rust writes one repeated copy | `2498`, `a-repeated-element-fills-in-one-block` |
| d | A small function in a field's range default, or in a comprehension over a keyed list, is called; the Rust writes it out in place | `a-narrow-slot-is-checked…`, `a-comprehension-over-a-keyed-collection…` |
| e | A buffer that was never filled is released once more, which does nothing | `1511`, `1512`, `164-in-place-literal`, `a-return-borrowing-two-parameters…` |

## Part 2 — The port's interpreter reports a defect when it is asked to

A condition of the switch (S7, R21).

Done, and checked four ways.  Under `LOFT_STRICT_STORES` the interpreter names a use after free,
with where the store was made, freed and read, and a store left at the end; `LOFT_POISON` and the
other check flags arm the same reads as in the C.  `selfhost/bench/lil_loft.py` passes the flags to
the C compiler, and a stage that a signal ends says so.

- Five programs whose cure can be switched off fail on both of the port's backends with it off and
  pass with it on, with and without the switch.
- With a fault planted at 40 places the Rust's report found, the port answers as the Rust does at
  each: the same runs fail, and the same ones name the use after free.
- `selfhost/crt/tests/store.loft` holds the report itself.
- 900 programs of the suite under both switches showed no new defect of the port.

## Part 3 — The test runner does what the Rust wrappers do

Done.  All seven features of [runner-handoff.md](runner-handoff.md) run in `selfhost/bench/lil_check.py`,
`selfhost/bench/lil_loft.py test` (`--interpret` and `--native`), and the pure-Loft CLI runner
(`selfhost/src/lil_test_armed.loft`), and every closed row of
[test-ledger-closed.tsv](test-ledger-closed.tsv) is verified to pass on both halves of the port and to
fail when its defect is planted:

- `@ARMED` multi-run (`default`, switches, `!VAR` unsets, and `--ship`), `@ARMED_FAIL` (`--interpret-only`,
  `--ship`, expected diagnostic/fault text), `@FRESH_PROCESS`, `.stdout`, `.log.conf` (isolated from the
  compiling stages in `lil_front_driver.py`), and `.log.expected` companions.
- Frame headroom (`LOFT_HEADROOM_VERIFY=1`), strict index lints (`LOFT_LINT_STRICT_INDEX=1` and default-on
  `text-index-char-bound` with `LOFT_NO_STRICT_INDEX_TEXT=1`), keyed fast-path disables, and the
  interpreter text-buffer leak guard (`LOFT_TEXT_TIMELINE=fail` / `LOFT_LEAK_CHECK=1`, verified red under
  `LOFT_NO_LOOP_TEXT_HOME=1`).
- `store_lifetime_1523.rs::the_default_of_a_coalesce_has_one_owner` is armed on
  `tests/scripts/1523-a-displaced-free-asks-the-container-it-came-from.loft` alongside `default` and
  `LOFT_STRICT_STORES=1`.

## Part 4 — Programs the port accepts or answers wrong

Done: the port refuses each of the six in the Rust's words and at its place (loft-lang/loft#3033 to
loft-lang/loft#3037).  The cells are in the language suite: a lone brace, an escape or a number that
is none, a tuple a value reaches, a sub-rule that calls itself, a `!` after a space.

The reading found more of the same, cured with them:

- The port asked for a `;` between statements nowhere, where the Rust refuses a statement without
  one in 16 of 28 forms tried.  It took a void call after a plain `return` too.
- Nesting is counted where the parser descends: 700 `(` are refused at once, where the time doubled
  per level before.
- A slice bound to the vector it reads came out empty in the second round of a loop, with nothing
  said, for records, texts and vectors (`v = v[1..]`, `v = w[..len(v)]`); in a function that
  returns that vector it was refused.  It is made apart first, as the Rust does:
  `loft-suite/rules/collections/Slice-Value/a-slice-that-replaces-what-it-reads-keeps-its-elements.loft`.
- A vector `if` that answers a variable was refused everywhere but at a direct bind:
  `loft-suite/rules/binding/B-View/a-vector-if-that-answers-a-variable-is-read-in-every-position.loft`.
- A `vector<T>?` answered by a comprehension or by a bare call, and a nullable vector proven present
  and written into a field, were refused:
  `loft-suite/rules/calls/F-Ret/a-nullable-vector-answer-is-delivered-from-every-tail.loft`.
- A `match` whose arms discharge a call, a vector member of a discharged call, and an early `return`
  beside two calls that take a buffer were refused; the last kept `loft_ir::own` itself out.  A
  vector function whose whole body is a `panic(…)` still is:
  `loft-suite/rules/calls/F-Ret/an-early-return-beside-two-calls-that-take-a-buffer.loft`.
- A library was used without a `use` (`@FR-Disp-Trigger`) nowhere: `el_triggers.loft`,
  `el_auto_use.loft`, `selfhost/tests/triggers_test.loft`.
- A `use` was looked for in fewer places than the Rust looks in (`LOFT_LIB`, `~/.loft/lib` and the
  newest copy in the registry's cache were missing), and a package that asks for another loft was
  loaded all the same: `library_road` in `el_def_package.loft`, `loft_version.loft`.
- A chain of 700 `else if` is legal and ended the elaborator on its call stack; the stages now get
  256 MB of it.
- A closure answered by a call and stored in a struct field was accepted and crashed when it was called;
  one held in a variable was refused by another message:
  `loft-suite/rules/closures/L-Escape/a-closure-that-reaches-a-field-by-a-call-or-a-variable-is-refused.loft`.

- A narrow element (`i32`, `u8`, …) was made or copied at eight bytes, or refused, in a constant
  comprehension, the rest of a `match`, a generator of tuples, a user's `next`, `filter` and `map` to
  tuples, a nested literal, a parse and a lookup by a nullable key; a bound of a `float` key was read as
  an integer.  What an element is made by now comes from one place (`el_ex_base::made_row`):
  `loft-suite/rules/heap/H-Stride/a-narrow-element-is-made-copied-and-read-at-its-own-width.loft`.
- Two vectors of different kinds were added by their bytes on both sides, and an arm that is no number
  passed beside an `i32`: loft-lang/loft#3296, loft-lang/loft#3290.

A key range over an element (`v[i].a[1..9]`) or over a call stays refused by name: the Rust evaluates
its source once per step (loft-lang/loft#3281), and the port takes up what that issue decides.

Left: `lil_middle` copies a node's children at each level of such a chain
([README § Where the port's time goes](README.md#where-the-ports-time-goes)); and a write through
`place!` (`r.n! += 1`) is refused: it writes the place, and halts where the place is absent (`@FR-E-Asgn-Discharge`).

`({ c = w[i]; c })!` on an absent element stops with `{ c = w[i]; c } is null` in Rust and with
`a value is null` in the port: a `!` on a block names the block's text.

The emitted C differs in the release of a closure that another closure captured and a choice hands
out: 135 lines, with the same answer.  `lam-cap-new_outer-s2_outer`: `outer` captures `s1`,
`s2 = if p { fn(x: integer) -> integer { len(b.label) + x } } else { outer };`, then
`if early > 0 { return s2; }` and `outer` as the answer.  Both test
whether the arm's temporary holds the first closure's store: Rust ahead of the releases, beside
the same test for the other closures, the port after them, so the temporaries shift too.

Done as well: outside its file a library's `type Handle = integer` is no number (@C140,
`selfhost/src/abstract_alias.loft`, with its test).

## Part 5 — The port's package tool does what it says

From the ledger of the tests inside `src/` ([README](README.md#the-tests-inside-src)).  Done: a signature decides whether an index or
an advisory feed is used, and the lock and the index decide the bytes; a release is chosen by range,
yank, deprecation, prerelease, floor and declared break; an advisory refuses or warns, and `audit`
reads the feed; `pin` writes the lock the compiler reads, under the home the compiler reads; the
cache and the lock are replaced whole; a manifest is read in the shapes the Rust reads; `search`
finds a function by its name, in the index and in the standard library; an install writes the stubs of
a library's API; the same tree packs to the same bytes; `api`, `api-surface`, `compat`, `yank` and
`publish` do what the Rust's do; `loft layout accept` and `check` keep and compare a release's
`layout.lock`, `loft package` records it, and a compile warns of what a store would lose; `loft layout
upgrade` carries a store file of an earlier release across, by the program's `upgrade` routines; and a `use` nothing nearer answers installs the release it needs.
`loft self-update` replaces the files of the installation by those of a newer release, or of a bundle at
hand, all of them or none (`selfhost/tests/self_update_test.loft`).
The code is `selfhost/src/lil_*.loft`, the tests are in `selfhost/tests/`, one file for each: they need
no Rust, no network and no real key.

| Order | What is left | State |
|---|---|---|
| 2 | The port names its version by the month (`LOFT_VERSION`), and a package may need a day of that month (`loft = ">=2026.12.20261207"`): such a floor is taken as met until the port is stamped with its day.  `self-update` says of a release of its own month that it cannot tell | run |
| 3 | The prebuilt library artifacts of a release (`loft_auto_*`) are not used: they hold what the Rust compiles, and the port keeps no compiled libraries.  It needs a unit written for a library, a loader for it and a check that it is fresh.  Which functions run compiled is written (`probes/native_gate.loft`, a module for `lib/loft_ir/src`) and not yet asked by anything | begun |

**Done when** each row is ported with a test that needs no Rust, and the package tool's rows in
`src-ledger-judged.tsv` read `covered`.

## Part 6 — Refusals the port does not give: the sandbox and the lexer

From the ledger of the tests inside `src/` ([README](README.md#the-tests-inside-src)).  Done: a number that is none, a letter after a float, an
unknown escape; and of the sandbox that a script must end (no unproved `while`, no recursion, no
call that aborts), that its memory fits the profile's budget, that a profile may not allow the
library its own script stands in, the path selectors `?`, `**/x.loft` and `*.loft`, the fix each
refusal names, that a text grown by formatting (`t += "{i}"`) grows as one appended to does, and
`sandbox-check` with its report of the worst-case time and memory.  The cells are in the language suite under `rules/capabilities/`.
The list of library functions without a gate is held by `selfhost/tests/load_test.loft`.
A function of a package compiled in Rust needs no rule of its own: the port loads no such package, and one
in C (`#c`) is refused without `native_ffi`.

A value of another type at a place that is declared: the port took one as a function's last value, in
a `return`, in a write through a `&` parameter, as the member of a tuple and in an update literal
(`Z { z: v, ..h }`), where the Rust refuses it.  Both now refuse
(`el_convert::apart`, `tests/scripts/3150-a-keyed-field-refuses-a-value-of-another-type.loft`), and so
does the Rust in the two places it did not (loft#3150, loft#3151).
A tuple written whole through a `&(…)` link and a member read as a `boolean` were wrong in both
(loft#3161, loft#3162), and are cured in both.  What the port still refuses and the Rust takes: a `!`
on a tuple, and a record asked as a `boolean` in a field, a `??` or a `return`.

Left: a designated function that reads a text into a type with a calculated default needs the
capability which that default needs, however deep the type holds the field.  The Rust test is
`a_read_that_computes_a_default_needs_what_the_default_needs`; the port owes a cell under
`rules/capabilities/Cap-Deny` that shows the refusal, and the refusal if the cell finds none.

**Done when** each is refused with the Rust's words and is a cell that needs no Rust.

## Part 7 — What only the Rust produces, and one path the port reads otherwise

From the ledger of the tests inside `src/` ([README](README.md#the-tests-inside-src)).

| Order | What | State |
|---|---|---|
| 1 | A source path with a backslash on a host where it is a name: `probes/src-ledger/backslash.sh` makes `weird\name.loft` and `weird/name.loft`; the Rust runs the first, the port the second | **done**: refused by the port on every host (`backslash_path.loft`, `selfhost/tests/backslash_path_test.loft`) |
| 2 | The TLS sources: the port is handed ready `tls_lines` that `src/c/mod.rs` fills; nothing else lists the BearSSL files or builds the archive | **done** (`cgen_tls.loft`, `lil_tls.loft`, `selfhost/tests/cgen_tls_test.loft`) |
| 3 | The wide ledger: `scripts/wide_ledger.py` and its Makefile targets read `LOFT_WIDE_LEDGER` output of the Rust binary | **done**: `scripts/wide_ledger.py --port` (`cgen_wide_ledger.loft`) |
| 4 | The `.loft` tests in `selfhost/tests/` are run by `tests/selfhost.rs` alone | **done**: `selfhost/bench/run_selfhost_tests.py` |
| 5 | Splitting into units left the two heading comments of the link directives behind (`cgen_units.loft`) | **done**, with the tests of `units.rs` and `split.rs` in `selfhost/tests/cgen_units_test.loft` and `cgen_split_test.loft` |
| 6 | The steer away from a `#superseded` function goes by bare name over the entry file and one fixed name; one declared in a library is not steered (`post_scope_lints.loft`) | **done** (`selfhost/tests/superseded_lib_test.loft`) |
| 7 | A JSON number of more than 399 bytes was cut before it was read, in every compiled program (loft#3081) | **done** in the C runtime: `loft-suite/attic/scripts/a-json-number-is-read-to-its-last-digit.loft` |
| 8 | The port could not compile its own C runtime: a function marked `#c_twin` was refused, where the Rust takes the C one in its place | **done** (`cgen_clibs::bind_twins`): `selfhost/crt/tests/store.loft` |
| 9 | What no loft program sees of the C runtime had no test but the Rust's (R17) | **begun**: `src/c/tests/`.  A record number or a copy that leaves its store stops a `LOFT_STRICT_STORES` build (QUESTIONS 11: a release build does not look), and a record without a size stops every build.  Four silent or Windows-only rows of the ledger are left |
| 10 | The tool took Windows for another system: it asked whether `path_sep()` is a backslash, and that is `/` everywhere, so no `.exe` name, no Windows triple | **done**: `crt::windows()`; nothing ran on Windows |
| 11 | The port's interpreter had no production mode: a panic, a failed assertion and a second free ended the run, and none was logged (@C66) | **done**: `selfhost/tests/production_test.loft` |
| 12 | A default that the program computes, met by a store of an older layout: the loaders that read page by page give a stored null the type's own value where the Rust refuses the load (loft#3148), and a whole load gives a variant's new field 0 (loft#3249).  The C writer and the type rows carry the fact (`DbField.computed`); the elaborator does not set it yet, nor does it make the function for a variant's field (`el_schema.loft`, `el_upgrade.loft`) | read |
| 13 | A whole build at 32 bits (`--width 32`) holds a plain `integer` in 64 bits in the port's C: `cgen_types.ctype` narrows a local and nothing else, where the Rust narrows a parameter, a result, a tuple member, a literal, a 4-byte field read and a loop's counter too (`width32_c` and `as_wint` in `src/c/`).  The answers are the same on both, an index past 32 bits with them; it is the size and the speed of a program on a small board, and the wide ledger names more work | open: three cases of `tests/width32.rs` compare that ledger |

**Done when** the rest of row 9 has its tests, and a running program is told of a `\` in a path
(R18; how is question 4 of [QUESTIONS.md](QUESTIONS.md)).

## Part 8 — The tool's safeguards the port does not have

From the last tranches of the ledger of the tests inside `src/` ([README](README.md#the-tests-inside-src)).  The security rows first.  "In the source" means the
line was read here; the rest is the ledger pass's reading.  No row is open; what they left stands
below the table.

Done, each with a test that is red on its fault:

| Row | What holds now | Test |
|---|---|---|
| 1 | A kept binary or shared library is run only when it is a file of this user's that nobody else can write, no link, not setuid (`lil_kept_file`) | `selfhost/tests/kept_file_test.loft` |
| 3 | A `#c` signature is read in one place, `loft_ir::c_signature`, for the front end's check, the C writer and the interpreter.  What Rust refuses is refused in its words; `long` and `char` are the machine's own.  The interpreter takes back a text and a pointer and passes 32 arguments | `lib/loft_ir/tests/c_signature_test.loft`; `loft-suite/rules/calls/F-Code/a-c-signature-that-does-not-fit-its-declaration-is-refused.loft`, `what-a-c-function-answers-is-held-as-its-declaration-says.loft` |
| 7 | A package's C shim is built from all its sources, under a key over them and every header they include (`lil_shim`) | `selfhost/tests/shim_test.loft` |
| 8 | A standard library whose operators are not the interpreter's own, number for number, is refused before anything runs (`op_names`; the names are generated beside the bodies) | `lib/loft_vm/tests/op_names_test.loft` |
| 10 | A stored name with more `..` than there are directories names no file | `lib/loft_ir/tests/loft_ir_test.loft` |
| 12 | A sidecar cut off before its facts is refused, as Rust's interpreter refuses it; a compiled program read the image | `loft-suite/rules/structures/S-Gate/a-sidecar-that-is-not-one-refuses-its-image.loft` |
| 13 | A GET is asked again on 502, 503 and 504, three times in all.  A program started and forgotten is let go of once it ends, its exit code kept: 300 of them left 301 dead entries in the process table, in Rust's interpreter too | `lib/process/tests-unix/many.loft` |
| 14 | A program that serves can be swapped for its edited source: it is told where the source, the libraries and the tool are (`LOFT_LIVE_*`), the build it asks for says where it left the program (`LOFT_CHECK_ARTIFACT`), and one that cannot take over its world fails (`LOFT_CHECK_WORLD`).  The swap itself was not run on the port | `selfhost/tests/layout_test.loft` |
| 4 | A diagnostic is shown with its source line, a caret and a count of the errors, in colour on a terminal, or one line each with `--errors=compact`: the Rust's text on 42 programs.  A program that is run is no longer judged as a test file: its `@EXPECT_…` comments expect nothing, and denied warnings stop a `--check` and not a run | `selfhost/tests/diagnostics_text_test.loft` |
| 15 | A compiled program has the terminal: what it writes is seen as it writes it, and it reads what is typed.  The tool kept all of it until the program ended, and gave it no input.  A crash is named | `selfhost/crt/tests/crt.loft` |
| 11 | The lifetime report knows a re-mint through a key | `selfhost/tests/lifetime_report_test.loft` |
| 5 | A diagnostic says what to write instead, at the place it stands, and `loft fix` applies those edits alone; it guessed its own from the message.  On every program of the comparison: 74 fixes the same, none the Rust's alone, 2 the port's alone.  Codes the port does not raise bring none (`view-copied`, `walk-or-write` and 20 more) | `selfhost/tests/diagnostics_text_test.loft`; `probes/diag_compare.py --fixes` |
| 6 | A fault that ends an interpreted program is shown with its source line and the calls that led there; a call too many names the function it was for, and what to write instead (`lil_fault`) | `tests/error_messages/cases/` 17–28: the 11 that compile give the Rust's text |
| 16 | An interpreted program that ends by a signal in a C function of a package says which signal, which function, the source line and the calls that led there, and keeps that in a file (`LOFT_CRASH_FILE`).  The Rust names the nearest line it wrote down, which can be one of the standard library.  A fault in loft itself is told without a line | `selfhost/tests/crash_report_test.loft` |
| 17 | A program or a directory whose name on disk is not valid UTF-8 is refused with that reason | `selfhost/tests/source_files_test.loft` |
| 20 | Its own files go to `LOFT_TMPDIR`, and to a whole path whatever `TMPDIR` says.  A name of what lives a moment ends in its process, and the next loft that makes one drops those whose process is gone (`scratch`) | `selfhost/tests/file_name_test.loft`, `selfhost/tests/scratch_test.loft` |
| 21 | A system's library that a component needs (`[native] runtime-libs`) and that is not there is told with the advice to install it, before the component is looked for | `selfhost/tests/components_test.loft` |
| 22 | A `#c` binding that is not what the system's header declares is named, with both texts (`c_refusal`) | `selfhost/tests/c_refusal_test.loft` |
| 23 | `LOFT_PAGE_CACHE_BYTES` bounds the memory that a store read over HTTP takes, in a compiled program of either half too (loft#3396) | `selfhost/tests/page_cap_test.loft` |
| 26 | What a run keeps goes when it lay unused for `LOFT_CACHE_TTL_HOURS`, or when it is more than `LOFT_CACHE_MAX_MB`; a sidecar without its image goes; a header that another loft wrote is not read | `selfhost/tests/kept_file_test.loft`, `selfhost/tests/per_file_state_test.loft` |
| 31 | A store read back whose free space is an eighth or more is written together (`DATABASE.md`, `LOFT_NO_COMPACT_ON_LOAD`), in a compiled program of either half and in the port's interpreter (`loft_image_compact`); no save writes such a file now, an older one may be one | `selfhost/tests/compact_load_test.loft` |
| 35 | An interpreted write into a value that `expose` pinned stops the program; the port let it through and said nothing.  A fault of the runtime ends a loop too, and no native is called after it | `selfhost/tests/exposed_write_test.loft` |
| 31 | A store read back whose free space is more than seven eighths is written together, in the C runtime too (`LOFT_NO_COMPACT_ON_LOAD`) | `selfhost/tests/store_compact_load_test.loft`, `src/c/tests/image.c` |
| 32 | A pinned library behind the newest release is named once in a run, with the command that takes it (`LOFT_NO_UPGRADE_NOTICE`) | `selfhost/tests/upgrade_notice_test.loft` |
| 30 | A library that says `[library] placement` runs in a process of its own or on another machine (`LOFT_REQUIRE_PLACEMENT`) | `selfhost/tests/placement_test.loft` |
| 33, 34 | Seven warnings can each be turned off by themselves; `LOFT_REQUIRE_NATIVE` makes a library that would run interpreted an error; `LOFT_LIB_ORDER` prints each switch between libraries | `selfhost/tests/env_switches_test.loft` |

Open, found by reading the rows that were to leave once more against R20:

| Row | What the Rust has | State |
|---|---|---|
| 18 | `LOFT_LIVE_FLIP`: a function of a compiled program is handed to the interpreter while the program runs (`src/live_dispatch.rs`) | read |
| 24 | What the port answers on Windows and a Mac is asked by `selfhost/tests/{places,host_paths,bash,shim}_test.loft`, on every system as far as the rules are about texts.  Open: no job runs them on Windows or a Mac by itself, and no port has been built there yet | **begun** |
| 25 | The checks of the repository that stand in `src/`: the corpus of the fuzzer (`selfhost/tests/every_source_test.loft` now), the reviewed list of operations that write.  The report of a build's cost is guarded (`selfhost/tests/build_times_test.loft`).  What only one system can run is counted by `selfhost/tests/windows_hazards_test.loft`; its three lists still lie in `src/` | read |
| 26 | A unit without code never stands for one with code, in a build per file (@PLN253 has that build in hand) | read |
| 27 | The version of a daily build carries its day (`YYYY.M.yyyymmdd`) | measured: `loft --version` says `2026.12.0` |
| 28 | A row of a `loft` release names the library files it built, each with the 64-bit id of its program.  An id above 2^63 is held by the digits of its JSON number (`@FR-N-Json`), which writes it back whole | **done**: `selfhost/tests/release_test.loft` |
| 36 | Without a C compiler `--native` interprets and says why, `LOFT_REQUIRE_NATIVE` refuses that, `--check --native` needs none (`@C102`); the port stopped, or interpreted in silence.  `--out` stays an error in the port, where the Rust runs the program | `selfhost/tests/no_compiler_test.loft` |
| 37 | A game's client in a page (`run_client`, `run_local` of `lib/engine_host`): its connection, its events and its ticks, in a page built from C by either half (loft#3476) | `selfhost/tests/page_kernel_test.loft` |

**A program in a directory its user cannot write to does not run**, on either half (loft#3395); the port fails there
with `LOFT_PER_FILE=0` too, which cures the Rust.

Row 37 comes from the test ledger, rows 30 to 34 from holding the Rust's commands, options, switches, codes and manifest keys against the
port's.  Of the commands, the 124 options and the codes of `DIAGNOSTICS.md` the port has each one; of the manifest
keys it lacks `placement`.  Of the switches 557 are the Rust's alone.  Those of `C_BACKEND_PARITY.md`,
`formal/rewrites.md` and the files on both backends' switches were judged there; 141 are in no document, and turn
one pass of the Rust on or off or print what it did; the rest that a person can notice are in this table.

**Row 29: there, and no test says so.**  Each needs one that goes red on the defect the ledger names:

- a library's names, its aliases and its generics answer the same from the kept image as from the source; two
  types keep their names in a kept table (a wrapper made while a library is read: `warm_run_test.loft`);
- the header pass declares what the whole compile ends with, over every program;
- both passes read one text of a file that changes on disk between them, and a source held in memory is
  compared by the path it was given;
- a `match` over 16 integers or more is one `switch`;
- a write into a locked store ends the program with the report, and no record is made of a type variable;
- a clean index leaves nothing out, a release's list of functions is read, and a pair of index and signature
  of one commit names that commit when it does not fit;
- a field that may no longer be null is no plain hand-over, and `loft layout --accept` settles a changed
  baseline; a sandboxed function that reaches a `#c` binding is refused without `native_ffi`;
- no name of a type begins with a digit, which would make the key of a function unreadable.


**C packages.**  Row 7 was larger than read: no package with a C shim worked on the port, neither
interpreted ("not found in the process") nor compiled (undefined references), and `optional-libs` was
read under another spelling.  A program written with `--out` now carries the libraries its packages ship
and opens them from beside itself (`selfhost/tests/out_libraries_test.loft`).  An
installed optional library was absent to every compiled program, the Rust's too, when its package names a
second one (loft#3145); done in the C runtime.  One thing is left: on an Apple ARM machine the interpreter
passes a ninth and later argument in 8 bytes each, where that machine packs them (Rust:
`c_call::stack_image`).  Nothing here can run it.

**Not a gap** (C packages): the interpreter looks a symbol up in the first library that has it.  The Rust
does so on purpose (`c_libs::resolve`), and a linked program does too.

**Not a gap** (row 12): the sidecar's facts say whether a field may be null, and neither compiler
compares them, so an image is read as it is after `integer` became `integer?`.  Rust has the comparison,
but no running program gives it its input.  The byte order is written as little: no target is big-endian.

Done with Part 5: a package name is checked before it is joined into a path
(`lil_manifest::is_package_name`; `loft new ../x` wrote outside the directory), `loft new` makes the
whole package the Rust makes (`selfhost/tests/new_test.loft`), and `verify-self` reads the manifest a release carries,
`SHA256SUMS` — it looked for another name and found nothing to check on any release — refuses a path
that leaves the bundle, names an added or a shadowing standard library and asks the signed index
where the manifest is from (`selfhost/tests/verify_self_test.loft`).

The kept image of the standard library is named by the content of its sources and by the program
(`lil_image_name`), so an edited `default/` is read.

`--migrate-long` changes code only (`selfhost/tests/migrate_long_test.loft`).  A string's `{ … }`
hole is code to it; the Rust leaves the hole as it is and changes a string inside one.

`loft develop` and `loft cache status|prune` are ported (`selfhost/tests/develop_test.loft`, `cache_gc_test.loft`).
Left: the directories that keep the per-file state of programs in a directory their user cannot write in
are held to the time and size limits of the caches, as `program_dirs_are_held_to_the_caches_limits` tests in Rust.

**Done when** each row has a test that needs no Rust and goes red on the fault.

## Part 9 — The lifetime report finds what the Rust's finds, and the inspector shows it

A condition of the switch (S7, R21).  Both compilers have the report, `LOFT_LIFETIME_CHECK=-`.

1. **The same faults** — holds, measured on `406ea2f6` with the patch: the
   port reports the 40 and is quiet at the 88, as the Rust is.  [plant.patch](probes/planted-free/plant.patch) adds a switch to both
   compilers, in a scratch copy and never in a commit: `LOFT_SABOTAGE_PLAIN_FREE=<function>` makes each
   guarded free of that function a plain one.  [sites.tsv](probes/planted-free/sites.tsv) has
   128 places and what the Rust's checker says at each: `reported` for 40, `quiet` for 88.
   A quiet place is not always a miss: the plain free often harms nothing.
2. **The rule the port lacked** — done: a re-mint through a key that ends the record the caller's
   store held (off with `LOFT_RECORDS_NO_KEYED_REMINT_ENDS`).
3. **The inspector** — done in both compilers: `introspect --show-ownership` prints the report's lines
   for the function it shows.

The 15 rows of `use_analysis.rs` have their tests in `selfhost/tests/lifetime_report_test.loft`.

**Done when** item 1 still reads so, the port has a test for each of the 15 rows of
`use_analysis.rs`, and both compilers' inspectors show the lines.

## Part 10 — Messages the port does not give

A program answers the same, and the user is told less.  The words, the line, the code and the fix are the
Rust's; the column is the port's own, at the start of the wrong part, and is never moved to match the Rust
([R23](README.md)); `selfhost/src/post_scope_lints.loft`, `el_diag.loft` and the refusal's own file are where they go.
`probes/diag_compare.py` compares both compilers over a set of programs, `--fixes` with their edits.

| Order | What is missing | Seen |
|---|---|---|
| 8 | `drop_in` takes a range's lower bound for the held release, so it keeps a deprecated release that carries that very number (loft#3023) | read |
| 10 | Six programs of `selfhost/tests/said/owed.txt`: a function field without a default, which the Rust fills and the port refuses (loft#3334), a parallel loop over a vector of references (loft#3388), and two messages that wait for the next build of the port.  The 111 others are in `said/two_wordings.txt`, with the words of both | measured |
| 11 | `LOFT_MEMORY_LIMIT` counted the compiler's own stores, so a small program stopped at the bound while it was still read.  The `main` of a program that runs programs takes no bound now; the runtime library that holds the program's stores reads it | `selfhost/tests/cli_outcomes_test.loft`; the suite's H-ClearRelease and H-Removed |
| 12 | `fn f(p: H) -> H { if p.id > 0 { p } else { mk(9) } }`: the hook of `H` runs once in both, at another moment | measured |
| 13 | A certificate of the machine's trust store that cannot be read or used was skipped in silence, by a program of either half compiled to C | `selfhost/tests/cert_store_test.loft` |
| 14 | A program that Windows could not start for a missing DLL, or that crashed there, was told as `signal 3221225525` | `selfhost/tests/program_end_words_test.loft`; not run on Windows |
| 15 | 149 programs with one mistake each, against the Rust: 28 stopped at `refused: … TyInteger` with no place, 7 were accepted, most syntax errors had a text of their own.  They now have the Rust's words, and a refusal that is left says where it is | `selfhost/tests/wrong_programs_test.loft` |
| 16 | The test runner: a file with a syntax error was counted and not told, `@EXPECT_FAIL` was not run by `--native`, the counts per directory and the coverage came in another order | `selfhost/tests/test_report_test.loft` |
| 17 | A C compiler that refuses the C of a program was told as the program's mistake; the message now names the backend and keeps the C file | read |
| 18 | A refusal of the sandbox was told again for each designated caller and once more at column 1, and a raw write without its cure | `selfhost/tests/sandbox_check_test.loft` |
| 19 | `St { items: [] }` and `St { items: 3 }` of a generic `St<T>` with nothing else that names `T` were accepted, and the statement did nothing | `selfhost/tests/said/wrong_programs.txt` |
| 21 | `fn g(n: &N) -> M { inner(n.mm) }`, where `inner(m: &M) -> &M` only answers its link: the Rust says that `n` has `&` but is never modified, the port takes every hand-over to a `&` parameter for a change and accepts it (`el_amp_advice.loft`, `body_modifies_any`).  What the callee writes must be known first, also of a function that is read later | measured, ten forms: four differ |

**Done when** each has a cell with the expected message, or a test in `selfhost/tests/`, that both
compilers pass.  Rows 6 to 8 stand in files of the package tool, where `cloud-no-rust` works too: claim
the issue first, or say in the offer that you take them.

## Part 11 — The register of known gaps is true

`selfhost/citations/src/` has 130 lines whose reason starts with "the port owes it" (`owed.pin`).  Several
are closed: in small programs the port now gives Rust's answer or Rust's words for the lines of @C114,
@C213, `loft#663`, `loft#1094` and `omitted-field-zero`.

Leave the lines of the build of a file alone (@PLN249, @PLN253) and of the store records: about 44.  For
each of the others write the smallest program that shows the gap and run both compilers.  Same: remove the
line and lower the pin (`python3 scripts/port_citations.py pin`), with the rule cited at the port's site.
Different: cure it, wrong answers and refusals first, then a warning whose neglect gives a wrong result,
then advice.  A line about a second operator table or another speed device of the interpreter stays, with
the word "speed" in its reason.

Done.  `selfhost/citations/owed.pin` is lowered to `75` on the merged tree (`126` -> `78` on `tuxedo-porter`,
plus the `loft#3177` rows closed on `2351980682`): 48 closed or newly cured register rows
are removed or pointed to their port keepers with the rules cited at their port sites (`@C182`, `@C63`,
`@C114`, `@C161`, `@C213`, `@F106`, `@F126`, `@FR-B-Copy`, `@FR-E-Truthy-1`, `@FR-F-Order`, `@FR-H-FreeNull`,
`@FR-I-Comp`, `@FR-I-Replace`, `@FR-L-Narrow-Enc`, `@FR-N-Coal`, `@FR-O-Buffer`, `@FR-O-ViewField`,
`@FR-R-ValueLocal`, `@FR-R-ValueRecord`, `@FR-R-WriteBack`, `DIAGNOSTICS.md`, `loft#663`, `loft#850`,
`loft#923`, `loft#926`, `loft#953`, `loft#989`, `loft#1003`, `loft#1094`, `loft#1227`, `loft#1593`,
`loft#1742`, `loft#1828`, `loft#1837`, `loft#1888`, `loft#2393`, `loft#2832`, and the guard rows of
`data.rs`, `parser/imports.rs` and `use_analysis.rs`).  Nine gaps found by probing were cured in the port:
split-variable copy-rule materialisation (`@FR-B-Copy`), forward-declared integer vector element width
adoption (`loft#663`), keyed collection element refusal on struct fields (`@C114`, `loft#923`), same-named
type declaration hints on `else` / block arm mismatches (`loft#1094`), checked-narrowing exemption on
`redundant-coalesce` (`loft#1593`), struct-literal `linked-group-double-fill` warning (`loft#926`),
receiver method hints on bare unknown function calls (`loft#850`), field-capture-without-body refusal and
cascade recovery after `is Variant` (`loft#1828`, `loft#989`), and source-order sorting of sandbox
capability refusals (`@FR-F-Order`).  The 75 remaining owed lines are the 54 per-file / store-records rows,
the 8 compile/interpreter speed rows (each naming `speed`), the row claimed elsewhere (`loft#3023`),
and 12 verified structural or advice rows (`@C153`, `tests/issues.rs`, `@C67`, `loft#1806`,
`api-copies-collection` / `api-redoes-per-field`, `loft#2227`, `@FR-Disp-World`, `loft#773`,
`@FR-R-InlineLeaf`, `RUN_BOUNDS.md`).

**Done when** each line left was run on both compilers, and says what a program shows.

## Part 12 — Commands that answer without doing the work, and the host tools

A command the port has by name only is worse than one it lacks: it ends well.  Found by reading each
command beside its Rust (2026-12-27); "read" is that and no more.  The host tools are step 3d of
[README § Phase ordering](README.md#phase-ordering).

| Order | What | State |
|---|---|---|
| 1 | `loft build` made the native program whatever it was asked: a target nobody declared, `html`, an asset step and a declared `[[test]]` were passed over in silence, and `loft check` ran `tests/` instead | **done**: `lil_build_plan.loft`, `selfhost/tests/build_plan_test.loft`; its words are the Rust's |
| 2 | `loft doc` wrote the lines of a source in a `<pre>`: no guides, no members, no installed package | **done**: `doc_page.loft` and `lil_doc.loft`, `selfhost/tests/doc_test.loft`; the pages of four packages are the Rust's byte for byte |
| 3 | A page (`--html`) was a shell of the port's own over the WASI module: text out only, with no canvas, wait, declared file or font, or check of what the module imports | **done**: `cgen_page.loft`, `lil_wasm.loft`, `lil_html.loft`, `lil_app_files.loft` and the page itself in `doc/loft-page.html.in`; `selfhost/tests/html_test.loft`. Five programs were run in Chromium beside the page the Rust makes of them, with equal output. To do: a page on threads, run |
| 4 | `loft debug` paused nothing: `break` and `step` moved a line number over the source | **done**: `lil_debug.loft`, `lil_frame.loft`, `lil_literal.loft`, `selfhost/tests/debug_test.loft`. `--rpc` and stepping back are row 10, a browser is row 15; `--native` is not carried, as the debugger interprets every routine |
| 5 | The prompt ran every earlier statement again with each input, so what it printed was printed again; no completion, no editor, and a piped session was kept as if it were typed | **done**: `lil_session.loft` (on the debugger of row 4), `lil_line.loft`, `lil_complete.loft`, `selfhost/tests/repl_test.loft`, `prompt_line_test.loft`. To do: `:features`, `:libs`, `:api`, `:ops` and `:doc`, with row 9's catalogue |
| 6 | The Tanmatsu app: no entry, no board parts, no files, and a 32-bit image was not looked through for 64-bit work (`esp_width64.rs`) | **done**: `lil_esp.loft`, `lil_width64.loft`, `cgen_device.loft`, `selfhost/tests/esp_test.loft`, `width64_test.loft`, over a stand-in ESP-IDF |
| 7 | Android packaging ended before the signed package (`android.rs`) | **done**: `lil_android.loft`, `selfhost/tests/android_test.loft`, over a stand-in NDK, SDK and JDK. To do: a library whose `[native] component` is built for the device (`libloft_net`), which is refused by name; a build with a real NDK (`tests/android_target.rs`) |
| 8 | `LOFT_PROFILE` on the port's interpreter (`profiler.rs`) | **done**: `lil_profile.loft`, `selfhost/tests/profile_test.loft`. Not carried: question 26; the arms of a `par` are not sampled |
| 9 | `gendoc`: the site and the reference document | **done**: `selfhost/front/gendoc.loft` over `site.loft`, `site_std.loft`, `site_libs.loft`, `site_pages.loft` and `site_typst.loft`; `selfhost/tests/site_test.loft`. The 227 files it writes on this checkout are the Rust's byte for byte. The Rust stays the one that writes `doc/` until the switch: `make doc`, `scripts/` and the text of `tests/doc_hygiene.rs` name its command. Left for the prompt: the catalogue of features (`doc_catalogue.rs`, `doc_construct.rs`, `doc_site.rs`) |
| 10 | The language server and the debug adapter: no `loft-lsp`, no `loft-dap`, no `loft debug --rpc` | **done**: `loft lsp` (`lang_server.loft` and the `lang_*` files, `selfhost/tests/lang_server_test.loft`), `loft debug --rpc` and `loft dap` (`lil_rpc.loft`, `lil_dap.loft`, `lil_wire.loft`, `selfhost/tests/debug_wire_test.loft`). To do: stepping back on Windows ([Part 13, 11](#11-every-debugging-feature-on-every-platform)), and the names `loft-lsp` and `loft-dap` for an editor that asks for a program |
| 11 | `loft-keygen`: a key for the registry, a signature made and asked after | **done**: `selfhost/front/keygen.loft` over `lil_keygen.loft`; `selfhost/tests/keygen_test.loft`, and `integrity_test.loft` holds the signature to RFC 8032. Each tool takes the other's signature |
| 12 | `[native] component`: the C libraries that ship beside the program (`net`, `gui`, …), and `loft-components`, which makes them. The port knew no component, so no program that uses `web`, `server` or `ssh` started on it | **done**: `lil_components.loft`, `selfhost/front/components.loft`, `selfhost/tests/components_test.loft`. The port asks for the component where the Rust runs a program that touches only what the loft itself has of it (`n_byte_at`, `n_pack_*`): one without its component does not start |
| 13 | The port had never compiled its own standard library: its image came from the Rust. It refused `01_code.loft` at the first line, and past that lost an overload, a seek, every operator's number and every capability | **done**: `lil_library_image::made`; 630 of the 631 programs in `tests/scripts` pass on the image the port made itself (the one left is 2708). Compared field by field with the Rust's image |
| 14 | A store kept by a program of another version: no version was written, no floor asked, no `upgrade` routine called | **written**; to run on the port: `lil_layout_base.loft`, `el_upgrade.loft`, the runtime's `crt.c` |
| 15 | `loft debug --serve`, the debugger in a browser (`serve.rs`) | **done**: `lil_serve.loft` over the runtime's sockets, the page in `doc/loft-debug.html.in` (one file for both), and the requests `writeFile`, `runSuite`, `launchGame`, `gameStatus`, `stopGame` in `lil_rpc.loft`; `selfhost/tests/serve_test.loft` |
| 16 | `loft fmt` cut the spaces at a line's end and called that formatted; `--check` passed what the Rust refuses | **done**: the port takes the package `tools/fmt`, the one the Rust runs, so there is one formatter (@PLN247 works on it); `selfhost/tests/fmt_test.loft` |
| 17 | An interpreted program that takes over an edit while it runs (`LOFT_LIVE_RELOAD`: `1` at once, `hold` when the editor says so), and what an editor asks of it over the program's own socket: a break point, a step, a value, the held edits put in (`LOFT_DEBUG_CONTROL`, the messages that begin with `D!:`) | **done**: `lil_reload.loft`, `selfhost/tests/live_reload_test.loft`, `selfhost/tests/debug_channel_test.loft`. A changed function is compiled by itself on top of the running program, as the test runner compiles a file on its base (`el::clone_base`): every definition and type keeps its number and the new ones come behind. A frame already in the old body ends there. Not carried: a break point inside a COMPILED program (`LOFT_LIVE_FLIP`, `live_dispatch.rs`); the owner decided that live editing is the interpreter's ([C_BACKEND_PARITY.md](../../C_BACKEND_PARITY.md)) |
| 18 | `--static`, `--dynamic`, `--install-libs` and the line `#link` are read and passed over (`lil_cli.loft`): a library's C shim is always compiled into the program.  Such a program runs anywhere, so nothing is lost by default; one who asks for the library beside the program, to replace it later or to share it, gets no such file and no word | open: do it, or let the options go from the Rust first |
| 19 | `loft symbols`, `def`, `hover`, `refs` and `tag` read a file by a rough outline of their own: the place of a name was that of its keyword, a comment written `//` was no comment, a method of a type was not found, and `tag` knew no title | **written**: `lang_ask.loft`, over the modules of row 10; `selfhost/tests/said/calls_definitions.txt` holds it, to run on the next port |
| 20 | `loft targets` prints five lines somebody wrote; the Rust's names the functions of the library each target lacks, asked of the compiler (`scripts/gen_target_surface.py`) | open: the same, asked of the C runtime |
| 21 | An installed port needs `index/features.json` beside its `default/`: without it the overview of an editor and `:features` at the prompt are empty and say nothing.  The Rust has the file inside itself | open: goes with the step that installs the port |
| 22 | What refuses a program was asked of the file the command names alone: a library that stores an `integer` in a `u8`, holds a field twice or breaks one of some 40 rules of `el_diag::scan_file` compiled, and its value was lost without a word.  The lints of the rest of a package (never-read, lost-write, omitted fields, long routines and more, 12 of 15) were not told to its author either | **written**, `calls_authors`; to run on the next port |
| 23 | The style of a name (`LOFT.md`, "enforced by the parser") was asked of enums, second type names and constants alone, not of functions, parameters, type variables, an enum's values and interfaces | **written** (`el_name_style.loft`), `calls_authors`; to run on the next port |
| 24 | `lost-write` pointed at the function's head in place of the variable's first value; the coverage of `loft test` listed forms the compiler made (`other_in`), and on both halves a function whose calls go to such a form counted as never entered (loft-lang/loft#3496) | **written**; to run on the next port |
| 25 | Two advices for the author of a library were absent, `api-copies-collection` and `api-redoes-per-field`, with `LOFT_NO_API_ADVICE`; a misspelt field or method of a built-in type was not told the name nearly like it | **written** (`post_scope_api_advice.loft`), `calls_authors`, `calls_codes`; to run on the next port |
| 26 | One program for each code a diagnostic carries, with what `--explain` and `loft fix` answer (93, `calls_codes`): four rewrites were not made (`&` and `const` of a parameter, `operator drop`, the end of a text slice), three complaints were told twice, one was joined by a wrong one, and a way out was listed twice.  Columns differ, and the order of an advice and a warning | **written**; 81 of 93 hold on the port of `458453b01`, the rest to run on the next |
| 27 | A type that nobody declares, or one behind a bare `use`, passed without a word in a file beside the program: in a field, an answer, an alias, the element of a vector.  A constant over an imported constant passed too; a struct, an enum or an alias over an imported name was refused without the place of the first.  A name that a library two imports away has, and one that the importer declares, was not told so | **written** (`el_diag.loft`), `calls_names`, `calls_authors`; to run on the next port |
| 28 | The four refusals of `use self::` (it binds nothing, no package, no such module, a qualifier that is withheld) were one line that named none | **written** (`el_def_package.loft`), `calls_own_modules`; to run on the next port |
| 29 | A program that calls a `#native` nobody provides started, and stopped at the call.  A program that the C writer refuses ended with a line of the port's own, where a run that did not ask for native code interprets it.  `LOFT_C_REFUSE` was not read.  Without a C compiler, `--version` and `loft test` did not say so with the cure | **written** (`lil_components.loft`, `lil_c_driver.loft`), `calls_exits`; to run on the next port |
| 30 | `introspect --show-types --trace` printed no tape of types, and set `LOFT_LOG` instead | **written** (`lil_type_tape.loft`); to run on the next port |
| 31 | A world that `LOFT_RESUME` hands to an interpreted program as an image was refused: the program had no layout for it | **written** (`sidecars.loft`), `calls_upgrades`; to run on the next port |
| 32 | `LOFT_TIMEOUT` was one bound for a whole `loft test`, so a healthy suite was stopped in whichever file the time ran out | **written** (`crt::timeout_again`), `calls_timeouts`; to run on the next port.  On Windows it stays one bound: the watchdog there is a thread of the executable that sleeps once |
| 33 | A run stopped at its bound does not say where: the Rust names the phase, the function, its file and line, and the test it came from (`fn=… file=… entry=…`), and a build that passes its bound names the pass | open: the handler reads the frame table of the interpreter, which holds what it needs; the depth is a field of a record |
| 34 | `stack_trace()` gives frames whose `arguments` and `variables` are empty in the interpreter too.  The Rust fills both there, and leaves them empty in a compiled program (`doc/claude/STACKTRACE.md`, ST-6) | open: the run image carries no table of locals; `lil_frame.loft` reads one for the debugger, from tables written on request. |
| 35 | What an interpreted fault wrote to the log: twice for one fault, at the wrong line, without the value, and a dropped write told twice.  The compiler's own unguarded reads stood in the program's log, and in a `.loft/log.txt` beside the tool where nothing was configured | **written**, `calls_fault_log`; to run on the next port.  Reads of a vector of an enum with fields remain, by loft-lang/loft#3519 |
| 36 | A bare `loft` printed the help in place of the prompt, and the prompt refused a statement with a comment behind it | **written**, `calls_repl`; to run on the next port |
| 37 | The sandbox did not judge what a release runs, and did not end on a type that holds itself | **written** (`sandbox.loft`), `calls_sandbox`; to run on the next port |
| 38 | A recursion that answers its own results asked at run time what kind of buffer it was handed, and a field stored back in a host that is there asked whose store the answer is (`@FR-R-HostStore`): the static forms, `LOFT_NO_HOST_RESULT_STATIC` and `LOFT_NO_HOST_STORE_STATIC`, were missing | **written** (`scope_host_result.loft`, `scope_host_store.loft`), `release_forms_test.loft`; to run on the next port |
| 39 | `--report-copies` was taken and said nothing | **written** (`post_scope_avoidable_copy.loft`), `calls_copies`; to run on the next port |
| 40 | Values that wait in nested calls past 64 KiB (@C149) are refused where a program is interpreted, not where it is compiled: there it runs, and answers right.  The Rust refuses both | **written** (`bgen_image::holds_too_much`), `calls_answers`; to run on the next port.  Only a function whose values, all held at once, could reach three quarters of the most is counted by the writer |
| 41 | `loft` copied to a folder of its own runs nothing: it looks for `libcrt_shim_*.so` beside it.  The Rust's runs a program, its tests and `symbols` from a bare copy (`exit_codes.rs::a_copied_binary_runs_on_its_embedded_stdlib`) | open: the build that is released links the shim into the binary.  With the folder of the shim named (`LOFT_LIB_PATH`) the copy stops at "cannot locate `default/`": it carries no standard library either.  The case is written: the last of `said/owed.txt`, for `called::holds` |
| 42 | A file without `main` was refused under `--native`, an empty test file too, and every interpreted program with `engine_host` (its natives that answer a text were not known) | **written** (`lil_cli.loft`, `lil_components.loft`), `calls_own_modules`, `kernel_serves_test.loft`; to run on the next port |
| 43 | A syntax error in a library was not told, or as a wrong `use` | **written** (`syntax.loft`, `el_def_package.loft`), `calls_own_modules`; to run on the next port |
| 44 | The run ledger (`LOFT_LEDGER`): what a test run asked of each fault site. Its C part is there (`src/c/loft_ledger.h`); the sites on the IR (`src/opt/ledger_sites.rs`) and the file it writes (`src/ledger.rs`) have no loft half | open: `LOFT_LEDGER=l.tsv loft --tests t.loft` writes no file; four tests of `tests/ledger.rs` wait for it |
| 45 | (`cloud-no-rust` has this row.) Switches of the rewrites that a test of the Rust turns and loft in loft does not read, so its answer stays what it is without them. Traces still to write (9): `TRACE_BIND` (the runner of `lib/loft_vm` writes it, `loft --interpret` does not; `scripts/bind_census.py` pairs it with the C), `COPY_DUMP`, `COPY_MANIFEST`, `CS_CENSUS`, `DECLINE_CENSUS_FN`, `DROP_COPY_CENSUS`, `TRACE_BIND_C`, `TRACE_COPY_ADVICE`, `TRACE_PREFILL`. Written: `MATERIALIZE_DUMP`, `COPY_SURVIVAL`, `VAR_TABLE`, `TRACE_C_SPLIT`, `TRACE_CLEAR`, `TRACE_REBIND`, `TRACE_TEXT_BORROW`, `TRACE_HOIST_DECLINE`, `TRACE_LIFT_REUSE`, `TRACE_SELF_REPLACE`, `TRACE_SAME_READ`, `TRACE_START_STEP`, `TRACE_LOOP_RECORD`, `TRACE_IR_LOOP_RECORD`, `TRACE_COPY_VIEW`, `TRACE_BOUND_APPEND`, `TRACE_CTOR_LITERAL`, `TRACE_IN_RANGE`, `TRACE_LOOP_VAR_ALIAS`, `TRACE_PURE_REUSE`, `TRACE_WORK_BUFFER`, `TRACE_EQ_IDENTITY`, `TRACE_IR_ELEM_FIRST`, `TRACE_PLACE` (its `[literal-host]` lines, the ones a test asks for), held in `called_traces_test`. `VAR_TABLE` leaves out the column `def`, which the port does not keep; `TRACE_HOIST_DECLINE` names the statement that declines in words (``a call of `X` ``) where the Rust prints its node, and has no line for a write whose type is not known. Off switches (17): `NO_ADOPT_FIRST_BIND` (read for the host result alone), `PREFILL_VERIFY` (each prefilled record beside the walk), `NO_A1B`, `NO_BLOCK_REPEAT`, `NO_BOUNDED_SUM`, `NO_FOREIGN_VIEW`, `NO_FUSED_APPEND`, `NO_GUARD_ARM`, `NO_LITERAL_BUFFER_PAIR`, `NO_P2_OBJECT_WORKREF`, `NO_PREFILL_IMAGE`, `NO_REBIND_ADOPTS_MINTED`, `NO_RETBUF_REUSE`, `NO_SLICE_COPY`, `NO_STORE_SWAP`, `NO_VADD_FITS`, `NO_VALUE_RETURN`. `LOFT_NO_ADOPT_FIRST_BIND` is read in one place of the two: the first bind stays a move there, and answers as it should. `LOFT_NO_WALK_LOOP_REACH` brings back 18 copies of a walked vector where the Rust has 49 (`a_vector_is_copied_only_where_a_write_can_replace_it` in `said/owed.txt`). Each name stands for `LOFT_<name>` `LOFT_NO_JOIN_OWN` is read now (`own::named_join_base`). Not read, or without the same effect: `LOFT_NO_NULLFLOW`, `LOFT_LINK_WIDEN` (the run stops at `unscoped: … use_analysis`), `LOFT_NO_LEASE_REFUSE`, `LOFT_NO_COPY_RULE` (a nullable field), `LOFT_OWN_ORACLE=own`, `LOFT_TEST_BASE_REPORT`, `LOFT_STORE_DUMP` (a build with `-DLOFT_STORE_DUMP`) . **Nothing reads these 21 in the Rust any more** since the writer of Rust source left: the C of the cells is the same byte for byte with each of them set, so they bring nothing back and loft in loft leaves them out. They may leave the Rust first, by the owner's word, with the rows of `switch_kinds.tsv` and `NATIVE_SWITCHES.md` that name them: `LOFT_NO_` with `BARE_APPEND`, `BASE_RECPTR`, `BYTE_READ`, `BYTE_RESOLVE`, `ELEMENT_ADDRESS`, `ELEM_FUSE`, `FIELD_APPEND`, `FNREF_WORK_BUFFER`, `HEADER_DBREF`, `JOIN_READ`, `LITERAL_HOIST`, `MINT_WINDOW`, `NN_FAST`, `PARAM_RECORD_PTR`, `PARAM_TWIN_PTR`, `PLAIN_CHAIN_PTR`, `RANGE_END_HEADER`, `TEXT_BASE`, `TWIN_BASE`, `TYPED_KEYED` (loft in loft does read it) and `VECTOR_BASE`. `NO_REBOUND_MOVER` is read there and decides nothing either | open: eighteen of the off switches are read now, each held with both its answers in `called_switches_test`; four cases wait in `said/owed.txt` (`the_interpreter_binds_by_put_ref` and the three after it); each test of class `output` that turns one of these names its row here |
| 46 | `fn first_big(ps: vector<P>) -> P { for r in ps as iterator<P> { if r.b > 25 { return r; } } P { a: 0, b: 0 } }`: the port takes the walk's `r` for the return buffer, so the item is copied for another reason than in the Rust, which copies it at the `return`. The answers are the same and nothing is left behind | open: `an_item_is_read_in_place_exactly_where_no_program_can_tell` in `said/owed.txt` |
| 47 | A prebuilt C library of a package (`[native] component`) that answers a list, a record or bytes: the interpreter does not load such a function, and the C writer refuses it ("a component's answer of this type").  The answer may be built in the store of an argument, so it is copied out before the call's own records go (`@FR-F-Ret`), also under `par`.  A shipped program looks for `lib<name>.so` in other places than where `--out` puts it, and no library unit is built for the interpreter, so none is keyed on the component it binds | open: the twelve cases at the end of `said/owed.txt`, the first `a_component_answers_on_every_backend`, over `tests/fixtures/ffi_c_library`; the Rust answers all of them |
| 48 | `LOFT_STATE_TRACE=1` tells less than the Rust's: no type a value is expected to have (`stmt expected=vector<int>`), the place of a literal's statement in place of the literal's own (`2:6` for `2:11`), an empty list as `vector` in place of `unknown(0)`, no `flow` line, and an argument's list is parsed twice where a lambda follows it (`route parse_vector` two times) | open: `the_trace_prints_each_point_of_a_function_and_nothing_when_off` in `said/owed.txt` |
| 49 | `LOFT_TIMING=1` says nothing, so nobody sees which cache answered a compiled program: the Rust prints `native_source_key=hit`, `miss` or `off`, and `[loft-timing] binary-c <name> cache=hit` or `miss`. | open: the answers after each edit are right and held by `called_kept_test`; the ten tests of `native_source_key.rs` name this row for the verdict of the cache. The message of the time bound names no phase of the compile either (`phase=scopes/…` in the Rust: `timeout_breadcrumb.rs`) |
| 50 | Five settings of `LOFT_LOG` show less than in the Rust. `ref_debug` leaves out the bytes of the stack after each step that makes a reference (`snapshot[0..64]: …`), `alloc_free` its lines per store, `locks` its `[locks]` lines, `type_timeline:<name>` each change of a variable's type, and `scope_debug` the `[get_free_vars]` lines. | open: the parts each setting shows are right and held by `debug_log_test`; the tests of `log_config.rs` about the snapshots name this row |
| 51 | `LOFT_REQUIRE_NATIVE=1 --interpret`: the Rust compiles each library to a unit and the interpreter calls it there; the port has no such unit and refuses the run | open: 14 of the 32 calls of `calls_native_parity`; `a_hosted_c_library_works_on_the_interpreters_stores` in `said/owed.txt`, `hosted_unit.rs`, `n3_parity.rs`, `log_threads.rs`, `program_cache_libraries.rs`; one test each of `lib_rustc_free.rs` and `profiling.rs` |
| 52 | `LOFT_TRACE_WARM=1` says nothing, so nobody sees which run came from the cache of parsed programs: the Rust prints `[warm] hit`, `[warm] miss: <why>` or `[warm] saved` | open: the answers after each change are held (`calls_trees`); three tests of `program_cache_libraries.rs` ask for the line |
| 53 | `LOFT_RELEASE_PASS_PROBE=1`, the measurement of a build whose plain integer operators wrap (@C129), leaves the depth guard out but keeps each checked operator | open: two cases in `said/owed.txt` (`the_c_is_strict_iso_c_and_the_probe_wraps_…` and `under_the_probe_a_locally_stepped_accumulator_…`) |
| 54 | `LOFT_NO_CALLEE_DISTURB=1` still copies a view that a called function disturbs: only the refusals and the links written in place read it, where the Rust withholds the whole callee half (`opt_vr_disturb::params_map`; what stays for a refusal is `removes_facts`) | **written**; to run on the next port: `the_switch_restores_the_defect_the_guard_catches` in `calls_disturb` |
| 55 | `advice[view-copied]` on a capture of a `match` that is written BEFORE a call disturbs its place, and not after it: that write reached the subject, so there is nothing to tell. The Rust keeps with each end whether a later statement writes the capture (`@FR-P-Cap-View`); `advise_copied_views` walks the body without the copies and cannot know | open: `the_advice_is_given_where_a_write_follows_the_disturbance` in `calls_disturb` |
| 56 | `LOFT_POISON_HOST=windows` is kept by the Rust interpreter alone. The C runtime does not read it, so a compiled program of either half and every program of loft in loft runs under the rules of the machine it is on, and a sweep with the switch would prove nothing | open: `src/file_access/emulated.rs` has the rules; the sweep is `under_the_emulated_host!` of `windows_rules.rs` |
| 57 | `--dev-soft-halt`, for `tuxedo-porter`: an interpreted run tells the line and not the column, and under `--native` the compiler's own folding of constants writes `soft-halt:` lines into the user's output | open: two Rust tests name this row |
| 58 | The standard library as one compiled C unit that an interpreted run calls (`src/compiled_stdlib.rs`, `LOFT_STDLIB_UNIT_DIR`) | open: a speed-up; the answers are the same without it. `stdlib_unit.rs` names this row |
| 59 | The debugger, for `tuxedo-porter`: a link to a narrow place shows the value behind it where the Rust shows `<&u8>`, and setting a narrow place of a record through the prompt tells nothing where the Rust answers | open: `frame_readers.rs` names this row |
| 60 | Builds at the same time share one compile of a unit: the Rust claims a unit, and a second build waits for it (`compiled by another build`); the port has no claim, so three builds at once compile `runtime` three times | open: the answers are the same, the work is not. `c_emit.rs::builds_at_the_same_time_compile_a_shared_unit_once` names this row |
| 61 | Five differences that the held calls of the `host` tests show, for `tuxedo-porter`: a lambda's unread `_u` parameter is missing in its frame; a bare `d = b.es` of a captured record's keyed field in a lambda is refused, where the Rust takes it; a generic function that answers `T?` out of a `match` over `vector<T>` with T = text is refused in a compiled program; a list of only `null` lacks its second warning; the prompt shows no `never-read` warning beside an error | open: the two refusals first, for they refuse right programs |
| 62 | `LOFT_C_UNITS=<n>` with `--ship` cuts a shipped program in `n` units of about one size (`src/c/units.rs` `in_parts`, `src/c/mod.rs` `shipped_parts`), for a program whose C is too large for the machine as one unit; loft in loft writes one unit there. It is not needed before L3 | `selfhost/tests/cgen_units_test.loft`: four files over two units, the largest alone |
| 63 | The TLS archive of a program built by loft in loft does not build with a recent gcc: `ensure_tls_archive` in `selfhost/bench/scratch.py` compiles with `-std=c11`, where glibc does not declare `getentropy`, and that is an error since gcc 14.  The Rust gives no `-std` (`c_shim::cc_archive`).  Do the same.  A failed build also says nothing and the program goes without TLS: let it say so with the first line of the compiler.  Done when a program that asks an `https://` address answers on Ubuntu 26.10, and a broken archive is told |

**Done when** each row has a test that needs no Rust, or a ruling that the feature goes, taken in the
Rust first.

## Part 13 — The finished parts on the current base, over every program

For `tuxedo-porter`, in this order.

### 1. Bring the branch to the named base

Done at `711e42591b` (and updated onto `a0f4d97ce1`): `2351980682` (suite `5aa6d82e`) merged into
`tuxedo-porter` with all nine conflicts resolved, `selfhost/citations/owed.pin` recomputed to `75` (`0`
citations left to judge), all four check tools (`lil_elab`, `lil_middle`, `lil_vm`, `cgen`) built, 31/31
verification programs passing both halves, and 5/5 Part 1 C-parity programs byte-for-byte `same` (`0` of
`718` functions differing).

### 2. Every program, not a sample

Done across all eight shards (`0/8` to `7/8`) of the corpus, the attic, and `emit_compare.py --sample 200`,
with **0 branch-only failures**:

- **Corpus (`lil_check.py --shard 0/8..7/8`)**: `3,819 / 3,824` pass both halves (`0/8`: 448/448,
  `1/8`: 469/469, `2/8`: 475/476, `3/8`: 514/514, `4/8`: 476/478, `5/8`: 454/454, `6/8`: 487/487,
  `7/8`: 496/498).  The 5 failing programs (`selfhost/tests/bodies.loft`, `fill_test.loft`, `run_test.loft`,
  `scope_check_test.loft`, `store_records_test.loft`) all fail on base `2351980682` as well (`0/5` passing
  on `2351980682`).
- **Attic (`lil_check.py --attic --shard 0/8..7/8`)**: `1,194 / 1,200` pass both halves (`0/8`: 165/166
  [1 known], `1/8`: 130/132, `2/8`: 148/148, `3/8`: 151/151, `4/8`: 142/143, `5/8`: 161/162, `6/8`: 132/133
  [1 known], `7/8`: 165/165).  All 4 unexpected failures (`562-ncc-owned-subject-consumers.loft`,
  `a-json-document-reads-and-refuses-the-same-on-every-backend.loft`,
  `c131-a-cast-to-a-variant-is-refused-where-it-cannot-keep-its-promise.loft`,
  `the-reference-par-refuses-the-two-shapes-it-warns-about.loft`) fail identically on base `2351980682`
  (`0/4` passing on `2351980682`).
- **C comparison (`emit_compare.py --sample 200 --shard 0/8..7/8`, `--merge`)**: of 177 C-emitting corpus
  programs (23 of 200 are refusal tests where neither side writes C), `125` are `same`, `50` differ, and
  `2` are written by one side only; `7,084` of `7,187` functions are the same (`103` differ).
  [C_DIFFERENCES.md](C_DIFFERENCES.md) updated with the new counts.

### 3. The C writer's time

That loft in loft is too slow is a fault in itself, cured like a wrong answer: a program is never left out
of the check for its time, and no limit is raised.  These three are yours.

| Piece | Where | What it does too often | Share of the C writer | State |
|---|---|---|---|---|
| 1 | `lib/loft_opt/src/opt_vr_fresh.loft`, `opt_vr_shape.loft`, `opt_vr_view.loft` | each `for k in kids(…)` copies every child three times; walk the arms of the `match` in place | 3.6 % | **done** (`c34890cbf9`): 607/607 shard `0/8` corpus programs byte-for-byte `same`; `store_records_test.loft` `cgen` processor time `220.45 s` -> `189.45 s` |
| 2 | `lib/loft_ir/src/own.loft`: `def_reaches`, `type_reaches` | goes through all definitions for each type to find its variants; an index from parent to children, made once | 1.5 % | **done** (`6b0eb0b7b0`, pushed to `refs/keep/porter-c-writer-time`): 607/607 shard `0/8` corpus programs byte-for-byte `same`; `store_records_test.loft` `cgen` processor time `189.45 s` -> `185.04 s` |
| 3 | `lib/loft_opt/src/opt_range.loft`: `call_range`, `statements_raw` | copies the statements of the callee | 1.5 % | **done**: the statements are read in place; 5 % of the time of `store_records_test.loft`, the same C for shard `0/8` |

Two things to leave as they are: the function `kids` in `opt_vr_shape.loft` stays, as `wl_walk` in
`opt_vr_facts.loft` still calls it; and `is_release_statement` and `place_ref_call_inner` in `own.loft`
have other work in hand.

Leave every other walk in `lib/loft_cgen` and `lib/loft_opt` alone: they have other work in hand.

**Done when** each piece writes the same C, byte for byte, over a shard of the corpus, with the
processor time of `store_records_test.loft` before and after in the commit text.  The check gives each step of a program 300 seconds.

### 4. No test is left out

Loft in loft is to be the next loft, so a test it does not run is a test loft does not have.  Two lists
name such tests, and both go to empty:

| Order | List | Programs | Why they are on it | State |
|---|---|---|---|---|
| 1 | `selfhost/bench/loft_in_loft.attic.fails.tsv` | `a-variant-compared-in-a-condition-keeps-its-body`, `the-lexer-decodes-an-escape-once` | the check does not name this repository's `lib/`, where `parser` and `lexer` are; with `--lib lib` the Rust runs both | **done** (`56176f099b`): `--lib <ROOT>/lib` passed for `/attic/` cells in `lil_check.py` and `elab_gate.py`; 2/2 pass both halves; list emptied and `MAX_LIL_ATTIC_FAILS = 0` locked in `tests/doc_hygiene.rs` |
| 2 | `SLOW_PROGRAMS` in `selfhost/bench/lil_check.py` | `load_test.loft`, `op_names_test.loft`, `lifetime_report_test.loft` | a step takes longer than its 300 seconds; `op_names_test` is refused as well, and `load_test` wants images that `tests/selfhost.rs` writes | **done** (`f9b00e78d9`): aligned `el_walk_places::walk_local_links` with `walk_replace::collect_local_links` (`TyRefVar` only), curing the spurious `@FR-I-Replace` refusal on `binds_an_owner`; all three pass both halves within 300 s per step (`load_test` slowest 107.6 s, `op_names_test` slowest 204.4 s, `lifetime_report_test` slowest 186.2 s); `SLOW_PROGRAMS` emptied and locked to `set()` in `lil_check_test.py` |

For the second list: profile the step that is slow, name the function before changing it, and say so in the
offer, as two hands work on the same tools.

**Done when** both lists are empty and the check refuses a new entry.

### 5. Four older programs the port answers otherwise

Done (`dc819112` in `loft-suite`): all four `attic/scripts` programs and their `rules/` cells pass both
halves (`lil_vm` and `cgen`) with byte-for-byte identical C on every C-emitting program (`0` of `148`
functions differing):

- `562-ncc-owned-subject-consumers.loft`: vector literal / comprehension / `ncr` blocks on the left of
  `??` (from `(mkv() ?? [1]) ?? [2]` right-associating to `mkv() ?? ([1] ?? [2])`) hold a view `__ncc_N`
  of their backing store (`el_ex_binary.loft`, `el_ex_null.loft`); guarded by
  `rules/heap/H-FreeTwice/a-vector-default-after-a-chain-in-brackets-is-released-once.loft`.
- `a-json-document-reads-and-refuses-the-same-on-every-backend.loft`: `test_an_errors_offset_is_in_bytes`
  aligned with `ec301a26e6` (`loft#3149`, character-counted `col 16` at byte 16, covered by
  `rules/types/D-Json/3149-the-column-and-caret-of-a-parse-error-count-characters.loft`).
- `c131-a-cast-to-a-variant-is-refused-where-it-cannot-keep-its-promise.loft`: aligned with `@FR-D-Enum`
  (`694f54aeb7`) using a non-terminating enum field for the no-default `as Dot` refusal, and added
  `rules/types/N-Cast/c131-a-cast-to-a-variant-is-refused-where-it-cannot-keep-its-promise.loft`.
- `the-reference-par-refuses-the-two-shapes-it-warns-about.loft`: `check_known_operand` skips compiler-made
  and already-defined bindings (`_p_b_par1` after an invalid `par` worker) so no cascade `Unknown variable`
  blocks peeling (`el_ex_vector.loft`); guarded by
  `rules/concurrency/C-Det/a-free-function-called-as-a-method-in-par-is-refused-once.loft`.

`bodies.loft`, `fill_test.loft` and `run_test.loft` in `selfhost/tests` stop on their time in the
elaborator and the middle step: other hands have those.

### 6. A link parameter appended to a list in a field

Done (`0a81b4bd` in `loft-suite`, `loft#3318`): `el_ex_into::record_item` peels `TyRefVar`,
`el_convert::convert_store` peels `TyRefVar` ahead of its variant/optional/tuple arms and unboxes
`__tuple<…>` link referents into `TyTuple`, and `el_ex_append::field_append` converts non-scalar items
through `convert_store` before refusing.  The issue's program emits byte-for-byte identical C (`0`
functions differing), and
`rules/binding/B-Ref-Uniform/3318-a-link-parameter-appended-or-listed-into-a-field-copies-its-referent.loft`
passes both halves across single- and multi-item `+=` / `=`, `sorted`, `index`, and `hash` fields and
locals, record literals, and `&Shape`, `&Circle`, `&vector<integer>`, `&(integer, integer)`, `&integer`,
and `&text` items (all `65` user functions identical; `3` `@PLN253` type-table index lines differ).  Filed
`loft#3338` for `needs_nullable_wrap` on `&Record` into `vector<Record?>`.

### 7. A library that is not found is looked up once

Done (`loft#3321`): `AutoInstallRun` in `src/install.rs` / `Parser` and `Kept` in
`selfhost/src/el_ask_registry.loft` / `selfhost/src/lil_auto_install.loft` read and verify `index.json`
once per run, refresh from the registry at most once on an unresolved `use`, share the verified index with
hint and manifest lookups (`seed_cached_index` in `src/registry_index.rs`, `el_ask_registry::index_text` in
`el_registry_hint.loft` and `el_manifest.loft`), and keep all printed diagnostics byte-for-byte identical:

- `loft --check --lib selfhost/src --lib lib selfhost/bench/lil_elab.loft`: `index.json` `O_RDONLY` opens
  `95` -> `1` (network refresh rewrites `46` -> `1`), wall time `84.47 s` -> `25.39 s` (`user 34.48 s` ->
  `22.22 s`, `sys 24.77 s` -> `2.13 s`), `0` diagnostic lines differing across `13,120` lines.
- Issue `#3321` 12-missing-`use` `x12.loft`: `index.json` `O_RDONLY` opens `24` -> `1` (fetches `12` ->
  `1`), wall time `8.76 s` -> `0.94 s`.
- Guarded by `tests/registry_e2e.rs::unresolved_uses_read_and_ask_the_registry_index_once_per_run` and
  `selfhost/tests/auto_install_test.loft::test_unresolved_libraries_read_and_ask_the_index_once_in_a_run`.

### 8. A variable named like a compiler temporary

A program's own `_elm_1` or `__work_1` is the program's in both halves (`(B-Name)`,
`B-Name/3329-a-variable-named-like-a-compiler-temporary-is-the-programs-own`).

### 9. A link stored into a nullable slot

loft#3338, which you found: a `&Record` appended to a `vector<Record?>`, or stored in a nullable field, is
copied over the tag of the slot by the Rust; the port refuses it.  Both halves are yours here, as you
named the place (`Parser::needs_nullable_wrap`).  Claim it first.

**Done when** both halves store the record the link names, on both backends, with a cell under
`@FR-B-Ref-Uniform` that holds a list, a field and an absent `&Record?`.

### 10. Test programs in the wrong place

Done: all fifteen unnamed programs under `tests/scripts/` moved to `rules/<chapter>/<Rule>/` in
`loft-suite` with their formal rule in the header (`@FR-C-Only`, `@FR-Path-Inside`, `@FR-B-Copy`,
`@FR-R-AppendTwin`, `@FR-I-For`, `@FR-Slice-KeyedIter`, `@FR-N-Decl`, `@FR-H-Stride`, `@FR-N-Present`,
`@FR-Disp-Select`, `@FR-Col-Concat`, `@FR-E-Asgn-Compound`, `@FR-F-Spec`, `@FR-I-Join`) and full
four-field falsification receipts (`CHANNEL`, `ARMED`, `WITNESS`, `HOLDS`), and the synthetic tracker
tags in `selfhost/tests/lang_server_test.loft` are assembled at runtime so `scripts_named.py check`,
`suite_curate.py uncited --check`, `falsify-review.py --check`, `doc_hygiene`, and `index_hygiene` are
green and all fifteen moved cells pass on both halves.

The eight tests of `selfhost/tests/` that nothing ran stand in `tests/selfhost.rs`.

Rows 1 to 6 stand on `refs/keep/next-pass`, joined from `532140acd2`.  One line of it was put back: in
`el_walk_places::walk_local_links` a link bound to a place (`amp_link`) still counts, as a function that
replaces the place through its link must be seen; the bind itself is taken by the cure in
`el_walk_replace.loft`.  Merge that ref before the next offer.

### 11. Every debugging feature on every platform

The owner keeps every debugging feature, on Linux, macOS and Windows alike: the port has all the Rust has (R20).
Stepping back is to store what a step changed, never the whole memory again.

**a. Stepping back** is there on both halves: one second copy of each store of the program, compared in blocks
of 256 bytes at each stop (`selfhost/crt/shim/loft_diff256.h`, `lil_reverse.loft`; `src/state/reverse.rs`).
Open: its tests on macOS and Windows.

**b. The prompt on Windows** has its editing keys and its history, and a run is paused there with Ctrl-C
(`selfhost/crt/shim/crt_win_console.h`).

**c. The profiler**: `LOFT_OP_NGRAMS`, the bytes copied in `LOFT_OP_CENSUS` and `LOFT_NET_PROFILE` are there.
Windows has no `SIGUSR1`; `LOFT_PROFILE_EVERY=<secs>` gives a report during a run on it.

**d. The switches (`LOFT_*`) the Rust alone reads**: `probes/switches.py` counts them, in four classes.

| Class | Count | What becomes of them |
|---|---|---|
| `fault`: finds a fault in a program, or in the memory it uses | 35 | Ported, in the order below |
| `why`: tells why the compiler decided so | 152 | Ported where a test or a page of `doc/claude/` names it and the pass is in the port; `LOFT_VAR_TABLE` first |
| `before`: puts a cure or an improvement off, or a fault in | 285 | QUESTIONS.md 33 |
| `rust`: the Rust's own build, cache, tests or bridge to the C | 36 | Leave with it |

`selfhost/citations/NONE.tsv` names, file by file, what has no loft half: `LOFT_VERIFY_STACK`, the time of each
pass (`LOFT_TIMING`), the run ledger's sites, the library inside the binary, and two checks a debug build runs on itself.

`LOFT_NO_SLOT_REUSE`, `LOFT_TRACE_DB`, `LOFT_STORES`, `LOFT_REFREE_FAILS` and `LOFT_TRACE_ASSERTS` are there for an
interpreted program and a compiled one (`store_trace_test.loft`, `src/c/tests/told.c`), and so are
`LOFT_DEV_SOFT_HALT` (`soft_halt_test.loft`) and `LOFT_POISON_CLAIM`.  The class `fault`, by what is lost without it:

| What it finds | Switches | What becomes of them |
|---|---|---|
| A place of the interpreter's own stack read before it is written | `LOFT_VERIFY_STACK` (`_TRACE`), `LOFT_STACK_CENSUS` | Port first: the port's interpreter has the same byte stack, and no other check sees it |
| A store kept longer than anything reads it | `LOFT_STORE_GUARD` (`_INJECT`) | Made: `scope_last_use::reclaim_unfreed`, `scope_confinement::tell_late`; `store_guard_test.loft` |
| A copy that no message tells of | `LOFT_COPY_MANIFEST`, `LOFT_DROP_COPY_CENSUS` | Port, as a walk of its own (the port's refusal does not see every copy): `ownership_drop_gate.rs`, `n3_parity.rs`, three workflows and the falsification receipts read them |
| What two saved images differ in | `LOFT_STORE_LIVE_DIGEST` | Covered by the files themselves: under one `LOFT_HASH_SEED` an image has the same bytes interpreted and compiled, over a heap of other bytes too, so a test compares the two files |
| A name Windows does not take | `LOFT_POISON_HOST` | Port with the tests of the rules for names (`windows_rules.rs`) |
| Which way a library's functions run | `LOFT_TRACE_NATIVE_GATE` | With compiled libraries (Part 5, 3) |
| A reference whose store was freed | `LOFT_UAF`, `LOFT_UAF_GEN`, `LOFT_UAF_SRC`, `LOFT_UAF_REUSE` | Covered by `LOFT_STRICT_STORES`, which gives no number out twice and names the make, the free and the use |
| Memory that was not laid down | `LOFT_ZERO_CLAIM`, `LOFT_PREFILL_VERIFY` | Covered by `LOFT_POISON_CLAIM` |
| A table read by the wrong layout | `LOFT_KEY_LIST_VERIFY` | Leaves: the list it checks is not cached in the C runtime |
| One store, watched | `LOFT_WATCH_STORE`, `LOFT_LOCK_BT`, `LOFT_STORE_TAG`, `LOFT_ALLOC_REPORT` | Leave, as [C_BACKEND_PARITY.md](../../C_BACKEND_PARITY.md) decided: `LOFT_STORES=timeline` and `LOFT_LEAK_SITES` answer it |
| The way one store went, with the jumps to its free | `LOFT_LOG=store_life:<N>` | Port: `scripts/store_why.py` asks it, and the port answers with the whole debug log |
| Where the coding standard is not met | `LOFT_CS_CENSUS` (`src/cs_census.rs`) | Port: its sites were counted once (@PLN244) and `parse_errors.rs` holds its kinds; the lints that came of it are there |
| Why a copy could not be a move | `LOFT_TRACE_COPY_ADVICE` | Port: [DIAGNOSTICS.md](../../DIAGNOSTICS.md) tells of it, and `place_result.rs` counts by it which copies come back to the advice |
| What a run copies | `LOFT_TRACE_COPY`, `LOFT_TRACE_CR`, `LOFT_TRACE_VADD` | Open: receipts name them, no test does |
| The Rust's own code | `LOFT_REFREE_BACKTRACE`, `LOFT_TIMELINE_BT`, `LOFT_REF_LEAK_WARN`, `LOFT_LIB_ORDER`, `LOFT_STORE_PROFILE` (`_EACH`), `LOFT_ALIAS_GUARDS`, `LOFT_BUFFER_GUARDS`, `LOFT_LIVE_BUFFER_MISSES` | Leave: a stack of Rust calls, or the cost and the choices of a pass, which no test and no script reads |

Of `LOFT_DROP_COPY_CENSUS` the walk and the verdict are there (`scope_lease_calls.loft`): the line per site is
not, nor its column `liveness`.  The debug log (`LOFT_LOG`) of the port lacks the lines of `scope_debug`, and
its bounds `LOFT_DUMP_DEPTH` and `LOFT_DUMP_ELEMENTS`.

Open for a to c: a run on a Windows machine.  Their tests so far answer for its calls on Linux
(`src/c/tests/win_console.c`), so a red on GitHub's Windows is the first real answer.

**Done when** `debug_wire_test.loft` and the tests of `tests/rpc.rs` for
stepping back pass on Linux, macOS and Windows; `probes/switches.py` shows no `fault`, and each `why` that is left has its reason; and no row of QUESTIONS.md or this file calls a debugging
feature "not offered".  Hand over b and c each on its own.

### 12. The ledger says what is there today

For `cloud-no-rust`, before anything else of its list.  [src-ledger.tsv](src-ledger.tsv) has a row for each
test inside `src/`, and it says what the port still owes before the Rust can go (R20).  Its verdicts are from
the day each file was read, and much was built since.  Bring every row to the state of today.  Verdicts are
written by hand in `src-ledger-judged.tsv`; `probes/src_tests.py --ledger` makes the other file from it.

- **`made` and `open`**: is the property there now?  Then name the test that guards it without the Rust, see
  that test go red on the defect, and write `covered`.  Is it not there?  Then the row stays, with the Part of
  this file that builds it in its note.  A row that no Part names gets one.
- **`leaves`**: may a user notice when it is gone, on any platform, in an answer, a message, a command, a
  file or a speed?  Then it is `made`.  The note of each row that stays says why only the Rust's own insides
  need it.  One is known to be wrong: a directory whose name on disk is not valid UTF-8, which the Rust reads,
  writes and lists (`src/file_access/mod.rs`).  Read those of `src/crash_report.rs` with care: R20 keeps the
  crash report, so only what is its own bookkeeping leaves.
- **`covered`**: the test that a row names exists, runs in CI and passes on the port, not only on the Rust.  A
  script answers that for all of them; read by hand what it cannot decide.
- **The other way round**: what the Rust does and no test in `src/` guards has no row.  Hold the commands, the
  options, the `LOFT_*` switches, the diagnostics and the keys of `loft.toml` of the Rust against the port's,
  and add what is missing to the Part where it belongs.
  **Held side by side** (2026-12-29): every command and option of `--help` is there, and no diagnostic code or
  manifest key is missing but `[placement]` (Part 5, 3) and `wasm-bridge`.  Found by running both, and cured:
  the frame cap of 64 KiB (@C149; the port gave a wrong answer past it), a file without `main` on the
  interpreter, the line about a pin that is behind, and the words and exit codes for a test path, a project
  directory and a `--path` that are not there, and the switch of each warning (`selfhost/tests/cli_outcomes_test.loft`).  Left: `--native`
  does not count the values that wait in nested calls for the frame cap, where the C compiler lays out its
  own frame.
  The switches: 496 of the Rust's `LOFT_*` names stand in no source of the port.  About half put a cure or an
  improvement off ([QUESTIONS.md](QUESTIONS.md), 33); nearly all others trace or count inside the Rust's own
  passes and leave with them; `LOFT_MAX_OPS` is in no build but one with debug assertions.  One is promised
  to a reader and still owed: `LOFT_HOSTED_VERIFY`, which the libraries' CI runs (it comes with compiled
  libraries under an interpreted program, Part 5, 3).  And
  `switch-ab.yml` and `miri.yml` set switches of the Rust alone: they go when it goes.

Then bring the counts and the "not ported" sentences of [README.md](README.md) in line with it, and likewise
the rows of [test-ledger-tests.tsv](test-ledger-tests.tsv) that are not closed.  `loft --check` and reading
are enough for most rows; ask CI for a whole run, not the machine of others.

**Done when** no row is `open`, each `made` row names its Part, each `leaves` row its reason, each `covered`
row a test that runs, and a script says so, which the checks of every push run: a row whose test is gone,
or a new `#[test]` in `src/` without a row, turns it red.  Offer after the `leaves` rows, after the `made`
rows and at the end; the three counts, before and after, go into each offer.

An issue goes by age: take the oldest one you hold first, and file what you find on the way without
claiming it, unless the same commit cures it.

Before a cure, look at the set: which other programs or issues break the same rule, and at which one
place in the port that rule should hold
([ISSUE_TRACKING.md § Look at the set first](../../ISSUE_TRACKING.md#look-at-the-set-first)).

## What others have in hand

Do not take these up: the type numbers and a file compiled alone (@PLN253) — with it the nine
programs of [per-file-handoff.md](../246-port-rule-citations/per-file-handoff.md), where a callee
placed from a header is trusted as a native: all nine still go wrong on `61df71c2` — the time of
`lil_elab` and `lil_middle`, the constant vectors and `inline`, the `--ship` form of
`emit_compare.py`, and the store that
`rules/ownership/O-Complete/a-place-answer-discharged-with-a-default-owns-nothing.loft` leaks on
the port's interpreter.

For whoever has the time of `lil_elab` in hand: `scope_call_writes::fill_hand_ons` fills a table over
the whole program, and is asked once for each function (`def_reshape_hazards_on` → `own_copies_on` →
`copy_rule_set` → `written_through_locals`), so its time grows with the square of the program.

## How to hand it over

```bash
python3 scripts/integration.py update      # the base may have moved
python3 scripts/integration.py check       # what this branch changed, against the base
git push origin HEAD:tuxedo-porter
python3 scripts/integration.py offer --note "Part 0 row 1: …"     # names the loft and the suite commit
```

`offer` replaces the word "finished": the joins take only what is offered.  A suite commit goes to
`loft-lang/loft-suite` under a ref of your own (`refs/keep/porter-<what>`), and a cell joins the suite when
both compilers pass it.

One push per row or per few rows, each with the C comparison of its programs in the commit text
and `Contract: settled — …` or `strained — …`.
