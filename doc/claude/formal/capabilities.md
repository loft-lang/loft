<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# formal/capabilities.md — capability admission (strict, aspirational + conditional)

> **Rules then deviations** (see [README](README.md)). Two things set this area apart from
> `types` / `grammar` / `operational`, and both must be held in mind while reading:
>
> 1. **Conditional, not always-on.** The core areas constrain *every* program. These rules
>    bite only inside code a sandbox profile **designates** as restricted; trusted code
>    satisfies the judgment vacuously (`Cap-Trusted`). The judgment is parameterized by a
>    profile `P` — it is a refinement *layered on* the core under a policy, not part of what
>    every program obeys.
> 2. **Was aspirational, now BUILT.** The call gate (incl. closures — a lambda body is descended
>    into), the field-level rights, the parameter `#default` lock, AND the owned-vs-host write
>    classification are all enforced today (`src/sandbox.rs`: `admit_capabilities`,
>    `field_*_violations`, `param_lock_violations`; `parser`: `mark_lambda_sandboxed`,
>    `raw_write_is_host_owned`) — the deviation list ([@PLN86 §7](../plans/86-sandbox-subset-flag/README.md))
>    reached 0. Writing the rules first was direction: it turned "what exactly may a mod do?" into a
>    relation the admission walk is checked against.
>
> The model with worked examples lives in [SANDBOX.md S10](../SANDBOX.md) +
> [@PLN86 §7](../plans/86-sandbox-subset-flag/README.md); this doc is the **rule**. The
> owned-vs-host predicate these rules lean on is [ownership.md](ownership.md)'s — cited, not
> redefined.

## The frame, in one line

A capability is a permission the **host** requires of a **restricted caller**. The host
annotates *its own* surface (functions, parameters, struct fields); a profile grants a set
of `group#right` tokens; admission gates every point a restricted caller's code touches the
host. **A modder's own code carries no links and is never restricted** — only host reach is
gated.

## Notation

- **`P`** — the active profile: `P.allow` (granted `group#right` tokens) and `P.libs`
  (libraries allowed wholesale). The host owns it; a script cannot grant itself (@PLN86 §1).
  It is read from the `loft.toml` of the package the program lies in: the nearest one at or above
  the program's directory, and no other.  A run on either backend, a build, a check, a test and
  the debugger all judge by that one.
- **`ctx`** ∈ `{restricted, trusted}` — `restricted` inside a sandbox-designated def,
  `trusted` everywhere else.
- **`P ; ctx ⊢ e ✓`** — "under profile `P` in context `ctx`, operation `e` is **admitted**."
- **`g#r ∈ P`** (granted) ≝ `∃ a#r ∈ P.allow` with `cap_prefix_match(a, g)` — the **right is
  equal** and the grant's group `a` is a dotted-segment prefix of `g` (so `game#read` grants
  `game.entity#read`, never `game#update`). Groups are declared (`capability g`); a link to
  an undeclared group is a load error, prior to this judgment.
- **`owned(e)`** — `e` operates only on **script-owned** data (a locally constructed value,
  or a script-defined type). The complement is **host** data (a parameter root, a
  host-library type). This is a *provenance* fact — [ownership.md](ownership.md).
- **`gate(f)`** — function `f`'s call-gate link (its signature link, §7.1); `⊥` if untagged.
- **`default(p)` / `lock(p)`** — a parameter's default value, and its `…#default` lock
  (§7.2); `lock(p) = ⊥` if the parameter is untagged.
- **`readcap(m)` / `cap(m, r)`** — field `m`'s read link, and its link for right
  `r ∈ {update, append}` (§7.3); `⊥` if untagged.

---

## Rules

> The judgment is **sound** (an admitted operation lies within `P`'s grants — no host effect
> escapes the profile) and **complete** (every host-touching construct has a rule, so
> `Cap-Deny` is reached only by genuine absence of a grant, never by an un-judged construct).

