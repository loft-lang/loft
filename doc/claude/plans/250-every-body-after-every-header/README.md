# 250 — Every body is read after every header

## Status

**[The strict rules](../253-cycle-member-alone/strict-rules.md) of @PLN253 bind this plan, and its § The order of the work is the
one order for the plans 249, 250, 251 and 253.**  The sweep over the headers of ONE file stays.
A library is placed from its header and is swept no more (S3, S4), and the pair of files that use each other goes (S11).

Open — P0 and P1 built on `firewall02-pln250` (2026-12-18), not merged.  Every probe in
[probes/](probes/) answers the same in both orders on both backends, the `use`-cycle pair
from either entry; each is a suite cell under `rules/calls/F-Order/` (P0, below).  The corpus
guard (`the_header_sweep_declares_what_every_corpus_program_ends_with`) compares the sweep's
own part of each declaration and passes; it fails on an injected fault.  Left for P1: the full
`lil_check` gate and the introspect corpus re-baseline.  The design is agreed
with the @PLN249 stream, whose header this plan's sweep produces (§ With @PLN249).

What P1 met on the way, each fixed with a guard:

- a diagnostic the header sweep gave was given again by the body sweep (dropped there);
- a string literal nested two deep inside a hole was not stepped over whole;
- a module naming its importer's type, declared below the importer's `use` (loft#801,
  `@FR-F-Surface`): the declaration is bound in the module on the body sweep, where the
  single walk had adopted a stub; the selfhost binds it the same way;
