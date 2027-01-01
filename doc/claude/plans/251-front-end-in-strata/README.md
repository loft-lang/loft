# 251 — The front end in strata

## Status

**[The strict rules](../253-cycle-member-alone/strict-rules.md) of @PLN253 bind this plan, and its § The order of the work is the
one order for the plans 249, 250, 251 and 253.**  The order "declarations, then every body after the
bodies it calls" holds inside one file; between files the tree gives it (S1, S11).

Open — designed and measured, not built.  [design.md](design.md) is the design and
[steps.md](steps.md) the ordered work; each premise was checked with a probe in
[probes/](probes/) on `--interpret` and `--native`.  @PLN250's header sweep is this plan's
second stratum (§ With @PLN250 and @PLN249).

- **Effort:** VH — both front ends change the order they walk a program in.
- **Design:** settled.  What a program MEANS is the owner's and is ruled (R1 to R6); how the
  compiler walks a program to keep those rules is this plan's own (Q5 to Q7, decided below).
- **Ruling R1** (owner, 2026-12-18): a programmer can tell which function a call reaches; two
  definitions too close to tell apart are an error (design.md § Ruling R1, steps S1–S3).
- **Ruling R2** (owner, 2026-12-18): `(N-Index)` loses its length-local clause, the one place
  a body reached a type in another body; chosen from four alternatives, each run (step S2).
- **Ruling R3** (owner, 2026-12-18): what is limited is which definitions a name may have,
  never the call: no rule asks a caller for an `as` it did not need (design.md § Ruling R3).
- **Ruling R4** (owner, 2026-12-18): a number is not stored into a `boolean` or `character`
  slot without an `as`; a character into an integer converts at every store; an integer
  into `float` or `single` stays automatic, its rounding accepted (steps S5–S7).
- **Ruling R5** (owner, 2026-12-18): a name's definitions are limited as step S4's alternative
  E has it, and the one generic definition is the fallback, reached only when no written
  definition takes the call.
- **Ruling R6** (owner, 2026-12-18): two definitions that cross — each the closer one at a
  different argument — are refused where they are declared, until the definition for both
  is written (step S4).

## Goal

The front end reads a program in strata — what each file holds, then declarations, then every
body after the bodies it calls — and no walk reads a fact of another body that can still
change, so `@FR-F-Order` holds by construction and the state the parser carries from one body
to another goes.

## The invariant

> A walk of one body reads the declarations, its own body, and facts of other bodies that are
> final.  It writes only its own row.

`@FR-F-Order` says a use site reads an item declared below it "as if the item were declared
first".  The design makes that the construction: every body is walked as if every body it
calls were declared above it.  Bodies that call each other cannot all come first; they read
each other as a caller reads a callee declared below it today, the same for every member, and
nothing is repeated (design.md § The group rule).

## The strata

