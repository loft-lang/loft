<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Both-backend closure switches

Which switch turns off a rewrite of a closure's captures, and what checks it: the scope a lambda
sees, a closure built in a loop, the owner slot through which a closure record holds a capture's
store, and its release.  The other lowering rewrites are in
[BOTH_BACKEND_SWITCHES.md](BOTH_BACKEND_SWITCHES.md), which also lists the falsifiers every entry
here uses.  Both backends share these rewrites, so agreement between them proves nothing:
hand-computed cell values and the switch A/B are the evidence (`loft-suite/rules/closures/`).

## Captures and their records

**`LOFT_NO_ENDED_CAPTURE_SCOPE=1`** (`@FR-B-Scope`, parse time, BOTH backends) offers a lambda
the locals whose block ended before it, so a closure written after a loop shares the loop body's
local — with it off (`Parser::enter_capture_scope`), such a name does not exist in the lambda:
an assignment there binds a local of the lambda's own and a read is refused.  The bisect step
for a closure after a block that reads or writes that block's local.
**`LOFT_LOOP_LOCAL_CAPTURE_UNCONFINES=1`** (`@FR-L-CapOwn`, the scope pass, BOTH backends) reads a
scalar capture, or a local the loop body binds, as a capture the loop REBINDS, so a closure
built as an argument in that loop is not confined to the pass — with it off
(`closure_keep::capture_set_in`), only a store-holding capture set both in the loop and outside
it unconfines the record, and a confined record borrows the function-scope stores it captures.
The bisect step for a closure built in a loop that frees an outer collection it captured.
**`LOFT_NO_REBOUND_CAPTURES=1`** (`@FR-L-CapKeep`, after the scope pass, BOTH backends) leaves
a loop-built closure over a local the loop re-assigns with the scope pass's releases alone — with
it off (`scopes/rebound_captures.rs`), a re-mint of a backing a record holds mints fresh, a rebuild
frees the capture no other name holds, the frame's end leaves a returned record its capture and
releases what a confined record's last pass detached after its cascade, by store identity
(**`LOFT_NO_RELEASE_AFTER_CASCADE=1`** puts them between cascade and free: it runs twice).
**`LOFT_NO_OWNER_HANDOVER=1`** (`@FR-L-CapOne`, after the scope pass, BOTH backends) leaves a
closure record that owns a capture through its owner slot (`<capture>__own`) releasing it at its
cascade — with it off (`scopes/owner_handover.rs`), a record released while another live record
captures the same store hands the ownership over.  The bisect step for a closure that reads a
store an earlier sibling closure released.
**`LOFT_NO_VIEWED_LIFT_HANDOFF=1`** (`@FR-L-CapOwn`, the scope pass, BOTH backends) leaves the store of
a captured local bound a second time through `!` or `??` (`k = b.o!`, `k = mk().o!`, `k = mk() ?? d`)
with the compiler temp that holds it, which frees it under a closure that leaves the function — with it
off (`capture_adoption::viewed_temp_holders`), the build hands it to the record's owner slot.  Guard
`L-CapOwn/3082-a-returned-closure-keeps-the-value-a-second-bind-read-through-a-default.loft`.
**`LOFT_NO_CAPTURED_RETURN_COPY=1`** (`@FR-O-Buffer`, `@FR-L-CapHeap`, the parser's return
promotion, BOTH backends) still renames a returned record local that a closure built in the
function captures onto the hidden return buffer.  With it off (`Parser::classify_ret_promotion`
answers `Bind`), the local keeps its own store and the return copies it into the buffer, so a
rebind after the capture, built apart, displaces no store the frame minted for the buffer.  The
bisect step for a leak of one store per rebind in a function that returns a captured local.
**`LOFT_NO_VALUE_NAMES=1`** (`@FR-L-CapOne`, `@FR-L-CapRebind`, before the scope pass, BOTH backends)
keeps one variable for a fn local whose name holds two captured closures in turn (`g = fn() { f() };
f = made(2); h = fn() { f() }`).  With the pass (`src/scopes/value_names.rs`), a later captured value
that no read confuses with an earlier one has a variable of its own, so each record's owner is
found by name.  Off, `if c { g } else { h }` releases one of the two closures twice.  Guard:
`L-CapOne/2929p-two-captured-values-of-one-local-have-an-owner-each.loft`.

**`LOFT_NO_FN_LINK_BORROW=1`** (`@FR-L-CapOwn`, the parser, BOTH backends) releases the closure a
call through a `&fn(…)` link reads (`f()` with `f: &fn() -> integer`) after that call, though the
link's owner still holds it.  The bisect step for a read after free of a closure called through a link.

