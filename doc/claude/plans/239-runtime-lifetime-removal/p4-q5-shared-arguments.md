<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN239 P4 question 5 — one place passed to `&` and to a sibling parameter

The question: a call passes one place both to a `&` parameter and to another heap parameter
(`reset(a, a)`, `reset(t, t.inner)`), and the callee replaces the whole `&` value.  What does
the other parameter read afterwards?  Today the protect count (M8) holds the displaced value
for the call.  P4 S6 proposed a copy, and question 5 asked whether to refuse instead.  The
probes show that neither of those is the real question: this is about MEANING, and today
each type gives a different meaning.

## What the rules say

- `(F-ParamHeap)`: parameters given one place share its store, and a MUTATION through one is
  seen through the other, "even when the other parameter is declared `const`".  Its list is
  `p.field = v`, `p[i] = v`, `p += …`.  A whole-value write is not in it.
- `(B-Ref-Write)`: a whole write through `&` "REPLACES the source's contents".  For a record
  it gives `d.n == 2, the first record freed`, and for a vector `in e's OWN store`.

Read literally, for a record the sibling names the freed first record.  The protect count is
what keeps that from being a use after free.  For a vector the contents are replaced in
place, so the sibling sees the new value.  The rules do not state what the sibling reads:
the rule has to be extended.

## The candidates

- **(V) the sibling keeps the value it was given.**  Writes inside the value (a field, an
  element, a growth) are seen.  A whole replacement gives the `&` place a new value, and the
  sibling keeps the old one until its last use.
- **(L) one place, every write seen.**  A whole replacement through `&` replaces the place's
  contents, and every name for the place sees it, as it sees `r.n = 0`.  A sibling that names
  a part the replacement removes (an element past the new end) is refused at compile time,
  as `(B-Ref-Reshape)` refuses it today.
- **(R) refuse** a call that passes one place to a `&` parameter the callee replaces and to
  another parameter.

## The cells

The programs are in [probes/p4q5/](probes/p4q5/).  Every expected value is computed by hand.
"Today" is the installed `loft 2026.12.20261203`, the same answer on both backends unless the
cell says otherwise.

| Cell | Shape | Today | (V) | (L) | (R) |
|---|---|---|---|---|---|
| q1 | `reset(a, a)`, record, `c.n` read after the replace | `50` | `50` | `0` | refused |
| q2 | `reset(t, t.inner)`, a field | `7/old/1` | `7/old/1` | `1/new/1` | refused |
| q3 | `reset(w, w[1])`, element of a `&` vector, `w = [..]` | refused | `51` | refused (place gone) | refused |
| q3c | `reset(h, h.items[1])`, element of a vector field | `51` | `51` | refused (place gone) | refused |
| q3d | `grow(w, w[1])`, in-place growth | refused | refused | refused | refused |
| q3e | `reset(w, w)`, whole vector | `11` | `31` | `11` | refused |
| q4 | `poke(a, a)`: `r.n = 0`, no replace | `0` | `0` | `0` | `0` |
| q5 | conditional replace | `5 … 6` | `5 … 6` | `0 … 6` | refused |
| q6 | `c` read only before the replace | `5` | `5` | `5` | refused unless liveness narrows it |
| q7 | distinct stores (control) | `6 0 6` | `6 0 6` | `6 0 6` | `6 0 6` |
| q8 | `fwd(p) { reset(p, p) }`, a plain parameter forwarded | `500 5` | `500 5` | `0 5` | refused |
| q9 | the replace in a loop, the new value built from `c` | `10` | `10` | `15` | refused |
| q10 | writable sibling `c: In`, `c.k = 99` after the replace | `100 1` | `100 1`: the write is LOST | `198 99` | refused |
| q13 | `g(x, y) { reset(x, y) }`: may share, not provable | `5 0 0 0` | `5 0 0 0` | `0 0 0 0` | refuse every such forwarder, or fall back to (V)/(L) |
| q14 | `&text` and `const text`, the same variable | `fre+fresh` | `old+fresh` | `fresh+fresh` | refused |
| q15 | the sibling one frame up: `h(a, b) { k(a); b }` | `5/old` | `5/old` | `0/fresh` | refused at `h` |
| q16 | text replaced by a longer text | interp `[a c]`, native `[[ld]` | `[old]` | `[a considerably longer replacement]` | refused |
| q17 | vector, the sibling one frame up | `17` | `31` | `17` | refused at `h` |

## The analysis

**Today is three meanings, decided by type.**  Records answer (V) (q1, q2, q15), vectors
answer (L) (q3e, q17), and text answers neither.  q14 and q16 read the old length over the
new bytes, or freed memory, and in q16 the two backends disagree.  That is a shipped
silent-wrong defect, whichever candidate is chosen.

**(R) does not close the question.**  At q13 the compiler cannot prove that `x` and `y`
share a place, or that they do not.  Refusing every call where they might would refuse every
forwarding function with two parameters of one type.  Refusing only the provable cases still
needs (V) or (L) for the rest.  It also refuses q1, q2, q6 and q9, which have a clear
meaning under either candidate: the owner does not refuse code that could be valid.

**(V) keeps a corner case.**  A sibling sees `r.n = 0` (q4) but not `r = S{n: 0}` (q1),
and a programmer has to learn that difference.  A write through a writable sibling after the
replace is lost silently (q10).  That is the very outcome `(B-Ref-Reshape)` refuses for
vectors ("a write through `c` would be lost").  Built statically, the displaced value has to
be handed up the `&` chain to the frame where the sharing began (q15: `h`, not `k`) and held
there until the sibling's last use.  That is a hidden return per `&` parameter, plus a value
kept alive longer than its place.

**(L) is one sentence and matches the rules' wording.**  "Replaces the source's contents" and
"seen through the other, even when `const`" combine into it, and vectors behave this way
already.  C++'s `T&` / `const T&` pair answers the same way.  Nothing is displaced while a
sibling can see it, so there is nothing to hold, hand up or count.  The cost is internal: a
whole write through `&` of a record, at a place another name may share, writes the new value
into the place's own store, as the vector write does.  Where the compiler proves that no
other name shares the place, it may swap stores instead, which no program can observe.  A
`const text` that may share a `&text` place reads through the place.

**What (L) changes:**
- the record cells answer the new value: q1, q2, q5, q8, q9, q10, q13, q15;
- q3c is refused, as the direct case q3 already is;
- the text cells are fixed.

**What (V) changes:**
- the vector cells answer the old value: q3e, q17;
- q3's refusal is lifted;
- the text cells are fixed.

Either change goes in P4's meaning-change step with `freeze:broken` and a CHANGELOG line.
P0's census counts the programs that reach the shape (one place passed to a `&` parameter and
to another heap parameter of the same call) before that step lands.

## Recommendation

Approved by the owner (2026-12-04): (L).  The rule extension, under `(F-ParamHeap)` beside the sibling clause: *a whole-value
write through a `&` parameter replaces the place's contents, and a sibling parameter given the
same place sees it, as it sees a field write; a sibling that names a part the write removes is
refused (`(B-Ref-Reshape)`).*  Then P4 S6 becomes: the protect count's sibling use goes,
because nothing is displaced while it is visible.  Its other use, a plain parameter forwarded
to `&` (`(F-ParamRebind)`, loft#1287), is decided at the call site, where the caller knows that
it does not own the binding.  The caller passes a fresh place or picks the swap body that
leaves the entry store alone.  That part is internal either way.