```
  (Cap-Trusted)  ctx = trusted                                           ⟹  P ; ctx ⊢ e ✓
  (Cap-Own)      owned(e) ;  e ≠ call f with gate(f) ≠ ⊥                  ⟹  P ; ctx ⊢ e ✓
  (Cap-Call)     e = call f ;  gate(f) = g#r ;
                 lib(f) ∈ P.libs  ∨  ( g#r ∈ P  ∧  ( vouched(f)  ∨  within(f, r) ) )
                                                                          ⟹  P ; restricted ⊢ e ✓
                 where vouched(f) iff f is of the standard library, of the program's own package, or
                 of a library whose copy is, file for file, a release the registry signed;
                 and within(f, r) iff P ; restricted ⊢ body(f) ✓, a write into what f was handed
                 counting as granted for r = update, and a `+=` to a collection there for
                 r = append too.  A function without a gate that body(f) calls is judged as part of it.
                 The same holds of f ∉ stdlib with gate(f) = ⊥ that is not of the program's own package,
                 by lib(f) ∈ P.libs ∨ ( within(f, read) ∧ total(f) ), total(f) being
                 what the totality gate asks of sandboxed code: it ends, and it does not end the program.
  (Cap-Safe)     e = call f ;  f ∈ stdlib ;  gate(f) = ⊥                  ⟹  P ; restricted ⊢ e ✓
  (Cap-Set)      e = pass arg a to param p of host f ;
                 a ≡ default(p)  ∨  lock(p) = ⊥  ∨  lock(p) ∈ P           ⟹  P ; restricted ⊢ e ✓
                 where a ≡ d iff a is omitted or FOLDS at compile time to d's value (`1`,
                 `2 - 1`, a named constant); a local or a parameter never does, whatever it holds.
  (Cap-Read)     e = read host field m ;
                 ( readcap(m) = ⊥ ∧ ¬ function(m) )  ∨  readcap(m) ∈ P    ⟹  P ; restricted ⊢ e ✓
                 where function(m) iff a value of m's type is a function, or a list or a tuple
                 holding one.
  (Cap-Write)    e = write host field m, right r ∈ {update, append} ;
                 cap(m, r) = g#r ∈ P ;   ( r = append ⟹ m : collection ) ⟹  P ; restricted ⊢ e ✓
  (Cap-Deny)     no rule above applies                                   ⟹  e is REJECTED at load
```

**In words.** Outside the sandbox nothing is gated (`Cap-Trusted`). Inside it, anything a
script does to data **it owns** is free (`Cap-Own`) — only reaching into the *host* is
checked.  A call of a gated function is reaching into the host whatever its arguments are: the
gate guards what the function DOES (`read_file("notes.txt")` reads a file though its argument
is a literal the script owns), so such a call is judged by `Cap-Call`, never by `Cap-Own`. An ungated STDLIB function is safe — it
reaches nothing beside its arguments, and where it writes one (`v.sort()`) that write is judged as the
script's own (`Cap-Write`, § Whose data a write reaches) — so any
profile may call it (`Cap-Safe`): every stdlib function that reaches the host carries a gate
(`fs#…`, `env#read`, `time#read`, `io#append` for the output stream, `process#update` for
`exit`, `thread#update` for `par` and `parallel { … }`, `host#read` / `host#append`), and
`index/stdlib_ungated.txt` is the reviewed list of the rest, held by a guard.  An INSTANCE of a
generic function is that function at the program's types (`G-Mono`): it is of its template's
library and behind its template's gate, so an instance of an ungated stdlib generic (`map`
over a cursor) is `Cap-Safe` and an instance of a gated one is judged by `Cap-Call`.  Where the
policy designates a generic function, each of its instances, and of its lambdas, is designated too:
the host names what the author wrote.  An instance is then judged by what it calls and reads at its
own types, so a value it prints or compares whole is read with its private fields (`Cap-Read`).  The
function that chooses among the methods of an enum's variants, or among overloads, by the value at run
time (`Disp-Trigger`) is designated when every function it may choose is; with one that is not, the
call is refused.  A function the
compiler writes for a program (the one a default is computed in, the release of a list whose elements
have a hook) has no gate and no name a policy could list, so what its body reaches is judged as
part of the function that calls it.  A load of a
whole store runs the computed defaults and the `upgrade` routines of the types it holds
((L-Upgrade-Routine)), so the function that loads is judged as if it called them itself: a default that
only computes needs nothing beside `fs#read`, one that reads the clock needs `time#read`.  To **call** any
other host function you need its gate granted, or its whole library allowed (`Cap-Call`).  A gate is
the word of who wrote the function, and it is taken from the host itself and from the registry, whose
releases are signed; of any other library the profile's grants must also cover what the function does,
through the functions it calls too, and native code has no body to hold against them.  A library function
without a gate is judged by what it does in the same way, wherever it came from: one that only computes on
what it is handed is called as it is, and one that writes there, reaches a gate the profile does not grant,
or runs native code is refused.  A function of the program's own package has no gate because the host gave
it none, so it stays the host's to grant.  Once you may call it, you may pass any **argument** — except a parameter the
host **locked** to its default, which needs the lock (`Cap-Set`). **Reading** a host field is
free unless the host marked it private (`Cap-Read`), and a pattern that names a field reads it.  A
field that holds a function (`act: fn(integer)`, a list or a tuple of functions) is read only where the
host marked it and the profile grants the mark: which function it is, is known as the program runs, so
no rule can judge a call of it.  A function that is an argument the host passes is the script's to call.
**Updating or appending** to one needs
the field's grant, and *append* is only meaningful on a collection (`Cap-Write`).  A field of a generic type has the
links its template declares, in every instance. Anything
with no admitting rule is rejected **at load** — deny-by-default for the write side,
allow-by-default for reads and for argument-passing.

### Whose data a write reaches

