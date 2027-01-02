<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# formal/calls.md — small-step semantics for function calls (strict)

**Catalogue:** @F3 (scalar/call core), @PLN87 (parameter binding), @PLN89 (differential oracle).

> **Rules then deviations** (see [README](README.md)). This is the small-step relation for a
> **function call and return** — argument evaluation, parameter binding, the frame, and the
> result. It is the most load-bearing form operational.md left unwritten. It extends
> [operational.md](operational.md) (eval order, `return`), [heap.md](heap.md) (the parameter
> binding + return value are heap facts), and [binding.md](binding.md) (a `&` parameter is the
> explicit write-back). Every rule below is a **user-visible contract** verified on both
> backends, not a test artefact.

## The one thing to get right

loft's parameter passing is **not** uniform "by value" or "by reference" — it is by TYPE:

- a **scalar** parameter is a **copy** (mutating it never touches the caller);
- a **heap** parameter (struct / vector / collection) is **shared** — a field/element
  **mutation THROUGH it is visible to the caller** — BUT a **whole-value reassignment** of the
  parameter rebinds **locally** (no write-back).

This is exactly the fact [capabilities.md](capabilities.md)'s raw-write rule rests on ("a write
whose root is a parameter mutates the caller"), and it is the contract a user must know to reason
about a call's effects.

## Notation

Uses [operational.md](operational.md)'s `⟨e, σ⟩ → ⟨e', σ'⟩` and [heap.md](heap.md)'s heap `H`.
`f(p₁…pₙ) { body }` is a function; a call is `f(a₁…aₙ)`.

---

## Rules

### Arguments evaluate left to right, before the body

```
  (F-Args)   in f(a₁, …, aₙ), reduce a₁ to a value first, then a₂, …, then aₙ — left to right,
             each fully, BEFORE the body runs.  Any side effect in an argument happens in that
             order (operational.md E-Left, lifted to n-ary calls).
```

**In words.** All arguments are evaluated, left to right, before the function body begins — so
`add(tag("A"), tag("B"))` prints `A` then `B`, then calls `add`. A call is strict (call-by-value
in the evaluation-order sense: arguments are values before the body sees them); loft has no lazy
arguments.

### Arity — every required parameter must be supplied (static)

```
  (F-Arity)   a call `f(a₁…aₖ)` is WELL-FORMED (checked before the program runs) only if every
              parameter is filled.  A parameter is filled by a positional argument, a named
              argument (`name: e`), or — when no argument targets it — a DEFAULT: a `= e` default
              (bound to e) or a nullable type `τ?` (bound to null).  A parameter with NEITHER a
              default nor a nullable type is REQUIRED: omitting it is a COMPILE ERROR (too FEW
              arguments), and supplying more arguments than parameters is a COMPILE ERROR (too
              MANY).  A compiler-inserted slot (a return buffer) is not a user parameter and is
              exempt from the requirement.
```

**In words.** Every parameter must get a value. A parameter is optional only if it declares a
default (`= e`) or is nullable (`τ?`, which defaults to `null`); otherwise it is required, and
omitting it is a compile error — `missing argument for parameter '…' — the call supplies too few
arguments` — just as passing extra arguments is (`Too many parameters`). loft does **not** silently
fill a missing argument: an earlier "defaulted-null" lenience (a missing argument quietly became
`null`/empty) was **removed** (2026-07-17), because it was a footgun — a missing function-typed
argument filled a broken value and crashed the stdlib, and a missing scalar silently read `null`.
Named arguments may fill parameters out of order and skip a middle parameter that carries a default
(`f(a: 1, c: 3)` when `b` has one). Verified both backends. (Arity is about the *count*; a supplied
argument's *nullability* is checked separately — passing a `τ?` value into a non-null parameter
warns, or errors for a narrow width: [types.md](types.md)'s `N-Store` rule at the call-argument
site.)

```
  (F-Default)  a `= e` default fills its parameter at EACH call that omits the argument, in the
               CALLER, with every EARLIER parameter bound to the argument that call supplied for
               it — `h(1)` for `fn h(k: integer, t: (integer, integer) = (k, 9))` is `h(1, (1, 9))`.
               Whatever `e`'s shape (a literal, a tuple, a record, an `if` or `match`, a call), a
               default is well-formed exactly where the same `e` written as the argument is, and
               it answers what that argument would.
  (F-Default-Held)  a call through a local variable fills an omitted argument by (F-Default)
               where every function the body assigns to the variable has the SAME default there.
               What the variable holds is read off its assignments — a named function, a lambda,
               another such variable, a captured one — wherever in the body they stand; where two
               of them differ in that default, or one has none, the call is refused and the
               argument has to be written.  A parameter, a field, an element, an answer of a call
               and a variable whose type is written say only the function type, which has no
               defaults.
  (F-Default-Fit)  the NAME of a function `f`, where a function type `fn(τ₁, …, τₙ) -> ρ` is
               written, also has that type when `f` has more than n parameters, its first n are
               `τ₁ … τₙ`, it answers `ρ` and a direct call may omit every one after them.  It then
               means `fn(p₁: τ₁, …, pₙ: τₙ) -> ρ { f(p₁, …, pₙ) }`: (F-Default) fills the rest at
               each call.  A written type is a parameter's, a field's, a variable's, a function's
               answer or an element's, or the one a variable has by an earlier assignment; two arms
               or two elements that name no type give each other none.  A lambda and a variable
               have only the type they were given.
  (F-Default-Field)  a field's `= e` default fills the field at EACH construction that omits
               it, after every field that construction writes and in declaration order, with
               `$` bound to the record as it stands — so a default (`= e` or `init(e)`) reads,
               directly or through a computed field, only a field declared above it or a field
               with no default.  A read of one filled after it — a default or a computed field
               declared below, the field itself, or `$` used whole — is refused at the
               declaration.  Any other `e` well-formed as that field's value is well-formed as
               its default.  A store upgrade fills a field the stored records lack in the same
               way, record by record (plans/196), and so does a read of a text or a `JsonValue`
               (`text as T`, `T.parse(…)`) a field the document leaves out, or gives a `null` or a
               value that does not fit where the field takes its default: `$` is the record with
               every member the document gives it, whatever their order, and the values in it
               complete.  An entry is filed in its collection after its fields are filled, so a key
               may be such a default.
```

**In words.** A field default is read top-down: whatever it reads is already filled, because
it is declared above or never filled at all — `a: integer = $.c * 2, c: integer = 7` would
read `c` before its default, so the declaration says `c` first (the refusal and the shapes that
stay: `loft-suite/rules/calls/F-Default-Field/a-default-that-reads-a-field-filled-after-it-is-refused.loft`,
`a-default-reads-the-fields-filled-before-it.loft`).

A variable that holds a function is called as the function is: `f = move; f(a, b)` reads the
default of `move` beside `f(a, b)` as it does beside `move(a, b)`, because the assignments that say
so stand in the same body.  Nothing at run time carries it.

