# 253 — A file of a `use` cycle builds alone

## Status

Open, `status:next` on [@PLN253](https://github.com/loft-lang/plans/issues/253).  Nothing is
built; a prototype ([held/place-over-parsed.patch](held/place-over-parsed.patch), on top of
`81d204feb3`, behind `LOFT_PLACE_OVER_PARSED=1`) answered whether it can be done.  It can, with
three gaps, each found by an exact comparison (§ What the prototype showed).  This plan is
@PLN249's open item 4 (an edit inside a `use` cycle), taken out of that plan because it
changes what a build concludes, not only how it is scheduled.

## Goal

A file of a `use` cycle compiles from its own source and its peers' headers into the unit the
whole build cuts for it, byte for byte, so the per-file build's job is one file and every file
of loft's tree meets the 2-minute bar ([PERFORMANCE.md § What makes a slow compile a
bug](../../PERFORMANCE.md#what-makes-a-slow-compile-a-bug)).

## Effort + design

- **Effort:** H (P1–P4 are each M; P5 is a census).
- **Design:** ~ — the rule (P1) is stated below and validated on toy cycles; the work-buffer
  reach (P3) is measured, not yet explained.

## Why

A cycle is one job today: every file of it is parsed whenever one is built.  The
self-hosted elaborator is one cycle of 74 files, so an edit of one body reruns the front end
of all of them:

| `el_ex_place` (4997 lines) | wall | user | peak |
|---|---|---|---|
| the whole `lil_elab` emit | 384 s, 419 s | 380 s, 413 s | 2.6 GB |
| today, the file "alone" (its job parses the cycle) | 429 s | 411 s | 1.66 GB |
| prototype: the file parsed, 181 files placed | **43 s** | 41 s | 0.47 GB |

Measured with `LOFT_NO_CACHE=1 LOFT_C_UNITS=1`, load 3–16 on 24 cores, release build.  The C
compile of the unit is not in these numbers.

## What the prototype showed

The probes are in [probes/cycle_member/](probes/cycle_member/): a cycle x → y → z → x where x
declares `Acc` below its `use`, y writes a field of its parameter and z writes it whole.  The
program prints `102 102 4`, and `102 102 5` once z's whole write becomes a field write
(hand-computed; both backends agree).

1. **A cycle member is never built alone today.**  `reachable_headers`
   (`src/parser/imports.rs`) parses every file that uses a parsed file ("uses x, which this
   program parses"), so an "alone" build of a member is the whole cycle, and comparing its unit
   with the cut compares the cut with itself.  `alone.sh LOFT x` shows it: all three files
   parsed, the unit byte-identical.  Every check in this plan traces placement
   (`LOFT_TRACE_HEADERS`) and counts the files parsed.
2. **A peer can be placed over the parsed file.**  With the gate lifted, a placed peer names
   keys of the parsed file that its parse has not reached (`x::Acc`, declared below the `use`).
   Each such key gets the Unknown stub a forward reference makes, and the declaration adopts it.
   With the stubs, x builds with y and z placed, and its `@params` equal the whole build's.
3. **The forced-inline guard cannot see a cycle through a placed body.**  `on_call_cycle`
   (`src/c/mod.rs`) walks bodies through `direct_callees`, and a placed function has none.  The
   frame of `fx` becomes `LOFT_HOT_INLINE` where the cut has `static inline`.  That is the only
   difference in x's unit (`alone.sh LOFT x --place`).  The guard keeps gcc from a miscompile of
   forced inlining around a cycle, so it must see the cycle.
4. **The work-buffer count reads a body too.**  At scale, `el_ex_place` alone with its peers
   placed differs from its cut in 23 functions, each taking MORE hidden work references than in
   the cut (`compound_counted` 7 → 21 parameters, `declaration` 14 → 23).  @PLN249 named
   `work_buffer::reaches` as such a reader; that it is this one is not yet shown.
5. **The rounds settle on the whole build's facts only from the bottom.**  After an edit, the
   members are rebuilt one at a time against each other's latest headers (`rounds.sh`):
   - from the stale headers, a fact the edit removed (z's whole write) stays: each member reads
     it from a peer and writes it again, so the cycle keeps a fact nothing supports;
   - when every `@params` and every may-fact (`disturbs`, `whole_ref`: a write or a disturbance
     that might happen) of the cycle restarts at "none", the rounds reach the new whole build's
     facts in three rounds, for an edit that removes the fact and for one that adds it;
   - when the must-facts (`sub_rule_pure`, `appends_only`: a promise that holds) restart at
     "none" as well, they are lost: a must-fact restarts at "holds".
6. **In the toy cycle no parameter fact changes a caller's C**: the old and new whole builds
   cut identical caller units.  So the toy comparisons cannot fail through a fact, which is
   what P0 adds.

## The rule (P1)

A cycle's facts are the least fixpoint over its members' headers: an edited cycle restarts its
may-facts at "none" and its must-facts at "holds", and its members are rebuilt until no header
line a member read has moved.  The whole build computes the same fixpoint in one walk (the
parameter facts since `7027b3fe66`), so unit == cut holds (`@FR-F-Order`).  A programmer
predicts it with one sentence: a file of a cycle compiles as if the whole cycle were compiled.

## Composition matrix

| axis | cells |
|---|---|
| cycle length | 2, 3, 5 files |
| fact path | across one edge, two edges, and back to the file itself |
| edit | a fact added; a fact removed; a body changed that moves no fact |
| declaration order | a type, a variant, a generic and a method declared below the `use` |
| fact kind | a may-fact (`disturbs`, a parameter write), a must-fact (`appends_only`) |
| entry | the cycle reached from each member in turn |
| backend | interpreter output and C unit, on every cell |

## Sub-arcs

| Item | Source | Verify | Status |
|---|---|---|---|
| **P0** — the probe that can fail | finding 6 | a cell whose callee fact changes its caller's C: the caller's unit differs between the old and new whole builds; the alone build matches the new one, and with a stale header left in it does not | Open |
| **P1** — the rule | § The rule | `@FR-F-Order` extended, a `@C` decision with its guard; `rounds.sh LOFT add --bottom-may` and `remove --bottom-may` reach the new whole facts; `--bottom-all` loses the must-facts (the rule's two halves each go red alone) | Open |
| **P2** — a peer placed over a parsed file | findings 1, 2 | `alone.sh LOFT <m> --place` for every member of the probe and of the matrix: no peer parsed, a stub per key named early, `@params`/`@fact` equal the whole build's; a stub left out fails with "no definition of x::Acc" | Prototyped |
| **P3a** — `@calls` | finding 3 | `direct_callees` reads a placed function's callees from its header: the probe units byte-identical to the cut; with the line left out, the `LOFT_HOT_INLINE` line returns | Open |
| **P3b** — the work-buffer reach | finding 4 | name the reader with a usage sentinel on `el_ex_place`; then its header line, and the 23 functions' prototypes equal the cut's | Open |
| **P3c** — every other body reader | — | the scope pass and the C writer audited for reads of a callee's body; each gets a header line or a byte comparison that shows it does not matter | Open |
| **P4** — the driver | @PLN249 B10 | one job per file; an edited cycle reset as in P1, its members queued until no header line read moves; a compiler wrapper counts the front-end runs of a body-only edit (1) and of a fact-moving one (the members that read it) | Open |
| **P5** — every cycle in loft's tree | @PLN249 `unit_alone.py` | every member of every cycle (the elaborator, each library's): placement traced, unit equals cut, front end and C compile timed under load against 2 minutes | Open |
| **P6** — loft-in-loft | CLAUDE.md | the selfhost front end places over a parsed file and writes `@calls` the same; `lil_check` on the probe programs | Open |

## Phase ordering

P0 first: without a cell that a stale fact turns red, every later comparison of the toy cycle
passes by construction.  P1 and P2 go together, since the rule is checked on placed builds.
P3a before P5 (it is a correctness guard); P3b found by sentinel before it is designed.  P4
once P1–P3 hold on the matrix; P5 is the census; P6 follows each Rust phase.

## Open design questions

1. Is the restart of P1 per cycle, or per strongly connected set of the facts' call graph
   inside it?  The per-cycle reset reruns every member of a 74-file cycle after an edit that
   moves one fact; a finer reset reruns only the members the fact reaches.
2. Does `@calls` carry callees by key only, or also the call kind the forced-inline guard and
   the work-buffer count need?

## Cross-arc dependencies

- **@PLN249** — the per-file build: headers, placement, the driver (B10) and `unit_alone.py`.
  Its open item 4 points here.
- **@PLN250** — the header sweep: a member's unit equals its cut only once no body is read
  before every header (`@FR-F-Order`).
- **@PLN251** — the front end in strata: P3's header lines are facts a stratum publishes.
- **@PLN91, @PLN242** — every change also in loft-in-loft (P6).

## Documentation

- `SPLIT_BUILD.md` — "Why a file built apart equals its cut": a cycle member too, and the rule
  of P1.
- `formal/` — `@FR-F-Order` extended to a cycle built a file at a time; the `@C` decision.
- `PERFORMANCE.md` — the elaborator's per-file times against the bar.
- `CHANGELOG.md` — an edit inside a `use` cycle rebuilds one file.
- @PLN249's README — open item 4 closed with a link here.

## See also

- [@PLN249 README](../249-per-file-compile/README.md) — open item 4, B7, B10.
- [SPLIT_BUILD.md](../../SPLIT_BUILD.md) — one unit per file.
- [@PLN253](https://github.com/loft-lang/plans/issues/253) — this plan's issue.