A write is judged by the place it reaches, not by the name it is written with (`Cap-Own`,
`Cap-Write`).  A parameter is the host's, and so is a local that views a part of one: an element or
a field bound to a name, a loop's variable, a link.  A write through a link is a write to what the
link names, whatever its type (a number, a text, a tuple, a record, a collection), whichever way it
is spelled (`=`, `+=`, an element, a member of an unpacked tuple), and wherever in a loop the link
was made.  `x#remove` in a loop writes the collection the loop walks; no right names a removal, so a
script removes from its own data alone.  A copy of a parameter (`c = v`), a by-value tuple and what
a function builds for its answer are the script's own.

What a `reference<T>` leads to is the host's, whoever owns the record the reference stands in: a write
of `w.r.z`, or through a name bound to what lies behind `w.r`, is a write to the host's data.  Setting
`w.r` itself writes `w`.  A record a script built is its own in its plain fields; a record or a list
put into one (`w = N { o: b }`) may be the host's, so reading it, alone or as a part of `"{w}"` and
`w == c`, is judged as reading `b` is (`Cap-Read`).

The record an `upgrade` routine fills, its parameter `item` (`L-Upgrade-Routine`), is the routine's own
as well: the load makes it for the routine.  A designated routine writes it and what it holds, by any
spelling above, and nothing else: `from` and `old` are parameters like any other, a function it hands
`item` to writes a parameter of its own, and every call it makes is judged as usual.  This holds where
only loads call the routine.  A routine the program calls itself, or uses as a value, can be handed any
record, so its `item` is the host's.

`sort`, `sort_by`, `reverse`, `insert`, `remove` and `clear` write the list they are called on.  Where
the script may write `v += [9]` it may call them, and on a list it was given it may not, except under the `update`
right of the field that holds the list: they change what is there, so an `append` right does not open
them.  A copy is the script's own: `c = v; c.sort();`.

A right belongs to a field, and a link does not say which field it names: a granted field is written
as `m.hp = 1`, and a write through a link to it is refused.

### Construction is unrestricted (the closed decision)

There is **no** `(Cap-Construct)` rule, by decision (the @PLN86 design's "position 1").
Building a host value — an enum variant `Command.Shutdown`, a struct `Entity{…}` — is
**free**: a constructed value is script-owned, so `Cap-Own` already admits it. Such a value
is inert until it **enters host state**, and every entry point is one of the boundary rules
above (`Cap-Write` to put it in a host field, `Cap-Call`/`Cap-Set` to pass it to a host
function). The "un-forgeable variant" property is therefore a property of the **boundary**,
not of construction: a granted `q#append` of element type `Command` *is* a grant to append
any `Command`, so if a privileged variant must not enter `q`, the host's obligation is to
narrow the element type or validate at the consumer — the **L-write contract** (a granted
write op is invariant-preserving for any value its type admits), not a new right.

### Why the rule set is closed

Every way a restricted caller can touch the host is one of: **call** a function, **pass** it
an argument, **read** / **update** / **append** a field. `Cap-Call`/`Cap-Set`/`Cap-Read`/
`Cap-Write` cover those four, `Cap-Own`/`Cap-Trusted` carve out the un-gated remainder, and
`Cap-Deny` is the deny-by-default floor. The model compressing to **six judgments** is the
evidence it is at the right altitude — an operation that needed a seventh rule would be an
edge the rules can't express, i.e. a signal the *rule* is wrong (README), not a new case.

> **Pattern matching is capability-neutral (@PLN35, SPEC-FIRST).** PEG match patterns
> ([matching.md § Rules — PEG patterns](matching.md)) introduce no new host surface — no I/O, no
> ambient authority. A `match` over an iterator inherits the iterator's own admission (the *pull* is
> the gated operation, not the match), so no new `Cap-*` rule is owed.

---

## Deviations

**OPEN: 0.**  Every deviation this doc has carried is closed; the record is in
the companion [capabilities-history.md](capabilities-history.md).

## Conformance

This area's **falsifying programs** are the adversarial escape suite
(`admission_escape_suite_rejects_every_breakout`, `src/parser/mod.rs`): each is a restricted
program that *tries* to perform a host operation outside its grants — an ungranted call, an
indirect fn-ref call, a raw write — and the rule it must hit is `Cap-Deny`. The positive
controls (a granted call, a read, a script-owned mutation) are the `Cap-Call` / `Cap-Read` /
`Cap-Own` side. The field-right and parameter-lock breakouts have landed as RED/GREEN twins in
`access_corpus_red_green` (update a read-only field; append where only update is granted; pass a
non-default value to a locked parameter) — each a program whose admission flips to the exact rule
above, its GREEN twin proving the rejection is the rule firing, not an incidental reject.

The area is **formal — OPEN 0**: every host-touching
operation in a restricted context is decided by exactly one of the six rules — the call gate
(incl. closures), field read/update/append, the parameter `#default` lock, and script-owned
mutation.  The claim that an admitted script performs no host effect outside its profile is
only as strong as the construct list the judgment covers, and two walks found constructs it did
not (a view of a parameter, a whole-value read — capabilities-history.md D-cap-4/5).  The
falsifying escape suite + the RED/GREEN access corpus are the standing evidence; a new construct
that reaches host data owes a cell in the escape suite.
