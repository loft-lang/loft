<!-- SPDX-License-Identifier: LGPL-3.0-or-later -->
# Diagnostic codes

Every diagnostic loft can raise should carry a **code** — a kebab-case slug printed in
brackets after the level:

```
advice[avoidable-copy]: copy of vector<integer> — `src` is still used after this point …
```

The code is the **frozen identity**; the prose is free to improve (@PLN102 arc-E E1). That
split is what lets four consumers share one handle:

- a **reader** searches for it;
- a **fix** attaches to it, rather than to a message string that drifts (@PLN131);
- **this file** is named by it — the door a fix's concept opens onto;
- `grep -rn "<code>"` finds the emitter, its tests and its documentation together.

loft uses **slugs, not numbers** (`avoidable-copy`, not `E0142`). A slug is self-describing
*and* greppable; a number means nothing until you have found the lookup table.

> **A code is a public surface, frozen once emitted.** Renaming one breaks every link and
> search that ever pointed at it, so the naming pass matters more than the edit. Assigning a
> code to a site that had none is additive and always allowed.

## The codes

The **fix** column says what `--explain` offers at that code: `M` a mechanical fix, `C` a
conditional one (each is one fix line), and the concept door they open onto.  Which
construction clears a warning, and when each is the right one — including the uncoded
nullable-store warning: [WARNING_FIXES.md](WARNING_FIXES.md).