**`LOFT_NO_CALLED_ARGUMENT_ANSWER=1`** (`@FR-L-CapOwn`, before and after the scope pass, BOTH
backends) takes the closure a call answers for one it was lent whenever an argument carries a
closure.  With it off (`displaced_closure::answer_is_the_callers`), the callee's body is read: a
parameter it only calls is not its answer, so the caller releases what `either(c, f)()` answers,
and what an assignment displaces.  The same reading picks the callee's moved variant for a closure
nothing names (`either(c, copy(f))`, `variants::unnamed`), a branch with one in every arm included,
and lets that variant hand its parameter on at an exit.  The bisect step for a leaked closure of a
call that takes one.  Guards, in `L-CapOwn/`:
`2929s-an-answer-is-the-callers-where-the-callee-only-calls-what-it-was-lent.loft`,
`2929u-a-closure-nothing-names-is-its-callees-to-answer-or-release.loft`.

**`LOFT_NO_FRAME_FILE=1`** (`@FR-L-CapOwn`, in the scope pass, BOTH backends) looks the function a
body belongs to up by its name from the program's own file.  With it off (`Data::fn_def_nr`), it is
found in the file that declares it.  The bisect step for a capture released twice, or never, by a
function of a file that is used under its own name.  Guard: `L-CapOwn/`
`2749b-a-fn-field-two-files-write-frees-each-capture-once.loft`.

**`LOFT_NO_ONE_CAPTURE_SLOT=1`** (`@FR-L-CapOne`, after the scope pass, BOTH backends) lets every
slot of one closure record release the store it names, so a closure that captures a value beside a
view of it (`q = o.i; fn() { q.a + o.k }`) frees it twice.  With it off (`keep_one_slot`,
`src/scopes/capture_adoption.rs`) the slot that holds the whole value owns the store and the rest
borrow.  The bisect step for a second free in a `__closure_…` record's release, or a drop hook run
twice there.  Guard: `L-CapOne/2929y-one-closure-that-captures-a-value-and-a-view-of-it-frees-it-once.loft`.

**`LOFT_NO_HELD_RECORDS=1`** (`@FR-L-CapKeep`, `closure_keep::records_held`, BOTH backends) asks every
fn-ref of a frame whether it takes over a displaced closure's captures.  By default only the
fn-refs whose binds can give them a record of that build are asked, which keeps a function's C from
growing with the square of its fn-refs.  A release that goes wrong only without the switch means a
bind `records_held` does not see.  Guard: `tests/c_emit.rs`,
`a_kept_record_handover_asks_only_the_names_that_can_hold_the_record`.

**`LOFT_NO_LOOP_BUILDS_COEXIST=1`** (`@FR-L-CapOne`, in the parser and the scope pass, BOTH backends) reads
two closures built in opposite arms inside a loop as never built on one run.  With it off a loop that
builds both runs both, on two passes (`builds_exclusive`, `src/scopes/capture_adoption.rs`), unless the
loop makes the captured value itself.  The bisect step for a second free of a value two closures of a
loop captured.  Guards: `L-CapOne/3067-…`, `L-CapWrite/3067-…`.

**`LOFT_NO_VIEWED_VALUE_CAPTURE=1`** (`@FR-L-CapOne`, in the parser and the scope pass, BOTH backends) lets
a lambda that captures a place in a value (`q = &o.i; fn() { q.n }`, or the variable of a
loop) capture that name only, and leaves a walked vector with no name without one
(`Parser::name_loop_source`).  With it
off (`Function::viewed_values`, `src/variables/mod.rs`) the lambda captures `o` as well, and `o`'s slot
owns the store; a plain bind that can be copied takes its copy instead, where the closure may outlive
it (`kept_plain_captures`, `src/scopes/view_walk.rs`).  The bisect step for a drop hook that never runs in a value a closure captured a
place in, for a second free there, and for a refusal that names a value the closure does not
mention.  Guards: `L-CapOne/3007-a-closure-over-a-place-in-a-value-owns-the-value.loft`,
`L-CapOne/3055-a-closure-over-a-loop-variable-owns-the-walked-vector.loft`.

**`LOFT_NO_LENT_CLOSURE_COPY=1`** (`@FR-L-CapOwn`, before the scope pass, BOTH backends) hands a named
closure itself to a call whose answer nothing names (`f = made(4); either(c, f)()`).  With it off
(`src/closure_copy.rs`), the caller hands over a copy, where every value `f` holds is one factory's
and nobody can tell a copy from the closure, and the callee's moved variant owns it.  Off as well
under `LOFT_NO_CALLED_ARGUMENT_ANSWER=1` and `LOFT_NO_MOVED_VARIANT=1`.  The bisect step for a closure
called through such an answer that leaks, is freed twice, or answers from a value of its own.
Guards, in `L-CapOwn/`:
`2929w-a-named-closure-is-copied-for-a-callee-whose-answer-nothing-names.loft`, and for what is
never copied `2929x-a-closure-a-copy-would-be-told-from-is-never-copied.loft`.

