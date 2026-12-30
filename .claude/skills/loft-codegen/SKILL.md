---
name: loft-codegen
description: >-
  The discipline for ANY loft compiler work on either generator — the interpreter's
  bytecode and the C backend: fixing a store-lifetime
  or codegen bug, adding an operator or builtin (default/*.loft and its #rust template),
  changing parser IR or the scope pass, or reshaping any of those without meaning to change
  what they emit. USE THIS the moment you are about to edit src/parser/, src/scopes/,
  src/compile.rs, src/state/codegen.rs, src/c/ or an operator's #rust
  template — ESPECIALLY when a fix looks obvious and you are tempted to patch the generator
  and run the suite. The one instrument: loft introspect on every backend BEFORE touching
  the compiler. A BUG FIX proves the WORKING bytecode standalone beside the broken one; a
  behaviour-preserving REFACTOR proves the emitted IR, bytecode and C byte-identical before
  and after. The design and diagnosis halves are engineering-rigor and design-protocol; this
  is the emit-mode sibling. Routes to CODEGEN_METHOD.md and OWNERSHIP_MODEL.md.
user-invocable: true
---

# loft-codegen — Prove the Working Bytecode First

## The one gate (do not pass it)

> **Do NOT edit the compiler until you have the WORKING bytecode/IR for THIS
> situation, captured beside the current/broken bytecode, and proven correct on
> BOTH backends (`--interpret` AND the C backend, `--native`).**

This is the step that, skipped, wrecks codegen work. The proof is cheap (a `/tmp`
source shape + `loft introspect` + a run on each backend); skipping it is what costs
hours. A patch to `src/c/` or `gen_set_*` written *before* you can point at
the exact ops you intend to emit is a guess — and guesses in codegen regress the
suite, because every new shape needs another condition and the conditions interact.

A parser change without proven working IR regressed the suite; the same method with it
landed clean (@PLN85 probes 04 and 05 —
[CODEGEN_METHOD-history.md](../../../doc/claude/CODEGEN_METHOD-history.md) holds the stories
behind this skill's rules).

## Zeroth: has the spec already TRIED your fix?

`doc/claude/formal/` is not only the rule book. For the store-lifetime and return-buffer
machinery it is also the **record of attempts** — which fixes were made, which were reverted,
and WHY — so it answers three questions before you write a line, and each one costs a session
if you learn it by hand instead:

1. **Has this exact change been tried and reverted?** Reverted attempts are written up beside
   the rule they failed, with the measurement that killed them.
2. **Where does the spec say the unsound step IS?** It usually names a site, and it is usually
   not the site where the symptom appears.
3. **What guards it now?** Each closure names its guard cell (`tests/scripts/` or a
   `../loft-suite` rule cell), so you get a working control for free.

Grep the mechanism, not the symptom — the op or the pass (`OpFreeRefIfDistinct`, `work-ref`,
`classify_ret_promotion`), across `formal/*.md`. `IMPLEMENTATIONS.md` is the index of what is
already merged; `ownership.md` holds the rules and `ownership-history.md` the
store-lifetime narrative (what was tried, measured, reverted).

**A return protocol is settled — do not repair a caller for a stale one.**  Every call reads its
callee's FINAL return, the callee declared above or below (`@FR-O-Borrow-Final`: pass 2 repeats
until no caller read a return its callee then changed).  A caller that still reads a stale one
is a defect of that settling (`settle_returns`; `LOFT_RETURN_DRIFT=1` names each change and
`unsettled`), not a shape to patch at the call site.

**A closure names where ITS unsound step was, not yours** — read the register for what was
TRIED and measured; the next defect in the same machinery is measured, not inherited (an
obvious repair the register had already recorded as reverted measured clean and still failed
the poison sweep).

**Grep the BELIEF, not the op.** When a register entry names a false premise, search for the
other sites that hold it — two defects can be one wrong sentence written down in two sites'
comments. (`ownership-history.md` D-own-9 is the record.)

**And a citation gap is a finding, not a dead end.** If the site you are about to edit enforces
a rule and cites none — `src/fill.rs` carries no `@FR-` tag of its own (the one it holds,
`@FR-R-FastTable`, is stamped by `src/create.rs`), so no `rule_tags.py sites` query
reaches the free it performs — say so in the fix. A rule the enforcing site does not name is a
rule the next reader cannot find from the code. (`fill.rs` is `@generated` from the `#rust`
templates in `default/*.loft`, so the citation, like the fix, belongs in the template.)

## The method — bytecode → types → code, smallest scale first

1. **Bytecode first (the target, proven).** Write the minimal case. Capture the
   **WORKING** bytecode/IR *beside* the **current/broken** one for the same
   situation — `loft introspect prog.loft`, or `LOFT_LOG=static`. The diff IS the
   spec. Get the working form from a hand-correct SOURCE shape (or hand-write it),
   so it's a real runnable artifact, never a guess. **Prove it on BOTH backends
   before any compiler edit.** Save the pair (e.g. under a plan's
   `bytecode-comparisons/`).
   - Static dumps don't show runtime identity (stack-ref vs owned heap). When the
     two IRs look identical but behaviour differs, the fault is value-delivery —
     reach for `LOFT_LOG=ref_debug` / `LOFT_TRACE_*`, not another static read.
2. **Types next (make the target OBVIOUS).** What must the type carry (ownership /
   transfer-vs-borrow, nullability, layout) so codegen reads ONE clear fact and
   emits the working bytecode mechanically? If the types already carry it → no type
   change. If not → **that gap is the type change, and it lands before the codegen
   change.**
3. **Code last (translation, not re-derivation).** Codegen reads the type fact +
   the parse-tree node and emits the ops. Local translation logic is fine; the red
   flag is codegen *re-deriving a non-local fact* (the `has_ref_params && … && …`
   shape) — that fact belongs back in step 2.

Then **validate at this scale on both backends** (correct result · clean exit · no
leak via `LOFT_STORES=warn` / `LOFT_NATIVE_LEAK_CHECK` · suite) and **grow**:
minimal → bigger → full functions, comparing working-vs-broken at each rung.

## Mode B — behaviour-preserving refactor (flip the gate to before/after)

Steps 1–3 above are the BUG-FIX mode: the reference is the *working* bytecode, the
diff against *broken* is the spec. When instead you RESHAPE emitting code that
should emit exactly the same ops — extract a selector, fold a special case into a
cell, delete a redundant condition, route two sites through one dispatch — the same
instrument (`loft introspect`) stays, but the reference flips: **the gate is a
byte-identical before/after diff, and an EMPTY diff is the proof.**

1. **Build a one-fn-per-path corpus FIRST.** Write one `.loft` file with one small
   function per code path the change touches (each delivery/emit branch), plus a
   `main` that runs them all so the file is also a clean end-to-end check. This is
   what makes the diff *exercise* the branches you restructured — a corpus that
   misses a path can't catch a regression in it. Save it under the plan's
   `bytecode-comparisons/`.
2. **Capture BEFORE.** `loft introspect corpus.loft > before.txt` (it carries the IR
   + bytecode — not the C); the C backend's emission is a second
   capture, `loft --native-c --native-emit before.c corpus.loft`. Confirm the
   corpus runs clean on `--interpret` and `--native-c` (`LOFT_STORES=warn` /
   `LOFT_NATIVE_LEAK_CHECK`).
3. **Refactor, then prove AFTER == BEFORE.** Capture both again and diff each pair —
   **empty means you changed nothing
   emitted**, on both backends, which is the whole claim of a behaviour-preserving
   refactor. Re-run after `cargo fmt` (it touches the file). One commit per
   sub-step; if the diff is non-empty and you didn't intend it, that line is the
   bug — bisect by sub-step, don't push through. Your corpus proves the branches
   you touched; **`scripts/introspect_diff.sh` is the corpus-WIDE gate** (every
   corpus file (tests/scripts, tests/docs, examples and `../loft-suite`;
   `scripts/corpus_files.sh` is the one list), per-file verdict, `--c` for the C writer's
   output — DEBUG_INTROSPECT.md
   § Introspection CLI: "verified by this and by nothing weaker"). Run it before
   calling the refactor done.

**When a refactor SURFACES a real behaviour change** (a latent bug shows up mid-
collapse — e.g. a leak the old structure hid): the two gates run TOGETHER. The
byte-identical corpus proves *"I changed nothing on the paths I didn't mean to,"*
and a boundary matrix (the `engineering-rigor` skill) proves *"the path I did mean
to change is now correct"* — value + length + leak on both backends, not leak
alone (a delivery that doubles a vector reads as leak-free; only a length/value
check catches it). Keep the corpus byte-identical for the untouched paths even as
the matrix cells change.

Worked example: the @PLN85 D-own-1 `block_result` collapse —
`doc/claude/plans/85-store-lifetime-retirement/bytecode-comparisons/D-own-1-corpus.loft`
is the corpus; the collapse stayed byte-identical step by step, and the two leaks it
surfaced (c5, h4) were closed under the matrix.

## The diagnostic

Complex *deduction* in codegen (accumulating conditions to recompute ownership /
nullability / layout per site) is a SYMPTOM of a missing type fact — fix the type,
not the generator. But don't over-correct into a 1:1 type→codegen map: **facts in
types, translation in codegen.** Test: *would this be a simple read if the type
carried one more fact?* Yes → the fact belongs in the type.

## The both-backends rule

**Loft-in-loft first (owner):** the edit is made and proved in `selfhost/src/` and `lib/loft_*`
(the elaborator, the scope pass, the bytecode writer, the C generator), and the Rust sites named
below follow in the same work, checked with `selfhost/bench/lil_check.py`
([plans/91 § Which compiler leads](../../../doc/claude/plans/91-self-host/README.md#which-compiler-leads-owner)).

Interp (`src/state/codegen.rs` → bytecode) and the C backend (`src/c/`, `--native` → C99) are
**separate generators reading the same IR**.  A
new operator lands in both: its `#rust` template in `default/*.loft` gives the
interpreter (`make fill` regenerates `src/fill.rs`), its `#loft` template beside
it gives the loft runner (regenerate `lib/loft_vm/src/fill.loft`,
`doc/claude/plans/91-self-host/1b-fill-port.md`), and `make surface-gen` re-derives
`index/target_surface.json`, while the C backend
implements it by hand (`src/c/body.rs` or a file under `src/c/body/`, plus its runtime
header) and lists it in the
operator shape table that matches its result (`OP_INT`, `OP_REF`, … in `src/c/body.rs`).
A rung is closed ONLY when BOTH emit
the proven bytecode and pass (correct + clean + no leak). An interp fix that breaks
native compile is NOT landable. When they diverge on the same IR (one clean, one
wrong or refused by `cc`), that divergence is the bug — neither "the suite is green" nor "interp
works" closes it.

## Before you add the arm: does this predicate already exist?

Emitters accrete duplicates faster than anything else in the tree, because a fix arrives at
ONE site and the sibling that asks the same question is in another file — and a new variant
then has to be added at every copy.

So before adding a match arm or a type list, ask where that question already lives:

- `python3 scripts/rule_predicate_audit.py` — the same variant set at 2+ sites
  (`--near` for lists differing by exactly ONE variant, which is drift already present);
- `python3 scripts/rule_tags.py sites <Rule>` / `./scripts/idx tag:@FR-<Rule>` — every site
  that CITES a formal rule, which finds duplicates that share no code;
- `doc/claude/formal/IMPLEMENTATIONS.md` — the checklist of predicates already merged, and
  the pairs deliberately kept apart.

**Equal today is not the same rule.** Two sites can spell the same variant list and ask
different questions (one writes a raw slot, the other an encoded field). Read what each site
asks; cite the rule it enforces; leave a note where two look alike and must stay apart.

## And the dual: does this notion have a SECOND spelling?

The section above asks whether your predicate already exists. This asks whether the thing it
matches reaches the IR more than one way — because a matcher keyed on one spelling is blind to
the other, silently, and the blindness cannot be grepped for from the symptom. Searching for the
spelling you DO match returns every site that gets it right; the sites that get it wrong contain
nothing to search for.

Three instances, in three subsystems: a PROJECTION is `Call(OpGetField|OpGetVector,…)`
**and** `Value::TupleGet(base, i)`, which is a variant carrying its base as a var NUMBER and is
not a call at all; a NULL AT A JOIN is a literal lowering to `OpConv*FromNull` **and** a
nullable-TYPED value that carries no null-shaped node; a BORROW is a value with a dep list **and**
one with no dep at all. Each cost a wrong answer that no test could see.

The projection, concretely: `b.items` and `vv[0]` lower to `Call(OpGetField|OpGetVector, [base,
…])`; `t.0` lowers to `TupleGet(base, i)`. Two return gates matched only the call spelling, so a
tuple-element tail was not copied into the caller's buffer and the function returned null. Even
`use_analysis::is_projection_op(data, d_nr)` cannot express the other spelling: it takes a def
number, and a projection that is not a call has none. The variants that carry a var number
outside a `Value::Var` node — `TupleGet`, `TuplePut`, `CallRef`, `FnRef`, `FnRefDnr`, `Set`,
`Iter` — are the ones to check any *"does this mention / project from variable X?"* walker
against; `scopes::dominance_walk` (`src/scopes/confinement.rs`) is the model.

So before writing *"is this an X?"* over the IR, ask whether X has a second spelling — a `Value`
VARIANT beside an op call, a TYPE fact beside a node shape, an absence beside a presence. Match
the notion, not the spelling, and put both in ONE predicate. `python3
scripts/ir_walker_audit.py spellings` asks it for the projection notion; the shape generalises to any notion whose two spellings can be
named. `… optional` asks it one TYPE FORMER over — who resolves a shape by naming `Type`
variants and so cannot see the same shape wrapped in `τ?`, plus which callers peel with
`.base()` first. Re-run either rather than reading a count off this page. Full treatment, with what each instance cost:
`doc/claude/formal/IMPLEMENTATIONS.md` § *One notion, how many SPELLINGS?*

⚠ The normal appearance of this defect is a matcher that is RIGHT about every site it can see.
So the evidence is never a failing site — it is the other spelling, built by hand, arriving where
the matcher is not looking.

## Say why the FALLBACK is right, not just what the function computes

A walker that recurses over `Value` and ends in `_ => false` / `_ => None` is answering a
question ABOUT A SUBTREE. Its fallback is a claim — *"none of the shapes I did not name can
carry this property"* — and a caller that guards on the answer stops guarding when the claim is
wrong.

**Write that claim down in the doc block, beside what the function computes.** Across the
audited walkers, every one whose doc gives a reason for the fallback was clean, and the one
whose doc explained only the QUESTION carried two shipped bugs — a compound assign that
ran its container call twice, and a hoist that wrote the wrong struct. That one was not
undocumented; it had a careful comment about what a user call is and why a place reaching one
must be bound once, and nothing about `_ => false`.

Good fallback sentences already in the tree, as models:

- *"a cyclic chain has no single borrow base, and every caller handles `None` conservatively"*
- *"an extra marked store can only REFUSE a free, never license one"*
- *"a USER function is not a conflict — it is called with `cell`, not with a live `&mut Stores`"*

If you cannot write the sentence, that is the signal to probe the omitted shapes rather than
ship the arm. `python3 scripts/ir_walker_audit.py reach` lists these walkers, marks the ones
whose fallback answers no, and ranks by production reachability.

## Before the push — the order of a lowering change, and what each build is for

`src/` is ONE crate: any one-file edit recompiles all of it, and the release profile is not
incremental.  A release build is the costliest rung and a dev build minutes
([CI_BUDGET.md § the ladder](../../../doc/claude/CI_BUDGET.md#what-a-build-and-each-check-costs-here--the-ladder)
has the costs; re-measure one before it decides anything), so each build must answer a
question nothing cheaper can.  This checklist serves any bug run down to a fix, not only a
lowering change.  The full order is
[CODEGEN_METHOD.md § The order of a lowering change](../../../doc/claude/CODEGEN_METHOD.md#the-order-of-a-lowering-change-and-what-each-build-is-for);
the checklist:

0. **Start from GitHub's builds**: `scripts/integration.py update` brings a ready loft and the loft-in-loft
   check tools, and after an edit of `src/` alone those tools still serve
   ([DEBUG_LOFT_IN_LOFT.md](../../../doc/claude/DEBUG_LOFT_IN_LOFT.md#after-an-edit-of-the-compiler)).
1. **The cause named from an artefact, not a guess** — the IR and the emitted C of
   the failing function (`loft introspect`, `--native-emit` for the C),
   pointing at the wrong node or line,
   BEFORE any build (step 1 above).  A fix built on a hypothesis the artefact never showed is
   a build that may change nothing.
2. **Compile questions go to `cargo check --bin loft`**; the loop runs on the dev binary
   (`cargo build --bin loft`, then `target/debug/loft --interpret | --native | introspect |
   --native-emit …`; `make iter
   TEST=…` for one test).  One release build per fix, at the end, never one per hypothesis:
   it refreshes `target/release/loft`, which the tests that spawn the release binary run.
3. **One heavy job at a time** — a build, a gate (`ci-run.sh start`), the corpus census, a
   `cargo test` of many binaries, `make falsify` (one dev build against the installed main, two
   against a `REF`), the drop gate (every core for an hour); beside one another they slow every
   one of them.  While a build runs, read the next unit's code, and wait on its pid or output
   file (CLAUDE.md § Never wait on a process by NAME).
4. **A gate the PR's CI runs is proven there, not locally first** (owner): the pin tests of the
   rewrites it touches, the ownership drop gate (part of the full suite), the rewrite census
   and both clippy legs are steps of every PR run — none is re-run here just to prove what
   that run proves.  Run one locally only while a fix is aimed at it (a change to what a value
   is held in or when it is released iterates against the drop gate's cells; a change meant to
   move emission reads the emission diff first), and run the sweeps the PR does not
   (`LOFT_POISON=1`, `LOFT_VERIFY_STACK=1`) when the change is in what they watch.
5. **Receipts last** — `scripts/falsify.sh` builds the working tree, so it runs after the fix
   is committed and while no edit is pending.  Score against the installed main
   (`make install-main`, then `make falsify GUARD=…` without `REF`) before the branch is
   joined: no control build at all (GUARDS.md § The control is installed main).
6. **One fix per push** — a defect found while verifying is fixed in its own next push; it is
   filed only when it blocks you or needs a design and could have reached users (CLAUDE.md §
   Bug-filing policy).

## Stop conditions (revert, don't push through)

- You're editing the compiler but cannot point at the working bytecode you intend to
  emit → STOP, go do step 1.
- A change makes one backend pass and the other regress/hang/crash → revert; it is
  not landable.
- The patch is growing per-shape conditions → the fact belongs in the type (step 2).

## Anchors

- **Keep `git diff main` a usable codegen compass** — ONE branch held close to main, kept current by merging `integration-ready` (the `engineering-rigor` skill § "Keep `git diff main` usable"); a diverged branch loses the working-vs-broken comparison this method depends on.

- [`doc/claude/formal/`](../../../doc/claude/formal/) — the rules AND the record of attempts:
  `ownership.md` for the store-lifetime rules and `ownership-history.md` for the record
  (which fixes were reverted and why, and where each closure put the unsound step),
  `IMPLEMENTATIONS.md` for what is already merged. Read BEFORE writing a
  store-lifetime or return-buffer fix, not after it fails.
- [CODEGEN_METHOD.md](../../../doc/claude/CODEGEN_METHOD.md) — the full method
- [OWNERSHIP_MODEL.md](../../../doc/claude/OWNERSHIP_MODEL.md) — `deps` as loft's borrow checker (the north star for store-lifetime work)
- Worked example + rungs: `doc/claude/plans/85-store-lifetime-retirement/` (`bytecode-comparisons/`, `type-ownership-design.md`); probe 05 = method followed (clean), probe 04 = method skipped (regressed) — read both
- [DEBUG_INTROSPECT.md § Introspection CLI](../../../doc/claude/DEBUG_INTROSPECT.md) — `loft introspect` / `LOFT_LOG`;
  `LOFT_AUDIT_RETYPE=1` names every expression the two passes type as different shapes (a
  `cannot change type` refusal on an internal name starts there), `LOFT_AUDIT_PASS1=1` the
  refusals reachable before types resolve
- DESIGN/diagnosis siblings: the `engineering-rigor` and `design-protocol` skills