| code | level | what it says | what to write instead | fix |
|---|---|---|---|---|
| `avoidable-copy` | advice | A structure was deep-copied because its source is used again after the copy on some path, so it could not be moved — and a rewrite at the site removes the copy.  Silent for a copy with no heap part placed in a structure, and for a copy no rewrite removes (§ Fix lines). | Move the line that reads the source again above the copy, or drop it when its value is never read. | C or M · `@F106` |
| `view-copied` | advice | A view (`c = v[i]`, `w = o.inner`, a match payload) was copied out of its container because the container lost the place while the view was still in use — an element removed, the container grown, a key field written through the view, or the container reassigned or released (`(B-Disturb)`, `(H-Materialise)`). Writes through the view do not reach the container — so it is said only where something writes through the view after the copy; a view only read reads the same values from the copy and draws nothing (`Scopes::copy_is_observable`).  Points at the statement that ended the place; the sentence names the cause, and the callee when the disturbance happened inside a call.  Recorded by the scope pass (`copy_manifest`), so it reaches the author as every lint does.  A plain bind is a copy of its own (`@C181`), so this is not said of one: it is said of a pattern's capture (`(P-Cap-View)`; `scopes::capture_keep` makes that copy), and of a bind under `LOFT_NO_COPY_RULE=1`. | Finish with the view before that line, or bind it again after it; a `&` binding makes the same shape an error instead of a copy. | C · `@F106` |
| `api-copies-collection` | advice | A `pub` function taking a record by value answers a collection of it (`pub fn pieces(d: Doc) -> vector<Piece> { d.pieces }`). A caller cannot borrow across an API, so every call copies every element, and a caller that reads it per element copies it per element — per-call work the contract forces and no rewrite can share (`@FR-R-Escape`). Reaches the library's author only. | Expose the field, or answer an index and read the elements where they live. | C · `@F106` |
| `api-redoes-per-field` | advice | A `pub` function builds a heap-owning intermediate from its parameter with a library call and answers ONE scalar or text of it (`return pa_text(pa_decode(frame), "op")`): a caller that needs three values builds it three times. Measured 11–55× against the Rust twin on the pluginabi accessors; a no-heap intermediate, a stdlib producer, an intermediate that is answered, a function that is not `pub`, a producer answering a VIEW of its parameter (it builds nothing, and answering once does not remove the copy a call of it costs), an intermediate built from a local such as a loop variable, one read only where the function does not answer it (a condition, a dropped statement), one handed to a reader that writes it (a memo the reader fills is a workspace, not a record to keep), and a function that answers nothing stay silent. | Answer the built record once, and let the caller read its fields where it needs them — make the record, then read it. | C · `@F106` |
| `double-move` | warning | One droppable value reaches TWO owners, and each owner releases what it owns, so the value is released twice. Three shapes. (1) One value handed to two owners: two containers, or a plain whole-value copy `t = s`, which owns what it copies; it fires only where both hand-offs certainly run (@PLN139). (2) A MEMBER of a container copied into another container (`Hold { h: s.h }`, `v += [vs[0]]`, `Hold { h: t.0 }`) while the source container still owns that member: it fires where the source's release is certain — its scope end, a rebind of it, or a `return` — and stays silent when the member is overwritten first (even on one path only) or when the rebind's value reads the source (heap-history.md D-heap-7 family 4). (3) A PARAMETER, or a member of one, copied into a container, or a parameter's member returned (`return p.h`): the caller still owns what it passed (heap-history.md D-heap-7 family 2). A local that holds the caller's record (`x = p`, never written through) counts as the parameter. Shapes (2) and (3) fire only when the copied record has a release to run. A whole parameter returned, a loop variable, a `match` payload binding and a tuple member copied into a tuple are outside it. | Build a second value for the second container, or give it to one container only and read it back from there; for a member, read it where it lives, or overwrite the member after the copy so the new container is its only owner; for a parameter, build a new value, or let the caller build the container from its own. | C C · `@F106` |
| `copy-of-droppable` | error | A line writes a COPY of a value whose type owns a resource — it declares `OpDrop`, or holds a member that does — and the type declares no `OpCopy` to give the copy its own lease, so the two structures would release one resource twice (`formal/heap.md` `(H-Copy-Refuse)`, @PLN163). A copy places an EXISTING value — a variable, a parameter, a loop variable, a `match` binding, a member, a member of a call result — into a new structure: bound as a whole value, written into a field, enum payload, element or tuple member of a literal, appended, returned where `(H-Move)` does not allow it, or chosen by `??` or a join in one of those positions. The verdict is read off that line and the declared types alone, so no later line changes it. Legal, because no second structure is made: a fresh value anywhere, passing a value as an argument, a `&` bind, and a view of a member. | Use the value where it is, pass it as an argument, build it where it belongs, or return the owner. | C C · `@F106` |
| `read-after-move` | error | A line reads a name whose value an earlier statement MOVED into a new structure — the function owned it and placed it in a field, element or tuple member, appended it, bound it to another name, or returned it — so the new structure releases the value now (`formal/heap.md` `(H-Spent)`, @PLN163). Placing the name a second time is such a read. A move under a branch spends the name on that path, and a read any such path reaches is refused. Reads inside the moving statement are not late, and a reassignment refills the name. | Read it through the structure it moved into, or give the name a new value before the read. | C C · `@F106` |
| `link-of-a-copy` | error | A `&` bind of a live binding that was bound without `&` (`x = y; x = &o.f`): the first bind holds a copy of its own and the second would make the same binding a link, while a binding is one or the other by its spelling (`(B-Ref-Alias)`, `formal/binding.md`); `(B-Ref-Repoint)` re-points only a binding that IS a link. Refused on any path, an `if` arm included. A bind after the name's block ended is a new binding and is not refused; a plain bind of a live link is `(B-Ref-Write)`, a write into the place. | Spell the first bind `&` to link both places in turn, or use a second name for the link. | C · `@F21` |
| `record-link-kind` | error | A `&` record link bound to a VARIABLE is re-pointed to an element of a keyed collection (`p = &l; p = &h[k]`): the two are different places to a link, as a variable and a field or a vector element are — `(B-Ref-Repoint)` (`formal/binding.md`). Taken as a whole write, the element's own record went into the variable, which then released it under the collection. | Bind a second `&` link for the element. | C · `@F21` |
| `text-link-kind` | error | A `&` text link is bound to one kind of place and then to the other: a text VARIABLE and a text FIELD or ELEMENT are different places to a link (the first is a frame slot, the second a slot in a store), and a link keeps the kind of place it was first bound to — `(B-Ref-Repoint)` keeps a link's type (`formal/binding.md`, @PLN167 C1). Refused whichever order the two binds come in, and across the arms of an `if`. | Bind a second `&` link for the other place. | C · `@F21` |
| `view-written-back` | warning | A view of a struct place (`keep = st.lib`, `keep = v[0]`) is written back into that same place after the place was written while the view was open (`keep = st.lib; st.lib = X; st.lib = keep`). A view re-reads its place (`(B-View)`) and a write into the place does not end it (`(B-Disturb)`), so the write-back copies the new value onto itself and the place keeps `X` — on every backend, with no other sign. Read off the scope pass's view walk on every path: a write on one arm of an `if` and the write-back after it is reported, a write-back on the other arm is not; a loop body's writes count for a write-back after the loop and on the next turn. Inside a collection the element must be the same literal index. A view the walk materialised is a copy and is not reported; a write made inside a callee is not counted.  Under the copy rule (`@C181`) the saved local is a copy, the write-back restores it, and this is not reported; the code is kept, and fires under `LOFT_NO_COPY_RULE=1`. | Bind the saved value as a copy: `keep = T { ..place }`. | C · `@F106` |
| `lost-write` | warning | A write landed in a COPY (@C86) and reached nothing. Seven shapes: a COPY mutated but never read — an element written, or appended to with `+=`, directly or through a view bound off the copy (`e = es[0]; e.f = x; es[0] = e`); a collection built fresh and never read is not a copy and is not reported — and a call that writes through a by-value struct parameter given a value RETURNED by another call — `hurt(first(s), …)`, where the returned copy is freed at the end of the statement while `hurt(s.es[0] ?? E {}, …)` lands, the accessor a function or a method (`hurt(s.first(), …)`) — a write INTO a call's result itself (`first(s).hp = 3`, `s.first().hp -= 10`, and an item of an answered list, `add(list, 1)[0] = 50`), the same copy with no callee between; a fresh result written (`mk().hp = 3`) loses nothing the caller could reach and is not reported — a FIELD written into a struct copy and never read, while other fields are (`v = pick(f, 0); v.on = true; v.name`, the copy of `(F-Ret)`) — and a write into a copy, or a view into one, that no path reads afterwards, though the copy is read before it: the cursor walk `cur = t; … if cur.left == null { cur.left = Tree {…}; return }; cur = cur.left`, and the copy handed to a function that writes it (`q = out.quads; box_add(q, …)`), once or in every pass of a loop — also when the call's answer is kept and holds nothing of the copy (`out.guards += [rail(q, a, b)]`) — and a write to a pattern's capture that no path reads and that does not reach the subject: a number's always (`n += 1`), a list's or a text's once its place has a new value (`e = B; xs += [2]`, `@FR-P-Cap-View`) — and a by-value value-struct, `text` or tuple PARAMETER written and never read (`fn log(out: text) { out += "x"; }`, `t.0 += 1`): it is the argument's value (`@FR-F-ParamValue`, `@FR-F-ParamText`, `@FR-F-ParamTuple`), so the write ends with the call. | Bind a live reference with `&` for write-through (a cursor steps with `cur = &cur.left`); declare the parameter `&T`, or answer the new value; declare the accessor `-> &T` if every caller means to reach the place (plain record binds then view instead of copying); pass the element itself rather than a value-returning call; or read the copy back if a copy was intended. | C C C · `@F21` `@F106` |
| `else-never-runs` | warning | A store's `else` arm sits on a place discharged with a record (`k[5]?.f = v else { … }`, `(k[5] ?? T { … }).f`): the place always names a record — the fallback when the element is absent — so the write always lands and the arm never runs (`@FR-H-Write-Else`, `@FR-N-Default`). | Drop the discharge so an absent element is a write that does not take; or drop the `else`. | C |
| `exposed-write` | warning | A statement writes a variable between `expose(tag, v)` and `release(tag, v)` in the same function: a field write, a push, insert, clear or text append, or a call whose callee writes the parameter it is handed.  The host reads the exposed bytes in place, and a release build does not test the write (@C179), so the host may read stale or moved data.  A rebind `v = …` ends the exposure for the lint (a new value is not exposed).  Read in statement order, both arms of an `if` and a loop body once; a write reached only through a function the value was handed to earlier is outside it (the interpreter and the C verify build still refuse it when it runs). | Call `release(tag, v)` first, or write a copy (`w = v`). | C |
| `walk-or-write` | warning | Inside a loop, a whole write `cur = cur.f` through a field link (`cur = &t.left`) or a `&` parameter of a type held out of line writes the field `cur` names: the node it held and its other subtrees are dropped, where a walk meant to step down.  Silent outside a loop (an unlink reads the same) and where the program wrote the other fields null first; on a list node the write is refused instead, and a removal is `cur#remove` (`@C192`). | `cur = &cur.f` to step; `cur.g = null;` before the write to drop `g` on purpose. | C C · `@F21` |
| `text-parse-may-fail` | error | A text parsed `as <numeric>` can fail, and the result was typed non-null. | `?? <default>` for a fallback, `(… as T?)?` for the type's default, or `as T?` for a checked cast. | C C C · `@F2` `@F96` `@F5` |
| `text-parse-may-leave-a-field-unfilled` | error | A text parsed `as T` (or `T.parse(…)`) into a type with a field the text can leave without a value — a field of an enum that has no default (every variant holds the enum itself, or a `reference`) with no `= <variant>`, at any depth — and an asserting parse promises a `T`. | Give the field a default (`= <variant>`), make it `E?`, or parse with `as T?`, which answers null when the text leaves such a field out. | C · `@F5` |
| `enum-parse-default` | warning | A text is parsed `as E` for a plain enum and is not a literal, so a text naming no variant answers E's first-declared variant (`@C131`). | Give the parse a fallback with `?? <variant>`, or write `as E?` for null on a miss. | C C · `@F2` `@F5` |
| `variant-cast-default` | warning | An enum value is cast to one of its variants (`s as Circle`) where the variant is not proven, so a value holding another variant answers the variant with every field at its default (`@C131`). Silent inside `if s is Circle { … }`. | Check the variant first with `if s is Circle { … }`, or write `as Circle?` for null on a miss. | C C · `@F30` `@F5` |
| `cast-constant-out-of-range` | error | A constant does not fit the type it is bare-cast to, and a bare cast asserts that it does. | `?? <default>` for a fallback, or `as T?` for a checked cast. | C C · `@F2` `@F5` |
| `format-unescaped-brace` | error | A literal `}` inside a format string, where `}` closes a hole. | Write it `}}`. | M · `@F35` |
| `format-unclosed-hole` | error | A literal `{` inside a format string, where `{` opens a hole nothing closes — a hole holds code, and code stops at the end of its line, so a `{` with no `}` after it on that line can never close. | Write it `{{`. | M · `@F35` |
| `coalesce-default-type-mismatch` | error | A `??` default is not assignable where the value's type is expected. | Cast the default, or give it a matching type; a `boolean` default after a comparison is precedence — `??` binds looser, so parenthesise `(x ?? d) == y`. | C · `@F2` |
| `default-as-divisor` | error | A `?` that ends the right side of `/`, `%`, `/=` or `%=` between two numbers: it defaults the divisor to 0, never the answer (`@FR-N-Default-Div`). `a / (b?)` in brackets is left alone. | Default the answer: `(a / b)?`, `a = (a / b)?`. | C · `@F2` |
| `fraction-lost` | warning | A `/` of two whole numbers whose answer becomes a `float` or a `single` by itself (`(C-Num)`): a name declared so, a field, an argument, a return, an element, an arm, or an operand beside a float.  The division has dropped the fraction first, so `half: float = 7 / 2` is 3.  Quiet for `(a / b) as float`, where the answer stays a whole number (`a / b + 1`, a name that holds it), and for two constants that divide without a remainder. | Keep the fraction, `a as float / b`; or say that the whole number is meant, `(a / b) as float`. | C C · `@F37` |
| `coalesce-of-a-test` | warning | A `??` whose left side is an unparenthesised comparison, `&&` or `||`: `??` binds looser than all three, so it coalesces the whole test, which is never null, and its default never runs (`a && b ?? d > c` reads `(a && b) ?? (d > c)`). A parenthesised test before `??` is left alone; a default of another type is still `coalesce-default-type-mismatch`. | Parenthesise the coalesce where its default belongs: `a && (b ?? d) > c`. | C · `@F2` |
| `self-compare` | warning | Both sides of `==`, `!=`, `<`, `<=`, `>` or `>=` name one variable, or one field, element or tuple member of it: the answer is always the same, for a null equals a null and a NaN is one (`(E-Eq)`).  Quiet where a side calls a function, and where the order is the type's own `operator compare`. | Name the other value; to ask whether a value is there, write `x != null`. | C · `@F1` |
| `self-assign` | warning | The right side of a plain `=` is the place it is written to (`p.x = p.x;`), which changes nothing (`(E-Asgn)`).  Quiet under an `else` arm, which asks whether the write can take, and for a value whose copy takes a lease. | Delete the statement, or name the value that was meant. | C · `@F15` |
| `ordering-of-a-nullable` | warning | An ordering (`<`, `<=`, `>`, `>=`) has an operand typed `τ?`: a null orders below every value (`(E-NullArg)`), so the test answers for a missing value as for the lowest one — `p.age < 18` is true for a person with no age.  An operand a guard, `??` or `!` discharged reads as `τ` and draws nothing; a `null` literal operand is not said, and neither is a null in a non-null `τ` (an overflow). | Give a missing value its stand-in, `(x ?? d) < y`; or test it first, `x != null && x < y`, or `x!` where it cannot be null. | C C · `@F2` `@F1` |
| `shift-amount-out-of-range` | error | A constant shift outside `0..=63`, which has no defined result. | Shift by an amount inside the range. | C C · `@F37` `@F2` |
| `c-binding-not-interpretable` | error | A `#c` binding takes more C arguments than the contract covers (`MAX_C_ARITY`, 32) — refused on BOTH backends, at the declaration in your own code and at any call site. | Wrap it in an ANSI-C shim taking at most 32 parameters. | M · `@F92` |
| `superseded-call` | advice | A call to a `#superseded` symbol, from source you own. The old form keeps working — this is a signpost, never a removal. | Call the successor instead. | M · `@F109` |
| `ambiguous-call` | error | Two definitions of an overload set take the call and neither is more specific — each needs a conversion the other does not, or one converts where the other instantiates a generic (`formal/dispatch.md` `Disp-Ambiguous`, `D-Rank`). The compiler never picks by declaration order. | Convert the argument to the type the intended definition declares (`i as float`), or drop one definition. | C · `@F122` |
| `untyped-lambda-at-overload-set` | error | A short `\|x\|` lambda passed to a name with several definitions at that call: none of them gives the lambda its parameter types (`formal/dispatch.md` `Disp-Hint`), so typing it by one would pick that definition. | Spell the lambda with its types: `fn(x: integer) -> integer { … }`. | C · `@F122` |
| `unknown-function` | error | A call to a name that does not resolve, where a similarly-spelled function exists. | Rename to the suggested function. | M · `@F16` |
| `unknown-field` | error | A field or method that does not exist on the type, where a similarly-spelled one does. | Rename to the suggested field. | M · `@F12` |
| `unknown-variable` | error | A name that is not in scope, where a similarly-spelled binding exists. | Rename to the suggested binding. | M · `@F16` |
| `absence-lost` | warning | A `??`, a `?? return` or a test against null behind a chain with a `?` inside it, `v[i]?.n ?? 7` (`(N-Chain)`, `(N-Default)`): the `?` gives an empty record for an absent one, so the default is not used and the test never sees the absence. Quiet where the `??` gives what the `?` gives (`?? 0`, or the default the field declares), where the last step may be absent itself (an index, a nullable field), and where the `?` ends the chain. | Leave the `?` out: `v[i].n ?? 7`. | C · `@F2` |
| `redundant-coalesce` | warning | A `??` whose default can never be used, because the left side is always there: a value that has already stopped or left on null (`f()!`, `x ?? return r`), a struct or a list that is written out, or a non-null field that cannot hold null. A plain call stays silent. Whether a slot can read null is asked of its TYPE (`Type::non_null_slot_reads_null`): a full-width integer, `float`, `text`, `character` or enum field holds the null `(N-Store)` lets into it, so the lint is quiet there and speaks on a narrow range (@C127), a dense record or a collection. | Delete the `?? <default>`. | M · `@F2` |
| `redundant-present` | warning | A postfix `!` (`(N-Present)`, @C160) on an operand that cannot be null — the halt can never be taken, and the `!` says the author expected a null.  Asked as `redundant-default-fallback` asks. | Delete the `!`. | M · `@F96` |
| `redundant-default-fallback` | warning | A `?` on a non-null field that cannot hold null — the type default can never be used. Whether a slot can read null is asked of its TYPE (`Type::non_null_slot_reads_null`): a full-width integer, `float`, `text`, `character` or enum field holds the null `(N-Store)` lets into it, so the lint is quiet there and speaks on a narrow range (@C127), a dense record or a collection. | Delete the `?`. | M · `@F96` |
| `redundant-null-check` | warning | A comparison against `null` on a non-null field that cannot hold null. Whether a slot can read null is asked of its TYPE (`Type::non_null_slot_reads_null`): a full-width integer, `float`, `text`, `character` or enum field holds the null `(N-Store)` lets into it, so the lint is quiet there and speaks on a narrow range (@C127), a dense record or a collection. The fixes stay conditional (loft#1297), from when the lint also spoke on an integer that @C85's overflow reaches. | Delete the check, or compare the value you meant. | C C · `@F1` |
| `test-not-written` | error | A value whose type has no `?` where a `boolean` is wanted: a condition, `!`, an operand of `&&` or `||`, a loop's filter, a `boolean` parameter, result, field or element, an arm or a `??` default beside a `boolean` (`(E-Truthy)`, @C69).  Only a value with a `?` becomes one by itself, asking whether it is there. | Write the test: `x != 0`, `x != ""`, `len(x) > 0`, `r.ok()` for a file operation, or `x != null`. | C · `@F37` |
| `dead-assignment` | warning | A local is overwritten before it is read — a scalar, a record or a collection alike (the target of `x = …` is written, not read).  On a plain PARAMETER also a callee's write-back through a `&` argument when nothing reads it afterwards: the parameter is the callee's own local, so the value reaches no one (a parameter itself is not assigned, `formal/calls.md` F-ParamNoAssign).  Silent on a variable a closure CAPTURES — the capture is a read the check cannot see, so `s = 10; f = fn() { s }; s = 20;` would otherwise advertise deleting the line that supplies `f`'s answer — on a `&` link, whose assignment writes through, and on a value whose type runs an `OpDrop` hook (at any depth), which the hook reads when the next write displaces it or its scope ends (`formal/heap.md` H-Drop: deleting `p = w.pass(c)` deletes the pass).  A write inside a loop body never shows one before the loop dead: the body may run zero times (loft#2676). | Delete the assignment, or read it before the next; on a parameter, `p: &T` if the caller is meant to see it. | C · `@F100`; on a parameter C C · `@F21` `@F100` | <!-- doc-lint: ok -->
| `local-out-of-scope` | error | A local bound by a statement inside a block — an `if` / `else` arm, a loop body, a `match` arm, a bare `{ }` — is read after the block's `}`, where it no longer exists (`formal/binding.md` `(B-Scope)`, rustc's rule, loft#1600). Also when every arm binds it. A loop variable ends with its loop the same way; parameters live for the whole function. | Bind it before the block and assign it inside, or make the block's value the binding: `x = if c { a } else { b }` (a tuple for several). | C C · `@F27` |
| `read-in-own-binding` | error | A local is read on the right-hand side of the statement that binds it for the first time (`p = P { a: 1, z: p.a }`, `x: integer = x + 1`), where it holds no value yet: a binding starts when its statement completes (`formal/binding.md` `(B-Scope)`). A rebind of a local that already holds a value reads that value and is legal; a bind after the local's block ended is `local-out-of-scope`. | Compute the value from the variables it is built from, or bind the local first and assign the part that reads it after. | C C · `@F16` |
| `loop-source-written` | warning | A loop body writes a place its `for` read to decide what to walk — a range bound (`for i in 0..m { m = 10 }`, `for i in 0..len(q) { q += [x] }`) or a text source (`for c in s { s = "zz" }`). The loop took its bounds and its source ONCE, before the first round (`formal/iteration.md` `(I-For)`), so the write changes neither how many rounds run nor what text is walked. A warning because a loop written to follow a moving end now computes something else. A write INTO the place (`w[0] = …` under `len(w)`), a sibling field, a write through a callee, and a write the loop leaves right after (the next statement a `return`, or a `break` of the loop that read the place) are not reported. | Take the value into a local before the loop if the fixed end is what you meant; use `while` for a loop whose end moves. | C C · `@F28` |
| `never-read` | warning | A local or parameter is never read.  Silent on a `&` parameter, a `const` one and a `_`-prefixed name (`(B-Name)`: the one meaning a leading `_` has). | Delete it — for a parameter, that changes the signature. | C · `@F100` |
| `shadowed-by-method` | warning | A library's free function is unreachable by its bare name: a same-named METHOD on its first argument's type takes the call (`find_fn` resolves `t_<τ>_f` before `n_f`), from the declaring file, the library's other modules, and any consumer that imported it. The definition stays legal — @PLN102 @C97 module-scopes it — so `lib::f` still reaches it (loft#940). | Rename it, or call it qualified as `<package>::f(…)`. | C C · `@F16` |
| `both-receiver-deprecated` | warning | A function whose first parameter is named `both`. `self` already gives a function both call spellings, `x.f(…)` and `f(x, …)` (`formal/calls.md` (F-Recv), (F-OneBody)), so `both` names nothing `self` does not; the declaration still compiles and means exactly `self` (@C123). A WARNING rather than advice by owner decision (2026-09-15), so a library's CI goes red on it and every published use is renamed — the call surface is unchanged by the rename. | Rename the parameter to `self`, and its uses in the body. | C · `@F16` |
| `upper-case-local` | advice | An UPPER_CASE local — that style is reserved for constants. | Declare it `const`, or rename to lower_case. | C M · `@F18` |
| `unreachable-code` | warning | Statements after a terminator can never run. | Delete them. | M · `@F16` |
| `match-scalar-hole` | advice | The arms of a `match` over a plain struct leave a value out, which the message names (`S { e: B }`): as an expression the match answers null and its type is `τ?`, as a statement it does nothing — `(M-Total)`'s struct clause. Over a number, a character, a text, a boolean, a tuple or an enum such a match is refused instead. Advice, not a warning: the null is what the language promises and the type carries it to whoever reads the value. `LOFT_NO_SCALAR_HOLE` opts out. | Add a `_ =>` arm for the values the arms do not name, or discharge the null where the value is read. | C · `@F29` |
| `unreachable-match-arm` | warning | A match arm that one earlier arm without a guard already takes in full, whatever the value: a variant, a number, a text, a range, `null`, a tuple, a record. | Delete the arm, or move it ahead of the wider one. | M · `@F29` |
| `empty-parallel-block` | warning | A `parallel` block with no arms. | Delete it. | M · `@F33` |
| `char-slice-byte-bound` | warning | A bound of `char_slice`, which counts characters, is a byte offset: what `find`, `rfind` or `size` answers, a text loop's `#index` or `#after`, a sum or difference with one, or a local holding one.  It lands a character too far for every multi-byte character before it.  Quiet once the number has been made a count (`s[0..i].len()`). | `text[a..b]`, or `text[a..]` for the rest; `text[0..i].len()` where characters are wanted. | M C · `@F97` |
| `text-slice-char-bound` | warning | A text index or slice bound counts characters: `len(text)` at either end, a sum or difference with one (`i + len(pat)`, `len(s) - 1`), or a local holding one (`n = len(p)`).  A bound is a byte offset, so it lands short on multi-byte text; `len` of a `character` is its byte length and does not warn. | `size(text)` for the byte length, or `text[i..]` for the rest. | M M · `@F97` |
| `text-index-char-bound` | warning | An index walks `0..len(text)` (characters) but reads bytes — silent on ASCII, wrong elsewhere. | Iterate `for c in text`, or walk bytes with `0..size(text)`. | M C · `@F97` |
| `index-bounds-other-vector` | warning | A loop bounded by `len()` of one vector indexes a different one — typed non-null, reads null on overrun. Opt-in (`LOFT_LINT_STRICT_INDEX`). | Bound the loop by the vector it indexes. | C · `@F6` |
| `function-complexity` | advice | A function's control-flow complexity passed the nudge, naming its deepest nesting line. | Lift the innermost part into its own function. | C · `@F16` |
| `long-routine` | warning | A function runs past 100 lines, from its `fn` line to the line of the `}` that ends its body, and does not say why it is one (`formal/calls.md` (F-Long), @C199).  The standard library is not measured. | Split it, or write `#long "<why it is one routine>"` on the line above it. | C · `@F16` |
| `dropped-result` | warning | A statement calls a routine that answers a value, or calls through a function value, and reads nothing of it (`formal/calls.md` (F-Unread), @C201) — a failed `delete`, a `FileResult` whose `ok` is false, an absent optional all pass unseen.  Or a statement does nothing: it calls nothing and writes nothing (`x == 2;`, `x + 1;`, `v[0];`).  The standard library is not measured. | Read the result, or write `_ = ` before the call to drop it on purpose; write what the idle statement meant (`x = 2`), or delete it. | M · `@F16` |
| `loop-without-end` | warning | A `while`, or a `for` over an open range, over the program's own iterator or generator, or over a collection its body adds to (itself or through a call), has no end of its own and does not say what ends it (`formal/calls.md` (F-Ends), @C199); a `while` the compiler proves ends is not warned (F-Counted, @C203).  The standard library is not measured. | Write on the line above it `#decreases <measure>` (checked), `#ends "<what ends it>"`, `#bound <most rounds>` (checked) or `#endless "<why it runs on>"`. | C · `@F16` |
| `stale-loop-mark` | warning | A `for` that ends of its own — a closed range, a text, a snapshot, a `par` loop, a collection its body does not add to — or a `while` the compiler proves ends (F-Counted, @C203) still carries a loop marker: the marker claims a doubt the loop does not have (`formal/calls.md` (F-Ends), @C199). | Remove the marker line above the loop. | M · `@F16` |
| `stale-long-mark` | warning | A function of 100 lines or fewer still says `#long`: the marker claims a length the function does not have (`formal/calls.md` (F-Long)). | Remove the `#long` line. | M · `@F16` |
| `tail-call-not-jumped` | warning | A function calls itself in tail position, but its frame cannot be reused by a jump (`(R-TailSelf)`, @C155) — an argument for a store-held parameter that makes a value or names a local the jump releases, a text or `&` parameter handed anything but itself, a parameter whose frame copy the jump cannot hand on (a tuple's), that one tail call hands on and another replaces, or that is handed another parameter's copy, a `&` local, a closure result, a generator, a `parallel` block or a closure in the body — so the call stays an ordinary call, which a development build stops at 10 000 frames. It gates under the tier rule's second clause: a slow construct with a cure, which no published library could hold (every shape was a compile error before). Quiet where the call jumps and where it is not in tail position. | Write the recursion as a loop (`while`), or pass a part of a parameter; to keep a call on purpose, bind its value first (`r = f(…); r`). | C · `@F16` |
| `too-many-parameters` | advice | A function takes many required parameters — every caller has to get them all right, in order. Silent on a `#c` binding, whose parameter list is the C function's: a struct cannot cross that boundary and a default does not change the declared C arity, so both cures are impossible there. | Group the ones that travel together into a struct, or give the optional ones defaults. | C C · `@F12` `@F17` |
| `trailing-boolean-parameters` | advice | A function ends with booleans, so a call reads `f(…, true, false)`. | Give them defaults so callers pass only what they change. | M · `@F17` |
| `omitted-field-zero` | advice | A struct literal names some fields and leaves another out, so that one takes its type's zero (an enum's first variant, which the message names) and nothing in the declaration chose it. Quiet on a field with a declared default, a nullable field, and a bare `S {}` — each of those says what it means. | Declare the field's default on the type, or write it at this literal. | C C · `@F12` |
| `narrow-fallback` | advice | A compound step (`x += n`) into a DECLARED narrow range whose result does not fit takes the type's DEFAULT — `x: u8 = 250; x += 10` answers `0` — and nothing at the site says so (@C127). The written-out `x = x + 10` is refused at compile time, so this is the one arithmetic shape where the language cannot ask the author what an unfitting result should become. Reads THROUGH a `&` link, because `(B-Ref-Uniform)` says a `&τ` variable is used exactly like a `τ` one: `c = &o.count; c += 10` is the same step as `o.count += 10` and answers the same default, and a `&` PARAMETER carries it into the callee (@PLN167 A0 — before it, the guard stopped at the link and the step went unchecked). Quiet where the target keeps a code for its own failure (a `τ?`, an `i32`, a plain `integer`), where the store carries an arm (`x += n else { … }`) or the following statement fuses the check (`if !x { … }`), and where the author chose the value with `x = (x + n) ?? d`. The number a comprehension gives to a list of a narrow element is told in the same way, at the comprehension's body: `v: vector<u8> = [for i in 0..2 { n + i }]`. | Handle the failure with `x += n else { … }`, or choose the value with `?? d`. | C C · `@F4` `@F38` |
| `variant-field-unchecked` | warning | A struct-enum field access names a field only SOME variants declare. The tag IS checked (loft#980): on any other variant the read answers null and the write is ignored — but the type does not advertise that null, and an ignored write is a lost write, which is why this gates. Where the receiver is not a place the guard would evaluate it twice, so that access stays unchecked and the message says so. Quiet when EVERY variant declares the field (one shared slot — the case @C89 promises works) and for a synthetic `__nullable<S>`. | Reach the payload per-variant with `match` or `is`, whose bindings are scoped to the arm. | C C · `@F29` |
| `linked-group-double-fill` | warning | One struct literal, or one block's appends, gives records to two members of a linked collection group — two routes to a single record set, so both end up holding everything. Quiet when a member is written `[]` (which is how every group is constructed) and when only one member is filled. | Give each field its own element type, or fill the group through one member. | C C · `@F7` |
| `linked-group-apart` | advice | A linked collection group's members are declared APART — an unrelated field sits between them, in a struct or a struct-enum variant (`{ entities: vector<E>, tick: integer, spawn_index: hash<E[id]> }`). The group is one record set either way; adjacency is the signal, because the idiom is written together while a group nobody intended is two fields added at different times. Quiet on adjacent members, on a pair with no keyed member, and on a library's struct (a consumer cannot rearrange it). | Give one field its own element type, or declare them next to each other. | C C · `@F7` |
| `linked-group-same-key` | advice | Two members of one linked collection group are the same kind over the same key (`{ terrains: hash<Kind[kd]>, things: hash<Kind[kd]> }`). They are one record set, so the second holds exactly what the first holds: almost always two tables meant to be separate that share an element type. Fires adjacent or apart; quiet on a different key, a different kind, a vector beside an index, and different element types. | Give one field its own element type, or remove the second: it answers what the first does. | C C · `@F7` |
| `needless-reference-parameter` | warning | A `&` on a tuple parameter that is never written. | Drop the `&`. | M · `@F21` |
| `needless-const-parameter` | warning | `const` on a primitive parameter that is never modified. | Drop the `const`. | M · `@F18` |
| `const-to-plain-parameter` | error | A `const` value (or a view of one) is passed to a record or collection parameter that is not declared `const` — of a declared function, of a function reference's type, or of a builtin's callback (the elements of a `const` collection); a plain heap parameter names the caller's value, so the callee could write it. | Declare the parameter `const` if the callee only reads it (`fn(const T)` for a function type), or pass a local copy (@C124). | C · `@F18` |
| `slow-reference-parameter` | advice | A `&` parameter that is only read — double-indirect on every access, and field mutation already propagates without it. | Drop the `&` unless you reassign the whole binding. | C · `@F21` |
| `retired-operator-function` | error | A program's `fn OpLt`, `OpAdd`, `OpIndex`, `OpConv…` (any operator's internal name): a function's name is lower case, `Op…` included (C23-R6, `@FR-Op-Std`), and no operator, `[]`, `as` or bound would reach it (@C132).  The refusal names the form it was meant for. | Write the `operator` method it meant (`operator compare`, `plus`, `minus`, `times`, `negate`, `to_<type>`); for `OpEq` / `OpNe` / `OpNot` or a name no type can define, a lower-case method called by name. | C · `@F37` `@F5` |
| `hook-written-as-fn` | error | `fn OpDrop(self: T)` or `fn OpCopy(self: T)`: no hook (C23-R1, `@FR-Op-Hook`) — compiled as a plain function it would be a release the compiler never calls. | Write `operator drop` or `operator copy` (`loft fix --apply` makes the edit). | M · `@F115` |
| `value-struct-drop-without-copy` | error | A `value struct` declares `operator drop` and no `operator copy` (@C207, `@FR-H-Drop-Value`): a value struct is copied at every call and every read out of a record, and a drop without a copy forbids every copy, so the type would be refused at nearly every use. | Declare `operator copy(self: T)` beside the drop, or make the type a `struct`, which is read where it lives. | C C · `@F115` |
| `step-written-as-call` | error | `next(c)` or `c.next()` on a cursor — a generator or a type with `operator next` (C23-R9, `@FR-I-Cursor`): the step has one spelling, `#next` after the place that holds the cursor. | Write `c#next`, `h.g#next`, `v[i]#next` (`loft fix --apply` makes the edit for `c.next()` and for `next(c)` on a variable). | M · `@F32` |
| `not-null-deprecated` | advice | `not null` is inert — a type is non-null by default now. | Delete it, or write `T?` if the type should allow null. | M C · `@F12` `@F1` |
| `module-name-shadowed` | warning / advice | Two packages declare a module of the same file name and NEITHER of them ships one of its own for this `use`, so it binds whichever the search found and load order decides. Since loft#976 a package that DOES ship `src/<module>.loft` binds its own and never reaches here. **Warning** when the file that won belongs to the ROOT PROJECT and the one that lost to a DEPENDENCY: a published package then answers differently than it does on its own, which is a wrong result (loft#949). **Advice** the other way round. | Warning: rename the project's own `<module>.loft`, since a consumer cannot edit the dependency. Advice: give the package a `src/<module>.loft` of its own, or write `use self::<module>` to say so explicitly. Outside a package there is nothing to qualify with, so there the cure is to rename one file and its `use`. | M · `@F16` |
| `use-circle` | advice | Files that `use` each other, directly or through other files: none of them can be finished before the others.  One for each such group of the program, with the number of files and the shortest circle, the line of each `use` in it.  A circle inside a library is told where that library is built, not to who uses it. | Move what the files share to a file that uses none of them ([WARNING_FIXES.md](WARNING_FIXES.md)). | M · `@F16` |
| `undeclared-dependency` | advice | `use <pkg>` resolved a package from the registry that the project's `loft.toml` never declares, so nothing distinguishes a dependency from a package that happens to be installed on this box — and an undeclared package resolves to the NEWEST installed, so it is not pinned either. Quiet for a bare script with no manifest above it, and for a package parsed out of the registry cache (that manifest is someone else's). | Run `loft install <pkg>`, which records it under `[dependencies]`. | M · `@F55` |
| `unknown-manifest-name` | error | The package's own `loft.toml` has a section or a name that is not in `index/manifest_names.tsv` (`@C214`); loft read past it. Only the package the program lies in is judged. | Take the name the message offers, or the section it says the name belongs under. |
| `manifest-name-above-floor` | error | A name that changes how the package is built or run came with a later loft than its `loft` floor admits (`@C214`): the older one would pass over it. | Raise the floor to the version the message gives. |
| `unknown-dependency` | error | A name under `[dependencies]` without a `path` that nothing on this machine answers and the registry's index does not list (`@C214`). Quiet without an index; nothing is fetched. | Take the name the message offers, or give the folder: `{ path = "../name" }`. |
| `hides-import` | advice | A function, type or constant of this file has the name of one that its `use lib::*` brings in, and wins (`@FR-F-Hide`, @C98).  Once for each name, at the file's own definition. | Nothing to fix when the own one was meant; `lib::name` reaches the library's, and another name reaches both. `LOFT_NO_HIDES_IMPORT` silences it. | M |
| `lib-flag-override` | advice | A `--lib` directory of this run provides a library the project pins or declares by path, and its copy runs instead (`@C173`: what the run says outranks what the project declares, which outranks what lies in a directory).  Says which copy runs, so a patched library is not mistaken for the released one.  Once per name; quiet for a name nothing pins or declares.  [PACKAGES.md § Resolution order](PACKAGES.md#resolution-order). | Nothing to fix: drop the `--lib` to run the pinned copy, or `loft develop <name>` to keep a copy that outranks the pin. `LOFT_NO_LIB_OVERRIDE` silences it. | M · `@F55` |
| `const-reevaluated` | advice | A file-scope `const` is an inlined expression, so its initialiser runs at every reference. | Compute it once in a function that caches. | C · `@F18` |
| `literal-wider-than-32` | error | An integer literal that does not fit 32 bits in a file under the 32-bit regime (`#width 32`, [WIDTH32.md](WIDTH32.md)), where a plain literal is an `i32`. | Write it with the `l` suffix (`5000000000l`), or give the binding the type `i64`. | C · `@F4` |
| `digit-separator-grouping` | warning | Digit separators that are not on thousands boundaries. | Regroup in threes. | C · `@F3` |
| `empty-braces-not-collection` | warning | An empty `{}` where a collection literal was meant. | Write `[]`. | M · `@F6` |
| `divide-by-constant-zero` | warning | Division or modulo by a constant zero — the result is always null. | Divide by a value that can be non-zero. | C · `@F38` |
| `unary-minus-binds-tighter` | warning | `-x ** y` parses as `(-x) ** y` — the sign binds tighter than `**`. | Parenthesise as `-(x ** y)`. | C · `@F37` |
| `read-size-not-type-size` | error | `f#read(n) as T` of a number type, `n` a constant that is not `T`'s size (`@FR-L-ReadSize`): too small always answers null, too large drops bytes. A computed `n` is not judged. | Leave the size out (`f#read as T`), or name the type of that size; skip bytes with `f#after += k`. | C · `@F40` |
| `read-size-not-element-multiple` | warning | `f#read(n) as vector<T>` counts bytes, and `n` is not a multiple of the element width, so the tail is dropped. | Pass `element_count * <width>`. | M · `@F40` |
| `file-write-width` | warning | `f += <integer>` with no width cast writes 8 bytes; a binary file usually wants an exact width. | Cast to the width you mean (`as i32`, `as u8`, …). | M · `@F40` |
| `persist-through-field` | advice | `store_persist_copy` on a collection reached through a field writes the whole container's store, which will not load back into a bare collection. | Copy a local of the collection's own type. | C · `@F40` |
| `missing-return-path` | warning | A function declared `-> T not null` has a path that returns nothing. Currently unreachable — a hard error fires first. | Return a value on every path, or declare `T?`. | C · `@F16` |
| `empty-body-return` | warning | A braced function or default interface method declared with a non-`void`, non-`iterator<T>`, non-`&T` return type has an empty `{ }` body, so it implicitly answers the return type's default value (`@C80`, `@FR-F-Return`). | Return the intended value, or write the default explicitly (`{ 0.0 }`, `{ 0 }`, `{ "" }`, `{ false }`, `{ null }`, `{ [] }`, `{ T {} }`) when a default stub is meant. | C C · `@F16` |
| `package-contract-drifted` | warning | A package was tested against an older loft contract than this one. | Ask its author to republish against the current contract. | C · `@F55` |
| `layout-upgrade-refused` | warning | A type whose values outlive the program changed in a way a store written by the project's last release cannot be upgraded across. Those types are the ones a `store_load*`, `store_persist*` or `swap_world` call hands over (a reload carries the world, never a frame), every `pub` type the project declares (a library's user may store it), and every type one of them holds; a store call whose argument is an untyped `reference` makes every type count. The changes: a field changed kind or narrowed, or a field a computed default was made from is dropped while older stores still need it (`formal/layout.md` `(L-Upgrade-Source)`). Measured against the baseline `layout.lock` beside `loft.toml`, which `loft package` records; the same answer `loft layout check` prints. Shown at the stored type's declaration. The program still runs, and `loft package` refuses to release over it. Silent with no baseline. In `loft --serve`, while a game it launched runs, each save is also checked against that game's world: a change the next build could not carry the world across warns the same way ("the running world cannot be carried into this build: …"), before any rebuild, while the game keeps running. | Write `fn upgrade(from: Release, old: <the old fields>, item: T)` for the type, or raise `data_compatible_with` in `loft.toml` so the releases it cannot read are refused with a pointer to the bridge release. For the running world: keep the old definition until the game has moved to this build, or stop the game and start it again. | C · `@F55` |
| `upgrade-null-dropped` | warning | A stored field lost its `?`, and the `upgrade` routine that declares it with the `?` in `old` never writes the field in `item`. A stored null then becomes the field's default, and the load says nothing (`formal/layout.md` `(L-Upgrade-Null)`). Shown at the routine. Quiet when the routine writes the field on any path, or uses `item` whole, as in a call that may write it. | Write the field: `item.i = old.i ?? <value>`. | C · `@F2` |
| `superseded-unknown-successor` | error | `#superseded "X"` names a symbol that does not exist, so the steer would ship dangling. | Name a real replacement, or drop the attribute. | C C · `@F109` |
| `superseded-not-folded` | warning | A `#superseded` symbol's body never calls its successor, so the steer ships without its fold. | Reimplement the superseded symbol as a shim over the successor. | C C · `@F109` |

