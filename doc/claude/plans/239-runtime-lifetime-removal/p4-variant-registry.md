<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN239 P4 — the variant registry: one definition, compiled once per use

**Status: adopted (owner, 2026-12-06) as P4 S4's shape.**  S4 step 1 below is the next build.

P4 S4 compiles a callee "once per use kind that occurs, named apart, emitted by both
writers" ([p4-design.md § Steps](p4-design.md#steps)).  @PLN236 C13 asks for the
same thing for another reason: a callee handed an element of a container it grows or
removes from is compiled in a second form that takes the container and an index
([236 § C13](../236-feature-crossings/README.md#c13--a-link-follows-its-element-the-owners-direction)).
This page fixes the part the two share, so that S4 builds it once and C13 adds a mode to it.

**The registry exists.**  `src/twins.rs` (`@FR-Fact-Twin`, @PLN211) holds one key `(of,
assume)` and one `Twins` registry for every specialised copy of a function, with eleven
assumptions today (`Place(p)`, `Inputs`, `AppendBuf`, `Destination`, …), its naming, and the
map from each copy back to the author's function.  S4's modes and C13's are new `Assumption`s
in it, not a second registry; what this page adds is the mode per PARAMETER and the rule that
a call's modes are chosen together.  To check before S4 builds: whether a key of one
assumption can carry a mode for each of several parameters, and whether a twin's own calls
are keyed again (closure under calls).

**Overtaken for the modes that decide an answer** (owner).  A second form of a function is made for speed
only ([the strict rules](../253-cycle-member-alone/strict-rules.md) § Under S12).  The modes *by index* and *by
index, followed* become one body with a hidden value ([two-names-one-record.md](two-names-one-record.md)); for
*moved* and *copied* the same question is asked when @PLN239 is planned again.  No further mode is built.

## The invariant

**A call site names one compiled body, chosen at compile time from the source definition and
one mode per parameter; two call sites with the same definition and the same modes name the
same body.**  Nothing is passed or tested at run time to tell the bodies apart.

Re-assertion count: one site decides the modes (the call), one site builds a body (the
registry), and the two writers emit what the registry holds.  Every other pass reads the
definition a call names and needs no knowledge of modes.

## What is shared and what is not

| | P4 S4 and S5: move, copy | C13 steps 2, 4 and 5: by index |
|---|---|---|
| signature | unchanged | the `&Rec` parameter becomes the container and an index; the index is by `&` where the callee removes |
| body | the same IR, other free placement | each use of the parameter is the element at the index; a fix-up at each move |
| built by | the scope pass, over typed IR | a rewrite before the scope pass, as a template instance is |
| varies with | the use of the call's result | the container's type and the callee's moves |

The body builders stay apart.  The registry is common:

| part | rule |
|---|---|
| **Key** | the source definition and a mode per parameter: *shared* (today's `(F-ParamHeap)`), *moved*, *copied at the answering exit*, *by index*, *by index, followed*.  All-shared is the definition itself |
| **Name** | mangled apart as a generic instance is (`Parser::instance_key`, `src/parser/generics.rs`); a diagnostic, a stack trace and the debugger show the source name |
| **Closure under calls** | a body's own calls are keyed like any call: a variant that recurses or hands its parameter on names the variant of the callee that its own modes ask for.  Built once, in the registry, not per mode |
| **No variant** | a callee the call cannot see — a function value that may hold more than one function, a body outside the compilation — is all-shared.  What the caller does then is the mode's own rule: S4 shares as today, C13 refuses |
| **Size** | one count per definition for open question 4 (how many bodies before a callee is denied one) and for C13's unmeasured "code a second form adds"; P0's census reports it |

## The modes are chosen together, on the source call

The probe `probes/p4/v1-variant-crossing-src.loft` is one callee that needs both kinds: it
takes an element of a vector by `&`, grows that vector, and answers its tree argument or a
fresh node that the caller stores back.  `v1-variant-crossing-hand.loft` is each combined
variant written by hand.  Hand-computed in its header; measured on both backends with
`LOFT_STRICT_STORES=1`, branch tip e931d13f41:

| cell | the stored-back place | by index, tree shared | by index, tree moved |
|---|---|---|---|
| A | outside the linked element (`y.spare`) | `410 7 614` | `410 7 614` |
| B | inside the linked element (`y.slots[1].tree`) | `7410 7 7614` | `410 7 614` |

- **A: the two modes compose.**  The move cannot be observed, so the body is by index and
  moved, and the answer is the shared one.
- **B: the move is declined.**  The by-index parameter reaches the place the tree is read
  from, and the callee can read it during the call: question 3's condition ("no other name
  reaches the argument's store") is false, and the answer of the moved form differs.  The
  body is by index and shared.
- **So the order is fixed.**  The modes of all parameters are decided on the SOURCE call,
  where `s` is still an element and its overlap with the store-back place is
  `(B-Ref-Reshape)`'s own measure.  Deciding the move after the index rewrite would compare
  the tree's place with an integer and take the move in B.  Then the body is built: the
  by-index rewrite first, the scope pass's placement over the rewritten body second.
- **The source form answers as the hand form** in both cells on both backends (C13 step 2,
  @C193).  The two modes are made at different stages and compose as successive twins: the
  by-index form before the scope pass, the moved variant during it, so a call names
  `f@ix<j>_<n>@mv<mask>`.  The key needed no change for that.

## Found by the probe

Two faults of the hand-written move, on the branch tip, both backends; not measured on
`main`.  Each is a red cell for the step named.

| probe | what | today | step |
|---|---|---|---|
| `probes/p4/v2-moved-child-stored-back.loft` | a child read out, its place set to null, the call's answer stored straight back (`m = t.left; t.left = null; t.left = same(m);`) | answers `2`, then a store freed twice; spelled through a local (`r = same(m); t.left = r;`) it is clean | fixed (#2776): the borrowed write-back is taken only where every argument the callee may answer is in the host's store (`answers_only_host_stores`) |
| `probes/p4/v3-same-name-two-blocks.loft` | the hand form with one name (`m`, `r`) for the moved tree in two of `main`'s blocks, one bound from a field and one from a field of an element | the second line reads a released child (interpreter: strict-stores halt; C: a bus error); with two names it is `v1`'s hand form and is clean.  A reduction to two blocks and one callee did not reproduce it | fixed (#2778): the view walk's copy is no longer declined on a dep only another bind of the name reads (`scopes::scan_set`, `LOFT_NO_OTHER_BIND_DEP`); main has it too, with two loops in one block |

## Steps

1. **With S4:** the registry — key, name, closure under calls, the count — with the modes
   *shared* and *moved*; the mode decision takes every parameter of the call at once.
   Guards: `q3-sibling-store-back.loft`, `v1-variant-crossing-hand.loft`, `v2`.
   Read first (a claim until probed): a moved body answers a fresh node where the shared one
   answers its argument, so its callers read a different return protocol, and callers settle
   on their callees' protocols in parse pass 2 (`@FR-O-Borrow-Final`), before the scope pass
   runs.  So the first probe is a caller compiled before the variant it names, the variant's
   protocol differing from the shared body's; it decides whether a variant is made as a
   definition during the parse, as a generic instance is, and only placed by the scope pass.
   *Read (2026-12-06):* the readers of a callee's return protocol
   (`returns_borrowed_view`, `return_adopts_fresh_store`) sit in all three phases.  Of the two
   first consumers, only the field store-back bakes it in at parse time: `write_back_call`
   (`members.rs`) builds its borrow and its guarded release from `returns_borrowed_view`.
   The local store-back `t = f(t)` is decided where it is emitted, from the definition the
   call names: `bind_lowering::re_bind`, read by both writers (`state/codegen.rs`,
   `c/body.rs`) and by the store records.  The scope pass reads the definition too.  So:
   (a) a variant is a definition that exists, with its key, name and `returned`, before the
   scope pass; its body is the callee's final pass-2 IR, cloned after pass 2 (a clone taken
   earlier is empty, the hazard `instantiate_template` defers for a template not yet written
   back); (b) S4 rewrites a `write_back_call` block whole rather than retargeting its call,
   and retargets the call of `t = f(t)`; (c) the variant's protocol follows from the mode
   and the shared body's: a moved variant whose shared return names only moved parameters
   hands the caller a store it owns, so `settle_returns` has nothing to settle for it.
   Built for the local store-back (`t = f(t)`, mode *moved*):
   [p4-design.md § S4](p4-design.md#steps) records it.  A variant is made after
   pass 2, at the start of the scope pass, from the final body; the twins registry holds it and
   its name carries the mode mask.  Next: the field store-back, which first needs the
   sentinel named there.
2. **With S5:** the mode *copied at the answering exit*.
3. **With C13 step 2 — built (@C193):** the mode *by index* and its body builder
   (`scopes::by_index`, twin tag `Assumption::ByIndex`).  Guard:
   `v1-variant-crossing-src.loft` answering A `410 7 614` and B `7410 7 7614`, also the
   suite cell `an-element-handed-with-its-container-follows-it-across-the-callees-growth-or-removal`.
4. **With C13 steps 4 and 5:** *by index, followed* — the index by `&`, the keep place, the
   fix-up at the callee's removals.  The part for a `&` parameter is built on the mode *by
   index*: a call handed an element and the container the callee removes from takes the
   form, whose own frame follows the removal (@C191), the keep a local of the form (guard:
   `an-element-handed-with-its-container-follows-it-across-the-callees-growth-or-removal`).  The
   walk's position by `&` across such a call is built too (2026-12-16): a callee that removes
   once from the walked vector it is handed runs in its walk-followed form (`<callee>@wf<p>`,
   twin tag `Assumption::WalkFollowed`), which takes the walk's index and cursor, and where the
   loop variable keeps its element the keep and an own flag, by `&` (`follow/u3`; guard: the
   section `a-walk-follows-a-removal-its-callee-makes` of
   `a-walk-follows-a-removal-through-a-function-value-that-may-hold-any-function`)
   ([236 § A removal followed at compile time](../236-feature-crossings/p3-element-links.md#a-removal-followed-at-compile-time-2026-12-06)).
