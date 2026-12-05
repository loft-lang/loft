<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# GOALS — the stack above loft: where each layer states its goals

This document answers *where the goals of the whole stack are written down*: which project
states which part, in which file, and which statements are made in more than one place.  It
states no goal of its own; every sentence in quotation marks is copied from the document
linked beside it.  loft's own goals are [GOALS.md](GOALS.md); the statement of the whole stack
is [LAVITION_VISION.md](LAVITION_VISION.md), and its goals with their Checks are
[LAVITION_GOALS.md](LAVITION_GOALS.md); the engine's brand, architecture and library model
are [LAVITION.md](LAVITION.md).

---

## The root every layer cites

[GOALS.md § What loft is for](GOALS.md#what-loft-is-for), in full in
[GOALS_PURPOSE.md](GOALS_PURPOSE.md), says who the whole stack serves: the people who make
games.  Three of its sentences are the ones the other projects quote:

- "loft is not the goal. loft is the **foundation**"; "The real goal is the **libraries and
  tools built on top of it**".
- "**do the hard plumbing yourself, deeply, so someone else can just pick it up and have
  fun.**"
- "**A thing is done when picking it up is fun**"; adoption "is a result, not a steering
  input".

## Each layer, and the document that states its goals

| Layer | Project | Stated in | What that document says, in its own words |
|---|---|---|---|
| The language | [loft](https://github.com/loft-lang/loft) | [GOALS.md](GOALS.md) | the drive, the acceptance test, the goals A–G with their Checks |
| The whole stack as one statement | lavition, kept in loft until it is a project of its own | [LAVITION_VISION.md](LAVITION_VISION.md) | "A rich game world currently costs a studio."  "Variety can be produced instead of stored."  "do the hard algorithmic work once, properly, and hand it over."  Its sections *What is being built*, *The principles*, *What this is not* and *How you would know it worked* cover every layer |
| The stack's goals, each with a Check | lavition, kept in loft | [LAVITION_GOALS.md](LAVITION_GOALS.md) | seven goals A–G, each a variant of the loft goal with its letter: exactness, pick-up, capability, one world on every machine, what you made is what is there, no tool to learn or to buy, a world a small team can afford |
| The world libraries | [loft-libs-world](https://github.com/loft-lang/loft-libs-world), with [hexbody](https://github.com/loft-lang/hexbody) as their workshop | hexbody's [VISION.md](https://github.com/loft-lang/hexbody/blob/main/VISION.md), checkable in its [SPEC.md](https://github.com/loft-lang/hexbody/blob/main/SPEC.md) | "hexbody ships libraries; it does not ship a game, an editor, or a demo".  Two exit paths for a team, of which "Indie path — the mission": the produced geometry is refined until it ships, with no art department |
| The rule for a shared library | crawler | [ADOPTION.md](https://github.com/jjstwerff/crawler/blob/main/ADOPTION.md), [EXTRACTION.md](https://github.com/jjstwerff/crawler/blob/main/EXTRACTION.md) | "No first-class project owns a library. Not loft, not moros, not crawler, not lavition."  The definition of done for an extracted package |
| The editor | [moros](https://github.com/jjstwerff/moros), [lavition](https://github.com/lavition/lavition) | moros's [EDITOR_SUBSTRATE.md](https://github.com/jjstwerff/moros/blob/main/doc/claude/EDITOR_SUBSTRATE.md); lavition's [README](https://github.com/lavition/lavition/blob/main/README.md) | "What we are building is not a Moros feature. It is the universal hex-world editor".  "Nothing is approximated, and nothing is lost".  hexbody's VISION.md calls the editor "the indie's entire art pipeline" |
| A generated world | [crawler](https://github.com/jjstwerff/crawler), a computer role-playing game | its [README](https://github.com/jjstwerff/crawler/blob/main/README.md) and [VISION.md](https://github.com/jjstwerff/crawler/blob/main/VISION.md) | the game is "the proof and the forcing function, not the product"; VISION.md § This is one layer of a stack that already says this is crawler's own part |
| A world authored by hand | moros, a tabletop game | its [CLAUDE.md](https://github.com/jjstwerff/moros/blob/main/CLAUDE.md) and EDITOR_SUBSTRATE.md | Moros is "one of its consumers", not the editor's product |
| A world built from simple 2D art | [tile-world-game](https://github.com/loft-lang/tile-world-game) | its [LIBRARY_MOVE.md](https://github.com/loft-lang/tile-world-game/blob/main/LIBRARY_MOVE.md); the rest only in [§ What tile-world adds](#what-tile-world-adds-in-the-owners-words) | "The game is there for the engine and the libraries behind it (owner)."  "Tested is not correct."  The libraries are verified by the owner on whole houses before the game uses them |
| Small machines | loft, tile-world-game | [TANMATSU.md](TANMATSU.md), [LAVITION.md § Brand layering](LAVITION.md#brand-layering--loft-vs-lavition); LIBRARY_MOVE.md § Where the Tanmatsu lives | "One world, drawn at more than one fidelity".  "One geometry for every machine.  A small machine may restrict the camera and the movement; it does not get a simpler world" |

Two projects are named by these documents and were not read for this page: dryopea, and
crew_punk, which crawler's VISION.md expects to test the session, network, audio and trigger
layers.

## What tile-world adds, in the owner's words

These statements are the owner's and are written in no project's repository.  Until they are,
this section is their record; [LAVITION_GOALS.md](LAVITION_GOALS.md) quotes them from here.

- **The origin is simple 2D art.**  "What is important for this is that we use maximally
  what is possible from (simple) 2d art and build our world from that origin."
- **No tool to learn or to buy.**  "Everything here is to prevent game developers to have to
  learn new tools or to buy them (maya, blender etc) if they want they can use those and we
  should be able to load them too. But without them whole games can be created and edited to
  an extreme degree. This will allow for rapid prototyping for senior developers and give
  freedom to beginners."
- **A dual system.**  "What I want is a dual system."  One half is the hex grid: a coarse
  layer of blocks, in layers, which a designer — and possibly a player — edits at will.  The
  other half is images, edited as freely, for the detail the grid cannot express efficiently.
- **Detail as small structures.**  "the rest of the detail will become smaller versions of
  in world structures placed on top or inside the meshes in a lower scale and possibly a
  rotation."
- **Goals, not the state of the work.**  "we have not implemented a set of different things
  yet. But goals do not need to describe the current state of affairs. This is a multi-year
  project."  Nothing in this section says what is built, and a part that is not built is not
  a defect of the goal.  loft's own page separates the two the same way: "A Check stays the
  same over time; its result does not" ([GOALS.md](GOALS.md)).

The same construction is already designed elsewhere in the stack: crawler's
[STENCILS.md](https://github.com/jjstwerff/crawler/blob/main/STENCILS.md) (layered stencils
that compose), [PROPS.md](https://github.com/jjstwerff/crawler/blob/main/PROPS.md) ("small
detail, without a library of model files"; a prop is `(kind, anchor, sub-cell offset, yaw,
scale, seed)`) and [FORMS.md](https://github.com/jjstwerff/crawler/blob/main/FORMS.md) (a kit
of exact parts), and lavition's README, where a stencil is also placed as "Item instances at
a smaller render scale".

## Said in more than one place

| Statement | First stated in | Quoted or stated again in |
|---|---|---|
| "do the hard plumbing yourself, deeply, so someone else can just pick it up and have fun" | loft's GOALS.md | crawler's VISION.md; moros's EDITOR_SUBSTRATE.md |
| a thing is done when picking it up is fun, as the clause a definition of done lacks | loft's GOALS.md | crawler's VISION.md; moros's EDITOR_SUBSTRATE.md |
| a rich world costs a studio; variety is produced, not stored | [LAVITION_VISION.md](LAVITION_VISION.md) | crawler's VISION.md, the copy it was moved from; moros's EDITOR_SUBSTRATE.md; hexbody's VISION.md |
| "Exact, not approximate" | LAVITION_VISION.md | crawler's VISION.md; moros's EDITOR_SUBSTRATE.md |
| "Over-engineer only where others build on it" | LAVITION_VISION.md | crawler's VISION.md; moros's EDITOR_SUBSTRATE.md |
| what the stack consists of | [GOALS_PURPOSE.md](GOALS_PURPOSE.md): loft, the hex-world library, the editor, the server | [LAVITION_VISION.md § What is being built](LAVITION_VISION.md#what-is-being-built), with seven rows; [LAVITION.md § Library model](LAVITION.md#library-model), with five kinds of library; hexbody's VISION.md § hexbody's place.  The lists differ |
| a structure placed again at a smaller scale | lavition's README | crawler's PROPS.md; the owner's statement for tile-world above |

## How the projects link to each other

- crawler and moros cite loft's GOALS.md by path.  hexbody, tile-world-game and
  loft-libs-world do not cite it.
- hexbody cites crawler and moros; crawler and moros cite each other.
- No project links lavition's repository.  Within loft, LAVITION.md and this page do.
- Within loft, this page and LAVITION_VISION.md link crawler's VISION.md.

To measure it again, in each project's checkout: `git grep -l 'GOALS\.md' -- '*.md'`, and the
same for `crawler`, `moros` and `lavition/lavition`.

## Open

OPEN: 2

Both are edits in projects the loft stream reads and does not write, so each is its own
agent's to make.

1. **crawler's VISION.md still holds the sections that are now
   [LAVITION_VISION.md](LAVITION_VISION.md).**  They are: *The problem*, *The thesis*, *Why
   "properly" is the load-bearing word*, *What is being built*, *The principles*, *What this
   is not* and *How you would know it worked*.  In crawler they become a link to that page;
   its § This is one layer of a stack that already says this and § Where to go next are
   crawler's own and stay.  moros's EDITOR_SUBSTRATE.md and hexbody's VISION.md, which quote
   crawler's VISION.md, then quote loft's page.
2. **tile-world's part is in no repository** but this page's
   [§ What tile-world adds](#what-tile-world-adds-in-the-owners-words).  Written in
   tile-world-game from those words, that section becomes a link.

When this page was read from the projects, and from which commits: the section on the
stack's goals in [GOALS-history.md](GOALS-history.md).