- a session parser (the editor's Save) kept each `use`d file's source across a rolled-back
  compile, so the next compile read the library into a stale source — a defect without the
  sweep too, which the sweep turned from a stray error into a stopped compile;
- a lambda first read on the body sweep kept an unknown result in the selfhost (its result is
  set on every first-pass walk, as `parse_lambda` sets it);
- a function below its caller was native to that caller on the body sweep, its body not yet
  read: a projection of its answer bound no container, and a local viewing it was renamed onto
  the return buffer and freed twice (`Data::bodied_ahead`, `el::bodied`);
- a sweep released a witness before the release that reads it (`@FR-H-FreeTwice`): the order
  is enforced at the end of `get_free_vars`, as the sweep changes registration order.

This plan is @PLN251's arc H (the declarations stratum), and P1's remainder continues there
(owner, 2026-12-18: simplify the model rather than patch the two-pass one site by site):

- the selfhost asks "has a body" in about twenty more elaborator sites (`code[0] is NdNull`)
  than `el::bodied` covers — each becomes a read through `row_of` (@PLN251 R2), not another
  `el::bodied` patch;
- `ds = []; ds += mk()`: the selfhost does not take the appended vector's element type on the
  first pass, as Rust's `change_var(to, &append_source)` does, and refuses the empty literal.
  The port is [held/append-retype.patch](held/append-retype.patch) (it makes the four F-Order
  "empty local grown" cells agree), held until the step that needs it;
- a suite cell that double-frees with `LOFT_NO_WITNESS_ORDER=1`, for the store records and the
  checker (STORE_RECORDS.md § Every new defect).

## Goal

`@FR-F-Order` (`formal/calls.md`, @C168) holds by construction: a program means the same
whatever order its items are declared in, across files and across a `use` cycle, because no
body is read before every item's header is declared.

## The invariant

> When the first pass reads any body, every item header of the program is declared: each
> struct's and enum's fields and variants, each function's signature, each typed constant,
> each type alias and interface.

A header is what [`headers::declaration`](../../../../src/headers.rs) keeps of a definition:
the definition without its body.  The first pass becomes two sweeps over the same files:

1. **The header sweep.**  Each file, when the program first reaches it, has its headers read
   and its bodies stepped over (brace matching; each body's start is kept).  Only then are its
   `use` lines followed.  So a file in a `use` cycle has its headers declared before the other
   file's bodies need them.
2. **The body sweep.**  Every body, in the order the header sweep met them, read as the first
   pass reads it today.

A file placed from a @PLN249 header takes no part in the header sweep: its declarations come
from the header.  A swept file and a placed file then reach the body sweep in the same state.

## What breaks it today

Every row is a program and its declared-first twin (`probes/<id>.loft`, `<id>_first.loft`),
measured with `--interpret` and `--native`.  The first write to `ds` or `x` has no type of its
own, and the write that gives it a type reads an item declared further down.

| Probe | Shape | Declared below | Declared first |
|---|---|---|---|
| d2 | `ds = []; ds += p.xs` (P below) | compiler panic `Incorrect var ds[65535]` | answers |
| g1 | `ds = []; ds += mk()` (mk below) | compiler panic | answers |
| h6 | `ds = []; ds += [mk_i()]` | run-time panic `ds[0] is null` | 7 |
| c9 | `ds = []; ds = p.xs + p.xs` | 42, but `ds` becomes a hidden parameter | 42, dead-assignment warning |
| d1, g2, g3, h4 | `ds = []; ds = …` (vector, hash) | answers, no warning | dead-assignment warning |
| h1 | `x = null; x = mk_s(); x!.v` | 5, dead-assignment warning | refused: `Unknown type null` |
| cyc | two files that `use` each other, each reading the other's struct | compiler panic, either entry | — |

h1's declared-first refusal is a defect of its own: `x` is an `S?`, and the expected answer
is 5 in both orders.  It is fixed in this plan, since this plan makes the two orders agree.

The text, integer and loop-append shapes (h2, h3, h5) already agree.

## Design

**One source number per file, on both passes** (@PLN249's invariant, kept): the header
sweep numbers a file when it first reaches it, and the body sweep and the second pass use
that number.

**A placed file uses placed files only** (@PLN249 `place_file`, kept): the sweep does not
change which files are placed.

**Numbering.**  A definition a body makes (a lambda, its closure record, a generic instance, a
tuple) is numbered after every header instead of between them.  `@FR-F-Order` lets numbers
differ; values, diagnostics and the order of release hooks may not.  Lambda names are counted
per enclosing function (`next_lambda_name`), so they do not move.  Closure records' type
numbers do, which reaches every introspect dump and the C writer's type-number literals: the
phase that turns the sweep on re-baselines `scripts/introspect_diff.sh` once, and its guard is
the suite and the corpus, not the dump text.  The self-hosted front end numbers as Rust does
(`lil_check`), so its sweep lands in the same change.

**Expressions inside a header are bodies.**  A field's default and a function parameter's
default are read in the body sweep, where every header is known.  A constant without a
declared type is typed by its value: its value is read in the header sweep, at its place, as
today (Q1).

**What it retires**, one step each, each with the cell that fails if the step is wrong:
`pass1_untyped_bind` / `untyped_binds` and `untyped_on_pass1` (a bind pass 1 could not type),
the declared-below part of `resolve_deferred_unknowns` / `deferred_unknown`,
`claim_declared_type_names` (the text pre-scan for type names), and `pending_tuple_args` (a
tuple handed to a callee whose signature pass 1 did not know).  The self-hosted twins go in
the same step.

## With @PLN249

The sweep is @PLN249's declaration scan (its design § "Making a header again", step 2, and
`Q9`): a file's declarations with its bodies stepped over.  This plan builds it inside the
whole-program parse; @PLN249 writes its output as a header.  So:

- **subsumed:** `Q9` (the scan), and `B7` / `Q3` for the parse — a cycle swept header-first
  needs no order, so a file in a cycle no longer forces the whole cycle to be parsed;
- **likely subsumed, measured in P1:** `Q12` — a caller's work buffers numbered by whether it
  was read before or after its callee's declaration; after the sweep every callee is declared
  first;
- **not subsumed:** `B6` — what a header holds for a default, a constant or a generic body.
  This plan only moves where a default is read.

- **blocking:** @PLN249's lil gate — a file of a `use` cycle built alone equals its cut
  only after P1 (@PLN249 design § B15, `probes/use_cycle/run.sh` there).

The guard both plans share: after the header sweep of a file, `headers::declaration` of its
definitions equals what a placed header of that file declares, field for field except the
facts bodies give (@PLN249 `B5`).

## Phases

- **P0 — the probes and their cells** (built: the `an-empty-local-…` pairs and the
  `two-files-that-use-each-other-…` cells with their two `f_order_cycle_*_lib` fixtures).  Each row above as a suite cell under
  `rules/calls/F-Order/`, both orders, with the expected values computed by hand; the cycle
  cell as a two-file cell.  The declared-below cells carry `@EXPECT_FAIL` until P1.
- **P1 — the header sweep** (built; the guard over the corpus is
  `the_header_sweep_declares_what_every_corpus_program_ends_with`) in Rust and in the
  self-hosted front end, on by default,
  `LOFT_NO_HEADER_SWEEP=1` to switch it off for bisecting.  Guards: the P0 cells pass in both
  orders on both backends; the sweep's declarations equal `headers::declaration` for every file
  of the suite and of `lil_elab`; `lil_check` agrees.  Re-baselines the introspect corpus.
- **P2 — h1's refusal**: `x = null; x = <S?>` types `x` as `S?` in both orders.
- **P3 — the retirements**, one per commit, in the order of the list above.
- **P4 — `@PLN249` B7 measured**: `lil_elab` with headers, the count of files parsed only for
  being in a cycle (39 of 164 libraries placed when this plan opened).

## Open questions

- **Q1** — a constant without a declared type whose value calls a function declared further
  down: today pass 2 types it.  Keep that, or require a declared type?
- **Q2** — a signature that names a generic instance (`fn f() -> Box<T>`) makes the instance
  in the header sweep: is its layout settled before any body, as a struct's is?
- **Q3** — the standard library's `default/*.loft` is swept like any file; its own definition
  order must not move (`index/target_surface.json`).

## See also

- `formal/calls.md` (F-Order), `formal/calls-history.md` D-call-34.
- [249-per-file-compile](../249-per-file-compile/README.md): the header, `place_file`, B1–B12.
- [251-front-end-in-strata](../251-front-end-in-strata/README.md): this plan's sweep as the
  declarations stratum of a front end read in strata; the body-order case the sweep does not
  reach.