**`LOFT_NO_DISPLACED_CLOSURE_RELEASE=1`** (`@FR-L-CapOwn`, after the scope pass, BOTH backends)
leaves the closure `f = made(1); f = made(2)` displaces to the scan, which declines where `f` is
captured or returned anywhere, and does not end a closure called straight from a call that only
passes it on (`fwd(3)()`).  With it off (`scopes/displaced_closure.rs`), each is released where, on
every path to it, nothing else was given it but a closure or a local that lets go of it in the same
pass of a loop.  The bisect step for a leaked closure record beside
what it captured.  Guard
`L-CapOwn/2929k-a-closure-an-assignment-displaces-is-released-there.loft` and `2929n-…` beside it.

## A capture the closure writes

**`LOFT_NO_NULLABLE_RECORD_CELLS=1`** (`@FR-L-CapWrite`, parse time, BOTH backends) copies a
closure's whole write to a captured `S?` or `E?` into the shared record, so a null or a first
record is lost — with it off (`vectors.rs`, `record_cell_value`), the local lives in a cell every
closure over it reads through.  The bisect step for a nullable record that reads differently
inside a closure and outside it.  Guard
`L-CapWrite/2949-a-nullable-record-a-closure-writes-is-the-functions-variable.loft`.
**`LOFT_NO_CELL_DISPLACE=1`** (`@FR-H-Drop`, the scope pass, BOTH backends) writes such a cell
without releasing the record it displaces, so its `operator drop` never runs
(`Scopes::displaced_capture`).  Guard
`H-Drop/2949-a-closure-that-replaces-a-captured-record-releases-it-once.loft`.
**`LOFT_NO_CLOSURE_CALL_WRITES=1`** (`@FR-B-Copy`, `@FR-L-CapWrite`, the view walk, BOTH backends)
reads a call that may run a closure built in the function as writing none of its captures, so
`x = h[0]!; f(); x` reads what `f` wrote to `h[0]`.  Guard
`B-Copy/2949-a-bind-holds-its-value-when-a-closure-call-writes-the-place.loft`.
**`LOFT_NO_CAPTURE_PLACE=1`** (`@FR-B-Disturb`, `@FR-L-CapHeap`, the scope pass, BOTH backends)
names no place for a record read through a closure's capture (`use_analysis::captured_place`), so
a view of one inside the closure is not copied ahead of the write that changes it.  Guard
`B-Disturb/2949-a-view-of-a-captured-collection-is-taken-before-its-element-is-written.loft`.
**`LOFT_NO_PASS_HANDOVER=1`** (`@FR-L-CapOwn`, the scope pass, BOTH backends) leaves the store a
loop pass makes under the frame's name after a closure took it, so the next pass fills it again
under a closure kept in a struct, or a `return` inside the loop releases what the returned closure
reads (`src/scopes/pass_handover.rs`, `src/scopes/returned_build.rs`).  With the hand-over on, a
store has one owning name at a time: `__pass_own_N` (`__out_own_N` for a returned closure) from the
moment it is made, and null once the build gives the store to the record.  Guards
`L-CapOwn/2961i-a-struct-kept-from-a-loop-owns-what-its-last-closure-captured.loft`,
`L-CapOwn/2961j-a-closure-returned-from-a-pass-takes-what-it-captured.loft`,
`L-CapOwn/2961k-a-vector-a-pass-binds-to-two-literals-goes-to-the-closure-once.loft`.
**`LOFT_NO_PASS_KEEPS_FOR_HOST=1`** (`@FR-L-CapOwn`, the scope pass, BOTH backends) leaves a store
that two closures of a pass capture, each in a struct given to one name, to the slots of the closures,
which release it with a displaced struct or never (`StructUses::staying` in `src/scopes/pass_handover.rs`).
With the rule on, the frame keeps the store under `__pass_kept_N` until a later pass gives the struct
another one, or the struct ends.  It applies only to a struct the frame releases and never moves.
Guard `L-CapOwn/2961m-two-closures-a-pass-gives-one-struct-name-share-a-capture.loft`.
**`LOFT_NO_PASS_SETTLE=1`** (`@FR-L-CapOwn`, the scope pass, BOTH backends) gives no copy to two structs
that outlive a loop pass with closures over one value of it: a struct reads the value of a later
pass, or a store leaks (`Found::settle` in `src/scopes/pass_handover.rs`).  With the rule on, each such
struct gets a copy when the pass ends.  It applies only where the closures read the value and answer
a scalar or a text, so that no program sees the copy.  Guards
`L-CapOwn/3002-two-structs-that-outlive-a-pass-each-keep-its-capture.loft`,
`L-CapOwn/3002b-a-struct-moved-on-in-a-pass-keeps-what-its-closure-captured.loft`.
**`LOFT_NO_CAPTURE_ARM_COPY=1`** (`@FR-B-Copy`, the parser, BOTH backends) copies a captured record
at a bind only where it is the whole value (`x = d`), so `x = if c { d } else { … }`, a `match` arm
and a `??` in a closure bind the captured record itself (`Parser::copy_captured_record`); and a
local rebound from a capture leaks the record it built.  The bisect step for a closure's local
whose write reaches the captured variable.  Guards
`B-Copy/2954-an-arm-over-a-captured-record-is-copied-by-the-bind.loft`,
`O-Owner/2954-a-rebind-from-a-captured-record-releases-the-store-it-held.loft`.
**`LOFT_NO_LOOP_CAPTURE_COPY=1`** (`@FR-L-CapOwn`, the scope pass, BOTH backends) shares a value from
outside the loop with every closure a pass makes and keeps, and one of the pass with every closure
that captured it, and refuses none: two of them release it (`src/scopes/loop_captures.rs`).  Guards
`L-CapOwn/3010-a-closure-kept-from-a-loop-owns-its-copy-of-what-it-captured-outside-the-pass.loft`,
`L-CapOwn/3010b-a-closure-kept-from-a-loop-over-a-value-that-cannot-be-copied-is-refused.loft`,
`L-CapOwn/3371-two-closures-of-a-pass-over-one-value-each-keep-what-they-read.loft`,
`L-CapOwn/3371b-two-closures-of-a-pass-over-one-value-that-is-written-are-refused.loft`.
**`LOFT_NO_STAYING_BORROWS_BESIDE_OWN=1`** (`@FR-L-CapOwn`, the scope pass, BOTH backends) lets the
closure of a struct that stays in the function borrow what outlives it only where all it captured does,
so beside a value of its pass each record releases the outer one too
(`capture_adoption::borrowed_beside_its_own`).  Guard
`L-CapOwn/3365-a-struct-rebuilt-in-a-loop-borrows-what-outlives-it-beside-what-its-pass-made.loft`.
**`LOFT_NO_JOINED_VIEW_CAPTURE=1`** (`@FR-L-CapOwn`, `@FR-B-Copy`, the scope pass, BOTH backends) leaves a
captured local a view where a branch chose what it names (`c = w[i] ?? d`), so the closure's record and the
container's owner both release the store (`src/scopes/joined_captures.rs`).  Guard
`L-CapOwn/3198-a-closure-over-a-view-one-path-chose-takes-a-copy.loft`.
**`LOFT_NO_CAPTURED_LOCAL_COPY=1`** (`@FR-B-Copy`, BOTH backends) binds a captured local again from
another whole local as a pointer, so a closure returned from inside a loop releases the vector whose
element it named (`bind_lowering::captured_whole_copy`).  Guard
`B-Copy/3010c-a-captured-local-bound-again-from-a-loops-element-is-a-copy.loft`.
**`LOFT_NO_CAPTURED_BIND_COPY=1`** (`@FR-B-Copy`, `@FR-L-CapHeap`, BOTH backends) binds a captured local
that a `??` reads before the closure is built plainly to a call's answer, so `k = part(x)` stays in `x`'s
store and the closure's record and `x`'s owner both release it (`bind_lowering::captured_call_arm`).  Guard
`L-CapHeap/a-captured-local-that-a-default-read-first-holds-its-own-copy.loft`.
**`LOFT_NO_CAPTOR_LEAVER=1`** (`@FR-L-CapOne`, the scope pass, BOTH backends) decides at compile time which
of two closures of one name owns the capture they share, where that name leaves inside a closure that
captured it (`capture_adoption::leaver_slots`), or where a name given either closure is what leaves
(`capture_adoption::a_name_decides_the_leaver`): on the run that kept the other closure the returned one
reads a capture the frame released.  Guards
`L-CapOne/3073-a-capture-two-closures-share-leaves-with-the-one-the-returned-closure-holds.loft` and
`L-CapOne/3254-a-name-that-may-hold-one-of-two-closures-over-one-value.loft`.
**`LOFT_NO_MIXED_NAME_RELEASE=1`** (`@FR-L-CapKeep`, the scope pass, BOTH backends) takes a return's
release of the frame's closure for the release of a name that holds a call's closure on that run
(`free_vars::name_outlives_arm_release`), and keeps one exit for the arms that answer such a name
(`held_answer::answer_chosen_apart`): the call's closure leaks.  Guard: the second one above.
**`LOFT_NO_BUILT_RECORD_LEAVES=1`** (`@FR-L-CapKeep`, the scope pass, BOTH backends) lets a function's exit
release the record of the closure its own returned value builds (`free_vars::built_records`).  Guard
`L-CapKeep/3010d-a-closure-returned-as-it-is-built-is-not-released-by-the-frame.loft`.
**`LOFT_NO_REBOUND_CLOSURE_REFUSAL=1`** (`@FR-L-CapOnce`, BOTH backends) lets a name whose closure
another closure captured, or one that holds a closure over a closure, be given another closure
(`kept_closure::rebound_closure_refusals`).  Guard
`L-CapOnce/a-name-in-a-chain-of-closures-is-bound-once-refused.loft`.
**`LOFT_NO_MIXED_CLOSURE_REFUSAL=1`** (`@FR-L-CapName`, BOTH backends) lets a closure capture a name that
may hold closures of different owners (`kept_closure::Body::unowned`).  Guard
`L-CapName/3224-a-captured-name-holds-the-closure-of-one-owner-refused.loft`.

