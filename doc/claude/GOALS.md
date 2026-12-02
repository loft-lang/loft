<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# GOALS.md — what loft is for, and the goals that serve it

loft is not the goal. loft is the **foundation**: the lowest layer of plumbing.
The real goal is the **libraries and tools built on top of it** — lavition (the
engine), the hex-world library, the editor, the games. loft exists so those can
be built, picked up, and enjoyed.

Its technical north star is **stability**. This document splits the work into
**seven goals (A–G)**. Each goal carries a **Check**: a command to run, or a fact to
observe. The point is to *measure* progress, not claim it. A Check stays the same
over time; its result does not — run it to see where you stand today.

## Purpose — what loft is for

One drive runs through every layer: **do the hard plumbing yourself, deeply, so
someone else can just pick it up and have fun.**

**Why — to aid the people who make games.** Making a game is hard enough already —
the feel, the systems, the content, the art. The tools should not pile on. But today's
engines are built **by programmers, from a programmer's point of view**: their
abstractions, their ceremony, their notion of "correct" all reflect how a *programmer*
thinks, and the maker has to learn that worldview before building anything. loft inverts
the default — it is built from the **maker's** side of the screen. The programmer's
concerns (memory, types, errors, lifetimes) are carried *by the language*, out of sight,
so the person making the game thinks about the *game*, not about thinking like a
programmer. That is the whole reason loft exists.

- **loft** handles memory, types, and the store, so you write the logic with no
  ceremony.
- the **hex-world library** handles terrain, walls, collision, and rendering, so
  you make a world game without building world infrastructure.
- the **editor** handles authoring, so you shape worlds.
- the **server** handles networking, so a shared game just works.

These are not separate projects. They are one drive, repeated. The destination is
lavition's identity: not "the hex-world engine" but *the engine where the hard
parts are already done.*

**The acceptance test: a thing is done when picking it up is *fun*.** Not
feature-complete — fun. A library can ship every feature and still be a fight to
use. That library is not done.

The fun is the point in itself, not a way to attract a crowd. We build the idea
because it is worth building. Adoption is a **result, not a steering input**: real
value reaches the people who share the idea in its own time. Every decision is
made on two things only — staying true to the idea, and depth.

### The deeper aim — software you can trust and forget about

The fun rests on something quieter: **a floor that does not betray you.** You can
prototype fearlessly only because the substrate will not corrupt your data or fall
over under an edit. So beneath "fun" sits an older aim — **software that does not
fail for software reasons** — and it has a proof of existence.

**The mechanism is mental load.** A game developer's attention is already spent on
the game — the feel, the balance, the content. Every unit the *language* demands to
keep things *correct* — manual memory, lifetime puzzles, null checks,
`try`/`catch`/`finally`, "what if this fails" — is a unit stolen from the creative
work. So an early, generating choice: loft **carries the correctness load itself,
instead of handing it to the programmer.** That one intent produces the design
decisions — ownership is internal ([DESIGN_DECISIONS.md @C79](DESIGN_DECISIONS.md): the
compiler finds a valid free/copy, never a borrow error to answer); a fault degrades to
null and the program keeps running ([@C80](DESIGN_DECISIONS.md): no exception machinery
to get right); null is implicit, not a `Result` to thread. The language holds the
invariants; the developer builds the game. **Fun is what a low correctness-load feels
like from the inside.**

