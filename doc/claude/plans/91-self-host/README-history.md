<!-- size-exempt: a record companion, read by anchor and grep (DOC_QUALITY § Maintainer docs 2) -->
<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 91 — history

What [README.md](README.md) said before the 2026-11-01 rewrite around the objective (an
interpreter in loft with no Rust code left), kept as it stood.

## The status paragraph, 2026-10-24 to 2026-11-01

**Open — future epic; strand 5 under way, strand 1 split and re-gated (owner,
2026-10-24).** Multi-phase, design-before-build, gated on cheap de-risking probes before
any large work. **The owner's near-term aim is the COMPILER in loft, for its compile
time:** a `--native` program pays rustc about 16 s on a development box where the same
loop through C compiles in well under a second, and the gate, the test runner and every
library cdylib pay that once per program. So strand 1 is split below: **1a**, the front
end in loft, judged by an IR diff and needing no probe; **1b**, the runtime in loft, which
P-perf still gates. **Re-ordered 2026-10-27 (owner): 1b first** (re-ordered again on
2026-11-01: 1a first, above), as the ultimate dogfood project, reading the same IR in the same types the Rust front end writes; ownership is its
own early track because it is loft's biggest hurdle and its answer to rustc's borrow
checker.  **A reimplementation, not a new language (owner, 2026-10-30):** the same IR, the
same bytecode, the same memory structures, the same operator semantics — one rule, no new
mechanics.  The implementation's intricacy (the scope pass,
the ownership oracle, the bind decisions) is the price of combining ease of use with optimal
code, so it is ported faithfully, not redesigned. Strand 1b: [1b-interpreter.md](1b-interpreter.md); ownership:
[ownership.md](ownership.md). **Not
unrealistic:** the foundations already exist — see [Why this is reachable
today](README.md#why-this-is-reachable-today). The small-board reach (strands 6–7) turns on
reshaping the **store *profile*, not the language** — which reframes the standing
**C54.F** decision ("store model is the wrong shape for bare-metal") as *model vs
profile*: the word-addressed arena + no-GC scope-freeing is close to the canonical
embedded shape; only the *hosted, growable* profile is unfit. This README is the
single source of truth for per-strand status; `@PLN91` carries the summary + labels.

## Phase ordering, until 2026-11-01

1. **De-risking probes first (cheapest falsification before commitment):**
   - **P-front (the gate for 1a, run first):** a lexer and parser in loft that emit the
     codec IR for the programs they accept, diffed against the Rust parser over the
     corpus. Viable when the agreeing set grows with each construct added and no program
     needs a loft feature the language lacks; what it lacks is filed on @PLN179's register
     and fixed in the language (the dogfood rule), never worked around in the compiler.
   - **P-perf (the gate for 1b only):** opcode interpreter inner loop in loft, compiled
     native, vs hand-Rust. Viable if within ~1.5×; ~3× kills 1b, not 1a.
   - **P-cemit — DONE** as @PLN200 B5: the C backend, `scripts/c_sweep.py` the diff
     (@PLN89's role).
   - **P-footprint (the SBC gate / C54.F re-open evidence):** compile the actual `Store`
     `no_std` with a static backing buffer + no-grow, run a trivial compiled program,
     prove **zero `malloc`/grow** and measure flash/RAM on a 32-bit target. The number
     is what re-opens C54.F on the *model-vs-profile* axis.
   - **P-dbref-perf (mainline-native gate for strand 7):** on the *current* native
     backend, prototype static store resolution for one hot deref-heavy type; measure
     runtime + binary size + compile time vs the 12-byte baseline. Confirms the
     common-case speedup independent of the SBC footprint number — and justifies strand 7
     on its own.
2. **Strand 1a (the compiler in loft)** is the trunk and goes FIRST since 2026-11-01
   (owner), in the order each step can be diffed: lexer and parser → scopes and types →
   the IR passes of `opt` → a writer.  Each stage has a byte-identical gate before it has a
   behavioural one: the lexer's token stream against `src/lexer.rs`'s, then the parser's
   image against the Rust front end's `--emit-image`.  **Once the interpreter is complete,
   the loft-written compiler generates C, byte-identical to the C the Rust generator
   (`src/c/`) writes for the same program** (owner, 2026-11-01) — strand 12, its own set of
   steps with every optimisation, the gate before the Rust generator is retired.  Stage 2 of the bootstrap
   (below) is reached when the loft-written compiler emits C for itself.
3. **Strand 1b (the runtime in loft)** went first from 2026-10-27 to 2026-11-01: S0 opened
   the bundle, S1 is P-perf, and ownership runs beside it as track O
   ([1b-interpreter.md](1b-interpreter.md), [ownership.md](ownership.md)).  Its open items
   wait behind 1a's lexer and parser; 1a takes over the O checker as its scope pass.
   **2/3/4** ride 1b (4 falls out for free).
4. **Strand 7 (store profile)** is the SBC lead; **5 (ANSI-C)** and **6 (widths)** enable it.

## Bootstrap staging, until 2026-11-01

`stage 0` = current Rust loft → `stage 1` = loft-in-loft compiled by stage-0's native
backend → `stage 2` = stage-1 emits C/native for itself → **C-bootstrappable on any
host with a C compiler.** The Rust implementation is then retired, not kept as a second
implementation: the end state has no Rust code and no rustc in the build (owner,
2026-11-01).

## The Rust compiler led, until 2026-12-24

The text README.md carried while a change was made in the Rust compiler first.

**§ The port method, the reference bullet:**

- **A defect in the reference is fixed in the reference, never matched.**  The Rust
  implementation is the single source of truth for the language until stage 6 retires it.
  Its fix lands there, under the CLAUDE.md matrix-first protocol, with its cell in the
  language suite under the rule; only then does the port follow the corrected result
  exactly.  The port never closes a mismatch on its own side by matching a behaviour the
  rule rejects, and never carries a behaviour the reference does not have.  So the port has
  no authority over the language: its whole job is to make the diff empty, and the one
  thing it may not do is make it empty by itself.  This is
  [1b-interpreter.md § The dogfood rule](1b-interpreter.md#the-dogfood-rule-governs-every-step)
  applied to the reference as well as to the language.

**§ The double implementation, opening:**

**The double implementation — why the Rust side stays live**

The Rust implementation is not frozen at the flip and not retired at a date (owner,
2026-11-15): it is kept live, every language change landing on both sides, for as long as the
ledger below says it earns its keep.  Stage 6 is taken when the ledger says so, never before.

**§ The double implementation, the ledger:**

**The ledger, read with the weekly series.**  Two columns, both from what the tree already
records:

| column | what it counts | reads as |
|---|---|---|
| yield | friction-register rows and design → code notes the mirror produced that week | the second implementation reading the language |
| burden | the lag from a change landing on one side to the survey reading equal again, and the commits that only carry the other side with no register row | transcription that taught nothing |

The day to reconsider the Rust side is when the yield column stops growing while the burden
column still does: the mirror then only repeats what the language already knows.  Until then a
week with many design calls is the double implementation earning its keep, not a reason to
stop.

**§ After parity — which compiler leads:**

**After parity — which compiler leads (owner)**

Three stages, in order:

1. **Until parity** — a change lands in the Rust compiler first and loft-in-loft follows (the
   porter's backlog: `selfhost/bench/loft_in_loft.fails.tsv` and the `loft-in-loft.yml` shard
   reports).  Those legs are advisory; no change or release is held to them.  After a `main`
   merge, the porter catches up top-down from `git diff <last-synced>..origin/main -- src/` into
   the matching `selfhost/src/` modules and reads CI's `loft-in-loft-<sha>-*` shard artefacts
   rather than debugging affected corpus programs one by one
   ([scope-pass-port.md § The loft-in-loft gate](scope-pass-port.md#the-loft-in-loft-gate)).
   The porter ports against a base; a difference a language change brings in while the port
   is under way is that change's, not the porter's.  The PR that joins the change records each
   such program in the holdout list and raises `MAX_LIL_FAILS` by exactly those rows, in a
   commit that names the change (the list itself is rewritten by `lil_check.py --write`, so it
   carries no comments), so the list stays complete and attributed.
2. **In force now** (owner) — the port is no longer under way, and nothing new lands on the
   Rust side without the matching loft-in-loft code: a change is complete only when
   `selfhost/` (and the `lib/loft_*` libraries it consumes) answers it too, checked with
   `lil_check.py` on the programs the change touches.  A difference the change brings in is a
   red the change itself fixes, never a new holdout row: the holdout list only shrinks, so the
   port resumes from where it stood, never behind.  Its legs are to become a required check and
   a release-gate leg.
3. **Once the tooling is ported too** — about a month after parity, because the Rust compiler
   carries much more than the compiler: the checkers, censuses, the test runner and the rest
   of loft-main's tooling are ported to loft-in-loft in that month.  Then a change is made in
   loft-in-loft FIRST and the Rust compiler catches up: the Rust writer's differences become
   the reds.

Stage 2's rule is in CLAUDE.md § Dogfood loop; the required check and the gate leg are still owed.