**Every code offers a fix**, and `every_pinned_code_offers_a_fix` keeps it that way. When one
genuinely cannot yet, it goes in `FIX_BLOCKED` (`tests/e1_code_set.rs`) with the reason —
a listed exception, because a code that quietly ships without a fix looks exactly like one
that does not need one. That list is currently empty. It last held the `superseded-*` pair,
whose concept is `#superseded` itself: no catalogue entry meant no door, and a fix that links
nowhere is not finished. `@F109` cleared it, exactly as `@F106` had for `move`.

## Fix lines — `--explain`

A diagnostic says what is **wrong**. `--explain` (or `LOFT_EXPLAIN=1`) adds what to write
**instead**:

```
advice[avoidable-copy]: copy of vector<integer> — `src` is used again at line 8, so it could not be moved
  --> prog.loft:7
  |
7 |   h = Holder { v: src };
  |   ^
  fix  move line 8 above line 7   needs: line 8 does not need line 7 to run first   [move · @F106]
```

Three homes, no repetition: the diagnostic says what is wrong, the fix says what to write
instead, and the linked feature says why. A fix that re-explains the problem is duplication
the reader pays for every time; one that explains the concept inline has taken the
documentation's job. The concept (`move`) is a **handle** — the searchable noun that opens
the door — and `@F106` is the door.