**`LOFT_NO_MIXED_NAME_BORROW=1`** (`@FR-L-CapOwn`, `@FR-H-FreeTwice`, BOTH backends) leaves the record of
`f = fn() { k }; if c { f = made(2) }` with its record local, beside `f`, which releases what it holds
(`scopes::mixed_names`).  Without the switch the record is `f`'s from the build on and borrows what it captured, where
`f` stays in the frame.  A name that is returned moves its record by `closure_keep::binds_all_move`, which
`LOFT_NO_KEEP_MOVE=1` withholds: set both to see the defect everywhere.  Guards
`L-CapOwn/2929x-one-name-for-a-closure-of-the-function-and-one-a-call-made.loft`,
`H-Drop/2929-the-hook-of-what-a-closure-left-behind-captured-runs-where-the-value-ends.loft`.

**`LOFT_NO_CHOSEN_CAPTURE_REFUSAL=1`** (`@FR-L-CapName`, BOTH backends) lets a choice hand out a closure that
another closure captured (`kept_closure::Body::chosen_after_capture`).  Guard
`L-CapName/3274-a-captured-closure-is-no-arm-of-a-choice-refused.loft`.

**`LOFT_NO_GIVEN_ANSWER_REFUSAL=1`** (`@FR-L-CapOwn`, `@C219`, BOTH backends) accepts a function that answers a given
closure at one exit and its own at another, one that hands a given closure back as a value, and a lambda that
answers a closure it captured (`Parser::check_given_answers`); a call through a function value is then not taken to
answer a closure of the caller's own.  Such an answer leaks, or is freed twice.  Guard
`L-CapOwn/3031-a-function-answers-a-given-closure-or-its-own-refused.loft`.