| # | Stratum | What runs | Writes |
|---|---|---|---|
| 0 | **Syntax** | `loft_syntax`'s tree in the self-hosted front end; in Rust the file's kept bytes and an index of its items | per item: where its header and bodies start, the names each body mentions |
| 1 | **Declarations** | the declaration half of each item (@PLN250's sweep) | what `headers::declaration` keeps |
| 2 | **Lookahead** | today's first walk of a body, in mention order | the body's variable table as its own writes give it; what layout needs |
| — | **Layout** | once per unit | every record's layout, every function's parameter list |
| 3+4 | **Facts and code** | today's second walk of a body, in mention order | the body's final types, its IR, its fact row (@PLN249 B5) |

Each body is still read twice.  What goes is every read of ANOTHER body that is not final:
the body walker is kept and driven in a different order, because a second typer beside it
would have nothing to be compared with until it was complete.  Rust, Java and C# read
declarations before bodies in the same way.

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
| …and the Rust parser takes the tree's shape from the text alone | `call_of_call_below`, `call_of_call_first` | **false today**: `mk(3)()` parses only with `mk` declared above; below, it is `Expect token ;` on both backends |
| a function's type is never read from its body | `return_declared` (`@FR-F-Drop`) | `fn f(x: integer) { x + 1 }` returns nothing: `Cannot format type void` at its use |
| a call's target is chosen on declared types | `overload_shape`, `overload_shape_below` (`@FR-Disp-Applicable`) | holds for a RETURN type: `mk() -> S?`, whose body never answers null, takes `h(x: S?)` over `h(x: S)` in both orders, on both backends |
| …and never on another body | `index_trust`, `index_trust_first` (`@FR-N-Index`) | **false today**: an element read `w[j - 1]` is `integer` or `integer?` by whether a callee's BODY writes `w`, so `h(x: integer)` is handed null when the callee is declared below.  Ruling R1 makes it true (steps S1, S2) |
| a narrowing never chooses a function | `narrowing_selects` (`@FR-F-Recv`) | **false today**: a null test, `!`, `??`, a constant index and a guarded index each move a call between `h(x: integer)` and `h(x: integer?)`.  Step S1 refuses the pair; no library declares one |
| a local's type is settled inside its own body | `local_join` (`@FR-N-Join`) | `ds = []; ds += [7]` lowers the bind as `vector<integer>`: the type is the join of the body's writes, so stratum 2 walks a body before its types are final, and needs nothing outside it |
| body facts make order matter, with two passes | `body_order`, `body_order_first` (`@FR-F-Order`) | the caller's lowering differs (§ Why) |
| …and change what a program prints | `hook_order`, `hook_order_first` (`@FR-H-DropOnce`) | with the callee below, the copy it makes is never dropped: three lines printed against four |

## Design

[design.md](design.md).  What the measurements changed in the first reading of this plan:

- **Types are not a stratum that ends before facts begin** — today.  Ruling R1 removes the
  one place a callee's body reached a type, and a step asserts it stays removed.
- **Nothing is repeated until it stops changing.**  A recursion has no fixed point under the
  delivery rules (@PLN233), and facts are replaced and pruned, not only grown.
- **The Rust front end gets an item index and one lexer entry**, not a syntax tree (Q5).
- **Diagnostics are sorted by (stratum, source, position)**, which is today's order and keeps
  today's staging: an error of the lookahead walks stops the final ones.
- **A type keeps its dependency list**; no second representation of a type is made.
- **The layout step and the guard on parameter counts stay**: the first is a stratum, the
  second is the alarm for a final walk that needs what its lookahead did not make.

## Phases

[steps.md](steps.md): seven arcs, every step with what it is compared against and what goes
red if it is done wrong.

| Arc | What is true afterwards |
|---|---|
| **T** | the order a program is declared in is measured per program, with a ratchet |
| **S** | which function a call reaches, and every type, is read from declarations and the caller's own body |
| **H** | every declaration is read before any body (@PLN250) |
| **R** | one function reads another body's facts |
| **O** | every body is walked after the bodies it mentions |
| **X** | the machinery the order made idle is gone |
| **F** | the facts found after the parser use the parser's groups |

Arc S ships a refusal and takes a clause out of `(N-Index)`, so the plan's last phase is the
**crossing pass** for those two (`STABILITY_METHOD.md` § The feature crossing pass).  The other arcs add no
syntax, type or operator.

## Open questions

- **Q1** — answered: the two front ends change order in one commit behind one switch, so they
  never disagree on numbering at a commit.
- **Q2** — a generic instance is made by the final walk that asks for it, after its template's
  final walk; is its layout settled before any body that uses it, as a struct's is
  (@PLN250 Q2)?
- **Q3** — answered by what the compiler does: a declared fn type carries the safe answer for
  every fact, and a local that holds a function carries that function's
  (`probes/fn_value_deps.loft`).
- **Q4** — the standard library's files stay units of their own, read before the program;
  `stdlib_ops::verify` pins the operators.
- **Q5** — decided here, no rule of the language in it: the Rust front end gets the item
  index, not a syntax tree.  A tree is a plan of its own if a later need shows.
- **Q6** — decided here, by step O0's numbers: bodies are walked callee first over the
  mention graph by name, the header among a function's mentions.  The rule it serves is
  the owner's and is written: a program's answer does not follow the order of its
  functions (`@FR-F-Order`).
- **Q7** — decided here: one walk per body is not this plan's goal; the two walks of a body
  stay.
- **Q8** — answered, rulings R3, R5 and R6: do `(Disp-Specific)`'s ranks and `(G-Select)`'s "admits strictly
  fewer types" pass ruling R1?  Rulings R3 and R5: the definitions are limited, never the
  call.  No two definitions that differ only by `?` or only by an integer's range; one
  generic definition per name, the fallback.  Ruling R6: two definitions that cross are
  refused at the declaration, until the definition for both is written (steps.md S4).
- **Q9** — answered, ruling R2: the clause goes (steps.md S2).
- **Q10** — answered, ruling R4: a `boolean` or `character` slot takes no number without an
  `as`; a character into an integer is automatic at every store (steps.md S5–S7).

## With @PLN250 and @PLN249

- **@PLN250** builds stratum 1 for headers declared below a body, and its sweep is where this
  plan's item index is filled (step H2).  Arc H adds the cut of each item into a declaration
  half and a body half, which the sweep is built on.  @PLN250's Q1 (a constant without a
  declared type) is step H4.
- **@PLN249** writes stratum 1's output and a body's fact row into a header (B5).  A placed
  file enters at stratum 1 from its header with its fact rows final, so every body that calls
  into it reads them as it reads a body walked before it.

## Documentation

Per step in [steps.md § Documentation](steps.md#documentation), and when the plan finishes:

- `GOALS.md` § No gun and `CLAUDE.md` § Conventions carry ruling R1's rule already; the
  decision register gets its entry with step S1, which brings the refusal and its guard;
- `COMPILER.md`, `COMPILER_PARSER.md`, `INTERNALS.md` and `CLAUDE.md`'s architecture block:
  the strata in place of the two passes;
- `plans/91-self-host/1a-parser.md`: the elaborator walks the tree in strata;
- `formal/calls.md` (`F-Order`): the body-order case, held;
- `DEBUG_STORES.md` and `DEBUG_INTROSPECT.md`: `LOFT_PASS2_REPEAT` gone, the stratum switches
  added while they exist;
- `CODEGEN_METHOD.md` and the `loft-codegen` skill: where a fact is written;
- `CHANGELOG_TECHNICAL.md`: the front end's order.

## See also

- [defects.md](defects.md) — every defect the plan's probes met, with the step that removes it.
- [design.md](design.md), [steps.md](steps.md), [pass-state.tsv](pass-state.tsv).
- [250-every-body-after-every-header](../250-every-body-after-every-header/README.md) — the
  header sweep.
- [233-settled-return-protocols.md](../233-settled-return-protocols.md) — the drift census.
- [249-per-file-compile](../249-per-file-compile/README.md) — the header, B5, `place_file`.
- [91-self-host/1a-parser.md](../91-self-host/1a-parser.md) — the syntax tree and the
  elaborator.
- `formal/calls.md` (`F-Order`, `F-Drop`), `formal/types.md` (`N-Join`), `formal/dispatch.md`
  (`Disp-Applicable`).
- The tracker issue: [@PLN251](https://github.com/loft-lang/plans/issues/251).