A default is shorthand for writing the argument yourself, with the earlier
arguments already in hand.  The compiler either replays the default's expression at the call site
(substituting the call's own arguments for the earlier parameters) or lowers it into a small
function that takes them — which one is an implementation choice, and neither may change the
answer.  Guarded by `loft-suite/rules/calls/F-Default/a-default-reads-the-earlier-arguments-of-its-call.loft` (the
values) and `a-default-is-well-formed-wherever-the-same-argument-is.loft` (a lowered default well-formed where its
argument is), and `1758-a-text-tuple-default-answers-what-its-argument-would.loft` (a lowered default
returning a lifetime-bearing tuple is boxed like a declared one and unboxed where it becomes the
argument, `@FR-F-Ret`).

### The call binds parameters and yields the return value

```
  (F-Call)   ⟨f(v₁…vₙ), σ⟩ → ⟨r, σ'⟩
               where a fresh frame binds pᵢ per F-Param* below, body runs to a return value r,
               and the frame is dropped (its owned locals freed, heap.md H-Free).
  (F-Return) `return e` exits the current call with e; a function whose body ends in an
             expression returns that expression (the implicit tail return).
  (F-Drop)   …unless the function is DECLARED with no return type: then a value-typed tail
             expression is a STATEMENT.  It is evaluated for its effects, its value is
             discarded, and the function returns nothing.
  (F-Block)  the same rule one level in: a `{ … }` block ending in an expression YIELDS that
             expression, wherever the block stands, and the value flows out to whatever reads
             it.  It is discarded only where the BLOCK itself is a statement — a `;`-terminated
             one, a loop body, or the body a function drops by F-Drop.
             So a block (or an `if`) that ends in a value and is followed by another statement
             needs that `;`: `{ a + 10 } b = 5` is a syntax error, while a block whose last
             statement has no value ends its statement by itself (loft#2040's suite cell).
  (F-Rec)    a call to the same (or a mutually-recursive) function gets its OWN fresh frame —
             recursion is ordinary, bounded only by the stack.  EXCEPTION: a SELF-call in
             tail position reuses the frame, `(R-TailSelf)` (rewrites.md) — it is a jump,
             bounded by nothing; a self-call that is an operand, or whose value is bound to a
             local before it is returned (`r = f(…); r`), is a call under this rule.
```

**In words.** Calling runs the body in a fresh frame with the parameters bound, and the value the
body returns is the call's result; the frame's own temporaries are released when it returns.
`return e` leaves early; a function whose last statement is an expression returns it without an
explicit `return`. Recursion is just a call with a fresh frame.

`(F-Block)` is what `(F-Return)` and `(F-Drop)` are the two function-level cases of, and it
is written down because it did not hold: `fn f() -> integer { { 5 } }` answered `null` on the
interpreter and `0` on `--native`, and `fn g() -> integer { n = 5; { n } }` answered `5` on
one and `0` on the other. A block reaching the expression parser is parsed against `Void` —
a statement, as far as that site can tell — so its tail was dropped even where its value was
the function's. The type flowed out correctly the whole time, which is why the function
type-checked and nothing said anything (loft#1076).

`(F-Drop)` is the edge `(F-Return)` alone cannot answer, and it was written after the two
backends disagreed about it (loft#1075). `fn main() { store_persist_copy(h, "…") }` ends in a
call that returns a `boolean`, and `main` returns nothing — so "returns that expression" has
nowhere to put it. The answer is the one the language already had everywhere else: a value
expression in statement position is evaluated and discarded, and the tail of a void function is
a statement like any other. The tail still RUNS — the discard is of the value, not of the work —
and `f()` and `f();` are the same program. Nothing it owns survives the call (measured: a
heap-returning tail discarded 800 000 times holds a flat resident size).

### Parameter binding — by TYPE, not uniform

The rules below bind the parameters of every function, a lambda included (`fn(p: V) { … }`
and `|p| { … }`), whichever body declares it.

```
  (F-ParamScalar)  a scalar parameter (integer/float/single/boolean/character) is bound to a
                   COPY of the argument: nothing the callee does changes the caller's value.
  (F-ParamText)    a `text` parameter is bound to the argument's VALUE at the call, whatever the
                   argument is read from: `f(w, w.rs[0].name)` hands `f` the name as it was, and
                   a callee that grows, rewrites or frees the store the field lives in — through
                   another parameter, at any depth, or through a closure — does not change the
                   parameter.  Reading the argument as a view of the store is a representation
                   choice, admitted only where nothing the call runs can write a store
                   (loft#2203).
  (F-ParamHeap)    a heap parameter (a struct that is not a value struct / a vector / a keyed
                   collection) is bound so that the
                   parameter and the caller's argument share the same store: a MUTATION THROUGH
                   the parameter — `p.field = v`, `p[i] = v`, `p.field += …` — IS VISIBLE to the
                   caller.  Passing the SAME place (or an overlapping projection not refused by
                   binding.md B-Ref-Reshape) to two or more heap parameters of one call (`both(a, a)`,
                   `step(o, o.inner)`) binds each parameter to that shared store: a mutation through
                   one parameter is immediately visible through the other in evaluation order, even
                   when the other parameter is declared `const` (`const` restricts writes through
                   that name, never aliasing through a sibling parameter).
                   A WHOLE-VALUE write through a `&` parameter (F-ParamRef) replaces the place's
                   contents, so a sibling parameter given the same place sees the new value, as it
                   sees a field write — a record, an optional record, a vector, a keyed
                   collection, at any depth of forwarding.  A sibling that names a part the write
                   removes (an element past the new end, the record a `&R?` written null releases)
                   is refused while it is live after the write (binding.md B-Ref-Reshape).  A
                   `text` parameter is the argument's value at the call (F-ParamText), and does
                   not see it.
  (F-ParamGrow)    STRUCTURAL change is mutation, not replacement, so it is visible on the same
                   terms: `p += [x]`, `p.remove(i)`, `p.clear()` and a re-key all change the
                   shared store and the CALLER SEES THEM, at every container kind (vector,
                   hash, sorted, index) and with no `&`.  `&` is not what makes a callee able
                   to GROW its argument; nothing does, because the argument was never copied.
  (F-ParamNoAssign) a parameter that is not `&` — plain or `const`, of every type — is never
                   the target of `=` in its body: the program gives the new value a name of its
                   own (`next = …`), or declares the parameter `&T` to replace the caller's value
                   (F-ParamRef) — except where the write fills a default (`x = x ?? 0`, or `x`
                   written where a test proved it null): `&` would write the default into the
                   caller's variable and refuse `f(null)`, so the new name is the one cure
                   (`next = x ?? …`).  A tuple member (`(p, q) = …`) is a target too.  `⊕=` and a write
                   to a part stay (F-ParamHeap, F-ParamGrow, operators.md Op-Compound): the
                   distinction is mutate-through (visible) vs replace, and replace is the one
                   thing `&` adds.
  (F-ParamTuple)   a by-value TUPLE parameter is bound to the argument's VALUE, every member
                   included: a tuple is a value (tuples.md `T-Record` is its layout), so a write
                   to a member (`t.1 = v`, `t.0 = r`) and a write THROUGH a heap member
                   (`t.0.x = v`, `t.0 += [x]`, `t.0` handed to a callee that writes it) change
                   the callee's tuple only; the caller's is UNCHANGED.  `&(…)` (tuples.md
                   `T-Ref`) is the write-back channel.  A callee that only reads shares the
                   caller's members — a representation choice no program can observe.
  (F-ParamValue)   a plain VALUE-STRUCT parameter, `self` included, is bound to the argument's
                   VALUE at the call, as a tuple is (F-ParamTuple): a write to a field of it
                   changes the callee's value only (a write to it whole is refused,
                   F-ParamNoAssign), and a write that reaches the
                   argument's place by another route while the call runs (another parameter, a
                   closure, a callee at any depth) does not change the parameter.  `&V` is the
                   write-back channel (F-ParamRef).  Reading the argument as a view of its place
                   is a representation choice, admitted only where nothing the call runs can
                   write a store, the condition (F-ParamText) states for a text, and the callee
                   only reads the value: one it returns, stores or captures is its own (@C198).
                   A hook's `self` is no such parameter: the hook acts on the value itself —
                   the one ending, the new copy, the format target (operators.md Op-Hook).
  (F-ParamRef)     a `&`-typed parameter (binding.md) is the EXPLICIT write-back channel: a
                   whole-value `p = e` on a `&T` parameter DOES write through to the caller.
                   It is TRANSITIVE: passing a `&T` parameter on to another `&T` parameter
                   forwards the reference rather than dereferencing it, so the innermost
                   reassignment reaches the outermost caller at any depth.  A forwarder
                   therefore needs the `&` even though its own body never assigns.
                   The argument is a PLACE (binding.md B-Ref-Lvalue): a variable, a field, an
                   element — an out-of-line field included, whose whole write is the field
                   write (binding.md B-OutOfLine).  Two `&` arguments, one place inside the
                   other (`zap(t.left, t.left.left)`), are refused where the callee writes the
                   outer whole — in its body or in what it calls; a callee behind a function
                   value is taken to — since that write ends the inner place (@C184).  The
                   same place twice is one place (B-Ref-Alias).  A write through the
                   parameter lands in the place WHEN THE CALLEE MAKES IT: a whole write of a
                   record is written into the record the link names, so a second path to the
                   place reads it at once and nothing is stored back after the call (@C185).
                   A nullable record and a struct-enum are written into alike; an empty
                   nullable place is given a fresh record first, which the place then holds
                   and releases (a `&S?` of a struct held out of line is a slot link, whose
                   write is the slot's own).  A local a closure captures is refused at a call
                   that may give it a new record (L-CapHeap).
                   A whole write into the outer of the two places above ends only what hangs
                   below an out-of-line step inside it — a child record, an element — and an
                   in-line place inside it stays a place.
```

**In words.** What a call can do to its arguments depends on the type. A **scalar** argument is
copied — the callee can never change the caller's number. A **struct/vector** argument is
**shared**: if the callee writes a field or element (`e.hp = 0`, `v[i] = x`), the caller sees it —
this is deliberate (no deep copy on every call, and it is how a mod "manages the entities it is
given"). Growing or shrinking it is the same kind of act on the same store, so `v += [x]`,
`v.remove(0)` and `v.clear()` are visible too. But **replacing** the whole value (`v = [1,2]`)
is refused on a plain parameter: the callee gives the new value a name of its own, or declares
the parameter `&T` ([binding.md](binding.md)) — the one explicit channel that writes it back.
(Verified: `e.h=99` in a callee ⇒ caller sees `99`; `n=n+1` and `v=[9,9]` on a plain parameter
are refused, `v: &vector` gives the caller `[9,9]`.)

**A plain parameter handed to a `&` parameter.** `(F-ParamNoAssign)` refuses the whole write in
the body, and `(B-Ref-Source)` refuses the hand-off that would let a callee make it: a plain
parameter is not handed to a `&` parameter that can write it, so the caller's record is replaced
only through a chain of `&` parameters, each of which says so.  A `&const` parameter takes it,
since it cannot write the record.

    fn replace(b: &B)      { b = B { items: [9, 9] }; }
    fn forward(b: B)       { replace(b); }              // refused: `b` is not `&`
    fn forward2(b: &B)     { replace(b); }              // the caller's record is replaced

**A PARAMETER is not a BIND, and reading one as the other is what put the opposite claim into two
shipped documents.** `binding.md` `(B-Copy)` says a plain bind COPIES — `c = b; c += [4]` leaves
`b` at its old length — and a SLICE is a fresh vector for the same reason, so `w = a[1..4];
w += [9]` leaves `a` alone. Neither fact is about parameters. A parameter aliases
(`F-ParamHeap`), which `binding.md` `(B-Ref-Reshape)` already says in as many words: *"A plain
PARAMETER is NOT exempt: it aliases the caller's element exactly as a `&` one does (calls.md
F-ParamHeap), so the rule keys on the aliasing relation, not on the token."* LOFT_DESIGN.md § Ref-param
vector append and the reference's Vector chapter both promised that `v += [x]` on a non-`&`
parameter was callee-local; it never was, on either backend, and the rules said so from the other
end (loft#1251). Pinned by
`loft-suite/rules/calls/F-ParamGrow/1251-a-heap-parameter-is-shared-not-copied.loft` — a table over
{append, element write, remove, clear, replace} × {plain, `&`} × {vector, hash, sorted}, plus the
bind and slice controls that make the three cases distinguishable.

**What `&` buys on a collection, given that.** Exactly one thing a caller can observe: whole-value
REPLACEMENT (`v = [7,7]` writes back through a `&vector<T>` and does not through a plain one).
That is worth knowing, because "if a plain parameter grows the caller's vector anyway, `&` adds
nothing observable" is the natural next thought and it is false. `&` is still worth writing where
a signature should say *"this function replaces what you hand it"*; it is not the permission slip
for appending.

**`F-ParamHeap` has a static consequence at the CALL SITE.** Because a heap parameter aliases the
caller's argument, handing a callee both a container and a reference INTO that container
(`f(v[i], v)`) gives it two names for the same store — and if `f` DISTURBS the container
parameter (removes from it or grows it, at any depth), the reference names an element that moved
and a write through it is lost. That call does not compile ([binding.md](binding.md)
`B-Ref-Reshape`, @PLN130 F9 / loft#779, loft#1554). Note it is `F-ParamHeap`, not the `&`
spelling, that makes this a hazard — on BOTH sides: a PLAIN struct parameter aliases the caller's
element exactly as a `&` one does, and a plain `vector` or struct CONTAINER parameter is the
caller's container exactly as a `&vector` one is, so the container may also be a field inside one
(`shift(b.items[2], b)`). A growth of a SIBLING field (`b.spare`) moves nothing the element names
and compiles. This is the only static rejection at a call site besides `F-Arity`: passing one place
to two heap parameters without container disturbance (`both(a, a)`) is well-formed and aliases inside
the callee (`loft-suite/rules/calls/F-ParamHeap/same-place-heap-parameters-alias.loft`).  Because two
heap parameters (or one parameter and a field reachable from another) may name the same store at
runtime, the C backend (`src/c/`) must not emit C99 `restrict` on heap pointer parameters without a
static disjointness proof over arguments and reachable fields.

### The return value is independent

```
  (F-Ret)    the value a function returns is a FRESH, independent value: a caller that mutates
             one call's result does not affect another call's result, nor any of the callee's
             (now-dropped) locals.  A function that returns a whole heap value hands out an
             OWNED value (heap.md H-Alloc / the return-buffer), never a view of a local.
             EXCEPTION: a `-> &T` return ([binding.md](binding.md) `B-RefType-Return`) is an
             explicit borrow of an addressable place in one parameter's lifetime: the call
             stands for that place rather than returning a fresh value.
             A function on a circle of two or more that call each other answers no record of an
             argument as a borrow: it copies the record into the return buffer, since whose
             record a partner answers would hang on the partner asked first.
             A result that BORROWS a visible argument — the `{Attr(param)}` return of (O-Move) —
             is not fresh, and (B-Copy) copies it at the bind that takes it, reassigned or
             chosen by an `if`, on both backends (O-NoDiverge).  Where a drop hook of the
             callee's own locals may write what is borrowed, the copy is made in the return
             buffer before the first release instead, so the answer is the value the last
             expression had (heap.md H-Drop); a function that hands such an answer on does
             the same.  A return that borrows a
             closure's own capture
             is declined rather than copied (loft#1353).  The return is the JOIN of every
             delivery site, each early `return` and the tail, per specialisation (G-Mono): a
             parameter returned on one path and a fresh value on another hand the caller an
             owned value on both, the bind guarded by store identity (loft#1884).
             Every `return` is such a delivery, an early one included: an owned text result
             reaches the caller's hidden `&text` buffer from `return <call>`, `return a ??
             b` and `return t[0][0]` as from the tail (loft#1338), and what the frame
             minted and did not deliver is freed by (F-Call)'s drop — never both for one
             buffer (loft#1357).
```

**In words.** Two calls to the same function give you two independent results — mutating one never
shows up in the other (verified: `a = mk(); a[0]=99; b = mk()` leaves `b[0]==1`). A function never
leaks a view of its own local: the returned heap value is owned by the caller. The only borrow you
can get back is an explicit `&T` return, which binding.md governs.

**A generic's instance owes exactly this, and nothing in the rule distinguishes it.**  The
declaration defers a generic's return promotion to instantiation, and for a long time nothing at
instantiation received it, so `fn same<T>(x: T) -> T { x }` bound to a struct, a vector or a keyed
collection handed the argument up while its concrete twin copied — measured on the 48-cell
independence matrix the sentence above states, 13 generic cells wrong on both backends and every
concrete one right (D-call-13, QUALITY-history.md B7t).  The concrete twin is the oracle for the instance.

### A method belongs to a type, and a `?` is not part of that name

```
  (F-Recv)   a method's RECEIVER type may carry `?`, and the two spellings are TWO
             DEFINITIONS: the def key carries the `?` (@PLN25), so `m(τ)` and `m(τ?)` may both
             be declared, in either order.  A call reaches the one spelled for its receiver's
             own nullability when that one is declared, and the other one otherwise — a `τ?`
             receiver reaching `m(τ)` is (N-Store)'s case and warns, a `τ` receiver reaching
             `m(τ?)` is (N-Intro) and is free.  A call on an absent receiver reaches `m(τ?)`
             with `self == null`, which is the whole point of the spelling.  The two call
             SPELLINGS, `x.m(…)` and `m(x, …)`, resolve identically.
             And the receiver is not special: a `both`/`self` overload pair takes uniform
             nullability, so a `τ?` ARGUMENT in any later position reaches `m(τ?, …)` when it
             is declared, whichever spelling the call uses — null propagates regardless of
             position, which is what the nullable body exists to do.
```

**In words.** `m(τ)` and `m(τ?)` are one method with two bodies, and which body runs is decided
by the receiver you have, not by the order you wrote them in. Declaring only one is the ordinary
case and it answers every receiver: the dense body takes a nullable receiver with a warning, the
nullable body takes a dense receiver for nothing.

**The argument clause is @PLN25 F1b(b) written down** — `max(5, a?)` reaches the overload
`max(a?, 5)` does — and it was true of the bare spelling only until 2026-09-14: `p.mix(n?)`
ran the dense body with `n` turned null in a non-null parameter, warning, while `mix(p, n?)`
beside it ran the nullable one (D-call-21).

**The identical-resolution sentence is the one that carries the weight**, because two spellings of one call are
two different pieces of code in the compiler and they disagreed in BOTH directions (loft#1432).
`x.m()` resolved through the type's ATTRIBUTE TABLE, which holds one routine per name — so with
both overloads declared, an absent receiver ran the DENSE body while `m(x)` beside it ran the
nullable one, and the nullable overload was not merely unreachable but inert. With only the
nullable overload declared it ran the other way: `x.m()` answered and `m(x)` was refused as an
unknown function, because the fallback list named the nullable receiver's direction and not the
dense one's.

So the attribute slot carries a method's NAME — membership, and what every enumeration site
reads — and never the choice between its overloads. That choice has one home, and both call
spellings ask it.  An operator is a third spelling of its `Op<Name>` call and asks it too
(`Parser::user_op_method`), and so does a bounded generic's monomorph: the slot's incumbent is
only the overload declared FIRST, so `a - 1` reaches `OpMin(self: V, o: integer)` in either
declaration order beside `OpMin(self: V, o: V)`
(`loft-suite/rules/calls/F-Recv/1817-an-operator-reaches-every-overload-of-its-second-operand.loft`).

The site this rule is about is the one that ENUMERATES: the synthesised variant dispatcher
(@F20) walks the implementations of an enum's variants, and asked for a bare
`Type::Reference(v)` it saw none of the `τ?` ones. The dispatch then fell to the
no-variant-matched tail and answered another variant's bytes on `--interpret` and `0` on
`--native`, while the DIRECT call on the same variant was right — and the
"no implementation of `area` for variant `Square`" warning named an implementation written
five lines above it (loft#1427). One home answers it: `Data::receiver_def_nr`.

*Anchors:* `Data::receiver_def_nr` (`src/data/functions.rs`), its three readers in
`src/parser/definitions.rs` (`enum_fn`, `enum_numbers`, `refuse_uncovered_variants`) and
`one_implementation_per_variant`, which keeps a variant's DENSE overload where both are
declared — the one a direct call takes; `loft-suite/rules/calls/F-Recv/a-call-reaches-the-method-spelled-for-its-receivers-nullability.loft`,
`1427b-…`, and the refusal half in `tests/parse_errors.rs`
(`nullable_receiver_implements_its_variant`), which fails on the extra report a `.loft` guard
cannot see.

### One name, one body per receiver type

```
  (F-OneBody) a name has ONE body per receiver type across its two call spellings.  A `self`
              or `both` method m(τ, …) and a plain-parameter function m(τ, …) — first
              parameter of the same type τ, at any arity — are REFUSED at whichever is
              declared second, in either order, within one source: `x.m(…)` would reach one
              body and `m(x, …)` the other.  The one definition that answers both spellings
              is the `self` method, `fn m(self: τ, …)`, in the stdlib, a library and a
              program alike; `both` is a deprecated spelling of `self` (@C123).  A plain
              function whose first parameter has ANOTHER type (`m(q: Qt)` beside
              `m(self: Pt)`) is an overload, kept live by its argument type.
```

**In words.** Two implementations under one name confuse any reader: when `p.doit()` and
`doit(p)` can differ, knowing what a line does means knowing how loft resolves it (owner,
2026-09-15).  So a program says it once.  Both spellings stay, for two programmers: `v.sin()`
from muscle memory built in Rust, where the receiver's float width decides, and `sin(v)` for
one who never learned that convention and should not be forced into it.  A `self` method answers
both ((F-Recv)), and an import list reaches it by name; `both`, which once was the only spelling
an import list could find, therefore names nothing more and is deprecated (@C123).

Before this was refused in both orders the free function simply went dead: `doit(p)` resolves
the method key first, so `fn doit(self: Pt)` followed by `fn doit(p: Pt)` answered the method's
value from both spellings with no diagnostic, and so did the opposite order.  Only a `both` method
followed by the function was caught, because only `both` registers a bare-name dispatcher.

A stdlib method is one whether its declaration carries it or the parser answers it by its form:
`map`, `filter` and `reduce` on a generator or a keyed collection ((I-Map), (I-Filter),
(I-Reduce)), and `len` on an `index`.  A program's or a library's method of that name on that
receiver is refused, so `g.filter(p)` means the stdlib's whatever library is on the path.

Across SOURCES the rule is @C97's: a library's plain function beside a STDLIB method of its name
stays legal (the library is module-scoped, so the stdlib can grow) and is warned
`shadowed-by-method`, because its bare name belongs to the stdlib; a program's function beside a
stdlib method is this refusal (@C95).  A generic template is keyed the same way, so
`fn pick<T>(self: vector<T>)` beside `fn pick<T>(v: vector<T>)` is refused too.

*Anchors:* `Data::add_fn` (`src/data/functions.rs`, `shadowed_method` / `shadowed_free` / `answered_by_form`);
`loft-suite/attic/scripts/a-method-and-a-function-of-one-name-on-one-type-are-refused.loft`;
DESIGN_DECISIONS.md @C123.

### A library's surface is its `pub` items, by either spelling

```
  (F-Surface) a library L's surface is the items L declares `pub` and the names L passes on
              with `pub use`.  A program reaches L's surface by `use L::*` / `use L::(…)` or
              by the qualifier `L::name`, and NEITHER spelling reaches anything else:
                - an item L declares without `pub` is refused — "`name` is not `pub` in `L`";
                - a name L only imports for its own use (a plain `use`, @C98) is refused,
                  naming the qualifier of the library that owns it.
              L's own code reaches all of its items.  A package qualifying its OWN name
              (`L::name` inside L) means "in this file" and is not an outside reach.

  (F-Std)     the standard library is a library: a name a program or a library WRITES
              reaches its `pub` items only (C23-R6).  An item it keeps without `pub` — an
              operator function (`OpAddInt`), the operator table's group names (`OpAdd`), a
              target the compiler lowers to (`struct_to_json`, `get_store_lock`,
              `parallel_for`) — is not in the program's namespace: the program may define
              that name for itself and then reaches its own definition, and with none the
              name is unknown.  What the compiler lowers to stays the stdlib's item, whatever
              the program defines (C23-R4: no spelling is the language's).

  (F-Code)    a function has a BODY, or an annotation that says where its code is: `#c` (a C
              symbol) or `#native`.  One with neither is refused where it is declared, on every
              route.  An interface's method declaration is no function of its own: the type
              supplies it.  A standard-library declaration may also be a template (`#rust`), a
              form the compiler lowers (`#builtin`), or a native the loft binary carries under
              its name; one the binary does not carry is refused the same.

  (F-Test)    a TEST is a zero-parameter function written `#test` on the line before its
              definition (C23-R10).  `loft --tests` runs a file's tests, and a program
              without `main` is run as its tests — the same functions on every backend
              (C23-D1).  A test's name selecting it to run is not one of its arguments:
              `arguments()` inside a test lists only what follows the selector, `[]` under
              `loft --tests`.  A name means nothing: a helper named `test_data` is a helper,
              and a file that marks no test runs every zero-parameter function, a `test_*`
              among them.  `#test` before anything else, or before a function with
              parameters, is refused.

  (F-Mark)    a DEVIATION MARKER says, with its reason, that a routine or a loop departs
              from the coding standard on purpose (@C199).  On the lines before a
              function, in any order with `#test` and on either side of `pub`:
              `#recursive "<what bounds the depth>"`, `#recursive unbounded "<why>"`,
              `#long "<why>"`, `#unmeasured "<why>"`, `#allocates "<why>"`.  At the start
              of a statement, on the line before the `for` or `while` it speaks for:
              `#ends "<why>"`, `#bound <expression>`, `#decreases <expression>`,
              `#endless "<why>"`.  A marker changes no answer but a `#bound` the loop runs
              past (F-Bound) or a `#decreases` measure that does not fall (F-Decreases); it
              is kept with its routine.  In a shipped build (`--ship`) a marker's
              expression is an assertion's (E-Assert, @C202): it is evaluated only when it
              has an effect, and checks nothing.  Refused: a marker with no
              text, or an empty one, where a text is asked; a routine marker before
              anything but a function; a loop marker before anything but a `for` or a
              `while`; an unknown word after a `#` at a statement's start.

  (F-Ends)    a LOOP WITH NO END OF ITS OWN — a `while`, a `for` over an open range, over
              the program's own iterator or over its own generator — says what ends it:
              one with none of `#ends`, `#bound`, `#decreases`, `#endless` (F-Mark) is
              warned (`loop-without-end`, @C199), unless the compiler proves it ends
              (F-Counted).  So does a `for` over a vector, a `sorted` or an
              `index` collection, or a slice or key range of one, whose BODY ADDS to the
              collection it walks — itself, or through a call handed the collection or a
              record that holds it, closed over the call graph (B-Disturb's map), or a call
              through a function value handed it: an element added ahead of the walk is
              given in its turn (I-Position), so what the body adds decides the end.  The
              place is the walked container without the element's index: a body that adds
              to `vv[1]` grows the walk of `vv[0]`.  What the body adds after REPLACING
              the collection, in the block of the replace, fills the replacement, which
              the walk never sees (I-Replace): it is not counted (a `clear` is no
              replace); so is what a block adds as it LEAVES the walk, ending in a
              `return` or a `break` of the walk itself.  A walk whose body is refused gets
              no verdict.  Every other `for` ENDS OF ITS OWN — a
              closed range, an enum's values, a text, a hash, radix or trie (walked as a
              snapshot), `#fields`, a `par` loop, a collection no body can name (a
              literal), or one its body does not add to — and a marker over it is warned
              (`stale-loop-mark`), as is a marker over a `while` the compiler proves ends
              (F-Counted).  A `for` over a standard-library cursor is neither warned nor
              stale.  Both gate under deny-warnings; the
              standard library and a package whose floor predates the coding standard are
              not measured, as (F-Long).

  (F-Bound)   `#bound e` above a loop is CHECKED (@C199): `e`, an integer, is read once,
              before the loop's header, and a round is counted each time the body is
              entered — a `continue` ends a counted round, the test that ends a `while` is
              none.  The round past `e` fails as `assert(false, …)` does, at the loop's
              line (E-Assert): a development run halts and names the loop, `--production`
              logs it and goes on.  A shipped build (`--ship`) carries no check (F-Mark).
              `e` of another type is refused, an `integer?`
              among them: a null bound bounds nothing.

  (F-Decreases) `#decreases e` above a loop is a CHECKED PROGRESS ASSERTION (@C203): `e`, an
              integer, is read where each round's body starts; below 0, or not below its
              value where the round before started, the round fails as `assert(false, …)`
              does, at the loop's line (E-Assert): a development run halts and names the
              loop, `--production` logs it and goes on.  So a loop that passes its checks
              runs at most its first measure plus one rounds.  A `continue` ends a round; the
              test that ends a `while` is none.  `e` of another type is refused, an
              `integer?` among them.  A sub-rule may hold it, though no other check (WF-Pure).
              A loop INVARIANT is an `assert` that starts the body:
              it is checked where each round starts, and costs a shipped build nothing
              (E-Assert).

  (F-Counted) a `while` ENDS OF ITS OWN (@C203) when its condition tests an integer
              COUNTER against a fixed BOUND — `c < b`, `c <= b`, `b < c` or `b <= c`, alone
              or as a conjunct of `&&` — where the bound is a literal or a variable the body
              never writes, and every write of the counter in the body is a statement of the
              body itself (not inside a branch or a nested block) stepping it toward the
              bound by a positive constant, at least one of them.  A reference taken to a
              variable (a `&` argument) counts as a write of it; a body with a `continue`
              anywhere, or a condition that writes anything, is never proved.  The same
              proof admits a sandboxed `while` (@PLN86).

  (F-Long)    a routine's LENGTH runs from the line of its `fn` to the line of the `}`
              that ends its body.  One over 100 lines carries `#long "<why it is one
              routine>"` (F-Mark); one without is warned (`long-routine`), and a `#long` on
              one of 100 lines or fewer is warned as stale (`stale-long-mark`) (@C199).
              Both gate under deny-warnings.  The standard library is not measured, and
              neither is a package whose declared `loft` floor predates the markers
              (`cs_census::MARKERS_SINCE`): its author cannot write `#long` without
              breaking every user of that floor.

  (F-Unread)  a STATEMENT that is a call of a routine answering a value, or a call through
              a function value, reads nothing of that value and is warned
              (`dropped-result`, @C201); `_ = f()` and `_name = f()` drop it on purpose and
              are not.  A call of a routine declared with no return type answers nothing to
              read.  A statement ended by `;` that calls nothing and writes nothing does
              nothing, and is warned the same way: a comparison, arithmetic, a logical
              expression, a name, a field, an element, a literal, a list or a comprehension.
              One with a call in it (`ready || start();`), or whose value's release runs an
              `operator drop`, is not.  It gates under deny-warnings.  The standard library
              is not measured, and neither is a package whose declared `loft` floor
              predates the coding standard (`cs_census::MARKERS_SINCE`), as (F-Long).

  (F-Visible) everything a file F declares is private to F; `pub` gives consent (@C140).
              "Outside F" below means outside F and, when F says `#package`, outside F's
              directory and the one above it too (F-Package).
              A TYPE T of F, outside F, is
                - INVISIBLE when T is not `pub` and no `pub` item of F names it: not named;
                - NAME ONLY when T is not `pub` but a `pub` fn's signature of F, or a `pub`
                  field of a visible type of F, names it (transitively through type
                  arguments): named, passed and stored; never built; its variant names
                  hidden;
                - `pub` when declared `pub`: as name only, and built — a struct literal when
                  every field is `pub`, an enum's variants.
              A FIELD of a struct or of a variant is private to F; `pub` on it makes it
              readable, writable and matchable wherever its type is visible.  A literal of a
              name-only type outside F is refused, naming the cure (build it with F's
              functions, or `pub` on the type).  An UPDATE `T { f: e, ..b }` builds
              nothing: it is the copy and the field writes it stands for (B-Copy), so it
              is admitted wherever `d = b; d.f = e` is — the copy carries a private field,
              and each named field is checked as the write it is.
              An ALIAS `type A = τ` of F that is name only is ABSTRACT outside F: a value of
              A is bound, handed to a parameter, variable, field or result declared A,
              compared with `==` and printed; reading τ — an operator, a member or element
              read, a method or parameter of τ, destructuring, a place or result declared
              τ — is refused, and so is a plain τ handed where A is declared.  A
              `vector<A>` holds A's: an element read and a loop variable are A, and an
              operation that never looks at an element (`len`, `+=` of `vector<A>`,
              `insert`, `reverse` — a callee whose parameter is an untyped `vector` or an
              unbounded `vector<T>`) takes it; a bounded generic (`sort`, `sum`) reads τ.
              The same holds at every depth a value carries A: a tuple member, a vector
              of vectors, a transparent `pub type` that names A, a keyed lookup's key, the
              value of an `if` / `match` / block / comprehension (its branches must agree),
              a destructured or pattern-bound member, a lambda's parameter and result
              through a generic's type variable, a named argument.  An `if` on an A, a
              `match` on one, and a literal or variant pattern against an A member read τ.
              Inside F, and as a `pub type`, A is τ.  A tuple spelled inline is no declaration: its
              members are visible wherever it is.

  (F-Package) a file F whose directives include `#package` reads, to every other file in
              F's own directory and in the directory directly above it, as if every item F
              declares and every field of those items were `pub`; to any other file it reads
              as (F-Visible) says.  The directories are the canonical ones (any spelling of a
              path, a symlinked directory); two levels up, a subdirectory and a sibling
              directory are outside.  A package's TESTS are part of it: a file anywhere
              inside a directory named `tests` (that directory or below) also reads it as
              if it sat in the `src` directory beside that `tests`.  Only F's own
              directive counts: a file reading F's internals declares nothing.  Membership is
              where F is, never how it was reached (`use`, `--lib`, the registry).  A file a
              program `use`s may say `#package` and `#width` (a file's own regime, @PLN204), and
              nothing else: `#cwd` and `#link` set how the whole program runs and are refused
              there.  A shared item imports, glob or
              selective, as a `pub` one does, and never passes on: `pub use` re-exports only
              what is `pub` (F-Surface), so nothing reaches past the two directories.
```

**`(F-Visible)` in words.** The levels are decided by what F's own `pub` items mention, so a
`pub fn` just works: the type it returns can be named by the caller and passed back, while its
fields and its construction stay F's until F says otherwise.  The census
(`scripts/pub_census.sh`, `LOFT_TRACE_VISIBILITY=1`) lists every outside use that lacks its
`pub`; one check (`Parser::check_visibility`) answers both it and the refusal.

**`(F-Package)` in words.** Privacy enforces the right abstractions; it does not hide
information.  The default stays file-local, because an author should think about what escapes a
file.  A file that is part of something bigger says so in its first line, and its place supplies
the group: the files beside it, and the directory above, which holds the code that composes it
(deeper directories hold the details).  Never downward, since a detail that needed its
composer's internals would be a cycle; never further up, so each layer is walled from all but
the one that builds on it.  The consent is one-sided — it sits in the file
whose internals escape — so one directory can mix shared files with one that keeps its
internals behind its `pub` functions.  Nothing outside the directory gains anything: a
library's published surface, and what its consumers see, are unchanged.  The one home of the
question is `Data::shares_internals` (`src/data/imports.rs`), which every refusal of (F-Visible) and
(F-Surface) asks after its own "same file" test (@C140).

**In words.** `pub` is the boundary a library draws, and the owner's ruling is that the
boundary holds: definitions without it "should not be reachable at all" from outside.  A
boundary that only the glob import respected would make every private helper reachable as
`L::helper`, so no library could rename one without breaking a consumer.  The refusal names
the one-edit cure — the owner's qualifier for an imported name, `pub` on the library's side
for its own item.

*Anchors:* `Data::qualified_refusal` (`src/data/imports.rs`), asked where a `L::` qualifier is
parsed — `parse_var` (`src/parser/objects.rs`) for values, calls, literals and variants, and
the type parser (`src/parser/definitions.rs`) for `L::Type` — beside `Data::exported`, which
the glob import reads; `tests/scripts/a-qualified-name-reaches-only-what-a-library-publishes.loft`
and `…-reaches-what-a-library-publishes.loft`; DESIGN_DECISIONS @C97, @C98.  A type named above
its declaration is a forward-reference stub, not an item: it travels with any import
(`Data::passes_on`) and the declaration that adopts it decides its `pub` (the definition loop
in `src/parser/mod.rs`) — `tests/scripts/a-type-named-above-its-*.loft` in one file,
`a-module-names-its-importers-*.loft` across two.

### A qualifier names a library its file reaches

```
  (F-Reach)   a qualifier `L::` written in file F names library L only when F reaches L: F
              names L in a `use` (`use L;`, `use L::…`, `use L as m;` for `m::`,
              `use self::L`), or a library F reaches names L in a `use`, and so on.  A file
              that writes no `use`, the program's or a used one, reaches the libraries loaded
              for the qualifiers it names (Disp-Trigger); where F belongs to another package
              than the program's, those are only that package's own modules and the
              dependencies its manifest declares.  F's own package name and the standard library are reached.  A
              qualifier on a library F does not reach is refused where it is written, naming
              the cure (`use L;`, and in such a package the entry in its `loft.toml`),
              whatever other files of the program load L and in whatever order (@C209).
```

**In words.** What a file can name is decided by the file and what it uses, never by the rest
of the program.  A library that some other file happens to load first is not a promise: the
same file would compile or not depending on the order `main` lists its `use`s, and a file
compiled on its own would mean something else than in the program.  Reaching a library
through one you use is a promise, because the library you use always loads it.

*Anchors:* `Parser::check_qualifier_reach` (`src/parser/qualifier_reach.rs`), asked after the
second pass over what each qualifier site noted (`note_qualifier`: `parse_var`, the type
parser, the two pattern parsers); `Data::reached_from` (`src/data/imports.rs`), the closure over
`Data::uses_of` and the libraries loaded for a no-`use` file's qualifiers; a file placed from its
header records its `use`s as its parse would (`Parser::place_header_group`).  Guards:
`loft-suite/rules/calls/F-Reach/`.

### A name in a `use` is one file

```
  (F-Lookup)  the file that `use L` in file F means is decided by F, the manifest of F's package,
              the manifest and the lock of the project, and the library directories of the run, in
              the order of @C173; never by which files were read before.  What the manifest of
              another package names is no answer for F.  L has one copy in a program, or the
              program is refused: a package that names L by a path to another directory than the
              copy the program holds does not accept that copy, whatever its version.  A copy
              that a `--lib` directory of the run gives is the copy for every file.
```

*Anchors:* `Parser::lib_path`, `search_dirs` and `loaded_copy_is_the_declared_one`
(`src/parser/packages.rs`).  Guard: `tests/use_lookup.rs`.

### A file's own name wins over one that `use lib::*` brings in

```
  (F-Hide)    a function, a type or a constant that file F declares wins, in all of F, over the
              name that a wildcard `use L::*` of F brings in, whatever kind the library's is and
              in whatever order the files are read.  One advice at F's definition says that it
              hides the library's (`hides-import`); that one stays reached as `L::name`, and L
              keeps its own.  Another file that imports L is not touched.
                - a name F imports by itself, `use L::(name)`, is not declared again: refused;
                - two wildcards that bring in one name are refused where it is used (@C98);
                - an overload set of L is joined by F's definition with parameters of other
                  types (Disp-Key) and hidden by one with the parameters of a member;
                - what belongs to a type goes with it: F's own `Rec` hides L's `Rec`, its
                  methods and what is made of it (`vector<Rec>`), and a function of F hides no
                  method (F-OneBody).
```

**In words.** The nearest definition is the one a reader of the file expects, and a library that
gains a name breaks no program that imports it with `*`.  A name written in the `use` itself is a
choice made in this file, so a second one of that name is a contradiction, not a shadow.

*Anchors:* `Data::claim_own_names` and `Data::hides` (`src/data/own_names.rs`), asked by
`Data::import_all`; the names of a file are read before its `use`s are applied
(`libscan::scan_own_names`); `Parser::advise_hidden_imports`.  Loft in loft:
`selfhost/src/el_own_names.loft`, `el::hides`.  Guards:
`../loft-suite/rules/calls/F-Hide/`.

### Where an item is declared changes nothing a program can observe

```
  (F-Order) a program means the same whatever order its items are declared in.  A struct, an
            enum and its variants, an interface, a constant and a function may be used above
            the line that declares it — in a field type, a parameter or return type, a
            literal, a pattern, an `is` test, a call, a method call, an operator, a bound, a
            default, a `par` worker — and every value the program computes, every diagnostic
            it gets and the order its release hooks run are those of the same program with
            the item declared above its first use (@C168).
            NOT part of it: the numbers the compiler gives definitions, variables and hidden
            stores, which follow position (@C168's second half); the order INSIDE one item,
            which other rules give a meaning — an enum's variants order its values (`Red <
            Blue`), a struct's fields order its defaults, its layout and its rendering, a
            match's arms are tried top to bottom — and `use` declarations, which come before
            every other declaration (grammar.md).
            Where the rule that types a use site reads an item declared below it, that rule
            governs as if the item were declared first: (B-RefType-Return)'s place,
            (T-Ref-Rep)'s record, (F-Ret)'s boxed tuple, (T-Record)'s loop element,
            (G-Mono)'s instance, (G-Default)'s body, (C-Shared)'s context argument,
            (E-Record)'s update, (E-Is)'s variant test, (T-Recursive)'s field,
            (F-Default-Field)'s default, (Op-Def)'s and (Op-Conv)'s operator,
            (F-ParamValue)'s copy, and (N-Join)'s join.
```

**In words.** Moving a declaration is never a change to the program.  The first pass reads the
whole program twice: the header sweep declares every item of every file — each function's
signature, with its body stepped over — and the body sweep then reads each body, so no body is
read before any header, across files and across a `use` cycle.  A file is one
source however it is reached: a library that `use`s the program's own file reads the program's
declarations, not a second copy of them.  A field's default is read with
its struct's header; one that calls a function whose body is not read yet is lowered into a
function of its own, which is sound whatever that body turns out to need.  The facts only a body
gives — a callee's hidden buffers, a result inferred from a body — are known on the second pass,
and each must reach the user exactly as it would have if the item had come first.  A difference
in any value, diagnostic or release order is a defect of the site that decided early, never a
reason to reorder the program.

*Anchors:* DESIGN_DECISIONS @C168; the sweeps in `src/parser/header_sweep.rs` and
`el_definitions::first_pass_walks` (loft in loft); the two-pass definition loop in
`src/parser/mod.rs`; the
frame-top declarations in `Parser::parse_code` (`src/parser/expressions.rs`); for a tuple
signature naming a type declared below it, `Parser::promote_forward_tuple_returns` and
`promote_forward_ref_tuple_params` (`src/parser/passes.rs`), which settle it between the
passes and lay its record out before pass 2 reads it; a step over every file's definitions looks a
name up as the definition's own file does, `Data::def_nr_seen_by`.  Guards:
`loft-suite/rules/calls/F-Order/` (both orders of each cell, one file per order, a `use`
cycle entered from either file, and functions in a used file), `tests/repl.rs::one_input_reads_every_body_after_every_header`
for one REPL input, and for a
callee below its caller `loft-suite/rules/heap/H-Drop/a-callee-declared-below-its-caller-changes-nothing-a-program-can-see.loft`
and `loft-suite/rules/types/N-Join/a-compound-assignment-does-not-type-a-local-bound-from-a-later-function.loft`.


### `exit(n)` ends the program where it is called

```
  (F-Exit) `exit(n)` ends the program at the call, in every build.  What the program wrote
           before it — its standard output, its standard error and its files — is written, in
           the order it was written.  The process's exit status is `n` modulo 256 (`exit(300)`
           is 44, `exit(-1)` is 255): the program's own verdict (@C200).  No program code runs
           after the call: no statement after it, and no `operator drop` of any frame, `par`
           worker or generator.  The program's memory and handles go back with the process.
           The call ends the program from any depth: a callee, a closure, a generator's body,
           a `par` worker (its siblings end with it), a release hook (the hooks still to run
           are skipped).
           `exit(n)` never returns, so as the right of `??` or the arm of a null test it narrows
           as `return` does (C-Never, E-Coalesce).
           Under `loft test` it ends the TEST, as a failure that names the code (`exit(n)`); the
           run goes on with the next test, and what the ended test made is released (@C196).
           In a sandboxed script it is refused at admission.
           `panic` and a failed `assert` end the program the same way where they halt it: an
           abrupt end runs no program code, a normal end runs every release (H-Drop).  Under
           `--production` they log and go on (@C66, E-Assert); `exit` is not demoted (@C208).
```

**In words.** `exit` is a shell's `exit`: the program has said its last word, and the status
is that word.  Nothing the program wrote is lost, and nothing the program would still do runs —
a release hook is the program's code, so it is skipped like a statement after the call.  A hook
whose effect outlives the process (a temporary file, a lock file, a terminal's mode) is
therefore not run by `exit`; such a program ends with `return` from `main` instead.

*Anchors:* DESIGN_DECISIONS @C208; `n_exit` (`src/native.rs`) and `RuntimeError::exit`
(`src/runtime_error.rs`), which halt the interpreter's dispatch and leave through
`exit_program`; `loft_exit` (`src/c/loft_rt.h`), which flushes and exits, or ends the test;
`is_halt_call` (`src/parser/control.rs`), the never-returning reading `??` and a null test
share.  Guards: `tests/exit_codes.rs` (`an_exit_ends_the_program_where_it_is_called_on_both_backends`,
the process: status, output, files, hooks, every depth;
`an_exit_in_a_test_names_its_code_on_both_backends`, the test runner) and
`loft-suite/rules/calls/F-Exit/`.

---

## Deviations

**OPEN: 1.**  The closed record is in [calls-history.md](calls-history.md).

- **D-call-39** *(loft#3751)* — (F-Lookup), a `use L` that is read when the program holds L already takes <!-- doc-lint: ok -->
  that copy without asking whether F can find one.  So a file that reaches L only through another
  package is accepted where that package is read first, and refused where it is not.  The pass over
  the `use` lines (@PLN253, strict rule S1) asks for every line, before a file is parsed.

> ⚠ **Both entries stood for three days over a fix that was already merged**, because an entry is
> flipped by hand and nothing asked.  `rule_tags.py registers --issues` is what asks now: it reads
> each chapter's stated `OPEN: n` against the entries it lists, and reports an open entry whose
> issue the tracker has since closed.  FIVE entries were in that state the first time it ran,
> and four of them were stale — the fifth, `D-tup-10`, is why the report says re-measure
> rather than deciding.

The full register — every closed deviation with its dates and issue numbers, and the
measurement that closed it — is the companion [calls-history.md](calls-history.md).

## Conformance

- **Exit (`F-Exit`)** — `println("a"); print("b"); exit(300); println("c")` writes `a\nb`,
  exits with status 44 and runs no `operator drop`; under `loft test` the test fails as
  `exit(300)` and the next test runs.
- **Arg order (`F-Args`)** — `add(tag("A"), tag("B"))` prints `AB` before returning.
- **A block yields its tail (`F-Block`)** — `fn f() -> integer { { 5 } }` is `5`, at any
  nesting depth, for every tail kind (a literal, a local, an operator expression, a call, a
  struct or vector literal) and every type; so is a block as an `if` arm, and one after a
  side-effecting statement. A block bound directly by an assignment (`x = { 5 }`) always
  was. The two legitimate discards are the controls: a `for` body's tail (loft#725) and a
  void function's (`F-Drop`). Guard `loft-suite/attic/scripts/nested-block-in-value-position.loft`,
  both backends.

  ⚠ *"The value flows out to whatever reads it"* is the half that took three more measurements,
  because a block can yield a value the block itself has already destroyed, and because the
  ARMS of a branch have to answer the same question one level in:

  - A COLLECTION tail projected out of a local the block DEFINED (`{ b = BoxF { … }; b.items }`)
    was handed out as a reference into a store the block frees on the way out.  The record half
    of that had been cured in `block_result` since @PLN85; the collection half had not, and no
    consumer could cure it — five of them read such a block by wrapping it from outside, and the
    two that were correct were the two that sink their copy in.  Guard
    `loft-suite/attic/scripts/1494-a-nested-block-yielding-a-locals-collection-copies-it.loft`, whose
    `two_blocks` cell is the one that makes the use-after-free show in the VALUE channel rather
    than only under `LOFT_POISON=1` (loft#1494).
  - A branch arm that DIVERGES types `Void` because control left, not because the branch is a
    statement, so the native emitter's statement-discard must not claim it.  Guard
    `loft-suite/attic/scripts/1495-a-diverging-arm-beside-a-value-arm-still-yields.loft` (loft#1495).
  - And the discard itself has to be TOTAL: a statement branch's arm must yield nothing in its
    BODY and in its TYPE alike, because the interpreter balances its eval stack against the
    type.  An arm keeping either half left the stack off by one in that half's direction and
    corrupted every local live across the branch.  Guard
    `loft-suite/attic/scripts/1496-a-statement-branch-discards-every-arm.loft` (loft#1496).  Which side of
    `(F-Block)` a branch is on is decided by whether anything FOLLOWS it — the arm itself cannot
    tell, and three arm-side discriminators were disproven before that one was used.
- **Void tail discard (`F-Drop`)** — a function declared void whose body ends in a value runs
  the tail and returns nothing, for every tail type (boolean, integer, text, struct, vector,
  tuple, a narrow `u8`) and every tail shape (a call, a bare literal, an operator expression, a
  struct literal, an `if`, a nested block), in `main` and in an ordinary function alike. The
  `;` form and a block in VALUE position are the controls. Guard
  `loft-suite/attic/scripts/void-fn-value-tail.loft`, both backends.
- **Arity (`F-Arity`)** — `f(1)` for `fn f(a, b: integer)` (no default) → "missing argument for
  parameter 'b' … too few arguments"; `f(1, 2, 3)` for a 2-param `f` → "Too many parameters"; a
  `b = 5` default or a `b: integer?` nullable parameter may be omitted.
- **Scalar copy (`F-ParamScalar`)** — `fn inc(n){ m = n; m += 1 }` leaves the caller's `x==5`.
- **Heap mutate-through (`F-ParamHeap`)** — `fn mut(e: E){ e.h=99 }` makes the caller's `o.h==99`;
  `fn f(v){ v[0]=99 }` makes the caller's `orig[0]==99`.
- **A parameter is not assigned (`F-ParamNoAssign`)** — `p = e` on a plain or `const`
  parameter of every type is refused, the message naming both cures; `p = e` on a `&` parameter
  writes the caller's place (`F-ParamRef`).  Guard
  `loft-suite/rules/calls/F-ParamNoAssign/a-parameter-is-not-the-target-of-an-assignment-refused.loft`,
  both backends; the oracles that measured the local rebind this replaced are in
  [calls-history.md](calls-history.md#the-heap-reassign-oracles-while-a-parameter-could-be-assigned).
- **The `&` write-back leaves the CALLER owning its store (`F-ParamRef` × `B-Copy` ×
  `O-Owner`)** — the rule above says a `&` parameter's whole-value `p = e` writes through; what
  it installs is [binding.md](binding.md)'s question, and `(B-Copy)` answers it: a plain heap
  whole-value source is COPIED, so the store the caller ends up owning must be one no live
  binding in the callee still names.  A bare-VARIABLE source installed the source's own store
  instead, and `(O-Owner)`'s single owner broke in whichever direction the other holder pointed
  — a caller-reachable source (`x = o`, which `(F-ParamHeap)` makes an alias of the caller's
  argument) left the caller's two bindings naming one store and orphaned the displaced one,
  while a callee-LOCAL source (`x = m`) was freed at the callee's scope exit and every later
  read in the caller was a use-after-free.  Both answered CORRECTLY at the call, which is why
  the issue that found the leak scored the value ✔ and never saw the alias: it takes a later
  mutation of the source to see one and a store-slot recycle to see the other.  The oracle is
  `loft-suite/attic/scripts/1303-an-amp-write-back-leaves-the-caller-owning-its-store.loft` — the source
  crossed with the type: {caller-reachable parameter, callee local, field} × {`hash`, `sorted`,
  `index`, `spatial`, `trie`, struct, struct-enum}, with a minting CALL (already correct — its
  buffer is a temp nothing else names, the transfer `(O-Move)` describes), the `vector` kind
  (whose in-place refill is already `(B-Copy)` and has no displaced store), a `&` forwarded
  into a `&` and a repeated call as controls (a plain forwarder is refused, binding.md
  `B-Ref-Source`).
  `x = x` has no cell: the language refuses that spelling, and excluding it from the
  materialisation is what keeps the refusal (loft#1303).
- **Return independence (`F-Ret`)** — `a = mk(); a[0]=99; b = mk()` leaves `b[0]==1`.  The
  NULLABLE record return, which has no delivery buffer, is pinned apart in
  `loft-suite/rules/calls/F-Ret/a-nullable-return-hands-out-a-fresh-owned-value-as-its-dense-twin-does.loft`:
  a walker's local rebound through its own reference field, a projection inside an `if` arm
  beside a `null` and beside a literal, the walk that ends at null, eight nullable controls
  and the two dense twins — each read after a filler allocation, both backends
  (`D-call-8`, loft#1337).
- **A coalesce tail answers the record its call answered (`F-Ret`, `O-Buffer`, loft#2673)** — <!-- doc-lint: ok -->
  `fn w(p: P) -> P { palt(p) ?? p }` hands back `palt`'s record where it answered and a copy of
  `p` where it did not.  Its `??` temp IS the return buffer (pass 1 renamed it there), so the
  copy into the buffer runs only where the joined value is another store, and the temp's rebind
  leaves the store the caller handed in to the entry-witnessed free.  Guard
  `loft-suite/rules/calls/F-Ret/2673-…`: struct, text-field struct and enum subjects, the
  parameter, a local, a literal, a call and a second `??` as the default, dense and nullable
  returns, a rebound local, loops and a vector, with the explicit-`return` and bound controls.

D-op-1's falsifier applies: any program where the interpreter and `--native` disagree on argument
order, a parameter's effect on the caller, or a return's independence is the definitional error
this doc names.
