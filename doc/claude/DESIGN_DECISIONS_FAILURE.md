<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Design decisions — failure

The entries of the [decision register](DESIGN_DECISIONS.md) about what a running program does when something cannot produce a value, and what stops it.  Each states
the decision, its reason and what would reopen it; its **record** link opens the question, the
trade-offs and the evidence in [DESIGN_DECISIONS-history.md](DESIGN_DECISIONS-history.md).

---

## C66 — Production loft programs never abort on user-attributable edge cases (development may halt)

**Decision.** A production run (`--production`, the logger's `production` flag) never aborts:
`panic` and a failed `assert` log, set `had_fatal` and continue; in development they halt with a
typed error.  Calculation faults yield null in EVERY mode (@C80); a `{…}` interpolation never raises.
A failed `assert` and a failed `x!` take the same path: what they proved for the compiler
(`(N-Guard)`, `(N-Present)`) may then be absent, and the program goes on with it, reported.
**Running out of what the machine gives ends the run, in production too** (owner): the stack, the memory or the
store table is used up, and there is no value to go on with.  It is not an edge case of one call but of the whole run:

| What is used up | How a program gets there | What is told |
|---|---|---|
| The stack | a function that calls itself without end, or two that call each other; a sound recursion that is deeper than the stack holds; large frames; the same inside a `par` worker | the function, its line and the calls above it, at `limits::MAX_CALL_DEPTH`; a `--ship` build ends where the machine's stack does, with a message that names the cause and the command that finds the line |
| The memory | a list that grows without end | which type holds it, and in how many stores |
| The store table | more live stores than it has places | `store table exhausted` |

Going on with null in place of the call that is refused is declined: where a function calls itself twice, every level
doubles the calls that are still tried, so the program hangs without a word.
**Why.** loft's targets — games, scenes, servers — must not stop; a frozen program is worse than a
wrong value, while a developer wants the loud stop.

**Revisit when.** A deployment shape surfaces where log-and-continue is wrong.  Decided
2026-05-11, calculation faults revised by @C80 on 2026-06-24 — [record](DESIGN_DECISIONS-history.md#c66--production-loft-programs-never-abort-on-user-attributable-edge-cases-development-may-halt).
**Holds at:** `@C66` — `./scripts/idx tag:@C66`: production continues on both backends
(`tests/panic_halts_both_backends.rs`, a narrowing assert and `x!` among its production cases),
the locked-store write too (`tests/locked_writes.rs`).
**Catalogue:** @F38 (arithmetic safety), @F44 (logging — panic/assert).

## C67 — Fail at startup, not at runtime (no programmer-side try/catch for internal bugs)

**Decision.** No `try`/`catch`, no `#panic_safe`, no defensive boilerplate for internal bugs: an
internal bug is refused at compile time (no reachable `todo!()`), a startup fault exits non-zero for
the supervisor, and a steady-state external fault (network, disk) is handled inside the LIBRARY
behind a clean API.  User-domain errors as values stay allowed.  **Why.** Wrap-everything burdens
every programmer and hides crashes from the supervisor.

**Revisit when.** A class of internal bug escapes compile-time analysis, or typed errors grow
more boilerplate than a catch would — the typed-error mechanism may then evolve; try/catch for
internal-bug recovery stays closed.  Decided 2026-05-13 — [record](DESIGN_DECISIONS-history.md#c67--fail-at-startup-not-at-runtime-no-programmer-side-trycatch-for-internal-bugs).
**Holds at:** `@C67` — `./scripts/idx tag:@C67`: `try`/`catch` refused by name; a reachable
unimplemented native refused at compile time and at startup (`tests/exit_codes.rs`).
**Catalogue:** @F44 (logging — panic/assert).

## C80 — The spreadsheet fault model: nothing stops a running calculation

**Decision.** A calculation that cannot produce a value — division by zero, integer overflow, an
out-of-bounds index, a deref of an absent value — yields null and execution continues, identically
in development, test and production.  An unguarded division or modulo by zero, and an index
out of range, also log ONE Warn line naming the fault (`divide_by_zero`, `index_out_of_bounds`)
wherever the operation sits — a statement, a `return`, an argument, a format-string hole — on
both backends; a site the program guards (`?? d`, a null check) logs nothing, since the program
already inspects it (owner, 2026-10-21).  A divisor that is a constant zero is a compile-time
warning (`divide-by-constant-zero`), and `--dev-soft-halt` names each fault in development.
Tests observe faults through the log.  `panic` and `assert` are not calculations:
they halt in development and tests and log-and-continue in production (@C66).  Startup failures still
stop (@C67).  **Why.** As in a spreadsheet, one bad cell never stops the others: degradation stays
local, with no unwinding or cleanup blocks to get wrong.

**No runtime exceptions — ever.**  Nothing a running program does stops it: no new runtime error
kind, no check that halts, and any found is removed.  The only halts — `panic`, `assert`, the
call-depth limit and a write to a locked store (`@FR-H-WriteLocked`) — happen in development and
test builds only; in production the locked write is logged and discarded, and the depth limit
reports the recursion fully ([@PLN177](plans/177-growable-stack.md); until it lands,
[CAVEATS.md](CAVEATS.md#recursion-depth-is-capped-and-the-cap-halts-the-run)).  A fix uses
instead a compile-time refusal, a compile-time warning that a construction needs inspecting, the
programmer's OWN optional inspection of one expression (`?? fallback`, a checked result), or null
with a log line: every fault answers a value the programmer MAY inspect on that expression.

**Revisit when.** Silent null-and-continue loses critical information for a consumer — and even
then the fix is more observability, never a halt.  Decided 2026-06-24 — [record](DESIGN_DECISIONS-history.md#c80--the-spreadsheet-fault-model-nothing-stops-a-running-calculation).
**Holds at:** [formal/operational.md](formal/operational.md) @FR-E-Uncomp, @FR-E-Report.
**Catalogue:** @F38 (arithmetic safety), @F1 (null model), @F44 (logging — panic/assert).

## C130 — A store carries its own failure arm: else after the assignment

**Decision.** An assignment statement may end in `else { … }`, run exactly when the store did not
take: an index out of range, a null index, a write through `nullref` at any step of the chain, a
narrow slot the value did not fit, a lock fault.  The place is spelled once; the store stays a
statement (a store in condition position is refused) and has no success arm.  An unguarded dropped
write logs one Warn line in every build kind — that log is the default resolution, and a missing
`else` is never diagnosed.  `else` supersedes `if !place`, which stays accepted.  **A lock fault is
not a dropped write:** writing a locked store is a program error, not a missing element, so
unguarded it halts a DEVELOPMENT run with the lock report, and a production run logs and discards it
(`@FR-H-WriteLocked`, @C80).  **Why.** Re-spelling the place copies a chain exactly where the copy
goes wrong, and re-reads instead of reporting; a store as a condition is the `=`-for-`==` typo; `||`
or `??` would give "or" a third meaning; a result wrapper is declined by @C89.

**Revisit when.** A consumer shows the Warn line is noise in a real program — and even then the
answer is a cheaper guard (`else {}`), never a mode split or a compile-time nag.  Decided
2026-09-28 — [record](DESIGN_DECISIONS-history.md#c130--a-store-carries-its-own-failure-arm-else-after-the-assignment).
**Holds at:** `@C130` — `./scripts/idx tag:@C130`.
**Catalogue:** @F1 (null model), @F38 (arithmetic safety) · [@PLN178](plans/178-store-else.md) · `formal/heap.md` `(H-WriteOOB)` / `(H-WriteNull)` / `(H-WriteLocked)`, `formal/operational.md` `(E-Uncomp-Seen)` / `(E-Report)`.

## C131 — A cast to a variant answers the variant: a provable miss is refused, an unproven one defaults and warns

**Decision.** `s as V` casts an enum value to one of its variants.  A miss the compiler can prove —
the value is known to be another variant — is a compile error.  Otherwise the result is a non-null
`V`: on a miss, `V` with every field at its default (`(D-Rec)`), never null; a variant with no
default refuses the cast.  An unchecked cast WARNS (`variant-cast-default`), as an unguarded
division does, unless it is checked directly — inside `if s is V { … }` — or spelled `s as V?`, the
checked form, which answers null on a miss.  A text parsed `as E` for a plain enum follows the
same rule: a literal naming no variant is refused, and a runtime text naming none answers E's
first-declared variant (`(D-Enum)`) and warns (`enum-parse-default`) unless written `as E?` or
followed by `?? <variant>`.  **Why.** A cast that can answer null while typed
non-null lied to every check after it (`!c` was reported "always false" and printed true); a
default keeps the promised type, and the warning says where the default can be taken.

**Revisit when.** A program needs the other variants' data at the cast site — the answer is `match`
or `is`, not a wider cast.  Decided 2026-09-29 (owner) — [record](DESIGN_DECISIONS-history.md#c131--a-cast-to-a-variant-answers-the-variant-a-provable-miss-is-refused-an-unproven-one-defaults-and-warns).
**Holds at:** `@C131` — `./scripts/idx tag:@C131`.
**Catalogue:** @F5 (checked cast), @F30 (is variant check) · `formal/types.md` `(N-Cast)`, `(D-Rec)`.

## C142 — A null inside a `{…}` hole renders plain `null`, never the reason it is null

**Decision.** A hole whose value is null renders `null` — the rendering `(F-Render)` gives a null
of its type — whether the null was stored, inherited or produced by a fault inside the hole
(`{a / b}` with `b = 0`, `{v[9]}`, `{5.0 % 0.0}`).  No hole kind annotates it with a cause, on
either backend, and nothing switches one on.  The fault itself is unchanged: it yields the null
value and the program continues (@C80, `(E-Uncomp)`), and formatting never traps (@C66).
**Why.** The same null rendered differently by where the fault sat — `"{a/b}"` against
`c = a / b; "{c}"` — and keeping a cause attached to a hole's null cost four defects in a row,
each a cause shown, lost or worn by the wrong hole.  The value is what a hole shows; *why* a
value is null belongs to the program's own inspection (`??`, a test) or the log.

**Revisit when.** Not stated.  Decided 2026-10-08 (owner) — [record](DESIGN_DECISIONS-history.md#c142--a-null-inside-a--hole-renders-plain-null-never-the-reason-it-is-null).
**Holds at:** `@C142` — `./scripts/idx tag:@C142`: the hole's nullable rewrite in the parser
(`src/parser/objects.rs`) and the null test before a type's own `to_text`
(`src/parser/collections.rs`), `formal/formatting.md` `(F-FaultSafe)`, guard
`loft-suite/rules/formatting/F-FaultSafe/a-hole-whose-value-faults-or-is-null-renders-plain-null.loft`.
**Catalogue:** @F38 (arithmetic safety) · `formal/formatting.md` `(F-FaultSafe)`, `formal/operational.md` `(E-Uncomp)` · reads @C66, @C80.

## C148 — A parsed value carries its own parse errors, wherever the whole value goes

**Decision.** `x#errors` is a `vector<text>` with one entry per value that did not fit in the
`Type.parse(…)` call (or the `text as T` cast) that built the value `x` holds — a record, a
struct-enum or a vector — whichever form built it: the one-step `Type.parse(text)` and the
staged `Type.parse(json_parse(text))` both name EVERY mismatch there, and a value that did not
fit leaves its field at the type's default while the values around it are kept (owner,
2026-10-16, loft#2028).  Reading it changes nothing.  The entries are part of that value: they go with it
when the WHOLE value is bound, rebound, passed, returned from a function or copied to another
variable, whichever way the compiler delivers it (a move, an exchange of stores, a copy).  A
value built any other way has none, and neither has a part copied out of a parsed value or a
parsed value stored into a field or an element; a VIEW of a part answers for the whole it lies
in.  A parsed vector that grows keeps its own.  Asking a variable that is neither a record nor
a vector is refused at compile time.
**Why.** One register for the whole program answered for the LAST parse, so `a#errors` reported
on `b` once `b` was parsed, and it was one text the read cleared, so the loop a programmer
writes walked characters and a second read answered nothing.  And a delivery that copies must
answer as one that moves does, or the answer would follow an optimisation.

**Revisit when.** A consumer needs the errors of a value stored inside another.  Decided 2026-10-12
(owner) — [record](DESIGN_DECISIONS-history.md#c148--a-parsed-value-carries-its-own-parse-errors-wherever-the-whole-value-goes).
**Holds at:** `@C148` — `./scripts/idx tag:@C148`: the store's content (`Store::parse_errors`,
emptied by `Store::init`, exchanged by `Store::swap_contents`), `Stores::deliver_parse_errors`
and its vector form at the whole-value writes, the accessor's lowering
(`src/parser/objects.rs`), guards
`loft-suite/attic/scripts/a-record-errors-read-answers-for-its-own-parse.loft` and
`loft-suite/attic/scripts/a-vector-errors-read-answers-for-its-own-parse.loft`.
**Catalogue:** reads C80 (a value read never raises: the errors are asked, not thrown).

## C155 — A tail self-call the frame cannot jump stays a call with a warning, never silently

**Decision.** A self-call in tail position is a jump that reuses the frame (`(R-TailSelf)`,
[formal/rewrites.md](formal/rewrites.md)).  Where the frame cannot be reused — an argument that
makes a fresh value or names a local for a store-held parameter, a text or `&` parameter handed
anything but itself, a parameter whose frame copy the jump cannot hand on (a tuple's), a `&`
local, a result of a kind the scope pass delivers through no
place (a closure, a tuple holding one or a tuple), a generator, a `parallel` block or a closure in
the body — the call stays an ordinary call and `warning[tail-call-not-jumped]` says so at the
call (for a generic, at each instance), naming the variable, the cost (a development build stops
it at 10 000 frames) and the cure: write the recursion as a loop, pass a part of a parameter, or bind the
call's value to a local before returning it when a call is meant.  A compile error is kept for a
program that certainly fails.
**Why.** When the language can implement a construct correctly and efficiently, it does; a
refusal is only for a program that certainly fails, and a call that stops at 10 000 frames
fails only for some inputs, the same bound an ordinary recursion has.  It is never left a call
SILENTLY, because a recursion that works for small inputs and overflows at ten thousand frames
is a wrong answer that arrives late; and the warning gates a library's CI, so the libraries
ship without the slow shape (DIAGNOSTICS.md § Diagnostic tiers, its second clause).  The warning
and the pass share one predicate (`tail_frame::admit_frame`), so what is warned is exactly what
stays a call, and the pass asserts it finds every tail call the parser admitted.  Each clause the jump gains (the copy of a fresh argument, @PLN91 S1.1b) removes a
shape from the warning.
**Holds at:** `@C155` — the warning in `src/parser/definitions.rs` (pass two, beside the
per-function lints) and per instance in `src/parser/generics.rs`, `admit_frame` and
`declared_params` in `src/tail_frame.rs`; guards:
`tests/error_messages/cases/63_a_tail_self_call_the_frame_cannot_jump_warns.loft`,
`tests/e1_code_set.rs` (`tail-call-not-jumped`), and in loft-suite
`rules/rewrites/R-TailSelf/a-tail-self-call-the-frame-cannot-jump-warns.loft`.
**Catalogue:** `formal/rewrites.md` `(R-TailSelf)` · `formal/calls.md` `(F-ParamHeap)`,
`(F-ParamNoAssign)` · COMPATIBILITY.md § The error surface is one-directional

## C196 — A fault that abandons a call releases what that call made, at the call's end: teardown, not a decision about an owner

**Decision.** Two faults jump out of running code instead of answering null (@C80): a halt that
ends a test, and an `assert`, `panic` or stack overflow inside a lazy collection's driver, which
ends that driver call on every build while the program goes on.  The jump skips every
scope-exit free of the frames it leaves.  At the abandoned call's end, every store made since
the call began, and not freed by its frames before the fault, is released: the test runner's
`loft_release_stores_since`, the driver window (`loft_lazy.h` after its `setjmp`, and
`Stores::lazy_watch_end` on the interpreter).  This is teardown, as a process exit releases
everything, and RUNTIME_LIFETIME.md's § What counts says so: it chooses no owner, so it needs no
§ Allowed row.  A store made inside the call that the program keeps lives in a store made before
the call — a row the driver inserted is in its collection's store — and stays.
**Why.** Releasing nothing leaks: 1000 contained driver faults left 1000 stores (about 8 MB) in a
shipped program, and a test expected to fail made a passing suite report a leak.  An exit
placed in every frame by the compiler is the cleanup block @C80 refuses, and it costs code that
never faults.  An operating-system process per test exists on neither Windows nor wasm, and a
driver's fault happens inside a program that keeps running.  The release happens at one point,
covers everything the call made, and decides between no holders.
**Revisit when.** A store made inside an abandoned call must outlive it (the sweep would free a
live store), or a cheaper form needs nothing at run time.  The per-call text hold table
(`LOFT_HALT_RELEASE`) is the same teardown paid on every call and is not covered here: it is
@PLN239 P8's.  Decided 2026-12-10 —
[record](DESIGN_DECISIONS-history.md#c196--a-fault-that-abandons-a-call-releases-what-that-call-made-at-the-calls-end-teardown-not-a-decision-about-an-owner).
**Holds at:** `@C196` — `loft_release_stores_since` (`src/c/loft_rt.h`), the driver window in
`src/c/loft_lazy.h`, `Stores::lazy_watch_end` (`src/database/lazy.rs`), RUNTIME_LIFETIME.md
§ What counts; guards `tests/panic_halts_both_backends.rs`
(`a_fault_releases_what_the_abandoned_call_made_on_both_backends`, the driver window on both
backends) and `tests/c_emit.rs` (`a_halted_c_test_releases_the_stores_its_frames_made`, the
test main).

## C200 — The exit code names the phase that stopped the run; several outcomes give the most severe

**Decision.** Running, checking or testing a program exits with a code that says which phase
stopped it: 0 it ran and every check held; 1 it ran and failed (an `assert`, a fault, a failed
test, a program's own `exit(n)` is its own); 2 the command line names nothing to run (an
unknown option, a program file or tests path that is not there); 3 refused before anything ran
(an error diagnostic, a library that does not load); 4 refused only because warnings are denied;
124 past its time bound; 101 a defect in loft (a panic).  A run with several outcomes — a
`loft test` over many files, `--deps` — exits with the most severe, ranked 101, 3, 4, 124, 2,
1.  The code never carries a diagnostic: the text names what went wrong.  Other subcommands
answer 0, 1 for "the command failed", and 2 for a command line they cannot read.
**Why.** A script, a CI job or a harness can tell "loft refused the program" from "the program
ran and failed" without reading the text.  With one code for both, a refusal and a failed
assertion looked alike to every caller, and the self-hosted front end's gate filed 185 of its
holdouts under one undifferentiated "exit 1".  A diagnostic per code fits neither the 8 bits of
an exit status nor a run that reports several, and it would freeze every diagnostic twice.
**Revisit when.** A caller needs a distinction the phases do not make (a refusal of one
backend only, a missing native toolchain), or a platform reserves one of these codes.  Decided
2026-12-12 — [record](DESIGN_DECISIONS-history.md#c200--the-exit-code-names-the-phase-that-stopped-the-run-several-outcomes-give-the-most-severe).
**Holds at:** `@C200` — `src/exit_code.rs` (the table and `worst`), `report_parse_diagnostics`,
the `--check` deny, the unknown-option and missing-file exits and the `--deps` total
(`src/main.rs`), `run_tests` (`src/test_runner.rs`), `limit_exceeded`
(`src/crash_report.rs`); the self-hosted runner's twin (`selfhost/src/lil_test_run.loft`
`worse_exit`, `lib/loft_testkit/src/lil_test_diag.loft` `DiagVerdict.exit`); `loft --help`;
LOFT_TEST.md; guard `tests/exit_codes.rs`
(`the_exit_code_names_the_phase_that_stopped_the_run`).

## C202 — A shipped build carries no assertion; what it skips has no effect

**Decision.** A shipped build (`--ship`) never halts on an assertion and pays for none: an
`assert`, a field's `assert`, and a call of an assertion helper (a function answering nothing
that is assertions once they are gone, `assert_eq` and `assert_ne` among them) compile to
nothing there when nothing they evaluate has an effect.  A condition with an effect keeps its
evaluation and loses the halt; a helper call with an effectful argument stays.  A development
or test run halts on a failed assertion, `--production` logs it and goes on (@C66).  An
assertion's facts (`@FR-N-Guard`) keep their meaning for the compiler in every build: they
change what it accepts, never which check it emits.
**Why.** A coding standard that asks for assertions — invariants, progress checks, a loop's
bound — must not make the code that ships slower: production is the build that values safety,
a shipped one the build that values speed.  Removing only what has no effect keeps one program
with one answer: a shipped build answers as the program with its assertions deleted.  Warning
an effectful condition instead would gate correct programs on a judgment the compiler can make
itself.
**Revisit when.** A shipped program needs one assertion kept (a check whose failure must stop
it), which wants a spelling of its own rather than an exception to this rule.  Decided
2026-12-13 — [record](DESIGN_DECISIONS-history.md#c202--a-shipped-build-carries-no-assertion-what-it-skips-has-no-effect).
**Holds at:** `@C202` — `src/parser/ship_assertions.rs` (the strip, the effect test, the
helpers), `Parser::parse_main` (`src/parser/passes.rs`, run once when the program's parse
ends), `unused_texts` (`src/c/body.rs`); formal/operational.md (E-Assert), formal/types.md
(N-Guard), NATIVE.md § Optimisation tiers, STDLIB.md; guards `tests/panic_halts_both_backends.rs`
(`a_shipped_build_carries_no_assertion`, `a_shipped_build_keeps_the_effect_of_an_assertion`).

## C208 — `exit(n)` ends the program at the call: what was written is out, no program code runs after it

**Decision.** `exit(n)` ends the program where it is called, in every build: the output and the
files written before it are out in order, the status is `n` modulo 256, and no program code
runs after it — no statement, and no `operator drop` in any frame, `par` worker or generator.
Under `loft test` it ends the test as a failure naming the code.  `panic` and a failed `assert`
end the same way where they halt; `--production` demotes them (@C66), never `exit`.  The rule
is `formal/calls.md` `(F-Exit)`.
**Why.** A program that calls `exit` has given its verdict, and every real call in the tree is a
command-line tool giving up with `exit(1)` or `exit(2)` (45 calls over 21 library and consumer
repositories).  Unwinding to run the release hooks (Python's `sys.exit`) needs a path through
every frame on both backends and a way to stop `par` workers, for hooks whose only effect — a
window or a device closed — the process's end gives anyway; no hook in the tree has an effect
that outlives the process.  Rust's `process::exit`, Go's `os.Exit`, Java's `System.exit` (no
`finally`) and C++'s `std::exit` (no stack destructors) end the same way, and each flushes what
was printed.
**Revisit when.** A library needs an effect at the program's end that the process does not give
back — a terminal mode restored, a temporary or lock file removed: then an end-of-program hook
(C's `atexit`, Java's shutdown hooks) is added on top, run by `exit` and by a normal end alike.
Decided 2026-12-16 — [record](DESIGN_DECISIONS-history.md#c208--exitn-ends-the-program-at-the-call-what-was-written-is-out-no-program-code-runs-after-it).
**Holds at:** `@C208` — `n_exit` (`src/native.rs`), `RuntimeError::exit` and `exit_program`
(`src/runtime_error.rs`), `loft_exit` (`src/c/loft_rt.h`), `is_halt_call`
(`src/parser/control.rs`); formal/calls.md (F-Exit), STDLIB_RUNTIME.md § `exit`; guards
`tests/exit_codes.rs` (`an_exit_ends_the_program_where_it_is_called_on_both_backends`,
`an_exit_in_a_test_names_its_code_on_both_backends`) and `loft-suite/rules/calls/F-Exit/`.
