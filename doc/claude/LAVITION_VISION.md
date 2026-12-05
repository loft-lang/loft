<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# LAVITION_VISION.md — what the stack above loft is for

This document answers *why the stack above loft exists, and how you would know it worked*:
the problem, the thesis, the standard of proof, what is being built, the principles, and what
it is not.  It is the statement of the whole stack, and it is lavition's: kept in loft, beside
[LAVITION.md](LAVITION.md) (the brand, the architecture, the library model), until lavition is
a project of its own.

Everything below the line is moved word for word from crawler's
[VISION.md](https://github.com/jjstwerff/crawler/blob/main/VISION.md), where it was written.
Two things are added and no word is changed: the two files it names, `EXTRACTION.md` and
`SCRIPTING.md`, are links to crawler, and the example under *Measured, not eyeballed* carries
the documentation lint's mark for a line that is meant.  Where the text says "here" or "this
project", it speaks from crawler.

The drive underneath it is loft's, in [GOALS.md § What loft is for](GOALS.md#what-loft-is-for).
Where each project states its own part: [GOALS_STACK.md](GOALS_STACK.md).

---

## The problem

**A rich game world currently costs a studio.**

Not because the techniques are secret — they are published, taught, and largely commodity. It
is because the dominant way to build a world is to **assemble it from unique assets**:
hundreds of hand-modelled buildings, hand-placed trees, hand-written NPCs, hand-authored quest
branches. Every one of those is somebody's week. Baldur's Gate 3 is magnificent and it took
roughly four hundred people six years, and the great majority of that was *volume* — not
capability.

So an entire category of game is closed to small teams. Not for lack of skill or ideas: for
lack of headcount. Two people cannot hand-place a continent.

## The thesis

**Variety can be produced instead of stored.**

If the world is *derived from a model* rather than assembled from assets, the content bill
scales with **mechanisms** instead of with **headcount**. One tree routine replaces a library
of tree models. One settlement scorer replaces a thousand hand-placed villages. One
eligibility system replaces an authored branch tree.

That is not a new idea — Dwarf Fortress has been proving it for two decades. What is missing is
that almost none of it is *reusable*. Every project that wants a derived world builds the hard
parts again from scratch, badly, and usually gives up somewhere around the geometry.

**So: do the hard algorithmic work once, properly, and hand it over.**

## Why "properly" is the load-bearing word

Derivation is unforgiving in a way that asset-assembly is not. If you place a building by hand
and it is slightly wrong, you nudge it. If a *generator* is slightly wrong, it is wrong ten
thousand times, in ways nobody can see and nobody can nudge.

Which means the standard of proof has to be higher than games usually demand:

- **Exact, not approximate.** The hex lattice here uses integer coordinates, so rotations are
  exact, areas round-trip exactly, and a traced outline provably describes the cells it came
  from. Not "within epsilon" — exactly. Approximation accumulates; exactness composes.
- **Measured, not eyeballed.** Real dimensions are the default and they are *gated by tests*,
  so a wrong world can be **proved** wrong instead of argued about. This is not fussiness: the
  first time a camera was placed at human eye height in this project, it found cottages with
  1.51 m eaves and 1.45 m doors — a world its own 1.75 m player could not stand up in. Every
  previous check had passed, because every previous camera had been above the rooftops. <!-- doc-lint: ok -->
- **Falsifiable, with negative controls.** A check that cannot fail is not a check. Every phase
  here has to demonstrate that corrupting its input turns the gate red — because the failure
  mode is never a test that fails, it is one that passes for the wrong reason.

That discipline is the actual product. Anyone can write a generator; the question is whether
you can *trust* it enough to build on.

## What is being built

Not a general game engine. A specific stack, each layer usable without the ones above it:

| | what | why it exists |
|---|---|---|
| **loft** | a programming language | yes, really. Deterministic, testable, and shaped for this |
| **`hex_*` libraries** | the world model — field, ways, forms, growth, props, scene | the hard algorithmic parts, extracted so others build on them rather than rebuild them |
| **an editor** | in-world, outside the game | tooling is what small teams lack most, and it is the second consumer that proves the libraries are general |
| **bundles** | content as drop-in folders | because a small team should not have to write all the content — and others adding to your game is the only way volume ever arrives |
| **crawler** | a hex roguelike | **the proof and the forcing function, not the product.** A library nobody has shipped a game with is a hypothesis |
| **the modding abstraction** | *unbuilt* — bundles generalised into a real modding surface | so a game grows past what its authors wrote. Held behind the event bus ([`SCRIPTING.md`](https://github.com/jjstwerff/crawler/blob/main/SCRIPTING.md)), whose purpose is now settled: it carries **eligibility, not scripts** |
| **the behaviour layer** | *unbuilt* — decisions, needs, schedules, utility, pathing | **the hard part every world-game rebuilds badly.** crawler already holds flow-field pathing, awareness, civilian schedules and production repertoires; none of it is reusable yet |

**crawler is the furthest ahead, not the most demanding.** That distinction is the whole
argument for libraries. Its value is not that it stresses the substrate hardest — it is that it
is **discovering the shape** of what a world-game needs, once, so the next consumer starts from
there instead of rediscovering it. Everything crawler learns the hard way and does not extract
is a lesson the next team pays for again.

**And crawler will not stay the demanding one — `../crew_punk` will overtake it**, which is
better news than it sounds. That project (six players, six phones, six consoles; the phone held
flat is a console and held up is a window) stresses axes crawler barely touches:

| | crawler | crew_punk |
|---|---|---|
| clients | one, plus a passive replica | **six concurrent** |
| surface | a desktop window | **phones**, orientation-aware |
| audio | essentially none | timed playback, word-boundary interruption, voice-activity input |
| trigger engine | may be lazy — the game code is an implicit director | **must be complete: there is no director** |

**Two consumers on orthogonal axes is far stronger evidence of generality than two similar
ones.** crawler proves the world layer; crew_punk will prove the session, network, audio and
trigger layers. Neither finds the other's gaps, which is exactly why both are needed.

**The immediate consequence — one gate is different from the others.** The eligibility engine
([`SCRIPTING.md`](https://github.com/jjstwerff/crawler/blob/main/SCRIPTING.md)) has a **known second consumer with harder requirements**, on paper, today.
crawler's version could get away with being lazy because its game code is an implicit director;
crew_punk's cannot, because five friends with phones have no GM. So it is not gated on a second
consumer appearing — **it should be designed against the harder requirement now**, and crawler
gets the good version for free. That is precisely what distinguishes it from `roguelike-kit`,
where no second roguelike exists and the rule-of-three gate stays honest.

**The behaviour layer wants splitting, and the split is not where the code currently sits.**
Not everything called "AI" is the same kind of thing:

- **Movement over the field** — flow-field pathing, steering, line of sight, hearing — is a
  *hex-world* concern, not a genre one. It operates on cells, blocked edges and heights, and an
  editor previewing reachability wants it as much as a game does. It belongs with the `hex_*`
  family, and needs only the decoupling [`EXTRACTION.md`](https://github.com/jjstwerff/crawler/blob/main/EXTRACTION.md) Tier 2 already describes (replace
  `use sim` with parameters).
- **Deciding what to do** — energy/speed scheduling, status-until-tick timers, needs, utility
  scoring, the economy driving behaviour — is *genre*-shaped. That is `roguelike-kit`, and its
  rule-of-three gate ("earned by a SECOND roguelike existing") remains honest: one caller has
  not shown a decision layer to be general.

So the AI layer is a **named destination in the stack**, not an option — but its two halves
unlock on different evidence, and conflating them would extract the genre-shaped half too
early on the strength of the world-shaped half's obviousness.

## The principles

Eight, and they compose. Each one exists because ignoring it has a known failure mode.

1. **The goal is small teams.** Everything is judged by whether it hands them a hard part
   already solved.
2. **Over-engineer only where others build on it.** The test is one question: *does this make a
   hard part reusable by someone else?* Yes — build it exactly and gate it, because the cost is
   paid once here and never again downstream. No — it is polish for one game, and it waits.
3. **Depth in the derivation, shallow at the interface.** Simulate as deeply as you like; the
   player must never have to learn the model to play the game. Dwarf Fortress is hard to enter
   *not by design* — that trap is entered one reasonable feature at a time.
4. **Measure it, or it is decoration.** Real dimensions by default. A game may stylise
   deliberately; the default it departs from is correct.
5. **The diorama is the research; the brick is the finding.** Author one specific thing to
   discover what is load-bearing, then ship the reusable part. Nobody designs a good generator
   in the abstract.
6. **Author richly — but never schedule it.** Content carries *conditions*, not a place in a
   sequence. This is the move that lets rich authored content and deep simulation coexist,
   which the industry treats as a trade-off only because it always tried to have both **on a
   schedule**.
7. **Most players will miss most of it, and that is the mechanism working.** Content that only
   fires when the world makes it true is content many players never see. Replayability is the
   by-product; discovery becomes something players tell each other about.
8. **Match capability, not volume.** Graphical fidelity, locomotion, animation and voice are
   *systems* — built once, and getting cheaper every year. Hundreds of bespoke individuals are
   not, and are not needed.

## What this is not

- **Not a photorealism project.** Fidelity is a legitimate long-run target, but style is how
  small teams have always won, and chasing fidelity is how budgets die.
- **Not a general-purpose engine.** It is opinionated about hex worlds, determinism and
  derivation. That narrowness is why the parts can be exact.
- **Not a content factory.** If it needs AAA content volume to be good, it has failed.
- **Not a game only its authors can understand.** See principle 3.

## How you would know it worked

Concrete, falsifiable, and none of them yet true:

- A stranger drops a bundle into the folder, rebuilds without touching the source, and their
  content plays against an unchanged game.
- Someone who did not write these libraries ships a game on them that we did not imagine.
- Two people produce a world with the reactivity people praise big-studio games for — and the
  reason it works is that nothing in it was scheduled.
- A player finds something and tells somebody else about it, because it was possible to miss.