**The rule cuts both ways, and the second cut is the one that costs.** A message may not
carry its own cure either. Most of these diagnostics used to (*"use `T?` for a checked cast,
or `?? d` for a fallback"*), so `--explain` printed the same advice twice. Moving it out is
what makes the three homes real — but it means a plain run now says only what is wrong, and
a reader who has never heard of `--explain` would simply be told less than before. One line
per RUN closes that:

```
error[cast-constant-out-of-range]: the constant 1e30 is out of range for `integer` — a bare cast asserts the value fits

note: 1 diagnostic above suggests what to write instead — re-run with `--explain`
```

Per **run**, not per diagnostic: a pointer under each one would double the output on a file
with fifty copy notices, which is the noise the opt-in exists to avoid. It disappears once
`--explain` is on — nobody needs to be told about a flag they just used.

**A message may only hand its cure away if a fix is there to catch it.** The copy notice
shows both sides: with a named source it carries the rewrite that holds at its site and the
prose says only what is wrong, and with no named source it has NO fix — so that branch keeps
its resolution inline. The alternative is a reader left with nothing at all.

**The copy notice fires only with a rewrite usable at its site.** "Still used after this
point" is a PATH question: a read in an arm exclusive with the copy's, or after the source is
assigned again (a loop's next turn), is no later use, and the copy is a move.  Where a later
use remains, the notice offers moving that statement above the copy (it is the source's one
later use, in the same statement list, writes nothing the copy's statements name and reads
nothing they write, leaves no list, and at most one side calls anything), or dropping it when
its result is never read.  With neither the copy is necessary as written, and nothing is
reported.  A copy whose type has no heap part, landing in an existing structure, is silent
too: the slot is inline, so a move writes the same bytes.  `LOFT_TRACE_COPY_ADVICE=1` names
each silenced site and why.

**Two tiers, and they gate who may affirm the condition, not whether a fix is clickable:**

| | interactive (one click) | unattended (batch, CI) |
|---|---|---|
| **mechanical** — meaning fixed by the code alone | yes | yes |
| **conditional** — correct only if the stated condition holds | yes, the click IS the affirmation | **never** |

A conditional fix states its condition in its own column rather than inside a sentence,
because a click has to affirm it: the reader must **see** the thing being affirmed, not
extract it from a clause. That is also what gives the CLI and an LSP code action one shared
shape — `title` on the lightbulb, `condition` in the confirm step.

The condition names the surviving use by **line**. "`src` is unused after here" sends a
reader hunting; "`src` is used again at line 8" is affirmable in a second, and that
difference is the whole point of the field.

**Not every diagnostic has a mechanical fix.** The append shape (`dst.data += src.data`) has
no build-in-place rewrite at all, so a fix set is shape-dependent; assuming otherwise ships a
fix that does not exist. And a site whose condition an author can see is false should offer
**nothing** — suppressing a bad suggestion matters more than emitting a good one, because
credibility is what makes the click safe.

Four of the codes show what that costs in practice. `coalesce-default-type-mismatch` has an
obvious-looking rewrite — cast the default — that is **not** offered as an `edit`, because
`"x" as integer` is a text parse that can fail, so synthesising it would answer one error
with another. `c-binding-not-interpretable` offers one fix and does not spell it: it is C the
compiler cannot write. (It offered a second — "run it on `--native`" — until @PLN128 arc C
made the ceiling apply to both backends. The code NAME still says "interpretable" and now
reads narrow, but a code is a frozen public surface, so the row moved and the name did
not.) `lost-write`'s two
ways out are BOTH conditional — the analysis proves the write is lost, never which of the
two the author meant, and a mechanical tier there would be a guess wearing the safe label.

`superseded-unknown-successor` withholds an `edit` for a reason worth keeping in view, since
it applies to any deletion fix: "drop the `#superseded` attribute" is a rewrite the compiler
knows exactly, but the diagnostic sits at the **definition**, not at the attribute's span —
so an `edit` there would tell an applier to delete the function. A fix may only spell an edit
it can also **place**.

**Ranking is on SOUNDNESS first; teaching is the tiebreak between fixes that both hold.**
Two codes make the distinction concrete.

`shift-amount-out-of-range` — `?? <default>` teaches an idiom and "use an amount inside
`0..=63`" teaches nothing, but a constant out-of-range shift is nearly always a wrong amount,
so the escape ranks second. The better lesson does not get to paper over a bug.

The two cast codes are the sharper case, and they cost a tier. `as τ?` is the idiom that
generalises, and it makes the expression **nullable** — which a target declared non-null
rejects, so `x: integer = "5" as integer?` does not compile. The parser cannot see that
target: applying the fix changes what pass 1 INFERS, so the same source that reads
`x: integer` before the rewrite reads `x: integer?` after, and only a re-parse knows. That
makes the checked cast **conditional**, not mechanical — its meaning is not settled by the
code alone — and it ranks below the discharging forms that hold wherever the diagnostic
fires. `loft fix` confirms it either way: `verified — yours to accept` where it holds,
`REJECTED` where it does not.

This is the general shape, and it is worth stating once: **a fix's tier is a property of the
evidence, not of how short the rewrite looks.** `lost-write`'s `d = &s.items` is one token
and still conditional, because the analysis proves the write is lost and never which
resolution was meant.

`--explain` never applies anything. `loft fix` is where a fix gets checked and written.

## Checking a fix by running it — `loft fix`

The compiler holds the analysis that raised the diagnostic, so a candidate rewrite can be
**applied to an in-memory copy and the analysis re-run**. That is what an IDE quick-fix
historically could not do, and it turns "this fix is sound" from an assertion into a
measurement.

```
$ loft fix prog.loft
prog.loft
  prog.loft:2  double the brace        [verified]
  prog.loft:7  make the cast checked   [REJECTED (the rewrite introduces an error or a warning)]

$ loft fix --apply prog.loft
prog.loft
  prog.loft:2  double the brace        [applied]
  wrote 1 fix(es) to prog.loft
```

A fix `Clears` only when the diagnostic's **code** is gone from the re-analysis *and* no
error appeared that the original did not have. Both halves are needed: a rewrite that
silences one error by causing another is not a fix, and that is exactly what a
pattern-matched suggestion produces. Matching on the code rather than the message is why the
code index landed first — prose is free to change, the code is not.

`--apply` writes a fix only when all three hold:

| gate | rejects |
|---|---|
| `Mechanical` | a fix whose correctness rests on a condition — an unattended run has nobody to affirm it |
| spells an `edit` | a fix that knows the rewrite but not where it goes |
| verifies | a fix that does not clear its own diagnostic, or that breaks something else |

**The second gate decides `loft fix`'s reach.** A code marked `M` whose fix spells no edit is
seen by `--explain` alone.  `EDIT_BLOCKED` in `tests/e1_code_set.rs` lists those codes, each with
what stops it; every other `M` code spells one.  A conditional fix may carry an edit too
(`cast-constant-out-of-range`, `text-parse-may-fail`): it is reported, never written.

Where the end of the span is not known when the diagnostic is raised, the edit is attached
later: `Diagnostics::set_fix_edit` takes the diagnostic's index once the parser has passed the
end, as `redundant-coalesce` does for a default it has yet to parse.

**A fix is verified by a count.** It clears when the number of diagnostics with its code drops by
one, so two instances of one code in a file do not mask each other.

The list is a gate.  `every_mechanical_fix_is_applicable_or_listed` (`tests/e1_code_set.rs`)
drives `loft fix` itself over each code's trigger program and requires that a code whose
`--explain` output offers a fix with no `needs:` clause is one `loft fix` can name, or has a row
in `EDIT_BLOCKED`.  Both directions are red: a missing row, and a row for a code that has since
gained an edit.

The scan is scoped to each code's own diagnostic block, from its header to the next.  A trigger
program often reports more than the code it was written for (the `double-move` probe also raises
`avoidable-copy`), and the whole output would attribute one code's mechanical fix to another.

`superseded-call` is worth naming separately, because it is REJECTED every time
it fires. The edit is a bare rename, and the stdlib's only
`#superseded` symbol has a successor of different arity — `sum_of(v)` is a shim over
`sum(v, 0)`, and `sum` has no default for `init`, so the renamed call does not compile. The
verification is right; the edit is under-specified.

**The program is never run.** The design asked for a behaviour comparison across both
backends; that would mean executing the author's code as a side effect of their asking what
to write — code that may write files, take a network turn, or not terminate. Verification is
static, and stops where acting on the author's behalf would begin.

`text-parse-may-fail` is the standing example of the third gate paying for itself.
`x: integer = "5" as integer` is offered the checked cast like any other failing parse, and
`as integer?` there yields `integer?` into a non-null slot — plausible, and refused by the
measurement. The same fix verifies where the target is not annotated, which is why it is
CONDITIONAL and ranked last rather than removed: it is the right rewrite most of the time,
and the author can tell in a second whether their own declaration allows it.

## In an editor

Three surfaces, and they carry different halves:

| LSP field | what it carries |
|---|---|
| `codeAction` | a quick-fix per fix that spells an `edit` — both tiers, since a click IS the affirmation. A conditional fix's title carries `— only if …` so the condition cannot be missed, and only mechanical ones are `isPreferred`, because a "fix all" gesture has nobody reading. |
| `relatedInformation` | **every** fix — title, condition, concept and door — as text under the diagnostic |
| `codeDescription` | the code's row in this file, as a link the editor renders on the code itself |
| `source.fixAll` | one edit applying every mechanical, VERIFIED fix — delegated to `fix_apply::apply_fixes`, the same function behind `loft fix --apply`, so the two lanes cannot drift |

**`relatedInformation` is the one that matters most, and it is easy to think redundant.** A
quick-fix needs an `edit`, and only 5 of 62 fixes have one — the rest name a rewrite the
compiler cannot place. Without this row an editor shows a message that, since the messages
stopped carrying their own cure, deliberately no longer says what to write: the cure would
live in the CLI alone, and the editor would be strictly worse off than before the trim.

The `codeDescription` link targets `main`, so it resolves from a release and 404s from a
branch that has not merged this file yet. That coupling is deliberate — a user reaches the
binary through a release cut from `main`, the same commit that carries this page.

**An UNMASKED error is not one the fix caused.** `parse_source` returns early when pass 1
errors, so a truncated parse reports no pass-2 diagnostic at all — casts, shifts, most
semantic lints. Fixing the pass-1 blocker lets the next parse reach them, and a plain
set-difference reads every one as damage the rewrite did. That made `--apply` and fix-all
refuse any file whose fix was not its only error.

Verification therefore compares the two parses only when they are **comparable**: when the
original got as far as the rewrite did. Where it did not, the fix is judged on its own
diagnostic alone — it cleared the blocker, and what the deeper pass then finds was always
there. Which is what a person does: fix the syntax error, then read the type errors.

Judging this by POSITION would have been wrong, and measuring said so before any code
changed: an unescaped brace hides a bad cast three lines below it *and* another two lines
above. The mechanism is the phase, not the line.

The gate still bites where a rewrite genuinely breaks something, because that failure lands
in the same phase the original reached: `x: integer = "5" as integer?` is still refused.
`a_genuinely_broken_rewrite_is_still_refused` is what keeps "ignore unmasked errors" from
becoming "ignore all errors".

**Errors get codes when they get FIXES.** The did-you-mean family is the model: each site
already computed a replacement and knew where the name sat, so the fix was a rename with a
real span — and coding them was justified by that, not by a coverage number. 500-odd parse
and type errors remain uncoded on purpose; a code is frozen the moment it ships, and minting
one for a message that will never carry a fix buys a permanent name for nothing.

**The spelling is a guess; the re-parse is what makes it a measurement.** A suggestion is
chosen by edit distance, which knows nothing about arity or type — `helpr` → `helper` can be
the right spelling and the wrong call. Verification catches exactly that, and it is the
reason these can be `Mechanical` and written unattended: a pattern match alone would have
edited the file and left it broken. It is also why the family reached the LSP years before
it could be applied — a quickfix a human clicks is a different risk from one a
fix-on-save applies.

## Who a diagnostic is addressed to

There are **two independent axes**, and a new diagnostic answers both.

| axis | question | decides | mechanism |
|---|---|---|---|
| **tier** | can ignoring it produce a WRONG RESULT? | does it gate CI | `Level::Warning` vs `Level::Advice` |
| **reach** | who can act on the cure? | who sees it at all | `Diagnostics::reaches_author` |

> **A diagnostic reaches only whoever can act on its cure.**

Every `warning` and `advice` loft emits names a cure that is an edit to the code it points
at — rename the field, declare the default, split the function — and the cure is a
construction that says MORE than the code did, chosen for where the problem comes from, never
only a silencer ([WARNING_FIXES.md](WARNING_FIXES.md)). Pointing one at a reader who
cannot make that edit is noise by construction, and noise that reads as *their* defect: the
Parser chapter of the reference, whose whole content is four `parser::parse` calls, printed
**eleven** notes about the internals of two libraries the reader did not write (loft#1260).

**Nothing to do per lint.** The gate sits in `Diagnostics::add_at_coded`, the one place every
route reaches — the `diagnostic!` / `diagnostic_at!` macros, and the post-scope lints that
call `add_at_coded` directly with a `&mut Diagnostics`. A new lint is covered by existing.
Errors are never dropped: a program that will not run has to say so whoever is reading.

**The scope is the PROJECT, not the entry file**, and that distinction is the whole
correctness of it. `Data::source_is_owned` answers `source == MAIN_SOURCE`, which is the
entry — so under `loft test` a package's entry is `tests/*.loft` while the code under review
is `src/*.loft`, and an entry-file rule silences a library's lints in exactly the run that
exists to catch them. Measured, and it had already happened: `linked-group-apart` gated
itself that way, fired for a struct in an owned program, and was silent for the same struct
in its own package's test run. The scope is therefore the nearest `loft.toml` above the
entry (`resolution_scope::project_root`); with no manifest it is the entry's own
DIRECTORY — `main.loft` plus the modules beside it is an ordinary program, and scoping to
the single entry file repeats the same mistake one level down. Not its subdirectories: a
vendored dependency goes in a `lib/` below, which is not beside anything.

**`warning` gets the same answer as `advice` here**, which is a decision rather than a
consequence. A consumer who cannot edit a dependency is not helped by learning it has a
lint, only told that something they cannot fix is wrong — and loft is meant to be boring
([GOALS.md](GOALS.md)). Its own author still sees it and `LOFT_DENY_WARNINGS=1` still gates
on it there, because when the author builds the library the library IS the project. The two
alternatives were considered and rejected: *attribute it but keep printing it* makes the
noise polite rather than actionable, and *keep it for a local path dependency* confuses
"can write the bytes" with "owns the code" — the dogfood doctrine forbids editing a
dependency's tree either way.

So: **do not add an ownership test at a lint site.** One home, or the argument gets
re-litigated per lint and the next author guesses.

**The consequence for this repo, stated plainly.** `lib/*.loft` are libraries with no
`loft.toml` of their own, and the repo root has none either — so when a doc chapter or a
guard `use`s one, its lints are now addressed to nobody and are dropped. That is the right
answer for a consumer and a loss for us, who can edit them. The channel that replaces it is
to make the library the ENTRY: `loft --interpret lib/parser.loft` prints its own four, and
the LSP does the same for the file being edited. The durable fix is for these to become
packages with a manifest and their own CI, at which point their `loft test` sees everything.

## How a diagnostic spells a type

**A diagnostic spells a type the way its reader could have written it.** The section above
decides WHO a message reaches; this decides what it says once it gets there, and the two fail
the same way — a message addressed correctly but written in a notation the reader has never
seen is a message they cannot act on.

`Type` answers two different questions and has two functions for them:

| | |
|---|---|
| `Type::name` | **the schema key** — *which type is this?* `typedef.rs` builds wrapper types from it (`main_vector<…>`) and `state` looks stores up by it, so re-spelling a keyed type here RE-IDENTIFIES it: the wrappers built from the old spelling and the stores looked up by the new one do not meet (`tests/lazy_sql_source.rs`). |
| `Type::source_name` | **the source spelling** — *what did they write?* This is the one a message asks for. |

They differ at two leaves and nowhere else.  An INTEGER's key is its range, `integer(0, 255)`;
its source spelling is its alias (`u8`, a program's `type Lim = …`) or the range as written,
`integer limit(0, 255)` (`Data::integer_spec_name`).  The keyed collections:
`name` renders the key list with
`{:?}`, so `index<Rec[id]>` comes out `index<Rec,[("id", true)]>` — a Rust tuple and a boolean
whose meaning (ascending) has no spelling in the language. That is not a rendering of what the
author wrote; it is a notation they have never seen, and a refusal that names it sends its
reader looking for a type that is not in their program.

**Both are one body.** `render(data, source)` carries the flag through its own recursion, so a
type is spelled one way all the way down. Holding them apart as two match statements is what
drifted three times (loft#956, loft#1434, loft#1449) — and never at a keyed arm, always at a
CONSTRUCTOR that had not learned to recurse. `source_name` had arms for `Optional` and `&`, so
`hash<It[k]>?` read right while `fn(&hash<It[k]>)` rendered its parameters through the schema
key. One body makes the arms exhaustive: an arm either recurses or it is a leaf, and a leaf
reads the same under both.

**`scripts/diagnostic_spelling.py check` is the gate** (`make ci`, via
`tests/doc_hygiene.rs`). It fails on a `Type::name(data)` render inside a diagnostic emitter —
`diagnostic!`, `diagnostic_at!`, `specific!`, or a direct `diagnostic_format(…)` — and on ANY
such render in `src/parser/` or `src/variables/`, the layers that talk to the author. A render
that genuinely means the schema key marks its line `// schema-key — <why>`; there are six, and
they are type IDENTITY (a `__tuple<…>` comparison, a `t_<LEN><Type>_` method name) or a
developer trace behind `LOFT_TRACE_UNWRAP`.

⚠ **The marker goes on the RENDER'S OWN LINE**, not in a comment above it — the check reads the
line the call sits on. That is the first mistake a reader makes, and it is the one an author
writing a careful explanation makes by default, so the failure message says it too.

The wider rule is why the gate is not span-only. A span cannot see `let nm = tp.name(data);`
on the line above the `diagnostic!` that interpolates it, nor a helper called from inside one
— and that is where the sites actually were: after every in-span render in those two layers
had been converted, 20 of the 26 left were still user-facing, and one message carried both
spellings three lines apart. **The gate exists because nothing else can fail here.** An
unreadable message leaves the compiler right and the program wrong, so no test goes red and
only the author pays; without a check, the next pass converts the sites someone happened to
have a symptom for and leaves a fourth residue.

**And the error-message BASELINES are not that check, which is measurable rather than
argued.** The eight conversions found on the joined tree changed no golden output at all — so
the locked-in baselines contain no case that renders a keyed collection, and every one of them
would have stayed green through the whole drift. That is a gap in the golden set worth closing
on its own; it is also the reason this gate is a source-side check rather than an output-side
one. A baseline can only pin a message someone thought to write down, and the sites that get a
type's spelling wrong are exactly the ones nobody had a symptom for.

## Adding a code

1. Emit through `Diagnostics::add_at_coded` (or `diagnostic!(… code = "…", …)`), never the
   uncoded `add_at`. Write the message as what is **wrong** — no "use X instead" clause; that
   is the fix's job, and a message carrying both is the duplication above.
2. Add the row to the table above **in the same change**. A code with nothing to grep to is
   the same dead door as a concept with no catalogue entry.
3. Attach the resolution with `Diagnostics::fix_last`, and give the concept a `@F` entry that
   exists. This is not optional: `every_pinned_code_offers_a_fix` fails a code that renders
   none, and `every_offered_door_resolves_to_a_catalogue_entry` fails a `@F` that is not in
   the catalogue. If the fix genuinely cannot be offered yet, add a row to `FIX_BLOCKED`
   naming what blocks it — a listed exception, never a silent one.
4. **Measure a new or widened `warning` over every program we can reach, off this box.** A
   warning gates a library's CI, so its reach over loft, every `loft-libs-*` repo and the
   consumers is known before it lands: push a commit carrying `Lint-sweep-base: <sha>` and
   `Lint-sweep-code: <code>` trailers to the `lint-sweep` branch, and
   `.github/workflows/lint-sweep.yml` lists every file whose count moved, with the new
   build's diagnostics there (`scripts/lint_sweep.py` runs the same locally).

5. **Point the caret with `diagnostic_at!` whenever detection happens after parsing.**
   `diagnostic!` uses the lexer's CURRENT cursor, which is only right while the offending
   construct is still under it. A whole-function judgement (complexity, parameter count,
   trailing booleans) needs the whole body first, and by then the cursor sits on the NEXT
   definition — so all three of those pointed at the following `fn` while the prose named
   this one, which reads as advice about a function that is fine (loft#815). Pass the
   definition's own `position`. Same rule for anything checked after its expression is
   consumed. Guard: the golden case
   `tests/error_messages/cases/48_advice_points_at_the_function_it_names.loft`, whose
   fixture deliberately ends in a `next_function_marker` no caret may land on.

6. **A seek to a diagnostic site is not free — it moves what every LATER position is read
   from.** `Lexer::to` points the reporting position at a declaration a whole-body pass is
   complaining about; it does **not** move the read cursor, and the tokenizer keeps
   incrementing that reporting position on every physical line it pulls afterwards. So a
   seek left standing shifts the caret of every diagnostic in the rest of the file, the
   `file:line` of a runtime span, and the line the compiler injects into `assert` — all by
   the same constant, which is what makes it read as correct. Measured: a needless-`const`
   parameter made all nineteen assertions of one test file report seven lines early, so a
   failure printed **another** assert's source under this one's message (loft#625's
   mechanism, at a site that fix did not reach).

   The seek now ends at the next token scanned from source, so a missing restore costs the
   one diagnostic it was made for. A pass that emits several diagnostics and then keeps
   parsing still restores explicitly (`let p = lexer.at(); … lexer.to(p);`) — a position
   read back with `at()` before that next token still sees the seek. Guard:
   `runtime_warnings.rs::a_seek_to_a_warning_site_does_not_shift_later_positions`; the
   corpus-wide re-measure is `LOFT_TRACE_ASSERTS`
   ([GUARDS.md](GUARDS.md#the-set-a-suite-runs-is-not-the-set-it-contains-loft_trace_asserts)),
   which reads exactly this injected line.

7. **The cursor is one token AHEAD of what the parser has decided about, and `diagnostic!`
   now attributes to the consumed source when that token has crossed a line.**
   `Lexer::position` is the scan cursor: the END of the token the parser is *holding*. A
   check that can only run once a construct is complete — a write to a `const` parameter, a
   nullable reaching a non-null slot, a capture inside a `parallel` arm — raises with the
   cursor already advanced to the next token. While that token is on the same line both
   answers agree, which is exactly why this looked right for years: loft statements usually
   end in `;`, and the `;` keeps the cursor on the statement's own line. Drop it — which the
   language invites, being expression-oriented — and the caret follows the cursor to
   wherever the next token happens to be:

   ```loft
   fn f(a: const integer) {
     a = 42        // ← the error is here
   }               // ← the caret was HERE, and blank lines between them moved it further
   ```

   `Lexer::report_pos` is the one place that decides this: a diagnostic goes to the end of
   the CONSUMED source (`Lexer::prev_end`) whenever the current token starts on a later
   line, and to the cursor otherwise, so the existing same-line column contract is
   untouched. A deliberate `Lexer::to` seek (item 5) outranks both — that position was
   chosen — and the position is only used when it belongs to the same file.

   **A site that really is about the token the parser is HOLDING says so, at the site.**
   Three do: `'struct' definitions must be at file scope` and the `..hi` open-range refusal
   are raised while looking at the offending keyword, and `unreachable-code` is raised
   holding the first token of the unreachable statement. All three now name their position
   (`Lexer::specific` / `pos_diagnostic_coded`) with a comment saying why — the same shape as the 48 sites already reaching for
   `Lexer::peek_pos`. That claim can only be made by the site; the default cannot guess it,
   and measuring proved it: attributing *every* diagnostic to the consumed source moved 107
   of 248 `parse_errors` fixtures, and the ones that moved were syntax errors about the
   current token, all of them worse.

   The gain was not only the missing line. Two diagnostics were pointing at an entirely
   **different construct**: `circular init dependency` landed on the `fn` after the struct,
   and `Not all code paths return a value — function 'classify'` landed on the function
   *after* `classify`. Two more were on their function's closing `}` — the deferred
   `OpMinInt` arity errors and `Unknown field Point.z` — and now land on the expression.
   `Expect token ;` now points where the `;` belongs rather than at the line below it.

   The corpus-wide re-measure is `scripts/diag_position_audit.py` (a report, not a gate — the
   position twin of `LOFT_TRACE_ASSERTS`): its sharp filter, *the caret sits on a line that is
   nothing but a closing brace*, went **19 → 4 → 0** across two passes.

   Guards: `parse_errors.rs::a_diagnostic_names_its_own_line_{whatever_follows_it,
   with_no_terminator, across_blank_lines}` — one statement in three layouts, asserting
   they AGREE rather than a hand-picked line, since a hand-picked expectation only ever
   pins the layout it was written for. The first cell is the one that always passed; it is
   in the file to show what hid the other two. `a_current_token_diagnostic_still_names_the_
   current_token` pins the opt-out direction. All proven able to fail by disabling
   `report_pos`.

8. **A whole-CONSTRUCT check must still name the part it is about, and `report_pos` cannot
   guess which part.** The default of item 6 is right and not enough for a check that can only
   run once a whole construct is complete: its consumed source genuinely ends at the closing
   brace, so the caret lands there. That is correct and useless — a struct has many fields, and
   *"somewhere in this struct"* is not an answer. Each such site holds a better position:

   | check | now points at | how |
   |---|---|---|
   | `circular init dependency` | the field the cycle STARTS from | the field name's position, threaded through `init_deps` |
   | a generator's discarded tail value | the tail expression | `l[last].span_pos()` — a call is already span-wrapped at its `(` |
   | a tail conversion (narrowing, `not null`) | the tail statement | `block_result`'s `tail_pos`, captured per statement by the block loop |

   Two cost nothing to reach: `tail_pos` was already a parameter of `block_result` and used by
   exactly one check, and the N-Store tail check next to it already read `span_pos()`. Only
   `circular init` needed a new datum. Measure before widening a site: three of the four
   narrowing POSITIONS (assignment, argument, struct-literal field) already named their own
   line — only the return tail did not — so the fixture pins all four, or a later change could
   move the working three unnoticed.

   ⚠ **Seek with `Lexer::to`, end with `Lexer::end_seek` — never with a second `to`.** Seeking
   back leaves `seek_return` pending, and `report_pos` reads a live seek as a deliberate choice
   and stops attributing to the consumed source. So every diagnostic the pass raises AFTER the
   seek silently reverts to the scan cursor. Measured: seeking around the block-tail conversion
   that way sent `Not all code paths return a value — function 'classify'` back onto the
   FOLLOWING function, which is the same defect item 6 had just removed. `missing_return_not_null`
   is the guard that caught it.

9. **A lint that counts uses does not count a release.**  Such a lint reads the IR after
   `scopes::check`, which places a release for every value it owns; a release is neither a
   read of the value nor a write into it, and counted as a use it hides the very fact the
   lint asks about — a copy nothing reads, a member two owners release.  Ask
   `use_analysis::releases_first_arg` (a free, a drop hook or a cascade) and skip it.

## Switching a diagnostic off

How a run picks its renderer, and the environment switch that silences each lint — with what
the lint catches, where it is quiet, and why it is a `warning` or an `advice`.  A switch is
an opt-out for one run; the lint's cure is always an edit at the site it names.

**Error rendering (@PLN28):** `LOFT_ERRORS=pretty|compact` (or `--errors=…`) picks the
user renderer — `pretty` (default: `file:line:col` + source line + caret) vs `compact`
(single line; the test harness pins this). Diagnostic toggles (default-on opt-outs, except
the last two which are opt-in): `LOFT_NO_WARN_RUNTIME` (undefended-fault-site warning) ·
`LOFT_NO_HINT_NOT_NULL` (`not null` field hint) · `LOFT_NO_DEAD_STORES` (@PLN107 dead-store lint: a copy mutated but never
read, e.g. `d = self.data; d[i]=x` where the bind COPIES so the write is lost — a `len(d)`
BOUND GUARD does not count as reading it, since a length cannot witness an element write;
that hole made the lint silent on `if i < len(d) { d[i]=x }`, the exact shape the `v[i]`
may-be-null warning asks for, and the published `graphics` canvas shipped every drawing
primitive as a no-op through it) ·
`LOFT_NO_DOUBLE_MOVE` (@PLN139 stage G: one droppable handed to TWO owners — `s1 = S{h:c};
s2 = S{h:c}` — where each owner's death releases what it owns, so the resource is released
twice. Counts hand-offs per source with the SAME predicate that suppresses the source's own
drop, so lint and mechanism cannot drift. `warning` because ignoring it produces a wrong
result; therefore an UNDER-approximation — silent across opposite `if` arms, a reassignment
between the hand-offs, and a terminator, and blind to the iteration count of a loop) ·
`LOFT_NO_LOST_TEMP_WRITE` (loft#894, the second `lost-write` shape: a call writing through a
by-value struct parameter GIVEN a value returned by another call — `hurt(first(s), 10.0)`
writes a copy that is freed at the end of the statement, while `hurt(s.es[0] ?? E{}, 10.0)`
lands, and nothing at the call site said which. Needs BOTH facts to meet: the callee writes
through that parameter (read off its own body) and the argument copies a place the caller
can still REACH (read off the return type's deps) — the second is what keeps
`hurt(fresh(), …)` and the write-then-return builder idiom quiet) ·
`LOFT_NO_STEER` (@PLN102 arc C recommended-idiom channel: a call FROM OWNED source to a
`#superseded "Y"` symbol warns *"`X` is superseded — use `Y`"* + a CI fold-lint; inert until a
symbol is marked — see [COMPATIBILITY.md § Folding](COMPATIBILITY.md)) ·
`LOFT_NO_TAIL_WARN` (`tail-call-not-jumped`, `(R-TailSelf)`, @C155: a self-call in tail
position that stays an ordinary call.  Silences the warning only — `LOFT_NO_TAIL_SELF` is the
switch that stops the jump itself, so a call that does jump still jumps.  For a run over
recursion on trees known shallow, an AST walk, where every site would need its
`r = f(…); r`) ·
`LOFT_NO_PARAM_COUNT` (≥8 REQUIRED parameters — defaulted and compiler-hidden ones
excluded; separate from complexity because a caller's burden and a reader's burden have
different fixes: a struct vs an extracted function) · `LOFT_NO_API_ADVICE` (the two API-design advices, `@FR-R-Escape`: `api-copies-collection`,
a `pub` function answering a copy of its parameter's collection, and `api-redoes-per-field`,
a `pub` function building a heap-owning intermediate from its parameter and answering ONE
value of it — per-call work the CONTRACT forces on every caller and no rewrite can share
across the calls a consumer makes; measured 11–55× on the pluginabi accessors.  `advice`,
reaching the library's author only; a rewrite-reachable shape such as an edit answered as
a fresh record is NOT flagged — a construction merely outside what the rewrites reach is
not a design fault.  Census 2026-09-25: 13 sites in 42 library packages, every one an
accessor that decodes or derives per call) ·
`LOFT_NO_DEFAULT_HINT` (≥2 trailing
booleans with no default — advertises default parameters, which are under-used and free to
adopt: adding a default is additive, so existing callers keep working) ·
`LOFT_NO_NARROW_FALLBACK` (@C127 `narrow-fallback` ADVICE: a compound step into a
DECLARED narrow range whose result does not fit takes the type's DEFAULT — `x: u8 = 250;
x += 10` answers `0`, `h: integer limit(1000, 1100) = 1050; h += 5000` answers `1000` —
and nothing at the site says so.  The WRITTEN-OUT `x = x + 10` is refused at compile
time, so the compound step is the one arithmetic shape where the language cannot ask the
author what an unfitting result should become.  The cure is the pair `@FR-E-Uncomp-Seen`
already fuses (`if !x { … }` as the very next statement) or choosing the value with
`x = (x + n) ?? d`.  `advice`, not `warning`: the default IS what the language promises
for an unfitting value, so ignoring it cannot produce a result the language did not
promise.  Quiet where the target keeps a code for its own failure — a `τ?`, an `i32`, a
plain `integer` — where the check IS fused, and where the author chose the value; census
2026-09-23: 16 of 1 653 corpus files, every one of them a test about narrow overflow) ·
`LOFT_NO_OMITTED_FIELD` (loft#914 `omitted-field-zero` ADVICE: a struct literal that names
SOME fields and leaves another out — the omitted one takes its type's zero and nothing in the
declaration chose it, which bites where zero is a meaningful value of the field's domain
(dryopea's palette index wanted `-1`; `0` is the entry that erases). Advertises the DECLARED
FIELD DEFAULT (`palette_pick: integer = -1`), the cure that already exists and was simply
undiscoverable. `advice`, not `warning`: the zero is documented behaviour, so ignoring it
cannot produce a result the language did not promise. Quiet on a field with a declared
default, on a NULLABLE field (absence is a value it holds), and on a bare `S {}` — that asks
for the whole default record; the ambiguity is only in the PARTIAL literal) ·
`LOFT_NO_SCALAR_HOLE` (`match-scalar-hole` ADVICE: a `match` over a plain struct whose arms
leave a value out answers null for it (`τ?`) or, as a statement, does nothing.  The null is
`(M-Total)`'s answer and the type carries it, which is why this advises rather than warns.  Quiet
where a `_` or a bare-binding arm takes the rest; every other subject is refused instead) ·
`LOFT_NO_LINKED_GROUP` (loft#926 `linked-group-double-fill` WARNING: one struct literal, or <!-- doc-lint: ok -->
one block's appends, gives RECORDS to two members of a linked collection group — two keyed collections over one
element type are two routes to a SINGLE record set, so both end up holding everything and
nothing at the literal says so. Quiet on a member written `[]`, which is how every group is
constructed, and quiet when only one member is filled — those are the deliberate uses.
`warning`, as `lost-write` is: the language documents the shared set, and the author who
fills both routes still gets a set holding both batches, which is not what the program
means, with nothing else saying so) ·
`LOFT_NO_GROUP_SAME_KEY` (`linked-group-same-key` ADVICE: two members of one linked group of
the same kind over the same key — the case `linked-group-apart` cannot see, because two
separate tables are usually declared side by side.  `advice` for the reason the group lints
share: the group is what the language documents) ·
`LOFT_NO_GROUP_APART` (`linked-group-apart` ADVICE, the DECLARATION-side half of the same
question: a linked group whose members are declared APART, with an unrelated field between
them — `{ entities: vector<E>, tick: integer, spawn_index: hash<E[id]> }`. The declaration is
the only place the pairing is decidable; by the time a `len` reads 0 a group that did not
form looks exactly like an empty one. Adjacency is the signal rather than the group itself,
because the idiom is written TOGETHER while a group nobody intended is two fields added at
different times for different reasons. Quiet on adjacent members, on a pair with no keyed
member, and on a LIBRARY's struct, which a consumer cannot rearrange) ·
`LOFT_NO_HIDES_IMPORT` (`@FR-F-Hide` `hides-import` ADVICE: a definition of the file hides what a
wildcard import offers under that name) ·
`LOFT_NO_LIB_OVERRIDE` (`@C173` `lib-flag-override` ADVICE: a `--lib` directory replaced
a library the project pins or declares by path — says which copy runs, once per name) ·
`LOFT_NO_UNDECLARED_DEP` (loft#968 `undeclared-dependency` ADVICE: `use <pkg>` resolved a
REGISTRY package the project's `loft.toml` never declares — so nothing distinguishes "we
depend on this" from "this happens to be installed on the box that built it", the negative
gate *drop the dependency and the tests must stop compiling* cannot be written, and an
undeclared package is not pinned either (measured: it resolves to the NEWEST installed).
The resolution stays — auto-load is deliberate; the silence was the defect. Quiet for a
bare script with no manifest above it, and for a package parsed out of the registry cache,
whose manifest is someone else's to fix. `advice`, not `warning`: the program computes
what the language promises on this box, and what is wrong is that the manifest does not
describe the project) ·
`LOFT_NO_SHADOWED_BY_METHOD` (loft#940 `shadowed-by-method` WARNING: a LIBRARY's free
`fn f(x: τ, …)` that no bare call can reach, because `find_fn` resolves the method
spelling `t_<τ>_f` before the free `n_f` and reaches it through the stdlib row from
every source — so the shadow covers the declaring file and the library's own other
modules, not just a consumer, and `pub` is not the axis. @PLN102 @C97 keeps the
DEFINITION legal on purpose (module-scoped, so the stdlib can grow without breaking a
shipped library) and `lib::f` still reaches it; the silence was the defect. `warning`,
not advice: a library `find(pattern: text, input: text)` has the stdlib's exact arity and
argument types, so a bare `find(p, i)` type-checks and answers the wrong thing, and a
`#superseded` mark does not exempt it — such a function is removed (COMPATIBILITY.md). Quiet
where the same name is a method on ANOTHER receiver type — arg-type dispatch keeps that
one reachable — and quiet for a collision with a stdlib FREE function, which the import
outranks) ·
`LOFT_NO_VARIANT_FIELD` (loft#980 `variant-field-unchecked` WARNING: `c.field` on a
struct-enum names a field only SOME variants declare. The access resolves at COMPILE
time to the first variant that has it, and the layout gives a shared name+type one
slot — so the read is right for the variants declaring it and reads ANOTHER variant's
bytes for the rest, with the tag never consulted: `a.n` on an `Anon` answered
`Anon.k`'s value, and `a.label = "x"` wrote into a record whose tag still said `Anon`,
after which `match` still reported `Anon`. Direct payload access STAYS — @C89 decided
permanently that enum payloads are named fields you read straight, with matching for
DISPATCH and never for extraction; the silence was the defect. `warning`, not advice:
the value read is another variant's, typed as this one's. Quiet when EVERY variant
declares the field (one shared slot — measured correct even where the variants'
preceding fields differ in width), quiet for `match`/`is` bindings, which are per-arm
and are the cure it names, and quiet for a synthetic `__nullable<S>`, whose payload
access is @PLN25's null model rather than a variant question) ·
`LOFT_NO_LONG_ROUTINE` (`long-routine` and `stale-long-mark`, WARNINGS by @C199: a function
over 100 lines from its `fn` line to its `}` without `#long "<why>"`, and a `#long` on one
within the bar) ·
`LOFT_NO_DROPPED_RESULT` (`dropped-result`, a WARNING by @C201: a statement that calls a
routine answering a value and reads nothing of it, where `_ = f()` is the cure, or that does
nothing) ·
`LOFT_NO_SELF_PLACE` (`self-compare` and `self-assign`, WARNINGS: a comparison with one place on
both sides, and a place assigned to itself) ·
`LOFT_NO_LOOP_WITHOUT_END` (`loop-without-end` and `stale-loop-mark`, WARNINGS by @C199: a loop
with no end of its own that carries none of `#ends`, `#bound`, `#endless`, and a marker over a
`for` that ends of its own) ·
`LOFT_NO_COMPLEXITY` (function-complexity ADVICE: cognitive complexity ≥ 40 — a
construct costs `1 + nesting`, so 8 sequential `if`s cost 8, 3 nested cost 6, a flat
`match` costs 1 whatever its arm count; counted at PARSE time because the IR is
post-desugar and would charge `??` and `for` as branches the author never wrote;
names the deepest-nesting line, since that is where a split pays) ·
`LOFT_NO_STRICT_INDEX_TEXT` (@PLN110 3a text strict-index units lint: warns on
`for i in 0..len(s) { s[i] }` AND `{ s.byte_at(i) }`, incl. via a local (`n = len(s); 0..n`) —
`len(text)` is a CHARACTER count but both reads are byte-indexed, so the loop truncates
multi-byte text silently (the `cbor` encoder shipped this); advisory, use `for c in s` or
`0..size(s)`) ·
`LOFT_LINT_STRICT_INDEX` (**opt-in**, @PLN102 case-D audit: warns where a for-loop iter var
bounded by `len(<one vector>)` indexes a DIFFERENT vector — `for i in 0..len(v) { w[i] }` types
non-null yet reads @C80-null on overrun; advisory, the type is unchanged) ·
`LOFT_DEV_SOFT_HALT` (**opt-in**: demote dev raises to log-and-continue so one run surfaces every fault).

## Diagnostic tiers — what `--deny-warnings` may fail on

Two tiers, and the difference is contractual rather than cosmetic:

| tier | renders | gates `--deny-warnings` | LSP severity |
|---|---|---|---|
| `Level::Warning` | `warning:` | **yes** | Warning (2) |
| `Level::Advice` | `advice:` | **never** | Hint (4) |

`--deny-warnings` (or `LOFT_DENY_WARNINGS=1`) is read by `--tests` / `loft test`, where a
warning no `@EXPECT_WARNING` claims fails the file, and by `--check`, where any warning fails
the check.  A plain run prints its warnings and runs.

**A warning count is a measure of the language, not only of the program.**  A large, correct
program built the plain way should meet almost none.  Big programs are how the gaps are found
(the self-hosted front end meets hundreds); there the findings its authors want are lost in the
rest, and filtering them is a band-aid.  The owed mechanisms and the measuring command: [WARNING_FIXES.md § When a correct
program drowns in warnings](WARNING_FIXES.md#when-a-correct-program-drowns-in-warnings--owed-mechanisms).

**The rule for choosing: a diagnostic gates if and only if ignoring it can produce a
wrong result** — or it is a **slow construct the libraries must not ship**. A lost write,
`len(text)` indexed as bytes, a nullable reaching a non-null slot — those gate. A
deprecation, a perf note, a preferred spelling — those advise.

The second clause is narrow on purpose.  A diagnostic gates for its COST only when all
three hold: the compiler cannot remove the cost; the message names a cure that takes it
to zero; and no published library can hold the shape when the diagnostic is introduced —
the shape was refused until then, or a revalidation of the libraries measures no hit.  The
third keeps the promise the split exists for: a new gate never fails a library over code
it did not touch.  `tail-call-not-jumped` is the case: each shape it reports was a compile
error before.  `avoidable-copy` does not qualify — its shapes were always legal — so it
advises.

**A third ground, by decision: the coding standard (@C199, @C201).**  A function past the
standard's bar that does not say why (`long-routine`), a marker that claims a length the
function does not have (`stale-long-mark`), a call whose result nothing reads
(`dropped-result`), a loop with no end of its own that does not say what ends it
(`loop-without-end`), and a marker over a loop that ends of its own (`stale-loop-mark`), gate.  Not for a wrong result: a marker is how code says where
it departs from the standard, and a departure nobody wrote down is what the standard exists to
report.  They reach only the code's author (§ Who a diagnostic is addressed to), so a program
is never warned about a library's routines, but a library's own CI is, once its declared `loft`
floor is the loft that states the standard: before that, its author could not write `#long`
without breaking every user of that floor, and a new gate does not fail a library over code it
did not touch (`formal/calls.md` (F-Long), (F-Unread)).

The split is not a convenience. With one tier the compatibility doctrine contradicted
itself: `revalidate-libs.yml` states that a new deprecation must not fail an
already-shipped library, while that library's own CI runs `LOFT_DENY_WARNINGS=1` and
fails on any warning. `not null` — a deliberate no-op kept parseable so unrepublished
libraries keep loading — therefore made those libraries unable to pass their own CI
without editing code they never touched.

**There is deliberately no `LOFT_DENY_ADVICE`.** The moment advice can gate, cosmetics
block a release and the split has bought nothing.

Writing tests against a tier:

- `Test::warning("…")` / `Test::advice("…")` in `tests/testing.rs` assert the tier, not
  just the text — that is what keeps the split from silently eroding.
- `@EXPECT_WARNING` in a `.loft` script matches **either** tier: it asks whether a
  diagnostic fired, not which tier it landed in.
- `loft test` prints both; only the Warning bucket reaches the deny gate.

### The complexity advice, and why it is counted at parse time

`LOFT_NO_COMPLEXITY` opts out of a nudge when a function's **cognitive** complexity
reaches `keys::COMPLEXITY_ADVICE_AT` (40).

Cognitive, not cyclomatic: a construct costs `1 + nesting`, so depth is what is expensive.
Eight sequential `if`s cost 8; three nested cost 6; a flat `match` costs 1 however many arms
it has. "Many branches" and "hard to follow" are different properties, and a lint that
confuses them fires on every wide dispatch and gets switched off.

**It is counted as the source is parsed, and that is not an implementation detail.** loft has
no AST between the parser and the Value IR, so any whole-program pass sees post-desugar code.
Measured on the IR: five `??` discharges with no author-written branch score 10, and one plain
`for x in v` scores 5 — a reading that charges people for using the null model and the loop
forms idiomatically. An IR version was built and measured before being discarded; the numbers
are in the commit that added `Parser::complexity`.

Two calibration facts worth keeping:

- The boundary is set from the corpus, not chosen: over 5,972 functions of real loft the
  distribution runs p50 1, p90 15, p95 27, p98 47. 40 speaks for ~3%.
- The score is charged on **pass 2 only** — the parser runs twice, and charging both doubles
  every score (eight flat `if`s read 16). The nesting counter still tracks on both passes, or
  pass-1 bodies are charged at a stale depth.

Also discarded on evidence, so it is not re-derived: a live-interval "cut point" signal (no
variable crosses a boundary ⇒ two independent halves). It fires on 45% of long functions and
flags a one-line vector add, because the absence of a spanning variable is a property of
sequential evaluation, not of separable logic.

### The interface nudges — parameters and default values

Two more advices sit beside the complexity one, deliberately SEPARATE from it and from each
other, because they measure different burdens with different fixes.

**`LOFT_NO_PARAM_COUNT`** — 8 or more REQUIRED parameters (`keys::PARAM_ADVICE_AT`).
Parameters with a default do not count (they cost a caller nothing) and neither do
compiler-injected hidden ones (`__retbuf`, work buffers). Folding this into the complexity
score was measured and rejected: `th_subdiv` takes 12 required parameters with a complexity
of **2** — trivial to read, hard to call — so at +1 per parameter it scores 14 and stays
silent, missing the very case that motivates the check. It would also make the complexity
message untrue, since most of such a score would not be control flow. 86% of real loft takes
4 or fewer; `>=8` is 2.1%.

**`LOFT_NO_DEFAULT_HINT`** — 2 or more TRAILING booleans, none defaulted
(`keys::BOOL_FLAG_ADVICE_AT`). This one advertises a feature rather than reporting a fault,
and the trigger is deliberately conservative: one trailing flag is idiomatic (1.0% of real
loft), 96.9% of functions have none at all, and `>=2` covers 2.1%. A nudge that fired on the
common shape would be suppressed, taking the feature it was advertising with it.

It goes quiet the moment it is taken — a function whose trailing booleans already have
defaults does not fire. That property is what separates a nudge from nagging, and it is
asserted rather than assumed.

The message states that adoption is free under the compatibility promise, because that is the
part people do not know: giving an existing parameter a default is **additive**, so every call
that passes it today keeps working unchanged and new calls may omit it.

## See also

- [COPY_DIAGNOSTICS.md](COPY_DIAGNOSTICS.md) — the copy-vs-borrow model behind `avoidable-copy`.
- [plans/131-suggestions/](plans/131-suggestions/README.md) — @PLN131's closure record:
  what was decided, and what the build learned that the design had not.
- `@F110` — the user-facing capability in the feature catalogue.
- `@F106` — copy and move semantics, the feature the copy fixes open onto.
