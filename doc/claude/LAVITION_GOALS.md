<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# LAVITION_GOALS.md — what lavition is for, and the goals that serve it

Our own games are the proof, and that is their point now: crawler is "the proof and the
forcing function, not the product", and "The game is there for the engine and the libraries
behind it".  The proof is for us and for the outside world: "It proves what loft/lavition
can do for them."  Releasing them comes later: "Eventually I want to release games too."
The goal they prove is the game **someone else** makes on the libraries and the editor: a
small team, or one person.

This page is a variant of loft's [GOALS.md](GOALS.md): the same aim one layer up, and seven
goals A–G, each varying the loft goal that carries its letter, each with a Check.  A Check
stays the same over time; its result does not.  This is a multi-year project, so a goal does
not describe what is built, and many results read "not yet".

Sentences in quotation marks are the owner's, copied from the documents that
[GOALS_STACK.md](GOALS_STACK.md) links; the other wording is this page's.  Why the stack
exists, argued in full: [LAVITION_VISION.md](LAVITION_VISION.md).

## Why it is built, in the owner's words

**The summary.**  "To bring the games I love to this age. An arcade game did not took 6 years
for a big studio to create or an investment of 150 million."  That is why the owner spends
this much time on it, and the paragraphs below are its parts.  The measure it sets is the
arcade game's own: a few people and a short time.  Its Check: what a game of this kind costs
to make on the stack, in people and in months, read against that measure and not against the
"roughly four hundred people six years" the vision cites
([LAVITION_VISION.md § The problem](LAVITION_VISION.md#the-problem)).

"My selfish reasons to create this language and engine is not monetary. But to get to play
the games that get possible by this. I want arcade style games in 3d that have the complexity
and puzzles of the early games like Repton and Zangband but brought into the current reality
with the benefits of our time."

loft stands on the same ground: "The fun is the point in itself, not a way to attract a
crowd", and adoption "is a result, not a steering input"
([GOALS_PURPOSE.md](GOALS_PURPOSE.md#purpose--what-loft-is-for)).  The statement also names
the games the stack is first held against: arcade in style, in 3D, with the depth of puzzle
and of system those two had.  "That line is already visible in the game projects I started
here."  Its Check is the plainest on this page: such a game exists, and the owner plays it.

The two games named are the two ways a world comes to be.  Repton's levels are puzzles made
by hand; Zangband's dungeons are generated.  The stack holds both: a world authored by hand
and a world derived from a model.  Both games also play by discrete rules, and a lattice
holds a discrete rule exactly.

What the picture is for follows from it: "my personal least concern is photo realistic
imaging. I get a lot of joy out of architecture but that still can be achieved with 16x16
tiles."  The worth is in what is built in the world, and not in the fidelity of the image.
The vision says the same of the stack: "Not a photorealism project"
([LAVITION_VISION.md § What this is not](LAVITION_VISION.md#what-this-is-not)).

And the architecture is a place, not a picture of one: "it is possible to have it as a photo
in the background, but I want to live inside it. Walk the arched stairs, under the realistic
bridges, between the pillars. Looking up at the high vaults."  So a building is geometry at
the player's own measure, all of it reachable.  This is why real dimensions are the default
and why a house is verified by walking it.  Its Check: a player at eye height climbs the
stairs, passes under the bridge and between the pillars, and looks up at the vault, and
nothing in view is a flat picture standing in for a building.

The play acts on it too: "living in it becomes even more profound as soon as gameplay is
also interacting with it. So boulders come rolling down the stairs, water flows through
canals and viaducts, smoke lingers along the tall structures. A game can even allow gliders
through them."  So the geometry the player sees and walks is the one everything else in the
game reads; no second model is made by hand for what rolls, flows, drifts or flies.  Its
Check: a boulder let go at the top of a stair rolls down that stair; water put in a canal
follows it over the viaduct; a glider passes the arch it fits through and is stopped by the
one it does not.

**The crux.**  "all of this should not land in the hands of a big studio with thousands of
developers. Those will not create those games at all, they are not viable as an investment
on that scale."  So these games are made by a small team or they are not made.  That is why
"The goal is small teams", and why Goal G is about more than cost: a world a small team
cannot afford is a game that does not exist.  The vision gives the other half, that such a
world "currently costs a studio"
([LAVITION_VISION.md § The problem](LAVITION_VISION.md#the-problem)), and its Check: "Two
people produce a world with the reactivity people praise big-studio games for".

**Where the hard part is.**  "it is not about processor speed, the amount of memory it takes
that this is a hard problem. It is about the algorithms your need and the in memory
structures that are far beyond what a typical game uses."  So the work of the stack is those
two things, and each has its layer: the structures are why loft is a language with its own
store ([GOALS_LANGUAGE.md](GOALS_LANGUAGE.md)), and the algorithms are what the libraries
hold, done "once, properly", to "hand it over".  A small team cannot build either beside its
game, which is the crux again.  Its Check: a game's own source holds no world algorithm and
no in-memory structure that a second game would need; what it needs of those it takes from
loft and the libraries.

## What lavition is for

One drive runs through every layer, and it is loft's: **do the hard plumbing yourself,
deeply, so someone else can just pick it up and have fun.**  loft is built from the maker's
side of the screen and carries the programmer's concerns out of sight.  lavition does the
same with the modeller's concerns: the tools, the asset pipeline, and the volume of content
a world needs.  The maker starts from what they can already do, which is draw a simple
picture and stack blocks, and thinks about the game.

- **A thing is done when picking it up is fun** — not when it is feature-complete.
- **The goal is small teams.**  "Everything is judged by whether it hands them a hard part
  already solved."  It gives "rapid prototyping for senior developers" and "freedom to
  beginners".
- **A world that does not fail for world reasons.**  The libraries carry the load of keeping
  a world correct: "Exact, not approximate", "Measured, not eyeballed", "Falsifiable, with
  negative controls".  They ask the maker only at the right moment, while editing: "the
  editor refuses at authoring time", and the running game is never stopped by it.
- **No tool to learn or to buy.**  "Everything here is to prevent game developers to have to
  learn new tools or to buy them".  Outside tools stay welcome: "if they want they can use
  those and we should be able to load them too."  One thing is left to learn, and it is ours:
  loft.  A game with rules of its own is written in it, so what loft is like to learn is part
  of this goal ([§ What the goals stand on](#what-the-goals-stand-on)).
- **Depth in the derivation, shallow at the interface.**  The maker does not learn how a
  derivation works in order to use it, as "the player must never have to learn the model to
  play the game".
- **Separable and fixable end to end.**  The stack is "each layer usable without the ones
  above it"; "No first-class project owns a library"; a built game ships without the editor.
- **A world, with the fewest kinds of thing.**  A world has two sources: blocks in a hex
  grid, in layers, and images.  What the maker edits, what is stored and what the game reads
  are one representation, so a world survives being edited while it runs.  Detail is not a
  third kind: it is "smaller versions of in world structures placed on top or inside the
  meshes in a lower scale and possibly a rotation."  A new kind of content earns its place
  only when it cannot be made from these.

## The simple input is the full input

- **The plain drawing is the good one.**  "we use maximally what is possible from (simple)
  2d art and build our world from that origin."  The maker learns no pipeline idioms; a
  drawing that gives a worse world than a less obvious equivalent is a defect of the
  libraries, fixed there.
- **The default is correct.**  "Real dimensions by default. A game may stylise deliberately;
  the default it departs from is correct."
- **The maker's decisions stay the maker's.**  What the world is, how it looks and where
  things stand are decided by the maker.  What is derived is the volume.

## The goals

Each goal is a promise and a **Check**: something to run or to observe, with a result that
passes or fails.

| | Goal | Varies loft's | Promise | Check |
|---|---|---|---|---|
| **A** | Exactness | A, soundness | no wrong world passes unseen.  What stands is exact: nothing is approximated, nothing is lost, and two pieces never take the same place.  What moves is determined: the same input gives the same result | every gate on geometry holds by equality, with no tolerance: a form drawn into cells and rebuilt is byte-equal, and each of the 12 orientations of a stencil is exact.  What moves replays byte for byte.  Every gate has a control: corrupt its input and it turns red |
| **B** | Pick-up and legibility | B, release | a maker starts from the published documents alone, and the libraries stay readable as the place to learn from | on a clean machine, with those documents only: install, a world on screen, an edit to it.  The editor opens in a browser with no install.  Each library carries the registry's `verified` mark |
| **C** | Capability | C, capability | games of different kinds keep building on the same libraries, and no shared library has one caller | the consumer matrix, read as `N/total`: each game builds and passes its own tests on the current libraries and loft.  Per library, the number of projects that use it, where one caller counts as not shown |
| **D** | One world on every machine | D, parity | "One geometry for every machine.  A small machine may restrict the camera and the movement; it does not get a simpler world" | each library's tests pass on the interpreter, the C backend, the browser and a 32-bit machine.  One world document gives byte-equal geometry on each, and the same input twice gives the same bytes |
| **E** | What you made is what is there | E, predictable memory | the maker's model is the truth: what is edited is what is stored and what the game reads, and an edit shows in the running world | edit, save and load is byte-equal.  Pointing at any drawn face names the block, the pixel or the placed structure it came from.  An edit to a block or an image shows in the running game with no restart and no lost state.  No file in a game's repository is regenerated by hand after an edit |
| **F** | No tool to learn or to buy | F, friction-free | no tool, file format, annotation or skill exists to feed the libraries; the drawing is presumed right | no design reaches "the maker must do X in tool Y so the libraries can Z".  A census of a game's sources, and of the programs its build runs, finds text, plain images and loft only.  A model made in an outside tool loads |
| **G** | A world a small team can afford | G, performance | the content bill grows with mechanisms, not with headcount: "Match capability, not volume" | in a game, the world grows by placing, not by making: per release, count the files made by hand and the things placed in the world.  The first does not grow with the second |

All seven point at one destination, the one loft names for lavition: *the engine where the
hard parts are already done.*

## North star

"Anyone can write a generator; the question is whether you can *trust* it enough to build
on."  A building placed by hand and slightly wrong is nudged; a generator slightly wrong "is
wrong ten thousand times, in ways nobody can see and nobody can nudge".  So passing today is
not the bar: "Tested is not correct."

## Exactness trumps reach

This is loft's [stability trumps features](GOALS.md#stability-trumps-features), one layer up.
What the model cannot hold exactly is refused at the editor's door, with the supported shape
named, and never approximated.  "Over-engineer only where others build on it."  The stack is
"Not a general-purpose engine", and "That narrowness is why the parts can be exact."

Exact is the promise for what stands.  For what moves (a boulder, water, smoke, a glider)
the promise is that it is determined, and hexbody's
[SPEC.md](https://github.com/loft-lang/hexbody/blob/main/SPEC.md) sets both limits: "derive
the consequence, never simulate the impulse", and "same input → **byte-identical** result".

## How the goals are worked

Three engines, all required, none finding the others' faults:

- **The games** ask whether it is useful, and show it: to us, and to a maker outside who
  wants to see what the stack can do for them.  "A library nobody has shipped a game with is
  a hypothesis", and "A package extracted against one caller has been shown nothing."
- **The gates, each with its control,** ask whether it is exact.
- **The owner's walk** asks whether it is right: whole houses, seen from where a player
  stands.  A piece goes "in a library, verified, then in the game", and skips no stage.

The stack is itself more work than a small team's, and it is made by one owner with agents.
The agents produce, and the gates measure what needs no eye.  The owner's walk is the scarce
one of the three, so it is spent only on what an eye must judge.

## What the goals stand on

**The language floor.**  loft is the one thing a maker has to learn, and the work on its
edge cases is for that: "I want a language that fully feels logical and still has no runtime
mechanics that hide problems and introduces performance problems."  The sentence holds three
of loft's own rules at once: the programmer's model is the truth
([Goal E](GOALS_MEMORY.md)); a divergence is fixed "by **removing** hidden machinery, not by
adding cleverness" ([GOALS_METHOD.md](GOALS_METHOD.md)); and robustness "is the compiler's
work, not a run-time tax"
([GOALS.md § No gun to shoot yourself in the foot with](GOALS.md#no-gun-to-shoot-yourself-in-the-foot-with)).
So an edge case is closed by a rule that feels logical and is settled when the program is
compiled, never by a check that runs with the game.

Two things keep the learning short: "That should soften the learning curve, and its syntax
is already derived from the currently most popular languages."  A language with no surprises
has less to learn, and its surface is one a programmer has seen before: loft's purpose calls
that surface "the on-ramp" ([GOALS_PURPOSE.md](GOALS_PURPOSE.md)).  Its Check is loft's Goal
B: a new user starts from the docs alone.

A wrong answer in loft is also wrong in every library above it, so
loft's own floors ([GOALS.md § The two floors](GOALS.md#the-two-floors)) come first.  The
part that weighs most here is linked structures: trees, lists and the links into them,
since the in-memory structures are where the hard part is.  Its Check: the link matrix
reads every cell right on both backends,
`LOFT=<binary> python3 doc/claude/plans/236-feature-crossings/probes/p3-field-links/link_matrix.py run`
and the same with `--native`.

**What each goal hangs on.**

| Goal | Reached by | Hangs on |
|---|---|---|
| the owner plays the arcade game of [§ Why it is built](#why-it-is-built-in-the-owners-words) | our own work | the language floor; detail at small scale being read by the play, not only drawn |
| the proof for the outside world | the first row | nothing more |
| others ship a game on it; "Two people produce a world with the reactivity people praise big-studio games for" | not by our work alone | the behaviour layer, which the vision lists as unbuilt; and adoption, which "is a result, not a steering input" |

## Where a Check is run today

A Check with no line here is run by hand.

- **A, D** — every library's own tests, on the interpreter, the C backend and, where its
  manifest claims it, `--width 32`, plus a WASM cross-build: `library-ci`, from loft's
  `.github/workflows/library-ci-reusable.yml`.  The round trips are tests there
  (`hex_field/tests/02-hex-doc.loft`, `hex_form/tests/01-hex-form.loft`), as are the
  stencil's orientations (`hex_field/tests/04-stencil.loft`).
- **A** — the invariants with "control that must fire", in hexbody's
  [SPEC.md](https://github.com/loft-lang/hexbody/blob/main/SPEC.md); for a guard in loft,
  `make falsify` ([GUARDS.md](GUARDS.md)).
- **B** — the `verified` mark: [LIBRARY_CHECKLIST.md](LIBRARY_CHECKLIST.md).  The editor in a
  browser: the page lavition's
  [README](https://github.com/lavition/lavition/blob/main/README.md) links.
- **C** — the published libraries against a loft change: `scripts/revalidate_libs_local.sh`
  ([REVALIDATE_LIBS.md](REVALIDATE_LIBS.md)).  The games: the consumer build matrix of
  loft's own Goal C ([GOALS_DOGFOOD.md](GOALS_DOGFOOD.md)).
- **The owner's walk** — the house review of tile-world-game's
  [LIBRARY_MOVE.md](https://github.com/loft-lang/tile-world-game/blob/main/LIBRARY_MOVE.md).

## How you would know it worked

The end state is four observations, in
[LAVITION_VISION.md § How you would know it worked](LAVITION_VISION.md#how-you-would-know-it-worked).
The goals A–G are what is measured on the way there.

## Open

OPEN: 2

1. **The order of work is recommended, not ruled.**  The recommendation: the first game the
   owner wants to play sets the order, with the language floor first; the modding
   abstraction, the behaviour layer and sessions of many players stay goals without a
   schedule.
2. **How small-scale detail takes part in the play is not read.**  The Check under *The play
   acts on it too* needs stairs, canals and arches that are made of small-scale detail to be
   in the geometry that collision and flow read.  Whether the libraries' design gives that
   has not been read for this page.

The readings behind § What the goals stand on, with their date: the section on the stack's
goals in [GOALS-history.md](GOALS-history.md).

## See also

- [GOALS.md](GOALS.md) — loft's goals, which these vary.
- [LAVITION_VISION.md](LAVITION_VISION.md) — the problem, the thesis and the principles.
- [GOALS_STACK.md](GOALS_STACK.md) — where each project states its own part.
- [LAVITION.md](LAVITION.md) — the brand, the architecture and the library model.