**It is *timing*, not the mere presence of load.** What the principle forbids is load at
the **wrong moment**: at *runtime* (the running game must not stop — @C80's whole job) or in
the *common path* (the ordinary code you write all day). A rare, deliberate **write-time**
acknowledgement — `x as u8` at the point you *choose* to throw bits away — is fine: you are
in the editor, with the headspace, doing it on purpose. The test is **frequency in idiomatic
code**: a well-built library, used as intended, should need **zero `as`**. The archetypal
failure is Rust's `usize` — indexing must be pointer-sized, a toolmaker's memory fact, so
**everyone who writes `v[i]` is forced to cast** (`i as usize`, `len() as i32`) all over the
common path. That is the wrong-moment tax, structural and unavoidable. loft refuses it with
**one integer type and no special index type**: `v[i]` takes any integer, indexing produces
no `as`, and the pointer-width fact stays the *language's* problem. (That is the maker-centric
reason for the one-integer model — [@PLN88](https://github.com/loft-lang/plans/issues/88) —
not just tidiness.)

The IBM midrange machines (System/38, AS/400, today's IBM i) were *loved* by the
people who programmed them, for an unglamorous reason: they did not fail — not the
hardware, and, more tellingly, not the software. A program written in 1988 still
runs unchanged on modern hardware. The database, the language, and the store were
one dependable abstraction — something you could build a business on and then
*forget about*. That is the feeling we lost, and the one to gain back.

That dependability was structure, not luck. The system was **designed, not
assembled**: one team built the OS, the database, the language, and the machine
interface as a single thing, so the seams where modern software breaks — a library
and its caller drifting apart, app objects versus database rows, a dependency three
levels down shifting underneath — mostly did not exist. The machine enforced its own
invariants, so whole classes of failure were *impossible by construction*, not
caught after the fact. And backward compatibility was a contract the maker kept: the
platform never broke its users; the cost of change was paid by the maker, not the
customer.

We lost this without noticing the price. The industry traded **designed
integration** for **assembled-from-parts composition** — for velocity and reuse —
and every glued-on part is a seam, and every seam a way to fail. Modern software is
unreliable in large part because it is assembled rather than designed.

loft's bet is to win that reliability back **without the cage.** The AS/400 bought
its stability partly with lock-in — closed, proprietary, conservative. The hard,
unsolved problem is to keep the dependability of the integrated machine while being
**open, statically typed, and live-editable**: the heap *is* the database, the
language woven through the store, and it still does not fall over.  A loft program is at
once a database-like script that defines how data is stored safely and a technical
description of an algorithm, and the two are deliberately indistinguishable: one notation,
so the programmer never decides which kind of structure a value is
([@C125](DESIGN_DECISIONS_OWNERSHIP.md#c125--the-store-model-stays-simple-performance-work-removes-objects-it-does-not-add-a-second-kind-of-object)),
and the compiler, which knows every type, owner and lifetime outright, chooses the
representation ([APART_VALUES.md](APART_VALUES.md)). (That integration
is the same one the next subsection argues from the live-migration side.) Only one
method earns it, and it is the one this document describes — reliability **by
construction, not by testing**: find the one invariant, enforce it at the
chokepoint, make the bad state *impossible* rather than merely absent. **Goal A**
(soundness) and **Goal E** (predictable memory) are this aim turned into goals;
bug-by-bug is hopeless against this target — you reach it only by retiring whole
classes of failure, one substrate at a time.

And the bet covers more than the lines loft's authors type: a system fails through
what it is *made of*, not only what was written for it — so the **dependency
surface** has to be dependable too, and "assembled from parts" is where modern
software bleeds. loft's answer is a curated C boundary
([BROADENING.md](BROADENING.md) § differentiators #4,
[PACKAGES_C_BINDING.md](PACKAGES_C_BINDING.md)): pure-loft code has memory safety by
construction, and where a library reaches the OS or a mature native library (sqlite,
zlib, libpng, audio, graphics), it binds **one decades-hardened C library per real
need** through `#c` declarations and a thin, inventoried ANSI-C shim
([THIRDPARTY.md](THIRDPARTY.md)), built by the same C compiler `--native` uses rather
than pulling in an uncurated transitive crate graph. Ungrounded C brings C's crash
surface with it, so every native shim stays small, audited, and swept under ASan and
UBSan. History of the retired Rust-crate model: [GOALS-history.md](GOALS-history.md).

The cage was also *unfamiliarity*: the AS/400's gift came in a closed, proprietary
world. So loft wears a modern, Rust-shaped surface — the on-ramp that platform never
had. That surface is the hardest constraint, not the easiest: it constantly tempts
the matching substrate — compiled layout, a borrow checker, serialization as a
separate representation — each of which would quietly kill the integrated,
schema-as-data store the reliability depends on. The long, careful work is holding a
familiar surface over an alien-but-dependable substrate, because the alternative —
rushing to *look* like Rust — *is* Rust underneath, and loses the goal. The years
were not overhead; they were the goal taken seriously.

### The destination is BORING — a tool you notice only when it is missing

"Trust and forget about" has an end state, and it is worth naming because it does not
look like success from the outside: **loft should be boring.** Not impressive, not
clever, not the interesting part of anyone's stack — just a thing that works, reached
for without thought, and noticed only in its **absence**: the moment you go to use it
and it is not there, and you miss it. Until then it should say nothing and get out of
the way.

That is a claim about **maturity, not modesty.** A young tool is exciting because it
is still surprising you, and every surprise is a thing you had to learn, work around,
or repair. Arriving at boring means the surprises are gone. So "nothing interesting
happened" is the report we want, and a release whose headline is *fewer things you
have to think about* is the release that moved furthest.

It follows from the deeper aim rather than being a separate idea. Software you can
forget about is, by definition, software that does not ask for attention — and every
mechanism above is already this principle in another form: a fault degrades to null and
the program keeps running ([@C80](DESIGN_DECISIONS.md)) instead of demanding a handler;
ownership is internal ([@C79](DESIGN_DECISIONS.md)) instead of asking you to prove
lifetimes; the correctness load sits in the compiler instead of in your head. Each one
removes an occasion for loft to be interesting at you.

It binds the **tools**, not only the language, and that is where it is easiest to
violate:

- **Say nothing when nothing needs acting on.** A line that reports everything is fine
  is a line the reader learns to skip — and the day it says something else, they skip
  that too. Silence on success is what makes the exceptional case visible.
- **Never make our roadmap the user's problem.** Plan numbers, phase names and
  not-yet-implemented apologies belong in the code and the plans, never in output. A
  user asking a question deserves the answer, not our backlog.
- **Explain at the moment of failure, not before it.** The full account of what went
  wrong and what to do earns its space when something IS wrong; the same text on a
  healthy run is a lecture.
- **No ceremony.** Banners, progress theatre and self-congratulation are the tool
  making itself the subject.

The test to apply to any surface: *would a user who does not care about loft notice
this?* If yes, and nothing is wrong, remove it.

### Legible cost — you keep the performance-critical decisions

There is a second failure that "does not fail for software reasons" has to cover, and it
is the one that generated loft: code that is **correct at low scale and fatal at
production**. A construction runs fine on a developer's small dataset, then breaks the
day real load arrives — an N+1 access pattern, an unbounded cache, a GC that never paused
until the allocation rate was real. The code was not wrong; it was wrong *at a scale the
source did not reveal*, because the language hid the decisions that determine cost. The
worst case is **interleaved on-the-fly allocation** — objects scattered across the heap as
they are created, invisible until the working set outgrows cache, and *unactionable* even
once diagnosed, because a managed language gives no lever to dictate placement.

So loft draws a line by **performance-criticality**: a performance-critical decision is
never abstracted away — **allocation topology (group related data into one allocation,
split unrelated data into another) stays visible and in the programmer's hands** — while
the bookkeeping that is *not* performance-critical is automated, but **deterministically**
(freeing at scope/owner death, not a tracing collector; a copy by a legible rule, not a
silent deep copy). What loft refuses is *hidden, nondeterministic* machinery — a tracing
GC, a surprise reallocation. This is the layout/cost sibling of **Goal E**: E makes *when*
a value dies match the source; this makes *where* it lives, and *what it costs*, the
programmer's to see and set. The mechanism is [OWNERSHIP_MODEL.md § the control
story](OWNERSHIP_MODEL.md#why-this-shape--the-control-story-makers-call); the realized
speed of it is a `--native` concern (the interpreter's dispatch overhead masks locality),
so today loft lets you *express* the right layout and `--native` turns that into machine
cost.

The same line holds for **safety**: robustness is the compiler's work, not a tax on the
shipped program.  Where a defect can be closed by a fact the compiler has (a binding that is
rebound or not, a store that is one call site's or not), it is closed there, at compile time,
and the generated code carries no check for it.  A run-time check is the last resort, for a
question no static fact can answer; and a check that already exists to buy an optimisation (a
store compare that saves an allocation per loop pass) is kept for that saving, never widened
into a correctness guard that every program then pays for.

And loft hands the programmer **no gun to shoot themselves in the foot with**: no switch, no
library function and no construct makes a program markedly slower somewhere else.  A line far
from the hot code must not change that code's speed — loading a settings file, one `#lock`,
an unrelated import.  What a feature costs is paid where it is used (a loader pays for checking
what it loads) or decided per value by the data's own flow, never by whether the program
contains it anywhere (`@C178`).  Nor does loft ask the programmer to learn optimisation idioms:
the plain spelling is the fast one.  `s += part` in a loop builds the text in place, where
Python taught a generation to collect parts in a list and `join` them, and C to manage the
buffer by hand.  A spelling that is slower than a less obvious equivalent is a defect of the
compiler or the stdlib, fixed there — never a pattern for the programmer to memorise.

### Fixable end to end — the open-source lesson

A production lesson sits under the whole distribution: **almost no tool or library
anyone ever adopted was 100 % reliable or a perfect fit** — JVM stack limits, kernel
NFS locking, database connections going stale in ways the client library never surfaced
(the server unresponsive, the connection dropped, or routing silently switched to
another replication instance) with no quick way to ask whether a given connection could
still be trusted.  What
separated the workable stacks from the rest was never their defect count; it was that
with an open stack you can **write the fix yourself, ship it to your own users the same
day, and file it upstream after** — instead of waiting on a vendor's queue with a
customer on the line.

loft's process is that lesson made structural, at every layer of its own stack:

- **The distribution owns every layer** (lavition → loft → libraries), all public, all
  fixable in-house — and external dependencies are kept few and inventoried
  ([DEPS_INVENTORY.md](DEPS_INVENTORY.md)) so there is no layer we *cannot* fix fast.
- **The default is FIX, not file** (CLAUDE.md § Bug-filing policy): a consumer that
  hits a defect gets the fix, not a ticket — the dogfood split exists so the language
  side repairs on the spot while the consumer keeps building.
- **Anyone can be the fixer** ([BUS_FACTOR.md](BUS_FACTOR.md)): the how-to-fix
  knowledge is in the repo, so "we can fix it ourselves" does not depend on one person.

The obligation runs both ways: when loft's own users hit a defect, they deserve the
same same-day fixability we demanded from our stacks — which is why an open issue is
never carried into a release, and why `hit-by:` names the project waiting on it.

**And this is the real reason for the educational half.** No game creation team should
be forced to work another way: readable libraries and a comprehensible stack are what
make the fix-it-yourself capability TRANSFERABLE — a team that can understand how
things work can fix them and ship their game, instead of waiting on us the way we
refused to wait on vendors.  The teaching corpus (Goal B) is not pedagogy on the side;
it is same-day fixability, handed downstream.  The loop then closes upstream: loft is
**open to all submissions and aids them** — a team's fix is welcomed, reviewed, and
landed ([CONTRIBUTING.md](../../CONTRIBUTING.md), README § Contributing), so the fix
they shipped their game on becomes everyone's.

### Why a language, not a store bolted onto an existing one

A key reason loft is a *language* and not an in-memory data store added to Rust
or C++: **live data-structure migration**. A programmer edits a game's structs
and enums *while the game runs*, and the existing data survives the edit — the
current game stays alive, and as much of its state as possible is preserved.

That capability cannot be added later; it demands that **the value, its in-memory
layout, its stored form, and its serialization are one representation.** A store
bolted onto an existing language cannot give it — for a structural reason, not an
effort one:

- In Rust / C++ / C# a value's layout is the **compiled native layout** — fixed
  offsets and raw pointers frozen into the binary at compile time. The type
  system has no runtime-mutable notion of "the schema"; serialization is a
  *second*, separate representation (serde / reflection) that mirrors the type by
  hand and drifts from it. To migrate live data when a struct changes you must
  serialize out, **recompile** (you cannot redefine a running program's struct),
  and read back — and the recompile *kills the running game*, the very thing you
  were protecting.
- In loft the **schema is data** (`Stores.types` / `Parts`, mutable at runtime),
  the value **is** a self-describing record against that schema (`DbRef`,
  position-independent, name-keyed), and serialization is just reading the
  record. Changing a struct is changing schema *data*; the existing records
  migrate by being re-read through the new schema — name-keyed and lenient,
  **while the game runs**, because no compiled-in layout fights it.

The four things a bolt-on keeps separate — language types, runtime values, heap
layout, wire form — are **one** representation here, and that unification has to
be the foundation; it cannot be added on top. It is the same principle loft2
turns on the compiler's own data (the IR *becoming* store-resident), and it is
what makes lavition's rapid prototyping rapid: iterate the data structures
without losing the test game's state.

**What survives an edit** (the observable form — a name-keyed round-trip through
loft's native serialization):

| edit | survives? |
|---|---|
| add / remove / reorder a field | ✅ — missing→default, unknown→ignored, name-keyed |
| add / remove / reorder an enum variant | ✅ — a removed variant → **null sentinel**, never a wrong variant |
| widen a field's numeric type | ✅ — coercion |
| **rename** a field | ✅ in **two upgrades**: the new name is added and filled from the old while both exist (`name: text = $.label`), the old one dropped in a later release; a one-step rename is refused, never lost ([DATABASE.md § the store upgrade](DATABASE.md#a-changed-definition-the-store-upgrade)) |
| scalar ↔ struct / incompatible type | ⚠️ — defaults |

The principle that governs every extension: **leniency is the feature, not a
hazard** — it is what lets the schema change while old data reads. The only thing
forbidden is silent *wrong* data (a fail-soft that fabricates a plausible value);
silent *graceful* data (a default or a null) is exactly the preservation we want.

The one real gap is **rename**, and the planned mechanism is a **migration
setter** for the old field: a setter named for the *old* field (declaring its old
type, so the parser knows how to read the serialized value) whose body routes the
value to the renamed field — and which also generalizes to retype, split, or
computed migration.  Its *absence* is the signal: an incoming field with no
matching field **and** no setter raises a **warning** (Goal F — the consequence
of the programmer's own rename, free to ignore), so a forgotten rename is never a
*silent* data drop.  loft has no setter concept today, so this is a small new
language feature — its own plan when picked up, out of scope here.

### Minimum syntax, maximum value

loft is, at heart, a **thought experiment: how much value can a *limited* syntax
deliver?** The small surface is not a constraint the language fights — it is the
point. Capability is meant to be **derived from a compact, learnable core** (the
store, the type system, reachability) rather than **added as more syntax**, so the
language a maker must hold in their head stays small while what they can express
keeps growing. This serves the maker-side purpose directly: every keyword the maker
does *not* have to learn is ceremony that never reaches them.

The tell that it is working is when a capability **falls out of the architecture**
instead of needing its own grammar:

- **Three visibility tiers from one keyword.** `pub` plus reachability already
  yields *private* / *sealed* (a value-exposed non-`pub` type — read, but not
  nameable or constructable: the factory pattern) / *public*, with no `sealed`
  keyword to learn.
- **Every keyed collection is a type, not a new syntax.** `hash<T[k]>`,
  `sorted<T[k]>`, `index<T[k]>`, `spatial<T[x,y]>` are one shape over the one store,
  and a spatial range query *reuses range syntax* — `xs[(0,0)..(10,10)]` — rather
  than inventing a query language.
- **The whole fallible-value story is `?` and `??`.** No exceptions, no
  `try`/`catch`; a computation yields a value or `null`, and `??` supplies the
  default at the point of use.
- **A tool as involved as the compatibility check needs no new surface.** A
  library's public API is *already* fully described by `pub` + the type graph, so
  `loft api-surface` derives the whole thing (@PLN102 C1) without adding a keyword.

The design rule this implies: **a feature earns new syntax only when it genuinely
cannot fall out of the core** — prefer deriving it from what is already there (fold
it in — [COMPATIBILITY.md](COMPATIBILITY.md) § Folding), and reach for new grammar
last, not first. The honest cost is **implicitness**: economy can trade an explicit
declaration for emergent behaviour (the sealed tier is *implied* by a signature, not
stated), so the discipline is to keep each derivation **legible** — economy in
service of a maker who can still predict what the code does, never cleverness for its
own sake.

The seven goals below are **foundation goals**: loft must be sound (A), shipped and
clear (B), capable (C), portable (D), predictable (E), friction-free (F), and fast
enough to pull its weight (G). A
crack in the foundation becomes a crack in everything above it. The same bar holds
for the libraries on top — and they are the real end. The shift up is now underway:
the libraries are **extracted, versioned, and installable** through the
[`loft-lang/registry`](https://github.com/loft-lang/registry) (Goal B's structure
floor — see [The two floors](#the-two-floors--what-the-game-work-stands-on)),
so the foundation has largely finished its job. What the libraries do **not** all
meet yet is the next bar up — **per-library quality**: each one, on every target,
good enough to be fun ([LIBRARY_CHECKLIST.md](LIBRARY_CHECKLIST.md): cross-target
parity + the registry `verified` mark). That quality bar — not extraction — is the
work moving up.

### The three designs loft exists to make easy

Most of what loft gains is flair, and it is needed too.  Three designs are the reason the
language exists — the owner's ideas of what should be easy to program, and rare in other
languages:

1. **The `for` loop as a select statement** — a loop that filters, binds and answers in one
   construct (`for x in v if c`, a comprehension), with the loop's own facts read where they are
   asked: `x#index`, `x#count`, `x#first`, `x#last`, `x#remove`
   ([LOFT_CONTROL.md](LOFT_CONTROL.md)).
2. **PEG in the matcher** — `match` patterns that read like grammar notation, never regex, and
   never the only way to read data (@C89, @PLN35).
3. **The flexible iterator** — a cursor is a place every holder shares: a `for` and `next(c)`
   step it, a function handed it takes its parts (`-abc`, `--file <name>`), `c#break` from that
   function ends the caller's loop, and the cursor's type says what it keeps
   (`iterator<T[#count, #break]>`) — `formal/iteration.md` `(I-Cursor)`, `(I-Break)`,
   `(I-Keep)`.

A change that makes one of these harder to write is weighed against that, whatever it adds.

---

## The goals at a glance

| | Goal | In one line |
|---|---|---|
| **A** | Soundness | no silent corruption — now, and across toolchain bumps |
| **B** | Release & legibility | it ships, and the value is legible on contact — libraries readable as the teaching corpus |
| **C** | Capability | real consumers keep building and running |
| **D** | Parity | identical on every OS × backend |
| **E** | Predictable memory | the source is the truth — *surpass Rust here* |
| **F** | Friction-free | the language serves the programmer, never the compiler |
| **G** | Performance | every routine within the bar of its industry reference twin |

All seven point at one destination: **boring** — a tool noticed only in its absence
(§ [The destination is BORING](#the-destination-is-boring--a-tool-you-notice-only-when-it-is-missing)).
Soundness, parity and predictable memory remove the surprises; friction-free removes
the ceremony. A release whose headline is *fewer things you have to think about* is
the one that moved furthest.

The bar covers loft (the foundation, nearly there) *and* the libraries on top
(the real end, which fall short today). Each goal carries a **Check** — something
to run or observe — so progress is measured, not claimed.

---

## North star

**loft is stable when it is correct now AND stays correct as the world changes
underneath it** — new compiler toolchains (the rustc that builds loft, the C compilers
that build its programs), new platforms, new ways consumers
write code. The failure mode we guard against is **latent undefined behaviour
(UB)**: a bug that passes every test on today's toolchain, then shows up as silent
data corruption after a compiler upgrade or on a stricter platform. "Passes today"
is not "stable."

## Stability trumps features

**The rule.** A feature must be needed enough to cover what it costs — and the
cost is counted in the currency that matters here: brittle constructions, bug
surface, and implementation complexity. When the value does not cover the cost,
we **limit the feature**: forbid the expensive shape at compile time with an
error that names the supported path, and keep the cheap shape. Features serve
stability, never the reverse. This is a default to keep in mind, not a hard
line — each cut is recorded in
[DESIGN_DECISIONS.md](DESIGN_DECISIONS.md) precisely so it stays cheap to
reevaluate when a real consumer brings new evidence of need.

**How to apply it.** When a bug investigation reveals that a language shape only
works through fragile machinery — an ownership story with no defined owner, a
parse-order-sensitive decision, a repair per case — ask first: *what programmer
need pays for this?* Consult the dogfood consumers. If every real program is
content with a simpler shape, cut the expensive shape instead of repairing it.
The rejection must hand the user the supported path (Goal F draws the exact
line: an error that **bounds the language** is fine; an error that makes the
user **serve the compiler** is not). Goal E's subtraction principle is the same
move on the implementation side — remove the mechanism rather than guard it.

**Worked example.** [#314](https://github.com/loft-lang/loft/issues/314): a
scalar captured by several closures, one of them mutating it, only worked
through shared heap cells with "first death wins" ownership — refcounting-shaped
complexity with no counter behind it. No consumer needed the shape (the kernel
program that surfaced it preferred a struct, which also makes the sharing
visible in the source). Decision: reject the multi-closure shape at compile
time; the single-closure accumulator — one record, one owner, sound — stays.

**Check.** Every limited feature has a [DESIGN_DECISIONS.md](DESIGN_DECISIONS.md)
entry naming the cost it avoided and the supported alternative, and its
rejection diagnostic is pinned by a test.

## The three engines (all required; none finds the others' bugs)

- **Dogfood — "is loft useful?"** Build real programs in loft (the branch-review
  viewer, the tracker indexer, `lib/markdown`, the games moros/dryopea). Learn
  what the language is missing, fix it, and ship the result. This finds the bugs
  users hit *today*: missing features, awkward ergonomics, feature-interaction
  bugs, design inconsistencies. (See CLAUDE.md § Dogfood loop.)
- **Sanitizer — "is loft safe?"** Use tools to detect UB — Miri, the homegrown
  `stack_align_guard`, and fuzzing — covering bad alignment, use-after-free,
  uninitialised reads, aliasing, and leaks, whether or not the output looks
  correct today. This finds the correct-today, corrupt-tomorrow bugs that
  dogfooding cannot see.
- **The rule-led walk — "does loft do what its rules say?"** Take the formal rules
  ([formal/](formal/README.md)) one at a time, then two at a time where they meet,
  and build probe cells whose answers are computed by hand from the rules, on the
  interpreter and the C backend ([STABILITY_METHOD.md § The rule-led
  walk](STABILITY_METHOD.md#the-rule-led-walk--the-standing-practice)).  This finds
  the wrong answer nothing reports: a program that runs clean, agrees on both
  backends, and is still wrong by the rules — which no consumer notices and no
  sanitizer flags.

These feed the goals: **A** (soundness) is the sanitizer engine; **C**
(capability) and **B** (release) are the dogfood engine; the rule-led walk serves
**A** and **E** (the rules are the stated model); **D** (parity) uses
sanitizer-style differential testing but serves all three.

---

## Goal A — Soundness (no silent corruption)

**Definition.** loft never produces wrong or corrupt results from undefined
behaviour, and stays that way across toolchain upgrades. This is a *continuous*
property: it is met by a sanitizer that keeps running and keeps catching new UB,
not by one clean run.

**Check.**
- `ci.yml`'s per-PR `guard` and `asan` jobs are green on `main` (and on the PR
  under review).
- `cargo test --features stack_align_guard` fires zero times across the whole
  corpus (every test binary, not just `issues`).
- The nightly `miri.yml` gate is green.

Healthy when all three hold *and keep holding* as new code lands.

---

## Goal B — Release & legibility

**Definition.** loft actually **ships** on a regular cadence, and its value is
**clear the moment you meet it** — installable, with a clean starting path — so the
people who would value it *can* find and recognise it. A language that never
reaches a stable release, or that only its authors can run, never gives those
people the chance. Adoption itself is a *result, not a goal* (see Purpose); this
goal is met by the starting path *existing*, not by a user count. The same legibility
governs *developing* loft: everything needed to work on it lives in the repo — the
source, the docs, and the executable skills — so any coding agent can continue it, and
the project has no single point of failure. See [BUS_FACTOR.md](BUS_FACTOR.md).
And it governs the **libraries' own source**: they double as loft's teaching corpus —
an open-source project heads-on, where every part of a library stays as readable as
possible, so a game team can understand it, fix it, and ship — the fixability Purpose
§ *Fixable end to end* promises, made transferable.  What this refuses by name is the "fast pass" pattern (readable code shadowed
by an optimized twin nobody can follow): a slow routine is fixed in the engine or in its
own loft algorithm, and a native rewrite is a recorded per-routine edge case
([formal/performance.md](formal/performance.md) `(Perf-Cure)`).

**Check.**
- A release tag exists within the project's release cadence (`git tag` → latest),
  each with a CHANGELOG.md entry.
- `loft install <name>` resolves and fetches a published library, end to end,
  against the registry.
- On a clean machine, a new user can install loft, run a first program, and `use`
  a library — from the docs alone, with no extra guide.

**A reading, not a target.** Whether anyone outside the project publishes a library
is *observed, not chased*. It tells you the value is landing; it is not a number to
optimise. Removing it as a steering input keeps the work pure (true to the idea,
plus depth — see Purpose).

---

## Goal C — Capability via dogfood

**Definition.** loft keeps gaining the features and ergonomics that real programs
need, and the main consumer programs keep building and running.

**Check** — the consumer build matrix; each row is a command, scored `N/total`:
- the branch-review viewer builds and runs on HEAD;
- the tracker indexer (`make index`) succeeds;
- the `lib/markdown` suite passes;
- the games moros / dryopea build and run against current loft;
- the last release's CHANGELOG has a consumer-driven harvest section.

Never "finished"; it reads as a fraction, and a falling fraction is the alarm.

---

## Useful is not stable — the gap dogfood cannot measure

Goal C's fraction measures *useful*, not *stable*: a consumer exercises only the paths its author walked.  The argument, and how to rank the unwalked cells by how contrived they are, is in [GOALS_USEFUL_NOT_STABLE.md](GOALS_USEFUL_NOT_STABLE.md).

---

## Goal D — Cross-platform + cross-backend parity

**Definition.** loft behaves identically on **ubuntu / macOS-ARM / windows**, on
**64-bit and 32-bit processors**, and across its backends: the **interpreter**, the
**C backend** (`--native`, the compiled standard — every CI test's `--native` runs
it) and **wasm** (`--native-wasm`, `--html`, built through the same C). No result
depends on the platform, the width or the backend. macOS-ARM matters most here: it requires aligned memory reads, so an
unaligned read is a real fault there. A `#width 32` program answers the same on
every backend and every processor ([WIDTH32.md](WIDTH32.md), formal/types.md § The
32-bit regime). The backends are separate implementations of the same language.

**Check.**
- The 3-OS CI matrix (`ci.yml`) is green on `main`.
- A differential run executes one shared set of programs on interpret / native /
  wasm and checks for **identical output and diagnostics** — zero differences.
  Per-backend green is *not* enough; the backends must agree on the same input.
- The 32-bit C sweeps (`scripts/c_sweep.py --m32`, `--riscv32`) agree with the
  interpreter: run by hand until they become nightly jobs
  ([@PLN204](https://github.com/loft-lang/plans/issues/204) S8).

---

## Goal E — Predictable memory (the programmer's model *is* the truth)

**Definition.** The runtime's memory behaviour matches the **plain reading of the
source**: a value's heap memory is freed when its **scope** ends, with **no
exceptions the programmer has to learn**. The model is small enough to hold fully
in your head — write a vector inside a block, and it is freed at the end of that
block, full stop.

This is **different from Goal A.** A program can be perfectly *sound* (no
corruption) and still hold far more memory than the source suggests, because the
runtime quietly keeps it alive. Goal A asks "is it safe?"; Goal E asks "**can the
programmer predict it?**"

**Why it's a goal, and the bar it sets.** The appeal of this kind of control is
that the memory model is small, the source is the truth, and when something goes
wrong the fault is the programmer's — knowable and fixable. Rust buys safety with a
static analysis the programmer must reason about, so debugging often becomes "what
did the compiler decide?". loft makes a different bet: **the compiler places frees at
compile time and verifies its own placement over the IR before the program runs**
([STORE_RECORDS.md](STORE_RECORDS.md)), backed by runtime store guards, with zero
proof obligations handed to the programmer. That lets the *rule* be the whole model.
The aim, stated plainly:

> **On the single axis of safe AND predictable (the programmer stays in control),
> surpass Rust** — not at performance, concurrency, or ecosystem, but here,
> because Rust cannot separate safety from its hidden machinery and loft can.

What makes or breaks it: the **rule the programmer sees stays exceptionless** — "a
value dies when its scope dies". All the cleverness — last-use analysis, reference
handling, deciding slot vs heap — lives **only in the implementation, out of
sight**. The moment the *rule* grows an "except when captured / iterated /
reassigned…" that the programmer must memorise, loft has rebuilt Rust's hidden
complexity in a new form. When loft's behaviour surprises the plain reading of the
source, that is a **loft bug** — never "harmless", never worked around in docs.

**Check.**
- The compile-time store-records checker (`cargo test --release --test ownership_oracle`,
  [STORE_RECORDS.md](STORE_RECORDS.md)) reports zero leaks, double frees, or
  post-free reads across the corpus, derived independently of `deps` and `skip_free`.
- `LOFT_STORE_GUARD=1` is **silent across the corpus** — no block-scoped vector
  store is freed later than the block it belongs to
  ([plans/2-vector-store-watermark/fix-design-store-lifetime.md](plans/2-vector-store-watermark/fix-design-store-lifetime.md)),
  and `#[cfg(debug_assertions)]` enforces `reclaim_guard` in the debug-assertions sweep.

Healthy when the compile-time oracle and the runtime guard both hold corpus-wide *and
keep holding* as new code lands.

---

## The method mirrors the goals

Goal E's law — *the stated model must match reality; a divergence is a bug, fixed
by **removing** hidden machinery, not by adding cleverness* — is also how loft is
**built**, not only what it ships. The same law, one level up, governs our own
reasoning:

- an investigation's stated thesis must match its contents — don't slip an
  unrelated bug's fix into it (that makes the record disagree with what it claims
  to be);
- a bug verdict must match the bug's **verified** shape — don't claim "zero blast
  radius" over code you haven't probed. An unchecked confidence does the same
  thing the old reference count did: it lays a clean story over a reality you
  didn't check.

The edge-probe-first habit and the sibling-bug scope hygiene
([plans/README.md § Edge-probe](plans/README.md#edge-probe-before-fixing--the-lightweight-default-for-lofts-complex-variant-bugs))
are this same rule turned on our own claims. A team that tolerates hidden machinery
in its own reasoning cannot credibly ship a language whose whole promise is
no-hidden-machinery.

One related heuristic: when you hit the same wall again and again, the cause is
usually not your current attempt but an **old conservative mechanism** that was
correct before you had today's information and has outlived the gap it covered (the
store reference count is the model case). The move is to find that old assumption
and **narrow it with what you now know**, not to pile cleverness on top.

### Bugs hide things — clear them before trusting the model

A bug is not just a broken spot. It **hides everything downstream of it**, and —
worse — it can make broken things look fine. Examples are routine:

- a `parallel {}` block that silently did nothing on `--native` made test-80 and
  test-81 *pass* — "the asserts held" hid that native ran no arm at all;
- a read-only-store crash hides what a heap mutation would actually do;
- an over-retained store under the old reference count *never crashes*, so a wrong
  free site looks correct.

So clearing bugs is a **precondition** for verifying Goal E, not a separate task:
you cannot confirm "the model is the truth" through a bug that hides what the
runtime really does. This is why the standing detectors (the sanitizer for A,
`LOFT_STORE_GUARD` for E, a differential backend sweep for D) earn their place:
they turn hidden behaviour into a visible signal, so the model becomes checkable.

### Don't tolerate re-derivation patterns — engineer the class away

Some bugs are not a broken spot but a **broken pattern**: shared state that several
routines each work out *independently*, instead of reading it from one place. When two
of those routines disagree, the result is wrong — yet no single routine is at fault, so
the failure is **silent**. It slips past [Goal A](#goal-a--soundness-no-silent-corruption),
and it often shows up only as a **backend disagreement** — interpret says one thing,
`--native` another ([Goal D](#goal-d--cross-platform--cross-backend-parity)). That
hidden, re-derived state is the same shape of machinery
[Goal E](#goal-e--predictable-memory-the-programmers-model-is-the-truth) removes from the
memory model: a counter or convention that quietly decides an outcome the source never
names.

Three examples from loft's own internals:

- **variable slots** — slot numbers were once worked out per pass; two passes could
  land on different numbers and collide.
- **the store reference count** — a hidden counter, not the scope, decided when a value
  died (removed in plan-57; see [GOALS-history.md](GOALS-history.md)).
- **native pre-evaluation identity** — the collect walk and the emit walk each
  re-derived a hoisted sub-expression's name from a codegen counter, and disagreed when
  the counter drifted (the `PreEvalSet` work; see
  [COMPILER.md § Synthesised-identity stability](COMPILER_PARSER.md#synthesised-identity-stability--the-counter-coupling-hazard)).

When we find a pattern like this we do **not** tolerate it. Tolerating wears four
respectable disguises, and we refuse all of them: **patch one site** (the siblings stay
broken); **add a workaround or a guard** (a new rule someone must maintain — itself fresh
friction, against [Goal F](#goal-f--friction-free-surface-the-language-serves-the-programmer-not-the-compiler));
**file it for later** (you re-pay to re-derive the scope you understand right now); or
**add an assertion and move on** (both derivations stay alive, so it returns).

We engineer the **class** away, on the same four-step arc the slot and reference-count
work used:

1. **Observe** the brittleness — name the state being re-derived, and the silent failure
   it causes.
2. **Reify** it — give the state one explicit home (the slot table; `PreEvalSet`), so the
   implicit thing becomes a value you can hold and inspect.
3. **Prove coverage** — check that *every* routine can be served from that one home,
   **without changing behaviour yet**. This is a gate, not a courtesy: cutting over before
   coverage is proven breaks the one consumer that cannot yet read from it. A standing
   detector that reports the remaining gaps (`LOFT_STORE_GUARD` for memory; the pre-eval
   drift report for identity) is how this stays measurable.
4. **Cut over** — the routines *read* the one home, and the second derivation is
   **deleted**. The class is gone only when nothing re-derives the state, because then
   there is nothing left to disagree.

The definition of done is step 4: until the second derivation is deleted, the bug can
come back. Making the hidden state **visible** (steps 1–2) is diagnosis; making it the
**only** state (step 4) is the cure — the constructive form of Goal E's law that a
divergence is fixed by *removing* hidden machinery, not by adding cleverness.

#### The largest instance — the two backends, and where the arc must stop at step 3

The biggest re-derivation in the whole project is the **interpreter vs the native
backend**: two implementations that each derive "what this program means" from the same
IR. Its silent-failure symptom is exactly [Goal D](#goal-d--cross-platform--cross-backend-parity)
backend divergence — interp says one thing, `--native` another, no error. The pattern is
*fractal*: #272 was a tiny re-derivation **inside** native (collect vs emit, pre-eval
identity from a counter) that surfaced as a full parity break (`inline=true` vs `false`).
The small disagreement *was* the large one — fixing the sub-derivation restored parity.

The **native-library work** (`@PLN11` "Data as a store" + store-backed IR; the @C71
shared-store dispatch in [NATIVE.md § N9](NATIVE.md#n9--native-library-shared-store-dispatch-c71))
is this same arc applied to the substrate, not a one-off fix:

- **Reify** — data and the IR *become a store*, one substrate both backends index into,
  instead of each holding its own representation.
- **Cut over** — a native library and its interpreted caller share **one** store, not two
  copies kept in sync. The N9 open item *"binary schema, no source re-parse"* is the same
  move: re-parsing source to recover a library's types is a second derivation of the
  schema; the binary schema is the reified single truth both sides read.

But here the arc **cannot reach step 4 at the top level**: the two backends are
deliberately separate implementations (the interpreter for instant startup/debug, the
C backend for `--native`, `--native-wasm`/`--html`, Android, and ESP32 — Goal D, `@C170`), so
"make native read the interpreter's execution" is impossible *by design*. This is exactly
the case the arc's fallback covers — *when you cannot delete the second derivation, make
its violation loud.* That is what the **differential backend sweep** is (Goal D's Check:
"identical output and diagnostics — zero differences"): the standing detector for the one
re-derivation we are forced to keep. So the native-library work and this principle are one
effort from two directions — **every piece of shared state reified into one truth (one
store, one schema, one IR, one node-identity) is one fewer place the backends can silently
disagree**, shrinking the irreducible remainder down to just the execution strategy, small
enough that the differential sweep can actually guard it.

---

## Goal F — Friction-free surface (the language serves the programmer, not the compiler)

**Definition.** No syntax, annotation, or blocking error exists just to feed the
*compiler's* analysis. The programmer writes what expresses intent. The compiler's
internal needs — lifetime tracking, confinement proof, slot assignment — are the
**implementation's** problem and stay invisible. When the compiler cannot prove
what it wants, it **takes the cost itself** (a missed optimisation, a copy, a postponed
feature); it does **not** hand the programmer a form to fill in. Warnings are the
one allowed channel: they describe the consequences of the programmer's *own*
choices, and they are **free to ignore**.

**Why — the Rust grievance, stated plainly.** Rust bought safety by pushing its
analysis onto the syntax: `'a` lifetimes, `move`, turbofish, `Pin` — ceremony that
serves the borrow checker, not the author. Once that syntax ships, it cannot be
removed; Rust's long-running ergonomics effort shows how hard that is to undo. loft
refuses the first step: **rather miss a feature than add friction.** This is paid
for by Goal E's bet — **the compiler proves its own store placement over the IR**
([STORE_RECORDS.md](STORE_RECORDS.md)), rather than asking the user for a static
proof. No user-side proof means **no proof obligations to put on the syntax**. E
removes the machinery from the *model*; F removes it from the *syntax* — the same coin.

**The program is presumed right.** Code is the programmer's expression of intent, so loft
assumes it is correct and makes it work.  A refusal is justified only when the construct cannot be
implemented SOUNDLY — never because the implementation finds it inconvenient, and never because an
internal representation made an exception easier.  Three decisions are this rule applied: a link to a
stored tuple works like a link to a struct, because the rule that refused it rested only on how
tuples were stored (`(B-Ref-Lvalue)` holds for every place); a type the program defines wins over a standard-library type of the
same name wherever it is written (@C101); and a type a `pub fn` hands out is usable by its
caller without extra ceremony, while nothing else leaves its file without `pub` (@PLN187).  Before
shipping a refusal, ask *can this be implemented soundly?* — if it can, the refusal is the defect.

**The friction test.** For any syntax or error, ask: *does this serve the
programmer or the compiler?*
- a type on a signature (documents intent), a warning about an unused value (the
  programmer's choice, ignorable) — serves the programmer: **keep**;
- a lifetime annotation, a `move`, a "restructure it so I can prove it" error —
  serves the compiler: **refuse** — infer it, default it, or drop the feature.

**The natural form is the canonical form — and so the optimised one (owner, 2026-09-15).**
F has a performance half.  The programmer is not assumed to know the store model
inside — that a record returned from a call lives in a hidden buffer, that a first
bind copies, that a field assigned from a local copies again — so the most natural
spelling of a program (*build a record, return it, put it in a field*) is the
CANONICAL spelling, and the compiler owes it the efficient code: it determines the
temporaries itself and removes them.  A consumer that rewrites its parser around the
store model to make fewer objects has been handed a form to fill in, which is the
friction F forbids wearing a performance hat.  The drawing library's `parse` row is
the measurement (@PLN164): thirteen lines of the natural style cost a dozen store
lifecycles and four deep copies per line, none asked for by the program.
**This is not a licence to optimise every path under the sun.**  The test is put to
each spelling FIRST — *is this natural to write, the form a programmer reaches for
without knowing the store model?* — and the compiler's effort goes to the spellings
that pass it.  A contrived spelling keeps today's correct, slower code and is
DEFERRED with its case written down, which is the ordinary state of most cases at
any moment and never a defect; the natural ones are few and are where the whole of
the gain sits.

**Missing a feature is the preferred side — and is not the same as friction.**
Refusing an operation the language **cannot do safely** (the unsound-capture error
in `parallel{}` → "use `for par`") is *missing a feature*, not pushing work onto
the user. It says "this isn't available yet, here is the supported path" — never
"annotate X so I can allow it." The line is exact: an error that **bounds the
language** is fine; an error that **bounds the user into serving the compiler** is
the friction F forbids.

**Grounding.** F's deeper reason is the [Purpose](#purpose--what-loft-is-for) — *do
the hard plumbing so it is fun to pick up*. That makes friction **fatal, not
cosmetic**: a Goal-F violation means the plumbing isn't finished, so whoever picked
it up gets a *fight* instead of fun, and leaves. The crawler dogfood made this
literal — its "survival guide" of store-lifetime workarounds (C1/C3/C4/C18 →
[loft#248](https://github.com/loft-lang/loft/issues/248)) *is* the plumbing not yet
done.

**Check.** No feature design ever reaches "…and the user must write X so the
compiler can Y." When it does, the *feature* is wrong, not the user — infer X,
default it, or cut it. The store-confinement analysis is the worked model: zero
user-facing surface, and a **silent fallback** to a higher watermark when it cannot
prove confinement — the programmer never learns the analysis exists.

**F extends to the OUTPUT, not just the syntax (user-stated, 2026-07-31).** Friction
is also every line a tool prints that the reader did not need. So the same test governs
what a command SAYS: silence when nothing needs acting on, no plan numbers or
not-yet-implemented apologies aimed at users, the full explanation reserved for the
moment something is actually wrong, and no ceremony. A tool that reports its own good
health teaches people to skip the line where it eventually reports the opposite.  See
§ [The destination is BORING](#the-destination-is-boring--a-tool-you-notice-only-when-it-is-missing).

**F beyond the compiler — the engine takes the fastest path (user-stated core
value, 2026-06-10).** The same test governs the whole lavition surface, not just
syntax: *we do not bother the developer with details where they don't help/aid
them* — and no developer wants slow network traffic, so speed is never a knob.
The engine-host transport stack is the worked model (@PLN18 05a): the kernel
negotiates UDP per client *inside* the WS handshake (an `X-Loft-UDP` response
header — no loft code on either side touches it), `sync_send` rides the fastest
path that client supports, web pages stay on WS from the very same call, and a
silent keepalive timeout falls the path back — meaning-code never branches on
transport. The bulk channel (05c, parked) applies it one level deeper:
broadcast vs unicast vs WS is **measured per seat** and picked automatically.
The pattern generalizes: defaults = the fastest correct path; what surfaces is
read-only introspection (`udp_bound`), never a switch the developer must set to
get speed.

**Relation.** F is **orthogonal** to the useful → safe → predictable axis: it limits
the user-friction cost of delivering any of A–E. It is closest to E (both keep
hidden machinery from leaking out), but E guards the **memory model** while F guards
the **whole syntax** — and, per the paragraph above, the engine surface too.

---

## Goal G — Performance (every routine pulls its weight)

**Definition.** loft is a **fast implementation**, measured — not against its own
previous release, which compares to nothing outside the project, but against
**reference implementations in industry-standard languages** (pure Rust; C#
admissible).  Every public routine of the stdlib and of a shipped library keeps its
native time within a stated per-class bar of its reference twin, on a fixed workload
whose lanes are proven output-hash-equal before any comparison is admitted.  The
contract is [formal/performance.md](formal/performance.md) (`Perf-Like` /
`Perf-Weight` / `Perf-Twin` / `Perf-Cure`); the model harness is the drawing
library's `bench/` (loft#1426), and @PLN158 generalizes it.

**Scope.** This is a *within-the-bar* goal, and it amends nothing in Goal E's axis
statement: loft does not claim to surpass Rust at performance — it claims not to fall
behind the industry by more than the stated bar, per routine, measured per release.
And the CURE discipline is what keeps G from eating B: the twin measures and never
ships, so getting fast never costs the libraries their readability.

**Check.**
- `make release-checklist` → `M-perf-pass` read on the cycle (the per-library
  `bench/compare.py` tables, hashes agreeing, ratios within the bar).
- `python3 scripts/rule_tags.py check` green with `formal/performance.md`'s
  deviation count shrinking — each `D-perf-n` names a routine class below the bar.
- `make profile` attribution on any flagged routine: a loft hot loop matching its
  reference's is an ENGINE deviation (like D-perf-1), never a library rewrite.

**Relation.** G is the measured half of Purpose § *Legible cost*: that section keeps
performance-critical *decisions* in the programmer's hands; G keeps the *implementation
underneath* those decisions competitive, so a maker who did everything right is not
slow anyway.

---

## The two floors — what the game work stands on

The dogfood loop sets the agenda (CLAUDE.md § Dogfood loop): the games and the consumer
libraries are built while the two floors under them are raised, and a gap a consumer finds
is fixed in the language.  It resumes project by project: a consumer first validates its
state against the C backend, then, where it can, its performance there.  The floors are the two bars a game rests on, each with an explicit
bar tied to what a game actually needs, not "all of A" or "all of B", so neither grows
without end:

**Soundness floor — cleared when:** the sanitizer gate is green on `main` **and**
  the Miri/ASan set covers the surfaces the games use (eval stack, store
  claim/copy/resize, vectors, fn-refs, text). *Not* "every Goal-A coverage leg
  shipped."
  **Where it stands:** the floor's own Check (the nightly sanitizer gate) and [STABILITY_ROADMAP.md](STABILITY_ROADMAP.md).  Dated readings: [GOALS-history.md](GOALS-history.md).
- **Structure floor — cleared when:** the libraries a game depends on (graphics,
  game_client / game_protocol, server) are extracted, installable, and
  version-stable through the registry. *Not* "the whole package toolchain
  polished."
  **Where it stands:** the registry's nightly `registry-validation` gate — every package leg green means `installable` is a working artifact, not just resolve + fetch.  Dated readings: [GOALS-history.md](GOALS-history.md).

Once both floors read true, the work above them is raising each library to the
**per-library quality bar** (cross-target parity + `verified`,
[LIBRARY_CHECKLIST.md](LIBRARY_CHECKLIST.md)) — a Goal-C-and-up concern, not a
foundation floor.  Until the soundness floor reads true, A stays the foundation work
*because* C and D asked for it.

---

## How the goals relate

```
       useful ───────────► safe ───────────► predictable
   C (capability)      A (soundness)      E (predictable memory)
   B (release)         D (parity)             the programmer's model
        │                                     is the truth
        └── sets the agenda, standing on the soundness floor (A)
            and the structure floor (B)

   F (friction-free surface) ── orthogonal: the user-friction cost
        of delivering any of A–E must stay near zero
   G (performance) ── orthogonal: each routine within the bar of its
        industry reference twin, without costing B's readable libraries
```

Dogfood makes loft *worth using*. The sanitizer makes it *safe to keep using*. Goal
E makes it *predictable to reason about* — safe is not enough if the programmer
cannot hold the memory model in their head. A (*no corruption*) and E (*no
surprise*) are different properties: Rust achieves the first but not the second, and
separating them is where loft aims to surpass it. Goal F sits across all of them:
each of A–E must be delivered **without billing the programmer** in syntax or proof
obligations.

## See also

- [CLAUDE.md](../../CLAUDE.md) § "Development cadence — the dogfood loop" — Goal C.
- [plans/finished/53-sanitizer-ci-lever/](plans/finished/53-sanitizer-ci-lever/README.md)
  — Goal A: the sanitizer lever and the stack-alignment work.
- [plans/53-program-level-fuzzing/](plans/53-program-level-fuzzing/README.md)
  — Goals A/D: program-level fuzzing feeds both the UB sweep and the cross-backend
  differential.
- [plans/54-sanitizer-coverage-expansion/](plans/54-sanitizer-coverage-expansion/README.md)
  — Goal A continuing: remaining sanitizer-coverage items.
- [plans/2-vector-store-watermark/fix-design-store-lifetime.md](plans/2-vector-store-watermark/fix-design-store-lifetime.md)
  — **Goal E**: the predictable-memory fix design + `LOFT_STORE_GUARD` detector
  (free a vector store at its scope, decoupled from the slot).
- [lib_plans/12-library-extraction/](lib_plans/12-library-extraction/README.md) — Goal B's structure floor: the package-ecosystem extraction.
- [PKG_REGISTRY.md](PKG_REGISTRY.md) / [REGISTRY_SUBMIT.md](REGISTRY_SUBMIT.md) — Goal B's registry on-ramp.
- [API_SURFACE.md](API_SURFACE.md) — Goals F + B at the named-API level: verifying the language/stdlib **and** the libraries for dup/confusable/undocumented/footgun functions ([LIBRARY_CHECKLIST.md](LIBRARY_CHECKLIST.md) is the per-library bar).
- [ROADMAP.md](ROADMAP.md) / [PLANNING.md](PLANNING.md) — feature backlog feeding Goal C.
