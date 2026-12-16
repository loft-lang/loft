<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->
# Port spec — (N-Guard): a proof ends where its name is written

For the porter, on `agents-work`.  The Rust change is loft `83050f4d12` on `tuxedo-loft2`
(`git show 83050f4d12 -- src/parser/` is the authority).  The rule is
`doc/claude/formal/types.md (N-Guard)`, the paragraph that begins "The proof ends at the
block's `}`".  It came out of `@PLN236` P6
([p6-presence-narrowing.md](../236-feature-crossings/p6-presence-narrowing.md)).

**Acceptance:** the five suite cells in `loft-suite/rules/types/N-Guard/` named in § 8, and
the P6 probe groups, run on the port:
`LOFT=<lil runner> doc/claude/plans/236-feature-crossings/probes/p6-presence-narrowing/run_p6.sh <group>`.
Their `EXPECT` values are hand-computed.  The `WARNS` column is where a narrowing shows: a
proof that holds gives no `is stored into` warning, a proof that must end gives one.

## The one structural change: a write puts a proof out in place

Every fact stack (present, projections, divisors, signs, variants, indices) is pushed, and
then truncated by LENGTH back to a mark (`fact_mark` / `forget_facts`).  A write used to
REMOVE the written name's entries (`retain`).  That shifted the stack under a mark taken
before the write, so a proof made inside a branch could outlive the branch.  A write now
TOMBSTONES the entry in place: `u16::MAX` for a var, `Value::Null` for a projection or a
variant subject.  Length truncation stays exact.

Rust: `condition_facts.rs` `end_proofs_of(v)`, which every point below calls.  It also
pushes `v` to `proof_write_log` when that is `Some` (§ 4), and on pass 1 records `v` in
every open loop of the same function (§ 3).  An index pair dies when its index OR its
vector base is `v`.

Port: `el_ex_proof.loft` (the fact stacks live on `el_vars::Vars`; `fact_mark` at :380,
`forget_facts` at `el_ex_base.loft:3182`).  Replace the assignment's removal with one
`end_proofs_of`, and route every point below through it.

## 1 — an assignment and a `&` hand-off

- Rust `expressions.rs`: the assignment's old retain block is now `end_proofs_of(h)` /
  `end_proofs_of(var_nr)`.
- Rust `convert.rs`: `end_proofs_of(v)` at the three `&` hand-off arms (RefVar forward, a
  text Var, a non-text Var after `note_handed_local`).
- Rust `head_cells.rs` `note_fn_value_hand_ons`: `end_proofs_of(*v)`.
- Port: `el_ex_assign.loft` `assignment`, and wherever the port calls
  `el_head_cells::note_handed_local` for a `&` argument (`el_ex_call.loft:3311`,
  `el_ex_link.loft:496`, `el_ex_member.loft:875`/`:1504`), plus the fn-value hand-on.

## 2 — a write inside the test itself

`v != null && clear(&v)` must not prove `v` on its then side.  Rust
`end_proofs_written_in(test)` walks the test (`any_node`) for `Set(v)`,
`OpCreateStack(Var v)`, and a Var argument to a `RefVar` attribute, and ends those proofs.
It runs at the end of `assume_condition`, after the test's proofs are pushed, and at the
guard clause and the `assert` site in `control.rs`.
Port: the end of `el_ex_proof::assume_condition`, and its guard-clause and assert callers
(`el_ex_proof::statement_proofs` / `assert_proofs`).

## 3 — a write anywhere in a loop body ends, at the loop's head, a proof made before it

The body runs again after the write, so the next turn reads past it.

- Pass 1: `loop_writes_begin(at)` pushes an open entry keyed by
  `(context, line, pos)` of the loop keyword.  `end_proofs_of` adds each written var to
  every open entry of the same context.  `loop_writes_end(key)` closes the entry into
  `writes_ahead[key]`.
- Pass 2: `loop_writes_begin` calls `apply_writes_ahead(key)`, which runs `end_proofs_of`
  for each recorded var BEFORE the body is parsed.  Var numbers agree across passes (as
  `head_marks` relies on).
- Rust `expressions.rs` `parse_while`: begin before the condition, end after the body.
  A proof the condition itself makes is pushed after the apply, so `while j != null { …
  j = null; }` keeps reading `j` present before the write.
