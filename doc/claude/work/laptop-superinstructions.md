# The work of `laptop-superinstructions`

How to work, offer and claim: [README.md](README.md).

Merge `origin/tuxedo-merger` before you go on.

**Leave #3777 now: `tester` finishes it, with your last commit in it.**  Its offer has your forms (the same variant written again, a
captured variable handed on to a `&` function, a text captured inside the closure).  The same for issues #3335 and #3769 to #3771.

**The two reviews are joined** (reference and skills), but for two claims of the `loft-write` skill about a field bound by `is` beside
`and` and `or`: they hold only with your change to those conditions, so offer them with it.  `tester` also takes issues #3335 and #3769
to #3771 from your branch, because #3777 is built on them.  What is left there for you to offer: the names bound beside `and`,
`or` and in a guard (with issue #3768).  Drop the moves of parser files: those functions have gone to other files on `tuxedo-merger`.

**After that offer, in this order:**

**Your offer of the patch updates is read, and wants one change before it is joined.**  Every checksum matches the index of crates.io,
and your text says well what was not tested.  But sixteen of the versions are younger than two weeks, nine of them from the last day of
the year, and no update names a security fix.  A hijacked package is mostly found within days, and the release goes out with our signature.
So offer it again with the versions that are at least two weeks old: block-buffer 0.12.3, cpufeatures 0.3.2, getrandom 0.4.4, hybrid-array
0.4.16, memchr 2.8.4, rustls 0.23.49, schannel 0.1.31, tar 0.4.47 and zlib-rs 0.6.10, with `r-efi` where getrandom needs it.
Leave the others at what `tuxedo-merger` has (`cargo update -p <name> --precise <version>`), so `tokio` stays out and the `wasm-bindgen`
family stays with the browser bundle that was built.  The others come after the release.

1. For the January release, so before the `is` names: the patch updates in `Cargo.lock` that `scripts/thirdparty.py` counts, in one offer
   with the tests that read them.  Then the release row `A-consumer-review` (`doc/claude/CONSUMER_REVIEW.md`): what its tool finds in the
   libraries, and in the games as far as you can read them.  Write the findings down in a page; change nothing in a game.
   After that, three of the oldest issues without a cure, each run on the current line first, because its answer may have changed:
   #3363 (the claim on it is yours, from `laptop`: a file named in a constant table is not packed), #3361 (an absent record written
   through a `&` link leaves the old one in place, and says nothing) and #3372 (a function that answers a closure is read as `fn()`).
   Take the last two with `scripts/claim.py take`.  Both halves, a cell each.
   Then issue #3804: a generator whose handle leaves its function reads released data, and answers wrong without a word.  The cure is a copy
   of the closure, decided at compile time (`D-cor-6` in `formal/coroutines.md`).
2. **Tree copies that need not be made.**  A third of what loft in loft does is copying trees.  `speed` makes the copy itself
   cheaper and writes down which routines make the copies, in the commit text of its offer.  Yours is the step after it: which of those
   copies can go, by your own rule for a lent answer.  Measure `lil_elab` and `lil_middle` before and after.
   The two faster forms are in the line: a copied list of choices leaves out the walk for a variant that owns nothing, and
   `builds_a_closure` and `built_lambda` read the tree where it lies.  The second was never measured; measure it first, with tools
   GitHub built.  What is left, as a share of all instructions of `lil_elab` and `lil_middle` on `164-view-field`, before those two:
   - `scope_fn::children` answers a copy of all children: 7.0 % and 9.0 %.  Its callers in `lil_elab`:
     `binds_a_returned_place_walk` 1.5, `check_path_eligibility_walk` 1.1.  In `lil_middle`: `note_over` 0.9, `handed` 0.5.
   - Others in `lil_elab`: `finish_body` 3.0, `base` 1.9, `splice` 1.1, `check_path_eligibility_walk` 1.0, `text_dest` 0.9,
     `retarget_in` 0.9.  In `lil_middle`: `base` 1.2, `check_with_ivs` 1.0, `convert` 0.9, `vf_field` 0.8, `view_field_reads` 0.8.
   - The cure has the form of `reads_var` in `scope_fn.loft`: match the node, walk each child where it lies.
   - To measure: `ulimit -s 262144`; `lil_elab --emit-std STD default`; then `perf record -F 300 --call-graph dwarf,4096 -e
     instructions:u` on `lil_elab --batch-tests DIR P1 STD PROG.loft` or `lil_middle --batch-close P1 P2 STD`; then `perf script -F
     ip,sym`, and for each sample with `loft_copy*` or `loft_child*` on top count the first `n_…` or `t_…` function below it.
   - `cloud-no-rust` cuts the `scope_*` files at this moment: offer a change there small and soon.
