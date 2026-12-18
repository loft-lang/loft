# 251 — The front end in strata

## Status

Open — designed and measured, not built.  The premises below were each checked with a probe in
[probes/](probes/) on `--interpret` and `--native`; the design itself has no code yet.
@PLN250's header sweep is this plan's second stratum (§ With @PLN250 and @PLN249).

- **Effort:** VH — both front ends change how they walk a program.
- **Design:** ~ — the strata and their premises are settled; the questions below are open.

## Goal

The front end reads a program in strata — one parse of each file into a syntax tree with no
types, then declarations, types, body facts and code — and no stratum changes what an earlier
one decided, so `@FR-F-Order` holds by construction and the state the parser carries between
its passes goes.

## The invariant

> Each stratum reads only what the strata before it finished, and writes a kind of fact no
> other stratum writes.

The one repetition left is inside stratum 3: the facts of functions that call each other are
recomputed until they stop changing.  A fact only grows (a dependency added, a parameter
found written), so the repetition ends.

## The strata

| # | Stratum | Reads | Writes |
|---|---|---|---|
| 0 | **Syntax** — each file parsed once | the file's text | a tree of the file, every node pointing at its text; no types, no definitions |
| 1 | **Declarations** | the tree; a placed file's mmapped header (@PLN249) | every struct's fields, enum's variants, function's signature, alias, interface and typed constant: what `headers::declaration` keeps |
| 2 | **Types** — every body, in any order | declarations; the body's own tree | each local's type without its dependency list, each call's exact target (so the exact call graph), each generic instance asked for, every call-site fact a callee's form depends on |
| 3 | **Body facts** — callee first over the call graph | declarations, types, the callees' facts | what a caller reads of a callee's body (@PLN249 B5): the result's dependencies, result-not-null, result-is-a-reference, the alias fact, purity, the parameters it writes, its hidden buffers, the result's ownership; each local's dependency list |
| 4 | **Code** — every body, once | everything above | the IR, as pass 2 writes it today |

Stratum 1 still reads the file being compiled before its bodies are read, so a file is read
twice, as today.  The difference is what the first reading does: today's pass 1 reads every
body and guesses what it cannot know yet; stratum 1 reads declarations only, and what it writes
is complete when it ends.  Rust, Java and C# compile this way.

Two kinds of item need care inside stratum 1, and neither needs a body:

- **A constant without a declared type** is typed by its value, which needs only the
  declarations of what the value calls.  Constants are typed after the signatures, ordered by
  which constant reads which; two constants that read each other are an error.
- **A field's or parameter's default value** is a body: read in stratum 2.

## Why

The parser today reads every body in pass 1, records what it learns, and reads every body again
in pass 2 against those records:

- The Rust parser branches on `first_pass` at 1,369 places.  90 of `Parser`'s 417 fields are
  documented as carrying something between the passes.  `reserve_late_return_buffers` adds
  hidden parameters between them, a guard checks that pass 2 did not change a function's
  parameter count, and `settle_returns` repeats pass 2 when a caller read a return that pass 2
  then changed.  Its own comment says it cannot take a third pass.
- The self-hosted front end already has stratum 0: `lib/loft_syntax` builds a syntax tree that
  decides nothing semantic (`plans/91-self-host/1a-parser.md`).  Its elaborator then walks that
  tree twice in source order to give the same IR as the Rust parser — 70 files, 127,870 lines,
  2,251 references to the two passes.  The tree is not where the complexity is; the
  source-order walk is.
- Of the 526 issues filed in `loft-lang/loft` from 1 November to 18 December 2026, 99 name pass
  1, pass 2, the two passes or `F-Order`.
- Two passes do not settle body order (`probes/body_order.loft` against
  `body_order_first.loft`): every header is declared in both, only `pick`'s body moves, and
  `main` is lowered differently — `v` depends on `p` in one and on the hidden buffer
  `__ref_1` in the other, and the free of `__ref_1` moves.  The answer is the same; the order of
  frees is one of the things `@FR-F-Order` lets no order change.  @PLN250's sweep does not
  reach it, since it moves no header.

## The premises, each probed

| Premise | Probe | Measured |
|---|---|---|
| loft's grammar parses without types | `lib/loft_syntax` | the self-hosted front end parses the whole language with it |
| a function's type is never read from its body | `return_declared` (`@FR-F-Drop`) | `fn f(x: integer) { x + 1 }` returns nothing: `Cannot format type void` at its use |
| a call's target is chosen on declared types | `overload_shape`, `overload_shape_below` (`@FR-Disp-Applicable`) | `mk() -> S?`, whose body never answers null, takes `h(x: S?)` over `h(x: S)` in both orders, on both backends; `dispatch_rank` (`src/parser/dispatch.rs`) compares identity, nullability, width and conversions, never the dependency list |
| a local's type is settled inside its own body | `local_join` (`@FR-N-Join`) | `ds = []; ds += [7]` lowers the bind as `vector<integer>`: the type is the join of the body's writes, so stratum 2 walks a body before its types are final, and needs nothing outside it |
| body facts make order matter, with two passes | `body_order`, `body_order_first` (`@FR-F-Order`) | the caller's lowering differs (§ Why) |

## Design

**The tree.**  Stratum 0 is `lib/loft_syntax` in the self-hosted front end.  The Rust front end
has no tree: it parses and elaborates in one step, so it gets a syntax layer of its own, the
same grammar as `loft_syntax`.

**Types without their dependencies.**  A type value carries its dependency list today
(`Type::Vector(elem, Deps)`), and that list is a body fact: it is what `body_order` changes.
Stratum 2 writes the type's shape; stratum 3 writes its dependencies.

