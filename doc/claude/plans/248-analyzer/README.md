<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 248 — A loft analyzer

Plan id `@PLN248` — [loft-lang/plans#248](https://github.com/loft-lang/plans/issues/248).

## Status

**Open — the listing (`P1`) is built and measured; nothing after it is.**

loft answers a hazard where C leaves it undefined: an overflow, a division by zero or an
index out of range gives null, a failed file call gives a `FileResult`.  The answer is defined
and the program still goes wrong when nothing reads it.  [CERT_C.md](../../CERT_C.md) counts 9
such rules as "defined" and 12 more as "open", where nothing checks at all.

The compiler already knows part of it.  A divide, remainder, add, subtract, multiply or index
read whose null is read — the operand of `??`, a value a null test follows — compiles to the
operator's `Nullable` twin, and every other one to the plain operator (`@FR-E-Report`).  That
is said at run time only, in the log and by `--dev-soft-halt`, and only for a path a run takes.

This plan says it before the program runs, and then extends the same reading to the hazards
the compiler does not classify: a discarded failure, outside data that reaches a place which
trusts it, and a result that depends on the order two effects happen in.

## Goal

`loft analyze` lists, for any loft program, the places where a null answer, a failure answer,
outside data or the order of two effects can make the program go wrong with nothing in the
source standing against it, and loft's own source is held to a count of them that only
shrinks.

## Effort + design

- **Effort:** H over all phases; `P1` was S.
- **Design:** ✓ for `P1`, ~ for `P2`–`P3`, — for `P4`–`P6` (each opens with its own listing,
  which is its design probe).

## The design in one paragraph

The analyzer is a loft program ([`tools/analyze/`](../../../../tools/analyze/listing.loft))
that reads the compiled program image (`loft --emit-image`, the `ir::Bundle` of
`lib/loft_ir`).  The image is what the compiler built, so the analyzer needs no parser of its
own, reads every program the Rust compiler accepts, and reads the loft front end's image
unchanged.  It is one implementation, in loft, of something neither compiler has; a check
that later becomes a compiler diagnostic (`P6`) is built in both, as any diagnostic is.

**A site has three states**, and the analyzer's work is to move sites out of the first:

| State | What stands against the fault | Who decides |
|---|---|---|
| **unguarded** | nothing | the listing |
| **guarded** | the answer is read: `??`, a null test after it | the compiler (`@FR-E-Report`) |
| **marked** | a fact stated before it excludes the fault: an enclosing test, a loop's range, an **assertion** | the analyzer (`P3`) |

**Every check starts as a listing with a count**, never as a warning.  The count on loft's
own source decides what the check may become: a ratchet that only shrinks, an `advice`, or a
gating `warning` (a diagnostic gates if and only if ignoring it can produce a wrong result —
[DIAGNOSTICS.md § Diagnostic tiers](../../DIAGNOSTICS.md)).

## The assertions of the NASA standard are the markers

[@PLN244](../244-steady-state-allocation-reuse/coding-standard.md) holds JPL's ten rules against loft as
annotated deviations, written in the source as markers the compiler parses and checks for
staleness.  It evaluates Rule 3 by measurement, and builds the static rules it can decide as
compiler diagnostics in both compilers
([coding-standard-build.md](../244-steady-state-allocation-reuse/coding-standard-build.md)):
a loop with no end of its own (`loop-without-end`, `#ends`, `#bound`, `#endless`), a routine
over 100 lines (`#long`), a dropped result (`dropped-result`).  This plan reads those markers
as facts and adds no second marker for the same rule; it is the validation for the rest of
rules 2, 5 and 7:

| JPL rule | Here |
|---|---|
| 5 — assertions, two a function on average | An assertion is a **marker**: `assert(n != 0, …)` ahead of `t / n` states what excludes the fault, and the image holds its condition as code (`n_assert(OpNeInt(n, 0), …)`), so `P3` reads it as a fact.  The listing then says where an assertion is WANTED: a function with unguarded sites and no marker.  A count of assertions a function says nothing about what they protect; a count of unmarked sites does |
| 7 — a caller checks every return value, a callee its parameters | The caller's half is the compiler's: `dropped-result` warns a statement that drops an answer (`ERR33-C`'s discarded `FileResult` among them) and `never-read` a local bound and never read.  Here: the callee's half, a parameter that reaches an unguarded site with no assertion on it (`P3`) |
| 2 — every loop has a bound | The compiler requires a loop with no end of its own to say what ends it (`#ends`, `#bound`, `#endless`; a `while` counted in floats, `FLP30-C`, is one), and checks `#bound` as the program runs.  A reason alone makes no loop safer: @PLN244's step 3d proposes the checked forms, `#decreases e` (a progress assertion: a measure that falls each round, checked in development) and `#invariant c`.  `P3` reads them as the loop's facts, and the analyzer keeps no loop marker of its own |

A marker is checked twice: the analyzer reads it as a fact, and the run checks it, because an
assertion that fails halts.  So a wrong marker cannot quietly hide a site: it stops the
program at the marker, before the fault.

loft's own source holds about 120 assertion lines outside its tests for some 12,400
functions, nearly all in `lib/`; the self-hosted compiler has one.  The markers are to be
written, and the listing says where first.

## Sub-arcs

| Phase | What | Verify — what goes red when it is wrong | Status |
|---|---|---|---|
| **P0** — the probe | A 40-line loft program over an image lists a fixture's unguarded sites with positions | the hand count of the fixture | Done |
| **P1** — the listing | [`listing.loft`](../../../../tools/analyze/listing.loft): every call of an operator that has a `Nullable` twin, as `file:line:column kind`; [`analyze_listing.py`](../../../../scripts/analyze_listing.py) counts them over a tree, with `--max` as the ceiling | `the_listing_names_every_unguarded_site_and_no_guarded_one` (`tests/exit_codes.rs`): the fixture's lines and kinds by hand, and every position `--dev-soft-halt` reports in a run is a line of the listing | **Built**; first count in [listing.md](listing.md) |
| **P2** — the sites with no twin | Shift, power, the casts that answer null or `inf`, a field read through an absent record.  A discarded answer is not listed here: `dropped-result` warns it in both compilers (@PLN244) | per kind, a fixture whose run-time null is a listed line | Open |
| **P3** — the markers | The facts that move a site from unguarded to marked: an enclosing test (`if b != 0`), a loop range over the same vector, a literal index into a literal, an assertion, and @PLN244's markers read from the image (`#invariant`, `#decreases`, `#bound` on a loop; `#recursive` on a routine).  Needs the image to carry them (`Q2`).  Output gains the state, and a per-function line: unguarded sites, markers | soundness against the run: over the suite under `--dev-soft-halt`, no reported position is a site a fact marked; and the count before and after, by fact | Open |
| **P4** — outside data | Sources, cleaners and restricted sinks (below), and the listing of flows from a source to a sink through no cleaner | fixture pairs, the same flow with and without its cleaner; the cleaners' own robustness is [@PLN245](../245-reader-robustness.md)'s | Open |
| **P5** — the order of effects | An expression whose value changes when two of its operands are evaluated the other way round: one writes what the other reads, or both have an effect | fixture pairs: an expression whose operands, swapped by hand, give another answer is listed; one whose operands commute is not | Open |
| **P6** — what gates | The ceiling on loft's own source in CI; `loft analyze` as a command; the checks whose count allows it become diagnostics, in both compilers | the ceiling fails on a seeded site; each diagnostic's own guard | Open |
| **P7** — the crossing pass | The shipped command crossed with idioms from outside loft, its neighbouring features and every configuration a program runs in (`probes/`) | [STABILITY_METHOD.md § The feature crossing pass](../../STABILITY_METHOD.md#the-feature-crossing-pass--the-walk-that-starts-outside-loft) | Open |

## Outside data (`P4`)

Three kinds of place, none of them marked in the source or the standard library today:

- **A source** produces data the program did not write: `arguments()`, `env_variable`, a
  file's `content()`, `lines()` and reads, `read_bytes`, `list_dir`, a process's output, a
  store image or a URL loaded.  The standard library marks 80 functions `#impure(io)` or
  `#impure(host_io)`, which says a function has an effect, not that its answer is outside
  data.
- **A cleaner** turns outside data into a value the program may trust, or refuses it:
  `json_parse`, `T.parse`, `text as T` (already `text-parse-may-fail`), `path_inside`, the
  typed `Flag`, `Path` and `Args` of `lib/process`.  Whether a cleaner holds against a hostile
  input is @PLN245's question: its census of readers is this list, and its budget oracle is
  where a cleaner's memory is bounded against the size of its input.
- **A restricted sink** accepts fewer values than its type holds, and the language does not
  say which: a path given to a file function, the condition text of `store_lazy_query`, the
  source of `store_bind_lazy`, a URL loaded without its hash, a count given to `reserve` or to
  a counted read, a process's command.

The phase opens with the table of the three as data in the analyzer, to measure the flows,
before any mark is added to a definition (`Q2`).

## The order of effects (`P5`)

loft fixes the order — operands, arguments, then the store, left to right (`@FR-F-Args`) — so
the C hazard is gone and a reader's hazard is left: an expression whose answer depends on that
order.  Each definition in the image carries its purity (`#pure`, `#impure(category)`, or
unknown), so the analyzer can list an expression where two sibling operands both have an
effect, or one assigns a variable the other reads.  Nothing lists them today and no count is
known; the phase opens with that count.

## Open design questions

1. **`Q1` — which image.**  The image is the program after the compiler's rewrites, so a loop
   folded into a library call (`for e in v { t += e }` becomes a sum) holds no add of its own.
   Either the listing reads an image written before the rewrites, or the folded call is listed
   as the site.  Decide in `P2`, on the count of sites each choice loses.
2. **`Q2` — where a source, a cleaner and a sink are marked.**  At the definition
   (`#source`, `#cleans`, `#sink`, as `#impure` is today), which needs the image to carry the
   mark, or in a table the analyzer holds.  The definition is the one home; the table is the
   probe that says whether the marks are worth a schema change.  The schema change is owed
   anyway: @PLN244's markers live on the compiler's `Function` (a routine's deviations, a
   loop's marks) and the image carries none of them, so `P3` cannot read them until it does
   (@PLN244 step 11).  The source, cleaner and sink marks take the same route.
3. **`Q3` — `??` on a shift.**  `a << b ?? 0` is still reported by `--dev-soft-halt`: a shift
   has no `Nullable` twin, so `??` reads its answer and the site is not guarded.
   `@FR-E-Report` names divide, remainder and the index read.  Either the rule is extended to
   the shift or the report is the defect; settle it from the formal text in `P2`.
4. **`Q4` — what a marker may be.**  An assertion is one, and so is each of `@PLN244`'s
   markers for the rule it names.  Whether a site the analyzer cannot prove takes a marker
   with a mitigation text of its own, in that form, is the owner's call, when `P3` shows how
   many sites are left.

## Cross-arc dependencies

- [@PLN244](../244-steady-state-allocation-reuse/coding-standard.md) — the JPL rules as annotated deviations;
  the compiler checks rule 2 and rule 7's caller half there, and this plan reads its markers
  (they reach the image in its step 11) and is the validation for rule 5 and rule 7's callee
  half.
- [@PLN245](../245-reader-robustness.md) — the cleaners' robustness and their memory bound.
- [@PLN91](../91-self-host/README.md) — `lib/loft_ir` and the image the analyzer reads.

## Documentation

- [CERT_C.md](../../CERT_C.md) — § What checks each surface names the listing; each "defined"
  and "open" row names its check as the phase that builds it lands.
- [COMMANDS.md](../../COMMANDS.md) — the listing command, then `loft analyze`.
- [DIAGNOSTICS.md](../../DIAGNOSTICS.md) and [WARNING_FIXES.md](../../WARNING_FIXES.md) — each
  check that becomes a diagnostic (`P6`).
- [formal/operational.md](../../formal/operational.md) — `(E-Report)`, if `Q3` extends it.
- [@PLN244](../244-steady-state-allocation-reuse/coding-standard.md)'s rule table — rule 5 and rule 7's
  callee half point here; rule 2 and rule 7's caller half point at its own checks.
- [TESTING.md](../../TESTING.md) — where a fixture of the analyzer goes.
- `CHANGELOG.md` — the command, when it ships.
- the `loft-write` skill — the marker idiom (`assert` ahead of the site), when `P3` lands.

## See also

- [CERT_C.md](../../CERT_C.md) — the rules, and what the first probes measured.
- [listing.md](listing.md) — the first count.
- [loft-lang/plans#248](https://github.com/loft-lang/plans/issues/248).
