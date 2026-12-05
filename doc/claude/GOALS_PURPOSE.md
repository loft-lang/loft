<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# GOALS — what loft is for

This document answers *why loft exists*: the drive behind every layer, the deeper aim of
software you can trust and forget about, the boring destination, and why every layer must
be fixable end to end.  It is the full text behind [GOALS.md § What loft is
for](GOALS.md#what-loft-is-for); the language's own shape (why a language, how little
syntax) is in [GOALS_LANGUAGE.md](GOALS_LANGUAGE.md).

---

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
made on two things only — staying true to the idea, and depth.  The owner's own reason for
the language and the engine, in the owner's words:
[LAVITION_GOALS.md § Why it is built](LAVITION_GOALS.md#why-it-is-built-in-the-owners-words).

## The deeper aim — software you can trust and forget about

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
is the same one [GOALS_LANGUAGE.md § Why a
language](GOALS_LANGUAGE.md#why-a-language-not-a-store-bolted-onto-an-existing-one) argues
from the live-migration side.) Only one method earns it, and it is the one
[GOALS_METHOD.md](GOALS_METHOD.md) describes — reliability **by
construction, not by testing**: find the one invariant, enforce it at the
chokepoint, make the bad state *impossible* rather than merely absent.
**[Goal A](GOALS_SOUNDNESS.md#goal-a--soundness-no-silent-corruption)**
(soundness) and **[Goal E](GOALS_MEMORY.md)** (predictable memory) are this aim turned into goals;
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

## The destination is BORING — a tool you notice only when it is missing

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

## Fixable end to end — the open-source lesson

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
refused to wait on vendors.  The teaching corpus ([Goal B](GOALS_RELEASE.md)) is not
pedagogy on the side; it is same-day fixability, handed downstream.  The loop then closes
upstream: loft is
**open to all submissions and aids them** — a team's fix is welcomed, reviewed, and
landed ([CONTRIBUTING.md](../../CONTRIBUTING.md), README § Contributing), so the fix
they shipped their game on becomes everyone's.
