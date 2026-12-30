# The work of `laptop-superinstructions`

How to work, offer and claim: [README.md](README.md).

**Your five cures (#3517, #3518, #3519, #3575, #3601) are joined**, and their cells stand in the language suite.  Merge
`origin/tuxedo-merger` before you go on.  Two things changed on the way: the comparison of two reads of a place is
`crate::data::same_read_place` now, since `src/data` may not name the parser, and the port cites the rules it carries.
So run `scripts/crate_layers.py check` and `scripts/port_citations.py check` before you offer, too; both were red.  A new
`LOFT_NO_` switch needs its word in `scripts/switch_kinds.tsv` (`scripts/switch_kinds.py check`).

Merge `tuxedo-merger` before you offer.  Then run the quick checks: `scripts/ir_walker_audit.py optional
--check-ratchet`, `scripts/pr_checks.py`, and a lifetime scan of the new cells.  Strike the rows below that your offer
cures.

The order: #3606 with #3604 first, since a store that is made although the program skips it is a wrong answer; offer it on
its own.  Then #3171, whose design is read and may be built.

| Order | Work | Done when |
|---|---|---|
| first | **#3606**, a local built into a place whose store does not run, and **#3604**: a `break`, `continue` or `return` inside the value of an assignment leaves the half that was built (`v += [x, if x == 3 { continue; } else { 9 }]` keeps a lone 3). (E-Asgn) and (E-Asgn-Compound) settle it: the value comes first, and nothing is written when it is left. Each rewrite that builds in place says when it holds, and none asks whether the value can leave the statement: one question for all of them, asked in one place, not a test per rewrite. A value that cannot be left keeps its rewrite, so no program gets slower | all rows of the issue's table right in both halves and on both backends; the expected text of `I-Break/a-break-ends-the-loop-walking-the-cursor` corrected to ` 5:a 4:a 3`; the C of programs without such a value unchanged |
| second, holds the pull request | **Eight programs that loft in loft gets wrong and the Rust half gets right**, found by the first check of every program: `B-Ref-Write/3193-a-generic-writes-a-whole-tuple-through-a-link` `F-Ret/3169-a-generic-reads-the-tuple-another-generic-answers`, `G-Mono/3169b-a-generic-calls-one-whose-tuple-keeps-one-type-open` and `T-Proj/3194-a-generic-answers-a-member-of-a-tuple-in-its-own-record` (all four: "refused a `!` on this type: TyTuple", so the question whether a tuple is there, inside a generic), `C-Tuple/3537-a-generics-list-of-tuples-takes-a-member-that-may-be-absent` (a comprehension and a record: 1 and 2 stores too many) and `T-Proj/102b-pass1-expected-errors` `Col-Group/3405-a-write-to-a-variants-collection-reaches-the-group-of-its-own-variant` ("element 1: C 11,9,7 50 keep 6, not C 11,9,7 5 keep 6"; also right before your cures, the cause is not known), `N-Reserve/152-a-store-that-does-not-fit-is-testable-where-it-happened` (exit 1; right before your five cures were joined, so look at the number that does not fit), (the refusals differ). `make lil-diff P=…` names the first layer that differs | all eight right through both halves of `lil_check.py`; offered on their own, before #3171 |
| with it, holds the pull request | **One function less is inlined in the crawler**: the census of the rewrites says "rewrite admitted less often: R-Inline in 18_consumer_crawler: 10 → 9 (c)", on the commit that holds your five cures (the census job of the checks on `integration-ready`). Not yet known whose change it is: find the function first, by the emitted C of that program before and after. The read that logs nothing, or the default a comprehension writes, is the likely one | the function is inlined again, or the reason is written down why it may not be. Do not change the number in the table |
| with it, holds the pull request | **`--dev-soft-halt` stays silent on a fault that the program guards**: `selfhost/tests/soft_halt_test.loft`, `test_a_test_that_goes_on_past_a_fault_fails`, with `z = 0; a = 7 / z; assert(a == null, "x");`. The run must end with 1 and "divide by zero at 1"; with your guarded read that logs nothing it ends with 0 and tells nothing. Read (E-Report) first: the switch is asked for to be told of every fault the run goes on past, so the log may be silent while the switch still tells. No debugging feature may be lost (owner) | the test passes as it is written, on both halves; or, if the rule says that a guarded fault is none, the text of the rule that says so stands in the offer and the test takes an unguarded fault |
| third, one of the oldest | **#3171**: build step 1 of the design on the issue, an answer that is a place in one argument is handed up as a view when the caller only reads it. The rule is right: it is (B-Copy) and (F-Ret) left out where no program can see it, decided at compile time. Four conditions. The body `f@ln<mask>` is asked for only where `variants::in_reach` allows a body today, so a file built alone never needs the inside of another file. A fact the caller needs about a function of another file comes from that file's header, and where the header does not say it the call keeps its copy. A body is made only for a call that uses it. `param_writes` answers for a plain parameter in `copy_view::disturbs` too, as you propose. Step 2 (A or B) waits for numbers | P1 to P5 are cells, right in both halves and on both backends; the table of the issue measured again; on the issue, for `lil_middle`: its build time, the size of its C and the number of extra bodies, before and after |
| fourth | **What is left of #3516**, two places that still read a program in the scope of the standard library. `src/live_reload.rs`, where it parses its shadow of the program: a program that takes a name of the standard library may lose live reload; found by reading, so try it first. And the loft half of `loft debug --native`: the Rust half built its unit in that scope, found no routine and ran everything interpreted; that is cured, the loft half was not looked at | each is tried with a program that defines a name of the standard library; what is wrong is cured in both halves with a test |
| last | **#3609**: `x is Variant { field }` reads a field that its library did not declare `pub`, where `match` refuses it | both spellings refuse with the same words, in both halves |

## Where new cells go

Cells that you cannot push to `loft-suite`:
`doc/claude/plans/236-feature-crossings/probes/p7-match-completeness/suite/<Rule>/`, only the new ones.  All cells you had
there are in the language suite now; the folder starts empty.

Leave alone: #3317, #3339 to #3343, #3355, #3369 and #3370 (tuples and copies), which others have in hand.