**The call graph.**  Stratum 2 resolves every call, so the graph is exact.  A call through a
function value has a declared fn type, enough to type it; stratum 3 does not know which body it
reaches and takes the safe answer for its facts (Q3).

**Facts that flow from caller to callee.**  Some of a callee's form is decided at its call
sites: a `par` worker's boxed tuple return (loft#808), a work buffer a caller hands down.
Stratum 2 sees every call site, so these are complete before stratum 3 starts.

**Numbering.**  Definitions a body makes (a lambda, a closure record, a generic instance, a
tuple) are numbered in stratum order, not source order.  `@FR-F-Order` lets numbers differ;
values, diagnostics and the order of frees may not.  Every introspect baseline and the
self-hosted front end's image are re-baselined once, in the phase that turns the strata on.

**Diagnostics.**  A stratum reports in its own order; the diagnostics are sorted by position
before they are printed, so the order a user reads stays the source order.

**What it retires**, each in its own commit with the cell that fails if it is wrong: the
`Parser` fields that carry a fact between the passes, `reserve_late_return_buffers`,
`settle_returns` and its `LOFT_PASS2_REPEAT` switch, the guard on parameter counts between the
passes, `resolve_deferred_unknowns`, the untyped binds of pass 1, `claim_declared_type_names`,
`pending_tuple_args`, and their self-hosted twins.

## Phases

Each phase runs beside today's front end and compares with it exactly; the switch that turns a
stratum on stays until P6.

- **P0 — the census of what crosses the passes.**  Every `Parser` field that carries something
  between the passes, and every self-hosted twin, assigned the stratum that writes it — or
  "retired" with the reason.  A field that fits no stratum falsifies the design, and stops the
  plan here.  Output: a table in this directory.
- **P1 — the order cells.**  `body_order` as a suite cell under `rules/calls/F-Order/`, its
  guard comparing the two orders' lowering with the numbers masked (`introspect_diff.sh`);
  `@EXPECT_FAIL` until P4.
- **P2 — stratum 2 in the self-hosted front end**, beside today's walk.  Guard: on every suite
  program and on `lil_elab`, the call targets stratum 2 resolves equal the ones pass 2 resolves
  today, with the bodies typed in REVERSE source order — an order dependence shows as a
  difference.
- **P3 — shapes apart from dependencies.**  Guard: each local's stratum-2 shape equals today's
  final type with its dependency list dropped.
- **P4 — stratum 3, callee first.**  Guard: every function's facts equal the ones its @PLN249
  header carries today, except where the body order changes them (P1's cell turns green, and
  each other difference is a row in this plan).
- **P5 — stratum 4, one lowering.**  Guard: every suite program answers as today on both
  backends, its IR equal with the numbers masked; `lil_check` agrees.
- **P6 — the Rust front end**: the syntax layer, then P2–P5 in Rust, each against the
  self-hosted one and against today's parser.
- **P7 — the retirements**, one per commit, in the order of the list above.

This plan adds no syntax, type or operator: no composition matrix and no crossing pass.

## Open questions

- **Q1** — while P2–P5 run, the self-hosted front end and the Rust one disagree on
  numbering.  Is their gate output equality, with the IR compared numbers masked, until P6
  ends?  The owner's call.
- **Q2** — a generic instance asked for while typing a body: its body is typed in stratum 2 as
  one more body; is its layout settled before any body that uses it, as a struct's is
  (@PLN250 Q2)?
- **Q3** — a call through a function value: the safe answer for every fact, or the facts of
  every function whose address is taken with that signature?
- **Q4** — the standard library's `default/*.loft` is read in strata like any file; its
  definitions keep their numbers (`index/target_surface.json`, @PLN250 Q3).

## With @PLN250 and @PLN249

- **@PLN250** builds stratum 1 for headers declared below a body.  Built inside today's token
  parser, its sweep steps over bodies by matching braces; built as stratum 1, it is a walk over
  the tree.  The two agree on what is declared, so P0 of this plan decides where @PLN250's
  sweep is built.  @PLN250's Q1 (a constant without a declared type) is answered in § The
  strata.
- **@PLN249** writes stratum 1's output and stratum 3's facts into a header (B5), and its
  `callee_first_groups` is stratum 3's order.  A placed file enters at stratum 1 from its header
  and its facts at stratum 3 from the same header.

## Documentation

When the plan finishes:

- `COMPILER.md`, `COMPILER_PARSER.md`, `INTERNALS.md` and `CLAUDE.md`'s architecture block:
  the strata in place of the two passes;
- `plans/91-self-host/1a-parser.md`: the elaborator walks the tree in strata;
- `formal/calls.md` (`F-Order`): the body-order case, held;
- `DEBUG_STORES.md` and `DEBUG_INTROSPECT.md`: `LOFT_PASS2_REPEAT` gone, the stratum switches
  added while they exist;
- `CODEGEN_METHOD.md` and the `loft-codegen` skill: where a fact is written;
- `CHANGELOG_TECHNICAL.md`: the front end's order.

## See also

- [250-every-body-after-every-header](../250-every-body-after-every-header/README.md) — the
  header sweep.
- [249-per-file-compile](../249-per-file-compile/README.md) — the header, B5, `place_file`.
- [91-self-host/1a-parser.md](../91-self-host/1a-parser.md) — the syntax tree and the
  elaborator.
- `formal/calls.md` (`F-Order`, `F-Drop`), `formal/types.md` (`N-Join`), `formal/dispatch.md`
  (`Disp-Applicable`).
- The tracker issue: [@PLN251](https://github.com/loft-lang/plans/issues/251).