- Rust `collections.rs` `parse_for`: begin after `assume_range`, before the body.
- Port: `el_ex_pattern.loft` `while_expr`, `el_ex_for.loft` (after
  `assume_range` at :514 and :739).  The port needs the same two-pass record; a field on
  `el::El` keyed like the Rust one.

## 4 — an update's `..base` is read under the facts where the literal opens

`(E-Record)`: the base is reduced first, though written last.

- Rust `objects.rs` `parse_object_update`: takes `facts_at_open = facts_snapshot()` and
  the `ahead` key from `literal_pos`.  On pass 2 it applies `writes_ahead[ahead]` before the
  field values.  It parses the base through `parse_as_at(&facts_at_open, ahead, …)`, which
  swaps those facts in, logs the base's writes in `proof_write_log`, restores the live facts,
  records the log under `ahead` on pass 1, and replays `end_proofs_of` for each write.
  After each of the five `self.lexer.revert(link)` retries it calls
  `restore_facts(facts_at_open.clone())`.  Without that, a first try's side effects
  outlive the retry: the suite cell
  `rules/binding/B-Copy/an-update-into-a-place-whose-base-is-it-reads-what-it-held.loft`
  catches it.
- Rust `open_literal`: the same, keyed from `peek_pos` at `{`.
- Port: the update's port (`el_ex_into.loft:98` names `parse_object_update`; the object
  literal in `el_ex_object.loft`).

## 5 — a lambda body starts with no facts

A lambda's names are numbered apart from the enclosing function's, so an outer proof
leaked onto the lambda's own var by NUMBER.  Rust `vectors.rs` `parse_lambda` and
`parse_lambda_short` wrap the body in `take_facts()` / `restore_facts()`.
Port: the lambda body's entry and exit in `el_ex_closure.loft`.

## 6 — a proven `&τ?` parameter reads as `&τ`

Rust `objects.rs` `proven_present(t)`: `RefVar(inner)` → `RefVar(inner.base())`, otherwise
`t.base()`.  It is used at the two narrowed var-read sites.  Before this fix a guarded `&`
parameter read as `τ?` and drew a false `(N-Store)` warning.  Guard:
`tests/narrowing_reference_param.rs`, which counts the notices.
Port: the narrowed var read (where a present proof turns `τ?` into `τ`).

## 7 — also on this branch, carried in the port's comments

The selfhost edits below were taken back from `tuxedo-loft2` so the port stays yours:

- `selfhost/src/el_ex_if.loft`, above `ends_in_halt`: cite `@FR-F-Exit`, @C208 (an exit
  narrows as a `return` does).
- `lib/loft_vm/src/natives.loft`, above `native_exit`: `// exit(code) (@FR-F-Exit,
  @C208): the run ends at the call, with the code's low byte.`
- `scripts/port_citations.py check` reports 13 register problems from this branch's Rust
  citations: C27's `@FR-F-Spec` (show.rs, definitions.rs, generics.rs, io.rs), the
  `@FR-F-Spec-Block` in ops.rs, `@FR-N-Guard` in expressions.rs and mod.rs, `@C208` in
  native.rs and control.rs, `@PLN236` in walk_position.rs, and three stale lines (`@C182`
  in database/mod.rs and scopes/places.rs, `@FR-H-View-Drop` in scopes/view_walk.rs).
  Carry, register or delete them as the port answers.

## 8 — acceptance cells

`loft-suite/rules/types/N-Guard/`, from suite `56391e48`:

- `a-hand-off-to-a-reference-parameter-ends-the-proof.loft` (§ 1, § 2)
- `a-loop-body-that-writes-a-name-ends-its-proof-at-the-head.loft` (§ 3)
- `a-write-inside-a-branch-ends-only-the-proofs-it-ends.loft` (the structural change)
- `a-lambda-reads-no-proof-of-the-enclosing-function.loft` (§ 5)
- `an-update-base-reads-the-facts-where-the-literal-opens.loft` (§ 4)

Seven `tests/parse_errors.rs` tests now read the value a write left
(`*_follows_the_element`), where they used to read a stale proof.

## Not in this change

A proof does not cross into a closure body.  A capture is a placeholder var on pass 1 and a
closure-record field on pass 2, so a guard before the closure, or one on the capture inside
it, does not narrow the capture.  It is conservative (a warning, never a wrong value), it
waits on a design, and the port should keep the same answer: deviation `D-Guard-Capture`
in `formal/types.md`.