3. Issue #3778 (sealed datagrams on Windows).

Offer them in parts: a few chapters each are joined the same evening.  A chapter you did not finish stays unticked.
What blocks a release stands in `doc/claude/RELEASE.md` § What a release must hold.
A new cell gives its receipt as `@falsified-at: <commit>` with `CHANNEL` and `WITNESS`.

Run `scripts/crate_layers.py check` and `scripts/port_citations.py check` before you offer, too.  A new `LOFT_NO_` switch
needs its word in `scripts/switch_kinds.tsv` (`scripts/switch_kinds.py check`).

Merge `tuxedo-merger` before you offer.  Then run the quick checks: `scripts/ir_walker_audit.py optional
--check-ratchet`, `scripts/pr_checks.py`, and a lifetime scan of the new cells.  Strike the rows below that your offer
cures.

**Shared from now on:** `views_of`, `Uses`, `live_range` and `disturbs` of `src/lent_answer.rs`, with their twins in
`selfhost/src/scope_lent_answer.loft`, also answer for R-CopyView (`src/copy_view.rs`): is a value only read for as long as it
lives.  `speed` makes them visible and builds on them.  Go on changing what is inside as your work needs, and keep what they
answer; where that has to change, say so in the offer.

`speed` has your list of programs whose answer stayed lent in your form; `own_part` holds most of them now.  The last form of
issue #3171, an answer that is one record, goes to `speed` with its views for the answers of calls: you need not build it.

| Order | Work | Done when |
|---|---|---|
| 7 | **#3335**: the body of a `par` loop inside a closure may write a captured value that its workers read, and nothing says so; outside a closure the same loop is refused | the loop is refused with the message it has outside a closure, also where a captured closure that the body calls writes the value; both halves |
| 7, with #3335 | **#3771**: the body of a `par` loop writes what its workers read by handing it to a function value that writes its parameter, and nothing says so | refused with the same message; where the compiler cannot know what the value does, say so on the issue before choosing a refusal; both halves |
| 8, with your cure of #3768 | **#3769** and **#3770**: a capture of an `is` inside another `is`, and of an `is` or a `match` over a captured variable in a closure, shows a later write to the value.  In a function, and in a nested `match`, the capture keeps what the pattern matched (P-Cap-View, L-CapWrite) | the four programs of the two issues answer what the pattern matched, in both halves, with a list, a text and a record as the capture |
| after the two reviews | **#3777**: in a closure a pattern capture shows what another captured closure writes; the same rules as #3769 and #3770.  Take it into that offer if their cure reaches it | its program is right on both backends and in the port |
| waits | **#3709**, what is left: case 2, a walk over a list that another parameter shrinks (`param_aliases`). It needs `Data::fn_def_nr` to find a function in its own file, which is in the work of `projects` for #2749, and so do the captures released twice. Cases 1, 3 and 4 are cured, and a default member that calls another member with them. The issue warns that the check of case 2 then refuses ten places of right code: those places stay as they are, and the check learns to tell them apart | case 2 in both halves, with a cell that has a library beside it; the cells of the issue run again as a library |

## Where new cells go

Cells that you cannot push to `loft-suite`:
`doc/claude/plans/236-feature-crossings/probes/p7-match-completeness/suite/<Rule>/`, only the new ones.  All cells you had
there are in the language suite now; the folder starts empty.

## Rules that hold for every cure

- No second form of a function decides an answer.  Where a caller knows more than the function can see, it hands that in as
  a hidden value, and the function keeps one body.  A second form for speed alone is fine.
- No state that loft adds at run time, and no test at run time that decides a release.  A comparison of places that exist
  already, which releases nothing, is allowed.
- The plain language is enough for a game or a script: a cure never asks such a program to write `&`, `const`,
  `reference<T>` or `array<T>` (GOALS.md).

Leave alone: #3317, #3339 to #3343, #3355, #3369 and #3370 (tuples and copies), which others have in hand.
