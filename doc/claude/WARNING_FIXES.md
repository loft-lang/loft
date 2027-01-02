# What clears a warning

A loft warning is written so that reading it makes you want to switch: it says what is wrong
in the terms of YOUR code, and names a construction that makes it go away **and says more
than the code did before** — what the author knows, or what the program may meet.  A change
that only silences the warning — a `?` on a value that should never be null, a dummy default —
is not a fix: it turns a bug the warning saw into a quiet default nobody sees.  A warning that
cannot name such a construction for the code in front of it is a defect in the warning.

This page lists, per warning, the constructions that clear it and when each one is the right
one.  The code index with each warning's exact scope is [DIAGNOSTICS.md § The codes](DIAGNOSTICS.md#the-codes);
the rules the constructions rest on are cited inline.

## A nullable value stored into a non-null slot

> warning: a nullable `τ?` is stored into *the slot* of the non-null type `τ` — it becomes null
> there; *the construction for this source*

`(N-Store)` (`formal/types.md`): a `τ?` must be discharged before it lands in a `τ` slot — a
local declared `τ`, a parameter, a field, an element, a return value.  The warning reads where
the null comes from and names the construction for that source (`Parser::null_cure`), with
the caret on the expression when it has a position:

| the value | the warning says |
|---|---|
| an element read by an index `(N-Index)` cannot prove | index with a shape it proves (`v[-1]`, the loop's own element, `v[x#index]`, an index tested against `len(v)`), or `!` after the read |
| a keyed lookup (`h[k]`) | handle the miss with `match` or a guard, or `?? <value>` |
| a `match` over a `τ?` subject that no `null` arm or `_` takes `(M-Absent)` | add a `null` arm or `_`, or `!` after the subject when the program guarantees it (`match nodes[i]! { … }`) |
| an `if` / `match` with a branch answering `null` | declare the slot `τ?` if null is a real answer; make that branch halt if it cannot happen |
| a call of a function that answers `τ?` | decide what null means here: `!`, a guard or `match`, `?? <value>` — or declare the slot |
| a local that is `τ?`, or a field or computation of one | make the value non-null at the line that gave it (named), or test it here (`if x == null { … }`), or `x!`; a parameter declared `τ?` is told to be declared `τ` when every caller passes one |

Declaring the slot `τ?` is offered only where the slot is the author's to declare — never a
parameter, which belongs to the function called.  `?` is named last, and only as the type's
default when that default is the answer.  The sections below are the reasoning behind each.

### The null comes from an index the program guarantees

`v[i]` reads `τ?` unless `(N-Index)` can trust the index.  The better construction is
usually an index it trusts, which states the guarantee in the code itself:

| you mean | write | why it is trusted |
|---|---|---|
| the last element | `v[-1]` | a constant; one constant beats `v[len(v) - 1]` on the interpreter too |
| every element in turn | `for x in v { … x … }` | the loop variable is the element |
| the element beside another vector's counter | `for x in v { … v[x#index] … }` | the counter of a loop over the SAME vector |
| an element counted from the end | `v[-1]`, `v[len(v) - 2]` | a constant, or `len` of the same vector minus a constant: a length kept in a local proves nothing |
| an element after a bounds test | `if i < len(v) { … v[i] … }`, `i < len(v) && v[i] > 0`, `assert(i < len(v), …); v[i]`, `if i < 0 \|\| i >= len(v) { return … }` | a guard (`(N-Guard)`): an `if`, the right side of `&&`/`\|\|`, an `assert`, a guard clause on one test or an `\|\|` of tests |
| everything but the last, as a new vector | `v[..-1]` | a slice is a fresh value, with no element read to fail |

Where no such shape fits but an invariant guarantees the element — a variable number the
program itself handed out, a definition number it just created — write **`v[i]!`**
(`(N-Present)`): present, or a halt that names the expression.  It says *"this cannot be
absent"*, and if the invariant is ever broken the program stops at the read instead of
carrying a null onward.

### The null is a real answer

A value that may genuinely be absent — a lookup that can miss, an optional input, a function
with no answer for some argument — is carried as `τ?` until the place that decides what
absence means:

- **Declare the slot `τ?`.** A function that answers `null` on some path (`_ => null` in a
  `-> float`) declares `-> float?`; a local that may hold nothing is `x: τ? = …`; a field is
  `f: τ?`.  The caller then decides.
- **Decide with a guard** (`(N-Guard)`): `if body == null { return …; }` — after it, `body`
  reads as `τ`.  `assert(x != null, …)` does the same where absence is a bug.  A guard proves
  nothing of a variable a closure writes, so the warning stays: write `x!` at the read
  (`(N-Present)`), since a call that reaches the closure may have made it null.
- **Decide with `match`** (`(N-Match)`): `match x { null => …, n: _ => … n … }`.
- **`x ?? d`** when there is a meaningful value to use instead (`(N-Coal)`).
- **`x?`** only when the TYPE's default (`0`, `""`, an empty record) is itself the right
  answer (`(N-Default)`).  It is never the right way to silence a value that should not be
  null — that is `!`.

### A nullable compared with `<`

`ordering-of-a-nullable`: a null orders below every value, so `p.age < 18` is true for a
person with no age and `p.age >= 18` is false.  Say which answer a missing value should get:

- **It should fail the test:** `age != null && age < 18`, or a guard clause before it.
- **It has a stand-in:** `(age ?? 0) < 18`.
- **It cannot be missing here:** `v[i]! < x` — an index the code keeps in range, a lookup a
  test just made.
- **It is the name of a whole `match` subject** (`x if x < 18 =>`): put a `null =>` arm before it.
  A name behind an arm that took the null is present.
- **The null-first order is the point** (a sort): spell it, as the standard library's sorts
  do — `if a == null { b != null } else if b == null { false } else { a < b }`.

### A whole division that becomes a float

`fraction-lost`: `7 / 2` is 3, and a float that takes it gets 3.0.

- **The fraction belongs to the answer:** `s as float / len(v)` — one side a float is enough, and `7.0 / 2` for a literal.
- **The whole number is meant:** `(s / len(v)) as float`, or `as float?` where the divisor may be 0.

### A `??` or a null test that an earlier `?` makes useless

`absence-lost`: in `v[i]?.n ?? 7` the `?` gives an empty record for a missing one, so the answer is 0 and never 7.

- **The absence should be seen:** leave the `?` out, `v[i].n ?? 7`, `v[i].n == null`, `v[i].n ?? return`.  The plain `.`
  carries the absence to the end of the chain.
- **The empty record is right:** drop the `?? 7`, or end the chain with the `?`: `v[i].n?`.

### The null comes from a field of a nullable read

`v[nr].name` warns about the `.name` because `v[nr]` was `τ?`.  Fix the read, not the field:
one of the index constructions above, or `v[nr]!.name`.

### A parameter that is written and never read

`lost-write`: `fn log(out: text, line: text) { out += line; }` changes nothing for its caller.

- **The caller's value is meant:** declare the parameter `&`: `out: &text`, `t: &(integer, integer)`.
- **The function makes a new value:** answer it, `fn log(out: text, line: text) -> text { out += line; out }`.

## The other warnings in an ordinary build

| warning | the construction that clears it |
|---|---|
| `never-read` | Delete the local, or the parameter (that changes the signature).  For a parameter an interface makes you keep, name it `_…`.  A method's receiver `self` never warns. |
| `tail-call-not-jumped` | Pass a part of a parameter instead of a value made for the call (`v.ops[-1]`, not `last(v.ops)`), or write the recursion as a `while` loop.  To keep an ordinary call on purpose — a one-step re-entry — bind its value first: `r = f(…); r`.  The warning stands on the call that blocks the jump. |
| `char-slice-byte-bound` | Slice by bytes: `t[0..i]` up to the place `find` gave, `t[i..]` from it on.  For a number of characters, `t[0..i].len()`. |
| `text-slice-char-bound` | Slice by bytes: `size(t)` for the byte length, `t[i..]` for the rest.  `t[..-1]` drops a final ONE-BYTE character such as `\r`; a bound inside a multi-byte character moves to that character's end, so it does not drop a final `€`. |
| `shadowed-by-method` | If the method does the same work, delete your function and call the method; otherwise rename it, or call it qualified as `lib::f(…)`. |
| `linked-group-double-fill` | Fill the group through one member: the other route sees the same records.  If the fields were meant to be two separate collections, give each its own element type. |
| `else-never-runs` | Drop the `?` (or the `?? T { … }`) from the place: `k[5].f = v else { … }` names nothing when the element is absent, so the write does not take and the arm runs.  If writing into a default record was the point, drop the `else`. |
| `exposed-write` | Move the write after `release(tag, v)`, or write into a copy (`w = v`) and expose that again when it is done.  To change what the host sees each frame, `release`, write, and `expose` again — or hand it a fresh value with `deliver`. |
| `view-written-back` | Bind the saved value as a copy, so it keeps what the place held at the bind; the write-back then restores it.  A struct place: `keep = Lib { ..st.lib }`; a struct-enum place the same way, naming the enum: `saved = Ty { ..v.expect }`.  If the view was meant to follow the place, drop the write-back: it copies the place onto itself. |
| `long-routine` | Split the function into parts of at most 100 lines, each one idea, or say why it is one with `#long "<why>"` on the line above it: a reason a reader can check against the code (*one arm per opcode*, *one table of cases*), never *long*.  `#long "inherited"` marks only a function that was over the bar before the warning (CODE.md § Functions). |
| `dropped-result` | Read what the call answers — check the `FileResult`, test the optional — or, when the drop is meant, write `_ = ` before the call (`_ = delete(tmp);`).  `loft fix --apply` writes the `_ = ` at every site; read each before taking it, since a drop the program did not mean is what the warning exists for.  A statement that does nothing (`x == 2;`) was meant as something else, mostly a write: `x = 2;`.  Write that, or delete the statement. |
| `self-compare` | Name the other value: one side is usually a slip (`p.y == p.y` for `p.y == q.y`).  To ask whether a value is there, write `x != null`; `x == x` is true for a null and for a NaN too, so it never asked that. |
| `self-assign` | Delete the statement, or name the value that was meant.  To keep a parameter from being reported as unread, name it `_x`. |
| `loop-without-end` | Say what ends the loop, on the line above it: `#decreases <measure>` gives an integer that falls every round, `len(v) - i` or the work left, and it is CHECKED, so it proves the end; `#ends "<what ends it>"` names the variable that reaches its limit or the input that runs out; `#bound <most rounds>` is the same said as a number, and it is CHECKED (past it, a development run halts and names the loop); `#endless "<why it runs on>"` is for a loop meant never to end, a program's main loop.  A loop that can be a `for` over a closed range, or over a collection its body does not add to, needs no marker, and so does a `while` that steps one counter toward a fixed bound every round. |
| `stale-loop-mark` | Remove the marker line: the loop ends of its own, and the warning names what ends it. |
| `stale-long-mark` | Remove the `#long` line: the function fits the bar now. |
| `use-circle` (advice) | Look at the circle the advice writes out, and at its step with the fewest names: what does the one file take from the other there?  Move those types and functions to a file that uses none of the group, and `use` that one from both.  Where a function low in the program calls one high up, give it the value or the function as a parameter instead, so the `use` goes. |
| `avoidable-copy` (advice) | Move the line that reads the source again above the copy, or drop that line when its value is never read.  When neither holds the copy is necessary and nothing is reported. |

## When a correct program drowns in warnings — owed mechanisms

**A large, correct program built the plain way should get almost no warnings.**  Only big and
complex programs show where loft falls short of that: small programs never meet these
use-cases, so the self-hosted compiler (loft-in-loft, `selfhost/front`) is where they surface,
and its warnings are the worklist, not an anomaly of that program.  It gets hundreds, and that
is a problem in itself: the warnings that matter — the ones its authors are actively looking
for — are lost in the rest.  Filtering is possible (`--no-warnings`, a code switched off) but is a band-aid: it
hides the next real finding as well, and it leaves the language without the construction the
warning should have pointed to.  The cure is on loft's side:

- a construction a program needs and loft lacks is BUILT, so the program can say what it means
  without a warning;
- a warning that stays names an EASY construction for the code in front of it — one a
  programmer reaches for without restructuring a function; a cure such as "rewrite the
  recursion as a `while` loop" is not one;
- an advice that fires on most functions of a real program (too many parameters, a literal
  that leaves fields at their zero) is recalibrated against such programs, or given the
  construction it implies.

Measure, per code, on the self-hosted front end:

```
loft introspect selfhost/front/elab.loft 2>&1 >/dev/null | grep -oE '^(warning|advice)\[[a-z-]+\]' | sort | uniq -c | sort -rn
```

The codes that dominate it, and what is missing for each:

| code | what the program meets | owed |
|---|---|---|
| `tail-call-not-jumped` | a tree walk that recurses with a value made for the call (a fresh node, a local) | the jump itself for such an argument (the frame hands the value on), or no warning where the depth is bounded by the data; a loop rewrite is not an easy cure |
| `too-many-parameters` (advice) | compiler passes that thread a context and several tables through every helper | a cheap way to group them (a context record passed by `&` that costs nothing to read), and a nudge calibrated on code that genuinely needs the values |
| `omitted-field-zero` (advice) | records with many fields where zero is the intended start | the mechanism exists — a default on the field (`field: T = v`, LOFT.md) — but the advice does not name it; it should, with the field's declaration as the place |
| `api-redoes-per-field` (advice) | readers that build a value from a node and answer one part of it | the construction it implies, named in the advice (answer the built value, or a tuple), or a narrower trigger |
| `never-read` | locals assigned and never read (`block = match …`) | to read per site: a dead local is the author's to delete; a binding the code needs for another reason (an effect, a typing) is a construction loft lacks, and the warning should name the one to use |

A row stays here while the self-hosted front end meets the code where its code is correct and
the warning names no construction its authors would adopt.

## Where the caret stands

A warning about a stored value stands on the VALUE — the code the cure rewrites — never on the
slot it lands in.  A value with no position of its own (a local read, an `if` the parser built)
is anchored on its first token, or on the `if` arm the cure describes; each store site hands
that position to the store check.  `tests/nstore_caret.rs` holds every store site to it.