**`LOFT_NO_ARM_CLOSURE_BINDING=1`** (`@FR-L-CapOwn`, BOTH backends) holds the closure an arm `h(i)` answers, `h` a
function value, in a temp of the arm beside the name the choice is given to (`Scopes::arm_bind`); both release it.
Guard `L-CapOwn/an-arm-that-calls-a-function-value-gives-its-closure-to-the-name-alone.loft`.

**`LOFT_NO_GIVEN_ON_DECLINE=1`** (`@FR-H-FreeTwice`, BOTH backends) lets a local that gives its closure to one that
outlives the loop's pass, in `for … { f = h(i); a = if c { f } else { … } }`, release it at its own next assignment as
well, and lets the name an arm's closure has keep it after the assignment (`closure_keep::given_on`).  Guard: the same
cell, `a_name_kept_from_a_loop`.

**`LOFT_NO_CLOSURE_RENULL=1`** (`@FR-H-FreeTwice`, BOTH backends) leaves a function value its old closure where the
compiler sets it to null (`Scopes::scan_set`), so a pass that takes another arm releases that closure a second time.
Guard: the same cell, `alternating`.

**`LOFT_NO_GIVEN_CLOSURE_NAME=1`** (`@FR-L-CapOwn`, the parser, BOTH backends) leaves the call `back(h)`, which always
hands back `h`, a value without a name (`Parser::name_given_closure`), so an exit or another call that takes it
releases it beside `h`.  **`LOFT_NO_OWN_ARM_KEEP=1`** gives `f` one value in `f = if c { f } else { made(2) }`
(`Parser::keep_in_own_arm`), where each arm but `f`'s own is an assignment: the closure `f` held leaks.
**`LOFT_NO_ANSWER_PER_EXIT=1`** reads what a function's answered closure captured off one of its exits
(`capture_takeover::frame_records`), so an answer of another exit leaves its caller with a captured closure
that is released too early.  Guard for the three:
`L-CapOwn/3234-a-closure-handed-back-keeps-its-name-and-its-owner.loft`.

