<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Two names for one record

Decided (owner): one body, no second form of a function for an answer, and the comparison is made inside the
called function, where it moves a list.  Nothing of it is built in the compiler; § To show before it is built
comes first.

## What goes wrong

A function cannot know whether two of its parameters are one record.  `two(a, b)` and `two(a, a)` run the
same body:

```loft
fn two(e: E, o: E) { for d in e.ds { front(o); d.n = 9; } }
```

`front` puts an item in front of `o.ds`.  With two records `d` stays where it is; with one record it moves
one place.  The compiler takes the careful answer for both: `d` is a copy (`@FR-I-Item`), so the write is
lost also for two records, with the warning `lost-write`.  A link in place of the loop (`r = &e.ds[0]!`)
is refused for both.  A written place (`e.ds[0]!.n = add(o)`) lands on the old position when both are one
record, and nothing says so.

Issues of this cause: loft#3729, the two-parameter forms of loft#3670, the case of loft#3724 that a
condition chooses, and the comment on loft#3532.

## The rule

**One version of the function, and the compiler puts the test in** (owner).  The programmer writes nothing:
no `&a == &b`, no mark on a parameter.

1. Where the compiler knows that the two are apart, or are one, it compares nothing.
2. Where it cannot know, the caller hands its list and a position to the called function as hidden values.
   Where that function moves a list it compares the two, and moves the position only when they are one list.

This is no run-time mechanic ([RUNTIME_LIFETIME.md § What counts](../../RUNTIME_LIFETIME.md#what-counts)):
the comparison reads two places that exist and keeps nothing, and it decides a position, never a release.
The compiler makes such a comparison already, beside the removal of a walked hash
(`Parser::followed_hash_removal`).

Passing one record twice stays allowed (`@FR-F-ParamHeap`); a count by text found about 620 such calls in
the compiler, the libraries and the games.

## The shape that was chosen

Shape 2 (owner).  It refuses no program, it needs one position, and it is the hidden value of the item handed
with its list.  Shape 1 is kept here for what it would have refused.

| | 1. Compare after the call | 2. Compare where the callee moves a list |
|---|---|---|
| how | the callee hands out how far each candidate list moved; the caller compares its own list with each | the caller hands its list in beside the position; the callee compares at each move: `if &x.ds == &mine.ds { at += 1; }` |
| positions | one for each candidate list | one |
| a list the caller cannot name | refused at the call | nothing refused |
| tests | one after the call | one at each move of such a form |

A caller can name a list that is a field of the parameter, at a fixed index, or at an index or key it
hands on and the callee leaves as it is.  It cannot name a list behind an index the callee works out,
one of several in a loop, or one that another call answers.

Shape 2 keeps the term of @PLN241 that no program is refused to get a walk off the table, and it takes
the place of the second compiled form *by index, followed*
([p4-variant-registry.md](p4-variant-registry.md)): one body serves both calls.

## The same rule for an item handed with its list

`spawn(v[1], v)` with `fn spawn(e: &Rec, all: vector<Rec>)`, where `spawn` makes `all` grow, calls a second
form of `spawn` that takes the index (`@C193`).  Across two files that form cannot be made when the files are
built one by one: the first build of a program answers right, and the next build of the same sources refuses
the call.

**It becomes the one body** (owner).  The caller always hands over the place of `e` in `all`, or none; the body
tests that value after the growth.  Written out by hand it answers both calls right on both backends.  The
same holds for every second form that decides an answer
([the strict rules](../253-cycle-member-alone/strict-rules.md) § Under S12).

## What was tried

By hand in loft, each expected line worked out first, both backends:

| Case | By hand | The compiler |
|---|---|---|
| a write and a `for`; one record or two; an insert, an insert not made, a removal in front, a removal of the item itself | 16 of 16 right | 5 of 16 right |
| a record chosen by a condition: the other, the same, another that is the same too | 5 of 5 right | the table on loft#3724 |
| a callee with two lists, each of which may be the one | 5 of 5 right in shape 1; 4 of 4 in shape 2, which leaves one combination unrun | not run |
| an index the caller hands on (`g.es[i].ds`) | 2 of 2 right | not run |
| the callee searches the record itself, or moves the list of every record | 3 of 3 right, in shape 2 only | a callee that picks the record itself: the item of the walk is written one place off, and nothing is said |

**Not tried:** a callee that gets no place and compares the item's own place with its list's where it moves the
list.  It adds an operation and saves one hidden value.

## What it costs

**The functions that get the hidden values**, followed over the calls from the functions that walk or write a
list another name may reach, to every function that moves a list of the same element type:

| Program | Functions that walk or write such a list | Functions that get hidden values |
|---|---|---|
| `lil_elab` | 100 | 1,236: 629 for one parameter, 607 for two |
| dryopea | 2 | 3 |

It is an upper bound: the test "a call may hand both names one record" (`param_pairs_shared_at_calls`) also
answers yes for a function taken as a value or callable from outside its file.

**The comparison**, in instructions for each round of one insert and one remove (two comparisons):

| Build | No hidden value | The position, no comparison | With the comparison, one list | With it, two lists |
|---|---|---|---|---|
| `--production` | 779.2 | 793.2 | 802.2 | 788.2 |
| `--ship` | 779.2 | 790.2 | 802.2 | 783.2 |

At most 3 % on a short list, and less on a longer one, where the move itself costs more.  Two lists cheaper
than one says that the C compiler's choices weigh as much as the comparison.

**What stands already:** `Parser::call_form` picks the form a call reaches, and `param_pairs_shared_at_calls`
finds the parameters that some call may hand one record.

## What it does not cure

- **More levels above the move.**  Each level adds a position; that is the chain of loft#3726, where of
  several levels that each hold such a write only the outermost follows.
- **A copy that should have been a link** (loft#3722): another cause.

## To show before it is built

1. What handing the hidden values on costs a function that moves nothing, for one and for two such parameters,
   and how many of the 1,236 functions fall away when only the calls that really hand both names count.
2. Whether the active-walk table (@C195) can leave the class "two parameters some call may hand one
   store" to this comparison.  The table is state that loft keeps; the comparison is not.
3. The rule texts that change with it: `@FR-I-Item`, `@FR-B-Disturb`, `@FR-E-Place`, `@FR-I-Index`.

`scripts/runtime_lifetime.py` tells the comparison from a decider already: a use of `OpEqRef` is a call of
`loft_ref_eq`, which row M2-w does not match.