**`LOFT_NO_TUPLE_FN_HOIST=1`** (`@FR-L-CapOwn`, `@FR-T-Ret`, BOTH backends) computes a tuple with a closure in it
after the frame's releases, where a bare closure is computed ahead of them (`returns::answers_a_function`).
**`LOFT_NO_LENT_MEMBER=1`** (`@FR-L-CapOwn`, `@FR-G-Own`, both backends) takes a tuple local to own each closure it
is given (`scopes/tuple_fn_mirror.rs`, `lenders_of`).  A closure of a parameter (`t = (f, 4)`) is then released by the
function and by its caller, and one in a tuple that a generator keeps by the consumer and by the generator.

**`LOFT_NO_QUIET_NATIVES=1`** (`@FR-B-Copy`, both backends) takes a call that reaches a native of the standard library
for one that may run a function value (`unseen_code`).  `n = args[0]!; if asks(s) { len(n.kids) }` then copies the
part, where `s` holds a function value and `asks` reads the environment (issue #3790).

**`LOFT_NO_MADE_OWNER=1`** (`@FR-L-CapOwn`, both backends) gives a closure that is made for a name which may hold the
caller's no owner of its own (`scopes/made_closures.rs`).  `n = f; if c { n = made(2); }` then releases the caller's
closure, or leaves the made one allocated.

**`LOFT_NO_STOP_REBOUND_FN=1`** (`@FR-G-Hold`, run time and the C writer, both backends) leaves allocated, in a
generator stopped early, a closure local whose rebind compares the closure it displaces with the new one
(`gen_facts::stopped_fn_locals`).

**`LOFT_NO_MEMBER_RECORDS=1`** (`@FR-L-CapOwn`, both backends) takes a closure read out of a tuple (`t.0`, a name given
it, the whole tuple) to hold no closure record of the frame.  `if c { t.0 } else { <other> }` then lets go of the record
it answers, or leaks it where the other arm runs.  The first bisect step for a closure out of a tuple that reads another
record's fields.

**`LOFT_NO_TUPLE_ARM_DELIVERY=1`** takes an arm that answers a tuple to hand out every record of the frame, whichever
closure is in it (`capture_adoption::arm_value_delivers_record`), so the arm's own releases are left out.  Guard for
both: `L-CapOwn/3260-a-tuple-with-a-closure-in-it-is-answered-before-the-releases.loft`.

**`LOFT_NO_WRAPPER_NAMED_TO_END=1`** resets a name that a loop pass gives a closure made over another of the pass
(`b = wrap(f)`) once, with its release (`closure_keep::made_over_dead`).  Where a name from outside the loop keeps `b`'s
closure, the release of `f` then finds no name that says the closure is taken over, and frees it.  Guard:
`L-CapOwn/a-chain-of-closures-a-loop-pass-wraps-is-released-whole-or-not-at-all.loft`.

**`LOFT_NO_WRAPPED_BUILD_MOVE=1`** (`@FR-L-CapOwn`, before the scope pass and in it, BOTH backends) leaves a closure
written in a loop to the record local it is built in where a call makes another closure over it
(`f = fn() { i + 4 }; a = wrap(f)`, or the lambda written in the call; `src/scopes/wrapped_builds.rs`).  The end of the
pass then frees it while `a`, from outside the loop, still calls it.  With it off the closure is its name's from the
build on, as a call's answer is.  Guard:
`L-CapOwn/a-closure-written-in-a-loop-moves-to-the-closure-made-over-it.loft`.

**`LOFT_NO_REPLACED_BUILD_LET_GO=1`** (`@FR-L-CapOwn`, `@FR-H-FreeTwice`, before the scope pass, BOTH backends) keeps
the record local of a closure that a call's closure replaces on some paths (`f = fn() { r.a }; if c { f = made(2); }`)
on the paths that leave `f` as it was (`src/scopes/replaced_builds.rs`).  Both then release the closure, or the function
releases what it answered.  Guards:
`L-CapOwn/2929y-a-closure-a-call-replaces-on-some-paths-is-the-names-on-the-others.loft`,
`H-Drop/2929b-the-hook-of-what-a-replaced-closure-captured-runs-once.loft`.

**`LOFT_NO_WRAPPER_CHAIN_NAMES=1`** (`@FR-L-CapOwn`, before the scope pass, BOTH backends) leaves the names of a chain of
closures (`a = wrap(wrap(f))`, `b = wrap(f); a = wrap(b)` in a block of the pass) as the text has them
(`src/scopes/wrapper_chains.rs`): a link then ends ahead of `f`, and `a`, from outside the loop, calls a released closure.
Guard: `L-CapOwn/3401-a-chain-of-closures-a-loop-makes-is-kept-whole.loft`.

**`LOFT_NO_NAMED_WRAPPER_CALL=1`** (`@FR-L-CapOwn`, before the scope pass, BOTH backends) leaves a call through a local that
only ever names one function, or closures of one lambda (`w = wrap; a = w(f)`, `w = mk(10)`), as a call through a function value (`wrapper_chains.rs`): what it
makes is then unknown, and the pass releases `f`.

**`LOFT_NO_VALUE_HAND_OVER=1`** (`@FR-L-CapOwn`, in the scope pass, BOTH backends) lends a closure at every call through a
function value (`a = w(f)`, `w` a parameter, a field or a choice of two; `src/variants/by_value.rs`): the pass that made
`f` then releases it under the `a` that calls it.
Guard: `L-CapOwn/3441-a-closure-made-through-a-function-value-owns-the-one-it-was-given.loft`.

**`LOFT_NO_DISPLACING_WRITE_HANDS_OFF=1`** (`@FR-L-CapOwn`, in the scope pass, BOTH backends) leaves the closure of `z` with
`z` too after `h.k = z`, where the write first releases the closures `h.k` held (`src/scopes/handoff.rs`).
Guard: `L-CapOwn/3565-a-named-struct-written-over-a-closure-hands-its-own-on.loft`.

**`LOFT_NO_RECORD_FRAME_LAYOUT=1`** (`@FR-H-Free`, after the scope pass, BOTH backends) keeps the frame as first laid out where
a closure record's local shares its slot with a local that a later pass made live beside it (`lay_out_closure_frames`).
Guard: the same cell, `made_here`, on the interpreter.

**`LOFT_NO_READ_BESIDE_WRAPPER=1`** (`@FR-L-CapOwn`, before the scope pass, BOTH backends) reads a value the pass captured
by its own name after a call wrapped the closure (`src/scopes/read_beside_wrapper.rs`): the frame then keeps the store, and
the next pass releases it under the kept closure.
Guard: `L-CapOwn/3481-a-value-read-after-a-wrapped-closure-took-it-stays-with-the-closure.loft`.

**`LOFT_NO_CAPTURE_HANDED_ON=1`** (`@FR-L-CapOwn`, `@C180`, BOTH backends) reads no parameter that a function hands on to
the call it answers (`fn nest(f) { wrap(f) }`, `src/capture_takeover.rs`): the caller then releases `f`.

**`LOFT_NO_WRAPPED_BUILD_BORROW=1`** (`@FR-L-CapOwn`, the scope pass, BOTH backends) takes a closure written in the frame and
wrapped by a call for one the frame alone holds (`src/scopes/mixed_names.rs`).

**`LOFT_NO_NESTED_CLOSURE_MOVE=1`** (`@FR-L-CapOwn`, the choice of a moved variant, BOTH backends) leaves the closure
handed to a function whose answer holds it two or more closures deep (`fn nest(f) { wrap(wrap(f)) }`, `a = nest(f)`)
with the caller (`src/closure_depth.rs`, `variants::decide_bound_closure`): no name of the caller reaches the closure made
over `f`, so the pass releases `f` and `a` calls a released one.  Guards:
`L-CapOwn/3442-a-closure-an-answer-holds-deep-goes-with-it.loft`,
`L-CapOwn/3442b-a-closure-read-again-after-an-answer-took-it.loft`.

**`LOFT_NO_NAMED_BUILT_ARGUMENT=1`** (`@FR-L-CapOwn`, before the scope pass, BOTH backends) leaves a lambda written inside
such a call without a name (`fn plus(f) { wrap(fn() -> integer { f() }) }`, `src/scopes/wrapped_builds.rs`), so nothing can
hand it over and its frame releases it.  Guard: the first of the two above.

**`LOFT_NO_WRITTEN_ANSWER=1`** (`@FR-L-CapOwn`, before the refusals and the scope pass, BOTH backends) keeps a call of a
function that writes a closure to its `&` parameter (`fn sets(l: &fn() -> integer, f: fn() -> integer) { l = fn() ->
integer { f() }; }`) as it is; `src/scopes/written_answers.rs` otherwise makes `sets(a, f)` the bind `a = …` of what a
twin of the function answers.  With the switch the closure `a` held is never released, or `a` calls a released one.
Guard: `L-CapOwn/3403-a-closure-written-to-a-parameter-replaces-the-callers.loft`.

**`LOFT_NO_WRITTEN_RELEASE=1`** (`@FR-L-CapOwn`, before the refusals and the scope pass, BOTH backends) keeps a call that may
replace the closure its `&` argument holds (`fn some(l: &fn() -> integer, c: boolean) { if c { l = made(7); } }`) as it is;
`src/scopes/written_releases.rs` otherwise calls a twin (`<key>@rl<mask>`) that releases the old closure at each write.
The twin's own frame then releases none of the closures it wrote there.  No twin is made where the function replaces a
closure it built over a local that its later text still names: the function keeps that one's release.
With the switch the closure the argument held is never released.
Guards: `L-CapOwn/3443-a-closure-a-call-may-replace-is-released-by-the-write.loft`,
`L-CapOwn/3443c-a-closure-built-and-replaced-in-one-body-ends-at-the-later-write.loft`.

**`LOFT_NO_WRITTEN_NAME=1`** (`@FR-L-CapOwn`, before the refusals and the scope pass, BOTH backends) keeps the one name of a
local that a call gives another closure and a later closure captures (`wt(g); h = fn() { g() }`,
`src/scopes/written_answers.rs`); in a loop the closure the call wrote is then never released.
Guard: `L-CapOwn/3443b-a-closure-a-call-wrote-and-a-closure-captured-ends-with-the-pass.loft`.

**`LOFT_NO_PASS_END_VIEW_RESET=1`** (`@FR-L-CapOwn`, `@FR-H-FreeTwice`, the scope pass, BOTH backends) leaves a loop
pass's view of a closure pointing at the record that pass released (`closure_keep_pass_end`, `src/scopes/closure_keep.rs`).
A closure kept from an earlier pass and replaced after the loop is then held against that released record.  Guard:
`L-CapOwn/3371c-a-closure-kept-from-an-earlier-pass-may-be-replaced-after-the-loop.loft`.

**`LOFT_NO_NULL_ARM_RELEASE=1`** (`@FR-O-Complete`, the scope pass, BOTH backends) writes the `null` arm of a branch in a
loop into the branch's temporary without releasing what an earlier pass left there (`release_ahead_of_null_arms`,
`src/scopes/arm_lift.rs`): `h = H { f: if i == 1 { null } else { mk(i) } }` leaks a record.  Guard:
`O-Complete/3415b-a-null-arm-in-a-loop-releases-what-the-last-pass-made.loft`.

**`LOFT_NO_OUTLIVED_CLOSURE_REFUSAL=1`** (`@C220`, a refusal, BOTH backends) compiles a call that puts a closure in a
struct or a `&` closure which outlives the one it calls (`src/scopes/outlived_closures.rs`).  The program then reads a
released store.  Guard: `L-CapOwn/3402-a-struct-that-outlives-the-closure-it-calls-refused.loft`.

**`LOFT_NO_DISPLACED_OWNER_RELEASE=1`** (`@FR-L-CapOwn`, the scope pass, BOTH backends) leaves behind what the owner slot
of a closure holds when another closure is written over it, and lets the closures of one field share a captured struct that
gets another value (`src/scopes/displaced_owner.rs`).  The program then leaks a store per replaced closure, or frees one
twice.  Guard: `L-CapOwn/3736-a-closure-written-over-in-a-field-lets-go-of-what-it-captured.loft`.

**`LOFT_NO_SHARED_OWNER_SLOTS=1`** (`@FR-L-CapOwn`, the parser and the scope pass, BOTH backends) gives the record that the
closures of one struct field share no owner slots (`Parser::add_capture_owner_slots`), and takes what a closure owns from
the local it copied, with or without a slot for it.  Two closures over one struct, written one after the other, then free it
twice.  Guards: `L-CapOwn/3803-each-closure-written-into-a-field-lets-go-of-what-it-captured.loft`,
`L-CapOwn/3736b-a-field-that-closures-of-two-functions-fill-releases-once.loft`.

**`LOFT_NO_BLOCK_END_RELEASE=1`** (`@FR-L-CapOwn`, `@FR-H-Drop`, the scope pass, BOTH backends) leaves behind what a closure
took over at the end of a local's block when a later write of the field displaces it (`src/scopes/displaced_owner.rs`).
Guard: `H-Drop/3803-a-hook-runs-for-each-struct-that-the-closures-of-one-field-held.loft`.

**`LOFT_NO_STAYER_WITNESS=1`** (`@FR-L-CapOwn`, the scope pass, BOTH backends) lets a closure in a struct that ends before the
captured local take the local's store, which the closure only borrows (`src/scopes/scan.rs`).  The program then leaks it.
Guard: the same cell as `LOFT_NO_SHARED_OWNER_SLOTS`.
