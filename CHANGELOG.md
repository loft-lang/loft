---
render_with_liquid: false
---
# What's new in loft

A short, friendly log of what has changed in each release.  Read top-to-bottom
for a tour of how the language has grown.

Looking for the deep technical history (opcode renames, slot allocator
invariants, internal phase numbers)?  See
[doc/claude/CHANGELOG_TECHNICAL.md](doc/claude/CHANGELOG_TECHNICAL.md).

---

## 2027-01

### May need a change in your setup

**Two packages that name one library by two different paths are refused.**  Both got the copy that was read first,
so one of them called a library it did not declare, and nothing said so.  Give both the same path, or choose the copy
with `--lib`.  In 2026.12.0 the interpreter gave each package its own copy and `--native` did not (loft#3754).

**`:j` writes an enum value without fields as an object.**  `"{kind:j}"` wrote the bare name `Dot`, which is no JSON, where
the same value inside a list was `{"Dot":{}}`.  It is `{"Dot":{}}` in both places now.  A program that reads the bare
name back writes `{kind}` instead (loft#3780).

**A package's dependencies are its own.**  A library that one package declares with a `path` was found for every other
file of the program too, also before the copy in a `LOFT_LIB` directory, and which one depended on the order of the
`use` lines.  A file that is no longer given such a library says so, and names the `loft.toml` to declare it in
(loft#3751).

**The text list of packages is gone.**  `~/.loft/registry.txt` and the setting `LOFT_REGISTRY`,
which named another such file, are no longer read, and a `LOFT_REGISTRY_URL` that names a `.txt`
file is refused.  The list had no hashes and no signatures, and the registry stopped serving it.
For a registry of your own, let `LOFT_REGISTRY_URL` name its `index.json`; delete the old file.

**`loft self-update` refuses a word it does not know.**  `--dryrun` for `--dry-run` replaced the
installation, and so did `--help`; the first is an error now and the second prints the usage, and
neither changes anything (loft#3353).

**`loft self-update` on a daily build installs the newest daily build.**  It compared a daily build with the releases
alone and said it was the newest release.  A release still moves to releases only.  `loft self-update VERSION` installs
exactly that release or daily build, also an older one; a daily build is checked against the checksum on its page, not
against the signed index (loft#3663).

### May need a change in your code

**A field that `is` binds behind `or` or `??` is refused.**  `if ok or a is Val { v } { … v … }` ran the body where `a` was
no `Val` too, and read `v` out of another variant; so did `if o ?? a is Val { v }`, and `if ok and a is not Val { v } { … }
else { … v … }`.  Nest the tests, or use a `match` (#3768).

**The body of a `par` loop in a closure may not write what the workers read.**  A loop in a function was refused and
the same loop in a closure ran, where no worker saw the write.  It is refused now with the same message, also where the
body calls a captured closure that writes the value.  In a function three ways to write were missed and are refused
too: by the variable of a loop (`for e in bag.l { e.hp += 1; }`), by a name that a `match` binds, and by the element of
the loop where a worker is handed the whole list.  Take a copy before the loop, as the message says (#3335).

**A record that refers into another record the function made is refused where only one of them is returned.**  In
`a = made(1); b = Bag { doc: a.doc }; if c { return a; } b` the `doc` of `a` ends with `a`, and the caller read `null`
from `b.doc`, in silence.  Give `b` a document of its own, `Bag { doc: Doc { n: a.doc.n } }` (loft#3687).

**A closure in a struct's field cannot share a struct that is replaced on some paths only.**  In a loop with
`if a { h.f = fn() { p.n } }`, then `p.n += 1`, then `if b { p = P { … } }`, only the run knows whether the closure or `p` holds
a struct last.  The program is refused now and the message names `h.f` and `p`.  Copy the struct first, `own = p`, and use
`own` in the closure; it then keeps the value of that moment, where it followed the later `p.n += 1` before.  A struct that
nothing writes after the closure is made needs no change.  2026.12.0 ran such a program (loft#3736).

**A sandboxed script reads a field that holds a function only where you marked it.**  Which function `b.act` is, is known
as the program runs, so its effects cannot be judged.  Mark the field (`act: fn(integer) ui#read`) and grant the mark, or
hand the function to the script as a parameter.

**A granted mark of a library is taken from the host and from the registry.**  For a library from a `--lib` directory, a
`path` in `loft.toml` or the program's `lib/` folder, a sandboxed call of a marked function is admitted when what the
function does is within the profile too.  The refusal names what it does and the grant that is missing; `allow_libs`
takes the whole library as before.

**A `[sandbox]` policy judges native functions, generic fields and stored references by the same rights.**  A function the
policy names that is bound with `#native` or `#c` needs `native_ffi`.  A mark on a field of a generic type holds in every
instance, and a pattern that names a field reads it.  What a `reference<T>` leads to is the host's, also where the script
made the record that holds the reference; a record put into a built one is read as what was put in.

**A member is not copied into a field that keeps a record of its own, and a name given to such a field is spent.**  This is about
a type with an `operator drop` and no `operator copy`: in a recursive field (`t.left`), and in a `D?` field of a program that holds
a `reference<D>` anywhere.  `h.own = o.own`, `h.own = t.0` and `h.own = v[0]` are refused there, as they are for every other
field, and so is a read of `x` after `h.own = x`.  Those programs ran the `drop` of one value twice.  Build a new value, read the
value through the field, or give the name a new value (#3779).

**A `reference<T>` to a name that holds a copy names that copy.**  `q = h.c` is a copy, yet `r = R { r: &q }` stored a reference to
`h.c`, so a write through `r.r` changed `h.c` too.  The reference names `q`'s own record now, and the copy goes along with the holder
that a function answers.  Where it cannot go along the program is refused, as it is for a record the function makes: in a list the
function answers or adds to, in a tuple, and for two holders of one copy.  To name the place itself, write `q = &h.c` (#3722, #3731).

**A reference taken over from a parameter's field no longer names a freed record.**  `rt.r = &p; s.r = rt.r` with `rt` and `s`
parameters left `s.r` on `p`'s record, which ends with the function.  A second field of `rt` names the record where it goes; another
holder is refused, also by way of a function, a list or the answer (#3722).

**A copy answers as itself in a function it is handed to.**  `q = h.c; same(q, h.c)` with `fn same(a: C, b: C) -> boolean { &a == &b }`
said the copy was its place (#3706).

**A loop that makes a value with references again stays fast.**  With `reference` fields between the records of `g`, each pass of
`for i in 0..n { g = G { … }; fill(g); }` was slower than the one before, and so was a pass that empties such a list with `ns = []` (#3752).
**A reference stored in a loop names the record of its own pass.**  `for i in 0..3 { p = mk(i); h.r = &p; }` with `h` a parameter left
the first pass's record in `h.r`, and with a choice of two calls a freed one (#3740).

**A `??` or a null test that an earlier `?` makes useless warns.**  `v[i]?.n ?? 7` gives 0 for a missing element, not 7:
the `?` gives an empty record, and nothing is absent after it.  The same holds for `v[i]?.n == null` and
`v[i]?.n ?? return`.  They are told now (`absence-lost`).  Leave the `?` out: the plain `.` carries the absence, so
`v[i].n ?? 7` gives 7.  No answer changes (#3678).

**A write into a text or a tuple parameter that nothing reads warns.**  `fn log(out: text, line: text) { out += line; }`
changes nothing for its caller: the parameter is the argument's value.  It is told now (`lost-write`), as for a value struct;
so is `t.0 = 9` for a tuple.  Declare the parameter `&text` or `&(…)`, or answer the new value.  No answer changes (#3677).

**A whole division that becomes a float warns.**  `half: float = 7 / 2` gives 3: the fraction is gone before the
number is a float.  Such a `/` is now told (`fraction-lost`), also as an argument, a field, a return value or beside a
float.  Write `7 as float / 2` to keep the fraction, or `(7 / 2) as float` where the whole number is meant.  No answer
changes (#3676).

**A calculation with a type variable is refused in `field op= x` too.**  `fn f<T>(q: Bag<T>, x: T) { q.n += x; }` was
accepted, and `q.n = q.n + x` was refused, because `T` may be a type without a `+`.  Both are refused now.  Write the
bound that has the operator, `<T: Addable>`, or take the type itself: `x: integer` (loft#3664).

**A Windows device name is refused in each spelling Windows takes it in.**  `prn.x` was refused as a file name on every
platform, but `prn .x`, with a space before the dot, and `com¹.txt`, with a raised digit, were written.  Choose another name (loft#3574).

**A second name for a record inside a function's answer is refused where it is read after that answer ended.**  With a `reference<T>` that
a function's answer holds into itself, this compiled and printed `35`, the newer record, or read a released one:

```loft
c = pick(2);          // pick(i) answers a Bag whose `h.doc` names a record of its own
b = c;
c = pick(1);          // ends the record that `b.h.doc` names
println("{b.h.doc.n}");
```

It is refused now, with the reason and the way out: give the second answer a name of its own (`d = pick(1)`), or give the
field the record type itself, so that it holds its own copy.  Where nothing reads through `b` after `c` got its next value,
the program stays accepted, and so it does where the reference is written anew first (`b.h.doc = &c.h.doc`).  In a loop, an answer copied into an element or added to a list (`o[0] = f(i)`, `o += [f(i)]`)
is refused for a function value too, as it was for a function called by its name; one copied into a field (`o.b = f(i)`)
is accepted for both where it is read in the same pass only (loft#3603).

**The name a `match` gives its whole subject may be null, as the subject may.**  Over an `integer?`, `match n { 1 => 5,
x => x }` was typed `integer` and answered null without a word, and `x if x < 10` took a missing value as a small one.
The name is an `integer?` now until an arm took the null, so you get the warnings that `n` itself gives; for a narrow
type such as `u8` the store is refused, as it is for `n`.  Put a `null =>` arm before it, or `x if x == null =>`.  `x if
!x =>` is accepted too (loft#3667).

**In a list pattern, `..` right before a value is a range now.**  `[..3]` was read as "anything, then a 3", with the comma
left out; it is one element below 3 now.  Write the comma for the old meaning: `[.., 3]`.  `[..rest]` and `[.., x]` stay
as they are (loft#3666).

**A number is not taken where a `character` belongs, nor the other way round.**  `f(65)` for a `character` parameter
answered with `A`, `f(-5)` with no character at all, and `"a1b2".split(1)` split nowhere, all without a word.  An argument,
a field, an element, a key, an index, a default and an answer refuse it now, as a declared name did, and the message
writes the cast: `65 as character`, `c as integer`.  `'a' + 1` and `c < 128` stay as they are (loft#3673).

**An index that removes an element is worked out once in a compound write.**  `counts[if queue.remove(0) { 1 } else
{ 0 }] += 1` took two elements out of `queue`, without a word (loft#3685).

**A statement that does nothing is told.**  `x == 2;` beside `x = 2;`, `p.a;`, `a + b;` and a comprehension nobody
keeps were taken without a word.  Each has a `dropped-result` warning now, and where a write was probably meant the
message gives it: `x = 2`, `x += 1`.  A statement with a call in it stays as it was.  A write to a constant says that
it is a constant, where it said "Not implemented operation = for type integer" (loft#3671).

**A value compared with itself, or assigned to itself, is told.**  `p.y == p.y` beside `p.y == q.y` was taken without a
word, and answers the same whatever `p.y` holds: a null equals a null, and a NaN is one.  It has a `self-compare` warning
now, which names `p.y != null` as the way to ask whether a value is there; `p.x = p.x;` has a `self-assign` warning.  A
side with a call in it stays quiet, and so does an order the type gives itself (loft#3675).

**A record literal gives each field once.**  `P { a: 1, a: 2 }` kept the last value, and a list field given twice held
both lists joined, without a word.  The second one is refused now, also in an update (`P { a: 1, a: 2, ..p }`).  A JSON
text with a key twice is read as before: its last value counts (loft#3674).

**Your own name wins over the one `use lib::*` brings in.**  A function, a type or a constant that a file declares hides
the library's of that name in that file, and an advice says so; it was refused, or accepted when the files happened to be
read in another order.  Write `lib::name` for the library's.  An own function with exactly the parameters of one of the
library's overloads hides that whole name.  A name you import by itself, `use lib::(name)`, is still not declared again
(loft#3637).

**A name that still exists is not declared again.**  `total: integer = 9` in a block, with a `total` around it, read as a
new variable and changed the outer one; with another type it changed that variable's type, so a `u8` could hold 900
without a word.  It is refused now: *"`total` is declared already and still exists here"*.  Write `total = 9` to change
the variable that is there, or give the new one a name of its own.  After the block that declared it a name is free
again, and two arms of an `if` or a `match` may each declare it (loft#3668).

**`&` and `const` end with the block of their name.**  After `{ l = &r.v; … }` a later `l = r.v` copies the list; it
stayed the link, and what was added to the copy landed in `r`.  A name that was `const` in an ended block may be bound
again; it was refused (loft#3693, loft#3694).

**A function of yours may have the name of one the standard library keeps for itself.**  The name is not in your
program, so it is free, but several places read the library's function there: a list literal or a lambda given to yours
was refused, two functions of that name were, and a generic `null_first_less` was the library's, in silence.  Your own
`map(1, more: "k")` with an argument by name was taken for the list's `map` (loft#3689).

**Only a value whose type has a `?` is a test by itself.**  `if n`, `!n`, `while len(v)` and a number, text, list or record
stored where a `boolean` is declared asked whether the value was *there*, not what it held, so `if n` was true for `0`.
With a `?` in its type (`n: integer?`) a value still answers that question.  Any other is refused, and the message writes
the test out: *"`if` needs a `boolean`, and this is a value of type `integer`, … write the test: `n != 0`"*.  Write
`n != 0`, `s != ""`, `len(v) > 0`, `r != null`, or `.ok()` for the answer of a file operation.  The two hints that
warned of such a test, `constant-condition` and `redundant-null-negation`, are gone with it (loft#3225).

**The name of a type is not a value.**  `x = Point`, `area(Shape)` and `return Color` compiled, and the name stood for
`null`, so a forgotten `{ … }` or variant showed only much later.  All are refused now: *"`Point` is a type, not a
value — `Point { … }` makes one"*.  Write the value that was meant, or `null` (loft#3456).

**A list of an enum that keeps a closure with captures is refused.**  With `enum V { A { n: integer, h: fn(integer) ->
integer }, B }`, `l = [A { n: 1, h: |x| { x + k } }]` compiled.  Such a list was right where the closure captured one
number.  With a captured text or list, with two such closures, or with an element taken from a variable it gave wrong
answers or stopped the program.  All of it is refused now, for a list, a hash, a `sorted` and an `index`, also of a struct
that holds the enum, as it was for a struct with such a closure: *"a collection cannot hold `A`: its field `h` stores a
closure with captures"*.  Keep the value in a variable and pass it on, or put the captured value in a field and give it
to the function: `A { n: k, h: |x, n| { x + n } }` with `h: fn(integer, integer) -> integer`.  A function without
captures is accepted as before, as long as no closure with captures is stored in that field (loft#3523).

**A list of values with a drop hook is not copied into a field.**  `b = Pool { open: a.open }` and
`b.open += a.open` compiled, and each element was released twice; both are refused now, as `d = a.open`
was.  Build new values, `Pool { open: [for h in a.open { Handle { id: h.id } }] }`, or read the list
where it is (loft#3507).

**A value written to a member of a tuple must have the member's type.**  `t = (1, 2); t.0 = 2.5` was
accepted and stored the bits of the fraction, and `t.0 = ["x"]` put texts in a list of numbers.  Both are
refused now, as they are for a field: *"expected integer, got float on assignment"*.  Convert the value first.
A whole number given to a `float` member is converted; it read `0` before (loft#3502).

**A write behind a call that answers a link reaches its element when the key or the value moves the list.**  With
`fn pick(e: E, i: integer) -> &D { e.hits += 1; e.ds[i]! }` and a `grow` that adds to `e.ds`, the writes
`pick(e, 0).l[grow(e, 0)] = 9` and `pick(e, 0).h[4] = R { a: 4, l: grow(e, 9) }` compiled and were lost.  `pick` runs first and
once, and the write lands in the element it answered, also where the right side inserts in front of it, removes one
before it or reverses the list.  A `pick` whose answers name different places (`if a { e.ds[0]! } else { e.ds[1]! }`)
has no such place to follow: a key that moves the list is refused there, and `k = grow(e, 1);` goes first.  A
removal by key, a link to the place, `r = &pick(e, 0).c[grow(e, 1)]!`, and a write into a list that shares its
records with a hash, an index or a sorted go the same way.  A read,
`pick(e, 0).h[grow(e, 1)]`, answers from the record `pick` found.  Beside a `sort` a write lands in the element that
stands there afterwards: take the value first, `v = f(e);`.

**`coll[key] = record` is refused on a hash that shares its records with a list, by every path.**
`shop.by_id[7] = item` was refused already; `town.shops[0]!.by_id[7] = item`, and a write through a link, were accepted
and left the list without the record.  Write `by_id += [item]`, which files it in both (loft#3467).

**A `reference<T>` that a function hands back is checked by every road.** `keep = made(d).h`, with `d` made in
the loop and `keep` outside it, was refused only where `made` wrote its record literal straight in place.
Through a call, a local, an `if`, an optional field or answer, a tuple or a function value it compiled, as did a
copy of an enum value, `keep = h`, and `keep` read whatever record came after `d`. So did a function that put a
record of its own in a tuple or an optional field and answered that. Both are refused now: *"the `doc` field
inside `keep` would outlive the record it names"*. Make the record beside its holder, outside the loop, or give
the field the record type itself, `doc: Doc`, which holds a copy. A call through a variable that may hold any
function is judged by what such a function could keep; call the function by its name where that is too strict
(loft#3491).

**A copy of a part of what a function hands back is checked too.** Where the answer itself holds the record its
`reference<T>` names, as `Bag { h: Held { doc: Doc { n: 1 } } }` does, `keep = made(i).h` in a loop kept a
reference into a value that the next pass replaced, and `keep.doc` read another record or none. The same went for
`first = b.h` with `b` given another value afterwards, and for a function that puts another function's answer in a
record of its own. These are refused now. Keep the whole answer (`b = made(i)`), or give the field the record type
itself, `doc: Doc`. A loop that keeps a whole answer of an earlier pass, which read a wrong record as well, now
reads the right one (loft#3498).

**Every `match` needs an arm for every value, or a catch-all.**  An enum's always did; now a number, a
character, a text, a boolean and a tuple do too.  Before, a value that no arm named made the match answer
`null`, with only advice.  `match n { 1 => 10, 2 => 20 }` is refused: *"match on integer is not exhaustive —
missing: any value the arms do not name"*, and a boolean or a tuple names what is missing: `missing: (Green,
false)`.  Add the arm, or say that you mean nothing there: `_ => null` where the answer may be absent, `_ => {}`
in a statement.  A `match` over a plain struct still answers `null`, with advice (loft#3385).

**A designated function's write through a link is judged as a write to what the link names.**  Under a `[sandbox]`
policy, `n = 9` for a parameter `n: &integer`, `r = &e.hp; r = 9`, `(e.hp, m) = (9, 2)` and `x#remove` in a loop over
a parameter's list need what `e.hp = 9` needs, and are refused at load without it.  What the function built or copied
itself it writes freely, also what it answers.  A grant for a field holds for a write of the field itself, not for one
through a link to it.

**A function field needs a function.**  `Button { label: "Save" }` for a record with `click: fn() -> text` is an
error now, and so are `text as Button` and `Button.parse(…)`: nothing said which function an absent field holds,
and calling it stopped the interpreter.  Name one in the literal, or give the field a default,
`click: fn() -> text = nothing` (loft#3334).

**A function in a text is its name.**  A record with a function field is written with the name of the function,
`"click":"save"` or `"click":"buttons::save"`, and read back from it; it was a number, which meant
another function as soon as the program changed.  A number in a text is no function: the field takes its default,
and `#errors` says so.  A closure or a lambda has no name and its field is left out.  A store file holds the
names too, so a program that has changed finds the same functions again (loft#3294).

**A write through a link that may name lists of two structs is refused.**  After
`l = &a.items; if c { l = &b.items; }`, with `a` and `b` of different structs and one of the lists beside a
hash of the same records, `l += [r]` reached the hash of the wrong struct or of none.  Write inside the
block that binds `l`, or give each list a link of its own.  Two lists of one struct, and reading through
such a link, stay as they were (loft#3453).

**A list that shares its records with a hash is not handed to a function held in a variable.**  With
`struct S { es: vector<E>, by: hash<E[k]> }`, `f = add; f(s.es, 2)` added the record to the list and left the hash
without it.  Which function `f` holds is not known at the call, so it is refused where the parameter is a `&` one:
call the function by its name, which fills both now, or hand over the struct.  A function that writes
`h[key] = record` is refused `s.by` for the same reason `s.by[key] = record` is, and a link that may name
lists of two records is not handed on (loft#3466).

**A JSON number is written back as the number it was.**  `12345678901234567890` in a `JsonValue` came back as
`12345678901234567000`, `1e400` as `null`, and `-9223372036854775808` was null.  Such a number now keeps the
digits of the document, and `to_json` and `{v:j}` write them.  `as_number()` still answers the nearest `float`;
`as_long()` answers null when no `integer` holds the number, where it answered the largest one.
`{v}`, which shows the variant and its fields, shows one field more, `digits` (loft#3359).

**A `const` list is not sorted, reversed or spliced.**  `sort`, `reverse`, `insert` and `remove` on a list that
came in as `const` changed the caller's list without a word; they are refused now, as `clear` is.  Work on a
copy, `c = v; c.sort();`, or take the list without `const` (loft#3432).

**A function under a `[sandbox]` policy does not sort, reverse or splice a list it was given.**  `sort`,
`sort_by`, `reverse`, `insert`, `remove` and `clear` on a parameter, on a field of one or through a link to one
are refused at load, as `v += [9]` is.  Work on a copy, `c = v; c.sort();`, or let the policy grant `update` on the field that
holds the list; an `append` right does not open them.

**A variable, a list, a field and an answer are of the enum, never of one variant.**  `x: Dot = …`,
`vector<Dot>`, `-> Dot`, `d: Dot` in a struct, a constant and a tuple's member are refused for a variant `Dot`
of `Shape`: write `Shape`.  A parameter still takes one variant, and after `x = Dot { … }` both `x.r` and
`only(x)` work without a check, as before.  `hash<Dot[id]>`, `sorted` and `index` are refused too; put the key
beside the value, `struct Row { id: integer, value: Shape }` with `hash<Row[id]>`.  A value of a plain enum
used as a type (`c: Red`) was accepted in a field or a variable and is refused there as well.
A list that a loop, `map` or a generic function builds is now a `vector<Shape>`, as one written out already
was, so it joins and takes any shape.  Reading a field of one variant in a walk over it gives the warning a
written-out list gives.  In such a loop a body that answered `null` for one step stored a `Dot` with empty
fields, silently; the list holds the `null` now (loft#3383).

**A built page carries only the files the program names.**  A page (`--html`), an Android app and an ESP
app took `loft.toml` along with every program, and the program's source when it logged a line or held an
`assert`; a file that `loft.toml` names could follow.  They now go in only when the program names them itself,
as in `file("loft.toml")`.  A page that read such a file without naming it no longer has it: name it, or
list it with `--assets`.  What the `[android]` table signs an app with is never packed, and `--assets` or an
`[[embed]]` that names it is refused.  A file with a letter such as `é` in its name is now packed too.

**A closure does not give a captured function name another function.**  After `g = nine;`, the closure in
`h = fn() { g = eight; };` changed only its own copy: `g()` still called `nine` and nothing said so.  It is refused
now.  Let the closure answer the function and write it outside, `g = h();`, or keep the function in a field of a
struct.  A parameter cannot be written outside either: give the answer a new name, `g2 = h();` (#3279).

**A function answers a closure it was given, or one it makes, and not one on some calls and the other on the rest.**
`fn pick(c: boolean, f: fn() -> integer) -> fn() -> integer { if c { f } else { made(9) } }` is refused: its caller
could not tell which closure to release, so one stayed in memory or was released twice.  Answer a closure that
calls the given one, `if c { fn() -> integer { f() } } else { made(9) }`.  For the same reason a function that always
hands back the closure it was given (`fn back(f: …) -> … { f }`) can be called by its name but not used as a value,
and a closure cannot answer a closure it captured or was given (#3031, #3032).

**A closure that another closure captured is no arm of a choice.**  With `outer = fn() { s1() + 100 };`, the line
`s2 = if p { nine } else { s1 };` is refused, and so are a `match` and `if p { s2 = s1; }`.  Handed out of the
function, that closure read released memory.  A choice that stayed in the function was right, and is refused with the
rest.  Make the choice inside a closure, `s2 = fn() { if p { nine() } else { s1() } };`, or give each its own
`return` (#3274).

**A struct or closure does not keep a closure that ends before it.**  In `if c { f = made(5); o = held(f); }`, where
`held` puts a closure that calls `f` in the struct it answers and `o` is from outside the block, `f` is released at
the block's end and `o.h()` read released memory.  The call is refused now.  Bind `f` first beside `o`, ahead of the
block; a function that answers such a struct takes the closure as a parameter.  A program that never took the bad
path was right, and is refused with the rest (#3402).

**A call that may give a name another closure is refused.**  `fn cput(l: &fn() -> integer, f: fn() -> integer, c: boolean)
{ if c { l = f; } }` left the closure with one owner or two after `cput(a, f, c)`, and it was released twice.  Write the
choice at the call, `if c { a = f; }`, or let the function answer the closure (#3402).

**A link of a chain of closures is not made again while a loop keeps the chain.**  After `b = wrap(f); a = wrap(b);` in a
loop, with `a` from outside it, `if i == 1 { b = made(9); }` is refused: give the new closure a name of its own.
Making the chain in an inner loop, over a closure of the outer one, is refused too: make `b` once, ahead of
the inner loop.  Some of these programs were right; no text tells them from those that read released memory (#3401).

**All items of a list decide its type.**  `[S { n: 1 }, null]` was a `vector<S>` because of its first item:
the `null` was stored as a record full of zeros, with a warning.  It is a `vector<S?>` now, as
`[find(k), S { n: 1 }]` is, and the `null` reads back as absent.  The same holds for every kind of item
and for a call that may answer nothing.  Where the list goes on to a place that takes no absent item,
write the type (`v: vector<S> = [ … ]`) or leave the absent items out (loft#3357).

**A value with a `drop` cannot be kept past a loop's pass by two closures.**  The hook has to wait for
the last closure that reads the value, and which one that is differs from run to run.  The closures read
a value that was already released, and for a list of such values the hooks ran twice, or never.  It is an
error now: read what the closures need into a variable of the loop first (`s = x.n;`), or make them
after the loop (loft#3002, loft#3325).

**Two structs cannot keep closures of one loop pass that share a value one of them writes.**  In
`h = H { f: fn(q) { x.b = q; x.a } }; j = H { f: fn(q) { q + x.b } };`, with `x` made in the loop and `h` and
`j` before it, a store was left behind in each pass.  It is an error now.  Give one of them a value of its own
(`y = Q { a: x.a, b: x.b };`), or make `x` before the loop when the two are meant to share it.  Closures that
only read `x`, and sharing outside a loop, are as they were (loft#3002).

**Two names cannot keep closures of one loop pass that share a value written later.**  In
`f = fn(q) { a.n += 1; a.n + q }; g = fn(q) { a.n + q }; if i == 0 { u = g; } s = f;`, with `a` made in the loop
and `u` and `s` before it, `u` answered with the `a` of a later pass.  It is an error now, and so is a closure
that the function returns over a value from before the loop which another closure of the pass writes.  Give each
a value of its own.  Closures that only read the value are right now (loft#3364, loft#3371).

**A closure over a plain bind of a parameter's part keeps its own copy.**  In
`fn view(o: Holds) -> fn() -> integer { q = o.i; fn() -> integer { q.a } }` the closure still saw what the
caller wrote into `o.i` afterwards, where every other plain bind is a copy.  To go on reading the caller's
value, bind a link, `q = &o.i;`, or read it through the parameter, `fn() -> integer { o.i.a }` (#3016).

**A write follows its element when the right side moves the list.**  In `v[1].n = f(v)`, with `f` inserting a record
in front, the write landed in the record that stood at position 1 afterwards; it goes to the record that
stood there when the line began.  `v[1] = f(v)`, `v[1].n += f(v)` and `v[1].l.insert(0, f(v))` go the same way,
for a removal, a reverse, an insert and a sort, in the line itself or in the functions it calls.  It does not
matter how the function got the list: a parameter, a local a call filled, the name of a `for`, a link.  Where the right side
removes that very record the write goes nowhere, and a warning says so where the line itself names it.  This changes
an answer: with `fn k(v: vector<D>) -> D { v.remove(1); D { n: 9 } }` and three records 1, 2 and 3, `v[1] = k(v)` leaves
1 and 3, where it left 1 and 9.  A program that meant the position takes the value first: `x = k(v); v[1] = x;` (loft#3555).
Beside a sort, `v[0].n = f(v)` with `f` sorting `v`, the element's new position is counted before the sort, so an
`operator compare` runs more often there.
A function that is handed a function and calls it, `v[1].n = g(v, one)`, is followed where the call names that function.
Not covered: a literal of plain values written over a whole element (`v[1] = D { n: f(v) }`), a function value the
program does not name there (`g` inside `g(v, one)` itself), and a closure that captured
the list and is handed on.  There the write still lands in the record that stands at position 1 afterwards.  Take the value first.

**A function that calls itself in a write to an element compiles again.**  With `fn wr(e: E, k: integer) -> integer`
that inserts into `e.ds` where `k` is 0 and else runs `e.ds[k - 1]!.n = wr(e, k - 1)`, the compiler did not end, also where
the function reaches itself through others, in other files too.  The write follows its element at the outermost such
level.  At the levels below it the write still lands in the record that stands at the old position afterwards: take
the value first, `x = wr(e, k - 1)`, and find the record again (loft#3726).

**A `for` over a list follows an insert made by a function it calls.**  In `for d in e.ds { f(e); d.n = 9; }`,
with `f` inserting a record in front, `d` became a copy and the write was lost, with a message.  `d` and
`d#index` now follow their element, as they do beside an insert in the body itself, whatever the function was
handed: the list, the record that holds it, or a function value.  A function that removes one element through
the record is followed too; one that sorts, reverses, or both inserts and removes is not, nor is one that calls a
closure that captured the list: `d` is a copy after it.  A program that
relied on `d` being a copy says so with a name: `c = d; f(e); c.n = 9;`.

**A record written into a place finds the place before it makes the value.**  In `v[i] = made()`, with
`made` changing `i`, the record went to the place `i` named after the call.  It now goes to the place `i`
named before it, as a number or a text already did.  To use the changed index, make the value first:
`r = made(); v[i] = r;`.

**`a + b` over two lists asks for one element type.**  `vector<integer> + vector<float>` was accepted, and
the floats came out as numbers like 4609434218613702656; records of two types, and `vector<S?>` with
`vector<S>`, went the same way.  It is refused now, as `a += b` was.  So is a list whose elements may be `null`
joined onto one whose elements may not (`vector<integer> + vector<integer?>`), which did run and left a `null`
in the first list's type.  Append one by one, with the conversion or the default you mean:
`for x in b { a += [x ?? 0]; }`.  A literal on the right takes the left list's type wherever it stands:
`"{f + [7]}"` over floats printed garbage and prints `7` (#3296).

**A text or a record beside an `i32` in the arms of an `if` or a `match` is an error.**  It was one
beside an `integer`; beside a number of a named width its address was the answer (loft#3290).

**A call that walks a list and replaces what holds it is refused, whichever way the callee writes.**  `walk(b.d.xs, b)`
was refused only where `walk` wrote `b.d = …` itself.  It is now refused too where `walk` writes through a link
(`l = &b.d; l = D { … };`, `l.xs = […]`), hands the place on (`put(b.d)` or `put(l)` with `fn put(p: &D)`), or
writes through an unwrap (`b.ds[0]!.xs = […]`): those calls answered null, or never ended.  Hand over a copy of the
list: `copy = [for y in b.d.xs { y }]; walk(copy, b)`.  Adding to the list, writing a field or an element, and
binding a link are allowed as before.  In one function, a loop over `b.d.xs` whose body writes in one of these ways
now finishes the list it started with (#3323).

**The body of a `par` loop writes nothing its workers read, through a closure either.**  A body that
changed the list it loops over, or a value handed to the worker, was refused.  One that called a closure
doing the same was not, and no worker saw the change.  It is refused now, also where the closure is a
field, or is handed to a function the body calls.  Change a copy, or make the change after the loop (#3131).
**A calculated default is calculated when a text is read too.**  With `struct Box { w: integer, h: integer = 5,
area: integer = $.w * $.h }`, `Box.parse(...)` of `{"w":3}` gave `area` 0 and said nothing; a literal and a loaded
store gave 15.  Every read of a text or a `JsonValue` gives 15 now, in lists and keyed collections too, and a value
the text writes itself still wins.  Where your code relied on the zero, write the value into the text or make the
field nullable (#3294).

**An `operator drop` runs earlier for a value reached through a `??`.**  In `if c { w = (may(k) ?? mk(7)).r; … }` the
value that `w` is a field of ran its hook when the function ended.  It now runs at the block's `}`, where `w`
ends, and for `for x in (may(k) ?? mk(7)).l { … }` once the walk is done.  Each hook still runs once.  To keep
the value longer, give it a name outside the block: `t = may(k) ?? mk(7);` (#3276).

**An `operator drop` runs earlier for a call's answer that no name holds.**  In `if c { r = shelf(1).v[0]!; … }`
nothing names the shelf itself, and its hooks ran when the function ended.  They now run at the block's `}`,
in a loop at the end of each pass, and for `for x in shelf(1).v[0]!.l { … }` once the walk is done.  Each hook
still runs once.  To keep the answer longer, give it a name outside the block: `s = shelf(1);` (#3288).
**A closure does not give a captured link to a function another function.**  With
`fn replace(link: &fn() -> integer)`, `h = fn() { link = eight; };` changed only the closure's own
copy: the caller kept its function and nothing said so.  It is refused now, as for a link to a number.
Let the closure answer the function and write it outside, `link = choose();`, or write it in a named
function that takes the link (#3273).

**A file is not made beside one that differs only in case, under `#cwd` too.**  With `Kept.txt` in the
working directory, writing `kept.TXT` made a second file on Linux, and would have written over the
first on Windows.  It answers `FileResult.Other` and says which name is there, as it already did for
a name with a directory in front.  Use the name as it is spelled.

**`place! += e` stops the program where the place is absent.**  Reading `r.n!` always did; a compound
assignment through it went on from the type's default, so `r.n! += 1` on an absent `n` gave 1.  It halts
with "r.n is null" now, for a number, a text, an element, a collection and a record, and `n! += 1` on a
local, which was refused, means the same.  Write `r.n? += 1` to start from the default (#3236).

**A number in a JSON text that the field's `limit` excludes does not fit.**  With
`p: integer limit(0, 100)`, the text `{"p": 200}` gave a record that held 200, a value the program
itself cannot store there.  The field now takes its default, and `#errors` names it, as a number too
big for an `i16` always did.  The same holds for the elements of a list.  Widen the `limit` where such
numbers are right.

**An arm of a `parallel { }` block writes nothing from outside the block, by whatever name.**  Assigning an
outer variable in an arm was refused already; changing it through a loop over it, an element, a link, a
function or a closure was not.  Such a change stopped the interpreter, and a compiled program kept it or
lost it by chance.  It is refused now, and so are a `return` in an arm and a `break` or `continue` of a
loop around the block, which ended the arm alone on the interpreter and did not compile.  Change a copy
made in the arm, or make the change before or after the block.

**A fraction in a JSON text does not fit a whole-number field.**  With `n: integer`, the text `{"n": 2.7}`
gave 2 and said nothing, and `99999999999999999999` gave 9223372036854775807.  The field takes its default
now, `#errors` names it, and `text as T?` answers null.  A number within 0.000001 of a whole number still is
that number, so `28.999999999999996` reads as 29, and `2.0` and `2e0` as 2.  The same holds for a
`character` given by its number and for `T.parse` of a `JsonValue`; `as_long()` cuts a fraction off as before.
Declare the field `float` where fractions are right (#3227).

**An element that a text gives no fitting value is no longer null.**  Read as a `vector<integer>`, the
text `[1, null, "x"]` gave `[1,null,null]`, though the elements of that type are never null.  It gives
`[1,0,0]` now, as a field declared `integer` does: a value that does not fit leaves the default and is
named in `#errors` with its place, `[2]`, and a written `null` leaves the default.  This holds for every
type of element; for an enum it is the first variant, and a name the enum does not have is named in
`#errors` too, where it was passed over.  To find such elements by `v[i] == null`, as before, write
`vector<integer?>` (#3238).

**A `character` field keeps its declared default when a text is read.**  With `c: character = 'z'`, a
text that leaves `c` out gave null; it gives `z` now, as a field of every other type did (#3244).

**A package's sandbox policy judges its programs wherever they lie.**  `[sandbox]` in a `loft.toml` held
for a program beside that file only: one in `src/`, where a package keeps its own, ran unjudged, though
`loft test` did judge it.  A run, a build, `loft check`, `loft sandbox-check` and `loft debug` now take the
policy of the nearest `loft.toml` at or above the program.  A program that breaks it stops with what it
reached: grant that under its `[profile.<name>]`, or take the file off the list under `[sandbox]`.  `loft
test` stops at the nearest `loft.toml` too, where it went on to one further up (#3179).

**A compiled program started by another compiled loft program lies in its own directory.**  Its
relative paths read and wrote beside the program that started it, over a file of the same name there.
A program that relied on that now names the other directory itself (loft#3178).

**A repeat written through a link in a generic makes whole copies.**  In `fn put<T>(v: &vector<T>, x: T)
{ v += [x; 3]; }` the copies after the first were empty or zero in a compiled program, and the interpreter stopped
with an internal error; `v = [x; 3]` did the same.  Both now hold three copies of the element. (#3322)

**A generic that takes `vector<T?>` is held to what `vector<integer?>` is.**  A `vector<integer>` handed to
`fn blank<T>(v: vector<T?>)` was accepted, and a `null` the generic wrote stayed in a list that promises
none.  It is refused now, as for the function written for `integer`: declare the list `vector<integer?>`,
or fill such a list with `[for x in list { x }]`.  A literal at the call is still taken, a `null` in it
included.  A list of tuples is refused there as a written `vector<(integer, text)?>` is (#3216).

**A generic is refused at a type its own spelling could not take.**  A field `d: T?` at a tuple is
refused as a written `d: (integer, text)?` is: the interpreter read a `null` there as a value.  Make the
members nullable, or give the tuple a struct.  A `vector<T>` at a `hash`, `sorted`, `index`, `spatial` or
`trie` is refused as a written `vector<hash<…>>` is: its elements read back wrong.  Hold the collection in
a struct and make a vector of that (#3201, #3202).

**A sandboxed function is judged by every function of the program's own file that it calls**, whatever
types the file declares.  One that no `[sandbox]` list names is refused by its name, also where a
calculated default or the release of a list (`operator drop`) calls it.  Designate it too.

**A load in a sandbox needs the grants of the defaults and `upgrade` routines it runs.**  A sandboxed
function that calls `store_load` is judged as if it called them itself: where a type in the store has
`at: integer = now()`, its profile needs `time#read` beside `fs#read`.  A default that is constant or only
computes needs nothing more.  The refusal names the grant.

**A sandboxed script that grows a text by formatting needs a cap too.**  A profile with a
`data_budget` refused a loop that says `t += ","` and let `t += "{i}"` through, however long the
text grew.  Both are refused now; set `max_string_len` in the profile to say how long a text may get.

**A compiled program holds a store it loads over the network to `LOFT_MAX_DOWNLOAD` too.**  The
interpreter always did: past 512 MiB, or what the setting says, the load is refused.  A setting that
does not read as a size is now said, and the standard limit stays.

**A value of the wrong type is refused in two places that took it.**  A `hash`, `index`, `sorted`,
`trie` or `spatial` field in a struct literal took a number, a text or a record, and a returned tuple
with a text, a record or a collection in it took any value there (`-> (integer, text) { (1, 2) }`).
Such a program crashed or answered wrong; the compiler now names the two types (#3150, #3151).  A
member that may not fit a narrow one, as in `-> (u8, text) { (300, "t") }`, gave 0 and is refused too,
as in every other tuple; it needs a fallback or a mask: `(v & 255, "t")` (#3157).

**A tuple is written and answered at its declared member types.**  `w = two()` through a
`w: &(integer, integer)` wrote nothing at all, and `w = (1, 2.5)` wrote the bits of the float; the
first is now written and the second refused.  An integer returned beside a text where a `float` is
declared read as a number near zero, and a member of a named tuple read where a `boolean` is declared
was false for 0, 256 and 2.5; both are converted, as a value of its own is (#3153, #3161, #3162).

**A character written into a `text` variable is refused.**  `x: text = c`, with `c` a `character`,
stored `null` when interpreted, or stopped the program, and did not compile.  Write `"{c}"` or
`c as text`; `x += c` appends the character, as before (#3172).

**`text as T?` is null when a value in the text does not fit.**  It answered a record with the
type's defaults in the places that did not fit, so a text that was no JSON at all gave a record
too.  `text as vector<T>?` is null for one bad row, and `text as T ?? d` answers `d`.  A name the
enum has no variant for and the text `null` count as well: neither was reported.  Without the
`?` nothing changes: `text as T` and `T.parse(text)` keep what fits and list the rest in `#errors`.
After a null, `json_errors()` says what did not fit.

**An enum field that is left out takes the enum's first variant.**  `Player { name: "x" }`, `p?`,
`Player.parse(text)` and `text as Player` with no `rank: Rank` were refused; the field is now the
first variant of `Rank`, as a number that is left out is 0.  A field declared `rank: Rank = High`
takes `High`, and `rank: Rank?` stays null.  Where the first variant holds the enum itself, as in
`enum Tree { Node { left: Tree }, Leaf }`, the default is the first one that ends: `Leaf`.  A store
written before the field existed loads the same way.

**`text as Player?` no longer answers null when an enum field is left out.**  It gives the record,
with the first variant in that field.  A `null` or an unknown name written there still answers null.
To see that nothing was given, declare the field `rank: Rank?` and test it for null.

**A nested record or a variant's field that a text leaves out holds no null enum.**  `{}` parsed
into a record with a `Player` in it gave that player a null `rank`, and `{"Node": {"left": "Leaf"}}`
gave a `Node` a null `right`, though neither type allows null.

**A text that leaves a field out takes its declared default in two more places.**  With
`struct W { rank: Rank? = High, small: u8? = 3 }`, a parsed `W` had null in `rank` when `enum Rank`
stood below the struct, and in `small` always.  Both now hold what the literal `W {}` gives them, also
in a store written before the field existed (#3196).

**A list literal after `??` runs each `operator drop` once.**  In `v = maybe(i) ?? [Res { id: 9 }]`
the hook of the literal's element never ran, and with a closure over `v` the list was freed twice.
`Box { v: if c { [Res { id: 9 }] } else { make(i) } }` ran it twice.  Each hook now runs once, where
the value that holds the element ends (#3133).

**A `??` over a member keeps its record no longer than its loop pass.**  With a list, a record or an
enum in a nullable field, `len(b.v ?? [])` kept `b` until the function ended.  A loop that makes a
new `b` each pass then ran the `operator drop` of the last one only.  Each now runs at the end of
its own pass.  Two such locals are now released last declared first, as all others are: a `??`
over a member of each released them in the opposite order (#3141).

**The `operator drop` of a list's elements also runs where nothing names the list.**  A list that a
call answers ran the hooks of its elements only when it was bound plainly, `v = make(1)`.  It now also
does so for `v = maybe(1)!`, `v = maybe(1) ?? return`, a member of a tuple, and where the list is read on
the spot: `len(make(1))`, `show(maybe(1)!)`, `make(1)[0]!.id`.  The hooks run when the call that reads
the list has returned.  A program that released such elements itself releases them twice now (#3134).

**A slice of a call's list runs the drop hooks of the whole list.**  `for x in made()[0..2] { … }` ran the hook
of no element.  Each element's hook now runs once, those outside the slice too, where the loop ends, as it
does for `v = made(); for x in v[0..2] { … }`.  A slice of what a function in a variable answers,
`f()[0..2]`, lost the list or stopped the program with a store freed twice; it now works (#3272).

**A record that a function lends cannot be copied where it has an `operator drop`.**  With
`fn one(s: S) -> &Res { s.r }`, `[one(s)]` and `Box { r: one(s) }` copied the record, and its hook ran
for the copy and for `s`.  They are now refused, as `[s.r]` already was.  Build a new record from its
fields, `Box { r: Res { id: one(s).id } }`, or read it in place.  `y = if c { one(s) } else { make(3) }`
stays allowed: `y` is then the record in `s`, whose hook now runs once (#3185).

**A text a `??` answers is released on every way out.**  Interpreted, `return s[i..] ?? "";` ahead of a
function's last line left one text behind for each call, and so did a `??` answered by a block or
an arm, and a call answered straight from a function of an imported module.  Every answer was
right; a program that did this for long kept growing (#3144).

**A stored empty value becomes the default once the field lost its `?`.**  Change `score: integer?`
to `score: integer` and an old store loads without a routine: what was stored stays, and an empty one
becomes the value a new record would get, `= 5` if you declared it and else 0.  The same holds for the
elements of a list, for a struct and for an enum, and `i32?` to `i32`, which was refused, loads too.  Before, the
empty value of an `integer` or a `text` came through the load, into a field that says it has none.  To
give those records another value, write an `upgrade` routine.  The file stays as it is
until your program writes it or you run `loft layout upgrade`.  To keep the empty value, keep the `?`.

**`T.parse` of a `JsonValue` reads every field the text form reads.**  `T.parse(json_parse(t))` left an
enum, a list in a list, a keyed collection, a nullable record and a `single` without their value and
said nothing; a compiled program read memory there that nobody wrote.  Both forms are one reader now.
More misfits are named in `#errors`: a number that is too large, `Small.a: 300 does not fit`, and an
element by its place, `V.xs[1]: expected JNumber, got JString`, where it said `vector.integer`.  Of a key
that an object holds twice, the last value counts, as in the text form; it was the first.

**A `JsonValue` field is filled by the text form too.**  `T.parse(t)` left it `JNull` and named it in
`#errors` whenever the text held something there; it now holds the JSON as `T.parse(json_parse(t))` does.

**A JSON value that does not fit costs only its own field.**  Inside the fields of an enum's variant or
of a `vector<S?>` element, the members after it were lost, and the interpreter read the field from memory
nobody wrote.

**A `loft.toml` is checked for names loft does not know.**  A mistyped section, name or
dependency was passed over without a word; in your own package it is now an error, with the name
you probably meant.  A name that a later loft brought, and that changes how the package is built,
also asks that `loft = ">=…"` starts at that version.  A library you use is never refused for this.

**A closure kept from a loop cannot read a list that the loop still changes.**  In
`for e in v { if e.n == k { v.remove(0); f = fn() { e.n + len(v) }; } }` the closure keeps `e`, which
belongs to one pass, and `v`, which later passes change.  It gave the right answer and left a record
behind.  It is now refused.  Copy the list inside the loop, `own = v`, and use `own` in the closure.

**A closure over a closure keeps its name, and so does the closure it calls.**  After
`sent = fn() { price() + 2 }`, a new closure for `price` left `sent` calling the old one, which the
line does not show, and some such programs released a value twice.  Giving `price` or `sent` another
closure is now refused, also in another block of the function.  Give the new closure a name of its
own: `price2 = fn() { … }`.  A function with a `return` beside
two such closures released what they hold twice, or left it in memory.  That is right now where
`price` holds closures written there, or closures a call answered (#3075).

**A closure cannot call a name that may hold another name's closure.**  After
`price = if member { off } else { add }`, a closure over `price` could release `off` twice or leave
it in memory, depending on where the function returned.  It is now refused, and so is a closure over
a name that holds a closure written there on one run and one a call answered on another.  Make the
choice inside: `twice = fn(x: integer) -> integer { if member { off(x) * 2 } else { add(x) * 2 } }`
(#3224).

**A closure cannot keep a part of a value that has no name, where releasing that value runs an
`operator drop`.**  After `v = (find(1) ?? Box { items: [] }).items`, a closure over `v` read a value
that was already released, or its `drop` was lost; a few such programs were right and are refused
with the rest.  Keep the whole value in a variable and read the part from it in the closure:
`b = find(1) ?? Box { items: [] }`, then `b.items`.  Without an `operator drop` the closure keeps the
part, or a copy of it, and `v = find(1)!.items` works in a loop too.

**A `?` on a divisor is refused.**  `a / b?` reads as `a / (b?)`: the `?` gave a missing `b` the
value 0, and dividing by 0 has no answer either, so for whole numbers it never changed anything,
and for a `float` it turned "missing" into infinity.  The same goes for `a % b?`, `a /= b?` and
`a %= b?` between numbers.  To give the answer a default, write `(a / b)?` or `a / b ?? 1`.

**The size of a number read from a file is the number's own.**  `f#read(4) as integer` always
answered null, since an `integer` takes 8 bytes, and `f#read(8) as i32` read 4 bytes and dropped
4.  A written size that is not the type's is now refused.  Leave it out (`f#read as integer`), name
the type of that size (`f#read as i32`), and skip bytes with `f#after += 4`.  A size the program
computes works as before, and so do reads of a text, a struct or a list.

**A library's private type is followed through every generic.**  For a `type Handle = integer` that
a library keeps to itself, `sort(v)` was refused and `v.sort_by(|x| { x })` was not, though both
compare the numbers behind it.  A type variable with a bound now refuses such a value wherever it
stands in the call.  Give the key through the library: `v.sort_by(|x| { units::id_of(x) })`.  A
generic that answers a tuple or a cursor of such values keeps their type too, so `h + 1` on one is
refused as it is on the value itself.

**Every arm of a `match` ends in a comma, or in a `{ … }` block.**  A `match` over a struct or a
tuple, and an arm after `_ if …`, did not ask for the comma, and over a tuple a `;` passed too.
They are now refused as in every other `match`.  Write the comma; the last arm needs none (#3126):

```
match p {
  Pt { x: 0, y } => y,
  Pt { x, y } => x + y
}
```

**A right side may not change the place it is added to.**  `lines += [flush(word, lines)]`, where
`flush` itself appends to `lines`, kept both additions for a list and lost the inner one for a
number or a text, and nothing said so.  The same holds for the longer spelling `n = n + next(n)`.
Such a line is now refused, for every type and operator.  Take the value first:

```
x = flush(word, lines);
lines += [x];
```

For a list that is the answer the line gave before.  A function of the same file that writes
another field of the record it is handed (`o.n += log(o)`) is accepted as before; one from another
file is refused when it changes anything of what it is handed.

**The key of a record is not written through a lookup.**  With `h: hash<K[n]>`, `h[1]!.n = 9`
left the record filed under 1, where `h[9]` does not find it, and it put a `sorted` out of order.
It is now refused, as it was through a `&` link, and so is the write through a function that
answers the looked-up record (`fn at(h: hash<K[n]>) -> &K { h[1]! }`, `at(h).n = 9`).  Remove the record and add one with the new key.

**A function declared without a body is refused unless it says where its code is.**
`fn twice(a: integer) -> integer;` was accepted and a call of it printed a wrong number.  Write
its body, or bind it to C code with `#c`.  A method declared in an `interface` is as it was.

**One pattern binds a name once.**  `(x, x) => …` and `Rect { w: k, h: k } => …` were accepted
with the last value winning, and read as a test for equality.  They are refused now: give each
value a name of its own, and compare them in a guard, `(a, b) if a == b`.

**A closure may not write through a link to a number or a text.**  After `q = &s`, the write in
`f = fn() { q = 7; }` changed only the closure's own copy: `s` kept its value and nothing said so.
It is now refused.  Write the source by its own name in the closure (`s = 7`, `o.a = 7`), or, for a
count the closure keeps to itself, copy it first (`c = q`) and count in `c`.  Links to records and
collections write through as before.

**Emptying a list ends the links into it.**  After `c = &v[0]`, a new value for `v` was refused
while `c` was still in use, but `v = []` was accepted, and a write through `c` was lost.  It is now
refused too.  Move the `v = []` after the last use of `c`, or bind without the `&` (`c = v[0]!`) to
work on a copy.

**A `&` link ends where its record is given one of several values.**  After `w = &m.items`, a new
value `m = other()` was refused while `w` was still in use, but `m = find(1) ?? other()` and
`m = if c { one() } else { other() }` were accepted.  `w` was then a copy: a write through it
(`w += [9]`) never reached `m`.  They are refused too now.  Move the new value after the last use of
`w`, or bind without the `&` (`w = m.items`) to work on a copy.

**An object that refers to a record of a loop may not be kept past the loop.**  A graphics
material refers to the shader it was made from.  In

```
for i in 0..3 { s = win.shader(vert, frag[i])!; mat = s.material(); }
```

each `s` ends with its pass, and a `mat` used after the loop silently drew with whatever shader
was made next.  This is now refused, for any `reference<T>` field a function or method fills
from its argument.  Three ways out: declare `s` before the loop, use `mat` inside the pass
only, or keep the shaders in a vector declared beside `mat` and name them there
(`shaders += [s]; mat = shaders[-1]!.material();`).  A plain `s = shaders[i]!` is a copy that
ends with the pass too, so this program, which ran before, is refused:

```
for i in 0..3 { s = shaders[i]!; ms += [s.material()]; }
```

Write `s = &shaders[i]`, `for s in shaders`, or `ms += [shaders[i]!.material()]`.  A `mat` used
only inside the pass is accepted with a plain `s`.
The same holds for an object read out of a value made on the spot (`mat = load(s).material`),
and for a list in a value a function answers: `fn f() -> Lot { d = Doc { … }; Lot { hs: [Held {
doc: d }] } }` handed back a reference to a `d` that had ended.  Let the caller make `d` and pass
it in.

**A method named `map`, `filter` or `reduce` on a generator or a keyed collection is refused.**
The standard library answers those calls, as it does `filter` on a vector, which was refused
already.  A library with such a method on the path changed what `g.filter(p)` did in a program
that never named it.  The same holds for `len` on an `index`.  Give yours another name, such as
`lazy_filter`.  No library or game we checked declares one.

**A `match` over a tuple or a struct says which value its arms leave out.**
`match (x, y) { (A, A) => 1, (B, B) => 2 }` answered null for `(A, B)` from a function declared
`-> integer`, with nothing said.  Its type is `integer?` now, so storing it in an `integer` warns,
and advice at the match names the value.  Add the missing arm or a `_ =>`.  Arms that together
name every value, such as `(A, _)` with `(B, _)`, need no `_` and answer as they did.

**A chain of `map` and `filter` over a vector is one walk, and never changes its source.**
`for x in v.filter(p).map(f)`, `v.filter(p).map(f).reduce(a, g)` and `w = map(filter(v, p), f)`
now run item by item — `p` of the first element, `f` of it, then the second — as the same
chain over a cursor already did, build no vector between the stages, and stop where a `for`
is left.  Four things can need a change.  A program whose `p` and `f` both print or count sees
their calls in the new order.  A callback that writes through its record parameter
(`map(rows, bump)` with `fn bump(r: Row) -> Row { r.n = 99; r }`) is refused: it used to change
`rows`; build the changed record from a copy (`c = r; c.n = 99; c`) or change the elements in
a `for` loop.  In a `for` directly over a `map` or `filter` call, `x#index`, `x#last` and
`x#remove` are refused; `x#count` numbers the items, or bind the result first
(`w = map(v, f); for x in w { … }`).  And such a loop follows an append to the collection it
walks.  A result that is stored, passed to a function or walked with `rev` is built whole, as
before.  A callback that captures a number or a text (`v.map(|x| { x * 2 + k })`) costs what
one that captures nothing costs; one that captures a record, a vector or a variable it
changes is still called as a function value, which is several times slower per item.

**`map` and `filter` over a generator answer a cursor.**  `map(g, f)` and `filter(g, p)` with
`g` a generator or any other cursor (`v as iterator<T>`) used to walk it to the end and answer
a vector; they now answer a cursor that takes one item from `g` for each item asked of it,
so a `for` that is left stops the generator.  Where a vector is wanted — to index it, take
its length, or print it (a cursor in a format hole prints as `iterator`) — collect it:
`[for y in map(g, f) { y }]`.  `reduce` over a generator is unchanged.
**A plain bind of a field reached through a reference is a copy.**  `dev = self.win.dev`,
where `win` is a `reference<Window>`, gives `dev` its own copy of the field, as a plain bind of
any field does: a write through `dev` no longer reaches `self.win.dev`.  Where the field owns a
resource, such as a GPU device, the copy is refused at the write; for a plain record, a write
that is lost this way is reported.  Bind with `&` to work on the field in place:
`dev = &self.win.dev`.  graphics 0.16.4 does this.
**A plain bind keeps its value whatever writes the place it was taken from.**  `c = o.a` holds
what `o.a` was at the bind.  A later write of `o.a` was still seen through `c` where it went
by another route: through a link (`l = &o.a; l.n = 9`), the variable of a loop, a second
parameter that is the same record, a function value, the consumer of a generator, a `sort` or
`reverse` of the vector an element was taken from, or a bind in between
(`k = o.a; c = k.v[0]; k.v[0].n = 9`).  A destructured member of a vector element
(`(a, b) = v[0]` on a parameter) is such a bind too.  Bind with `&` to follow the place:
`c = &o.a`.  Where the member owns a resource, the copy is refused at the write.
**Comparing a value that may be missing with `<` warns.**  A missing value orders below every
value, so `p.age < 18` is true for a person with no age, and `x - 3 < 0` is true when `x` is
missing.  That order is unchanged; `<`, `<=`, `>` and `>=` with an operand that may be null now
say so at the line.  Test it first (`age != null && age < 18`), give it a stand-in
(`(age ?? 0) < 18`), or write `!` where it cannot be missing.  Across the libraries and games
we checked, 77 comparisons outside tests warn.

**A field default reads only fields filled before it.**  Defaults are filled in the order the
fields are declared, so `struct S { a: integer = $.b, b: integer = 2 }` gave `a` the value 0:
`b` had not been filled yet.  That is now an error where the struct is declared; move `b` above
`a`.  The same holds for a read through a computed field, and for a default that passes `$`
whole.  A field with no default can still be read from anywhere.  No library or game we checked
has such a default.  The same holds for the fields of an enum's variant.

**A literal in an `if` or `while` condition is text.**  In a function that returns a type with
`operator lit` (a `SqlText`), `if t.refusal != "" { … }` built the `""` as a `SqlText` and the
test answered `false` whatever `t.refusal` held; a `while` on such a test never ended.  The
condition is no destination, so the literal is the text it spells.

**A record compared with a number, a text or a boolean is refused.**  `p == 1` for a struct `p`,
and `Circle { r: 2 } == "x"`, compiled and answered `true` for every pair; they now say `No
matching operator '==' on 'P' and 'integer'`.  `p != 1` and `v % 1` on a vector stopped with an
internal error naming `OpNewRecord` or `OpRemoveVector`; they are refused the same way.

**A lambda cannot call the name it is being assigned to.**  `fact = fn(n: integer) -> integer {
… n * fact(n - 1) }` reads like recursion, but when `fact` already held a function the lambda
called that earlier function: `fact(5)` answered 0, with no warning.  This is now an error,
whether `fact` held something before or not.  For recursion, declare a file-scope `fn fact(…)`;
to wrap the earlier function, give it a name of its own first (`base = log`).  Across the
libraries and games we checked, no program wrote this.

**A simple enum is a number only where `as` says so.**  `enum Kind { Hot, Cold, Mild }` used to
turn into its variant number silently in some places: `plus(k)` for an `integer` parameter,
`k + 1`, `list[k]`, `n: integer = k`.  Variants count from 1, so `list[k]` read one row past the
one meant.  Each of these is now an error that names the cure, `k as integer`.  Comparing and
ordering two values of one enum (`d > North`, `sort`) needs no `as`.  Across the libraries and
games we checked, no program converts an enum this way.

**A tuple holds no `reference<T>`.**  A tuple member is a value, so `(integer, reference<Node>?)`
is refused wherever a tuple type is written.  It used to compile and then read wrong: a stored
null read as present.  Put the pair in a struct whose field is the reference: `struct Link { k:
integer, r: reference<Node>? }`.  A record held by value, `(integer, Leaf?)`, is unchanged.

**A struct's pattern means the same in parentheses and among alternatives.**  Inside another
pattern, `W { s: (S { a: 1 } | S { a: 2 }) }` compared the fields it leaves out with zero, so it
missed an `S { a: 1, b: 7 }`, and `(S)` took only a record of zeros.  Nothing said so.  Such an arm
now takes the values it names, and a `_` after an arm that takes them all is refused as elsewhere.
`[(S)]`, `[(S { a: 1 } | S { a: 2 })]` and `[(x: S)]`, refused in 2026.12.0, are accepted.  A
pattern that names another struct, `s: T` where the field holds an `S`, was accepted and is refused
now.  Remove that arm, or name the right struct.

**An absent value matches only `null` and `_`.**  A `match` on a `vector?`, `boolean?`, record
or enum that may be null no longer lets an absent value take a value arm: `[]` does not take an
absent vector, `false` does not take an absent `boolean`, and a struct pattern does not take an
absent record.  It takes a `null` arm, else `_`; where neither is written the match answers
null and says so where that null is stored.  Write a `null` arm, or `match v ?? [] { … }` where
absent means empty.  No program in the libraries or games we checked relied on the old reading.

**A copy of a value with an `operator drop` out of its container is refused in more spellings.**
`p = [b[0].r]` was refused already, because `b` still releases that value and the copy would
release it again.  Now `[b[0]!.r]`, `[make()[1]!]` and `q = [q[1]!]` are refused too; they
compiled, and in most places the drop ran twice or not at all.  Read the value where it lives, or build
a new one.

**A length kept in a local no longer proves an index.**  `n = len(v); … v[n - 1]` now reads as
`τ?`, as any other variable index does, so storing it into a non-null slot warns.  Whether `n`
still equals `len(v)` at the read depended on every function the calls in between reach, so the
same line compiled with or without a warning depending on the order those functions were
declared in.  Write `v[-1]` (or `v[len(v) - 2]`), test the index against `len(v)`, or add `!`
where you know the element is there.

**A file uses the libraries it names.**  A qualifier such as `json::parse(…)` in a library
file now needs that file's own `use json;`, or a `use` of a library that itself uses `json`.
Before, it compiled whenever another file of the program happened to load `json` first, so
the same file compiled or not depending on the order `main` listed its `use`s.  The error
names the line to add: `add use json; to this file`.  A script that writes no `use` at all
still has the libraries its qualifiers name loaded for it.

**The exit code says what stopped the run.**  Running, checking or testing a program now exits
0 when it ran and every check held, 1 when it ran and failed (an `assert`, a fault, a failed
test), 2 when the command line names nothing to run (an unknown option, a missing file), 3 when
loft refused the program before anything ran (an error in it), and 4 when it was refused only
because warnings are denied.  A program loft refused used to exit 1, like one that ran and
failed: a script that checks for exactly 1 after a refusal now sees 3.  A run with several
outcomes, such as `loft test` over a directory, exits with the most severe.  `loft --help`
lists the codes.

**A function over 100 lines says why it is one.**  Counted from its `fn` line to the `}` that
ends it, a function longer than 100 lines without `#long "<why it is one routine>"` on the
line above it is warned (`long-routine`), and `#long` on a function of 100 lines or fewer is
warned as stale (`stale-long-mark`).  Both are warnings, so `LOFT_DENY_WARNINGS=1` and a
library's own CI fail on them; a program is not warned about the libraries it uses, and a
library is warned only once its `loft` floor is a loft that reads `#long`.  Split
the function, or write its reason; `LOFT_NO_LONG_ROUTINE=1` silences both for a run.

**A call whose result nothing reads is warned.**  A statement such as `delete(tmp);` that
calls a function answering a value and does nothing with it is warned
(`dropped-result`): a failed `delete` or an absent optional would otherwise pass unseen.
Read the result, or write `_ = delete(tmp);` to drop it on purpose; `loft fix --apply`
writes the `_ = ` for you.  As with the long functions above, a program is not warned about
its libraries, and a library only once its `loft` floor is this loft.
`LOFT_NO_DROPPED_RESULT=1` silences it for a run.

**`_ = value` releases where `value;` does.**  A value with an `operator drop` bound to `_`
now runs its hook at the end of the statement, as a value dropped without `_` always did;
before, it ran at the end of the function.

**Two closures over one value no longer travel in one tuple.**  `(fn() { v += [1]; },
fn() -> integer { len(v) })`, and the same tuple built from fn locals or from calls that
answer closures over `v`, is refused: the tuple's members are released separately, and the
program freed `v` twice.  Two closure fields of one struct are refused the same way,
whether the struct literal fills both or they are assigned one after the other.  Return one
closure that takes a selector argument, or a struct that holds `v` with plain methods.
Closures over different values, or over scalars, and two separate structs over `v`, are
unchanged.

**Closures over links into one value are refused where closures over the value are.**  With
`q = &o.i; r = &o.j`, two closure fields of one struct can no longer capture `q` and `r`: both
closures hold `o`, and replacing one ended `o` for the other.  Nor can `o` be copied while a
closure captures `q`, where `o` has a drop hook.  Write `q = o.i` to give the closure a copy, or
use one closure that takes a selector argument.

**A closure in a variable no longer goes into a collection or a struct field.**  `g = mkf();
fs += [g]` and `H { f: g }`, where `g` holds a closure a call made or one read out of a tuple,
are refused as a lambda written there was: the stored function lost what it captured and
answered `0` or crashed.  Write the lambda inline in the struct literal, or keep the state in
a field beside a plain fn.  A plain function and a copy of a fn parameter are stored as
before.

**A closure in a struct field is called where it is read.**  `g = h.f`, `return h.f`, `yield
h.f`, `run(h.f)`, `(h.f, 1)` and `K { f: h.f }` are refused when the field can hold a closure,
and so is a pattern binding of it (`H { f } =>`); the same holds for an enum variant's payload
field (`e.f`, `F { f } =>`).  The kept closure pointed into the struct, and a rebind of the
struct or an overwrite of the field freed it under the program.  Call it where you read it —
`h.f(…)`, `(h.f)(…)`, `e.f(…)`, or `F { f: _ } => e.f(…)` in a `match` — or pass the struct
itself.  A field that only ever holds plain functions is read, bound and stored as before.

**A bind copies; `&` is the link.**  `c = o.inner`, `e = v[i]`, `e = v[i]?`, `a = vv[0]` and
`e = first(s)` — and `u = t.next` on a recursive record — now give `c` its own value, as `d = v` always did: a write through `c` no longer
reaches `o`, and a later write to `o.inner` no longer shows in `c` — in this function or in one it calls.  Write `c = &o.inner` where
the program means the place itself.  Nothing is copied where nobody can tell — a binding only
read stays as cheap as before.  Where `&` cannot be written (on `v[i]!`, a `??` chain or inside a
`match` arm), change the copy and write it back: `e = v[i]!; e.n = 5; v[i] = e;`.  A loop
variable, a `match` capture, a parameter and a closure's capture are unchanged: they still name
the place they were given.  A program that read a write through a plain binding now reads the
value at the bind; the `lost-write` warning names a copy that is written and then dropped.

**The position after an item is `#after`; a File's offset is `#offset`.**  In a text loop and on a
text cursor, `c#next` is now `c#after` — the byte offset past the character last taken
(`t[c#index..c#after]`); on a `File`, `f#next` is `f#after`, and `f#after = pos` seeks.  `#next`
is refused on all three with a message naming `#after`: the word is kept for a cursor's step.
Where a File's last read started, `f#index`, is now `f#offset`, so `f#index` on a File that a
loop walks is the loop's position, as on every other loop variable.  `f#offset` answers and cannot
be set: `f#offset = 6` is refused, and `f#after = 6` moves the position.  `f.position()` and
`f.seek(pos)` answer the same on this release and earlier ones.

**The standard library's private names are yours.**  A name the standard library keeps
without `pub` — its operator functions (`OpAddInt`), the operator table's group names
(`OpAdd`), and what the compiler lowers to (`struct_to_json`, `get_store_lock`,
`parallel_for`) — is no longer in your program's namespace.  You may define a function under
a name such as `struct_to_json` and your calls reach it; a `+`, a `:j` format, a write's
`else` arm and a `par` loop keep using the standard library's.  A function's name is lower
case, so `fn OpAdd` is refused like `fn FooBar`, and the message names the `operator` to
write.  A call such as `OpAdd(1, 2)` or
`get_store_lock(x)` is now an unknown function: write `1 + 2`, or the write's `else` arm.
A function of yours whose name starts with `parallel_` is no longer taken for a parallel
builtin.

**A test is marked `#test`.**  Write `#test` on the line before a zero-parameter function to
make it a test; its name means nothing, so a helper named `test_data` stays a helper.
`loft --tests` runs the marked functions, and a program without `main` runs the same functions
on the interpreter and in a compiled build — before, a compiled build could run fewer.  A file
that marks no test runs every zero-parameter function, whatever its name, so mark your tests:
write `#test` on the line before each one.  `loft new` writes its smoke test with the mark.

**A cursor steps with `#next`.**  `c#next` takes one item from a cursor — a generator, or a
value of a type with `operator next` — and answers null past the end; `h.g#next` and
`tasks[i]#next` step a cursor kept in a field or an element, and a generic steps its parameter
through a bound the same way.  `next(c)` and `c.next()` are refused, naming `c#next`; `loft fix
--apply` makes the edit.  A function of your own named `next` is unchanged, and `peek(g)` and
`exhausted(g)` stay as they are.

**A hook is an `operator`.**  The three definitions the compiler calls on its own are written
`operator drop(self: T)`, `operator copy(self: T)` and `operator lit(self: T, s: text)` /
`operator hole_<kind>(self: T, v: τ)`.  None is called by name — `t.drop()`, `t.OpDrop()` and
`q.lit("x")` are refused, saying what the hook is — and `drop`, `copy` and `lit` stay free as
names of your own.  `fn OpDrop` and `fn OpCopy` are refused, naming the `operator` to write
(`loft fix --apply` makes the edit); a method `fn lit` / `fn hole_<kind>` is an ordinary method,
so write `operator lit` / `operator hole_<kind>` for a format target.  A statement built piece
by piece calls an ordinary method of its own that the operator calls too.

**A loop word is read, never written.**  `x#index = 2`, `x#count += 1`, `x#first = false`, a
loop word passed to a `&` parameter and `i = &x#index` no longer build: they are the loop's own
state.  Copy the word into a local of your own (`i = x#index`); to jump through a vector, walk
it with `while` and an index you keep.

**`#lock` is removed.**  `x#lock = true` and reading `x#lock` no longer build; the message says
what to write instead: declare the value `const` (a parameter `p: const T`, a local `const x =
…`), and every write through it is refused when the program is built — wherever it would have
happened — instead of stopping the program when it runs.  To change a copy, bind one
(`w = x`).

**An element inserted where a loop's current element was removed is not visited.**  When a
`for` loop over a vector removes the element it is on and inserts at that index — a
replacement — the inserted element used to be visited next, so replacing every element this
way never ended.  It is now behind the loop, as if inserted before the removed element, in
either order of the two calls: `for x in v { v.remove(i); v.insert(i, x * 10); i += 1; }`
visits each element once, as `v[i] = x * 10` does.  A loop that relied on visiting the
inserted element can insert one index further on.

**On a linked list, a removal through a link is `slot#remove`.**  Through a `&` link to a node
of a list, `slot = slot.next` (remove the node) and `slot = &slot.next` (step to the next one)
differed by one `&`, and a forgotten `&` emptied the list without a word.  `slot = slot.next`
there no longer builds; the message names both ways to write it.  A tree keeps
`slot = slot.left`, which says which child takes the node's place, and a plain variable walking
a list (`cur = cur.next` with no `&`) is unchanged.

**A value you `expose` to a browser page must not be written until you `release` it.**  A
compiled program no longer checks this: such a write goes through, and a push, insert, clear or
text append may move the data the page is reading.  `--interpret` still stops at the write and
says to `release` the value first or write a copy, and building a program warns
(`exposed-write`) at each such write a function makes itself, libraries included.  In return,
no write in a compiled program checks for a lock any more: a loop that updates record fields
runs about a quarter faster.

**A `&` parameter is the place for the whole call.**  `p = R { … }` through `p: &R` now writes
into the record the caller handed over, the moment the function does it — a field, an element,
a variable alike — instead of on return.  Another path to the same record (the holder passed
beside its field, the same variable passed by value, a closure) sees the new record at once,
and an index with a side effect (`f(v[next(k)])`) is evaluated once.  One call that ran is now
refused: an element handed with its own vector to a function that grows or shrinks the vector
and then replaces the element (`f(v[0], v)`).  Pass the index instead, as the message says.
Nullable records (`&R?`) and struct-enums are written into the same way, and a nullable place
that was empty gets the record.  Also refused now: handing a local that a closure has already
captured to a `&` parameter the function may give a new record (it writes `null`, or a
nullable place): the closure would go on sharing the old record.  Build the closure after the
call, or keep the value in a field of a struct the closure captures.  A plain (not `&`)
parameter handed on to such a function still keeps the change to itself: the caller two calls
up keeps its record, as when the function writes `p = …` itself.  Where the function writes the
parameter whole only on some paths, or after other work on it — or where the caller goes on to
change `p`, or read it after changing another record, on a path that skipped the call — the call
is refused: declare the parameter `&`, or hand the function a copy (`c = p; f(c)`).

**A call through a function value is checked as the call it makes.**  `g = spawn; g(v[1], v)`,
the same through a lambda, and `f(v[1], v)` with `f` a function parameter are now refused
where `spawn(v[1], v)` is — the function grows or removes from the vector it is handed while
the element is still in use, and the write was lost or landed on the next element.  A
closure that removes from a vector it captured, called with an element of it, is refused
alike.  A function value that only reads, or that is handed values holding no collection
(a `reduce` over records), runs as before.  Read the element before the call, or pass its
index.

**A value taken from deep inside a variable can be written back into it.**  `match b.e { Neg {
e: Neg { e: inner } } => { b.e = inner; } }` — and the same with `inner` captured out of `e` in
a second `match`, or through a `&` parameter — left `b.e` empty.  It now holds `inner`.

**An optional record returned from a field reads as absent when it is.**  `fn u(s: U) -> T
{ s.u }` (or `-> &T`), where `u: T?` holds a plain record, answered a record of zeroes for an
empty field — and an `if` of that field and a record built beside it returned the wrong
value — with nothing said.  An empty field now comes back null, with the warning that a
nullable value is stored into a non-null return.

**An accessor that returns a lookup as a writable place compiles without a warning.**
`fn tower_at(…) -> &Tower { ts.cells[q, r] }` drew "a nullable `Tower?` is stored into the
return value", which stops a build that treats warnings as errors, while `-> &Tower?` is
refused for that place.  A hit is the place; a miss reads `null` and a write to it is lost.

**A tuple holding an optional recursive value reads it right again.**  A function returning
`(Tree?, integer)`, a struct field of that tuple type or a vector of them read the tree from
the wrong bytes: a panic, a crash, or a wrong answer with nothing said.

**`v[e#index]` reads `e` after an insert or a removal before it in the loop.**  The index
moved with its element only at the next step; now it follows at the move itself.  A move made
inside a called function is not followed yet.

**A stored reference into a tuple element of a vector is refused.**  The vector moves such a
record when an element before it is removed, and the reference then read its neighbour; make the
element a struct, whose records keep their place.

**A stored reference to a tuple member keeps its record.**  `t.0 = null` or `t.0 = P { … }` after
`h = R { r: t.0! }` freed the record `h.r` still read; such a write is now refused, with the
cure in the message.

**Writing a tuple member held in a field or a vector works.**  `h.t.0 = null` left the member
present, and a value written into an absent member was lost; both now land.

**A link to an element survives an append to its vector.**  `e = &v[1]; v += [x]; e.n = 20`
used to be refused; it now sets the element `e` named.  The same holds for a link into a vector
an element holds, for an in-line field of an element, across the appends of a loop, and when
the index variable changes after the link was made.  An insert or a removal is still refused,
as is an append made inside a called function.  A refusal on a line that both gives a vector
its value and appends to it now names the append, not a new value.

**A loop that removes later elements keeps writing to the current one.**  In
`for e in v { … while k > e#index { … v.remove(k) … } e.n += 100 }` the write through `e` now
lands in `v`: the compiler sees that every removal lies after `e`, so `e` is not copied.  A
removal it cannot place still copies `e`, as before.

**A loop variable keeps naming its element across an insert or a removal before it.**  In
`for e in v { if … { v.remove(0); } e.n += 10 }` the write now lands in `v`, where it was lost
on a copy.  When the loop removes `e`'s own element, `e` keeps the removed value: it can be
read and changed, and the change lands nowhere unless `e` is added again.  A body that calls a
function which may change `v`, or that makes another move after a removal in one step, still
copies `e`, as before.

**A link to an element survives a removal before it.**  `p = &v[2]; v.remove(0); p.n = 30`
used to be refused; it now sets the element `p` named, now at position 1.  When the removal
takes `p`'s own element, `p` keeps the removed value: it can be read and changed, and the
change lands nowhere.  The removal must be a statement of its own in the block that made the
link; one inside an `if` or a loop below it, or made by a called function, is still refused.

**A `par` worker can no longer crash by writing through a link into its input.**
`cur = &a.next; cur.v = 99` inside a worker is refused at compile time, as handing `a.next` to
a writing helper already was; it used to stop the run.

**A link into an inner list survives growth of the outer one.**  `e = &c.teams[1].parts[1]`
followed by `c.teams += [t]` and a write through `e` used to be refused, as if growing
`c.teams` moved the elements of every list inside it; it moves only the teams themselves, so
the program now runs and the write lands.  The same holds for a function that grows `c.teams`
and is handed `c.teams[1].parts[1]` beside `c`.

**A function stored in a variable is checked as the function it holds inside a loop too.**
`g = flip; for e in v { … g(v) … }` with `flip` reversing `v` is now refused at compile time, as
`flip(v)` there already was; it used to stop the program while it ran.  And a variable given a
function on one path and a parameter on another (`g = noop; if c { g = p }`) is treated as able
to hold any function: a walk over `v` calling `g(v)` with `p` removing from `v` read the
wrong element.

**A link keeps naming places of one kind.**  `p = &l; p = &h[k]` — a link to a variable
re-pointed to an element of a hash, a `sorted` or an `index` — is now refused, as the same
re-point to a field or a vector element already was.  It used to put the element itself into
`l`.  Bind a second link for the element.  Also refused: a link to an element of a keyed
collection handed to a `&` parameter the function writes whole, which would store the new
record under the wrong key.  Write the record through the link instead.

**A record handed twice to a call that may write one copy null is refused.**  `k(t, t)`, with
`fn k(r: &S?, c: const S?) -> integer { r = null; c.n }`, used to read `c` as the record was
when the call began; the null write releases that record, so the call no longer compiles where
`c` is still read after the write.  The message says what to write: bind a copy before the
call (`d = t; k(t, d)`).  A call whose function reads `c` only before the write, or in the
write itself (`r = c`), is unchanged.  And a plain `S?` parameter handed on to a function that
writes it null on only some paths is refused as a struct's is: declare the parameter `&`, or
hand the function a copy.

**A whole write through a `&` collection parameter fills the place it was handed.**
`fn set(h: &hash<E[k]>) { h = [...] }` now replaces the contents of the collection it names,
as a `&vector` already did, so another parameter handed the same collection
(`check(h, h)`, the second one `const`) reads the new contents after the write, where it kept
the old ones.  A plain collection parameter handed on to such a `&` parameter is copied first,
as a struct already is, so the caller two frames up keeps its value.  Where the `&` callee
writes the collection whole on only some paths, that hand-off is now refused with a message
that says what to write: declare the parameter `&`, or hand the callee a copy
(`c = h; set(c)`).

**A parameter is no longer the target of `=`.**  `fn f(n: integer) { n = n + 1; … }`, and the
same of a text, a vector, a record, an enum or a member of a tuple destructuring
(`(n, m) = (m, n)`), is refused: the new value looked like a write to the caller's value and
was not one.  Give the new value a name of its own (`next = n + 1`, or `cur = start` first and
then `cur = cur.next`), or declare the parameter `&` where the caller's value is meant to
change.  A `const` parameter's message names the first cure only.  A compound write
(`n += 1`, `v += [x]`) and a write to a part (`p.x = 7`) are unchanged.

**A loop variable and a `match` capture are no longer the target of `=` either.**
`for x in v { x = x * 2; … }`, `for u in units { u = respawn(u); }` and
`match s { Circle { r } => { r = 0; } }` (an `is` capture too), of any type, are refused: the
write looked like it changed the element or the matched value and did not.  Give the new value
a name of its own (`y = x * 2`), or replace the element where it lives — the message names
`v[x#index] = …` for a vector, and a link by key, `l = &units[u.name]; l = …`, for a hash, a
sorted or an index; for a capture, write the subject's field.  A compound write (`x += 1`) and
a write to a part (`u.hp = 0`) are unchanged, and a name the loop or the arm bound is free
again after it ends.

**A link is no longer made of a parameter, a loop variable or a capture, whole.**  `l = &p`
(and `l: &T = p`), handing `p` to a `&` parameter (`set(p)`, through a function value too),
calling a method whose receiver is `self: &T` (`p.reset()`) and a `-> &T` function returning
`p` are refused where `p` is a parameter that is not `&`, a loop variable or a `match`
capture: a link is the name that replaces what it names, and these three are never replaced.
The message says what to write: declare the parameter `&`, link the element itself
(`l = &v[u#index]`, or hand on `v[u#index]` in a vector), or work on a copy with a name of its
own (`c = p; set(c)`).  A link to a part (`l = &p.inner`), handing on a `&` parameter, a
`&const` parameter or return, and a `&` stored into a `reference<T>` field are unchanged.  A
`&` parameter that is only linked whole (`cur = &l`) or handed on to another `&` parameter is
no longer told to drop its `&`.

**A pattern capture keeps the value it matched.**  A name bound by a `match` arm or an
`if x is V { f }` is a view, and it followed the subject when the arm replaced that part:

```
match b { Box { k } => { b.k = Part { n: 50 }; println("{k.n}"); } }   // was 50, now what b.k had
```

It now answers what the pattern matched, for records, enums and lists as it already did for
numbers and most texts.  Writes through the name still reach the subject until the arm replaces
that part.  To read the new value, use its own path (`b.k.n`).  A write to the kept value that
nothing reads afterwards is reported (`lost-write`).  The warning `variant-overwritten-binding`,
which reported a payload read after its subject got another variant, is gone: that read is right
now.

**A function that ends in a `text?` where it declares `text` is warned.**  `fn f() -> text { c: text? =
null; c }` answered null and said nothing, where `return c;` and the same function over `integer`
were warned.  Test it first, give a default (`c ?? ""`), or declare `-> text?`.

**A text sum with a part that may be null may be null itself, wherever that part stands.**  `"a" + t` with
`t: text?` was a plain `text`, so storing it in one said nothing, where `t + "a"` was warned.  Both are
now.  Give the part a default, `"a" + (t ?? "")`, or declare `text?` (loft#3367).

**A default that can never be used is reported.**  In `f()! ?? d`, `(x ?? return 0) ?? d`, `P { n: 1 } ?? d`
and `[1, 2] ?? d` the value before the `??` is always there: `redundant-coalesce` now says so.  Delete
the default.  One behind a plain call stays as it was.

**Every part of a text sum runs.**  In `r + f()` with `r: text?` null, `f` was not called, where it was
for `integer?` and for `r += f()`.  It is called now; the sum is null as before.

**A list and an index over the same records are written as the list.**  A struct with `by_item: hash<Bid[item]>`
and `all: vector<Bid>` is one set of records.  It was printed, written as JSON, compared and hashed through
whichever field was declared first; with the index first, a record whose key came twice was left out, and two
structs that differed in it were equal.  Now it goes through the list, wherever that is declared, so
such a struct prints `{all:[…]}` where it printed `{by_item:[…]}`.  A text in the old form is still read, and
a struct with no list prints as it did (loft#3203).

**A struct literal that fills a list and its index puts every record in both.**  With `all: vector<Bid>` and
`by: hash<Bid[item]>`, `Shop { by: x, all: y }` gave each field its own records where they came from a name or
a call; written out they went to both, and now they always do.  Fill one of the two:
`Shop { by: rows(), all: rows() }` has every record twice in `all` (loft#3203).

**A lambda given to a generic may answer another variant.**  With `enum S { Empty, Hold { sum: integer } }`,
`v.reduce(Hold { sum: 0 }, |acc, e| { if e > 3 { Empty } else { Hold { sum: e } } })` answered a `Hold` of zeros where
the lambda gave `Empty`; other spellings of it were refused.  Everything the call hands on is now an `S`.  Where the
`Empty` arm never ran such a program was right, and may need a change: a function that takes a `Hold` alone, given
beside such a lambda or handed the answer, is refused (let it take an `S`), and `acc.sum` warns until the lambda tests
`acc is Hold` (loft#3433).

### New

**A `par` body may not hand what its workers read to a function value that writes it.**  `add(bag)` with `add = fn(b: Bag)
{ b.n += 1; }` ran, and no worker saw the write; so did `h.f(bag)` and `apply(|b| { b.n += 1; }, bag)`.  They are refused as
a function called by its own name is (#3771).

**A field that `is` binds stands in the rest of the condition.**  `if a is Val { v } and v > 3 { … }` and `if a is Val { v } and
b is Txt { t } { … }` work, in an `if`, a `while`, the filter of a loop and a `boolean` of its own.  A guard binds for its
arm: `match n { k if a is Val { v } and v > k => v + k, _ => 0 }`.  Before, the tests had to be nested.

**`is` tests a field.**  `a is Val { v: 3 }` asks for the variant and the value in it, with any pattern a `match` takes
for a field: a range, `1 | 2`, `null`, a variant, a record, a list.  A field named alone is still bound, so
`if s is Rect { width, height: 3.0..9.0 } { … }` binds the width where the height is in the range.  Without a field
named alone the test is a `boolean` like any other, beside `and`, `or` and `!`.

**A tuple prints the way you write it.**  `"{t}"` gives `(1,"a")`, also inside a list, a struct and another tuple, and
where it was refused before.  `"{t:j}"` still writes the object `{"_0":1,"_1":"a"}`.  The text reads back:
`s as (integer, text)`, `s as vector<(integer, text)>`, and a struct with a tuple field (#3320).

**A range in a `match` may leave one end open**, as a slice and a loop may: `10.. => "big"`, `..0 => "minus"`,
`..=0 => "at most zero"`, for numbers, decimals and characters, also in a field, a tuple and a list element.  No such range
takes a null, and a number still needs its `_` arm (loft#3666).

**`null` may be one of an arm's alternatives.**  `1 | null => …`, `Red | null => …` and
`(Point { x: 0 } | null) => …` take the absent value as well as what stands beside it, at an arm and
inside a field, a tuple or a list.  `w: null` and `w: Red | null` give it a name that may be null, a
`null` arm may have a guard, and a group may stand around a record's or a list's pattern.  `null | [1]` in a
tuple no longer misses `[1]`, and `l: ([1])` no longer frees a list twice (loft#3698).

**`split` takes a text as its separator.**  `"a, b".split(", ")` gives `a` and `b`; a character still works as it
did.  `split_text` is the older name of the same and keeps working (#3672).

**A `par` worker may have several forms.**  `par(r = w(s), 4)` takes the form of `w` that `w(s)` takes in an
ordinary loop, chosen by the element and the other arguments; a name with more than one form was refused there
(`'w' is not a function`).

**`move(from, to, over: true)` replaces an existing file in one step.**  `move` refuses a destination that
exists, so a program that saves had to delete the old file first, and a stop between the two left none.
With `over: true` the new file takes the place of the old one by the rename of the operating system.
Without it nothing changes, and a directory is never replaced (#3237).

**A function whose last parameters have a default fits a function type that leaves them out.**  With
`fn mv(a: integer, b: integer, over: boolean = false) -> integer`, the name `mv` may be handed to a
parameter, a field, a variable or an answer written `fn(integer, integer) -> integer`; each call fills
the default.  Adding such a parameter to a function no longer breaks the places that hand it on (#3242).

**A call through a variable fills the defaults of the function it holds.**  With `f = move;`, `f(a, b)`
answers what `move(a, b)` does; it was refused for a missing argument.  A lambda with a default counts as
well.  Where the variable may hold functions whose defaults differ, the call says so and the argument has
to be written (#3240).

**`loft test` tells when loft itself left memory behind.**  One line per file, such as `loft did not
free 2 stores made by test_go (V×2)`, with the address to report it at.  It is a defect in loft and not in
your program, so the tests still pass, also with `--deny-warnings`; `--no-warnings` leaves the line out.
`LOFT_LEAK_CHECK=1` fails such a test by name, as before, and now counts what was left rather than its
types, and asks a test that answers a number or a boolean too (#3204).

**`char_slice` warns about a byte offset.**  `s.char_slice(0, s.find("w")!)` took one character
too many for every accented letter before the `w`: `find`, `rfind`, `size` and a text loop's
`#index` and `#after` answer a place in bytes, and `char_slice` counts characters.  Slice up to
such a place with `s[0..i]`; for a number of characters, write `s[0..i].len()`.  The opposite
warning, for `s[0..len(t)]`, no longer fires on a function value's own parameter.

**A `match` arm without its comma is refused in those words.**  `Dot => println("d");`, or an arm
followed by the next one on a new line, was reported as `Expect token ,` and then as stray braces.
The message now says that the arms of a `match` are separated by a comma, once per arm, and that
an arm with a `{ … }` body needs none.

**A `match` pattern reads the same wherever it stands.**  A slice pattern and a tuple pattern can
be written in a field, a tuple and another slice (`Order { lines: [first, ..] }`, `([], _)`,
`((1, b), c)`).  A name before a test (`n: 1..=9`), a group (`(A | B)`) and a qualified variant
(`State::Paid`) work in a field, in a tuple and on both sides of a slice's `..`, and an
alternative can test its own fields (`A | C { x: 2 }`).  `w: A | B` in a field or a slice names the value
whichever of the two it is; it was null for `B`.  Reading a field through such a `w` in an arm
now warns, as it does for any value whose variant is not checked.

**An interpreted program starts at once, whatever libraries it uses.**  `loft --interpret` used
to compile each library to C before the program ran: 48 seconds for a guide over seven map
libraries that itself takes four.  It now runs a library's compiled form when there is one, and
interprets the library otherwise.  To have a library compiled, run `loft build-native <library>`,
or set `LOFT_REQUIRE_NATIVE=1` for one run.

**A function can be defined inside a function, and may call itself.**  `fn go(n: integer) ->
integer { … go(n - 1) … }` inside a body is a local function.  It uses the variables around it as
a lambda does, and can be passed on or returned.  Before, a helper that calls itself had to move
to the top of the file and take everything it used as a parameter.  It is known from its
definition to the end of its block.

**`==` works on a generic value that can be ordered.**  Inside `fn same<T: Ordered>(a: T, b: T)`,
`a == b` and `a != b` now compile, without writing `T: Ordered + Equatable`.  They compare
content, as they do everywhere: two values that your `operator compare` ranks alike can still be
different.  When a generic lacks the bound an operator needs, the error names that bound.
**A chain of `map` and `filter` over records copies only what its result keeps.**
`k = rows.filter(p)`, `names = rows.map(|r| { r.name })`, `rows.filter(p).map(f)` and a `for`
over any of them run as one loop that reads every record where the vector holds it; a chain
used to build a vector of copies between its stages.  On `--ship`, a million records, against
the last release: `rows.filter(p).map(f)` kept 0.090 s → 0.058 s, a `for` over `rows.map(f)`
0.084 s → 0.058 s, `rows.filter(p)` kept 0.085 s → 0.078 s, `rows.map(f)` kept unchanged.
The same holds for a function that answers such a chain (`fn odd(v: vector<Row>) ->
vector<Row> { v.filter(p) }`): 0.080 s → 0.077 s.

**`--native` builds a program one file at a time.**  Each library file is compiled once into a
unit of its own, and an edit rebuilds only the files it reaches: a change inside a function body
recompiles that one file.  The program answers exactly as a whole-program build does.  A
`--ship` build still compiles the whole program as one, for the fastest binary;
`LOFT_PER_FILE=0` builds the whole program for `--native` too.  `--native --production` builds
the whole program as well, now with full optimisation, and keeps the function names a logged
fault reports.
**A native program is built file by file.**  `loft --native` compiles each `.loft` file of a
program on its own, from the declarations of the files it uses, and keeps each file's C unit.
After an edit only the edited file is compiled again, and a library file's edit costs that one
file's front end; the program answers exactly as before.  Set `LOFT_PER_FILE=0` to build the
program in one piece.

**`loft fmt` takes a directory.**  `loft fmt --check src` checks every `.loft` file under `src`
and names the ones that are not in the canonical format; `--write` formats them.  Build output
(`native-auto`, `target`) and dot directories are left alone.

**The self-hosted compiler and runner execute `loft test` suites.**  The loft-written front end,
bytecode runner, and C generator now run multi-function test files (`fn test_*`, selectors,
`--lib` and package tests, beginner scripts, expected compile-time errors and warnings, expected
runtime faults, sandbox capability checks, and function coverage lists) across both self-hosted
backends.

**A vector built only to be walked once is not built.**  `sum([for x in v if x % 3 == 0 { x * 2
}])`, `v.filter(…).map(…).reduce(…)`, a `for` over a comprehension, and a call of your own
function that walks its vector argument once (`total([for …])`, with the parameter declared
`const`) now run as the plain loop they mean, with no vector in between: on a million
numbers, the chain went from about 2.5 times the loop's time to the loop's time, and
`sum([for …])` from 1.4 times to the same.  The answers, the output and its order are the
same as before; a step that could show the difference (one that prints while the next one
stops early, say) keeps its vector.

A comprehension of records walked once is not built either: `for p in [for y in v { P { a: y }
}] { t += p.a; }` reads each record as its turn builds it, and every turn builds it in the same
place.  On 1000 records an element went from about 420 ns to 80 ns interpreted (Python: about
45 ns) and from 21 ns to 1.3 ns compiled.  A comprehension of texts still builds its vector.

**A record literal inside a loop reuses its storage.**  `total += cost(P { x: i, y: 2 })` in a
loop, and a comprehension of records, now write each turn's record over the last one instead of
setting up its storage again: compiled, the call in that loop went from about 15 ns a turn
to 2 ns.  This holds for records
of numbers, booleans and characters; a record holding a text or a vector is built as before.

**A function answering a tuple from an `if` or `match` costs what a struct costs, compiled.**
`fn f(i: integer) -> (text, integer) { if … { ("ab", i) } else { ("abc", i) } }`, read as
`x = f(i); … x.0 … x.1` or destructured as `(s, n) = f(i)`, now builds its answer in the
caller's frame under `--native` and `--ship`, as an answer of a struct type already did,
instead of in a store record copied out again.  Reading by `x.0` / `x.1` went from 37 ns a
call to 3 ns; destructuring from 32 ns to 9 ns (the bound text is still copied).  The answers
are the same.

**A log message that calls a helper is not built below the log level.**  `log_info("{describe(p)}
{len(name)} {name.size()}")` is now skipped whole when the level drops it, where before only a
message of plain reads and arithmetic was: a function the message calls qualifies when it only
reads and formats — no loop, no recursion, nothing printed or written outside itself, nothing
that may report a fault.  A message calling anything else is built at every level, as before,
so what a program prints and logs does not depend on the level.

**A loop over a vector a record field holds is faster when interpreted.**
`vis = s.vis` followed by `vis[i]` in a loop, where nothing changes `s`, no longer copies the
vector and no longer reads `s.vis` again for every element: `vis` reads the field's vector in
place.  An element read went from about 53 ns to 41 ns.

**Reading a binary file value by value is about 12 times faster when interpreted.**
`f#read(2) as i16` in a loop looked the file's path up on disk before every read, although the
file was already open; it now does so once, when it opens the file.  On 20,000 two-byte reads
a read went from about 930 ns to 80 ns.

**Loading a checked image costs less.**  `store_load`'s check of a large file adds about a
fifth to the load, where it added up to half again; a small file is unchanged.

**Walking a tree through a function that answers its children is no longer quadratic.**  With
`fn kids(t: Tree) -> vector<Tree> { t.kids }`, the loop `for c in kids(t) { … }` copied the whole list,
and everything below it, at every node.  Where the caller only reads the answer, and nothing it runs
meanwhile can change what the list holds, the list is now read where it lies.  A function that builds its
answer of parts of its argument (`Bin { l, r } => [l, r]`, a comprehension, `a + b`) hands over a list
that says where each part lies, and nothing below a part is copied.  An item made in the function is
still a copy, and so is every item beside it (loft#3171).

**A second name for a record costs nothing where it is only read.**  `q = p` of a parameter or a local, and
`q = first(p)` of a function that answers a part of what it is given, copied the record and all it holds.
Where `q` is only read, and nothing that runs meanwhile can change what it was bound to, the record is now
read where it lies.  Everywhere else `q` is its own copy, as before (loft#3683).

**A file read out of a field has its own position.**  After `g = h.f`, a read through `h.f` moved `g` along, so the next read
of `g` skipped what the other had read.  Each copy of a file reads on from where it stands itself (loft#3707).

**A large program compiles faster.**  A function that changes a record with many fields no
longer re-checks every field against every element parameter, only the fields that can hold the
element.  The 200 files of the self-hosted front end went from about 16 to 12 minutes, the
front end alone from 276 to 201 seconds.

**A `hash` of small records takes about a third less memory, and fills faster.**  A table kept
room for a record beside every empty slot; it now keeps its records packed together, and a
table keyed by numbers keeps half as many bytes per slot.  A 100,000-record table went from
6 MB to 3 MB and fills about two fifths faster compiled; looking a key up in it is about an
eighth faster, removing by an integer key about a tenth, and walks a few percent.  Stores written by earlier releases load as before and are
saved in the new form.  A store saved by this release can't be read by an earlier one: that
release refuses it and says so, rather than reading it wrong.

**Arms that split a variant by its fields count together.**  `match s { Pin { c: Red } => 1, Pin { c: Green }
=> 2, Dot => 3 }` needs no `_` where `c` has those two values: enum and boolean fields count, as they
do in a tuple, and so do the fields and the tuples inside them, at any depth.  A value left out is named:
`missing: Pin { c: Green }`.

### Bug fixes

**A function value that takes a tuple of three members or more compiles with `--native`.**  `f = fn(t: (integer, integer,
integer)) -> integer { t.0 + t.2 }; f((1, 2, 3))` stopped with an error of the C compiler, as did such a function kept in a
list or given to `sort_by`; the interpreter ran it (loft#3805).

**An absent record written through a `&` link gives the place its default, and a warning.**  After `fn set(p: &P) {
p = find(k); }` with nothing found, the caller's record kept its old value, and nothing said so; so did a link to a list
element, a field or an enum with fields.  The place gets what `p = find(k)?` gives it, as a plain field does, and the
compiler warns (loft#3361).

**A record written whole through a link to another link arrives.**  `q = &p; q = made(5)`, with `p` a `&` parameter or a
link itself, left the caller's record as it was, and then read or freed a record that was gone (loft#3806).

**What a call finds in a list stays in that list when it is written through a link to a local.**  `l = &b; l = find(v, 0)`
made `b` the element itself: a later write to `b` changed the list, and the end of the function freed the list under its
caller.  `l = v[i]` past the end gave `{hp:0,t:null}`, where `b = v[i]` gives null (loft#3809).

**A function that answers a closure has the type it declares, whatever other closures its body makes.**  A function that
makes its answer and then another lambda was read as answering what the last lambda answers, and the program that called it
was refused (loft#3372).

**An app carries the files that a constant table names.**  With `FILES = ["levels/one.json", …];`, or the same names in
the fields of a table's records, the page, the Android app and the ESP app were built without them (loft#3363).

**A choice between something you hold and something just made is released once.**  `b = if c { find(k) ?? d } else { d }`
followed by `b = made(4)` freed a record twice, and so did a field given `if c { find(k) ?? S { … } } else { … }` and a function
that answers such a choice, whose caller could read another record (loft#3349, loft#3356, loft#3797, loft#3800).
`b: S? = if c { o.part } else { f = made(200); f }` read a wrong number (loft#3798), and a name given `if c { d } else { null }`
left its next record behind (loft#3799).  With an `operator drop`, a literal beside a part of a record ran its hook one pass
of the loop late (loft#3347).

**An enum with a second name that a closure captures is let go when the first name gets another variant.**  In
`e = A { n: 1 }; own = e; g = fn() { size(own) }; e = B { k: 7 }` one value stayed in memory each time; the answers were
right.  2026.12.0 left nothing.  Such a name is now checked as one declared with the enum's type: a first value that nothing
reads before the next one gets the `lost-write` warning (loft#3802).

**A captured value is released once when this run makes no closure over it.**  With `if build { g = fn() { size(e) } }` and
then another value for `e`, a run that skipped the `if` freed a value twice and stopped the program: for an enum with fields,
and for a struct whose closure goes into a field that another function fills too.  2026.12.0 did the same (loft#3801).

**A closure written again into a struct's field lets go of what the old one held.**  In `for i in 0..3 { h.f = fn() { p.n + i };
p = P { n: i }; }` every `P` that the replaced closures had captured stayed in memory, and two such writes one after the
other freed the value twice and stopped the program.  The `drop` of a captured struct ran twice where a later closure took
the place of the one that held it, in a local as well as in a field (loft#3736).

**A generic takes the tuple a function answers as it is written.**  `[1, 2].map(z)`, with `fn z(k: integer) -> (R?, integer)`,
was refused with a message that named one type twice, and so was `z` given to a generic of your own.  And `f: fn(T) -> (A, B)`
takes a function whose tuple holds a text or a record again; "cannot tell what A and B is" was the answer to both (#3712).

**A list that is replaced through a block or an arm releases its old items at once.**  After `v = { w }`, or
`v = if c { make() } else { w }`, the `drop` of the old items ran at the end of the function; it runs at the
statement, as after `v = w` (loft#3734).

**A link into an item that a null test proved can be written again.**  `if v[i] != null { t = &v[i].name; t = "w"; }` was
refused with "cannot change type from &text? to &text" (loft#3651).

**A function can return a record early and another one at the end, when each refers to something of its own.**  With
`struct Bag { doc: reference<Doc> }`, the function `a = made(1); b = made(2); if c { return a; } b` was refused, where
`if c { a } else { b }` was not (loft#3687).

**A list of functions takes every operation a list has.**  `f.insert(0, g)` put another function of the list in the new
place, `f.reverse()` mixed up the items or stopped the program, and a slice, `f[0] = f[2]!`, `f[0] = if c { g } else { h }`
and `[for … { g }]` stopped it too or did not compile.  They now move and write whole items, in a generic function too.
A function that captures something is still refused as an item of a list, as in `[g]`; for these forms that is now
said, where the program stopped or called with what was captured gone.  That holds for a choice with one such arm too,
`f[0] = if c { capturing } else { plain }`, also where that arm is never taken: store a plain function, or make the
choice where the function is called (loft#3737).

**A write into the list a call answers is reported.**  `add(list, 1)[0] = 50` writes a copy that nobody reads when `add`
answers its parameter, and nothing said so; `lost-write` now names it, as it does a field of an answered record.  The
way out is `-> &vector<integer>` where the caller is to reach the list.  Nothing is said of a function from another
file, which is compiled apart, or of a call through a function value (loft#3716).

**A `reference<D>` somewhere in the program no longer makes a `D?` field drop its value twice.**  After `h.own = make()` the `drop`
ran at once, while the field still held the value, and again at the end of `h`.  A recursive field did the same with a value that
had a name.  And `h.own = o.own` between two parameters is accepted again for a type with an `operator copy` (#3779).

**A choice between two literals can be given to a nullable field of a type with a `drop`.**  `h.own = if c { D { k: 1 } } else { D { k: 2 } }`
was refused with "cannot copy a member of the container", and `h.own = find() ?? D { k: 1 }` released the default twice (#3787).

**A generic function at a tuple type keeps and answers what it should.**  In `fn f<T>(v: &vector<T>, d: T)`, called for a
list of tuples, `v[1] = d` wrote garbage and `--native` refused it (loft#3758).  A name given an element, `x = v[0]!`, or a
tuple made of one, `t = (v[0]!, 1)`, showed what was written to the list later; it now keeps what it was given
(loft#3759).  The `null` arm of a `match` read as a tuple that is there (loft#3747), and a function that answers an element
or `null` freed it twice (loft#3748).

**A generic function over lists leaves the caller's list alone.**  `x = v[1]!; y = x; x = d` released the element in the
list, and the program stopped later because it was freed twice (loft#3766).  `match e { A { l } => { r = l; r }, … }` no longer
leaves a list behind on the interpreter (loft#3750).

**A field read straight out of a list that a call answers is read before the list ends.**  In `mk(1)[0]!.name` and
`(find(n) ?? mk(9))[0]!.id` the `drop` of the elements ran first, so a `drop` that changes its record changed the answer.
And `(find(n) ?? make(9)).items[0]!.id` never ran the `drop` of the record that was found (#3775).

**A sandboxed script calls a library function that carries no mark, when it does no harm.**  `pub fn plain(n: integer) ->
integer { n + 1 }` is called as it is, from any library.  One that writes into what it is handed, reaches a right the
profile does not grant, runs native code or has a loop without a bound is refused, and the message says which.

**A policy that names a generic function covers it for every type.**  A sandboxed function could not call a generic
function of its own program, nor a method that an enum's variants each have, or an overload chosen at run time, even
when the policy named that function or its whole file: the refusal spoke of a function nobody had written.  Each form
is judged like any other designated function, by what it does for that type (loft#3330).

**A sandboxed function can load a store through an `upgrade` routine.**  The routine fills its new record by writing
fields, and a sandboxed function may not write a field of a record it was given, so no such load was possible.  The
record `item` counts as the routine's own now.  The routine is still named in the policy, and it may not write
anything else; one that the program also calls itself is refused as before (loft#3331).

**A list taken with a default is a copy.**  With `x = v[0] ?? d` over a list of lists, a later write of `v[0]`
showed in `x`, and a write through `x` changed the list.  `x` now keeps what the line read, as `x = v[0]` does,
also in an arm and in a block (#3761).

**In a closure a pattern keeps what it matched.**  `f = fn() { if a is Lst { l } { a = Nope; … l … } }` read the new value of
`a` through `l`, also in a `match` and where a function with a `&` parameter writes `a` (#3770).

**A pattern inside an `is` keeps what it matched.**  In `if a is Sub { e } { if e is In { l } { a = Nope; … l … } }` the name `l`
showed the new value; inside a `match` it did not (#3769).

**A pattern capture keeps its value when a closure writes the variable.**  With `a = mk(); clear = fn() {
a = Nope; };`, `if a is Lst { l } { run(clear); … l … }` showed the emptied list: only a closure called by
its own name was seen.  Now `l` holds what the pattern matched however `clear` runs: handed to a function,
kept in a record's field, or called by another closure.  The same holds where the closure writes the same
variant again, `a = Lst { l: [9] }`, which showed `[9]` also when called by its name (#3777).

**A `par` body may read what its workers read.**  `o[k] = r` counted as a write of `k`, and a call of any closure as a
write of every value that some closure writes, so right programs were refused (#3335).

**A function may answer a tuple that is a member of another tuple.**  `t = ((1, p), 2); t.0` was refused with a
message that named the same type twice, where the tuple holds a record, a list or a text (#3762).

**A closure that writes a captured list whole writes the whole value.**  In `v = [9] + w` only the `[9]` was kept,
`v += [9] + v` added it twice, and `v = [3, 4].map(…)` left the list empty.  `v = w[1..]` was refused (#3327).  And `v = null` changed the closure's own
copy only; the function's `v` is null now too (#3328).

**A `return` inside the right side of a line leaves nothing behind.**  In `t += if stop { return 7 } else { f(t) }` and
`v == (if stop { return 7 } else { push(v) })` the copy of the old `t` or `v` stayed in memory; so it did for a
`break` and a `continue` there (#3324).

**A block that ends in the variable it is assigned to keeps its value.**  With `v = { v = D { id: 2 }; v }` the
`drop` of the new record ran at once and again at the end, a list was released while `v` still named it, and a
record that may be null stopped the interpreter.  Each value is released once (#3732).

**A list whose value may leave the statement runs each `drop` once.**  In `v = { if stop { return; } w }` and
`v += [maybe(k) ?? return 0]` the `drop` of an item ran twice: for the value that was being built and for the list
that took it.  The item now moves to the list (#3739, #3741).

**On Windows a debugger hears the answer to `quit`.**  The program wrote `D:quitting` and ended, and Windows took the
answer away with the connection.  The program now waits, for a second at most, until the other side has read it (#3774).

**`loft compat` holds each form of a name against its own twin.**  A library with two operators of one name on one
type, as `DateTime - DateTime` and `DateTime - Duration`, was told that it had broken what it had not touched; two
methods of one name had the same, and a function that gained a second form read as gone.  A form that is gone or
answers another type is still a break, and is named by its types: `DateTime.minus(DateTime, Duration)` (loft#3765).

**A used file without a `use` loads the library it names.**  A program without a `use` could write
`regex::…` or `line.matches(p)` and have the library loaded; the same lines in a file the program uses were
refused.  Both load now.  In a library package that holds for its own modules and for what its `loft.toml`
declares; another library is refused, and the message says to declare it.

**A library that loads by itself may start with a `use`.**  It was refused with "use statements must appear
before all definitions", so a program had to write the `use` itself.

**A function answers the same when it stands in a library.**  Moved from the program's own file to a file it
uses, a few functions were refused or answered otherwise: a `hash` field filled from a list that may hold
nulls, two functions of one name on the variants of an enum, `&` to a tuple, `c#break` in a function the loop
calls, an interface that extends one declared below it, and a default member that calls another member (#3709).

**A nullable record read into a tuple is looked up once.**  In `t = (3, ws[at(c, 0)])`, with `ws` a list of
records, `at` ran twice; so did a call in an `if`, a `??` or a block that stands there (#3723).

**A tail call beside an early `return` of a local record no longer fills the call stack.**  Such a function
stopped at 10 000 calls deep without a warning, also where it answers a struct enum or a tuple.  Now it
runs as a loop, or warns `tail-call-not-jumped` where it cannot (#3302).

**An arm of a `parallel` block may not write what is around it through a name that holds a function.**  After `h = push`,
`parallel { { h(1, c); } … }` stopped the interpreter and let the arms of a compiled program write one list at the
same time.  It is refused as `push(1, c)` is (loft#3725).

**A function that answers the list behind its `&` parameter answers a copy.**  After `fn add(c: &vector<integer>,
k: integer) -> vector<integer> { c += [k]; c }` and `s = add(list, 1)`, a write into `s` changed `list` too, in silence;
through a function value it also stopped with a store freed twice, and so did a record.  The answer is now a value of its
own, as it is for a parameter without `&`; a function that is to hand out the caller's own list says `-> &vector<integer>`
(loft#3716).

**A removal by key runs the path to its collection once.**  `e.ds[at(e, 0)]!.c[1] = null` called `at` twice, and where
the second call answered another index the removal looked in one collection for a record of another; a record that holds a
generator ran its key several times too (loft#3717).

**A name may hold the caller's closure on one path and one of its own on another.**  `n = f; if c { n = made(2); }`
released the closure the caller still had, or left the made one behind in memory; the same for a member of a tuple.  Each
closure the function makes now ends with the function, and the caller's is left alone.  Two names that hand such closures
on in a loop (`e = n; n = made(i)`) are refused, with what to write instead (loft#3374).

**Functions that call each other no longer leave their answers behind in memory.**  Where `a` holds what `b` answers and
returns it on one path only, and `b` may call `a`, each round left one record on the other path, also where one of them
answers a record it was given (loft#3710).

**Reading one member off a tuple literal runs the other members.**  `(f(), 5).1` answered `5` without calling `f`, in
silence.  The members are made left to right and then the one is read (loft#3317).

**A closure that a call answers and nothing takes is released once.**  `a = { mk(1); 6 }` released what the closure had
captured twice, and `(g(), mk(2)).1(3)`, which calls one on the spot, never did.

**A list literal whose calls add to the same list keeps its order.**  `v += [f(b), f(b)]`, where `v` is `b.nums` and `f`
adds to `b.nums`, put the first answer in before the second call ran, so the second saw it: `[5,100,2,100,4]` for
`[5,100,100,2,3]`.  All parts are worked out first now, for numbers and texts as they were for records.  A literal of
up to 32 calls is no longer built apart and copied, so leaving out `const` costs nothing there (loft#3745).

**A stack trace names a generic function as it was written.**  `stack_trace()`, a fault's list of calls and `loft profile`
showed the compiler's own name of its instance, such as `i_7integer_n_pick`; they say `pick`.

**A generator may yield the list a call answers.**  `yield numbers(1)`, with `numbers` answering a list of any type,
stopped the program with "a store was freed twice", or the walk read a list that was released already.  Each step has a
list of its own now (loft#3705).

**The list a generator yields runs the drop hooks of its items.**  They never ran, for a list by itself or in a tuple; each
runs once now, where the consumer's name for the list ends.  A list with such items that stands already, as in
`a = mk(1); yield a;`, is refused, as a record is: make the list at the `yield` (loft#3705).

**A tuple with a drop hook moves into a list or a field.**  `l += [t]`, `l = [t]`, `H { p: t }` and `h.p = t` were refused for a
tuple that holds a record with such a hook.  The tuple is handed on now, so reading `t` after it is refused; for a tuple with
a list of such records, where the hooks ran twice, that refusal is new (loft#3705).

**A generator left in an inner block runs the drop hooks of what it holds there.**  With `{ s = D { n: 1 }; yield s.n; }
yield 5;`, leaving the walk at the first `yield` released `s` without its hook; so did a walk inside the generator.  And
the interpreter now releases a text that such a generator holds in a tuple (loft#3713, loft#3714).

**A call to a library on a server that holds another layout of its types runs in the program.**  Loft warned that the
call runs in-process, and then stopped with a panic.  `LOFT_REQUIRE_PLACEMENT=1` refuses the program (loft#3608).

**A large source with many divisions compiles in less time.**  For each `/` and `%` the compiler looked up its line from
the first line of the source on, so the time grew with the square of the length: for a file of 20,000 lines with 4,000 of
them it takes 38 % fewer instructions now.

**`map` takes a callback that answers a record with a drop hook.**  `[1, 2].map(mk)` was refused where `mk` answers such
a record, although the answer is new.  It is handed on now, and its hook runs once (loft#3695).

**A list built from a generator keeps its records, and runs each hook once.**  `[for x in g() { D { n: x.n + 4 } }]` gave
a list of records whose fields were all zero when `D` has a drop hook, and `[for x in g() { x }]` ran each hook twice: at
the end of its turn and with the list (loft#3695, loft#3700).

**A generator may yield the tuple a call answers.**  `yield p(1)`, with `p` answering a tuple that holds a record, stopped
the program with "a store was freed twice" (loft#3701).

**A tuple taken with `#next`, and a list of tuples, run the drop hooks of their records.**  `t = c#next` never ran them.  For
`v = [(D { n: 1 }, 1)]` in a function that answers `v`, they ran in that function, while the caller still used the records.
They run once now, where the tuple or the list ends (loft#3702, loft#3703).

`insert` of a tuple that holds a hash leaves the elements it moves as they are.  `d.insert(0, (2, h))` emptied the hash of
the element behind the new one, and a second `insert` stopped the program (#3696).

A closure that ends in the name of a list a call filled no longer loses a list at every call.  `fn() -> vector<integer> {
r = f(3); r }` on one line kept one list per call until the memory limit stopped the program; so did a function that
fills such a list twice with a statement between (`r = f(3); n = len(r); r = f(n); r`) (#3692).

A function that stores the function it is given (`fn keep(f: fn() -> integer) { h = H { h: f }; … }`) can no longer be used
as a value, and a lambda cannot store one.  A call by name already refused a closure that captures; through a value
nothing did, and the closure was read after it had been released.  Call the function by its name, or store a closure that
calls it: `H { h: fn() -> integer { f() } }` (#3441).

A write to an element of a list behind a key goes to the element it named, whatever form the key has.
`g.nums[4]!.items[0]!.n = num(g, 4)`, where `num` inserts at `g.nums[i]!.items`, wrote to the element that had arrived at
0 unless both keys were the same literal.  It holds for a key in a variable, a computed one, a text, an enum or any other
key type, a compound key, and keys at two levels; a move of the list under another key changes nothing (#3690).

A tuple written into a list goes whole to the element its index named, also where making one of its members moves that
list.  `v.pairs[0] = (add_in_front(v), 7)` wrote both members to the element that had arrived at 0, or one member there
and the other to the right one (#3684).

A closure read out of a tuple keeps what it captured where a function answers it.  `t = (<closure>, 1); t.0` at the end of
a function, or `t.0` in one arm of an `if` or a `match`, let go of the captured values while the closure left with them,
so a later call read whatever had taken their place (#3441).

A tuple written into a place reached through a list or a key runs each index once. `v.rows[next(v)]![0] = (8, 9)`
ran `next` for every member, so the members of one tuple went to different elements; a tuple that is a field,
`v.rows[next(v)]!.at = (8, 9)`, did the same (#3681).

A record written into a place with a `!` in it finds its place before it makes its value.  `v.rows[i(v)]![j(v)] = made(v)`
called `made` first, so a `made` that changes what an index reads had its record written to another element.  An absent
`v.rows[i(v)]!` now stops the program before `made` runs, and the same holds for `v.o!.p = made(v)` and
`v.hash[key(v)]!.p = made(v)` (#3316).

A loop over a part of an element of a list that has no name runs the drop hooks of that list: `for x in f()[0]!.l { … }`,
also for `f()!`, `f() ?? g()`, a block and a function value in place of `f()`.  No hook ran before.  Behind an `if` or a
`match`, `(if c { f() } else { g() })[0]!.l`, the interpreter stopped with "Store access out of bounds" (#3287).

A lambda that returns a call's list early and ends in a value without `return` compiles:
`fn(c: boolean) -> vector<integer> { if c { return f(1); } f(3) }` stopped the compiler with "H5 two-pass contract" (#3319).

A write into a copy that nothing reads again is reported (`lost-write`) also when a later statement holds a loop inside
an expression.  `for x in e.ds { cut(e); x.n += 10; }`, with a `cut` that removes two elements, was silent when
`println("{[for d in e.ds { d.n }]}")` came after it.  The walk itself still loses that write (#3649).

Two generic functions that call each other and answer their own value compile for a text again:
`fn a<T>(v: T, d: integer) -> T { if d > 0 { return b(v, d - 1); } v }` with a `b` that calls `a` stopped the compiler
when `T` was `text` (#3658).

**A name whose block ended takes any type again, also when it was written with one.**  After `{ v: integer = 1; }` a
`v = "a"` in a later block was refused with *"Variable 'v' cannot change type"*, and so was a list of another kind.  The
later one is a variable of its own, as it was already for a name bound without a type (loft#3661).

**A link can name a place below an element read with `!`.**  `r = &e.ds[0]!.c[1]!` and `n = &e.ds[0]!.id` were refused as
"not an addressable operand"; they link the field, and stop the program where the element is missing (loft#3532).

**A function can answer a field behind an optional field.**  `fn one(h: H) -> &integer { h.one!.v }` was refused as "a
temporary or computed value", with the `!` and without it; it answers the field.  Where the optional field is missing and no
`!` stands there, a read gives null and a write goes nowhere, as for a missing element (loft#3697).

**A function that answers a place read with `!` answers that place.**  With
`fn second(h: H) -> &integer { h.l[1]! }`, `second(h) = 9` wrote into another field of `h`; it writes the element now, as
without the `!`.  The same holds for a text, a float, a field of `h.r[i]!` and `h.o!` (loft#3580).

**A `for` directly over a `filter` or `map` reads items that are tuples.**  `for t in v.filter(|y| { y.1 > 0 })` over
a list of tuples stopped in a panic or gave garbage, with `--native` the program was refused, and the same held for a
`map` that answers a tuple, for the two behind one another and in a comprehension.  A tuple that holds a tuple with a
text, a list or a record can now be an item of a generator as well (loft#3688).

**A generator left early releases what its tuples hold.**  When a walk stops before the generator has ended, a record or
a list inside a tuple the generator had at that moment stayed in memory, and its `operator drop` did not run.

**A list built from a slice of itself in a loop keeps its items.**  `v = [for t in v[0..len(v) - 1] { t }]` inside a
loop gave an empty list from the second round on, with any form of slice, and said nothing (loft#3665).

**A list joined with itself in an arm or a block in a loop keeps its items.**  `g = if c { [8] } else { g + [i] }` left
only the items joined last from the second round on, and so did the same in a `match` arm, in `{ g + [i] }`, with
the list last and with a slice of it.  The plain `g = g + [i]` was right (loft#3679).

**A guarded arm covers none of its variants.**  In `match c { Red | Blue if x => 1, Red => 2, Green => 3 }` the guard
can say no for `Blue`, which then has no arm.  The match compiled and answered null; it is refused now, with
`missing: Blue`, as it always was for `Red`.  Add an arm for the variant, or `_ =>` (loft#3680).

**An arm that can never run is reported for every kind of value.**  `unreachable-match-arm` was given for a repeated
variant only.  It is given now for a number, text, character, boolean, decimal or `null` an earlier arm already
takes, a value or range inside an earlier range, and the same in a tuple, a record or a variant's fields.  The
message names the pattern: `an earlier arm already takes `2..=4`` (loft#3669).

**The answer of `f(x) is A | B` can be stored.**  A test for several variants was right in a condition, and
wrong where its answer was bound or stored while the value tested was a call or an item: `ok = false;
ok = f(x) is A | B` stayed `false`, a list got `null`, and a new local stopped the compiler (loft#3691).

**A list taken out of a field and cut to a part leaves the field alone.**  After
`cut = way.steps`, the line `cut = cut[1..2]` also shortened `way.steps`, and
`cut += way.steps[1..2]` also lengthened it, with no message.  Both now change only `cut`, as every
other write of it did (loft#3682).

**A function value's answer keeps the records it refers to.**  `g = fn(q: integer) -> Bag { lit(q) }; b = g(2);` read a
released record through a `reference<T>` that the answer holds into itself; it gives what `b = lit(2)` gives now
(loft#3603).

**An answer copied into a field or an element keeps the records it refers to.**  With a `reference<T>` that a function's
answer holds into itself, `o.b = lit(1); println("{o.b.h.doc.n}")` read a released record, and so did `o[0] = lit(1)` and
`l = [lit(1)]`, or a part of an answer in an `if` (`if q { v = lit(1).h; }`), or an answer with a default
(`if q { o.b = f(0) ?? lit(2); }`), or that of a function which may hand back its argument.  They read the record that the answer
holds now (loft#3603).

**A copy of an answer out of an inner block is accepted whatever made the answer.**  `b = lit(0); if q { c = f(2); b = c; }`
was refused where `f` is a function value, and where the answer comes from a choice or a `??`, and accepted for a function
called by its name.  `c` gets one value only, so the record that `b` refers to is kept for all of them (loft#3603).

**A long chain of `else if` runs interpreted as it does compiled.**  From 1,000 arms on the interpreter
stopped with an internal error; the compiler refuses such a chain past 1,200.

**A function that answers a list inside a member of its argument answers a copy.**  Where two structs
contain each other (`struct Bx { inn: In }`, `struct In { ps: vector<integer>, up: Bx? }`),
`fn f(b: Bx) -> vector<integer> { b.inn.ps }` handed up the list of `b` itself, and an append to the answer
changed `b`.  So did `t.h[3]?.ps` out of a hash, and `(o ?? d).inn.ps`; with an `if` in that place a list could
be released twice, which stopped the program (loft#3660).

**A part of a list's element that a pattern captured keeps the value it matched when the list moves.**  In
`if ds[0]!.s is Box { c } { ds += […]; … }`, with a `!` in the subject, `c` went on naming the room the list had: it read
an empty list or other records' bytes, and a write through it afterwards changed them.  So did a `match` whose arm calls a
function that moves the list.  `c` is a copy from the move on now, as it was without the `!`.  A statement that both moves the
list and writes through the capture, `c += [grow(e)]` or `r.l = grow(e)`, reaches the element the pattern found, as
`e.ds[0].l += [grow(e)]` does; where `grow` takes that element out of the list the write goes nowhere and `c` keeps what
it matched (loft#3533).  A link names that place too: `r = &c[grow(e)]!`, and `l = &e.ds[0].c[grow(e)].vs` to a whole
list, which led to the element that stands at the old position.

**A record a call answers, written over an element of a linked group behind a key that moves the list, is released once.**
`e.ds[0]!.c[front(e, 0)] = mkr(3, 9)`, where `D` holds `c` beside a hash of the same records, wrote the right record and then
released the one of the call a second time, which stopped the compiled program with *"a store was freed twice"*.

**A page built a second time keeps the fonts and files of its libraries.**  `--html` on an unchanged program left out
what a library declares with `[[font]]` and `[[embed]]`, and said nothing; the first build had them (loft#3662).

**A closure made through a function value keeps the closure it was given.**  With `w` a parameter that holds a function,
`for i in 0..3 { f = made(i); a = w(f) }` released `f` at the end of each pass although `a` still called it, and `a()`
answered from another value's memory with no message.  The same held for a `w` that a call answers.  `a = h.w(5)`, `w` a
function in a struct's field, never released its closure (#3441).
The same goes for an `f` that ends with an `if`, a `match` arm or a plain block, and for `a = if c { f = made(4); w(f) } else { … }`.
Two forms still answer wrong: an `f` that a function value made and that is read again after `w(f)`, and a named `f`
whose captured value has a `drop` hook.  Bind `f` first, beside `a`, ahead of the loop or the block.

A function that calls itself with `return f(…)` and answers a part of a parameter compiles again when it has a local
with an `operator drop` that holds a stored `reference<T>`.  It stopped with "Incorrect var __ret_1" (loft#3655).

**A copy keeps its value when the original is written through an enum or a function.**  After `t = p`, a
call that wrote the record `p` names could change `t` too, when it reached the record inside an enum's
variant, through a function that had captured it, or through an argument written as an `if` or a `match`.
The item of a `for` over `list.filter(…)` or over a generator of your own changed the same way
(loft#3639).

**A copy keeps its value when a part of the original is written through another name.**  After `t = a`, a
write to a record inside `a`, to one of its lists or through a `&` link to one of its fields could change
`t` too, when that part had a name of its own (`i.k = 5`, then `t.inner.k`).  The item of a `for` over
`list.filter(…)` or over a generator of your own changed the same way (loft#3686).

**In a compiled program, a copy that steps into its own child stays a copy.**  After
`t = r; t = t.kids[0];` a later write to `r` was read through `t` (loft#3640).

**A struct with a closure, named and then written over another one, releases each closure once.**  With
`z = made(8); h.k = z`, where `h.k` held a closure already, the new closure was released by `z` and again by `h`, and the
hook of what it captured ran twice (loft#3565).  Where the function built `z` itself, the interpreter did not release what
the replaced closure had captured (loft#3470).  Both also under an `if` and in a loop.

**A write into a constant is refused in every spelling.**  With `ROWS = [P { n: 1 }]` at the top of a file,
`ROWS[0]!.n = 9`, `PRIMES.remove(0)`, `ROWS.sort_by(…)`, `for e in ROWS { e.n = 9 }` and
`match ROWS[0]! { p: _ => { p.n = 9; } }` compiled, and a compiled program
then changed the constant for everything that read it later.  Each is now refused when the program is built, as
`ROWS[0].n = 9` was; bind the constant to a local first (`v = ROWS`), which copies, and write that.  A function value
that writes its parameter (`f(ROWS[0]!)`) gets a copy, as a function called by name does (#3631).

**A record chosen between two calls is released once.**  `[for x in l { if k { made(x) } else { kept(x) } }]` never
released the records of a `kept` that answers its argument on one path and a new record on another, and a name given such
a choice twice released one twice, which stopped the program.  A choice of which one arm is such a call, given to a name
that gets a new record later, to a member of a tuple or to an argument in a tuple, never released it either (loft#3643).

**A name that is given a new record releases the old one once.**  `q = if k { f(x) } else { f(x) }` and then `q = f(x)` in
a loop stopped the program with "a store was freed twice" where `f` stands on a circle of calls; with a literal as the
new value in one arm of an `if`, a record stayed behind (loft#3647).

**A payload enum that a function value answers in a choice is released once.**  `q = if k { f(x) } else { f(x) }`, where
`f` is a local holding a function, and then a second value for `q`, stopped the program with "a store was freed twice"
(loft#3646).

**A value bound with a plain name keeps its value where a closure or a drop hook writes the place.**  After
`x = s.items[0]!`, a function that wrote `s` through a closure it made itself changed `x` along (loft#3630), and so did
an `operator drop` that calls a closure, at the end of a block or in a function that was handed `s` (loft#3627).  And
such a value is copied less often: a call that only keeps a function value, or hands it on, costs no copy.
The same holds where the called function hands the place on under another name, a link, a loop's variable or a
pattern's capture, or to a function that takes it with `&`, and where a closure writes through a link it captured.
The list or the record a call answered, and the item of a generator, keep what they held too (loft#3636).

**An assignment that is left writes nothing.**  `v += [x, if x == 3 { continue; } else { 9 }]` left a lone 3 in
`v`, and `break`, `return` and `?? continue` did the same, in a text, a list, a record, a tuple and a keyed list, with
`=` and with `+=`.  `t = "<{x}{y ?? continue}>"` left half a text, and `v = f(x) ?? continue` an empty list.  The
place keeps what it held now (loft#3604).

**A list or record that a local builds reaches its place only where the assignment runs.**  In
`l = [1, 2]; if ready { s.v = l; }` the list could already be in `s.v` when `ready` was false (loft#3606), and a read
of `s.v` between the two saw the new list instead of the old one (loft#3612).

A call that answers a tuple, in a loop, with an argument that ends the round (`(a, l) = pair(x, if x == 3 { continue; }
else { 9 })`), ended the interpreted program with "a store was freed twice". It runs now.

**A `return` inside a value gives the caller a copy in a generic function too.**  In `fn pick<T>(…) -> T` the line
`z = if done { return b; } else { a };` handed up `b` itself, and a program with a list or a record crashed or
released it twice.  A name that a `match` or an `if` writes in a loop, with an arm that ends in `continue` or
`break`, was released twice as well (`z = match x { 3 => { continue; }, _ => a };`).

**A block may open with a declaration where a record is expected.**  `p: P = { t: P = make(); t }` was refused with
"Unknown field P.t".

**A loop over a key range reads its source once.**  `for p in made().a[1..9] { … }` called `made` again at
every step, and `v[i]!.a[1..9]` went on in another collection when the loop's body changed `i`.  The same
held for a partial key, `rev(…)`, a comprehension and a loop in a format string.  A closure in such a loop
that keeps an element of a call's answer is now refused where the answer has an `operator drop`, as it was
for a loop over the whole collection: put the answer in a variable first (#3281).

**A loop over a `sorted` or an `index` in what a `!` holds no longer ends the program.**
`for c in maybe(1)!.a { … }` stopped with "a store was freed twice" (#3283).


**A list chosen beside a call through a function value is freed once.**  `a = if c { [E { k: 5 }] } else { f(p) }`, with
`f` a function value that answers its `&` argument, released `p`'s list with `a`, and a later write to `p` could show in
`a`.  `a` has a list of its own now, as where the function is called by its name (loft#3624).

**`x is Variant { field }` reads the fields a library shows, as `match` does.**  A field that is not `pub` in its
library is refused there too (loft#3609).  A program that read one asks the library's functions for the value
(`v.as_number()`), or the library declares the field `pub`.

**A choice between closures in a loop leaves none behind.**  A local that a loop gives `if c { h(i) } else { f }`, with
`h` a function value, no longer leaves a closure of each pass in memory.

**A link that may name either of two lists of one struct writes both of them and their index.**  After
`w = &s.es; if c { w = &s.more; }`, with a hash of the same records beside the lists, `w.remove(i)`,
`w.insert(i, r)`, `w[i] = r`, `w[i] = null`, a `#remove` in a walk, `w += other` and `w = []` changed one list
and left the other, or the hash, as it was.  Every list and the hash follow now, and `i` is a place in the list
`w` names.  A function that is handed `w` and a closure that captured it do the same.  Also,
`w = [r] + w` filed the records of the list in the hash twice, with a link to one list as well (loft#3591).

**A list handed on by one function to another comes back once.**  `fn copy(o: vector<A>) -> vector<A> { l = o;
either(l, l) }`, where `either` answers one of its parameters from a `return`, gave every element twice, or no element
where the answer was a list made in `copy`.  Functions that call each other in a circle did the same.  Nothing was
reported (loft#3586).

**A record answered through functions that call each other is not freed under its owner.**  A function that answers its
parameter by way of one declared below it, which calls back, was taken to answer a new record.  Its caller freed that
record, and the list it came from then showed another value, or the program stopped with "a store was freed twice"
(loft#3582).

**A value given to a local after its first one moved away runs its `operator drop`.**  After `h = Holder { lock: a };` a new
value for `a` inside an `if`, a `match`, a block or a loop was never dropped, so a lock or a file stayed taken without a
word.  The hook runs now when the function ends, or when the next value replaces it, on exactly the paths that made the
value; it is the same for a value that moved into a list, a tuple, a variant or another local (loft#3605).

**A record with an `operator drop` and a closure in a field, made in an inner block, leaves what the closure captured to
the function.**  In `{ gd = Guard { g: fn() { … s.n … }, … }; }` the end of the block released `s` along with `gd`, so the
function read a released record after it, and released it again at its own end (loft#3629).  Such a struct
handed to a function that copies it was released twice in the same way (loft#3628).

**A list built by a walk ends what it walked before the next statement.**  `v = [for x in rows() { x.id }]` ran the
`operator drop` of each row when the function ended, so a file or a lock stayed open longer than the program says; the
same walk as a `for` statement was right.  Now both end the rows once the walk is done, also in an arm of an `if` and
over a part of an answer, `made().rows[0..2]` (loft#3301).

**A function answers the value it had before its `operator drop` hooks run.**  With `operator drop(self: Mark) {
self.s.one.n = 77; }`, this program printed `77 77` and prints `1 77` now:

```loft
fn first(s: Shelf) -> Item { m = Mark { s: s }; assert(m.s.one.n == 1, ""); s.one }
fn main() { s = Shelf { one: Item { n: 1 } }; x = first(s); println("{x.n} {s.one.n}"); }
```

The caller read what the hook had written after the answer was given; `x = s.one; x` at the end of `first` always gave
`1`.  It holds for a record, an enum value and a `T?`, also from an early `return` and through a function that hands the
answer on.  A `text` answered straight from a field still shows the hook's write: name it first, `t = s.name; t`
(loft#3632).

**A function may name a record with an `operator drop` and a closure in a field before it answers it.**  In
`fn make() -> Guard { s = Shelf { … }; gd = Guard { g: fn() { … s.n … }, … }; gd }` the function released `s` although the
closure took it along, and the caller released it again.  It showed only for some numbers of locals in the function
(loft#3642).

**A list appended to the hash of an absent record goes nowhere in the interpreter too.**  `e.k[7].h += q` and
`e.k[7].h = q`, with no record 7, stopped the interpreter; a compiled program went on (loft#3581).

**A record written below a call runs that call once, and first.**  In `rows(c)[at(c)] = made(c)`, `person(c).home =
made(c)` and the same with a value that may be absent, `made` ran before `rows` and `person`; a tuple written into an
element ran them once for each member; `rows(c) += [made(c)]` ran `rows` twice.  All run from left to right now, each
part once, on both backends.  Through a function that answers a link this holds where the value moves no list
(loft#3592).

**A list written into an element below a call releases the call's answer once.**  `people().names[1] = ["Ann"]` and
`people().names[1]! += ["Ann"]` released the answer twice, and in a loop the next write could land in released room.
An append to a list in a tuple below a call, `pairs()[1]!.1 += [9]`, runs the call once (loft#3600).

**A function that answers a list sees the element it is given, not a copy.**  With `def` answering a link, `def(e,
0).list[1]!` handed to a function that answers a list was copied first, and so was a `&` link to it: a write to the
element by another name was not seen in the function.  A function that answers a number was right (loft#3626).  The
copy was of the whole record, so such a call is faster as well.

**A length reads what was appended to a captured list.**  In `match s.nodes[0] { N { xs } => { add(s); xs += [7]; len(xs) } }`,
where `add` moves the list `xs` lies in, the warning `lost-write` said that nothing reads `xs` after the append, so a
build that refuses warnings refused a right program.

**A write through a link to a link is not called lost.**  `a = &v; c = &a; c[0] = 1` writes `v`, and got the
warning `lost-write` all the same, so a build that refuses warnings refused it.  The same held for a link to a
`value struct`: `q = &s.h; q.t += "?"` (loft#3446).

**An index outside a list is reported once, and not where you ask for it.**  `v[9]` was reported twice where the
records of the list belong to a hash or an index as well, and in a list of an enum with fields.  A read that the
program tests, `x = v[9]; if x == null { … }`, was reported there too, and in a library function that answers a text
(loft#3517, loft#3518, loft#3519).

**A number that does not fit the list a `[for …]` fills takes the element's default.**  With `n = 300`,
`m: vector<i8> = [for i in 0..2 { n + i }]` stored `[-128,-128]`, a `vector<u32>` took -5 as 4294967291, and an
`i32` list lost the high part of each number.  They hold `[0,0]` now, and null in an `i32` list, as `x += n`
does, in a local, a field, `+=`, an argument and an answer; the compiler says so with the advice
`narrow-fallback`, and a log names each number.  A fallback in the body is used:
`[for i in 0..2 { (n + i) ?? 7 }]` gave `[0,0]` and gives `[7,7]`.  `s.m = [for …] else { … }` and
`s.m = other else { … }` were refused; the `else` runs when a number did not fit or when there is no such
place (loft#3575).

**A loop between two constants proves its variable.**  `for i in 0..10` counts from 0 to 9, so `v += [i]` into a
`vector<u8>` and `x: u8 = i` compile, and `[for i in 0..10 { i }]` gives no advice.  They were refused, or
advised about, as for any `integer`.  Where the body writes the variable (`i += 300`) they still are (loft#3575).

**A list keeps its own length where its source holds another `[for …]`.**  `[for x in more([for j in 0..3 { j }]) { 5 }]`
had three items whatever `more` answered: the outer list took the inner range for its own (loft#3601).

**An element outside a list of an enum with fields counts as absent.**  `if v[9] { … }`, `!v[9]` and a `match` with
a `null` arm took it for a value that is there (loft#3519).

**Editing a library file no longer makes a right program refused.**  A module that names a type of the file that loads
it (`pub use inner::*;`) ran the first time, and after an edit of the library `--native` answered `Undefined type …` at
every run (loft#3598).

**What a build says, it says once.**  A package that needs a newer loft was also called not found, after four times the
real reason (loft#3595), and a program with a function the C backend refuses could say each of its warnings twice
(loft#3594).

**A library file keeps its warnings after you edit it.**  In a program without a `loft.toml`, the build after an edit of
a file it imports said none of that file's warnings, and neither did any later `--native` run (loft#3590).

**A changed copy of a list leaves the list it was copied from alone, also where the answer of the
change is not used.**  In a function that copies its parameter, `v = list; v.remove(0);` took the
element out of the caller's list, and so did a call of a function that changes `v` through a `&`
parameter, when nothing read its answer (#3602).

**A record literal reads the old value of the place it replaces.**  `q = Arm { t: q.f, f: q.t }` gave two
empty fields, and nothing said so, where a field is typed `R?` or as an enum whose variants carry fields;
an element (`v[0] = Arm { t: v[0]!.f, … }`) lost them alike (#3278).

**A bracket too many in a `match` no longer hangs the compiler.**  `match n { 1 => 2 ] }` took
memory until none was left; it is refused at the bracket now.  And `x = [null]`, a list of only
`null` without a type, was refused with *"Expect token ;"*; the message now asks for the type, as in
`x: vector<integer?> = [null]` (loft#3596).

**A write into the answer of a call runs the call first again.**  In `mk(c)[at(c)] = grow(c)` the index and the value
ran before `mk` where one of them lengthened a list, on both backends.  It runs from left to right now, each part
once, also for a literal, a comprehension or a slice.  For a choice it decided which list was written:
`(if c.log == "" { c.ks } else { c.ms })[i(c)] = grow(c)` took the branch that held after `i` had run.

**A program that uses `engine_host` builds as a page.**  `loft --html` refused it and called the
wasm toolchain incomplete.  `run_local` and `run_client` now run in a page as they do on a native
seat, with `client_send`, `post` and `http_fetch`; a program that listens is told that a page cannot
be connected to (loft#3476).

**The name of an argument takes part in which function a call reaches.**  With `fn f(a: integer)` and
`fn f(a: integer, b: integer)`, `f(1, b: 4)` was refused with *"Unknown parameter 'b'"*, and `f(a: 3)` beside an
`f(s: text)` was called ambiguous.  Each named argument is now held against the parameter it names, for a method
too (loft#3462).

**What a call answers by `&` is copied by a plain `a = f(n.es)`, whatever was given to it.**  Where `f` takes a list or
a record by `&` and answers that link, a variable was copied and a field was shared: a write to `a` changed `n`, in
silence.  Write `a = &f(x)` where the link is wanted (loft#3567).

**A list written in parts reaches the hash beside it.**  In a struct whose list and hash share their records,
`b.v = [x] + more` put `x` in the hash twice.  In a struct literal, `Box { h: [], v: [x] + more }` put only `x` in the
hash, and `v: [for …]` put nothing there.  The hash now holds each record of the list once (loft#3549).

**A list is read before the value made from it is written, whatever holds it.**  With `u` a variant that holds
`[1, 2, 3]`, `u.w = [9] + u.w` gave `[9, 9]` and `u.w += [for x in u.w { … }]` never ended; a list in a tuple
member's record, and `q.rs[i]!.w = [9] + q.rs[0]!.w`, lost their values the same way (loft#3560).

**The count of `[x; n]` may read the list it goes into.**  `v += [7; len(v)]` ended the function there, without a
word (loft#3561).

**`[x; n]` works for a record type that a hash also holds.**  It made one record and left the rest of the list
pointing at nothing, and a program built with `--native` was refused.  In a list that shares its records with a hash,
the copies now reach the hash as well (loft#3562).

**A field of one variant is asked for through a tuple too.**  `t.0.n`, where `n` belongs to another variant than the
one `t.0` holds, read the bytes that stood there, and a write changed them.  It now answers `null` and ignores the
write, as it does for a variable (loft#3563).

**A closure in a field of an enum keeps what it captured.**  It answered a wrong value where the field stood before a
number, where another variant had a function in the same place, and after the value was copied.  Two functions that
stored a closure over the same name in one field released its list twice (loft#3522, loft#3523, loft#3527).

**A list handed on by a generic function, or by a method that variants define, is released once.**  `fn f<T>(v: T) ->
vector<T> { g(v) }` and a variant's method used in place stopped the program or read released memory
(loft#3511, loft#3431).

**A generic function may answer a list of a type declared below it.**  Called in a format string it was not run, and a
default that a generic struct computes had to stand above its use (loft#3510).

**A program builds a second time as it did the first.**  A changed program that calls a generic library function over a
number stopped the compiler, one that imports it with `*` was told the function is unknown, and one that calls a
library's method of a variant did not link after a build with `LOFT_DENY_WARNINGS=1` (loft#3506, loft#3515, loft#3493).

**A function that is handed a list writes the hash beside it too.**  `add(s.es, 2)`, where `es` shares its records with
a hash, an index or a sorted list of the same struct, wrote the list alone, and `s.by[2]` read null.  Every member is
kept now, whatever the function does: add, insert, remove, sort, replace the list, or hand it on.  It holds for a method,
a generic function and a function of a library as well (loft#3466).

**A write to a list that shares its records with a hash works its path out once.**  With `rs: vector<R>` and
`h: hash<R[a]>` in one struct, `pick(e, 0).rs.clear()` and `pick(e, 0).h[2] = null` called `pick` twice, and it is
called once now.  A call in the index, the key or the value that is itself handed a record or a list can still
make the path run again.  And `x#remove` in a loop over `pick(e, 0).rs` takes the record out of every member; a
`sorted` one kept it.

**A list a function hands on is released wherever its answer goes.**  With
`fn names(j: JsonValue) -> vector<text> { j.keys() }`, each `h.ks = names(j)`, `t = (names(j), 1)` and
`v = if c { names(j) } else { [] }` left a list behind, and a long loop ended in `store table exhausted`.  So did
a function that answers such a list from an arm, a `match` or a call of itself (loft#3540).

**A list appended to nothing is no longer lost.**  Where a member of a tuple held `null`, `t.0 += [7]` left it
`null`, and where a local did, `x = [7]; v += x` did the same.  Each now starts from an empty list (loft#3473, loft#3501).

**A list written to a tuple's member that held `null` is released once.**  `t.0 = [7]` stopped the program,
and so did `(a, b) = f()` where `f` answers a list that may be absent (loft#3474, loft#3505).

**Lists joined with `+` are appended to a tuple's member once.**  `t.0 += [7] + [8]` on `[1]` gave
`[1,7,1,7,8]` (loft#3503).

**A hash, index or sorted list in a tuple takes what is written to it.**  `t.0 = [L { n: 7 }]` left it empty,
or stopped the program, and records appended from a name or a `[for …]` were lost (loft#3504).

**A record chosen by an `if` is there after `??`.**  `y = (if c { R { id: 1 } } else { null }) ?? R { id: 5 }`
warned at `y.id` that `y` may be absent, which it cannot be (loft#3492).  So did `?? return`, `?? break` and
`?? continue` (loft#3529).

**An arm that writes `null` in its tuple goes beside a call in any order.**  `if c { pair() } else { (null, 5) }`
was refused where `pair` answers a tuple with a record, a text or a list there; with the arms the other
way round it was accepted.  The member may be absent now, whichever arm comes first (loft#3486).

**A tuple a call answers goes where a member may be absent.**  With `fn mk() -> (Leaf, integer)`, a
function declared `-> (Leaf?, integer)` could not answer `mk()`, and `t: (Leaf?, integer) = mk()` was
refused too, while the written tuple `(Leaf { n: 1 }, 2)` was accepted in both places.  The call's
tuple goes in as well now: answered, bound, passed, put in a list or written into a field.  Two
things that went wrong beside it are cured: a record with an `operator drop` in a tuple whose number
was widened (`t: (Res, float) = make()`) ran its hook twice, and a generic answering `(T?, T, integer)`
from a call that answers `(T, T, integer)` gave wrong values (loft#3524).

**A tuple written from its own members swaps them.**  `b.t = (b.t.1, b.t.0)` on `(1, 2)` gave `(2, 2)`:
each member was stored before the next was read, in a field, a list element and a nested tuple, and also
where a link, a call or a closure read the place.  The right side is evaluated whole first now
(loft#3530).

**An enum value in a stored tuple can be made absent.**  With `t: (Shape?, integer)` as a field,
`b.t = (null, 7)` and `b.t.0 = null` left the shape that stood there, and so did any other value that was
absent; in a loop, `(v[i], i)` with an absent element gave the shape of the round before.  The place holds
`null` now (loft#3534).

**A tuple written whole through a link goes to the place the link names.**  After `e = &v[0]`, or a link to a
tuple field, `e = (9, 2)` wrote over the start of the list's memory: the values were wrong, or the program
stopped (loft#3548).

**A tuple with a list goes into a list element when compiled too.**  `v[0] = ([9], 2)` was refused by the
compiled program alone, and a hash there left its memory behind when interpreted (loft#3535).

**A generic writes a tuple through its `&` list.**  `fn put<T>(v: &vector<(T, integer)>, x: T) { v[0] = (x, 2); }`
was refused with "Parameter 'v' has & but is never modified", and so was a tuple written to a field of a
generic struct, `b.t = (x, 2)` (loft#3536).

**A generic's list of tuples takes a member that may be absent.**  `fn mk<T>(x: T) -> vector<(T?, integer)> {
[(x, 2)] }` was refused, while the same function written for one type was accepted (loft#3537).

**A tuple with a record in it keeps its numbers where the widths differ.**  A function's `(u8, u16, L)` that
went into an `(integer, integer, L)` gave wrong numbers, and 300 went into a `u8` as 44 without a word.  The
first is right now, and the second is refused, as it was for a tuple of only numbers (loft#3556).

**A list built from another list's tuples leaves them there.**  `w: vector<(integer, float)> = [for x in v { x }]`
over a list of `(integer, integer)` gave the right numbers and then stopped with an error, and with a filter it
crashed (loft#3557).

**The prompt takes the names a file takes.**  `struct Other { z: integer }` was refused at the prompt because
the standard library has an enum variant of that name, while a file accepts it.  Your own names go first now,
as in a file (loft#3516).

**A program with a type named as one of the library's can be changed while it runs.**  With
`LOFT_LIVE_RELOAD=1` and a `struct File` of your own, the program said that the name was taken and then
watched nothing.  An edit is taken over now, as in any other program (loft#3516).

**A mistake at the prompt changes nothing.**  A declaration that was refused still left its marks: a method
with a typo could not be written again, and a second `struct` of the same name gave the first one its fields.
What was declared before stays as it was now, and you can correct the mistake (loft#3543).

**The prompt answers a method of a library's record.**  `b.big()` printed nothing where `b` is a library's
record with a private field.  It prints the answer now (loft#3544).

**A slice that nothing reads is warned about.**  `e.v[0..1];` as a statement of its own stopped the compiler.
It now runs, and gives the warning that other unused values give (loft#3477).

**A `null` in a tuple with nothing to say its type is an error.**  `t = (null, 5)` was accepted and stopped the
compiler later.  Give the tuple a type: `t: (integer?, integer) = (null, 5)` (loft#3489).

**The filter of a loop can take the fields of a variant, and braces that are taken as fields say so.**
`for d in shapes if d is Dot { r } { total += r; }` and `[for d in shapes if d is Dot { r } { r * 2 }]` stopped the
compiler, and so did `[for d in shapes if d is Dot { d }]`, where the braces name fields of `Dot` and no body is
left.  The first two answer now, and the last is an error that says what to write: `if (d is Dot) { d }`
(loft#3400).

**What a condition proves is known behind its later tests, and in the body of a loop it filters.**
`if a is Hold && a.sum == 1 && a.log == "x"`, `if n > 0 && d != 0 && 8 / d > 1` and `[for a in l if a is Hold { a.log }]`
read what they have just checked, and were warned about all the same.  And the body of a comprehension that
sets a checked name to null, and reads it again in its next round, is now warned about, as in a `for`
(loft#3404).

**A tuple in a local keeps its members when the function's answer may be absent in one.**  `t = ("b", 2); t` in a
function `-> (text?, integer)` answered `(null, 4)`: the tuple was written by the local's type, not the declared
one.  The same held for `return t`, and for a record or a list as the member (loft#3479).

**The arms of a `match` may write a tuple beside a call that answers one.**  `match c { true => made(4), _ =>
(Leaf { n: 6 }, 5) }` was refused, with a message that named one type twice, and an arm `{ t = (Leaf { n: 6 }, 5);
t }` was refused in a compiled program or freed a store twice.  A member converts there as it does in a returned
tuple: `2` where the call's tuple has a float (loft#3436, loft#3437).

**An arm that writes `null` in its tuple joins a call that answers one.**  `match c { true => (null, 5), _ => may(4) }`
in a function `-> (Leaf?, integer)` was refused, `expected (null, integer), got (Leaf?, integer)`, and an `if` the
same (loft#3480).

**A record that may be absent comes through a returned tuple that converts another member.**  `may(4)`, an answer
`(Leaf?, integer)`, in a function `-> (Leaf?, float)` answered `{n:2}` for the record, `{n:0}` where there was none,
and `t = may(4); t` freed a store twice (loft#3485).

**A record is no longer left behind, or released twice, by a second value.**  `keep = made(i).h!`, where `h` may be
absent and `keep` was given a record written out before, left that record behind; a function that then answered
`keep` stopped with *"a store was freed twice"* (loft#3499).  A function that answers a local from an `if`, as in
`if ok { t } else { null }`, left one record behind per call when two or more elements had been written into a list
of `t` (loft#3500).  `y = (if ok { R { id: 1 } } else { null })!`, or with `?? return`, `?? break` or `?? continue`
in place of `!`, stopped with that same message (loft#3525).
So did a record that a function hands back, checked before it got its name: `t = same(R { id: 7 })!`, where `same`
answers its own argument, in an arm of an `if` or as the default of a `??` too (loft#3589).
A tuple made in a loop from a choice of two calls, `p = (if c { made(x) } else { same(x) }, i)`, released the `x`
that `same` only hands back, and a list that held it then read as empty or stopped the program.  And
`p.0 = made(i)`, after a choice had filled `p.0`, left the new record behind (loft#3645).

**A list and the hash beside it stay in step.**  With `struct Shop { items: vector<Item>, by_id: hash<Item[id]> }`,
these changed `items` and not `by_id`: `insert`, `remove`, `clear` and `x#remove` on a list read through `!`, `?` or
`?? []` (loft#3459); `items += [for …]` and `items = [for …]` (loft#3464); a list that may be absent, given a
variable (loft#3469).  After `items.sort_by(…)` or `items.sort()` the hash found none of its keys (loft#3465).

**A removal in a walk over `list ?? []` reaches the list.**  Where `list` is a local or a `&` link, the walk went over
a copy and nothing was removed (loft#3459).

**A local takes a part of its own value through a captured name.**  `match cur { Fork { kids } => { cur = kids[0]!; } … }`
could release `cur` before the part was read: the program crashed or answered null, and in a loop a record was left
behind (loft#3457).

**A local given a part of its own value in a loop leaves nothing behind.**  `cur = if len(cur.kids) > 0 {
cur.kids[0]! } else { … }` left a record for each step after the first in a compiled program (loft#3451).

**A local given a variant without fields in one arm takes the value of the other.**
`cur = match cur { C { args: a } => id(a[0]!), _ => Z }` kept its old value, without a word (loft#3439).

**A record a call hands back, with a default behind it, is released once.**  `r = ident(V { x: 1 }) ?? V { x: 9 }`,
where `ident` answers its argument, stopped the program with a store freed twice, and so did the method form
`V { x: 1 }.me() ?? …`.  2026.12.0 was right (loft#3538).

**A returned choice with a default releases each record once.**  Inside a `for` loop, `return (if c {
ident(V { … }) } else { V { … } }) ?? p` stopped the program with "a store was freed twice" where `ident`
hands its argument back, and left one record behind where the arm made the record (loft#3588).  With a
parameter in an arm and a call in the default, `return (if c { made(i) } else { p }) ?? ident(V { … })`,
every call left one behind, in a loop or out of it.

**A list read out of a default is answered as a copy.**  `return (may(k) ?? mk(7)).l;`, and the same as the
last expression or given to a name that had a list already, answered a view of a record that was released
right behind it: garbage on the interpreter, a crash of the compiled program (loft#3277).

**A name bound again from a choice with a default is released once.**  `t = (if c { ident(V { … }) } else {
mk() }) ?? d`, where `t` had a value or is answered, stopped the program with "a store was freed twice" or
answered another record's value (loft#3546).  So did `k = find(b) ?? return x;` and `k = find(b)!;` in a
function that returns `k` on one path (loft#3564).

**A choice or a block in front of `??` is released once.**  `r = { c = w[i]; c } ?? V { … }` stopped the
program with "a store was freed twice" (loft#3208).  So did a function that answers `(if c {
ident(V { … }) } else { null }) ?? V { … }`, where `ident` hands its argument back; that one could
answer the default for the value (loft#3542).  Below an earlier `return` the same answer left one
record behind for each call (loft#3545), and so did `r = maybe(…) ?? ident(V { … })` for a name that
already had a value (loft#3541).

**A local bound to a branch is released once when it moves on.**  `x = if c { may(mk(k)) } else { mk(k) }; x = h.u`,
where `may` can answer its argument, freed a record twice (loft#3376).

**A closure written in a generic answers an absent list as absent.**  With `f = fn(k: integer) -> vector<text>?
{ if k > 1 { null } else { base } };` in a generic function, `f(2)` answered an empty list: `f(2) ?? d` did not take
`d` and `f(2) == null` was false.  So did a closure whose `q: vector<text>? = null` never took a list.  Outside a
generic both were right.

**A part of an unwrapped or chosen answer is read from a record that is held, in a generic.**  Every part two
steps below a `!` (`mo(x)!.b.xs`, `mo(x)!.b.n`) freed a store twice or read a released one, as did `w = mo(x)!.xs`
where `w` is bound again or outlives the block (loft#3514).
**Two kinds of lost write are reported now (`lost-write`).**  A name given a call's answer holds a copy,
so after `b = whole(a)` a `b.n = 7` that nothing reads is lost, however the function hands its parameter
back; only some forms were reported (loft#3488).  And in a pattern's arm a write to a captured number
(`n += 1`), or to a captured list, hash or text whose place got a new value (`e = B; xs += [2]`), changes
only what the capture holds; where no path reads it afterwards, the warning says so (loft#3132).  Your
program answers as before; under `LOFT_DENY_WARNINGS=1` such a line now stops the build.

**A list inside a chosen or unwrapped call's answer is released once in a generic.**  `w = (if c { mk(x) } else {
mk(x) }).xs` and `w = mo(x)!.xs` in a generic function stopped the program with a store freed twice (loft#3509).

**A record replaced through a link in a loop is released once.**  `a = mk(i); l = &a; l = null;` in a loop freed a
store twice, or read a freed one (loft#3426).

**A generic function tests its `&T?` parameter for `null`.**  `if s != null { s = t; }` stopped the program for a
number, a boolean or an enum, and took an absent text or list for a present one (loft#3425).

**A generic function answers a list or `null`.**  `if i < len(v) { v[i] } else { null }` stopped the interpreter where
the element is itself a list, and answered `null` for it on `--native`; a `r: T? = null` that took such an element
later did the same (loft#3412).

**A list answered out of an argument is the caller's own.**  After `r = f(p)`, `r += [9]` changed `p` where `f` was
`{ w = p[0]!; return w; }` (loft#3165), or a generic function answering `p[0]!` or `b.xs` (loft#3147).  A function
whose answer is a written block, `{ mk(x).xs }`, freed a store twice.

**A name given a choice in a second loop holds what that pass chose.**  After `for _ in 0..2 { r = mk(1); }`, a loop
with `r = if i % 2 == 0 { o } else { mk(4) }` read `null`, or the list of the pass before, in a compiled program.  A
name bound in three blocks, a call's value first, left one record behind (loft#3445).

**A tuple chosen between a call's and a written one is released once.**
`r = if c { mk(4) } else { (L { n: 6 }, 5) }; r` freed a store twice (loft#3435).

**A write to a captured text reaches the value where the branch before it left it alone.**
`match e { A { t } => { if c { e = B; } t += "y"; }, … }` lost the `y` though `c` was false (loft#3132).

**A function may answer a local bound to a part of a value it makes.**
`ft = if c { [mk(5)][0]! } else { mk(6) }; ft` freed a store twice, and `t = [mk(5)]; t[0]!` as the answer read a
list that was released (loft#3429).  `x = match n { 0 => mk(6), _ => pair(5).left }` freed one twice in any function.

**A list read out of a call's answer is the local's own once it is added to.**
`w = mb(7).xs; w += [1]; w` freed a store twice (loft#3166), and `w = mt(x).a.xs` in a loop left one record behind
per call (loft#3168); an arm of an `if`, `w = if c { mb(x).xs } else { a }`, read released memory.

**A generic function copies what it is handed back, as a function written for one type does.**  With
`fn id<T>(x: T) -> T { x }`, `y = id(x)` and `t = (id(x), 2); t.0` in another generic were the caller's own value: a
write to the answer changed the argument, or a store was released twice or never.  A record literal of a
generic type fills every index of its linked group, and the answer of a callback written in the call,
`ap(r, |h| { R { a: 3 } })`, is released when it is used in place (loft#3111).

**A closure made over another closure in a loop keeps the one it calls.**  After `f = made(i); b = wrap(f); a = wrap(b);`
in a loop, `a()` could call a closure the pass had released (#3401).

**A closure given to a `&` parameter replaces the caller's.**  With `fn sets(l: &fn() -> integer, …) { l = …; }`, the
closure the caller's name held before stayed in memory, or the new one was released twice (#3403).

**A local given an `if` or a `match` again owns the record of the arm that ran.**
`ft = if i == 0 { may(mk(5)) } else { ex(mk(5), mk(6)).tp }`, where `may` can answer its argument, read a record
that was released and freed another twice; beside a local, `if c { may(a) } else { b }`, one record a program was never
freed (loft#3128).

**A tuple local answered inside another tuple is released once.**  `m = (L { n: 3 }, 2); (m, 5)` freed the
record of `m` twice, in a plain function and in a generic one, for a record, a list, a hash or a variant (loft#3130).

**A write through a link reaches the other collections of the same records.**  With
`struct Shop { items: vector<Item>, by_id: hash<Item[id]> }`, `l = &shop.items` kept `by_id` in step, and
`l = &town.shops[0].items`, or any other path longer than one field, did not: `by_id` missed what `l` added
and kept what `l` removed.  The same went for a link that a closure captured, for an element written past a
`!`, and for a link bound to one list and then to another, where the write went by the last bind in the text
(loft#3428, loft#3453).  `b = &shop.by_id; b = []` left the released records in `items` (loft#3468).

**A write through a link to an absent hash fills it.**  With `h: hash<E[k]>?` absent in `p`, `l = &p.h; l += [e]`
and `l[4] = e` made a hash that only `l` saw, and `p.h` stayed absent (loft#3472).

**A write to a list inside an enum value keeps its index in step.**  With `Open { es: vector<E>, by_k: hash<E[k]> }`,
`v.es[0] = e`, `v.es.remove(0)`, `v.es.insert(0, e)` and `v.es = [e]` changed the list and not the
index.  Where another variant kept a list at the same place and a number behind it, the write changed that
number, or the program crashed (loft#3405).

**A list that may be absent is copied into a tuple.**  `t = (1, p.ys)` with `ys: vector<T>?` held the
list of `p` itself, and so did a tuple bound out of a record (`t = h.p`): an append to one side showed
in the other, with nothing said.  Each has its own list now, as with a dense list, and an absent list
stays absent (loft#3407).  `t = (1, mk().ys)` released the record of the call twice (loft#3263).

**A nullable list returned out of a local record keeps its own values.**  A function answering
`vector<T>?` that ended early in `return r.ys;`, with `r` a record of its own and `ys: vector<T>?`,
handed out a view into the record it had just released; the next record the caller made could take
its place, and the list then showed that record's values, with nothing said.  The same held for
`return mk().ys;`, for a member of a list's element, and through a link.  Read through a loop over an
argument, the answer was the argument's own list, and a `+=` on it changed both.  It is a copy now
(loft#3262).

**A list reached through a function that answers a link is the caller's own.**  With
`fn def(e: E, n: integer) -> &D { e.defs[n]! }`, `def(e, 1).list[0]!.n = 5` wrote into a copy of the record
and was lost (loft#3430), and `fn item(e: E, v: integer) -> &V { def(e, 1).list[v]! }` answered a part of that copy,
which was never freed (loft#3303).

**An element is found where it lies when the statement uses it.**  `e.defs[1]!.list[grow(e)]`, where `grow` adds to
`e.defs`, read the room the list had left and answered null or another value, and `e.defs[1]!.list += [grow(e)]`
was lost.  `e.defs[0]!.list = next(e)`, where `next` reads that same list, stored an empty one (loft#3475).  A function that is
handed such an element and makes the list grow or shrink reads the element as it was at the call; one that writes the
element after that is refused, where the write was lost without a word.

**A variable read in the statement that binds it gives one error.**  `x = x + 1` for a new `x` was reported a second
time as `Unknown variable 'x'`.

**Two packages with an enum and a method of the same names each answer their own values.**  With
`use shapes_a::*; use shapes_b::*;`, each with a `Shape` and an `area` per variant, `b.area(5)` on a value of
the second package never ended.  It answered in 2026.12.0 (loft#3424).

**A package's variant method can be called as a function.**  `area(a, 5)` is found where `a.area(5)` is, on a
value of a package's enum.  A program with its own `area` for that enum keeps it (loft#3422).

**A default may calculate its value in any way an argument may.**  A field's default that read a number off a
record or a list it built, `c: integer = P { n: 3 }.n` or `= sum([1, 2])`, crashed (loft#3350).  A parameter's
default that looped, `= len([for x in 0..3 { x }])`, answered 0 (loft#3351).  A default written as a block,
`= { q = 4; q }`, did not know the names the block declares (loft#3352).  Each answers now what the same text
answers elsewhere, and a function value in it may read the record: `= { f = fn(x: integer) -> integer { x + $.k }; f(4) }`.
In a **generic** struct a default that builds a value from `$`, such as `text = "{$.n}"`, answered garbage,
and `fn f<T>(v: T, w: vector<T> = [v, v])` stopped the compiler; both work (loft#3398).  A variant's default
may read the fields before it through `$`, as a struct's may.  A field's default may build a
record of the field's own kind, `next: Node? = Node { n: 9, next: null }`, and reads a field that is declared
further down.

**`$` in a default is the record that holds the field.**  With `struct A { c: integer = 2, l: integer = $.c + 1 }`
in a field `b: A`, a literal that leaves `b` out filled `b.l` from the first field of the outer record.  And a
computed field of a record inside the function's first variable, `h.d.twice`, stopped the compiler.

**An append reads its items before the list grows.**  In `t.rs += [R { n: held(t) }, R { n: held(t) }]`, where
`held` counts `t.rs`, the second item also counted the first one when `held` takes its parameter as `const`
(loft#3348).

**A struct written over one that holds a closure releases what that closure captured.**  In a loop,
`s.h = H { f: fn(q: integer) -> integer { x[0]! + q } }` kept the list `x` of every pass but the last in memory
until the program ended; 2026.12.0 did not (loft#3420).  A struct made in the outer of two loops, whose closure the
inner loop writes again, released the captured list twice.

**`null` written through a `&T?` empties the place.**  `fn drop_it(s: &Tree?) { if s != null { s = null; } }`
left the caller's record as it was, and `s = t` with an absent `t` wrote a record of zeros, for a `&` parameter
and for a local link alike.  A call that answers its own argument, `s = same(t)`, was released twice there
(loft#3415).

**`ts[i]!` takes a tuple with a function in it out of its list.**  In a function with no answer of its own the
interpreter stopped with "`ts[0]` is null" for an element that was there.

**The prompt keeps a value that a function answered as an enum.**  After `v = mk(1)` with `fn mk(n: integer) -> Shape`,
`loft repl` ran `mk(1)` again at every use of `v`.  It keeps the value now, and shows a variant with fields as loft
reads it, `Shape::Circle {radius:1.5}`; the debugger shows it the same way.

**A program may name a function of its own `swap_world`.**  `--native` refused the program with "a boolean expected".

**A closure kept from a loop reads its own value where another closure of the pass reads it too.**  After
`f = fn() { a.n + i }; g = fn() { a.n + 10 + i }; s = if i % 2 == 0 { f } else { g };` in a loop, `s` read a
value that was already released, and answered with whatever took its place.  Now it keeps its own copy
(loft#3371, loft#3364).

**A struct built again in a loop may hold a closure over a value of the pass and one from before the loop.**
`h = H { f: fn(q) { c.a += q; x.a } };` with `x` made in the loop and `c` before it stopped with "a store was
freed twice".  The closure reads and writes `c` itself, as it does without `x` (loft#3365).

**A closure writes the variable of its own block.**  Where two blocks of a function each had a `q`, a closure in
the second one could write to the first one's: `if a { q = &s; } if b { q = 2; f = fn() { q = 7; }; f(); }` left
`q` at 2 and said nothing.  With a text in the first block the program crashed, and with a closure in both it was
refused as one variable shared by two.  Each block's `q` is a variable of its own now (loft#3017).
A write to read-only data is refused under such a name too: after `for x in list { … }`, `x = def(b, 1); x.n = 7;`
with `def` answering `-> const D` changed a copy in silence, where a new name was refused.  Write `w = x` and
change `w`.

**A name of an ended block takes a list.**  `if a { o = O { n: 1 }; } if b { o = [3, 4]; }` was refused as a
change of type, also after a text.  Any other value worked already (loft#3410).

**Two blocks may each declare one name and capture it.**  With a `drop` on the value,
`if c { q = Res { id: 1 }; k = fn() -> integer { q.id }; } else { q = Res { id: 2 }; k = fn() -> integer { q.id }; }`
stopped with "a store was freed twice", or a `drop` never ran.  Each closure now holds the value of its own
block.  In a loop, the `drop`s of a list that only one arm holds run at the end of that arm; they ran one
pass later (#3140).

**A field's default may name a function declared below the type.**  With `click: fn() -> text = nothing` and
`fn nothing()` further down the file, the compiler said that `nothing` does not exist (loft#3294).

**A function field of a value just read can be called in a compiled program.**  `(text as Button).click()` was refused
by the compiler of `--native`; the interpreter ran it (loft#3294).

**A call of a function that a list in a text left out goes on.**  With `acts: vector<fn(integer) -> integer>` read
from `{"acts":[null]}`, `b.acts[0](1)` stopped the interpreter with a memory fault or ran another function.
It answers null now, as the compiled program does (#3334).

**A function may answer a tuple with a closure in it.**  `(fn() -> integer { low.n }, 1)` as the answer read
`low` after the function had released it: the closure gave null or another value, or left records behind, and an
early `return` of such a tuple was refused by `--native`.  It answers what a struct with the closure does (#3260).

**A library's own type may have a name the standard library uses, wherever it is named.**  In a library,
`fn pick(e: E)` above `enum E { One, Two }` was refused with "Expecting a type", because `E` was read as
Euler's number.  The same text as a program was accepted, and now the library is too.

**A variant without fields keeps its room in a list.**  `[Ci { r: 1 }, Do {}]` stored `Do {}` as one byte
where an element is a whole record, so it read back as nothing; `Do` without braces was right (loft#3377).

**A tuple literal that is returned keeps a record that may be absent.**  In `fn first(r: R) -> (S?, integer) {
(r.s, 1) }`, with `s: S?` a field, and with `(v[i], 1)` from a list, the answer held the record's numbers in the
wrong places and an absent one came back as a record of zeros (loft#3358).

**A null in a text sum stays null in a compiled program.**  `"a" + t + "{n}"` with `t` null answered `7`
on `--native`: the number was written over the null (#3368).

**Adding to a text field costs what is added.**  `doc.out += "line"` read the whole text, added to a
copy of it and wrote it back, so a text built from many small additions took longer for each one.  It
now writes the addition behind the text that is there, on every way of running (#3297).

**A `+=` writes the place you named.**  In `rows[i].name += f(i)`, where `f` moves `i`, the text went
to the row `i` named afterwards; a list of records added or assigned that way was lost.  The place
is settled before the right side runs, for every kind of place and every such operator (#3307).

**An append keeps what its own values append.**  In `b.recs += [Item { n: f() }]`, where `f` is a
closure that adds to `b.recs` as well, or a function handed a second name of the list, the elements
were written over each other or lost.  Every value is made before the list grows, so both additions
are there (#3001).  An append whose values call a function value no longer copies the whole list
each time.

**A number, a character or a record added to a text is not dropped.**  `row.note += 5` did nothing
where `note` is a `text?`, `pair.0 += 5` left the text of a tuple empty, and a number added to a
text that a closure writes crashed (#3308).

**A formatted value added to an absent text leaves it absent.**  `t: text? = null; t += "{n}"` gave
the number alone, where `t += "x"` and `t = t + "{n}"` gave null (#3310).

**A `&` link reaches the list it names, whatever its index does.**  `p = &rows[f(0)]` was a link
into a copy where `f` is a function value, or a function that writes `rows`: what you wrote through
`p` was lost.  The same held for an argument taken by `&` and for a function that answers `-> &T`
(#3305).  With a statement or a record literal inside the index, `p` was a plain copy, and a copy
made in there was a link that changed the list it came from (#3315).

**A lambda that answers a list from a branch answers the arm that ran.**  `if c { x } else { y }`
as the last value of a `fn(c: boolean) -> vector<integer> { … }` gave a wrong or an empty list with
`--native`, and `if c { [7] } else { b.v }`, with `b` a record of the lambda, an empty one on every
way of running (#3312).

**A link to a text field can be written with its type.**  `l: &text = &row.name` was refused with
`Expect token ;`.  A link to a `text?` keeps its `?`, so a null stored through it no longer warns
(#3311).

**A generic with `vector<T?>` keeps an absent element apart from a present one.**  `v[i] = null` and
`v += [null]` in it wrote a zero, a record of zeros or bytes of another element, and a compiled program
could refuse to build.  Each instance now stores and reads what `vector<integer?>`, `vector<R?>` or
`vector<vector<integer>?>` does (#3216).  An enum with fields written into such a list is whole (#3243),
and a list that no variable holds, `"{two(x)}"`, prints its elements (#3251).

**A generic takes a list of records that may be absent.**  `app(v, one)` with `v: vector<R?>` and
`fn one(e: R?)` was refused, because the list and the function named `T` as two types, and
`two(x)`, `rot(v)` or `put(v, i, null)` lost which elements were there.  `T` is `R?` at every place
the generic names it, for a record, an enum and a struct that holds itself; `map`, `filter` and
`reduce` over such a list take a named function, a typed or a short lambda alike (#3229).

**A comprehension fills a declared `vector<R?>` whole.**  `r: vector<R?> = [for e in v { e }]` left out
that the element was there; into `vector<vector<integer>?>` it stopped with "a store was freed twice", and
into a list of a struct that holds itself it wrote garbage (#3241, #3256, #3257).

**A generic answers an element as a value of its own.**  `v[0] ?? d`, or `return e` in a loop over the
list, handed back the list's own record: a write to the answer changed the list, which was then released
twice (#3255, #3265).

**A stream runs its callback once for each item.**  `map` over a stream, and a generator of your own
with `yield f(x)`, called `f` twice for every item where `f` may answer `null` and did not (#3266).

**A field of a value chosen by an `if`, a `match` or a `??` is copied into a local that other branches bind too.**
`o = v[0]!; if c { o = (if d { mk(1) } else { mk(2) }).r; }`, with `v[0]` written before `o` is read, stopped with
"a store was freed twice"; so did a field two deep of a call's answer, `o = mk(1).x.r` (#3286).

**A list from a generic is released once, in whichever arm it stands.**  `v = if c { two(7) } else { [1] }`,
where the generic `two<T>` answers a list, never released it; as an arm of a `match` beside a literal it was
released twice, and `v = may(x) ?? [x]; v` inside a generic could crash (#3267, #3268).

**A generator left early releases a local that may be null.**  A `break` out of the loop over it left the
value of a local such as `x: R?` in memory (#3269).

**An early return of a field of a call releases each value once.**  `b = if c { made(i) } else { o };
return built(i, b).x;` stopped with "a store was freed twice" (#3264).

**One name may hold a function's own closure on one path and a call's closure on another.**  After `f = fn() { k };
if c { f = made(2); }` the function's own closure was released twice where `c` is false.  Where the function returns
`f`, or a loop calls it, the program read released memory.  The value `f` captured now ends where it did before, on both
paths (#2929).

**A compiled program on Windows gets its arguments, variables and directory names as they were given.**  A
character outside the machine's code page arrived as `?`, so a program could not open a file named on its command
line, nor one beside itself when its own directory had such a name.  The interpreter was right already.

**A compiled program on Windows moves a file over one it wrote itself.**  `move(from, to, over: true)` answered
`FileResult.Other` when the program had written to `to` before, and left both files as they were.  A test
that takes the arguments of `@ARGS` also found its own name in front of them there (`loft --tests --native`).

**The elements of a list from a call run their `drop` when two closures share the list.**  With `x = made();`
in an `if` and closures over `x` in two structs from outside it, the hooks never ran (loft#3325).

**A value that two structs' closures share lives as long as those structs.**  `if c { x = Q { … };
h = H { f: fn() { … x … } }; j = H { f: fn() { … x … } }; }` with `h` and `j` from outside the `if`
released `x` at the end of the block.  The closures then read whatever took its place, and one that
writes `x` changed that instead, with nothing said (loft#3002).

**A program changed while it runs takes more of your edits.**  With `LOFT_LIVE_RELOAD=1` a function
that got a local variable, a list or a lambda ended the running program in a panic, and so did an
overload added for a variant.  A fault in a changed function now names its line in your file, and
`LOFT_LIVE_RELOAD=0` watches nothing, as it said (loft#3284, loft#3285, loft#3306).

**A constant with an escape inside an unescaped `{` is refused.**  `const P = "{\n}";` kept the compiler
busy for ever without a word; it now gets the error the same text gets in a function (loft#3218).

**A field of a `??` keeps its value for as long as the local that took it.**  In `o = x.r; if a { o = (may(k) ??
mk(7)).r; } else if b { o = make(8); }` the value was released at the end of its branch, and `o` read whatever was
made next (#3276).

**A field of a `??` is copied where the call in it took a value made in place.**  `o = (f(mk(1)) ?? d).r`, for an
`o` that another branch binds too, stopped with "a store was freed twice" (#3300).

**A function that hands on an absent list element answers `null` alone.**  Called through a function
value, `fn(e: vector<integer>?) -> vector<integer>? { e }` made its caller release the list (#3299).

**A generic generator over a list whose elements may be absent hands over copies.**  `for x in l { yield x; }`
in an `each<T>`, over a `vector<vector<integer>?>`, handed over the list's own element, and the program
stopped with "a store was freed twice".  An absent element arrives as `null` (#3298).

**A closure that a call hands back keeps its owner.**  With `h = made(5);`, `back(h)` at the end of a function, in an arm
of an `if`, or given on to another call released the closure of `h` twice or never (#3234).

**A closure that a call replaces on some paths is released once.**  With `r = R { a: 7 }; f = fn() -> integer { r.a };
if c { f = made(2); }`, a function that then gave `r` a new value stopped with "a store was freed twice", and one that
read `r` and answered `f` answered a closure whose value was gone (#2929).

**A closure written in a loop stays alive in the closure made over it.**  With `a` from outside the loop,
`f = fn() -> integer { i + 4 }; a = wrap(f)`, or the same with the function written in the call, let `a` answer null or
a number of no meaning after the loop, where `wrap` answers a function that calls its parameter.

**`f = if c { f } else { made(2) }` releases the closure `f` held.**  It stayed in memory wherever the other arm ran;
the same in a `match` (#3235).

**A local bound to an `if` owns the record its arm makes.**  `x = if c { null } else { find(1) ?? find(2) }`
followed by a new value for `x`, or by an early `return`, stopped with "a store was freed twice" (#3291).

**A local bound to `find(1) ?? pick(make(2))` releases the record.**  Where `pick` may answer its own argument and the
local is bound once, a record stayed in memory for each call.

**A local bound to `find(1) ?? find(2)!` owns the record.**  A new value for the local stopped with "a store was freed
twice"; with the default `find(2)`, without the `!`, it was right (#3295).

**A `match` on a call, in one arm of an `if` or a `match`, leaves the other arms alone.**  Where the matched value came
out of a local that the same arm gave a new value (`match last(at.ops) { Run { parts } => { at = parts[0]; } … }`), a
run through another arm could crash the interpreter, or stop it with "a store was freed twice" (#3313).

**In a loop, a nullable local owns the record that an arm of its `if` builds.**  With `x: R? = if c { R { id: 1 } }
else { find(2) }`, binding `x` that way a second time stopped with "a store was freed twice".  Where the record has an
`operator drop`, the loop kept the memory of the replaced record on every pass (#3293).
**A closure handed out beside one that stays reads its own values.**  Where two closures of one
function capture the same local and one of them is handed out by a choice or under a second name,
the closure that stayed took the value along, so the other read freed data or the value leaked
(part of #3254).

**A nullable local bound again in a loop owns the record of each bind.**  `y = find(1)` followed by
`y = no ?? R { id: 2 }` stopped with "a store was freed twice" (#3344).  And a copy that the local had before it was
given a part of another record and then a new `R { … }`, stayed in memory on every pass (#3346).

**A local bound to an `if` with `find(1) ?? null` in an arm is released.**  Bound again after that, it left the new
record in memory on every call (#3354).

**The interpreter calls a function through a captured `&fn(…)` parameter.**  A closure over such a
parameter ended the program without a word, or crashed it; compiled, it was right (#3270).

**A closure handed out beside one that stays reads its own values.**  Where two closures of one
function capture the same local and one of them is handed out by a choice or under a second name,
the closure that stayed took the value along, so the other read freed data or the value leaked.  The same
where the other was built for an early `return`, and where the name can hold either of them, or a closure that a
call answered (`s2 = if p { s1 } else { outer }; s2`) (#3254).

**A closure over a record read out of a tuple.**  `t = (made(4), 1); k = t.0; g = fn() -> integer { k.n };`
stopped with "a store was freed twice" (#3074).

**A part of a tuple inside a tuple binds as a copy.**  After `t = ((L { n: 3 }, 2), 1); k = t.0.0;`
a write `k.n = 9` changed `t` as well, and so did one through `m = t.0` or `(m, z) = t`; an unpacked call
in a loop could stop with "a store was freed twice".  To write into the tuple, name the place:
`t.0.0.n = 9;` (#3129).

**A tuple read off a call runs the call once.**  `m = made(4).t;`, `made(4).0` of a tuple in a tuple and
`v[next()]!.t` ran the function once for every member of the tuple, with nothing said (#3339).

**A tuple bound from a choice, a `!`, a `??` or an element is a copy.**  After `m = if c { t } else { u };`
a write to `m` changed `t` or `u`, and so did one through `m = v[0]!` or `m = v[0] ?? d` (#3341, #3355); a
list in `m = h.p` of a parameter was the caller's (#3342), and a record or list in a tuple's tuple was shared
(#3386).  To write to the place, name it: `v[0]!.1 += [7]`, which now reaches the element.

**The tuple a function answers fits where a written one does.**  `t = (mk(3), 5)` passed on as an argument read
garbage, and `[mk(1), (L { n: 2 }, 5)]` was refused as `(L, integer)` beside `(L, integer)` (#3379).  Such a
tuple bound under a wider declaration, or read as `v[0]!.0.0.n`, no longer stops with "a store was freed twice"
(#3370, #3340), and a tuple a loop binds outward under a condition no longer leaks (#3343).  A comprehension of
tuples with a record written out in them, `[for v in 1..3 { (P { r: v }, v) }]`, no longer stops either (#3399).

**A tuple written into a field whose first member is a tuple lands where it is read.**  `o.w = r` of
`w: ((text, integer), integer)` wrote every member at a wrong place, with nothing said (#3394).  And `null` in a
`vector<integer>?` member of a tuple a list takes (`l += [(2, null)]`) stays null; it became an empty list (#3391).

**A compiled program under `#cwd` finds its working directory.**  `exists(".")` and `is_dir(".")`
answered false there and `file(".").files()` listed nothing, for `./` and `a/..` too, with nothing
said.  Listing `/` handed out `//bin` where the interpreter gives `/bin`.

**A command that only looks leaves your project as it was.**  `loft --check`, `loft check`,
`loft layout check`, `loft introspect`, `--native-emit` and the other commands that do not run a
program wrote `loft.lock` where it was missing or incomplete, and some of them an empty
`.loft/log.txt`.  They now write nothing there.  Running a program and `loft test` still record the
versions they used.

**A name at a stop is the stopped function's.**  In the prompt's debugger, a name that both the
session and the stopped function have answered the session's value, and so did a trace point.

**A null reads as `null` at the prompt.**  A null `integer?` was shown as -9223372036854775808, a
null `float?` as `NaN` and a null `boolean?` as `false`.  A name that took `null` later kept showing
its old value, and `:vars` failed after `x = a[4]` where `a` has no such element.

**A template in an arm builds the type of a field or a list's element.**  `Box { c: if n == 0 { "a{n}" }
else { "b{n}" } }` was refused where `c: Cmd = if …` was accepted.  And a `match` that makes a record in
one arm and builds it from a template in a later one no longer stops with "a store was freed twice".

**What an arm of a `parallel { }` block makes is treated as anywhere else.**  A value with an
`operator drop` made in an arm was let go without its `drop` (#3213), a closure in an arm that kept an
element of an outer list left a copy behind (#3214), and two arms that each had a text of the same name
could end the program on the interpreter (#3215).

**Two arms of a `parallel { }` block may each give one name a closure in a loop.**  Since the daily
builds of 28 December such a program ended with "a store was freed twice" (#3336).  And arms that kept many elements
of one outer collection in closures ended a compiled program with a crash (#3337).

**Two arms of a `parallel { }` block may walk one `hash` at the same time.**  A compiled program crashed
when two of them did (#3230).

**A closure that calls a closure it captured leaves it as it was.**  After such a call as a statement of
its own, the captured function was written back over itself and ended with the call: the next use answered
nothing or stopped the program (#3332).

**A package's native tests run again after a file of its dependency changed.**  Where a file of the package names a
module of the dependency by its bare name, `loft --native` said "Library 'x' not found" after a new declaration in that
module, until `.loft` was removed (#3326).

**A place in a constant handed to a `&` parameter is refused with a message.**  In a constant of a file,
`K = take(T.right)` stopped the compiler with an internal error.  (#3333)

**The debugger says when the program failed.**  A program that failed an `assert`, panicked or read
past the end of a list after a breakpoint was reported as "run finished".  `loft debug` now prints
the message and where it was raised, `--rpc` sends it with its `terminated` event, and an editor shows
it and an exit code of 1.

**A store that holds a null list can be read back.**  Where a field declared `vector<T>?`, or a hash,
a sorted list or an index with a `?`, held null, `store_load` refused the file it had written itself.
The files are good and load now.  `store_load_key` and the other loads of single keys read such a list
as an empty one; it is null there too.

**A generic that answers a part of its own record or one of its parameters is right on every path.**
Where one arm answered `b.d` of a record built in the generic and another answered a parameter, the
parameter's path handed up a value already released: a list came back empty, or the program stopped
(#3223).

**A `null` given for a generic's `T?` is absent where `T` is a tuple.**  `f(t, null)` at a tuple read the
null as a value on the interpreter or crashed, and gave wrong answers in a compiled program.  A tuple that
one generic hands to another to answer is freed by the caller; one stayed behind for each call in some
programs (#3201, #3219).

**A generic that reads a tuple answered by another generic gets its members.**  With
`fn pair<T>(x: T, y: T) -> (T, T)`, a generic that wrote `t = pair(x, y); t.1`, `(a, b) = pair(x, y)`
or `pair(x, y).1` read wrong members or crashed at a text, a record or a vector.  The same holds
where one member has a known type (`(integer, T)`).

**A generic writes a whole tuple through a link.**  `fn put<T>(w: &(T, T), x: T) { w = (x, x); }` wrote
the members at the wrong places.

**A generic that answers a part of its own record gives the caller a value of its own.**  In
`b = D { c: x, d: y }; b.d` the part was read after `b` was released, where `T` was a record, a vector
or a keyed collection; the same part by a name, an arm, a loop, a member of a tuple, or through another
generic that hands it back.  It is a copy now, as in the same function written at one type.

**A tuple with a text keeps it when a later argument runs statements.**  Natively, in
`read(x, { w = "{n}"; (n, w) })` the text of `x` was released during the call, and `x` had lost it
afterwards.

**`a ?? b` is null when `b` is a null list element or a null field.**  `v[0] ?? v[1]` over a
`vector<R?>`, and `h.r ?? k.r` over `R?` fields, answered a record with every field at zero where
both sides were null (#3232).

**A loop that feeds a record back to the call that made it reads the previous round.**  With
`c = if stop { x.t } else { wrap(c) }`, where `c` could later borrow from another place too, the
call built its answer over its own argument, and the result was wrong without a message (#3247).

**`[for x in v { f(x) }]` with `f` a function parameter no longer leaves a record behind per element.**
Neither do `y = { f(x) }` and `f(x)!`.  A long loop stopped with "store table exhausted" (#3362).

**`(a() ?? b()) ?? c()` no longer frees its record twice.**  Bound to a name, a `??` chain in
brackets with one more default after it, and a default after a value that is always there
(`f()! ?? d`, `S { … } ?? d`), released the record twice or left one behind (#3248).

**`x = f(a) ?? f(2)!` over a hash, a sorted list or an index no longer releases the default
twice.**  The `!` on the default kept the collection as well as the name it was given to, and the
program stopped or read released data.  A default that hands back its own argument,
`f(a) ?? same(d)`, leaves `d` its collection (#3252).  So does one that answers another call's
answer, `f(a) ?? same(g(2))`, and a default called through a variable, `f(a) ?? r(2)`, is no
longer left behind.

**A free function chosen by variant can take a `&` parameter.**  With `fn put(a: A, p: &P)` and
`fn put(b: B, p: &P)`, `put(w, p)` on a `w` whose variant is known only at run time was refused
with an error about a parameter `d1` that is not in the program; it now changes `p` as the chosen
function says (#3259).

**A free function chosen by variant can be called beside a nullable argument.**  With
`fn put(a: A, p: P?)` and `fn put(b: B, p: P?)`, `put(w, p)` with `p: P?`, and `put(w, null)`, were
refused, where `w.put(p)` was accepted; all three now choose by the variant of `w`.

**A list literal before `??` is the value.**  `x = [a, a] ?? d` stopped the interpreter and was
refused by `--native`, `x = [x[0], 5] ?? d` kept only the old items, and `[a, a] ?? null` was an
empty list.  A `?? return`, a `?? panic(…)` or a `!` after a literal stopped the interpreter, and
so did a literal for a keyed collection (#3253).

**`map` over a list of nullable records gives each record or null.**  With `n: vector<R?>`,
`map(n, |e| { e })` answered empty items, or items holding other data; both backends agreed on the
wrong answer (#3229).

**A closure built in a loop over a local that is bound again leaves nothing behind.**  Built as
the argument of a call whose answer is used, `t = each(i, fn(n: integer) -> integer { rows[0]!.id + n })`,
it kept one store per pass until the program ended (#3189).  A `return` out of such a loop stopped the
program with "a store was freed twice" (#3190).

**A function that joins the texts of two callbacks no longer crashes on the interpreter.**
`fn both(a: fn(integer) -> text, b: fn(integer) -> text) -> text { a(1) + b(2) }` crashed when
another function below it had the same parameters and needed more room for its text (#3186).

**A `par` worker that calls `yield_frame()` finishes its element.**  On the interpreter the worker
stopped at the call and the loop got what it had computed so far, without a word.  Only the main
program hands a frame to the host; in a worker the call now returns at once, as in a compiled build.
**A closure can keep what `??`, `if` or `match` took out of a list.**  With `c = w[i] ?? spare`, a
closure over `c` ended the program with "a store was freed twice", or left memory behind, when it was
built in a block that gives an answer (`r = { c = w[i] ?? spare; f = fn() { c.x }; f() }`), returned,
or kept beside a field, a hash entry or a tuple's member read that way.  2026.12.0 ran most of these
right.  The closure now has a copy of its own, and the list keeps its element (#3198).

**A match inside a larger value keeps what it matched.**  In `add(log(1), match e { B { k } => { e =
other(); k.n }, … })` the arm read `k` out of the new `e`; it reads the value it matched.  In a loop,
`x = if c { e = next(); P { n: match e { … } } } else { … }` could stop the interpreter with an
internal error, depending on what ran before it.

**A closure and the frame share a part of a value that has no name, where the part is bound once.**
In `w = find(x)!.items; add = fn() { w += [9]; }`, `w` has a list of its own that both change.  Where
a second `=` gives `w` another value, the program is refused; 2026.12.0 ran some of these and released
a list twice in others.  Name the whole value: `m = find(x)!; w = m.items;`.

**A sandbox policy that loft cannot read refuses the program.**  Under `[sandbox]` or a profile, a
bracket or a quote left open, a limit that is no number and a header without its `]` were passed over,
and the program ran without a word.  Such a line is an error now, which says how to write it.

**A program follows its `loft.lock` at every run.**  An interpreted program that had run before kept
the release of that first run after `loft install`, `loft update` or `loft pin` wrote another one, and
a script that pins nothing kept it when a newer one was installed.  Both now read what the lock says,
and what is there.

**A lambda may end in a call that links what it captured.**  Where `f` takes its first argument by `&`
and answers a record or a list, `fn(u: text) -> Answer { f(h, u) }` ended the compiler with an internal
error (loft#3180).

**A part of a captured record is a place too.**  `fn() { bump(o.h); }`, with `bump` taking a `&`, was
refused inside the closure and accepted outside it, and the advice given, a local copy, lost the write.
A field or an element, however deep, is linked in place now (loft#3181).

**An empty `[]` is refused where no collection is asked for.** `P { n: [] }` with `n: integer`
wrote 0 and said nothing, a text became null, an argument crashed the interpreter and a typed local
stopped the compiler. Each is an error now that names the type (loft#3187).

**A page waits for the answer of a fetch.** A `--html` page went on at the next frame whether the
server had answered or not, so a store loaded by its URL was refused as having no layout sidecar beside
it. Rebuild a page that loads one (loft#3191).

**A `--html` page runs in a browser without WebGL.** A program that opened no window stopped at its first frame there
(`Cannot read properties of null`), and one that asked for a window stopped at the question. The frame is yielded, and
the window is answered `false`. Rebuild the page to get this (loft#3191).

**A `[sandbox]` list written over several lines guards what it names.**  Only its first line was read, so
the scripts on the lines below ran with every right of the host, and `loft sandbox-check` admitted them.
Names in single quotes were passed over the same way.  Check a policy of that shape: scripts it did not
hold until now may be refused.

**A script reads a bracket or a quote in a character as text.**  In a file without `fn main`, a line like
`c = '('`, or one with a bracket in a backtick text or a `/* … */` comment, was joined to the next one or
cut in two, and the script was refused.  The interactive prompt waited for more after such a line.

**A call-stack overflow ends a production run.**  Interpreted, it was logged and the run went on with
an answer nobody had computed: a made-up number, or a crash of loft itself.  It is logged and stops now,
and a compiled program writes the log record too.

**An optional C library that is installed counts as available.**  Where a package names two optional
libraries and one is missing, a compiled program answered `c_library_available` false for both.

**A compiled loop over a list that a function shortens stops at the new end.**  In
`for i in 0..len(v)`, a function called in the loop could remove elements of `v`; the compiled program
went on reading the removed ones, where the interpreter answers null for them.  Loops that keep their
list to themselves are as fast as before.

**A function that may answer no list gives the caller a copy of a parameter's list.**  A function
declared `-> vector<T>?` that answered its parameter, or a field of it, handed out the list itself:
`x = f(t); x += [9];` changed `t` as well.  Where another way out of the function answered a call, the
list was released twice and the caller's own was lost.  A `return match` with a parameter in one arm
did the same for a plain `vector<T>`.  A record that an early `return` builds no longer ends a compiled
program with a segmentation fault.

**A list built in a loop out of calls' answers is still there after the function returns it.**
`w = [x]; for i in 0..n { w = make(i).items; } w` answered a list whose memory was already
released: it read as empty, or as other data, once that memory was used again.  A hash or a sorted
list bound that way on one branch stopped with "a store was freed twice".

**An argument that is not valid text no longer stops loft with a panic.**  `loft` given such a
file or directory name, or run on a program that lies in such a directory, names it and ends with
code 2.  A program is given its arguments, its environment and its directories with the
replacement character for what is not text, the same interpreted and compiled: an argument was
empty before, a variable null, and `env_variables()` and `directory()` stopped the program (#3154).

**A narrow number that was given no value is 0.**  A field of type `i16`, `i8` or a `limit` that
starts below zero, left out of a JSON text or given `null` there, or added by the program to an
older store, read as the lowest number of its range (-32768 for an `i16`).  It now holds what a
literal that leaves the field out gives: 0, or the number of the range nearest to 0 (#3159).

**An `upgrade` routine is asked when a stored field loses its `?`.**  A store of an older release
that holds `i: i32?`, read by a program with `i: i32`, was refused with the advice to write a
routine that did not help; with `integer?` the null arrived and the routine was not asked.  A
routine whose `old` struct declares the field with its `?` now gives it a value
(`item.i = old.i ?? -1`), and one that reads the field and never writes it gets a warning,
`upgrade-null-dropped`.  A store read without such a routine loads as before (#3148).

**A load by key says when it cannot compute a default.**  A store holds `n: integer?` with a null
and the program now declares `n: integer = $.id * 10`: `store_load` gives the null its computed
value, but `store_load_key` and the others that read only a part of the file run no expression.
Asked for such a record they load nothing and name the field.  Load the store whole once with
`store_load` and save it again with `store_persist_copy`.  Records that have their own value, and a
fixed default such as `= 3`, load by key as they are (#3148).

**A variant's new field gets its computed default from an older store.**  `V { id: integer }` became
`V { id: integer, n: integer = seven() }`: a store of the older program gave `n` 0 and said nothing, where
the same field in a struct got 7.  It gets 7 now, and so does a text or any other computed default (#3249).

**A vector of files closes them when it ends.**  On the interpreter, a `vector<File>` a function
value answered (`a = opened; q = a(p)`) could leave its files open until the program ended,
depending on what the memory had held before (#3155).

**A tuple written through a link to a local leaves nothing behind.**  `l = m` and `l = mk(4)`, with
`l` a link to a tuple in a variable, kept the memory of a list or a record in it until the program
ended, on the interpreter (#3161).

**The closures of a loop pass run their drop hooks in reverse declaration order.**  Where one
function value was copied to another in a loop (`g = a`), the hooks of the pass ran in an order that
followed from a hash.  They now run last declared first, as they do outside a loop (#3152).

**A parse error names the right column behind an accented letter.**  The column and the caret of
`json_errors()`, and the column in a record's `#errors`, counted bytes, so each `é` or `中` before
the fault moved them to the right.  They count characters; `(byte 10)` is still the byte (#3149).

**A `&hash` parameter fills a keyed field of a struct literal.**  `H { items: h }` with `h` a
`&hash` parameter stopped the program; it now copies the hash (#3150).

**In a loop, a closure keeps what it captured in an inner block until the pass ends.**  With
`k = f0; if c { q = D { n: i }; k = fn() { q.n }; } k()` in a loop, `q` was released at the end of
the `if`: its drop hook ran before the call, and the call could read another record's value.  `q`
now lives as long as `k`, as it already did outside a loop (#3137).

**In a loop, `??` on a value struct that is not there answers its default.**  With `w` a list
that the loop also writes, `(w[i] ?? V { x: -1 }).x` past the end of `w` gave the value of the pass
before, in this loop and with a field, a hash or a payload in place of the list.  It gives -1 now
(#3197).

**A library that runs in a process of its own says why it does not load.**  With
`placement = "process"`, a library that could not be loaded stopped the program with "malformed
error frame".  The message now carries the reason, with the file and the line.

**An append reads its list before a function value in it runs.**  With `f = count`,
`c.items += [f(c), f(c)]` gave the second call a list that already held the first item; both
calls now see the list as it was, as they do when `count` is called by its name (#3123).

**A `match` that takes a hash, a sorted or an index out of a struct leaves the struct whole.**
`match a { Box { h } => h[1]!.w }` in a function released the store of `a` when the function
ended, and the caller read freed memory or stopped with "a store was freed twice" (#3109).

**A name keeps the value it was bound to in more places.**  A plain bind is a copy, and these forms
were not: they wrote into the record they came from, or read one that was already released.

- a name taken out of a tuple, after the member or the tuple got a new value
  (`(a, c) = t; t.0 = mk(50); a.n`), also in a `match` on the tuple;
- a place inside a record that ends first, read after the block or in its next round
  (`for i in 0..2 { r = mk(i); x = r.sub[0]; }  x.n`);
- a place read through `!`, `?` or `??` put into a tuple (`t = (y.b!, 2); t.0.n = 9` wrote into `y`);
- `x = k.o; x.n = 3; x = k.q ?? o`, which wrote 3 into `k.o`;
- a part of a call's answer (`x = at(v, 0).o`), where the name takes another place in a second bind:
  the program stopped, as a store was freed twice.

**A default over a choice releases its record once.**  `r = (if c { f(a) } else { g(b) }) ?? R { n: 9 }`,
with the arms fields, literals or calls, could stop the program with "a store was freed twice", or run
an `operator drop` twice; the same over a `match`, and in a loop, a return or an argument (#3177).

**A `!` over a choice of a stored record and a call releases what the call made.**  In
`y = (if c { s.v[0] } else { maybe(3) })!`, where the record has an `operator drop`, the hook of the
record `maybe` made never ran and the record stayed behind; `?? return` did the same (#3192).

**A block that reads a list of droppable records answers what it read.**  As the last value of a
function, `{ v = make(1); len(v) }` answered 0 where the elements have an `operator drop` (#3134).

**`e = x?.sub[0]` no longer releases its record twice.**  The program stopped, or read released memory,
where `e` and `x` had the same type.  The same held for `x!.sub[0]`.

**A part of a record keeps its value when the record's name is given an element.**  After `x = mk(5)`,
`k = x.sub[0]!` and `x = o.sub[0]`, `k` read whatever was built next.  The same held for an entry of a
hash (`x = q.h[1]`), and for the item of a loop over a part of `x`.  A `&` link into the old record is
now refused there, as before a call's answer.

**A program follows its `loft.lock` at every run.**  An interpreted program that had run before kept
the release of that first run after `loft install`, `loft update` or `loft pin` wrote another one, and
a script that pins nothing kept it when a newer one was installed.  Both now read what the lock says,
and what is there.  The same holds for a copy of the library that comes to lie where the search
looks first: in a `--lib` directory, in `lib/`, or beside the script or the project.

**A call-stack overflow ends a production run.**  Interpreted, it was logged and the run went on with
an answer nobody had computed: a made-up number, or a crash of loft itself.  It is logged and stops now,
and a compiled program writes the log record too.

**An optional C library that is installed counts as available.**  Where a package names two optional
libraries and one is missing, a compiled program answered `c_library_available` false for both.

**A `??` in an `else if` no longer leaks its text.**  Run with the interpreter,
`if … { … } else if (name() ?? "") == "x" { … }` could leave the text of `name()` behind on every
pass, so a long-running program grew.  Compiled programs were right.

**`const P = S { … };` works in a program without `main`.**  A file of definitions alone that spelled
such a constant with the word `const` was refused with "Expect token ;"; without the word it was
accepted.

**A record or list read out of a call's answer is released once.**  `s = boxed(2)!.s`, `v =
boxed(2)!.v` or a list of a call's answer bound a second time could release the same memory twice,
and the program stopped with "a store was freed twice" or crashed.  So did a `match` with an arm
such as `2 => made(2)!`: the record the arm answered was already released when the caller read it.
Each is now kept until its last reader is done.

**A part of a `??` or `if` answer keeps its value.**  `b = (v[0] ?? d).inner` was a second name
for the record inside `v`: after `v.remove(0)` it read the next element, after a new value it read
that one, and a write through `b` landed in `v`.  It is now a view that is copied when its record
moves or is written, as `v[0]!.inner` always was.

**A `match` inside a guard no longer ends the names of the arm around it.**
`(x, y) if (match x { 3 => true, _ => false }) => x + y` was refused with *Unknown variable 'x'*.

**A nullable value built up in a loop and returned no longer stops the program.**
`g: R? = null; for i in 1..4 { g = pick(g, mk(i).r); } g!`, where `pick` may hand back the value
it is given, stopped with *a store was freed twice* on both backends.

**A `match` can be handed straight to a call.**  In `f(match g(x) { A { v } => v, _ => d })` the
value `g` answered was released before `f` read `v`, so `f` worked on freed memory and could answer a
wrong number.  The same goes for a `match` written into a literal or in front of `.method()`.

**A `return` in a loop releases the text a later line read.**  In a loop that starts with
`if r == "end" { return n; }`, a text read further down through `v[0]!`, `f(r) ?? continue` or a
block `{ … }` was left in memory by the interpreter, one per call.

**A lambda that walks a captured list keeps its place when another name changes it.**  In
`f = fn(q: O) { for x in o.items { q.items.remove(0); … } }`, called with `o` itself, the walk
skipped every other element, and an insert gave the new element again and again.  A lambda holding
one record under two captured names read missing values from a `sorted`, `index` or `hash`.  The
walk now gives each element once, as it does in a function handed the record twice, and a `sort`
or `reverse` of the walked list through the other name stops the program instead of mixing up
the walk.  Sort the list before the walk, or walk a copy (`c = o.items; for x in c { … }`); two
different lists are sorted freely.

**A function may answer a part of a document it parsed in the same line.**
`fn first(raw: text) -> JsonValue { json_parse(raw).item(0) }` stopped the program with "a store was
freed twice"; so did `field`, a `return` of such a part, and an `if` whose arms are such parts.  The
function now answers a copy of the part.

**A record named on a function's last line is released.**  Where an earlier `return` answered
another call (`if bad { return failed(); } … out`) and texts were added to two of the record's
lists, every call left one record behind, and its `operator drop` did not run.

**A link to a nullable field's record works in a lambda.**  `q = &o.o!` with `o` captured stopped
the compiler with an internal error, or lost the write where `q` was bound a second time.

**A link to a captured record works in a lambda.**  `f = fn() { l = &o; l.k = 9; }` lost the write,
read other bytes or stopped the program; it now writes `o`, as it does outside a lambda.  A
record that may be null can be linked too, and one given to it through the link is seen by the
function around the lambda.  Only a captured *parameter* that may be null is refused: use it by
its own name in the lambda, or copy it into a local first.  A `&` parameter that a lambda writes
only through a link is no longer refused as never modified.

**A link to a field of one enum variant takes no other variant.**  With `a: A` a field, `l = &h.a;
l = B { z: 7 }` left an `A` holding `B`'s bytes.  It is now refused, as `h.a = B { z: 7 }` is; give
the field the enum's type if it must hold either.

**Two closures over one value, built in different branches inside a loop.**  With
`if i == 0 { f = fn() { len(v) }; } else { g = fn() { len(v) * 2 }; }` in a loop, both closures
released `v`, and the program stopped with a store freed twice.  One of them now does.  Two such
closures that both change one number are refused, as they are outside a loop.

**A closure made in a loop keeps what it reads.**  `for x in v { if x.n == k { return fn() { x.n }; } }`
handed out a closure that read a list already released, and gave a wrong number without a word.  So
did a closure over a part of a value without a name (`v = made(i).items`), and one over an element
of that part or a link into it.

**A list that a closure may keep runs each `drop` when no closure kept it.**  With
`v = rows(i); if c { f = fn() { v[0]!.n }; }` in a loop, the elements of the passes that made no
closure were released without their `operator drop`, or at the function's end.

**A list a call answers runs each `drop` in a function called from a loop.**  `x = pair(i)` in such a
function was built in a buffer the caller uses again, and the elements' `operator drop` never ran.

**A closure that keeps a loop's variable keeps the list it came from.**  After
`for x in v { f = fn() { x.n }; }`, ending `f` ran the `drop` of one element and skipped the others.
All of them now run, once, also for a list with no name of its own (`for x in made()`).

**A record a function returns into a tuple inside a tuple is released.**  `t = ((mk(5), 2), 1)` never
freed what `mk` returned and never ran its `drop`, and neither did `t.0 = (mk(7), 3)`.  Returning
such a tuple built from a record written in place (`t = ((K { n: 5 }, 2), 1); t`) freed it twice.
So did a record chosen inside any tuple, `t = (if c { K { n: 4 } } else { mk(5) }, 2)`.

**A compound write inside a looked-up record is kept.**  `h[1]!.inner.n += 9` changed only a copy
where that field lies at the same place in its record as the key of `h` does in its own.

**A tuple copies what a function hands back.**  With `fn id(x: K) -> K { x }`, `t = (id(k), 2);
k.n = 9` changed `t.0` as well, for a record, a `hash` and a `sorted`.  The tuple now holds a copy,
as `u = id(k)` does.

**A `match` arm without braces does what the same arm in braces does.**  `0 => show(open(i))` left
what `open` answered unreleased where that is a vector, `_ => r = Res { id: 5 }` dropped the old
record without running its hook, and `0 => v = less(v)` in a loop emptied `v`.

**`v = next(v) ?? v` in a loop keeps `v`.**  It answered an empty vector from the second pass on, with
any default after the `??`, and so did `v = next(v ?? [])` for a `v` that may be null.

**Leaving a `par` loop early keeps the loops around it right.**  A `return`, a `?? return`, or a
`#break` or `#continue` of a loop around it left the `par` loop's results in place, and an outer
`par` loop then read them as its own; records and vectors leaked as well.

**A `par` loop's result runs its `operator drop`.**  In `for x in v par(r = make(x), 4) { … }` the
hook of `r` never ran.  It now runs at the end of each round, as for `r = make(x)` at the head of
an ordinary body, unless the body moved `r` away.  After a `break` or a `return` the results not
yet reached run theirs where the loop ends, in order.  A body may also give `r` another value.
So a program whose hooks never ran now runs them, and one that reads `r` after moving it
(`k += [r]; print(r.id)`) is refused, as the ordinary loop already was: read `r` before
`k += [r]`.

**An append that chooses its value runs each `operator drop` once.**  After `k += r ?? []`, `k += r!`
or `k += if c { r } else { [] }` the hooks of `r`'s elements ran twice, for `k` and for `r`
(loft#3097).  They now run once, for `k`; where the other value is taken, for `r`.

**A vector with an `operator drop` can be appended a line after its call.**  `r = make(); k += r`
stopped the compiler with `Incorrect var r` (loft#3098).

**A moved value read again in a one-line block is refused.**  `{ h = r; print(r.id) }` on one line, or
a loop's body like it, compiled and read a value that `h` had taken; it is now the error it already
was over several lines (loft#3099).  Read `r` before you hand it over.

**A `par` loop may answer any number of records or vectors.**  One of more than about 65,000 rows
stopped the program, for every row held a store.  Each worker now hands its rows over in one.

**A context argument of a `par` worker that names the element is refused with its reason.**
`for x in v par(r = f(x, x + 1), 4)` stopped the compiler: the argument is evaluated once, before
the loop.  Read what it needs of `x` inside the worker.  And `x#continue` in such a loop now
offers `r#continue`, the name that works there.

**A `par` loop inside a `par` loop's body no longer changes the outer result.**  In
`for x in xs par(r = f(x), 4) { for y in ys par(q = g(y), 4) { … r … } }`, `r` read the inner
loop's rows.  `r` is now a variable of its round: writing to it (`r += 1`) works too.

**`continue` in the body of a `par` loop goes to the next row.**  It ran the same row for ever.

**`s = r!` on a `par` result that may be missing copies the record.**  So do `r ?? d` and
`r ?? return`; the record was freed twice.

**Logging from several threads.**  Workers of a `par` loop that log at once shared one unguarded
table in a compiled program, and records could be lost or mixed.  Each thread now counts
and writes on its own, and its counts are added to its starter's when it ends.
The limit of `per_site` holds per thread while threads run side by side, so a loop with four
workers may write four times as many records of one line, on both backends.  Logging from
workers is also several times faster.  `loft` now reads a changed `log.conf` within about five
seconds under the interpreter too, as the documentation says.

**A failed check inside a `par` worker makes a production run exit 1 on the interpreter too.**  With
`--production`, an `assert` that fails is logged and the program goes on, and the run exits 1 at its
end.  When the check ran inside a `par` worker or an arm of `parallel`, the interpreter exited 0
(loft#3046); `--native` exited 1.  A script that reads the exit status sees such a run as failed now.

**A failed `assert` in a `par` worker that returns a text no longer crashes the interpreter.**  It
ended in a segmentation fault; it now stops the program with the assertion's message (loft#3047).

**A variant without fields that has a method of its own is no longer lost.**  With
`enum Mix { Dot, Sq { side: integer }, Gap }` and a method on `Dot` and on `Gap`, `m: Mix = Mix.Gap`
printed `null`, matched no arm, and `m.area()` answered `Dot`'s number (loft#3042).  It is now the
value you wrote.  **If you saved such values, save them again:** a file written by 2026.12.0 or
earlier holds `null` for each of them, and its method answers `null` where that release answered
another variant's.  Which variant it was is not in the file, so it cannot be recovered.  A variant
without a method of its own and the rest of the file read right, as does what you save from now on.

**A constant works wherever its type is declared.**  With `ONE = Pk { a: 3 }` written above
`struct Pk`, a function above both that printed `{ONE}` or a list of `Pk` printed nothing, and
`ROWS[1]!.a` there was refused.  Such a constant now reads the same from anywhere in the file.

**`x = { f()! }` no longer stops the program.**  Where `f` answers a record that may be absent, a
`f()!` or `f() ?? return` that ended a block, an arm of an `if` or `match` or the body of a
comprehension stopped with *a store was freed twice* on both backends.

**`f()!` over a `hash`, `sorted` or `index` releases what `f` built.**  `x = f()!` and
`f() ?? return` kept one collection in memory for every call, and a `match` with such an arm could
stop the program.

**`h += { [ … ] }` adds to a keyed collection.**  Written directly, `h += [K { … }]` added the
element.  Inside a block or an arm (`h += if c { [K { … }] } else { [] }`) the same literal
replaced everything `h` held, and could stop the program.  It adds now.  `h += f()!`, with `f`
answering a whole `hash`, is refused as `h += f()` is: it replaced `h` too.

**A vector of records that may be absent keeps which ones are.**  With `pick` answering an `R?`,
`v = [pick(0), pick(1)]`, `[for i in 0..3 { pick(i) }]` and `v.map(pick)` made a `vector<R>`: an
absent record became one with every field at its zero, and nothing said so.  The vector is a
`vector<R?>` now, and `v[i]` answers null where `pick` did.  Storing it in a `vector<R>` warns; use
`pick(i)!` or `pick(i) ?? …` for a vector without absent records.

**`f(1)!` through a function value gives its memory back** where the function answers a `hash`,
`sorted` or `index`; it kept one collection for each call.

**`"{len(o.g(2))}"` compiles where `o.g` answers a `hash`, `index`, `trie` or `spatial`.**
It ran with the interpreter, and `--native` refused it.

**A closure may use a vector you took from a field that is written later.**  With `vs = b.ds[0]!.vs`,
a closure that reads `vs`, and then a write to `b`, the program stopped at the end with a memory error.

**`(a, b) = (mk(1), mk(2))` works where `mk` answers a `hash`, `sorted` or `index`.**  Each member
was released twice, which stopped the program, and a swap `(a, b) = (b, a)` kept both collections
in memory.  Each name now has a collection of its own, as `a = t.0` gives.

**`any`, `all` and `count_if` take a vector of a library's private type.**  As `filter` does, they
hand each element to your function and never look at it.  A `map` over a keyed collection that
answers such a value keeps its type as well.

**A `match` that keeps a vector runs its elements' drop hooks at the end, not before.**  After
`hs = match k { 0 => other, _ => hs }`, the hooks of the elements `hs` keeps ran at that line, while
`hs` was still to be read.  They now run where `hs` ends, as they did with an `if`.

**A vector built by a loop and used on the spot runs each drop hook once.**  In
`len([for i in 0..2 { Res { id: i } }])`, where `Res` has a drop hook, each hook ran in the loop
already and a second time when the vector ended.  The same held for a `for` over such a vector, an
arm of an `if` and an operand of `+`.  Now each hook runs once, when the vector ends.

**`loft registry list` and `loft registry check` find the registry again.**  Both answered "no
registry file found", also right after `loft registry sync` (loft#3038).  They now read the signed
index that `loft install` uses, also offline.  `list` names the yanked and deprecated versions of
each package, and `check` fails when a yanked version is installed.

**A `return` that is a whole match arm no longer stops the interpreter.**  With
`Stop => return if found { E { a: 1 } } else { null },` beside an arm that goes on, the
interpreter could stop a correct program with "a store was freed twice" (loft#3020).  A compiled
program was right already.

**`loft test --native` judges every function of a file that has a `main`.**  It ran the program
once and gave that outcome to each of them, so a failing one was reported as passed.  A compiled
`main` that takes the file's `@ARGS` now receives them too.

**A closure may capture a link to a text field.**  `q = &o.name; f = fn() -> text { q }` crashed
the interpreter.  The closure now holds the text the link read when the closure was made, as it
does for a link to a text variable.

**`loft test --native` releases a closure that a test answers.**  A function without parameters
that returns a closure over a vector or a record was reported as leaking when the test runner
called it.

**A vector bound to a call or to itself keeps what it holds.**  After
`w = if c { f() } else { w }`, where `f` is a function value, `w += [x]` answered `[x]` alone:
everything `w` held was gone.  In a loop, `w = if c { grow(w) } else { w }` lost it as well, for a
named function too.  Both now answer what they say.  In the same shapes, a call through a function
value that ends a block (`total({ …; f() })`), or whose answer is dropped, no longer leaks, and
`w = if c { f() } else { g() }` no longer frees a store twice.

**A closure made in a loop and kept after it has its own copy of what it uses from outside.**
`for e in v { if e.n == k { c = e; f = fn() { c.n + len(v) }; } }` stopped with "a store was freed
twice" once `f` was used behind the loop.  It runs now.  Where a copy could give another answer —
`v` is written after the closure is made, or a `drop` runs when it is released — the closure is
refused, and the message says what to write instead.

**A closure that captures a value and a part of it frees the value once.**  `q = o.i;
fn() { q.a + o.k }`, with `o` a local of the function that answers the closure, freed `o` twice,
and ran a drop hook in it twice.  The same held for an element, a loop variable or a link into a
captured value, and for one closure captured under two names.

**A whole value written through a `&` variable releases the one it replaces.**  With
`fn swap(q: &Res) { q = Res { id: 2 }; }` and an `operator drop` on `Res`, the old value's hook
never ran and the new value's ran twice, once inside `swap`.  Now the old value is released at the
end of the write, and the new one once, by the variable that holds it.  The same holds for an
enum, a value that may be null and a vector.

**A choice written through a link to a variable.**  After `q = &v`, `q = if c { Res { id: 2 } }
else { mk() }` stopped the program with "a store was freed twice", as `match` and `??` did, and a
drop hook of the new value ran twice.  The value is now copied into what the link names, once.
Where that may be null, an arm of `null` empties it.  A native build that refused such a program
with a C error compiles it.

**A choice whose condition reads the record it replaces.**  With an `operator drop` on `Res`,
`b.r = if b.r.id == 1 { mk() } else { Res { id: 3 } }` ran the hook of the literal twice, and left
the record `mk` made behind.  Each is now released once.

**An element replaced by a record from inside itself.**  `a[0] = a[0]!.left[0]!` stored a stale
value without its children; `a[0] = a[0].left[0]!` was right.  Both now store the record read.

**Two records made in one function, each captured by a closure, compile.**  Where their elements
had a drop hook and each record was handed to a function with its closure, the compiler never
finished.

**A closure that captures a part of a value runs every drop hook of the value.**  `q = &o.i;
fn() { q.n }` captures `o` too, so the hooks in the rest of `o` run, and `o` is freed once.  Two
programs that compiled before are now refused, as they were where the closure names `o` itself: a
copy of `o` where it has a drop hook, and two closure fields of one struct that each capture a link
to a part of `o`.

**A closure keeps its own copy of what a plain bind holds.**  `c = o.i; d = o.j` captured by two
closure fields of one struct read freed memory once one of them was replaced, and a closure in a
field that changed `c` changed `o.i` as well.

**A closure called straight from a call that may hand back its argument is released.**  In
`f = made(4); either(c, f)()`, where `either` answers `f` or a closure of its own, the one it made
was never freed, and handed on (`run(either(c, f))`) a closure could be freed twice.  Answers do
not change.  Where `f` counts or otherwise writes what it captured, name the answer first:
`g = either(c, f); g()`.

**A function that ends by calling an unnamed closure answers what that closure answers.**
`n = made(1); pick(c, n, made(2))()` as a function's last expression answered a number out of
nothing, or stopped the program where the answer was a struct or a vector; the native build
refused it.  It now answers the call.

**A closure called through a `&` stays with its owner.**  With `f: &fn() -> integer`, or
`l = &f`, the first call released the closure: `l() + l()` stopped the program, and
`h = f` followed by `f = made(f() + 1)` through the link changed what `h()` answers.

**A closure made by a call that was given another closure is released.**  `either(c, f)()`,
where `either` calls `f` and answers a closure of its own, left that closure and what it captured
behind on every call.  A function that sometimes hands `f` itself back still does.

**A closure made for another call is released by the function it is given to.**  In
`either(c, copy(f))()`, where `copy` only calls `f` and `either` may hand its closure back, the
answer and what it captured were left behind on every call; `a = either(c, copy(f))` in a loop
stopped the program.  The same holds where the argument is a branch that makes one in every arm.  So is the
answer of a function in another file that only calls its argument.

**A closure name given another closure after a lambda captured it.**  `f = made(1); g = fn() { f() };
f = made(2); h = fn() { f() }` followed by returning `g` or `h` stopped the program: one of the two
closures was released twice.  In a loop, `g = fn() { f() }; g(); f = made(i)` leaked one closure per
pass.  Both now release each closure once.

**A generator made by calling a closure keeps that closure.**  `f = mk(1); h = f(5); f = mk(9)`
followed by a step of `h` read what the first closure captured after it was released, and gave a
wrong number or stopped the program.  The closure now lives as long as the generator it answered,
also when the generator is returned or stored in a struct.  One case is still wrong: returning such
a generator from a function that goes on using the closure, or a value it captured, after the call.
Make the closure in the call itself there (`mk(5)(1)`).  A generator that is dropped before its end
releases the closures its own variables hold.

**A value written into a tuple member is the tuple's own.**  `t.0 = x`, where `x` is a parameter,
a field of one, or what a call answers of its argument, stored the caller's value itself: a later
write through `t.0` changed `x`, and the program could stop when both were released.  The value is
copied in, as a write to a struct's field copies it.  Where it owns a resource, such as a file or
a GPU device, a second copy is refused at the write, as it already was in `(x, 5)`.

**A function may return a closure through another call.**  `f = made(1); same(f)`, where `same`
returns the function it is given, freed the closure as the function ended, and calling the result
crashed.  So did `r = same(f); r`, a call in an arm of an `if`, and a call given one closure with a
name and one without (`larger(f, made(2))`).

**A closure a call answers is released once, wherever it goes.**  Handed straight to another call
(`same(made(6))()`), chosen by a branch (`a = if c { f } else { made(2) }`) or replaced under a
condition (`if c { f = made(2); }`) and then captured by a closure you return, it was freed twice,
read after it was freed, or never freed.  Some shapes still are: a variable that a closure
captured, given another closure and captured again; and the answer of a call that hands back the
closure it was given or makes one, called without a name (`either(c, f)()`).  Give each closure,
and such an answer, a name of its own there.

**A call handed an element is no longer refused for a growth that cannot move it.**  In
`f(h, x)` with `x = &h.items[0]`, a callee that appends to another field of `h` — one that holds
no such element, as `h.tags: vector<integer>` — while still using its element parameter was
refused as though it moved the element.  Only a field that can hold the element now counts.

**A struct whose field holds a lambda over that struct is freed.**  After
`h.f = fn(n) { n + h.x }`, `h` was never freed, nor were two structs whose fields each held a
lambda over the other, so a loop that built one each pass kept every one.  Each is now freed
once, at the end of its scope, as any struct is.
**A library's generic methods are found by every build.**  A program that called one on a
generator, a vector or another library's type, such as `count_from(1).take(2)`, built the first
time and then failed with "Unknown field" until the library was changed.

**Generic functions over generators work with every item type.**  `peek(g)` and
`t.src#next` inside a generic function, a vector rebuilt from itself in a generic generator, and
a generic generator that yields an item its argument keeps, crashed, were refused or gave a
missing item.  They now give the item, and a yielded or returned item is a copy of its own.
**A generator that has ended answers null for `float`, `single` and `boolean` too.**  The
interpreter answered `-0` or `false`, so `g#next ?? break` never left its loop.
**A vector taken from a generator is always released.**  Used directly in a text, as an
argument or in an `if` arm, it stayed in memory until the program ended.
**A generator's step in one arm of a branch is taken once.**  `if b { g#next } else { peek(g) }`
as a function's answer stepped twice and skipped an item; bound to a variable, in a `match` or
before `??`, it kept the item in memory until the program ended.
**A saved store converts when a type that holds itself changes.**  A list (`next: N?`) or a tree
whose struct or enum gained, lost or widened a field was refused as a changed kind.  It now
converts, also when the change makes a type start or stop holding itself.
**A saved store loads however deep its values nest.**  A list (`next: N?`) of more than about
4000 nodes, or as deep a nest of vectors, was saved and then refused when loaded.  Any length
now loads, and converts when its type has changed.
**Stopping a generator early no longer crashes a compiled program.**  This happened when an item
was read with `?? break` inside an `if` and the loop over the generator stopped at a later
`yield`.
**A bind from a branch in a loop no longer empties its vector.**
`for … { v = if c { f(v) } else { v }; }` answered an empty vector from the second pass on,
with nothing said, where `f` builds its result as a vector — also with a `match`, or a block,
as the value.  The call was handed the storage `v` itself lived in, and `f` clears its result
before it reads its argument.  The bind now takes storage of its own, as the plain
`v = f(v)` in a loop always did, also where the function goes on to answer `v`.
(loft#2988)

**Cursor fixes.**  A walk over a cursor keeps the collection it started with when the write
that replaces it stands in a callback the walk is handed
(`map(h as iterator<P>, |p| { h = other(); … })` read the released collection).
`v = [for y in v as iterator<integer> { y + 1 }]` inside a loop no longer answers `[]` from
its second turn.  `v[1..3].map(f)` and `v[1..3].filter(p)` answer a vector, as `map(v[1..3], f)`
does.  A cursor over a vector of functions (`fs as iterator<fn(integer) -> integer>`)
and any generic function over one read the function; the interpreter crashed and `--native`
refused the program.  A cursor over a keyed collection inside an interface's default method
compiles.  In a sandbox, a function that reaches an ungated standard-library generic
(`map` over a generator) is admitted without `allow_libs = ["coroutine"]`, and an instance of
a gated generic function is held to the gate.

**A match capture keeps what it bound when the subject is written another way.**  In
`match e { Wrap { inner } => { … } }`, writing `e` through a link (`l = &e; l = Empty`), handing
it to a function that replaces it, replacing the vector element a loop is on, or the consumer
of a generator replacing it between two steps made `inner` read freed memory or the new
variant's bytes.  It now reads what it bound, as after `e = Empty`.

**Smaller match fixes.**  A `null` arm on a `boolean?` written first no longer takes `false`.  A
rest pattern (`[x, ..rest]`) in a generic function reads its elements at the right size; it
crashed the interpreter and was refused by `--native`.  A `null` arm after `[]` and
`[x, ..rest]` is accepted.  A float literal pattern is accepted at 32 bits.  `true` and `false`
are accepted as slice elements.  A guard that changes the subject through a closure or a link
is refused, as one that changes it by name is.

**An empty `[]` handed to a `vector<…>?` parameter is an empty vector.**  It stopped the
compiler with an internal error, or the C backend refused the program.  A non-empty list and a
non-null parameter were not affected.

**More recursions run as loops, to any depth.**  A function that calls itself as its last step
now runs as a loop when it holds a local whose type has `operator drop` (the hook still runs once
a round), when it hands on a value-struct parameter, and when it appends to a text parameter and
hands it on (`s += "x"; f(n - 1, s)`), returning it at the end or not.  Each of these stopped at 10 000 frames before, and the
first said nothing about it.  `warning[tail-call-not-jumped]` now gives the right reason for the
shapes that still stay a call, a tuple parameter among them, and says that the 10 000-frame
limit belongs to a development build.

**A variant's name means its own record above the enum too.**  `fn area(self: Circle)` written
above `enum Shape { Circle { … }, … }` was taken as a method on `Shape`, so a call through the
enum was refused; a field or a return typed `Circle` there was warned about as if it could hold
another variant.  It now reads as it does below the enum.

**A method may be declared above its enum.**  A method on an enum whose variants hold fields,
written above the enum, was not found: `vd.take_v(4)` was not read as a call.  It now works in
either order.

**A default may pass a parameter to a function declared below it.**  `fn seq(c: integer, at:
integer = twice(c))` was refused with "Unknown variable 'c'" when `twice` came later in the
file, and compiled when it came first.  It now compiles in either order, for every earlier
parameter, a method's `self` included.

**Two parses in one process no longer garble the cached standard library.**  When the cached
copy of the standard library was missing, two threads of one process that both saved it (the
language server, a test harness) wrote it through the same temporary file.  One of them then
stopped with an internal assertion, or the other read a damaged copy.  Each file written aside
and renamed into place now has a name of its own.

**An element a function found stays usable while another field grows.**  With
`d = find(w, 7)` answering an element of `w.items`, the call `grow(w, d)` was refused when
`grow` appended to a different field, `w.log`: the check could not tell which field the
element came from, and read it as possibly any of them.  It now asks `find` itself, through
further calls when `find` hands the question on, and refuses only when the field that grows is
the one the element lies in.

**A slice can be written whole through a `&vector` parameter.**  `fn f(v: &vector<integer>, o:
vector<integer>) { v = o[1..3]; }` was refused as a change of type to an iterator; it now
replaces the caller's vector with the slice's elements, and `v = v[1..]` keeps the tail of the
vector itself.

**A closure in an enum variant's payload is released with the variant.**  `F { f: fn() ->
integer { len(v) } }` built in one function and released in another left `v` allocated.

**A vector handed on to a function that replaces it stays the caller's.**  With
`fn set(h: &vector<E>) { h = [...] }`, a function `fwd(h: vector<E>) { set(h); … }` changed
the vector of whoever called `fwd`, where the replacement belongs to `fwd` alone.  `fwd` now
reads the new vector and its caller keeps its own; a `h.clear()` or `h += [...]` handed on the
same way still reaches the caller, as it does through `h` itself.  Where `set` replaces the
vector on only some paths, the call is refused with a message that says what to write
(loft#2858).

**A whole write through a `&` collection parameter handed a field keeps the record.**
`set(w.h)`, with `set(h: &hash<E[k]>) { h = [...] }`, read the field's old contents afterwards
and then stopped the program with "a store was freed twice": the write released the record
the field lives in.  The field now holds what was written, and the record is untouched
(loft#2857).
**`loft fmt` keeps `<=>` whole and a function's type variables tight.**  It wrote `a <=> b` as
`a <= > b`, which does not compile, and `fn first<T>(v: vector<T>)` as `fn first < T > (…)`.

**A loop keeps the collection it walks when the body replaces it, with the changes made before.**
`for e in db.bags["m"]!.items { … db.bags += [Bag { name: "m", … }]; … }` replaces the record
the loop walks inside.  The loop stopped early over a `hash`, mixed the old items with the new
over a `sorted`, and crashed over an `index`.  It now goes on over the items it walked.  A loop
whose body replaces what it walks (`v = …`) lost the removals and inserts it made before that
line, even when the line was never reached; it now follows them up to the replace (loft#2853).

**A closure built inside a loop over a loop variable keeps the loop's vector intact.**  `for e
in v { if e.n == 2 { f = fn() -> text { e.t } } }` emptied `v` after the first element, crashed a
compiled program, and read garbage when the closure was over a field bound in the loop
(`x = b.inner`).  The vector and the struct now stay as they are, the closure reads the element
it was built over, and a closure over the loop variable's own copy no longer leaks the copies of
the passes after it (loft#2835).

**A loop follows a change made by a closure it calls.**  `drop = fn() { v.remove(0); }` and then
`for n in v { if n == 2 { drop(); } … }` skipped or repeated an element, because the loop did not
see that `drop` changes `v`.  The same held for a closure handed to a function that calls it,
and for a closure that changes the vector it is given (`apply(v, fn(w) { w.remove(0); })`).  Such
a loop now goes on from the element it stood on.  A closure that sorts the vector, called inside
the loop, is now refused when the program is built, as a sort written there directly already
was (loft#2840).

**A library function that returns text takes a function literal or a function name.**  Run with
the interpreter, `lib::tag(v, fn(x: integer) -> integer { x + 1 })` or `lib::tag(v, lib::ten)`,
where `tag` comes from a library and returns `text`, crashed, stopped with an internal error, or
gave an empty text.  It now runs as it does compiled (loft#2842).

**`x#index` after `x#remove` names where `x` was.**  In a loop over a vector, `x#index` read
after `x#remove` gave the position before the removed element, so `v[x#index]` read the one
before it instead of the one that followed.  It now gives the position `x` was removed at, as
`v.remove(x#index)` always did (loft#2844).

**A loop and a library change the same vector and see each other.**  Run with the interpreter,
a loop over a vector whose body calls a library function that removes from it skipped the next
element, and so did a loop inside a library function whose function argument removed from it.
Sorting the vector there went unnoticed.  Both now answer as they do compiled, and the sort
stops the program with its message (loft#2843).

**A loop over a vector no longer skips an element, or runs forever, when a function it calls changes
that vector through another parameter.**  `for n in walked { helper(c) }` with `walked` being
`c.items`: when `helper` removed from `c.items`, the loop skipped the element after the removal, and
when it inserted, the loop never ended.  It happened only in a program with no other loop over a
field as deep as the one changed, so adding an unrelated function could make it go away (loft#2779).

**A loop over `vv[k]!`, `vv[k]?`, `a ?? b` or an `if` that picks a vector follows the changes to
it.**  When the loop's body inserted into or removed from `vv`, or removed from the vector itself,
the loop stopped one element short; when `vv` grew, the program could crash.  Such a loop now
gives every element once, as a loop over `vv[1]` did (loft#2833).

**A change to another vector no longer moves a loop's `x#index`.**  Removing from `vv[0]` while
looping over `vv[1]`, or from a copy `x = vv[1]`, made `x#index` one off for the rest of that
step (loft#2834).

**A record written through a link to a local is a copy, wherever it was read from.**  After
`p = &l`, `p = v[0]` (or a hash element, an element of a `sorted` or an `index`, an optional
field) made `l` the element itself: a later write through `p` changed the collection, and the
program could fail at exit or read a freed record.  `l` now gets a copy, as it already did from a
field or another local.

**A whole write through a link to a keyed element keeps its key.**  `e = &h["two"]; e = R { … }`
stored the new record's key, so neither `h["two"]` nor the new key found it.  The element now
keeps the key it sits under, as `h["two"] = R { … }` does.

**A write through a `&integer` (or other scalar) parameter is seen by the caller's loop.**  In
`for … { inc(c.n); s += c.n; }` the compiled program could keep reading the value of `c.n` from
before the loop; a by-value copy of the same record handed beside it read the old field too.

**The null-store warning at a `&` parameter suggests only what compiles there.**  It no longer
offers `!` or `?? <value>`, which a `&` parameter refuses.

**`loft compat check` no longer charges a dependency's record changes to your package.**  It
compares the records your package stores: its own, and the ones its `pub` functions take or
return or its records hold.  A dependency that reshaped some other record and declared that
with its own data floor used to make every package depending on it fail the check, unless it
declared a break of its own.

**`#remove` and `+=` work in a loop over a `hash`, `trie` or `spatial`.**  `for e in h { if …
{ e#remove; } }` removes the record from the collection, as `h[e.k] = null` does, and the loop
goes on with the next one; it works on a box or prefix slice too (`for p in xs[(0, 0)..(9, 9)]`).
Adding to the collection in the loop body is allowed: a record added while the loop runs is not
visited.  Both used to be refused when the program was built.

**`#remove` in a loop over a function's answer ends.**  `for x in make() { … x#remove … }` called
`make()` again at every removal and ran for ever; it now removes from the vector the loop walks.

**A store with an `else` that does not fit its slot logs nothing.**  `h: u8 = 250; h += 10
else { … }` ran the arm and also wrote a `range_defaulted` line to the log; with an `else`, the
arm is the whole answer, as it already was for an index past the end or an absent key.  Without
an `else` the line is written as before.

**`--native` keeps every function in the call chain.**  A function answering a text, a
struct or a tuple had no frame in a compiled development build: an `assert` or `panic` inside
it printed no `in fn … ← called from` lines (or left the function out of the middle of the
chain), and a recursion through it was not counted, so it ran past the 10 000-call limit where
the interpreter stops.  Both now behave as on the interpreter.  A `--ship` build is unchanged.

**A `sorted`, `index`, `hash`, `spatial` or `trie` collection can be printed.**  `"{c}"` on one
was refused ("Cannot format type sorted<B[key]>") unless it was a struct's field.  It now renders
as the list of its records, in key order, as a vector does — `:j` and `:#` included — and it
satisfies `Printable`, so `c as text` and a `<T: Printable>` generic take it.

**A recursive function answering a tuple from an `if` or `match` arm runs to any depth.**
`fn f(n, s) -> (text, integer) { if n == 0 { (s, n) } else { f(n - 1, s) } }` stopped at 10 000
frames (or crashed under `--native`) for a tuple with a text, struct or vector member, while the
same call as the body's last line ran to any depth.  The arm form now runs to any depth too.

**A bare builder call loads its library on its own.**  A program that named a trigger-enabled
library only through a declared builder (`b = bag(words)`, then `len(b)` or a `for` over it)
halted with "Incorrect var … on n_bag"; one that also called a method of the result worked.  It
now works either way, on both backends.

**A generic enum's variant in a record update gets one refusal with a cure that compiles.**
`P { a: 9, ..b }` on an `enum G<T>` suggested `x: P<integer> = …`, a type that does not exist; it
now names `x: G<integer> = …`.  `b as P` read `Unknown cast from G<integer> to P` and, as an update
base, set off four more errors; it now says once that a generic enum's variant has no type of its
own and names the `match`.

**A closure can keep a struct whose field is a closure over an outer value.**  With
`g = fn() -> integer { w = W { f: fn() -> integer { o.n } }; w.f() }`, a second write of the field
inside `g`, or another function that writes it, stopped the program with "a store was freed twice".
A closure kept there may also call an outer closure whose name another writer of the field uses for
a value of its own; the compiler refused that.

**A recursion that rebuilds every node frees what it builds.**  `fn dbl(x: Expr) -> Expr {
match x { Num { v } => Num { v: v * 2 }, Add { l, r } => Add { l: dbl(l), r: dbl(r) }, … } }`,
every arm a new variant over its own calls, answered right but left one store behind per child
call, on both backends.  It now leaves none.

**A `-> S?` that answers a call's answer answers null for a miss.**  `fn find(t: Tree?, k:
integer) -> Tree? { …; find(t.right, k) }`, and the same with the call in an `if` arm or as
`hit(c, k) ?? find(c.next, k)`, answered a record of defaults where the call answered null:
`find(t, 9) == null` was false and `.key` read 0, and for an enum with fields `find(…) == null`
read in place was false where the same answer bound to a local was null.  Both backends, with
no diagnostic.  It now answers null.

**`f(…).field ?? d` on a call's vector field frees it once.**  `len(pick(5).d ?? [9])` read in
place, where `pick` answers a record, freed that record's store twice on both backends.

**A place return fills and empties a nullable record.**  With `fn pin(h: H) -> &I? { h.inner }`,
`pin(h) = I { a: 7 }` left an absent `h.inner` absent and `pin(h) = null` left a present one —
by name and through a function value (`g = pin; g(h) = …`) alike.  Both now write the slot, as
`h.inner = …` does, for a `vector<I?>` element too.  **Refused now:** a writable `-> &T?` whose
place may be missing rather than hold a `T?` — an element by index (`s.enemies[i]`), a lookup by
key, a field that is never null.  Declare it `-> &T` to write it (`!` after the read where the
program guarantees the element), or `-> const &T?` to read it; read-only lookups such as
`cbor`'s `get` are unchanged.

**A place return through a function value reads the right record.**  With `fn rkid(t: Tree)
-> &Tree? { t.right }`, a call by name worked but `g = rkid; g(t).key` printed a garbage number
(`12884901901` for `6`) and `g(t).key = …` wrote outside the child — through a variable, a
parameter of function type, or a lambda.  It now reads and writes the child, as the call by
name does.

**A link to a nullable record fills and empties it.**  `r = &p.inner; r = I { a: 7 }` (with
`inner: I?`) left an absent `inner` absent and a present one unchanged, and `r = null` left it
present, though reads through `r` and `r.a = …` worked; a `vector<I?>` element the same.  The
write now lands as `p.inner = …` does.

**A nullable field of a recursive type can be filled or emptied through any place.**  With
`struct Holder { u: Tree?, … }`, `pl(h) = Tree { … }` (`pl` declared `-> &Tree?`), `r = &h.u;
r = …` and `r = null` were silently lost when `h.u` was absent (and the link's write over a
present one too), while `h.u = …` worked.  Such a field is now stored as a child record, as
`left` and `right` inside a `Tree` already were, so every place that names it writes it.  The same
now holds for a `Tree` itself: `g = rkid; g(t) = Tree { … }` and `g(t) = null` (a function
value of `fn rkid(t: Tree) -> &Tree? { t.right }`), and a place return of a `vector<Tree?>`
element, fill and empty the slot; they were lost before.  A value read from the slot's own
tree (`rkid(t) = t.right.right`) moves up as `t.right = t.right.right` does.

**A generic enum's variant names its type argument.**  With `enum Opt<T> { No, Yes { v: T } }`,
`o = Yes { v: 5 }; has(o)` was refused ("`has` cannot tell what T is") although the field
names `T`, and only an annotation (`o: Opt<integer>`) cured it; a recursive `Tree<T>` built
inline the same.  The variant now binds `T` as its enum does.  `has(No)`, whose value names no
`T`, said "Unknown definition n_has"; it now names `T` and the annotation that cures it.

**A function returns a tuple field as a place.**  `fn pair(h: Holder) -> &(integer, integer) {
h.p }` was refused ("must return an addressable place in one parameter") although `q = &h.p`
links the same field; so were an element of a `vector<(…)>` parameter and a `&(…)` parameter
returned whole.  Each is now the place it names: `pair(h).0 = 5` writes `h.p`.

**An operator takes a variant on its left.**  `a = Num { v: 2 }; b = Num { v: 3 }; a + b` was
refused ("No matching operator '+' on 'Num' and 'Num'") where `Expr` declares `operator plus`,
though `a.dbl()` found `Expr`'s method; `-a`, `a < b` and `Num { v: 2 } + Num { v: 3 }` the same.
A variant on the left now takes its enum's operator, and one the variant declares itself is
still chosen first.

**A `-> vector<T>?` answered by an early `return` frees what it answers.**  `fn b(…) ->
vector<integer>? { if … { return [k, 1]; } null }` kept its answer in a store of its own, so a
function handing it on — `b(c, k) ?? b(c.next, k)`, a call in an `if` arm, a recursive `??`, or
`x = b(c, k) ?? return null; x` — left one store behind per call, and the recursive form freed one
twice on the interpreter; whether it leaked also turned on which function was declared first.
It now leaves none, in either order, on both backends.

**`loft test --native` names an `exit(n)`.**  A test that called `exit(2)` was reported as
`native run failed (exit 1)`; it now reads `exit(2)`, as on the interpreter.

**A field's default may call a function declared below its struct.**  `struct S { ids:
vector<integer> = mk() }` above `fn mk()` gave an empty vector, a wrong text or a crash where the
same program with `mk` first was right.  The order no longer matters.

**A default on a nullable record field is used.**  `b: B? = B { x: 3 }` left the field null when a
literal did not name it.

**A function that calls itself last and answers a text releases what the block it leaves owns.**
Each round of such a recursion kept one record, vector or text that the block around the call had
made, so a deep recursion grew in memory.

**A generic function over `text` releases what a `[.., last]` pattern binds.**  Matching the rest of
a slice inside another match kept one small buffer per call on the interpreter.

**An arm that returns on every path leaves the other arms alone.**  In
`cost = match kind { 1 => { if member { return 5; } else { return 6; } }, _ => 7 + kind }` the
interpreter answered null for every other `kind`; a compiled program was right.  A record handed
back straight from such a `match` was right in 2026.12.0, every other form was wrong there too.

**A loop's item keeps its value when the body replaces the record it came from.**  In
`for k in x.sub { x = y; s += "{k.n} "; }`, where `x.sub` holds more records of the type of `x`,
the write to `x` released the record `k` lies in, so `k.n` answered another record's value in that
round.  2026.12.0 was right.  `k` now keeps its value to the end of the round.

**Two closures over one local that was bound twice may each be returned.**  In `k = lf(7); k = lf(i);
g = fn() { k.n }; if c { return g; } return fn() { k.n }`, the closure that stayed released the record
the returned one reads, which then answered another record's value.  It passes the record on now.

**A loop over a field of a nullable local keeps the collection it walks.**  In
`for k in x!.sub { x = mk(50); s += "{k.n} "; }`, with `x: K?`, the loop went on over the new value
of `x`, so the first round was right and the next ones read the other record's elements.
2026.12.0 was right.  The loop now goes on over the collection it started with, as
`for k in x.sub` does.

**A loop keeps the collection it walks, whatever names the record that holds it.**  When the body
gave that record a new value, a loop over a field went on in the new collection if the record was a
member of a tuple (`for k in t.0.sub { t.0 = mk(50); … }`), was read through `x?`, was bound by a
pattern (`if x is Nd { ts } { for k in ts { x = k; … } }`), was reached through a `&` link of such a
place, or was the item of an outer loop.  The loop now goes on over the collection it started with.

**A returned closure keeps a value that was bound a second time through `!` or `??`.**  In
`k = lf(7); k = b.o!; return fn() { k.n }`, and with `b[0]!`, `h[3]!.l!`, `t.0.o ?? d` or `mk().o!`,
the function released the record the closure still reads, so the closure answered another
record's value.  The closure now takes the record along.

**A closure in a function called `u` runs like any other.**  In a function called `u`, or with a
name starting with `u_`, a closure over a variable that was given a second value stopped the
program ("a store was freed twice") or leaked one value.  Any other name was right.

**A value answered by a function that was handed a `&` parameter keeps its value.**  With
`fn rd(f: &H) { cur = first(f); f.a = []; … }`, where `first` answers an element of `f` or a new
record, an interpreted program read the element after it was gone: it answered the new value, or
stopped on freed memory.  `cur` is now a copy, as it was in a compiled program.

**A returned value bound again to another variant holds that variant's fields.**  A function that
built `x = V { n: 1 }`, then `x = I { c: …, t: …, f: … }` or `x = make()`, and returned `x`, could
answer `null` or a wrong child for fields it had just written, or stop.  It is how a tree is built
over several steps (#3076).

**A write into a nullable field of a loop variable reaches the element, whatever is written.**  In
`for k in x.m { k.o = f(1); }` the value was lost when it came from a call or was `null`; a literal
arrived (#3070).

**A returned closure keeps what the closure inside it captured.**  With `f` bound to one closure over
`v`, and to another in a branch, `return fn() { f() + 1 }` could read `v` after it was released: a wrong
answer, or a stop (#3073).

**A closure over `k = part(x)` changes `k` only, also where a `??` read `k` first.**  With
`y = k.o ?? k.f` before the closure, the program stopped ("a store was freed twice").

**A closure over a variable whose name ends in `__exit` runs like any other.**  It stopped the
program ("a store was freed twice") where the closure stands in a struct field, or where the
variable came from a pattern.

**A hash gives back the room of the rows it lost.**  A `hash` that held 20,000 rows and lost all but 100 kept
the table of 20,000, and every walk over it read that whole table.  The next row added now makes the table
again at the size of what is left, and `store_reclaim` can then return the memory.  A hash whose rows come and
go keeps its size, where its table used to double each time it filled up with removed rows (#3116).

**A closure kept from an earlier pass of a loop can be replaced after the loop.**  With `if i == 0 { s = f; }`
in a loop whose closures share a struct, writing another closure to `s` afterwards could stop the program ("a
store was freed twice").

**`null` in one branch no longer leaks what the pass before it made.**  In a loop, `h = H { f: if i == 1 { null }
else { make(i) } }` kept the record of the pass ahead of the `null` until the program ended; so did a `match`, a
field write and a list's element.

## 2026-12

### May need a change in your setup

**No Intel Mac download any more.**  The release ships bundles for Windows, Apple Silicon Macs
and Linux.  GitHub no longer offers a lasting Intel macOS machine, so an Intel Mac bundle could
only be cross-built and never run before it shipped, and loft ships only what its CI has run.
On an Intel Mac, build loft from a source checkout (`make install-user`), or keep 2026.11.0,
the last release with an Intel Mac bundle.

**One compiled backend: C.**  `--native` builds through a C compiler, and so do `--html`,
`--native-wasm`, `--native-android` and the libraries a program uses; the Rust code generator is
gone, and compiling a loft program needs no Rust toolchain.  `--native-rust` and
`LOFT_NATIVE_BACKEND=rust` are refused, naming `--native`.  The second line of `loft --version`
and the `loft test` summary name the C compiler a native build uses, or say there is none.  A page
built with `--html` that runs `par` needs WASI's threads library to use more than one thread:
`make wasi-threads-sysroot` installs it (see New).  `loft introspect --show-rust` and `--rust-out` and the REPL's `:rust`
are gone: `--native-emit <file.c>` writes the C a program compiles to.  `loft cache warm` no longer
takes `--runtime` or `--no-runtime`.

### May need a change in your code

**`store_load` checks every file it reads, and `store_load_untrusted` is gone.**  `store_load`
now checks a saved store's record numbers and lengths before it uses the file, as
`store_load_untrusted` did, and refuses a damaged or edited file with a line saying what is
wrong.  Replace `store_load_untrusted(r, path)` with `store_load(r, path)`.  Loading a large
file takes longer (up to about half again; a small file is unchanged); in return the program
reading the data no longer pays for checks in its loops.  A `.guard` that does not match its
file is still reported and the file read, as before.

**Writing into a constant is an error when the program is built.**  `NAMES[0] = …`,
`NAMES += […]` and the same inside a closure used to stop the program when the write ran; now
the program does not build, and the message says what to do: bind the constant to a local
(`v = NAMES`, which copies) and write the local.  Passing a constant to a function that
changes its argument still hands it a copy.

**A library's native part is C.**  A package whose `loft.toml` declares a native library of its
own in Rust — `[library] native`, `[native] crate`, `[native.functions]` or `[native.wasm]` — is
refused where it is used, at that line, with the cure: list the C sources under
`[c] shim = "c/<file>.c"` and bind each function with a `#c` declaration.  loft no longer runs
cargo to build such a library, nor fetches a prebuilt one at `loft install`.  No published
release is affected: every library release with a Rust native part was already deprecated, and
each library has a release with a C part.  `loft new --native <name>` now scaffolds the C part
(`c/<name>.c`), and `loft generate`, which wrote Rust stubs, is refused.

**A page that runs loft holds its game and its debugger.**  The browser bundle (`pkg/loft.js`)
hands a page an object to keep and call, where it had loose functions that shared one hidden
session: `const game = new Game(); game.start(files); game.resume_frame()` in place of
`compile_and_start(files)` and `resume_frame()`, `game.stage_swap(snapshot)`,
`game.swap_export()` and `game.swap_check(files)` in place of `swap_stage`, `swap_export` and
`swap_check`, and `const dbg = new Debugger(); dbg.start(source); dbg.command(cmd)` in place of
`debug_start` and `debug_command`.  Each call answers the same JSON as before, and two games on
one page no longer share a session.  A page of your own that imports the old names needs these
lines changed; the gallery and the documentation pages are.

**A struct-enum variant prints its name wherever it is held.**  `c = NdInt { n: 7 }; "{c}"`
printed `{n:7}`, while the same value in a `Node` local, field or parameter printed
`NdInt {n:7}`.  It now prints `NdInt {n:7}` everywhere, so adding a type annotation or passing
the value to a function no longer changes its text.  Output that relied on the bare `{n:7}` for a
variant-typed value changes; `:j` is as it was.

**An enum's own `operator to_text` is used.**  It was ignored without a word, and `"{c}"` printed
the built-in text.  Now a plain enum or a struct-enum with its own `operator to_text` prints
through it, as a struct's does: in a hole, by `as text`, as a field or element, with its spec.
`:j` still writes the built-in form.

**A format hole with a spec checks its name like any other hole.**  `"{qx:.6}"` is read exactly as
`"{qx}"` is: a name nobody declared is reported as unknown, and a name bound inside a block that
has ended is reported as out of scope.  Before, the `:` of the spec let such a hole slip past both
checks.  If a program now reports "`qx` was bound inside a block that has ended", bind the name
before the block (`qx = 0.0;` ahead of the `if`) or give the block a value
(`qx = if … { … } else { … }`).

**Walking a text slice gives byte offsets in the text, not in the slice.**  In `for c in t[a..b]`,
`c#index` and `c#next` now report where `c` sits in `t` — just as `x#index` in `for x in v[a..b]`
reports where `x` sits in `v` — so `t[c#index..c#next]` is always `"{c}"` and `t[c#index..]` is the
rest of `t` from `c` onward.  Code that added the slice start back by hand (`t[a + c#index..]`) can
now write `t[c#index..]` directly; code that wanted the 0-based character pass count uses
`c#count`.

**A `for` over a cursor variable steps the cursor.**  `for x in c` with `c` a cursor walked a
copy, so `c` was where it started after the loop; it now steps `c` itself, and a function handed
`c` inside the loop sees its position.  To walk a copy, write `d = c; for x in d`.

**Sorting or reversing a vector inside a loop over it is refused.**  `for x in v { v.sort(); }`
compiled and skipped or repeated elements; the compiler now refuses a reorder of the collection
a loop is walking, unless a `break` or `return` follows it.  A reorder reached through a cursor
the compiler cannot see halts the program instead.

**A text of one NUL character is a text, not `null`.**  Absence used to be spelled as the text
`"\0"`, so a lone NUL — from input, `text_from_bytes([0])`, a slice of a longer text — read as
`null`, and any text built from it went `null` too.  Now `null` is no text at all, and `""` and
`"\0"` are texts like any other, on both backends and wherever the text is held.  A program that
wrote `"\0"` to mean `null` writes `null`.  Stores saved by an earlier release keep their nulls:
loading one reads them as before.  A store this release saves is refused by an earlier one, which
cannot read its texts.

**An empty `{ }` body on a value-returning function warns.**  `fn stub() -> integer { }` still
returns the result type's default value (`0`, `""`, `false`) so quick prototypes run, and now emits
`warning[empty-body-return]` so an unfinished stub is never silent.  Write the default return
explicitly (`{ 0 }`, `{ "" }`) when that return is intended; empty `void` functions and bodyless
interface method signatures do not warn.

### New

**An enum variant you declare is no longer replaced by a library's type of the same name.**  A
program with its own variant `Run { speed: 9 }` failed with "Unknown field Run.speed" when a library
directory (`LOFT_LIB` or `--lib`) held a package with a `pub struct Run`: the package was loaded
for the name although the program had declared it.  Now only a name the program does not declare
can load a package.

**A whole struct-enum value can be copied in one expression.**  `saved = Ty { ..st.expect }`
copies whichever variant `st.expect` holds, as `Lib { ..st.lib }` copies a struct.  Take the copy
before a call that may change the field, and putting it back afterwards restores the old value.
`saved = st.expect` alone keeps following the field, and the `view-written-back` warning now
suggests this copy instead of a helper function.

**A function can return a place with `-> &T`.**  Write `fn first(s: State) -> &Enemy { s.enemies[0] }`
when a helper or method should hand back an element or field inside one of its parameters rather
than a copy.  Calling it stands for that place wherever you use it: `first(s).hp -= 10` and
`hurt(first(s), 10)` change `s.enemies[0]` directly, `e = &first(s)` binds a live reference to it,
and `e = first(s)` views a record in place (or copies a number or text, just as `s.enemies[0]`
does).  Write `-> const &T` when callers may read the place without changing it.  Generics,
interface methods, and `fn(State) -> &Enemy` function values support `-> &T` the same way, and the
compiler refuses a `-> &T` function whose body returns a local variable, a temporary value, or
places from two different parameters.

**A page runs `par` on Web Workers.**  A page built with `--html` whose program runs a `par` loop
spreads it over a pool of Web Workers, started before the program runs, when the page is served
cross-origin isolated (the `Cross-Origin-Opener-Policy` and `Cross-Origin-Embedder-Policy`
headers).  Without them, or when the build finds no WASI threads library (`make
wasi-threads-sysroot` installs one, and the build says when it is missing), every `par` runs on
the page's own thread, with the same answers.  `--threads` and `--no-threads` force the choice.

**Libraries run compiled, with no Rust toolchain.**  A library a program `use`s is compiled
through C the first time it runs, and later runs pick the build up; the interpreter calls into
it, working on the same data, with the same answers.  A release ships these builds for the
published libraries, so `loft install` gives a machine with no C compiler the compiled library
too; a library with no build for your loft runs interpreted.  `loft build-native <package>`
compiles it ahead of time, so a machine with no C compiler runs that build, its `[c] shim`
included.  `LOFT_HOSTED_VERIFY=1` runs each call both ways and stops at the first that differs.
**No library is built through rustc any more**: `LOFT_LIB_BACKEND=rust` is gone, a machine with
no C compiler and no shipped build runs the library interpreted, and `loft build-native` builds
only the C form — a library's own native code is C (a `[c] shim`).  A hand-written Rust
`[library] native` cdylib still loads where cargo builds it, but its library is not compiled.  Under `loft debug` the libraries run compiled
too: a library function with a breakpoint in it, or one you step into, runs in the interpreter so
the debugger can stop there, and the functions it calls stay compiled.  Pausing a program while a
compiled library function runs moves that function into the interpreter at the top of its
current loop, with its variables as they were, and stops there.  `loft debug --native` (in an
editor, `"native": true` in the launch configuration) compiles your program's own functions too,
`main` aside, so you debug the program as it runs compiled.

**`store_memory()` reports your program's stores, the same on every backend.**  It no longer
counts the interpreter's own value stack and constant store.

**Tree code in Rust's shape.**  A `&Tree?` parameter takes a field of a tree as its argument
and writes that field: `take_min(t.right)` with `slot = &slot.left` to walk down and
`slot = slot.right` to unlink a node is the helper a Rust programmer writes with
`&mut Option<Box<Tree>>`.  A field link (`n = &t.left`) can be handed on the same way.  Before,
a field could not be passed at all, and a whole write through such a parameter changed only a
local of the caller.

**`a && b` proves what each test proves.**  Inside `if len(c) >= cap && t != null { … }` the
nullable `t` reads as present, as it does after a bare `if t != null`; likewise the `else` of
`if a == null || b == null`.  The warning that asked for the test no longer fires there.

**Lists and trees of enum variants are built in place.**  `l = Cons { v, next: l }` moves the
old list into the new cell instead of copying all of it, a `match cur { Cons { v, next } =>
cur = next }` walk reads the list without copying the rest at every step, and a recursion
that builds a tree (`Add { l: gen(…), r: gen(…) }`) builds every node in one store.  A list
built and walked this way went from thousands of times slower than Rust to faster than it,
and the expression-tree builder from nine times slower to faster; the answers are the same.

**A recursion that rewrites a tree keeps the parts it reuses.**  A function like `simplify`,
which calls itself on both children and then returns one of the results, a new node over
both, or a fresh value, now builds everything in one store: the parts it keeps are linked in
place and the parts it drops are released one record at a time, where every node used to copy
both subtrees.  The expression simplifier went from twelve times slower than Rust to even.

**Sorting and scanning a vector by index got faster.**  Reading or writing an element no
longer checks its index twice, and an index the compiler can prove is never negative skips
the check for counting from the end.  An insertion sort went from almost seven times slower
than Rust to under one and a half.

**A walk that steps through a helper keeps its arithmetic plain.**  In `(q, r) =
hex_neighbor(q, r, d)` inside a counted loop, where every answer of the helper moves `q` and
`r` by at most a fixed amount, the compiler now knows how far they can have moved and drops
the overflow checks on the arithmetic that reads them.  The hex grid's neighbour walk went
from four times slower than Rust to 1.2.

**`map`, `filter` and `reduce` with a lambda cost what their comprehension costs.**  `v.map(|x|
{ x * 2 })` runs the lambda's body in the loop instead of calling it per element, on
`--native` now as well as in the interpreter and `--ship` — three times faster there.  A fault
inside such a lambda names the function that wrote it.

**A loop that calls small accessors runs a plain copy.**  A loop whose only calls are to
functions like `get_pixel` and `set_pixel`, and whose index arithmetic is checked once before
the loop, now runs a copy with no per-pixel checks when those checks hold for the whole loop.
Drawing laid-out text went from four and a half times slower than Rust to 2.7, a sprite
renderer from 2.5 to 2.0.  In a loop over the rows and columns of a box, those checks are now
made once for the whole box: drawing laid-out text runs at 1.5 times Rust.

**A C compiler wrapper gets its own build.**  Setting `LOFT_CC` to a script that wraps `cc`
(to add `-DLOFT_VERIFY`, say) could run the binary plain `cc` had built for the same program,
because the wrapper reports the same version.  The compiler's path is now part of the build's
key.

**A shipped program recurses as deep as the machine allows.**  A `--ship` build no longer stops a
recursion at 10 000 calls: it runs until the machine's stack is full.  A development build
(`loft prog.loft`, `--interpret`, `--native-debug`) keeps the limit, so a runaway recursion stops
at its line instead of taking the machine along, and the message now says what to write instead:
a call that is the last thing its function does runs as a loop, and a walk over deep data can keep
the work still to do in a vector.

**`par` workers accept read-only structs, collections, `text`, tuples and pure `fn` arguments.**
Write `for x in items par(r = score(x, cfg), 4) { … }` with `cfg` a struct, a `vector`, a `hash`
or `sorted` table, a `text`, a tuple, or a non-capturing `fn(...)`: every worker shares the
caller's stores read-only without copying them.  Inside a worker, calling a mutating method or
helper on a struct or vector the worker built itself (`b = Box { … }; b.add(x)`) now compiles,
while any direct or helper write to a worker parameter remains a compile error.

**Interfaces can provide default `fn` method bodies.**  Write `fn summary(self: Self) -> text { "[{self.title()}]" }`
inside an `interface` when most types share one implementation built from the interface's other
methods.  A type that omits `summary` inherits the default automatically — both inside bounded
generics (`<T: Summarizable>`) and at concrete calls (`note.summary()`, `summary(note)`) when the
interface is in scope — and a type that defines its own `fn summary(self: Headline) -> text`
replaces it everywhere, including when another default method on the interface calls
`self.summary()`.  Mutually recursive defaults with none of the cycle's methods implemented are
reported at compile time.

**`x as text` is `"{x}"`.**  Any value turns into its text with `as text` — a number, an enum,
a record, a vector, a nullable (`null` when absent), a value inside a generic bounded by
`Printable` — exactly as the format hole writes it, a type's own `operator to_text` included.
`t = n as text` and `t = "{n}"` are the same program.

**An operator is reached through its form; `a <=> b` compares.**  An `operator` definition is
no longer also a method: `a.plus(b)`, `plus(a, b)` and `x.to_text()` are refused, saying what to
write (`a + b`, `x as text`), and the name is free again — a type may have `operator plus` and
its own `fn plus`, and a program may define a free `plus`.  `a <=> b` gives the `Ordering` of
two values (`(a.x <=> b.x).then(a.y <=> b.y)`) where `a.compare(b)` did.  ⚠ A program that
called an operator by name stops compiling; the message names the form to write.  `next` keeps
its call: `next(c)` / `c.next()` steps a cursor.

**A cursor is a place.**  `for x in c` steps `c` itself — a function handed `c` inside the loop
takes from the same stream, and after the loop `c` is where the loop left it.  ⚠ A loop over a
cursor VARIABLE used to walk a copy; walk one explicitly with `d = c; for x in d`.  `next(c)`
works on a type with `operator next` and on a generator, `g.next()` too.  An enum walks its
variants: `for c in Color`, and a range of them, `for c in Green..`.  An `operator next` answering a non-null `boolean` is
refused: it has no null to end a `for` with, and a cursor that advances is a plain `fn next`.

**`c#break` ends the loop that walks the cursor `c`** — from inside that loop, or from any
function handed `c`: the function returns at once and the caller's loop ends right after the
call.  A handler that reads ahead can now stop the walk (`--` ends option parsing).

**A cursor's type says what it keeps: `iterator<T[#count, #index, #last, #break, #remove]>`.**
`g#count` counts the items anyone took from `g` since it was made to keep the count.  `#index`
keeps the position of the item last taken on a cursor made with `as` from a vector, slice, `rev`
or text (`it#index`, `x#index` in `for x in it`, and `it#next` / `c#next` on a text cursor so
`t[start..it#next]` slices a `peek`-ended run cleanly).  `#remove` removes the item last taken
immediately at `it#remove` (or `x#remove` in `for x in it`) on a mutable collection cursor.
`#break` on a parameter lets a `pub` function, a lambda or a function value end the caller's loop.
A function can also take `&iterator<T>` to rebind or step a caller's cursor slot.

**`peek(c)` looks at the item the next step gives** and leaves it in the cursor for whoever
steps next; a cursor typed `iterator<T[#last]>` answers `c#last`, and a loop over it `x#last`,
without disturbing `c#index` or `c#next`.

**`x as iterator<T>` makes a cursor of any source a `for` walks** — a vector, a slice `v[a..b]`,
a text or text slice `t[a..b]`, a range `(a..b)` / `(a..=b)` / `(a..)` or `rev(…)`, a plain enum
`Color as iterator<Color>`, a type with `operator next`, or a keyed collection's records in key
order — so a function handed it takes its parts.  `Steps` is
the bound for a generic over a cursor.

**Display text and data text.**  A type's own `operator to_text` now renders it wherever a
person reads it — as a vector's element, a struct's field, a variant's field — not only on its
own.  ⚠ `"{x:j}"` is the data form and always the built-in JSON: it no longer calls
`operator to_text` (it wrote the display text, which no reader could take back).  Write `:j`
where text is stored or sent to be read again.

**`x#last` in a loop**: true on the last element of a vector, a slice, a literal, a range, a
text, a `sorted` or an `index` — `for w in words { s += w; if !w#last { s += ", "; } }`.

**Interfaces refine base interfaces, companions appear in generic signatures, and reflection works inside generics.**
Write `interface Sub: Base1 + Base2 { … }` to inherit required methods, default methods, operators
and associated types from one or more base interfaces (diamond hierarchies deduplicate; cycles are
refused).  An associated type (`type Item`) can now be named directly in a generic function's
parameter, return and local types (`fn check<B: Bag>(b: B, x: B.Item) -> B.Item`).  Every struct
and enum now satisfies `Printable` out of the box using structural formatting (and JSON formatting
`"{x:j}"`), while `operator to_text` customises default `"{x}"` output.  Inside `<T>` generics,
`type_of(x)`, `type_name(x)`, `field_value(x, pos)` and `for f in x#fields` all specialise per
concrete type.

**Shorthand field names in struct, variant and `..base` literals.**  When a variable in scope
already has the field's name, write `Account { id, balance: 250 }`, `Shape::Circle { radius }` or
`Account { name, ..a }` instead of repeating `id: id`.  Bare field names and `field: expr` entries
mix in any order.

**`is not`, multi-variant `|` tests, and early-exit guard narrowing.**  `is` now accepts `not`
(`s is not Circle`), `|`-separated variant alternations (`s is Circle | Square`,
`s is Ball { r } | Orb { r }` when every listed variant binds the same fields and types), and
qualified variant names (`Shape::Circle`, `lib::Ping`).  When an `if s is not V { field } { return … }`
guard always exits, `field` remains bound for the rest of the enclosing block and `s` is narrowed
to the matching variants.

**`map`, `filter` and `reduce` run on keyed collections and generators, and `reduce` folds into any type.**
Pass a `vector`, any keyed collection (`hash`, `sorted`, `index`, `trie`, `spatial`), or an
`iterator<T>` generator to `map`, `filter` or `reduce`, either as `xs.filter(p).map(f)` or
`map(xs, f)`, and fold into any accumulator type (`xs.reduce("", |acc, x| { … })`).

### Bug fixes

**`next` read inline is the consumer's.**  `next(g).k` leaked the advanced record, one per
evaluation; `(next(it) ?? o.m).k` ran `o.m`'s drop hook a second time; and
`(next(a) ?? next(b) ?? mk(5)).k` freed the default twice.  Each now releases what it read
once, on every kind of cursor.

**Drop hooks at a scope's end run in reverse binding order for `??` locals too.**
`a = f() ?? d; b = g() ?? d` ran `a`'s hook before `b`'s; plain locals already ran `b`'s first.

**Returning a local bound to a `??` runs its drop hook once.**  `first = pk() ?? B; first`
copied the record into the return value, so a record with an `OpDrop` ran it twice: once in
the function, once in the caller.  Returning the `??` directly was not affected.

**A `??` on an exhausted generator no longer frees its default twice.**  Read inline,
`(next(it) ?? P { k: "-" }).k` printed `-` and then halted with "a store was freed twice", and
`(next(it) ?? d).k` freed the local `d` while it was still in use.  Binding the `??` to a variable
first was not affected.

**A `??` releases its record when the statement that reads it ends.**  `"{(f() ?? d).k}"` or
`take(next(it) ?? d)` held the record until the function returned — in a loop, one per pass —
and a type's drop hook ran that late.  A `??` bound inside an `if` arm, a loop body or a rebind
releases with the local it is bound to, in that local's turn.

**A function that answers `null` runs no drop hook.**  A call to a function returning `T?`
where `T` has a drop hook ran that hook on a record that was never built, when the function
answered `null`.

**A literal no longer overwrites a record a local still views.**  Where two modules use each
other, `lt = rw!.elem` in one loop pass and `lt = TRef { … }` in a later one wrote the literal
into `rw.elem` itself, or freed a store twice; the literal now gets a store of its own.

**A local bound from a `match` on a call keeps the value it views.**  `inner = match
kind(t) { Vec { inner: i } => i, _ => Void }` released the call's result at the end of the
`match` when `inner` is also bound elsewhere from a call, so `inner` read `Void` on the
interpreter and freed memory on `--native`.

**A method that does not read `self` compiles without a warning.**  A dispatch default
(`fn area(self: Shape) -> float { 0.0 }`), a variant stub or an interface method that answers
without its receiver warned "Parameter self is never read", and the suggested cure (`_self`)
turned the method into a free function and broke every `s.area()` call.  Another unread
parameter still warns.

**A null test proves a generic value present.**  Inside `fn keep<T>(…)`, `a = v[i]; if a !=
null { out += [a]; }` warned that a `T?` "becomes null" in the `T` slot, on exactly the code
the warning asks for — every guard form (`!=`, an early return on `== null`, `&&`, `||`,
`assert`, a truthy `if a`), and for an interface's `C.Item?` too.

**A width pads a type with its own `to_text`, and the rest of the spec reaches it.**  With
`operator to_text(self: A)`, `"{a:9}"` was refused ("this format hole does not close here"),
and a two-parameter `to_text(self, spec: text)` received only a one-word spec.  The front of
a spec — a fill, an alignment `<` `>` `^`, a width — now pads whatever `to_text` returns, on
every type; the rest is passed to `to_text` exactly as written (`{dt:>12%Y-%m}` is
`to_text(dt, "%Y-%m")` right-aligned in 12).

**Clearer messages for indexing a number and assigning to `null`.**  `x = 5; x[0]` says that
a value of type integer cannot be indexed, where it suggested a keyed-collection constructor;
`null = "x"` says the left side is not a place.

**A loop or cursor over a vector or slice follows its elements while the vector changes.**
Removing, inserting or clearing elements in the loop body, in a helper, or through a `&` link used
to skip the next element after a removal or visit the current element twice after an insert ahead of
it.  Every vector and slice walk, comprehension, `map`, `filter`, `reduce`, and `as iterator<T>`
cursor now keeps its place across insertions, removals, slices (`v[a..b]` moves its end too) and
`clear`, while plain read-only loops pay zero overhead; reordering (`sort`, `reverse`) under an
active walk is refused at compile time where visible and halted at run time through an opaque
cursor.  The walk follows a change made through any other name for the same vector too: a `&`
link to it (`bv = &buf`, `bi = &h.items`, `hr = &h`), or a second parameter given the same
vector (`g(buf, buf)`, `g(h.items, h)`), which used to leave the loop variable on the element that
shifted into its slot.  Walks inside `par` workers follow their elements the same way.

**A loop variable keeps its value when its collection changes, and a walk keeps the collection it started with.**
Removing, inserting or replacing records in a `vector`, slice, `sorted`, `index` or `hash` during a
loop, comprehension or `filter` used to re-aim `x` at another record or read a freed store; `x` now
materialises its own copy when read or written after a disturbance while staying an in-place view
when undisturbed.  Replacing the walked variable or field (`h = other`, `b.nums = …`, or via a `&`
call or function value) no longer switches the walk to the new collection or frees the old store
under it, a cursor or generator that outlives its caller keeps its local vector source alive,
`hash` and `trie` snapshot walks now visit keys whose value was replaced in place, and `#remove`
works on vector slices (`for x in v[a..b] { x#remove; }`) and mutable collection cursors
(`it#remove`).

**A loop over a `sorted` or an `index` gives every key once while the collection changes.**
Removing the record the loop stands on (`c[p.k] = null`), removing a record before it, or calling
a function that adds records gave wrong answers with no error: an `index` loop stopped early, a
`sorted` loop skipped or repeated items and lost most of what a call added, and a range
`c["b".."g"]` could run past its end.  A loop now continues from the key it gave last, so it
gives each key once, in order, including keys added after its place, and a range stops at its
bound.  The same holds for a comprehension, `map`, `filter`, `reduce` and a generator walking the
collection while another part of the program changes it.  And the loop's body may add records
to that collection directly (`for p in c { c += [P { k: p.k * 10 }]; }`); a vector, a `hash`,
a `spatial` and a `trie` still refuse it.

**A type may be declared below a tuple that names it.**  `fn pair() -> (Pt, integer)` and
`fn bump(t: &(Pt, integer))` were refused with *"move the declaration of `Pt` above"* when
`struct Pt` came later in the file, and a generic `fn tag<T>(v: T) -> (T, Pt)` or a
`for e in v` over a `vector<(Pt, integer)>` stopped the compiler with an internal error.  All
four now work wherever `Pt` is declared: where an item is declared never changes what a
program means.

**A recursive function's result is freed when a `match` arm answers it.**  In
`recv = match f(code) { NdCall { args } => f(args[0]!), _ => … }`, where `f` answers a recursive
call from one of its own match arms, the result `recv` was never freed: one record left behind
per call, on both backends, with no message.  It is freed now, wherever `f` is declared: above
the function that calls it this way or below it.

**A compiled program that crashes says so.**  When a program built by `loft prog.loft` or
`--ship` crashed, loft ended with exit code 1 and printed nothing.  It now names the crash (a
segmentation fault, say), ends with the exit code the program itself had, and for a memory fault,
where a recursion deeper than the stack ends, names `loft --interpret`, which stops such a
recursion at its line.

**`loft debug` runs a program that imports a library with `use lib::*;` when the library takes
a tuple.**  The session stopped before the program ran, with an internal assertion about an
"import alias"; over `--rpc` the server ended without a word.  It runs now, and a fault the
debugger cannot handle is reported instead of ending the session silently.

**`exp` answers the same in every library build.**  `exp(v)` was computed as `E` raised to the
power `v`, which can land a unit or two in the last place away from e^v, and a library built
natively could round it differently from the same code interpreted.  It is now the exponential
itself, on every backend.

**A loop over a `&vector` parameter visits every element.**  A `for` over a `&vector<T?>`
parameter stopped at the first `null` element, so `[1, null, 3]` was walked as `[1]`, with no
message.  It now walks the whole vector, as a loop over the vector itself does.  `rev(v)` on such
a parameter works, an `x#remove` in its loop counts as a change to it, and adding to it inside
its own loop is refused as it is for any vector.

**`rev(v)` no longer depends on where the function that fills `v` is written.**  `v = mk();
for x in rev(v)` was refused ("rev() on a non-range expression must wrap a sorted, index, or
vector collection") when `mk` was declared below its caller, and worked when it was declared
above.  It now works either way.  A `rev` over something that is not a collection is reported
once, without a second message about the loop.

**Clearer messages for common mistakes.**  `p.z = 3` on a struct with no field `z` says
`Unknown field P.z` instead of "Variable 'p' cannot change type".  An empty `"{}"` in a text says
it is an empty format hole and that `{{}}` writes a pair of braces, instead of "Expect token )".
A number passed where text is expected (`println(i)`) points at the format string `"{i}"`, and
`v.push(x)` or `s.length` name loft's spelling: `v += [x]` and `len(s)`.

**A compiled program that opens a file reads no uninitialised memory when it rebuilds a
result.**  A `--native` program that read a file into a vector checked the type word of a
store nothing had written yet, to see whether it held a file to close.  The store is now
checked for a root first; a store without one holds no file.

**An empty vector as a comprehension's element.**  `rows: vector<vector<integer>> = [for _ in
n { [] }]` was refused with "comprehension body must produce a value"; the body now takes its
type from the declared element, so it builds three empty rows.  The same holds for a nested
comprehension and for an `if` whose one arm is `[]`.

**A copy hook runs on every copy.**  A type that declares `OpCopy` without an `OpDrop` skipped
its hook when a variable was copied — `b = a`, `v += [a]`, `S { h: a }`, a by-value parameter
bound to a local — so the copy kept the original's values.  The hook now runs on each copy,
and still not on a fresh value placed where it is built (`S { h: mk() }`).

**`par` worker calls check every argument and align struct returns with extra arguments.**  An
extra argument of the wrong type (`par(r = f(x, true), 2)` where `f` expects an `integer`), or a
worker declaring a `&` parameter, is now reported at compile time on both backends instead of
converting or faulting at run time, and a struct-returning worker with extra arguments no longer
misaligns its return buffer on `--interpret`.

**Bounded generic methods returning `Self` work at `text`.**  Calling an interface method declared
`-> Self` on a `text` value inside a bounded generic (`fn call_clamp<T: Clampable>(x: T, hi: T) -> T`)
previously panicked on `--interpret` and returned an empty `""` on `--native`; it now delivers the
returned `text` on both backends.

**Closures report collection limits clearly and keep captured stores alive.**  Putting capturing
closures in an untyped vector literal (`[c1, c2]`) now reports the capturing-closure restriction
directly instead of an internal `"Unknown type __closure_1"` error.  Returning a closure that
captures a scalar-only struct or a mutated scalar variable no longer frees its backing store early
on `--native`, and mutating a collection or field inside a closure now marks outer element views
properly when they cross the call.

**Compiled libraries that export interfaces or generics build and verify cleanly.**  Importing a
package that declares `pub interface` or `pub` generic functions and structs now compiles its C
library unit without rejecting interface method stubs or caller-instantiated generic helpers.

## 2026-11

### May need a change in your code

**A `match` guard cannot change the value being matched.**  `match s { V0 if bump(s) => …, V1
=> … }`, with `bump` changing `s`, is now a compile error: the arms after a failed guard would
test a different value than the one the reader sees matched.  Change the value in the arm's
body, after the tests, or match on a copy (`t = s; match t { … }`).

**`exp(x)` and `pow(E, x)` answer what C and Rust answer.**  Both now run the platform's `exp`
instead of a general `pow`, which is faster and as close or closer to the true value.  An answer
can move in its last bit (`exp(-1.5)` was `0.22313016014842985`, is `0.22313016014842982`); a
test comparing a printed exponential digit for digit may need its expected value updated.

**A float exactly halfway between two shortest forms prints the even one.**  `"{v}"` writes the
shortest digits that read back as the value; when two of that length are equally near, the one
ending in an even digit is taken — the rounding `{v:.2}` and every parse already used.  It shows
only on such exact ties, nearly always a `single`: `1549.40625` as a single now prints
`1549.4062` where it printed `1549.4063`.

**`--ship` builds the program you hand to someone; `--native-release` is gone.**  Write
`loft --ship prog.loft` where you wrote `--native-release`: the same fully optimised binary,
now with its native libraries linked into it (add `--dynamic` to keep them beside it).  It
builds every compiled target the same way — `--ship --native-wasm`, `--ship --html`,
`--ship --native-android` — where `--native-release` changed only the host binary.  Every
fault check stays in a shipped build.

**A registry maintainer runs `loft maintain-registry`.**  It is the command `loft ship` was —
publish every own library newer than the index, fold in the submissions, sign — renamed so it
is not mistaken for the `--ship` build.  `LOFT_SHIP_SCRIPT` is `LOFT_MAINTAIN_REGISTRY_SCRIPT`.

**A store image is read only beside its `.dschema` sidecar.**  `store_load`,
`store_load_untrusted`, `store_load_url` and the paged loaders (`store_load_key`, `store_load_box`,
`store_load_prefix`, …) refuse an image with no sidecar beside it, and over HTTP one whose sidecar
the server does not serve, instead of reading its bytes under the program's own layout — which
read wrong values whenever a struct had changed since the image was written.  `store_persist_copy`
writes both files: copy, ship and serve them together.

**A collection is no longer bound to a file.**  `store_persist_bind`, `store_release`,
`store_durable_check` and `store_durable_seal` are gone.  Save a collection with
`store_persist_copy(collection, path)` — call it again whenever the state is worth saving — and
read it back with `store_load(collection, path)`.  The image `store_persist_copy` writes is
rebuilt, so it holds only what the collection holds and pages well.  In exchange no store's
memory is filled before use, which every program paid for.

**A field is private to the file that declares it.**  Reading, writing or matching a field
from another file needs `pub` on that field (`struct Unit { pub name: text, hp: integer }`); a
struct literal outside its file needs every field `pub`, and an enum's variants need `pub enum`.
A type your `pub fn` returns can still be named, passed and stored by its caller without `pub`
— it just cannot be built there.  A `type Handle = integer` that is not `pub` but is returned by
a `pub fn` hides its integer: callers can pass a `Handle` back and compare two, but not add to
one.  Each refusal names the field or type, its file and the fix.  For a library you use, update
to its release that marks its fields `pub`; for your own package of several files,
`scripts/pub_census.sh` and `scripts/pub_migrate.py` add the `pub` the refusals ask for
([COMPATIBILITY.md](doc/claude/COMPATIBILITY.md)).

**`operator` is a keyword.**  It starts a definition an operator form reaches (below), so a
variable, field or function named `operator` no longer compiles: rename it.

**`compare` and `then` are stdlib methods.**  `x.compare(y)` answers `Less`, `Equal` or
`Greater` (the new `Ordering` enum) for an `integer`, `single`, `float`, `text` or `character`,
and `a.compare(b).then(c.compare(d))` orders by a second value when the first is equal.  A
program that defines its own `compare` or `then` for one of those types is refused with "Cannot
redefine": rename yours, or use the stdlib's.

**A function named for an operator no longer gives a type that operator.**  `fn OpLt`, `OpAdd`,
`OpMin`, `OpMul`, `OpEq`, `OpNe`, `OpIndex`, `OpConvXFromY` and the rest are ordinary functions
now, callable by their name and reached by no operator, `[…]`, `as` or bound.  Each definition
says so where it is written, naming what to write instead — a warning for `OpEq` / `OpNe` /
`OpNot`, whose operators keep answering on their own, an advice for the rest.  The cures, one
line each:

- `fn OpLt` / `OpLe` / `OpGt` / `OpGe` → one `operator compare(self: T, other: T) -> Ordering`
  (`self.ms.compare(other.ms)`), which gives all four.
- `fn OpAdd` / `OpMin` (two operands) / `OpMul` → `operator plus` / `minus` / `times`, same
  parameters.
- `fn OpEq` / `OpNe` → delete them: `==` and `!=` compare the fields of every type, always,
  and no type redefines them.  If yours compared something else, keep it as a named method
  (`same_second(self, other)`) and call that.
- `fn OpConvTFromS(v: S) -> T` → `operator to_t(self: S) -> T`, with `T`'s name in snake case
  (`OpConvDateTimeFromText` → `operator to_date_time(self: text) -> DateTime`).
- `fn to_text(self: T…)` and `fn next(self: T)` → the same with `operator` in place of `fn`;
  `"{x}"` and `for e in x` reach only those.
- `fn OpIndex` → a named method, called as `x.at(i)`: `[…]` belongs to the built-in
  collections, and `x[i]` on your type is refused naming that.
- the unary `-` (`fn OpMin(self: T)`) → `operator negate(self: T) -> V`; `fn OpDiv` /
  `OpRem` → `operator divided_by` / `remainder`; the bit operators → a named method (a type
  cannot define them yet).

A library that defined any of these needs a new release; `time` 0.4.0 and `server` 0.7.3 are
written this way.

**An interface names the method that meets it.**  `op <` in an interface body is refused: write
`operator compare(self: Self, other: Self) -> Ordering`, and likewise `operator plus`, `minus`,
`times`, `divided_by`, `remainder` and `negate` for `+`, `-`, `*`, `/`, `%` and a unary `-`.
`op ==` needs nothing: `Equatable` declares no member, since every type meets it.  The stdlib's
`Ordered`, `Addable`, `Subtractable` and `Numeric` are spelled so.

**`integer`, `single` and `float` have methods `plus`, `minus`, `times`, `negate`, `divided_by`
and `remainder`** (and every ordered built-in a `compare`), the `operator` definitions by which
they meet those interfaces.  A program defining its own function of one of those names whose
first parameter is such a number is refused with "Cannot redefine": rename it.

**A mapped file is `const`, and writing it is a compile error.**  `file_map(path)` answers
`const vector<u8>`, so a write to the mapping or to a slice of it, a bind of it into a writable
variable, or passing it to a parameter that is not `const` is refused before the program runs —
it used to stop the program at the write.  Copy what you change (`w = m`, a bind copies), and
declare a parameter that only reads it `const`.  A function of yours can say the same of its
result: `fn view(…) -> const vector<u8>`.

**A concatenation with a null operand is null, whatever the operand's type.**  `"ready: " + flag`
with a null `flag` used to read `"ready: null"`; it is now `null`, as `"a" + t` with a null text
already was, and `t += x` with a null `x` makes `t` null.  Interpolation still prints the word:
write `"ready: {flag}"` when you want the text either way.

**A null inside `{…}` prints `null`, never why it is null.**  `"{a / b}"` with `b = 0`,
`"{v[9]}"` past the end and `"{5.0 % 0.0}"` now all print `null` where they printed `null(/0)`,
`null(oob)` and `null(%0)`; the program still continues.  A test or a parser that matched the
old suffix matches `null` now.  `LOFT_FORMAT_BARE_NULL` is gone: plain `null` is the only form.
A null whose type has its own `operator to_text` prints `null` as well, and that function is no
longer called with a null `self` (it printed things like `Tnull`).

**A record shows its null fields.**  `Point { x: 3, y: null, label: null }` prints
`{x:3,y:null,label:null}` where it printed `{x:3}`, and `{p:j}` writes
`{"x":3,"y":null,"label":null}` — nested records and records in a vector too.  `Type.parse` reads
the new form back to the same value; a test that pinned the shorter form needs the nulls added.

**`record#errors` is a `vector<text>` that belongs to its own record.**  It holds one entry
per error of the `Type.parse(text)` that built that record and is empty after a parse that
succeeded, so `for e in user#errors { log_warn(e); }` visits each error.  Reading it changes
nothing, and a later parse of something else leaves it alone: after `a = A.parse(x)` and
`b = B.parse(y)`, `a#errors` still answers for `a`.  The errors go with the record when it is
passed, returned from a function or copied to another variable; a record you build yourself
has none.  Before, the accessor was one text for the whole program: the loop walked its
characters, a second read answered nothing, and `a#errors` reported on whichever parse ran
last.  Change `user#errors != ""` to `len(user#errors) > 0` (the old comparison is refused,
naming the two types); `len(user#errors) > 0` already written keeps its meaning.
`"{user#errors}"` prints the vector, `["line 1:1 path:"]`, where it printed the bare text:
write `"{user#errors[0]}"` for one entry.  `n#errors` on a number or a text is refused.

**A `spatial` slice is iterated, not bound.**  `b = xs[(0, 0)..(2, 2)]` (and the open
`xs[(x, y)..]` and capped `xs[(x, y)..:n]` forms) is refused, as the same line on a `sorted`,
`index` or `trie` already was: write `for p in xs[(0, 0)..(2, 2)] { … }`, or
`[for p in xs[(0, 0)..(2, 2)] { p }]` for a vector.  Bound as a value it compiled and held one
meaningless record, so a program that did this was answering wrong.

**A generator you put into a field, a vector or a tuple is no longer yours to use.**  After
`v += [g]`, `s = S { g: g }`, `s.g = g` or `t = (g, 1)`, reading `g` is refused — the error
names `g` and the line it moved at — as it already was for a value with an `OpDrop`.  Before,
`next(g)` quietly advanced the generator its new holder owned, and answered `null` once that
holder let it go.  Drive it through the holder instead (`next(v[0])`, `next(s.g)`), or bind a
new generator to `g` first.

**`+` with a character adds an integer and joins text.**  `'a' + 1` is now `98`, as `1 + 'a'`
already was; it used to be the text `"a1"`.  `'a' + 'b'` (`"ab"`) and `'a' + "cd"` (`"acd"`) still
join, and `(c + 1) as character` is the next letter.  A character `+` a float, a boolean or a
record is refused; write `"{c}{x}"` to put them side by side.

**A type built from a template checks each piece the way a call does.**  `q: Q = "a{n}b"` calls
`Q`'s `lit` and `hole_int`; a hole whose value does not fit the method's parameter is now refused
with the error the same call written out gets (it crashed, or reached the method with the wrong
value), a nullable hole into a non-null parameter warns, and a `lit` that does not take
`(self: Q, s: text)` is refused instead of silently dropping the literal text.

### New

**`loft --native-c` compiles a program through C.**  loft writes the program as C99, builds it
with your C compiler (`LOFT_CC`, else `CC`, else `cc`) and runs the binary; `--ship --native-c`
builds the optimised one you hand to someone.  It works on Linux, on macOS with Apple's clang and
on Windows with MSVC's `cl` or MinGW's gcc.  The C reads the same compiled program the
interpreter runs and answers the same; a program it cannot carry yet is refused by name, never
compiled to answer differently.  `--native` still compiles through `rustc`;
`LOFT_NATIVE_BACKEND=c` makes it mean the C.

**A C program loads a store image written under an older layout.**  `store_load` and the paged
loaders convert an image whose struct has changed since it was written — fields added, removed or
reordered — as the interpreter does, reading the layout from the image's `.dschema` sidecar.

**A running game rebuilds and swaps in its new build on the C backend too.**  An `engine_host`
program can rebuild itself in the background (`rebuild_start`, `rebuild_status`,
`rebuild_artifact`) and switch to the new build without stopping (`swap_start`): the world named
by `swap_world` is handed over as a store image, the new build restores it — converting it when
its layout changed — and the old one retires once the new one serves, or keeps serving when it
does not.

**A field written into a copy, and never read, is reported.**  `v = pick(f, 0)` binds a COPY of
what `pick` returns, so `v.on = true` never reaches `f`; reading `v.name` afterwards used to
hide that, because the copy as a whole was read.  `lost-write` now looks at each field: bind a
live reference (`v = &f.vars[0]`) when the write is meant to land, or read the field back when
a copy was intended.

**`x!` reads a value that must be there.**  `rows[i]!`, `find(name)!.age`: the value when it
is present, and a halt when it is absent, its message naming the expression
(`find(name) is null`) and its line.  It is short for `x ?? panic("…")` and, unlike `x?`, needs
no default, so it works on a reference or an enum too.  Use it where any default would hide a
mistake; keep `x?` where the type's default is a fine answer.

**A struct or enum may hold its own type.**  `struct Tree { key: integer, left: Tree?, right:
Tree? }` and `enum Expr { Num { v: integer }, Add { l: Expr, r: Expr } }` compile; before, both
were refused as types that contain themselves.  The field holds a child, a value like any
other: assigning it copies, `t.left = null` removes the subtree, and `==`, `"{t}"`, `:j` and
`Tree.parse` treat it as a nested value.  A struct that would contain itself forever —
`next: Node` with no `?` — is refused and told to write `Node?`.  For one node shared by two
places, `reference<T>` is still the field to use.

**A recursion that cannot become a loop compiles, with a warning.**  A function that ends by
calling itself becomes a loop, so it runs to any depth.  Where that cannot be done — it passes a
fresh value on, say — loft refused the program.  It now compiles: the call stays an ordinary
call, which stops at 10 000 frames, and `warning[tail-call-not-jumped]` says so, with how to
make it a loop.  Being a warning, it fails a library's CI, so the libraries stay free of it;
binding the value first, `r = f(…); r`, keeps an ordinary call on purpose.

**`#package` lets a file share its internals with the files around it.**  Everything a file
declares stays private to it unless it says `pub`; a file that is part of something bigger now
starts with `#package`, and the files of its own directory and of the directory directly above
it (the code that builds on it) may then use its private functions, types, fields and variants,
and import them, as if they were `pub`.  A package's tests are part of it: anything inside its
`tests/` sees what its `src/` shares.  Nothing further away sees anything new, and a `pub use`
still passes on only what is `pub`.

**`assert(x != null, …)` proves `x` is there, as `if x == null { return; }` already did.**  A
failed assert stops the program, so after it the value reads as present for the rest of the block:
a test no longer warns that a nullable value reaches a non-null parameter right after asserting
it is not null.  It proves an index in bounds, a divisor non-zero and a square root's operand
non-negative the same way.

**`loft --emit-image out.store prog.loft` writes a program's compiled IR and runs nothing.**
The image is the one the startup cache keeps for the program, with its `.dschema` sidecar
beside it, so a loft program can `store_load` it through the IR's own types
(`selfhost/src/ir.loft`) and read every definition the compiler made.

**A test ledger records what your checked runs prove.**  Run your tests or your program with
`LOFT_LEDGER=game.ledger`: each integer operator's site is counted as run, and as faulted when
the processor's plain arithmetic would have answered differently — an overflow, a null operand,
a zero divisor.  The run answers exactly as without the ledger, on either backend, and runs add
up in one file.  It is the evidence a later `--ship game.ledger` build will use to drop only the
checks your testing proved unnecessary.

**A self-call in tail position runs to any depth.**  `fn count(n: integer, acc: integer) ->
integer { if n == 0 { acc } else { count(n - 1, acc + 1) } }` no longer stops at 10 000 frames:
a self-call that is the last thing the function does becomes a jump to its entry, on both
backends, whatever the result — a number, a text, a record, a vector, a generic's — and whatever
the parameters: a local held in a store (a text, a vector, a record) is released before the jump,
a vector or record parameter is passed through as the pointer the call shares.  A self-call
anywhere else is still a call.  `LOFT_NO_TAIL_SELF` keeps the calls.  (loft-lang/plans#202)

**A tail self-call that cannot be a jump is a compile error.**  A function that calls itself
in tail position handing a store-held parameter a fresh value (`f(n - 1, acc + "x")`) or a
local, handing a text parameter another text (`swap(n - 1, b, a)` over two texts), or rebinding
such a parameter in its body, used to compile and stop at 10 000 frames; it is now refused at
the call — a generic at each instance (`swap<text>` where `swap<S>` jumps) — naming the variable
and the cure.  A parameter passed through (`f(v, i + 1)`, `f(r.next, n)`) jumps like a scalar
one.  A self-call that is an operand, or bound to a local before it is returned (`r = f(…); r`),
is unchanged.

**`[]` and `[x, ..rest]` are a complete match.**  Slice arms that together cover every length
— an exact arm for each short length, a rest arm from there on, no guards — need no `_`:
`match v { [] => 0, [x, ..rest] => x + total(rest) }` is the list recursion.  A set that leaves
a length out is still refused.  (loft-lang/plans#202)

**A scalar `match` with a hole says so.**  `match c { 'a' => …, 'b' => … }` names some values and
no `_`: a value none of them names selects no arm — the match answers null, or does nothing as a
statement — which is what the language promises, and now an advice (`match-scalar-hole`) at the
match says where.  `LOFT_NO_SCALAR_HOLE` keeps a deliberate hole quiet.  (loft-lang/plans#202)

**A record with some fields changed, in one expression.**  `d = Unit { hp: 0, ..u }` is a copy
of `u` with `hp` written — what `d = u; d.hp = 0;` does, so `u` keeps its value, a `text` or
collection field releases what the copy brought, and a `const` field is refused.  `..base` is the
last entry; the base must be a `Unit` and present.  A variant updates the same way when the base
is known to be that variant — `Bin { l: 9, ..b }` with `b` a `Bin`, or `..(n as Bin)` inside
`if n is Bin`; a base that may hold any variant of its enum is refused.  (loft-lang/plans#202)

**A loop that discharges a null or divides runs faster.**  This is visible only as speed,
under `--native`.  A `for` loop that changes nothing but its own numbers and booleans first
runs without testing each `?`, `??` or division as it goes.  It notes once whether any of them
would have answered differently, and in that case runs again exactly as written.  A loop over a
fixed count of up to 64 rounds is written out round by round in that first run.  A Newton
square root in a 50-round loop runs in 1.14 times the time of the same code written in Rust,
where it took 1.67 times.  `LOFT_NO_FAULT_FLAG=1` turns it off.

**The Linux download can load libraries with native code.**  The Linux release is now
`x86_64-unknown-linux-gnu` instead of the static `x86_64-unknown-linux-musl`, which could not
load any shared library, so a package such as `graphics` failed with the downloaded loft and
worked only with one built from source.  It runs on any Linux with glibc 2.28 or newer (RHEL 8,
Debian 10 and later).  On a musl system such as Alpine, build loft from a source checkout
(`make install-user`); `scripts/install.sh` says so instead of installing a binary that cannot
start.  A Linux install from an earlier release does not find this one through `loft
self-update`, because it looks for the musl name: run `scripts/install.sh` once.

**A native program can ship as one file.**  Put `#link static` at the top of a program (or
pass `--static`) and a native build links the code of the libraries it uses — `regex`,
`crypto`, the graphics libraries — into the binary itself.  The result runs on its own: no
loft, no `rustc`, no library file beside it.  Without it, such libraries stay separate files
the binary loads at start, as before; `--dynamic` asks for that over a program's `#link
static`.

**A native program finds its libraries the same way on every OS.**  `loft build native` now
writes `dist/`: the program and every library file it uses, a directory that runs wherever
you copy it.  A program that keeps its libraries as separate files looks for them in a fixed
order — `LOFT_LIB_PATH`, its own directory, then
`~/.loft/lib/<package>-<version>/` and a system-wide root — instead of in a directory of the
machine that built it.  `loft build --install` puts a program's libraries in `~/.loft/lib/`,
where programs built against different versions of one library each find their own.  A
missing library is a clear error naming the package, its version and where loft looked,
rather than the OS loader's message.
**The documentation links the blog, and `loft-lang.org` opens the documentation.**  Every docs
page has a Blog link in its navigation, to [loft-lang.org/blog](https://loft-lang.org/blog/),
where the author writes about why loft exists and how it is built.  The site's front address
now goes straight to the documentation, which always shows the current release, instead of an
old download page.

**A C library a package ships goes with your program.**  The C code a package compiles
through `[c] shim`, or a library file it ships beside itself, is now copied into `dist/`
and found the same way as a package's own library.  With `#link static`, a shim's code is
built into the binary itself — so a program using such a package can still ship as one
file.  System libraries (like `libz`) are still the system's to provide.

**A library can offer a few functions by their bare name.**  A library that auto-loads
(`[triggers]` in its manifest) could already be reached by one of its methods or types with
no `use`; it can now list *builders* — `builders = ["set"]` — and a bare `set(words)` in your
program loads it and brings in that one name.  Your own `fn set` always wins, and
`script::set(…)` reaches the library's whatever you defined.  Nothing else from the library
enters your namespace, and a listed name the library does not declare as a free `pub fn` is
ignored (`loft publish` says so).
**`for e in unordered(h)` walks a hash without sorting it.**  A plain `for e in h` visits a
hash in key order, and pays a sort of its entries each time the walk starts.  When the loop
has no use for the order — a sum, a count, a search — `unordered(h)` skips the sort.  Every
entry is visited once, in an order loft chooses and keeps the same from run to run (not the
insertion order once an entry has been removed).  On the other collections it changes nothing.

**A program can end with its own exit code.**  `exit(2)` stops the program there and makes 2
its status, printing nothing — a script's verdict where `assert` and `panic` could only answer
1 and a message.  Under `loft test` it fails the test that called it, naming the code.

**A backtick literal can hold a backtick.**  `` \` `` is a backtick in either quote form, so a
block of text that quotes code is one multi-line literal instead of a print per line.

**A vector answers whether it holds a value.**  `names.contains("x")` reads any vector by
content, as `==` compares — a text, a number, a record — beside `text`'s own `contains`; it was
a four-line loop in every script that held a list of names.

**`?? exit(2)` and `?? panic("…")`.**  A call that never returns may be a `??` default, the
way `?? return` already was: `n = version(text) ?? exit(1)` reads the value or stops the
program with that status, with no sentinel and no `if` for the absent case.

**Naming a library's type loads the library.**  `c: Command = "git log -n {n}"` brings in
`process` the way `line.matches(p)` brings in `regex`: a package that opts into triggers now
fires on its `pub struct` and `pub enum` names too, wherever the package is declared — a
sibling, the project's `lib/`, a `path =` dependency.  The type arrives imported by name, and
its typed-format and `to_text` hooks work on it as they do after `use pkg::*;`.

**loft says when this machine cannot build native — where a developer looks.**  `loft --version`
now has a second line naming the Rust toolchain a native build would use, or saying there is
none; the `loft test` summary names a missing `rustc` instead of suggesting `loft test
--native`; and `loft new --native` lists it in its next steps.  Running a program stays quiet:
it runs on the interpreter as before.

**A store can say what happens when it does not land.**  `scores[7] = 70 else { missed += 1 }`
runs the block exactly when the write did not take — an index past the end, a key the
collection does not hold, a field reached through a null, a narrow slot the value does not fit,
a locked store — and never when it landed.  The place is written once, and the block may
`break`, `continue` or `return`.  `if !place` on the next line still works for a narrow slot.

**A dropped write is reported.**  Without an `else`, a write that lands nowhere logs one
warning — `index_out_of_bounds` for an index, `write_dropped` for a missing key or a null — and
the program goes on, as before.  Warnings from a running program now name the statement on the
interpreter and the function on `--native`, where they used to say `:0`.

**Your own type can use `<`, `<=`, `>` and `>=`.**  Write one method with `operator` in place
of `fn` — `pub operator compare(self: Date, other: Date) -> Ordering { self.ms.compare(other.ms)
}` — and the four comparisons, `sort()`, `min_of` and `max_of` all use it.

**…and `+`, `-` and `*`.**  `operator plus`, `operator minus` and `operator times` give a type
the three operators, `+=`, `-=` and `*=` with them, and `sum` over a vector of it.  A type may
have several, one per right-hand type: a date minus a date, and a date minus a duration.

**…and `/`, `%` and a unary `-`.**  `operator divided_by`, `remainder` and `negate` give a type
`/`, `%` and `-x`; `/=` and `%=` come with them.  `==` is not among them: it compares the fields
of every type, always, so `operator equals` is refused naming a named method as the cure.

**…and `as`.**  `operator to_date_time(self: text) -> DateTime` makes `"2026-07-08" as DateTime`
work; the name after `to_` is the target type in snake case.  A conversion INTO your type may
take a foreign `self` (`text`, `integer`), so only your package can define it.

**loft trusts the certificates your machine trusts** (system store, `SSL_CERT_FILE`), so it
works behind a TLS-inspecting proxy.  Installing a package, fetching a remote store or calling a
web service checks a server against the bundled roots and the machine's own store, as curl and
git do.

### Bug fixes

**A function returning text from a `match` answers every arm's value.**  When one arm returned
a pattern binding and another a text built in the arm, the built text came back empty on the
interpreter, and `--native` did not compile the program.  It happened when the subject was a
call (`match id(v) { … }`) or the match was on a struct's fields.

**A value bound in a later `match` arm keeps its value when the arm replaces the subject.**
Both backends could read the new subject's field instead, with no message.

**A `match` with many guarded arms compiles to code that grows with the number of arms.**  Each
guarded arm copied every arm after it, so six guarded arms of eight lowered to 191 tests
instead of 8; long guarded matches compiled slowly and ran from a much larger program.

**A `boolean`, `enum` or `character` passed to a `#c` function reaches C as its value.**  Under
the interpreter, C received the value plus whatever the argument's stack slot held before, so
`false` could arrive as `256`.  `--native` was already correct.

**A guard that ends in `exit` or `panic` narrows, as one that ends in `return` does.**  After
`if v == null { exit(3); }` the variable is present for the rest of the block; it used to stay
nullable, and passing it on gave a warning.

**`e ?? return`, `?? break`, `?? panic(…)` keep a present struct-enum value.**  With a
default that leaves (`return`, `break`, `continue`, `panic`, `exit`), a value of an enum whose
variants carry fields was taken as absent: the function returned its default, and `--native`
did not compile the program.  It is now tested as a value default's `??` tests it.

**A package's test reaches the package's module, not a test named after it.**  With
`src/load.loft` and its test `tests/load.loft`, another test's `use load;` bound the test file, so
every `load::` name was unknown.  It now binds `src/load.loft`.

**`if c != null` narrows a nullable plain enum.**  Inside the branch `c` is its enum type, as a
record or an integer is after the same test; it used to stay nullable, and passing it on gave a
warning about a nullable value.

**`x?` on a record from another module falls back to that record's default.**  Where the
value is absent, `x?` gives its type's default, `S {}` with every field at its default.  For a
record declared in another module it gave `null` instead, with no message, and beside a local
record of the same name it was refused.  It now builds the record's own default wherever the
record was declared.

**A recursive walk over an enum's payload runs to any depth.**  A function that ends by calling
itself on a part of its enum parameter — `walk(a, inner[0])` through a `match` binding, or
`walk(a, n.inner[0])` — was refused as a frame that could not be reused, although a part of a
parameter is exactly what a tail call may pass on.  It now becomes a loop, like the same walk
over a struct.  And a tail self-call in a nested `match` arm whose binding came from another
binding was accepted but then left an ordinary call, so it stopped at 10 000 frames: it is a
loop now too.

**A `match` arm whose body is a block needs no comma after it.**  `A { v } => { r = v; }` on one
line and the next arm on the following one was refused with "Expect token ,", while Rust takes
it and the loft reference showed it that way.  An arm whose body is an expression still needs
its comma.

**A cache directory loft cannot write no longer stops your program.**  With a read-only
`~/.cache` (a sandbox, a container, a shared machine) every run that had to parse ended in an
internal compiler error; one that found an earlier run's cache there did too.  Now the cache is
simply not written, or not used, and the program runs from a fresh parse.

**A `_ => null` arm joins an enum match as nullable.**  `match n { Lit { v } => v, _ => null }`
is an `integer?`, as the named spelling `Var { name } => null` already was; the wildcard arm
was refused with "cannot unify: integer and null" (loft#2170).

**`if t is A { … }` compiles.**  Testing a unit variant of a struct-enum right before a block
was an internal compiler error, and `if t is A { v } else { 0 }` read `{ v }` as a capture list.
A unit variant has no fields and so no capture list: its `{` opens the block, whatever the block
starts with.  A payload variant's `{ x }` is still its capture list (loft#2168).

**A `&` assigned into a `reference<T>` field stores the pointer.**  `d.r = &p` now stores
the link exactly as the literal `Rec { r: &p }` and the plain `d.r = p` do; it used to store a
stack address on the interpreter (a garbage record on read, nothing said) and failed to
compile natively.  A `&` into a field that holds its record inline (`struct Rec { o: Other }`,
`d.o = &p` or `Rec { o: &p }`) is refused — it has nothing to bind; write `d.o = p` to copy
the record, or declare the field `reference<Other>` to hold a link (loft#2166).
**A paged load reads an enum field's payload right.**  An entry loaded with `store_load_key`,
`store_load_prefix`, `store_load_box`, `store_load_range` or their siblings read a struct-enum
variant's text or vector wrong — an empty or another record's value, or a crash — while
`store_load` read it right.  The variant's fields are now copied with the entry.

**A paged load of a damaged image answers instead of crashing.**  `store_load_key`,
`store_load_keys`, `store_load_range` and the other paged loaders could stop the program, or
leave a collection `store_verify` rejects, when an image held a length or a size that ran past
its own record — a truncated or corrupted download whose sidecar still matched.  Such an entry
now reads as absent, or its field as null.

**A paged lookup finds a narrow key.**  `store_load_key`, `store_load_keys` and a lazily bound hash
answered "absent" for a key the image held when the key field was a `limit(…)` range not starting
at 0, or a one-byte range at 128 and above; they now find it, as `store_load` always did.

**`store_persist_copy` answers false when it could not write the image's sidecar.**  It answered
true and left the new image beside no sidecar, or beside the previous write's.  The image and its
sidecar are now written together: a failed write leaves the previous pair as it was.

**A sandbox may use the safe stdlib without a grant.**  Arithmetic, text, collections, JSON and
the other stdlib functions that compute only on their arguments are admitted under every sandbox
profile; `allow_libs = ["code"]` is no longer needed to multiply.  The stdlib functions that reach
the host now carry a gate a profile grants: `io#append` (print and log), `process#update` (`exit`),
`time#read` (`now`, `ticks`), `env#read` (`arguments` and the program directories), `fs#read`
(lazy stores), `thread#update` (`par` loops and `parallel { … }` blocks) and
`host#read` / `host#append` (`host_input` / `host_output`).  A profile that printed through
`allow_libs = ["code"]` now grants `io#append` instead.

**A narrowing is proved at the store, not carried in the type.**  `x & 255`, `a % 10`, `u8 + u8`
and an `if` of constants no longer give their result a hidden range type.  The store that needs the
range proves it there: `lo: u8 = x & 255`, `s: u16 = p + q`, `(x & 255) as u8` and
`v: vector<u8> = [x & 255, x & 15]` all compile as before.  Two things change.  A vector literal of
such values is a plain `vector<integer>`, so `[a & 1, a & 2]` compiles in any order (it was refused
unless the widest element came first).  A local bound to a masked value is a plain `integer`, so
`m = x & 255; lo: u8 = m` is now refused — mask at the store, or declare `m: u8 = x & 255`.  A
narrowing refusal names the range it proved: "cannot implicitly narrow integer (here 0..=510) to u8".

**A call inside a template hole builds its parameter's type.**  `"{take("x{n}")}"`, where `take`
expects a target type such as a `Query`, was refused "expected Query, got text" although
`a = take("x{n}")` builds one.  It now builds the `Query` there too.  A template passed as any
argument or returned from a function builds the target, as LOFT_LITERALS.md says.

**A lambda can be a generator.**  `f = fn(x: integer) -> iterator<integer> { yield x; yield x + 1; }`
and `for v in f(10)` now yield `10 11` on both backends, as a named generator does — also through
a `fn(…)` parameter or a struct field, with captures, and after the function that made the lambda
has returned.  It panicked on the interpreter, leaked its yields into an enclosing generator, and
did not compile with `--native`.

**`==` between vectors of different number types compares their values.**  `vector<u8> [4, 2, 0]
== vector<integer> [4, 2, 0]` answered `false` — the comparison read bytes, so some unequal pairs
answered `true` — and now compares element by element: integer widths, `float` and `single` by
value, nested vectors recursively.  Element types that only meet through an `as` (`character`
against `integer`, `boolean`, `text`, an enum) are a compile-time error naming both.

**An optional group can stand anywhere in a slice pattern.**  `[Num { n }, (Tag { t })?]`,
`[Num { n }, (Tag { t })?, End]` and `[a, (Kw { k } Op { o })?, ..rest]` were parse errors — only
a group at the very start was accepted.  The group takes its elements when they are there (`t` is
null when not), and what follows must fit what it left.  A field in an alternation branch can be
renamed (`Tag { t: u }`).

**Two generator shapes compile with `--native`.**  `yield from h` where `h` is a generator you
already hold (a local you took values from, or a parameter), and a `&` link to a record
parameter inside a generator (`r = &b; … yield r.n`), failed in rustc.  Both now build and answer
what the interpreter answers.

**Generics accept a plain enum where `==` is required, and see a recursive enum's own field.**
`fn same<T: Equatable>(a: T, b: T)` refused a plain `enum Col { Red, Green }`; and inside
`fn f<T>(l: Lst<T>)`, matching `Cons { t }` on `enum Lst<T> { Nil, Cons { h: T, t:
vector<Lst<T>> } }` was refused with "variant Cons has no field 't'".  Both compile now.

**Comparing two tuples that hold a struct gives the right answer.**  A function ending in
`(p, 1) == (P { hidden: 41 }, 1)` answered `false` for equal tuples, and did not compile with
`--native`.  It now answers `true`, on both backends.

**`sizeof` inside a generic answers the size of the type it was called with.**  In
`fn g<T>(x: T) -> integer { sizeof(x) }`, `g(5)` answered 0 instead of 8, at every type; and
`sizeof(T)` was refused.  Both now answer what `sizeof` of a value of that type answers outside
the generic.

**A sandboxed script can no longer read a private field by comparing.**  A field linked
`secret#read` was refused when read, printed or matched, but `p == P { …, hidden: c }` in a loop
found its value.  Comparing host data with `==` or `!=` now needs the same grant as reading it.

**The `avoidable-copy` advice no longer reports a move as a copy.**  Putting a value with an
`OpDrop` into a struct or vector moves it, and the advice said it "could not be moved" because
it was "still used after this point" — even when the only other use was on a branch that did not
move it, or in the same literal.  Those notices are gone; a real copy is still advised.

**A block at the start of a statement gives its value.**  `{ { 4 } - 1 }` is 3, and a function
ending in `{ … } - 1` returns that; the inner block's value used to be dropped, so `- 1` was a
statement of its own and the answer was -1 (and `+` or `*` there was refused).  A block that
ends in a value and stands as a statement now needs a `;` before the next statement, exactly as
an `if` that ends in a value already did; a block whose last statement has no value needs none.

**A view into a collection keeps its old element when the collection is rebuilt by a call.**
After `e = h[1]; h = load()`, `e` read and wrote the element of the NEW collection for a
`hash`, `sorted` or `index`, and a `vector` of values with an `OpDrop` read memory already
released.  `e` is now copied out first and keeps what it had, as it already was for
`h = [ … ]`; with an `OpDrop` element the rebind is refused, naming the view.

**A `for` over a range whose start may be null no longer warns about its own loop
variable.**  In `for i in n..5` with `n: integer?`, storing `i` somewhere that holds a plain
`integer` warned that a null could land there, and at `u8` it was refused.  A null start makes
the loop run no rounds, so `i` is never null and the store is fine; it now compiles cleanly.

**A program in a browser page learns that its server is gone.**  `engine_host::run_client`
returns once the server connection closes, after the disconnect event (`kind` 2) has reached
`on_event`.  It did so in a desktop program and never in a browser page: a page whose server
had stopped kept running, received no event and printed nothing.  The same holds for a server
that was never there: the page now prints `engine_host: cannot connect to <host>:<port>` and
`run_client` returns, as on the desktop, where it used to wait for ever.  In a browser page
`on_tick` no longer runs before the connection is up.

**Installing a package no longer fails for a few minutes after the registry is updated.**
`loft install`, `loft update`, `loft search` and a program's first `use` of a registry
package could stop with *registry index signature INVALID* right after any library was
published, and work again a few minutes later.  The package list and its signature were two
downloads, and the host could serve a new list beside the previous signature.  Both are now
read from one fixed state of the registry.  With a mirror (`LOFT_REGISTRY_URL`) that offers no
such state, the message says the two files may be from different moments and to run the
command again.
**A hash can be walked inside a format string.**  `"{for e in h {e.k}}"` over a `hash`
stopped the program with a store error on both backends; it now gives the entries in key order,
as a `for` loop does.

**Operands are evaluated left to right, also around a call that answers a vector or a
record.**  `set(j, 2) + len(j.keys())` read the keys before `set` had written them, and
`c.n + made(c).v` read `c.n` after `made` had changed it, on both backends.  Each operand now
sees exactly what the operands to its left did.

**A vector parsed from text can be returned, and holds values of its own type.**  A function
that bound `vector<T>.parse(text)` to a local and returned the local handed back a vector
whose memory was already released; so did binding it inside an `if` block and reading it
afterwards.  Compiled programs answered an empty vector, interpreted ones usually the right
one.  Also, `vector<integer>.parse` and `vector<float>.parse` gave elements no operator
accepted, and `vector<text>.parse` printed its texts with their quotes.

**A struct-enum parsed from text can be returned from a function.**
`fn load(t: text) -> Shape { Shape.parse(t) }` compiled, and its result could not be bound,
stored in a vector or a field, or passed on: "cannot change type from Shape to Shape".

**Live reload reaches a function that returns or takes a nullable value.**  Under
`loft --native` with live reload, a function such as `fn find(v: vector<S>, i: integer) -> S?`
or `fn score(s: S?) -> integer` stayed on its compiled body: an edit to it was never picked
up, and it could not be handed to the debugger.  It is now treated as its non-nullable twin
is.  A small record returned by value (`fn make(n: integer) -> P`) crashed the program when
such a function was handed to the interpreter; that is fixed with it.

**A local that was given `null` after a struct literal releases its record.**  This is
visible only as memory: `p = S { … }; if done { p = null; }` kept the record until the
function ended on one build path and now releases it on every path.

**A null test narrows a nullable struct-enum.**  Inside `if s != null { area(s) }`, and on the
else side of `if s == null`, a `Shape?` is a `Shape`: the call was reported as storing a
nullable into a non-null parameter, where the same code over a struct was not.

**A function that returns a record from an `if` with a `match` inside compiles with
`--native`.**  `fn pick(p: vector<S>, c: integer) -> S { if c == 0 { S { a: 1 } } else { match p
{ [a, ..] => a, _ => S { a: 5 } } } }` ran on the interpreter and stopped the native build
with a Rust type error.

**A `null` handed to a non-nullable record parameter is still `null` when it comes back,
under `--native`.**  `fn keep(p: Point) -> Point? { p }` called as `keep(null)` — which the
compiler warns about — answered a `Point` that was not `null`, with every field null, in a
compiled program, and `null` in an interpreted one.  The same happened when the parameter was
one arm of an `if` or a `match`, and when it went through a second function first.  Both now
answer `null`.

**A copy of a `null` is `null`.**  A `null` handed to a non-nullable record parameter (which
the compiler warns about) and then copied — `q = p`, or returned through a local — became a
record whose fields were all zero, in both interpreted and compiled programs.  The copy is now
`null`, as the parameter is.  A vector element or an inline field cannot be `null`: storing
such a value into one still writes nothing.

**A returned field of a record that is `null` is `null`.**  `o = f(x); return o.inner` answered
a record of zeros when `o` was `null` and the returned record held only numbers, or when `o`
was declared `O?`.  It answers `null`, as reading `o.inner.a` already did.

**A drop hook runs once when a function returns a nullable local.**  With `fn OpDrop` defined
for `H`, a function declared `-> H?` that returned a local declared `H?` ran the hook twice
for one record: once inside the function, before the caller had read the result, and once
when the caller let go of it.  The same function written with `H` ran it once; both do now.

**A parameter of type `S?` is passed as fast as one of type `S`.**  This is visible only as
speed, under `--native`: a small record without text or collections crosses a call as its
fields, and a `p: S?` now does so too, with one extra flag that says whether it is there.

**A function returning `S?` is as fast as one returning `S`, in more shapes.**  This is
visible only as speed, under `--native`.  A function that returns a small record without
text or collections hands its fields back directly.  A `-> S?` did that only when every way
out built the record or answered `null`; one that also handed back an element of a vector, a
parameter, or the result of a `-> S` function went through a buffer, with a copy and a release
per call.  It now takes the direct route its `-> S` twin takes.

**A struct copied from a missing record into a new vector entry holds its defaults.**  Under
`--native`, appending `E { prev: v[i] }` after clearing the vector, where `v[i]` is past the
end, could leave `prev` holding the values of the entry that was cleared.  It now holds the
type's defaults, as the interpreter always answered.

**A vector first bound to a slice keeps the slice.**  `s: vector<integer> = big[1..3]`
followed later by `s = other` read the slice as empty, or stopped the program, and did not
compile under `--native`.  The slice is now what `s` holds until the rebind.

**A function that returns a `??` result of a record with text returns the right record.**
`pv = maybe(a) ?? Ht { … }; pv` handed the caller a record already released when the default
was taken; a later value could read 0.  It now returns the default intact.

**Reusing a local name for different kinds of values no longer releases memory still in use.**
One name bound to a call's result in one place and to an element of a vector in another — in
two loops, in an `if` arm, or once through `??` — could release a record the program still
read, or keep one it should have released, on both backends.  The values usually came out
right until the memory was reused.  Each binding now releases what it owns once.  A
call's result read inside a loop on the interpreter is likewise released once per pass.

---

## 2026-10

The **one-meaning** release.  A spelling now means one thing wherever it is written: `==`
compares what two values hold, whatever their type; an import brings in exactly what it names;
a `const` value stays read-only wherever it is handed.  Compiling does about half the work it did,
and a file or a library's bytes can be read without copying them.

### May need a change in your code

Each of these refuses something that used to compile, deprecates a spelling, or changes an
answer on purpose.  Each error or warning names what to write instead.

**`==` compares what two values hold, for every type.**  `b = a; a == b` answered `false` for a
struct: every variable is its own value, and `==` compared which record each name held.  Now two
structs are equal when their fields are, a list when its elements are (in order), a `hash`,
`sorted`, `index`, `spatial` or `trie` when it holds the same records whatever order they went
in, and an enum value when its variant and fields are.  A `reference<T>` field is followed to the
record it names, and a value that points back at itself still gets an answer.  `vector ==
vector`, which was refused, works.  A type's own `OpEq` still decides for it, `x == null` still
asks whether it is there, and a generic `same<T: Equatable>(a, b)` now takes a struct, a list, a
tuple or an enum.  **If you used `==` on structs to ask "is this the same record?"**, write
`&a == &b` — the one spelling of that question, and `&` on one side only is refused.

**`use lib;` brings in the name `lib` — and nothing else.**  A bare `use` poured every public
name of the library into your file, and a name could even arrive from a library you never
mentioned, by way of one you did.  Now `use lib;` lets you write `lib::name`; `use lib::*;`
brings every public name in bare, which is what the old spelling did for your own file; and
`use lib::(a, b);` brings in just those.  An import serves the file it is written in — a library
that wants to hand names on to its users writes `pub use`.  Code that calls a library's functions
bare after `use lib;` now stops with an error naming the library and both cures.

**A `const` value stays read-only wherever you hand it.**  `fn total(v: const vector<T>)`
promised not to change `v`, but the value could still be changed by handing it on: to a function
whose parameter is plain, through a function reference, to a `map` or `filter` callback, or from a
closure that captured it.  Each of those now says so.  A write through a lambda's `const`
parameter, through a closure's capture, or through a short `|p|` callback over a `const`
collection is an error, like any other write to a `const` value.  Handing the value to a plain
parameter is an error too: declare that parameter `const` if the function only reads it
(`fn(const T)` for a function type), or pass a copy.  The standard library's readers — `len`,
`sum`, `join`, the `JsonValue` accessors and more — already declare theirs.

**`self` is the one way to write a method, and `both` is deprecated.**  A function whose first
parameter is `self` was already callable both as `x.f()` and as `f(x)`; now it can also be
imported by name, `use lib::(f)`, which was the one thing only a `both` function could do.  So
`both` means nothing `self` does not, and declaring one prints a warning asking you to rename it
to `self` — nothing about how it is called changes.  Along the same line, a method and a free
function with the same name on the same type are refused: `x.doit()` and `doit(x)` must never
run two different bodies, and before, the free one was silently unreachable.

**A library reaches Rust through `#native`.**  `#rust "…"` and `#iterator` are the standard
library's own templates for the compiler, and a library using them is now refused by name, with
the cure: a bare `#native` on the function and a native crate beside the library, which reaches
all four targets.

**`a = &h` on a `hash`, `sorted`, `index`, `trie` or `spatial` is now a link, as it always
was for a vector.**  It was a copy: the alias got its own collection and the two went their
separate ways from that line on, each seeing only its own writes.  Starting from an empty
collection that looks like the alias throwing appends away — `len(h)` stays 0 — but the
records were never lost, they were going into the alias.  Starting from a collection that
already had records it was harder to see: after one append through each name, both reported
a length of 2 and they were different pairs.  A write through either name now reaches the
other, at a local, at a struct field, and for every keyed kind.  Passing one as a `&`
parameter is still refused rather than silently wrong, and says so.

**A list that is `null` is one value through every name, and prints `null`.**

- **An append to an empty-by-`null` list lands however the list is reached.**  A
  `vector<T>?` or `hash<…>?` local holding `null` is filled by `c += [x]` — and now also when
  it is handed to a `&` parameter (`fn add(c: &vector<T>?)`), linked with `c = &a`, or set back
  to `null` after it held something (`r = null; r += [x]`).  Before, those appends were lost
  without a word (a `hash` stopped with an internal error), and a list rebuilt inside a loop
  could leave one store unreleased.  `c?` inside such a `&` parameter now gives the list's
  default like it does anywhere else, instead of being refused.
- **Setting a list to `null` reaches every name for it, and an absent list prints `null`.**
  With `c = &a`, `a = null` now makes `c` null too (and the other way round), for vectors and
  keyed collections alike; `s.h = null` on a `hash` field now leaves `s.h == null` true.  And
  `"{s.items}"` of an absent list prints `null`, not `[]`: an empty list still prints `[]`.

**`0.0` and `-0.0` are one key.**  A `hash`, `sorted` or `index` keyed on a `float` or `single`
held them as two entries while `0.0 == -0.0` answered `true`.  They are one entry now: the later
insert replaces the earlier, as with any equal key.

**A `limit(lo, hi)` type refuses a value it cannot hold, like `u8` always did.**  Storing a
plain integer into `integer limit(0, 7)` — a field, a parameter, a variable — compiled and
silently stored the range's default (0, or the bound nearest zero) with nothing reported,
where the same store into `u8` was refused with the cure named; `x as integer limit(0, 7)?`
answered `x` unchanged.  All three now behave as the width aliases do: the store, call and
out-of-range literal are refused, and the message says to write what the value becomes
(`x ?? 0`) or to take the checked cast, which is `null` when it does not fit.  A program that
relied on the silent default gets an error at each such site and the same 0 back once it
writes `?? 0`.  The `redundant-coalesce` lint no longer flags that `?? 0` as unused.  Also, a
`limit` bound the type cannot carry is refused once and recovers as plain `integer`, instead
of adding a second error about a type you never wrote.

**A path can be asked whether it is a symbolic link.**  `is_symlink(path)` answers for the
link itself, where `is_dir` and `is_file` answer for what it points at — so a directory walk
that must not follow links has something to ask.  Measured by the first script written for
@PLN179: without it, a tracked `docs -> doc` link listed every script under `doc/` twice.
`false` on a browser host, which has no links.

**A mistyped `=` in a condition is refused.**  `if v[9] = 2 { … }` — a store where a comparison
was meant — used to compile and then behave differently on each backend.  It is now refused
with the cure: write `==` to compare, or move the store to its own line.

**A generator can no longer take a `&` parameter.**  `fn gen(p: &vector<integer>) ->
iterator<…>` is now a clear compile error. It ran on the interpreter with a hidden risk (the
generator can outlive the variable the `&` names) and did not compile with `--native`. Pass a
struct or vector instead: the generator shares it with the caller, so it can still leave a
position or a count behind in one of its fields.

**A value with a release hook is either moved or refused, and the compiler tells you which.**
A type that declares `OpDrop` holds something outside the program — a file, a lock, a
connection — and releasing it twice closes a handle you already closed.  Two new errors, on
by default, stop that at compile time.  `copy-of-droppable` refuses a COPY of such a value
the function does not own: a parameter (`x = p`), a member of a container (`Hold { h: s.h }`,
`return d.h`), a member of a call result bound to a name.  `read-after-move` refuses a READ
of a name after its value MOVED: `a = open(1); k = Hold { h: a }; a.id` — `k` holds the only
lease now, so `a` is spent.  A move inside one branch of an `if`, or inside a loop, spends the
name on that path, and a later read any such path reaches is refused.  Reading the name
inside the statement that moves it is fine (`N { h: c, tag: c.id }`), and giving it a new
value makes it usable again.  Each error says what to write instead: read the value through
the structure it moved into, pass it as an argument, or build it where it belongs.
`LOFT_NO_LEASE_REFUSE=1` switches both off, as the first step when a program stops
compiling with one of them.

**Handing a collection and one of its elements to the same function is refused when that
function changes the collection.**  `f(s, s.items[0])` where `f` adds to or removes from `s` left
the element argument pointing at memory that had moved, and only some spellings of it were
caught.  All of them are now, at compile time, with the message naming the call — the same
refusal loft already gave for a `&` reference into a collection that is disturbed while it is
still in use.
**A block that hands back part of something it built keeps it alive.**  A `{ … }` used as a
value can build a struct and hand back one of its collections:

```loft
items = { b = Basket { rows: load(), tag: 1 }; b.rows }
println("{len(items)}");
```

The block used to give you a pointer into storage it released on the way out.  You usually got
the right answer — the bytes were still there — and sometimes another value had already moved
in.  Now the block hands back a copy of its own, so what you read is what it built.  Nothing to
change in your code.

**Two `index` collections over the same records are refused however you spell them.**  Writing
the second one `index<E[k]>?` slipped past the check that says two indexes cannot share a record
set, and the two then overwrote each other's bookkeeping: a lookup answered "not found" for a
record the same collection would happily list back to you.

**A key that may be absent is refused where absence has no key.**  `spatial<Point[x, y]>` with a
`text?` axis compiled and then answered `null` for a point you had just inserted; a `trie` with a
`text?` key was refused with advice about coordinates.  Both now say what is wrong — an absent
text has no bytes to walk, an absent coordinate has no position — and point at `hash`, `sorted`
or `index`, which key on the value and hold an absent key like any other.

**A `match` arm now has to answer in the type its siblings answer in.**  Every arm was parsed
without knowing what type the `match` as a whole was expected to produce, so an arm of another
type was neither converted nor refused: a `float` destination with an integer arm read the
integer's BITS as a float, an `integer` destination with a `2.5` arm read the float's bits as
an integer, and `250 + 10` landed in a `u8` local holding 260.  All of it silent, on both
backends, and for every kind of subject you can match on.  Arms now convert to the type their
siblings answer in, exactly as an `else` block converts to its `if`'s — so the integer arm
becomes a real `2.0`, and the ones that cannot convert are reported and name the arm.

**A `match` used for its value now says so when an arm gives none.**
`v = match k { 1 => { 5 }, _ => { println("one") } }` quietly set `v` to null when the second
arm ran, and on compiled programs it failed with an error from the Rust compiler instead. It
is now refused where you wrote it, with a message saying to give the arm a value or end the
`match` with `;` to make it a statement.

**A `match` over an endless iterator stops with an error instead of filling memory.**  The
values a `match` pulls from an iterator are now limited to one million (`LOFT_MAX_LOOKAHEAD` to
change it, `0` for no limit). Past the limit the program stops with a message naming the
`match` and the limit. Before, an iterator that never ends made the program allocate memory
until the machine killed it.

**A package's required loft version holds no matter how the package is reached.**  A
library that needs a newer loft was refused when you `use`d it directly, but accepted when
another library you used first had already pulled it in.  Now it is refused either way,
with the same message.

**A store written by an older version of your program is refused, not misread, by every
way of opening it.**  A struct that gained, lost or changed a field lays its records out
differently, and `store_load` already refused a store written with the old layout.
`store_persist_bind` on an existing file did not: it bound the store and read each record at
the wrong offsets, and then marked the file with the new layout, so later loads accepted it
too.  `store_load_url` and `store_load_url_trusted` did not check at all.  All three now
answer `false`, name what differs, and leave the file and your collection untouched.  Rebuild
the store with the new program, or open it with the version that wrote it.

**A value made inside a block is released when the block ends.**  A binding inside an `if`
arm or a plain `{ … }` now ends at that block's closing brace, as it does in Rust and as a `for`
body always did — and a type with an `OpDrop` runs it there, where it used to run at the end of
the function.  If your `OpDrop` releases something a later line still relies on — a transaction,
a lock — declare the binding where you want the release to happen.

**A cast to a variant answers that variant, never `null`.**  `s as Circle` on a `Shape` used to
answer `null` when `s` held a `Rect`, while its type said it could not be null — so `c.radius`
read a hole and a null test on `c` was reported as always false.  Now a miss answers a `Circle`
with every field at its default, and the cast warns (`variant-cast-default`) unless you checked
first (`if s is Circle { … }`) or wrote `s as Circle?`, which is the spelling that answers `null`
on a miss.  A miss the compiler can already see — a known `Rect` cast to `Circle` — is an error.
Parsing text into a plain enum works the same way: `t as Color` answers the first variant for a
text that names none and warns (`enum-parse-default`); write `t as Color?` or `t as Color ?? Blue`.

**A name after `:` in a `match` field pattern binds.**  `Circle { radius: r } => r * 2` compared
the field against an `r` already in scope (and fell to the next arm when it differed), or was
refused when there was none.  It now binds `r`, the way `Circle { radius }` binds `radius`.  An
`is` capture still takes bare names only — `if s is Circle { radius: r }` is refused, and the
error says to use `match` for the rename.

**`0N` zero-pads a number, and is refused on anything else.**  `{flag:05}` on a boolean rendered
`true0`, and `{v:010}` on a vector or `{p:012}` on a struct put the zeros after the whole text.
A character, an enum, a struct, a list and a boolean now refuse `0N`, as text already did; use a
fill for them (`{flag:*>6}`).  A `for` inside a hole still pads each number it produces
(`{for n in v {n}:03}`).

**A value nothing reads is reported for records and lists too, and for parameters.**  `x = 1;
x = 2` warned that the first value was never read, but `b = Box { n: 1 }; b = Box { n: 2 }` and
`v = [1]; v = [2]` did not, and a list or record bound and never used at all went unreported.
They now warn as a number does.  A plain parameter is the function's own name for the value, so
replacing it changes nothing for the caller: `fn reset(b: Box) { b = Box { n: 0 }; }` now says
that the value `b` received is never read and that the new one is never read either, with
`b: &Box` as the cure when the caller is meant to see it.  Handing such a parameter to a `&`
parameter that replaces it is reported the same way, and so is a `text` parameter replaced
before it is read, also when the function returns it.  A library built with warnings denied may
need the unused value removed.

**`regex` 0.4 drops `regex::find` and `regex::split`.**  The text methods `find` and `split`
took every bare call, so these two were reachable only through `regex::` and answered something
different from the bare spelling.  Write `input.search(pattern)` and `input.split_on(pattern)`.
A function marked `#superseded` is removed this way whenever a method of the same name hides it.

### Everything else

**A `&` link writes its source for every nullable value.**  `c = &n; c = a` with `n` a
`vector<T>?` re-pointed `c` at a copy and left `n` as it was, and an annotated
`c: &vector<T>? = n` read a garbage length.  A link to a nullable list, record, text, keyed
collection or struct enum now writes its source exactly as its non-null twin does — as a local
link, an annotated one or a `&` parameter, from a `null` source too.  A list literal written
through a `&hash<…>` parameter is no longer refused as a change of type, and a plain
`vector<T>?` parameter given a new list no longer writes the caller's.

**An overloaded function can be passed as a value.**  `call(bump, 4)` with two `bump`
definitions resolved the name to `null` and then reported a missing argument; it now takes the
definition whose signature the parameter asks for.

**A field-capture list standing where an `if` body belongs is reported once.**
`if c is Circle { radius } else { … }` named the cure and then printed four "Expect token"
errors about nothing you wrote; the first error is now the only one.

**A generic format hole renders as the type it is called with.**  Inside
`fn show<T: Printable>(x: T)`, `"{x:05}"` rendered `show(42)` as `42000` and `"{x:5}"` put a
number on the left, because the hole was rendered as text for every caller.  It now renders
exactly as the same hole with the concrete type: `00042`, `   42`.  A precision (`{x:.2}`) or a
radix (`{x:#x}`) now works for the types that have one, and is refused, at the call, for those
that do not.

**A list literal holding `null` can be passed where the parameter says its elements may be
null.**  `f(["a", null])` against `fn f(v: vector<text?>)` was refused, although the same list
could be stored in a `vector<text?>` variable; so was a list of records with a `null` in it, and
a list of lists.  They are all accepted now.

**Checking an element for `null` narrows it.**  In `for e in v { if e != null { s += e.a } }`
over a `vector<P?>`, `e.a` still counted as possibly `null`, and the function returning `s`
warned about it.  The check now does for a list element what it does for a variable.

**Assigning a whole variable always copies it.**  `b = { a }`, `b = if c { a } else { … }` and
`b = a as Circle` — each assigned to a `b` that already held a value — made `b` and `a` the same
value, so a change through `b` showed up in `a`.  They copy, as `b = a` does.

**A list literal after a `.map` over another keeps its first element.**  After a `.map` over
one inline list of lists, the next such literal's first element read empty:
`[[1,1,1,1,1], [1]].map(|x| { len(x) })` answered `[0, 1]`, and a `for` or `.reduce` over it
summed as if it were empty — on both backends, with no message.  It answers `[5, 1]`.

**A comprehension that yields a tuple element copies it.**  `[for x in pairs { x }]` over a
`vector<(integer, integer)>` answered garbage on the interpreter; with a `text` member it
crashed, with a list member it stopped with a store error, and `--native` did not compile it.
It now builds a fresh list of independent copies, filtered or not.

**A parameter default may read the call's earlier arguments, and a tuple default works.**
`fn h(k: integer, t: (integer, integer) = (k, 9))` read the CALLER's first local instead of
`k` — `h(1)` answered `(0, 9)` — and a default that builds a text-carrying tuple through a call
(`= mk(k)`) answered `null` members on the interpreter and did not compile with `--native`.
Both answer what the same expression written as the argument would.

**A write to something locked is refused the same way everywhere.**  A value locked with
`#lock = true`, a constant and a mapped file cannot be written.  A development run stops at the
write with the lock report; a `--production` run logs the write, discards it and carries on
with the old value.  Before, a production run stopped too, a write to a locked `text` crashed
inside loft, and a loop writing a locked list under `--native` changed it with no message.

**`stack_trace()` names the line each frame was called from.**  A frame's line is the call that
entered it, and the outermost frame answers 0, as the documentation said.  The interpreter
gave the NEXT line when a call ended its statement, and `--native` gave each function's
declaration line.
**A function that reads a vector parameter a few times outside any loop** now looks the
vector up once at entry instead of at every read, as a loop already did.  Byte-level
decoders, which read the head of a value a byte at a time, are where it shows.

**`text_from_byte_range(bytes, lo, hi)`** makes a text from part of a byte buffer without
copying the part out first: what a decoder writes once it has found where a text starts and
ends, instead of `text_from_bytes(bytes[lo..hi])`.

**Returning a field of a local, or passing a call's result straight into another call, no
longer copies the record.**  `d = decode(bytes); return d.value` used to copy the value into
a fresh record for the caller and free the one it came from; now the caller is handed the
record as it stands.  And `check(decode(bytes))` — a call whose result goes straight into
another call — used to copy that result once more where `d = decode(bytes); check(d)` did
not; the two spellings now cost the same.  Nothing in your code changes;
`LOFT_NO_RETURN_FIELD=1` and `LOFT_NO_ADOPT_FIRST_BIND=1` restore the copies.

**Freeing small records inside a store no longer updates the store's free list for each one.**
A store now starts in a phase where a freed record is merged with its free neighbours but kept
out of the free list, and once enough has been freed one pass puts it all back.  A store that is built and then released whole — a call's result,
a decoder's tree — never pays for its frees at all.  The pluginabi library's `check_request`
runs 10 % faster with no change to it, together with a cheaper release of a record whose enum
field holds nothing.  `LOFT_NO_LAZY_FREE=1` restores the per-free update.

**A function that builds a vector and returns it inside a record copies nothing on the way
out.**  `items: vector<T> = []; …; return Out { items: items }` used to build the vector in a
store of its own and copy every element into the result; now it is built where the result
lives, and a decoder that does this at every level (the cbor library's `read_value`) builds
its whole tree in one store — its decode bench runs in 60 % of the time it took.  Nothing in
your code changes; `LOFT_NO_EXIT_VECTOR=1` and `LOFT_NO_PLACE_RESULT=1` restore the copies.

**Bytes can be read without copying them.**

- **A file can be read without copying it.**  `file_map(path)` maps a file read-only and
  answers its bytes as an ordinary `vector<u8>`: the length, an index, a loop, a slice and
  `text_from_bytes` all work as on any vector, and nothing was copied into memory of the
  program's own — the bytes stay the file's for as long as the vector lives.  A write into
  them is refused with the advice to copy first (`w = v[0..len(v)]`); a missing file maps as
  null, like `read_bytes`.  This is the first of the FOREIGN stores (@PLN174): memory that
  belongs to somebody else — a file, later a library's buffer or the host's frame — served
  through the same store contract every read already uses.
- **A slice of a mapped file copies nothing.**  `sub = m[lo..hi]` on the bytes `file_map`
  answers is a view: `sub` reads the file's bytes in place, for as long as it is bound and
  whatever happens to `m` meanwhile, and `text_from_bytes(m[lo..hi])` decodes straight off
  the mapping.  Like the mapping, a view is read-only — writing it is refused with the same
  message, and the cure is the same: bind it (`w = sub`), which copies, and write `w`.  Fixed
  on the way: a bind of a mapped vector (`w = m`) and a `par` loop over one crashed, and a
  `vector<u8>` parameter rebound from its own slice (`p = p[1..3]`) copied eight bytes per
  element.
- **A library can hand you its bytes without copying them.**  A native library that
  decodes a payload used to copy it into a loft vector; with loft-ffi 0.1.2 its bridge can
  answer the buffer it already built (`foreign_vector_from_owned`), and your `v =
  lib::decode(x)` reads those bytes in place — length, index, iteration, a slice, `text_from_bytes`
  — exactly as before.  Such a result is read-only, like a mapped file: writing into it stops the
  program with the advice to copy first (`w = v`).  A mapped file or such a result handed to a
  native library function now works too (it used to crash).

**A slice is a vector wherever a vector is expected.**  `v[lo..hi]` used to be accepted
only in a `for` loop or on the right of a bind; handing it to a function
(`f(v[2..5])`), returning it, putting it in a struct field or in a vector literal was
refused with "expected vector, got iterator" and sent you through a local or a
comprehension.  Every such place now takes the slice as the fresh vector the bind would
have made, on both backends; a keyed range slice (`sorted`, `index`, `trie`) stays a
`for`-only iterator.  And a slice of a scalar vector is copied in one block instead of
one element at a time (forty 200 000-element slices: 0.13 → 0.03 s).

**A type with a release hook can say how a copy gets its own: `fn OpCopy(self: T)`.**  A copy
of such a value copies the bytes and then runs `OpCopy` on the new one, so a reference-counted
buffer can take a second reference and both copies are released once each.  A struct holding
such a member runs its own `OpCopy` first, then its members'.  It covers every copy — a
parameter bound or returned, a member placed in a literal, a tuple or a collection, a whole
collection copied or appended to — and a copy is still refused when anything inside the type
has a release hook and no `OpCopy`.

**You can now ask whether a small-width number actually fitted.**  `u8`, `i8`, `u16`, `i16`,
`u32` and any `integer limit(lo, hi)` use every value they have room for, so when a result
does not fit, the slot quietly takes the type's default — and a `0` that arrived that way
looked exactly like a `0` you computed.  Write the check on the line after the store and it
tells you:

```loft
health: u8 = 250;
health += 10;
if !health { println("the boost did not fit — health is {health}"); }
```

Nothing else changes: the value stored is the same one you get with no check written, and a
program that says nothing behaves exactly as before.  The check has to be the very next
statement — further away there would be nowhere to keep the answer except in the number
itself, which would cost every element of a `vector<u8>` the byte the small type was chosen
for.  Move the line and the compiler tells you the check stopped working rather than letting
it go quiet.  `?? <value>` is the other half of the same edge, and works in the same place:
it lets you name what the slot takes instead of the type's default.

**A generator can hand out lambdas that capture its variables.**  `yield fn(a: integer) ->
integer { v += [a]; len(v) }` used to crash when the lambda was kept after the generator
finished, gave wrong answers when two such lambdas captured the same variable, printed an
internal `BUG` line when a loop consumed them to the end, and did not compile with `--native`
through `yield from`.  Each yielded lambda now gets its own copy of the values it captures, so
it keeps working after the generator is gone, and changing the copy leaves the generator's
variable alone.  A lambda that is not yielded still shares what it captures, as before.

**A `match` or `if` arm may hand back the enum it is choosing over.**  `e = match e {
Circle{r} => Circle{r: r + 1}, _ => e }` — replace one variant, keep everything else — was
refused with *"expected Circle, got Sh"*, as was its `if` spelling, where the same value
returned through a function typed as the enum was accepted.  A variant and its enum join to
the enum, and now they do.  The same change closes the other half of it: a `match` whose arms
answer in different variants used to keep the FIRST arm's variant, so `v: Circle = match e {
… Square{…} }` was accepted and read a `Square`'s bytes through `Circle`'s fields with nothing
said.  It is refused now, as the `if` spelling always was.  (loft#1390)

**Starting and compiling do much less work.**

- **Compiling does much less work.**  Reading a program in — parsing, checking names and
  scopes — now takes about 48 % fewer instructions and half the memory allocations it did
  before, measured on a 12 800-line program; the answers it produces are byte-for-byte the
  same.  Every program benefits, and the edit loop most.
- **A program using a library that has its own dependencies starts at once, and works
  offline.**  `use graphics;` alone — nothing from it called — used to cost about a second and
  80 MB on every launch, because such a program was never kept in the startup cache; it now
  starts in about a tenth of a second.  And with `LOFT_OFFLINE=1` the libraries graphics itself
  uses are found in the local cache, taking the newest copy graphics' own manifest allows; when
  none fits, the message names the version range and the copies that are there.
- **Running an unchanged program natively starts at once.**  Every native run used to re-read
  and re-translate the program before finding it already had the compiled result.  It now
  recognises the program from its source files and starts the compiled copy directly, in about
  a twentieth of the work; any change to the program, its libraries or the standard library still
  rebuilds it.
- **Running a program again after editing it is faster.**  loft keeps a compiled copy of each
  program, and when you change the program it used to read the whole standard library again as
  well.  It now reuses the standard library it already read, so a small program starts in about
  a sixth of the work it took before.  A changed standard library is still always read again.

**A record that arrives through a chain of calls is built where it will live.**  A helper
that ends in `return build(n)` used to cost a store of its own for every result, on top of
the one its inner builder wrote; it now hands the caller's buffer through, on both backends.

**The interpreter runs about twice as fast.**  `loft --interpret` spent most of each
operation on bookkeeping: every push and pop of its stack went through the general store
checks, and the dispatch loop did the work of the debugger, profiler and memory checkers
even when none was on.  The stack now has a direct path, and a plain run uses a lean loop.
Each instrument keeps its checked path when you turn it on.  Integer arithmetic,
comparisons and loop tests on local variables now run as single operations, and so do each
step of a `for c in text` walk and each integer element read or written at a local index.
Over the 79 bench routines the interpreter is 2.5× faster (median).  The loops gain most:
`split` 5.1×, `split_walk` 5.2×, `index_write` and `sum` 3.7×, `push` 3.0×.  Same output
everywhere.

**A loop that calls a helper whose `??` fallback carries a text keeps its fast paths on
`--native`.**  `q = seqs[n] ?? Seq { first: 0, count: 1, name: "" }` inside a helper made
every loop calling it give up its headers, because the fallback's text field counted as a
store write.  The fallback's buffer is the helper's own, so it no longer does.  stage's
`pack_instances` runs 3× faster, same output.

**A record passed by value and appended whole skips the field prefill on `--native`.**
`self.items += [p]` with `p` a small record parameter wrote every field twice: the default
fill, then the copy.  When the record owns no heap the fill is gone.  mesh3d's `sphere` is
1.3× faster again, same output.

**Appending a record to a struct's vector field is as cheap as appending to a plain vector.**
`self.items += [x]`, the way every library grows its collections, went through the runtime's
general record dispatch — two type walks and three empty bookkeeping steps per element, on
both backends.  It now takes the short path a bare vector always had.  mesh3d's `sphere` runs
1.4× faster on `--native`, same output; the interpreter shares the path.

**A loop over a small list of scalars builds no list.**  `for i in [tri.a, tri.b, tri.c]`
used to build a three-element vector on every pass and read it back; it now evaluates the
three values once and walks them directly, on both backends.  mesh3d's `mesh_to_floats` runs
1.5× faster, same output.

**A vector literal that widens its element type is read correctly in every position.**
`for f in [1, 2.5, 4]` read garbage for `f` (2.5's bits as an integer, and `1` stored as
an integer under a float vector): the widening converted the wrong item.  A literal
assigned to a variable was already right; the loop form now is too.

**A loop that tests an element for `null` before using it keeps its fast paths on
`--native`.**  `p = pts[i]; if p != null { out += [p.x, p.y] }` used to lose every hoisted
header in the loop, so each append resolved its store again; the null test is a plain
comparison and is treated as one.  mesh3d's `mesh_to_floats` runs 2.3× faster, same output.

**Appending a small computed record to a vector in a loop is one write per field on
`--native`, even beside a lookup into another vector.**  `out += [pt(x, y)]` next to
`a = pts[i]?` used to resolve the vector's store per field; the loop now reserves once and
writes each point straight into its slot.  The drawing library's `smooth` went from 5.4× to
4.6× of its Rust twin here; the rest of that gap is two known items, and the issue stays open.

**Small records passed into a function that builds more of them stay in registers on
`--native`.**  A function like `step(from: Vec3, d: Vec3)` whose body calls `vec3(…)` used to
receive its parameters as store records, because the builder's writes looked like writes to
a record the caller might share.  A builder writes only its own fresh result, so the
parameters now travel as plain floats and the builder's result does too: a physics step
built on `vec3` ran 2.5× faster with the same answers.

**A loop that builds one vector while reading another runs its reads at full speed on
`--native`.**  `out += [w[i]? * 2]`, `for e in ents { out += [e.q] }`, `out += [v[i]?.id]`:
the reads of `w`, `ents` and `v` used to resolve their store per element because the loop
grows a store, any store.  Now a growth counts only against the store it grows — two locals
own two stores — so the reads keep their one-time address, as in a loop that grows nothing.
Nothing changes in what a program computes; `LOFT_NO_DISTINCT_GROWTH=1` restores the old
emission if you ever need to compare.

**A loop that calls a function value is fast again when interpreted.** Each call through a
function value got slower the more calls the same function had already made, so such a loop
took time growing with the square of its length: one test file took 107 seconds and now takes
1.6.

**A counting loop that starts at a variable is faster.**  `for i in lo..hi` where `lo` is a
parameter, a local or an expression used to check on every trip whether it was the first one.
It no longer does, on both backends: a tight loop of that shape runs about a third faster
natively and a tenth faster interpreted, and every value it yields is the same as before.

**A program that creates and frees many collections is much faster, and its cost now grows with
its input instead of with the square of it.**  Reusing a freed store charged the new occupant for
the LARGEST collection that slot had ever held, however small the new one is — so a program that
churns collections against a small working set paid a cost that grew quadratically.  A planet
generator that creates three million collections while holding 57 at a time now runs its medium
size **twice as fast** and the next size up **nearly four times as fast**, and its cost curve,
which had been bending upward at every size, is close to a straight line again.  Nothing about
what your program computes changes — only what it costs.  Reading an element out of a vector in a
hot loop also got a little cheaper, for a related reason: the rare out-of-range path was sitting
in the same body as the common one and was keeping it from being inlined.

**Building a value and handing it back no longer costs a temporary.**  Writing a function that
builds a record and returns it, and letting the caller put that record in a field or a
collection, is the natural way to write loft — and it used to be the most expensive.  Each such
call created a hidden collection to answer through, the caller copied the answer out of it, the
field copied it again, and every record was filled with its defaults field by field on the way.
The compiler now builds those values where they will finally live: a function's hidden result
space is created only on the path that actually uses it and is reused between calls, a value
returned by a call is taken over instead of copied, a record written into an element or into a
nested field is written straight into that slot, a list with exactly one destination is built
inside it, and a returned record's collection can point at the place its value already lives.
Measured on a drawing library's scene parser — real code, not one line of it changed — one parse
now creates 13 collections where it created 31, runs **more than twice as fast**, and sits
within 3.1× of the same parser written by hand in Rust, where it was 7.6× before.  Nothing about
what you write, or about what your program computes, changes.

**Image resampling — and every loop shaped like it — is three to four times as fast.**  The inner loop
of a resample multiplies and adds thousands of numbers per pixel, and loft checks every one of
those operations for overflow so that a fault becomes a null rather than a wrong number.  The
compiler now proves, once before such a loop starts, that none of its operations *can* overflow
— it knows how large the numbers in the vectors are and how many steps the loop takes — and
runs the loop with plain arithmetic when the proof holds, falling back to the checked loop when
it does not.  Where the proof also shows every element index stays inside its vector, the loop
reads its elements directly as well — no bounds test, no absent check — which is the shape the
processor can run several elements at a time.  Nothing your program computes changes; a loop that
could overflow, or read past an end, still gets its null or its 0.  Drawing a 64×64 scene through
the library's 3× supersample went from 6.1× to 1.75× the time of the same code written in Rust.

**Filling a list and appending it to itself are block copies.**

- **Filling a list with one value is a block copy, wherever you write it.**  `[0; n]`, and the
  `[for _ in 0..n { 0 }]` that means the same thing, used to be filled one element at a time — a
  copy and a bookkeeping walk each — and inside a record literal (`Layer { plane: [for _ in 0..n
  { 2.0 }] }`) the comprehension was a loop pushing element by element.  Both now fill in a
  handful of block copies that double.  A brush stroke on a curved path went from 4.2× to 2.2× the
  time of the same code written in Rust.
- **Appending a list to itself is a single copy, and it no longer breaks on text.**  `v += v` —
  the step a fast constant fill repeats — copied its elements one byte at a time through a
  temporary, and for a list of texts (or of records holding text) it could read memory the
  growth had just moved away from and stop with *the reference is corrupt*.  It is one block copy
  now, on both backends, and the text case is right.

**A value you took out of something keeps its value when that something changes.**

- **A value chosen by an `if` keeps what it was given.**  `x = if k > 0 { h.inner } else
  { mk(0) }` used to start reading the NEW `h` as soon as `h` was replaced — on both backends
  when `x` was fresh, and on the compiled one even when it was not.  It now keeps the value it
  was handed, like every other binding.
- **A view taken inside an `if` or `match` arm is copied when its container is replaced in the
  same arm.**  `got = match sh { Holder{inner} => { sh = Empty{…}; inner.a }, … }` read the new
  subject's bytes; the same two lines written outside a branch have been copied and reported for
  a month.  A plain struct view in that position was wrong on both backends, not just one.
- **A view of an enum's payload is copied when its subject is replaced, and the compiler says
  so.**  `x = sh.inner` followed by `sh = Empty{…}` used to read the NEW subject's bytes through
  the old view — `x.a` answered `0` where the payload said `1` — while the same code written
  against a plain struct has copied and warned for a month.  Both now behave the same way and
  both tell you.  The same blindness was making the compiler warn that a write through such a
  view was "lost" when it was not, which gated library builds; that is gone too.
- **Replacing an enum inside a struct while you are still reading its payload now warns.**
  `match w.st { Holder{inner} => { w.st = Empty{z: 0}; inner.a }, … }` reads `Empty`'s field
  through `inner`, because writing into a place does not move what points at it — that is what
  the language documents, and both backends agree. What was missing is that nothing said so, at
  the one spelling the equivalent warning deliberately skips: a per-arm binding was taken to be
  proof that the variant could not change underneath it. It can. The value is unchanged; you are
  told, and told to copy the payload out first.  (loft#1397)
- **A view into a value that may be absent is copied out when you replace that value.**  `v = o.p;
  o = Other { … }` copies `v` first and tells you it did — writes through `v` stop reaching `o` —
  but only when `o` was declared `Other`.  Declared `Other?` it did neither: no copy, no note, and
  reading `v` afterwards read released memory.
- **A list read out of a chosen branch keeps the value it was given.**  `b = if … {
  d.tiles.proto } else { [] }` followed by a new `d` used to read the NEW `d` when the program
  was interpreted, while the compiled build read the old one — the same program answering two
  different things depending on how you ran it.  Both give the old value now, which is the one
  the branch chose.  Writing through such a list still does not reach the struct it came from:
  copying is what a plain list assignment does, and the branch spelling follows it.  (loft#1399)
- **A value kept from one loop pass to the next is the value from that pass.**  Reading a list
  out of a returned struct in two steps — `t = dv.tiles; prev = t.proto;` — left `prev` reading
  the CURRENT pass's data on the next turn, so a loop comparing consecutive steps answered
  *nothing changed* every time.  Written as one expression (`prev = dv.tiles.proto`) it was
  already right and said so; both spellings now copy, and both say so.  A number read the same
  way, or a whole struct one step down, are unchanged.  (loft#1393, reported by the planet
  generator)
- **A value read out of one field of a record is not disturbed by another field growing.**  The
  copy-on-growth rule now asks WHICH list grew: reading from `w.a` and then appending to `w.a`
  gives you your own copy, while appending to `w.b` leaves your view of `w.a` exactly as it was.
- **A list you read out of a list stays yours when the outer list grows.**  The same fix as for
  a record read, now for a list: `b = w[0]` followed by appends to `w` used to leave `b` empty
  once the outer list outgrew its allocation.  `b` is now your own copy, and you are told so.
- **A value you read out of a list stays yours when the list grows.**  `d = v[0]` followed by
  appends used to read whatever was at the old address once the list outgrew its allocation —
  right for a few appends, garbage for many, with nothing said either way.  Now the value is
  copied for you at the point you bound it, and a note tells you the copy happened and that
  writes through it no longer reach the list.  Taking a `&` reference INTO a list that then
  grows is refused instead of quietly breaking; a `&` to the list itself is unaffected.
- **A list chosen by an `if`, a `match` or a `??` is your own copy.**  Assigning a vector from a
  branch — `x = if c { a } else { b }`, a `match`, `x = s.items ?? fallback` — now copies the chosen
  branch the way `x = a` does, so writing through `x` no longer changes `a`; that holds on the first
  assignment and on a later one, for a nullable `x`, and inside a loop.  Assigning another vector
  to a vector PARAMETER now rebinds the parameter locally instead of overwriting the caller's
  vector in place, as the language reference already promised.

**A `&` link reaches what it names, for every kind of value.**

- **A `&` link now reaches a narrow integer field or element.**  `c = &o.count` where `count`
  is a `u8`, `&v[i]` into a `vector<i8>`, `&o.height` on a `limit(1000, 1100)` field — all of
  these used to be refused as *"not addressable"*.  So the one feature `&` exists for was
  unavailable for exactly the types you declare in order to save space, and the workaround was
  to widen the field to a plain `integer` and give the saving back.  A link now reads and
  writes such a place at its own width, and a `&u8` behaves like any other link — you can
  re-point it and hand it to a `&` parameter:

  ```loft
  fn bump(p: &u8) { p += 3; }      // declared WITH `&`…
  c = &o.count;  c = 9;            // write through the link
  bump(o.count);                   // …and called WITHOUT one
  ```

  Two things keep a narrow link honest, and both are the same rule that a `&τ` is used exactly
  like a `τ`.  Writing `p = p + 3` inside that function is refused, because `p + 3` is an
  `integer` and narrowing it could lose data — use the compound step `p += 3`, or give it a
  fallback.  And a link carries its target's type, so re-pointing a `&u8` at an `i8` is refused
  rather than silently reading the bytes at the wrong width.
- **A `&text` parameter can be handed a text field or element, and the function writes it.**
  `fn shout(t: &text) { t += "!" }` could only ever reach a text *variable*.  Called as
  `shout(o.name)` or `shout(names[2])`, it first copied the text, and the function's write was
  lost with nothing said.  More recently that call was refused.  Now it works: the function writes
  the field in place, and a read of `o.name` inside the function already sees the new value.
  The same is true when you pass it on to another `&text` function, recurse with it, or take a
  `&` link to it inside the function.  A `&` link to a text field (`t = &o.name`) can be passed
  too.

  It works through a **function value** as well (`g = shout; g(o.name)`), which before also lost
  the write in silence. A function value with a `&text` parameter also compiles with `--native`
  now, whatever you pass it; before, it did not build even for a plain text variable.

  One `&` link reaches one kind of text place: a text variable, or a text field or element.
  Binding the same link to both (`t = &name; t = &o.name`) is refused, and that error now carries
  the code `text-link-kind`, so it can be looked up and `--explain` names the fix: a second link
  for the other place.
- **A `&` reference can link a value that may be absent.**  `fn bump(p: &integer?)` and
  `q = &x` where `x: integer?` were refused outright — you had to link the non-null value and
  carry the absence beside it.  Both now work, read and write, on both backends: reading gives
  the source's current value (`p ?? 0` and the rest), writing reaches the source, and writing
  `null` clears it.
- **…and so does a `&` link to a field or a list element.**  `pi = &o.i; pi = S { n: 2 }`
  left `o.i` alone, while `pi.n = 2` through the same link worked — so the link looked
  correct right up to the moment you replaced the whole value.  Both now write the thing the
  link names.
- **A `&` link to a text or a vector now behaves like the `&` you already know.**  Writing a
  `&` variable is supposed to write the thing it links — `a = 3; b = &a; b = 4` leaves `a` at
  4 — and that held for numbers, and for a `&` PARAMETER of any kind.  A `&` to a text or a
  vector LOCAL was quietly different: `pc = &c; pc = "z"` left `c` alone (the `&` was dropped
  and you got a copy), and `pe = &e; pe = [2, 2]` gave `pe` a new list instead of replacing
  `e`'s contents.  Writing the link with the `&` on the type instead of the value
  (`pc: &text = c`) could crash outright.  All of these now do what the plain-language rule
  says, on both backends, and a `&` to a struct no longer leaks the value it replaces.
- **A `&` link to a vector keeps up with its source.**  `q = &v; v = [7, 8, 9]` left `q`
  reading the two elements `v` had when the link was taken, while `v` read three — on both
  backends, with nothing said.  The link now follows the source, as the `&` to a struct, a text
  or a struct field always has.  Writing through either side still reaches the other.
  (loft#1392)

**A value built from what it replaces reads the old value.**

- **`v += [f(v)]` keeps what `f` appended.**  When a function in an appended list grew the
  same vector — `lines += [flush(lines)]`, with `flush` pushing a finished line first — the
  element it pushed was silently lost, because the function was handed a copy of the vector
  instead of the vector itself.  The call now runs against the real vector, and its answer is
  appended after everything it added: `v = [0]; v += [f(v)]` with `f` pushing `100` and
  answering `7` holds `[0, 100, 7]`.  Both backends were wrong the same way.
- **A list built from what it replaces reads the old value, at the last two places it did
  not.**  `xs[0].items = [xs[0].items[1]?, xs[0].items[0]?]` — reversing a list that lives in a
  struct inside a list — answered zeros, and so did the same line inside a closure over the
  list.  Both read what the destination held when the statement began now, as a plain local, a
  field and a parameter already did.  Reading a NEIGHBOURING field, or another element's, is
  untouched: those are different places and are read as they stand.  (loft#1391)
- **A vector literal that reads the vector it replaces reads what that vector held.**  `v =
  [v[1], v[0]]` now reverses `v`, `v += [len(v), len(v)]` appends the length twice, and a struct
  element, a struct field, a parameter or a loop reads the value from before the statement —
  where every one of them used to read the empty (or half-built) result the literal was
  filling, and answer zeros or defaults with nothing said.  Comprehensions were given this
  promise in August; the literal is the same build without the loop and now shares its cure.
  Two destinations still read the result being built — a field reached through an element,
  and a collection a closure captured — and are on the list (loft#1391).

**A nullable struct is one value however you reach it.**

- **A value that may be null is reported wherever it lands in a slot that cannot hold one.**
  `t: (integer, integer) = (v[i], 1)`, `H { f: w[i] }` with a vector field, and `s[at + 1..]`
  after a `find` — a tuple member, a vector field and an index or key — said nothing when the
  value was null, while the same value into an element, an argument or a return already
  warned.  All of them now warn, with the discharge to write (`?? d`, `?`, `match`); a program
  that compiled yesterday still compiles.  The check moved to the one place every such value
  passes, so a position nobody had listed cannot be silent again.
- **A declared local takes a nullable value with a warning, like every other slot.**
  `x: integer = v[i]` used to stop compilation with *cannot change type from integer to
  integer?* — the one slot the compiler refused where a field, an element, an argument or a
  return warned.  It now warns like they do, names the local, and the program runs with the
  null in the slot (a narrow `u8` local still refuses: it has no bit pattern left for null).
  An inferred local written a nullable value widens to `integer?` instead of being refused —
  `a = 2; a = v[i]` — as the reference always said, and the next non-null slot it reaches is
  where the warning lands.  A write-back `&integer` parameter, which used to take the null in
  silence, warns with the rest.
- **A nullable struct read out of a field or an element is one value, whichever way you
  reach it.**  `x = y; x = o.opt` — a local first bound to a nullable parameter and then to a
  nullable field — used to read `y` as if it carried the field's tag byte and free its record
  underneath the caller; `x = o.opt ?? y` was refused with an internal name in the message;
  `x = o.opt; if c { x = null }` was refused; and `d: S = o.opt` read a record of zeroes when the
  field was absent.  A field's or an element's nullable struct is now read as the plain `S?` it
  is the moment it leaves its slot, so every such local, `??` and `?` behaves as it does for a
  plain `S?` value.  One thing to know: such a local views the field's record, so clearing the
  field afterwards is not visible through the local, exactly as with a pointer field.
- **A lookup that finds nothing is `null` everywhere it goes.**  `v[i]` past the end, `h[k]` for
  a key that is not there, and the same read on a `sorted` or an `index`, used to answer a value
  that only some null tests could see: bound to a `S?` local it read as present, passed to a
  `S?` parameter its `!= null` passed and its fields read `null`, returned from a `-> S?`
  function it came back present, and `b = find(v, 9); b.n` read garbage.  Every one of those
  now sees `null`, on both backends.  Two neighbours fixed on the way: a `vector<S?>` element
  read by a variable index (`v[i]` rather than `v[1]`) no longer refuses to compile, and a
  field read or a method call on an absent `vector<S?>` element (`v[i].n`, `v[i].area()`) is
  `null` rather than a record of zeroes.
- **A value kept in a `struct?` behaves the same whether it came from a variable, a call, or a
  branch.**  A few store-sharing corners are gone: a nullable local set from a function that hands
  back one of its arguments now gets its own copy (writing through it no longer changes the
  caller's value); a function returning `struct?` no longer disturbs an argument on the path where
  it answers `null`; and reassigning a record local from an `if`/`match` that yields a value copies
  the chosen branch, as a first assignment already did.  A separate, invisible fix: a program run a
  second time from the same directory (served from loft's on-disk cache) now behaves exactly like
  its first run for these cases.
- **A nullable local that views someone else's record no longer frees it.**  `d: In? =
  q.inner; d = …` on a value with a nullable field of a parameter freed the caller's nested
  record when `d` was reassigned — invisible until a later allocation reused the slot, at
  which point the read returned the wrong value.  A view of a local's field or a vector
  element failed the same way.  A projection is a view and owns nothing, so it is left alone;
  a nullable local that actually mints a record of its own still releases it.
- **A nullable local behaves like its dense twin inside a branch and a loop.**  `y: S? = S {
  n: 3 }` inside a loop body — or a struct-enum literal, or the literal in an `if`/`match`
  arm — was minted in a buffer the loop's next pass reused in place after another record had
  taken it, so the second iteration's literal overwrote that record on both backends and
  nothing said so.  A `S?`, `vector<T>?` or `text?` local first assigned inside one arm of an
  `if` freed a stale word on the other arm (a refused free, or on the second call the free of
  a live record), and one first assigned inside a loop body could not be read after the loop
  (a use-after-free on the interpreter, a rustc error natively) where the same dense local
  could.  And a keyed local bound from a `match` leaked the arm's collection where the
  `if … else if …` spelling did not.  Each now does what the dense or the `if` spelling always
  did.  One shape stays open: a nullable local assigned both a field like `o.opt` and a plain
  `S?` value keeps only the last assignment's representation (loft#1367, being folded into
  the null model's one bind junction; use a separate local per source until then).
- **A value that turns out to be absent no longer costs you memory.**  Assigning a
  may-be-missing value over one a variable already held (`x = maybe`) quietly kept the old
  record alive when `maybe` turned out to be nothing — once per time it happened, on compiled
  programs only.  A long-running loop that reassigned such a variable grew for as long as it
  ran.

**A closure keeps the values it captured.**

- **A closure you return keeps its captured value even if you change that variable afterwards.**
  Writing `s: Thing? = Thing { … }`, building a closure that reads `s`, and then assigning `s`
  something else released the value the closure had taken — so the returned closure read freed
  memory, and the value it should have kept was gone.  It reads what it was built with now, which
  is what changing a variable has always meant: replacing a variable is not the same as changing
  what it points at.  One closure is enough to have hit this; two, with one of them returned, hit
  it as well.  The answer usually looked right, because released memory keeps its contents until
  something else takes it — which is exactly what made it worth finding.
- **A value captured by two closures survives when one of them is returned.**  Both closures took
  the value as theirs, so whichever was left behind released it and the returned closure read
  freed memory.  One of them owns it now — the one that leaves, whichever order you wrote them in.
- **A closure you return keeps the value it captured, when that value may be absent.**  Writing
  `n: Thing? = Thing { … }` and returning a closure that reads `n` handed back a closure whose
  value had already been released — the answer was whatever happened to be in that memory next,
  usually still right, sometimes a huge meaningless number.  The dense spelling `n: Thing` was
  never affected.
- **A local a closure captured, and then assigned again, no longer leaks the value it ends
  up with.**  `s = S{…}; h = |i| { s.a + i }; s = build(h)` kept the store `s` ends up holding,
  and so did the inline form `s = build(|i| { s.a + i })` and the same shapes over a vector —
  one per reassignment, on both backends, with the right answer printed and only the exit
  warning to say so.  The closure record owns the value it captured; the frame owns whatever the
  local is given afterwards, and now frees it.  A capture that is never reassigned is unchanged:
  that value still belongs to the closure.  A stored closure called twice, either spelling
  inside a loop, and a closure capturing a list inside a loop are all clean.  (loft#1388)

**Every method you write for an enum is found.**

- **A method you write for one variant of an enum is found even when its receiver is `Square?`.**
  Writing `fn area(self: Square?)` — the way to say "this works even when the shape is absent" —
  made the method invisible to the dispatcher that routes `shape.area()` to the right variant, so
  that call answered a meaningless number (or `0`) while calling `area()` on a `Square` directly
  answered correctly.  It also warned that the variant had no implementation, with one written
  right above it.  Both are fixed: the `?` says what the implementation tolerates, not which type
  it belongs to.
- **Two methods on one enum both get dispatched now.**  If you wrote `area()` and `describe()` for
  every variant, only one of them could be called through the enum — the other failed with a
  message about a field that has no storage — and if their signatures differed enough, neither
  worked.  Every method now gets its own dispatcher.
- **Two methods on an enum where one builds its text in a branch both work now.**  If one
  variant's implementation returned a plain `"text"` and another built its answer inside an `if`,
  the enum dispatch quietly stopped existing and the call failed with a message about a field that
  has no storage.  And where one implementation genuinely takes a parameter the others do not, you
  are now told that where you wrote it, instead of at the call.

**A value taken out of an enum is its own.**

- **A collection taken out of an enum in a `match` keeps its own copy once the value is replaced.**
  In `match e { Gy { g_data } => { e = two(); g_data += [r]; … } }`, the append went into the NEW
  `e` while `len(g_data)` read the old copy: 1 where 2 is right. And when the field was a keyed
  collection (`sorted`, `hash`, …), the binding kept pointing into storage the old value no longer
  owned: the answer was wrong when interpreted, and a `--native` program stopped with "Store
  access out of bounds". Now the binding is a copy from the moment `e` is replaced, and writes to
  it stay in the copy. Without a replacement, a write still reaches every collection linked to the
  field, as before.
- **A `text` taken out of an enum in a `match` stops writing into it once the value is replaced.**
  In `match e { Ei { v } => { e = Ei { v: "zz" }; v += "x" } }`, the write to `v` still landed in
  the field of the NEW `e`, so `e` read `"abx"` instead of `"zz"`. A struct taken out the same way
  already stopped there. The `text` now does too, and loft prints the same note: `v` was copied
  out of `e` because `e` is reassigned while `v` is in use. That note now names the variable you
  wrote (`v`), where it used to show an internal name.
- **`if x is Variant { field }` reads the same value on both backends.**  A payload bound by
  `is` was copied by the native compiler and shared by the interpreter, so the same program
  could answer differently depending on how it was run — and the native copy was then never
  released.  `match` has bound it correctly for a year; `is` does now too.  Writing through the
  binding still reaches the value it came from.  (loft#1398)

**Replacing a struct or an enum value releases what it replaced.**

- **A struct-enum local declared with its enum no longer leaks when you replace it.**  `e: Sh =
  Circle{r: 1}` followed by `e = if … { circle(2) } else { e }` kept the record it replaced —
  one per pass of a loop, on both backends, with the right answer printed and only the exit
  warning to say so.  Writing the same local from a call, or leaving the annotation off, was
  always clean.  (loft#1389)
- **Replacing a struct "when …" no longer leaks natively, and its `match` spelling compiles.**
  `s = if s.a > 5 { mk(7) } else { s }` released the store it replaced on the interpreter and
  kept it on `--native`, one per pass of a loop; and `s = match s.a { 9 => mk(7), _ => s }` was
  refused by rustc outright.  Both backends now free the same store, and the `match` runs.

**A struct-enum value binds like a struct.**  `c = e` on an enum-with-fields value now gives
`c` its own copy on the interpreter, as it already did on `--native` — at a first bind, a
rebind, from a parameter, through a nullable spelling, from a variant into its enum
(`c: Shape = circle`), and on each arm of an `if` (where both backends had shared it).  A
nullable one no longer leaves its copy behind.  And a field every variant declares is
reachable through a nullable receiver (`e: Shape?; e.n = 9`, `x = e.n`) instead of being
refused as a type change on the write and an unknown field on the read — exactly as `s.v`
on an `s: S?` always was.  Found by walking the bind-copies rule across every position a
struct's bind is measured at; the same walk found that a tuple holding a vector or struct
member is shared, not copied, by a whole-tuple bind or a destructure (loft#1361, open, with
a verified workaround).

**A generic function behaves like the function you would write by hand.**

- **A generic function returns a value of its own, like a plain function does.**  `fn same<T>(x: T)
  -> T { x }` used to hand back the argument itself when `T` was a struct, a vector or a keyed
  collection, so `r = same(v); r[0] = 99` changed `v`, and `fn pair<T>(x: T) -> (T, integer)`
  did the same through the tuple; a plain function written the same way copied.  Every generic
  now returns what its plain twin returns.  Two nullable tuple members were wrong for plain
  functions as well: `(x, 1)` with `x: S?` read back garbage, and `(null, 2)` with a
  `vector<T>?` member read back as an empty vector instead of `null`.
- **A tuple built inside a generic copies what it holds.**  `t = (s, 1)` inside a
  `fn f<T: …>(…)` now behaves the same as the version with the concrete type written in
  place — mutating `s` afterwards no longer shows through `t.0` when `T` is a struct.  The
  generic and the non-generic spelling of the same function had been giving different
  answers, which is the one thing a type variable is supposed never to do.  A `T` bound to a
  vector or a keyed collection is still shared rather than copied (loft#1365).
  **A record set cannot be held two ways at once, and says so.**  Declaring a list of `E` and a
  list of `E?` beside a lookup over the same records used to leave the first list quietly out of
  the group — writes through it reached nothing else. That declaration is now refused, because
  the two lists store their elements differently and one set cannot be read both ways; the error
  names the two fixes. Lists that agree — all plain, or all nullable — are unaffected.
- **A generic function used at two integer widths now works in either order.**  Calling the
  same generic with a `u8` and then a `u16` was rejected — *"cannot implicitly narrow u16 to
  u8"*, pointing at the second call — while writing the two calls the other way round compiled
  fine.  The two widths were being treated as one specialisation. They are now two, and the
  order you write them in no longer matters.
- **A linked list or a tree no longer crashes the compiler when a generic touches it.**
  `struct Node { value: integer, next: reference<Node>? }` passed to any generic function killed
  the process outright — no error message, no output. The compiler was walking the struct's own
  `next` edge round and round while measuring it. It now recognises that a field pointing back
  at its own struct is a link rather than something stored inside it.
- **A generic function works at a self-referential struct.**  Calling `fn id<T>(v: T) -> T?`
  with a `Node` whose `next` is a `reference<Node>?` used to kill the compiler outright — no
  message, just a crash — because sizing a `vector<Node>` element walked into `next` forever.
  It now asks the store for the size, like every other vector does — and a generic that builds
  a `vector<u8>` or `vector<i16>` now writes and reads its elements at their own width, where it
  used to hand back a neighbour's bytes (`200 0` for two bytes `200, 201`).  (loft#1378)
- **You can call a type `T`.**  The standard library's generic functions — `min_of`, `max_of`,
  `sum`, `tree_walk` — each write `<T>` for "whatever type you pass".  If your own program also
  declared `struct T`, the two names met behind the scenes, and a `vector<T>` of *your* `T` was
  quietly handed the internal bookkeeping belonging to the generic one.  Nothing you could see went
  wrong — the values were right — but anything walking that vector record by record was reading it
  against the wrong shape.  The two are now kept apart, so a single-letter type name is an ordinary
  name again.
- **The standard library's generic functions work with the start-up cache on.** With
  `LOFT_STDLIB_CACHE=1` (which the language server always uses), calling a generic function from
  the standard library, such as `tree_walk`, stopped the program with an internal compiler error.
- **A generic function that returns a `text` from a `match` no longer leaks.** Interpreted, it lost
  a few bytes on every call.

**An `if` used as a statement works the same on both backends.**

- **And a branch used as a statement no longer disturbs the variables around it.**  Where one
  arm ends in a value and another does not, the value is discarded — that part was always the
  intent — but the discard used to leave the interpreter's bookkeeping one step out of line, so
  locals near the branch could read back as `null`:

  ```loft
  total = 0;
  if n > 0 { total += 1; } else { 5 }      // the 5 is discarded
  println("{total}");                      // read 0, as it should
  ```

  Both backends now agree here, and a branch whose arm leaves early through `return` compiles on
  `--native` instead of failing to build.
- **Writing an `if` statement the other way round now works.**
  `if k == 1 { println("one") } else { 5 };` compiled, while the mirror
  `if k == 1 { 5 } else { println("one") };` was rejected — the same statement with its arms
  swapped. Both are statements, both throw the value away, and both now compile.
- **An `if` used as a statement no longer trips the native compiler.**  `if c { println("x") }
  else { 5 };` ran fine interpreted and failed to build with `--native`, reporting a Rust type
  error for loft code you wrote.  A statement's value is thrown away — that is what a statement
  is — and both backends now agree.

**A tuple that may be absent has a type you can write.**

- **A tuple read that can miss now fits the type you declare for it.**  Reading `v[i]` from a
  `vector<(integer, text)>` with a variable index can miss, so the value is "a tuple whose members
  are all absent" — which you write as `(integer?, text?)`.  Three things refused that type:
  storing the read in it, returning it from a function declared with it, and reading the members of
  a generic `T?` at a tuple. All three work now. Returning such a read from a function declared
  `-> (integer, text)` works too, and says per member that an absent one becomes null there.
- **A `?` on a tuple type now says why it cannot be one.**  `t: (integer, integer)? = …` reported
  *"Expect token ;"* and left you looking at the semicolon.  A tuple has nowhere to keep "absent" —
  it is just its members' bytes — so the type is refused, and the message now says that and names
  the two things you can do instead: make the MEMBERS nullable (`(integer?, text?)`), or wrap the
  tuple in a `struct`, which can be `?`.
- **Reading a tuple out of a vector at a position that may not exist now behaves like every other
  type.**  `v[i]` where `i` might be past the end gives "a tuple or nothing", and `v[i]?` is how
  you ask for the tuple with its defaults — but it was answering `null` in both members while the
  same program written with a struct answered `0`.  It now gives the members' defaults.  Reading
  `.0` off the undischarged value, or destructuring it, is refused with a message that names the
  discharge instead of complaining about a field name or claiming the value is not a tuple.

**Pattern matching over a vector of maybe-absent elements works.**

- **Pattern matching now works over a vector whose elements may be absent.**  `match v { [Id { x }]
  => x, … }` over a `vector<Tok?>` was refused with an error that pointed at a comma and explained
  nothing, and the shorter spelling `[Id]` was worse: it quietly matched EVERY element — a
  different variant, and an absent one — because the pattern had turned into a plain binding named
  `Id`.  Both spellings now ask the same question the dense `vector<Tok>` asks, and an absent
  element matches no variant, so it simply falls to the next arm.  The same fix covers a nullable
  field inside a pattern (`A { t: Id { x } }`) and a cursor whose source holds absences.
- **An element you bind out of a vector keeps that vector alive.**  `match v { [a, ..] => a }`
  handed back the first element of a `vector<Tok?>` without recording that the value points INTO
  the vector, so the vector's memory was released when the function returned and the caller read
  whatever was stored there next — a wrong value, quietly, on both backends.  The dense
  `vector<Tok>` was right all along; the nullable one now says what it borrows.
- **A slice pattern over the wrong kind of struct now says which field is wrong.**  `match c {
  [Id { x }] => … }` needs a cursor — a struct with a `vector<…>` to read from and an integer
  `pos`.  Given a struct that is neither, loft used to report *"Expect token }"* three times and
  stop.  It now says *"a slice pattern `[ … ]` matches a vector or a cursor; `Cur` is neither — its
  `pos` field is `integer?`, and a cursor's position must be an integer"*, once, and keeps parsing.
  **Adding to a collection you were handed with `&` now works, for every kind of collection.**
  A function that takes `&hash<Row[id]>` — or `&sorted`, `&index`, `&trie`, `&spatial` — and
  writes `c += [Row{…}]` was refused, and the refusal talked about a vector the program never
  mentioned: *"Variable 'c' cannot change type from &hash<Row,[\"id\"]> to vector<Row>"*.  The
  `&`-free spelling of the same function always worked, and so did `&vector<Row>`.  The append
  now lands in the caller's collection, on compiled and interpreted programs alike.  Two of the
  five kinds — `trie` and `spatial` — went further and stopped the compiler outright when passed
  with `&` at all, even for `c[key] = value`, which the other three accepted.

**A collection's lookups stay in step with it.**

- **Replacing, nulling or removing one element of a list keeps its lookups in step.**  A struct
  with a `vector<E>` and a `hash<E[k]>` over the same records is one record set with two routes,
  and `w.es += [e]` has kept `w.by_k` current for a long time.  `w.es[0] = E { k: 11 }`,
  `w.es[0] = null` and `w.es.remove(0)` did not: the lookup went on answering for the old key,
  `len(w.by_k)` counted a record that was gone, and re-adding a removed key counted it twice —
  on both backends, and one struct deeper (`w.rooms[0].items[0] = …`).  Each of those now
  updates every keyed sibling, and `v.remove(i)` answers `true` or `false` as documented.
- **Two lists and a lookup over the same records are all one collection again.**  A struct with
  two plain lists beside a keyed one — `{ a: vector<E>, b: vector<E>, h: hash<E[k]> }` — behaved
  as though the lookup were a hub: adding through it filled both lists, but adding through either
  list reached only the lookup, so each list held part of the data and nothing said so.  All the
  routes now reach all the members, whichever order you declare them in.  Two plain lists with no
  keyed member beside them stay independent, as before.
- **Removing an item from a collection inside an optional record now updates its index.**  A
  struct held inside a `vector<Room?>` has collections of its own; removing an item from one of
  them left the removed item findable through the sibling lookup, so a search still returned
  something that was no longer there.  The same shape one level up, and the same shape without
  the `?`, always worked.

**A narrow integer steps, stores and reads as its type says.**

- **A ranged type you declare yourself answers an out-of-range step the same way `u8` does.**
  `type Small = integer limit(-100, 100) size(1)` holds 201 values inside a byte's 256, and
  those 55 spare codes used to hold one more thing: a null, which an out-of-range `+=` wrote
  and every later read reported.  The same declaration one value wider —
  `limit(-128, 127) size(1)` — answered `0` instead, so whether your program could tell an
  overflow apart depended on arithmetic you never did, and widening a range for an unrelated
  reason turned a detectable overflow into a silent one.  Now every ranged type answers the
  same: a value that does not fit takes the type's **default**, which is zero where the range
  holds it and otherwise the bound nearest zero — `integer limit(1000, 1100)` gives `1000`.
  This holds in a local, a field, an element, a collection's key, a parameter and a return
  alike.  Writing `τ?` is unchanged too: a nullable ranged type has a null and still answers
  it.

  The plain `integer` and `i32` are the deliberate exceptions and still read `null` after an
  overflow.  That is worth keeping straight, because it is not a claim that they are a
  different kind of thing: `i32` gives up exactly one value (`-2147483648`) to keep a code for
  absence, which costs one number in four billion and makes it the only compact integer type
  whose overflow your program can actually notice.  `u32` reserves a code as well — that is why
  `u32 = 4294967295` does not compile — and it is not a null there: a `u32` overflow reads `0`
  like every other ranged type.
- **And a step that can leave its range now says what it falls back to.**  `x: u8 = 250;
  x += 10` used to answer `0` in silence; it now reports *"a step past `0..255` takes this
  type's default, `0`"*.  Writing out the same step (`x = x + 10`) has always been refused, so
  this is the one spelling where the language cannot ask you what an out-of-range result should
  become.  It is advice rather than a warning — the default is what loft promises for a value
  that does not fit — and it goes quiet as soon as you say what you want: `if !x { … }` as the
  very next statement reads whether the step fitted, and `x = (x + 10) ?? 255` names your own
  fallback.
- **An `if` you write is yours, and an `else if` arm is an `else` arm.**  Storing an
  if-expression into a `u8` (or any narrow type) used to treat it as a `??` fallback: the then
  arm could read `null` in a slot that has no null, and the first thing compared in your
  CONDITION was silently range-checked too, so `c: u8 = if k == 1000 { a } else { b }` took the
  else arm.  Both now behave like every other spelling — a value that may not fit is refused at
  compile time with the message `c: u8 = a + b` gets, and your condition is left alone.  And an
  `else if` arm is now held to the first arm's type: `x: integer = if a { 1 } else if b { 2.5 }
  else { 3 }` is refused instead of printing the float's bits, and `else if b { 2 }` behind a
  `1.5` becomes `2.0`.  (loft#1379, loft#1380)
- **A `u32` value above 2147483647 no longer reads back as a negative number.**  Four bytes do not
  say whether they are signed, and loft's storage schema had only the signed reading of them: a
  `u32` field or element was WRITTEN unsigned and read back sign-extended everywhere the schema
  drove the read.  One record answered two different values for one field depending on how you
  asked — `r.a` gave `3000000000` while printing the record gave `-1294967296` — and a `hash`,
  `sorted`, `index` or `spatial` lookup answered `null` for a record its own `for` loop happily
  yielded.  A nullable `u32?` was wrong in both directions: an absent one printed as `-1`, and a
  present `2147483648` disappeared from the record entirely, because that is exactly the bit
  pattern the signed reading reserves for absence.  Every route now reads a `u32` as a `u32`, and
  `i32` is unchanged.
  **Reading from a collection that is empty-because-absent now tells you it can be absent — and
  `if c != null` finally counts as the check.**  A `vector<Thing>?` or a `hash<Thing[k]>?` holding
  `null` has no element to give, so `m[0]` reads as absent.  The compiler used to say so only when
  you indexed with a variable: written `m[0]`, with a number you typed, the same read on the same
  absent collection was silently promised non-null and handed you the absent value anyway.  The
  number you type is a promise about the INDEX, and it was being read as a promise that the
  collection exists.  Both spellings now ask you to handle the absence, on every collection kind.

  Guarding used to be a promise the compiler did not read: `if things != null { things[0] }` was
  reported exactly like the unguarded version, because the check was understood for numbers and
  text but not for structs, vectors or the keyed collections.  It is understood for all of them
  now, so the ordinary way of writing this is quiet again — the guard, `?? default`, `match`, or
  declaring the slot `Thing?`.  Writing still works the way it always has: `c[k] = v` on an absent
  collection creates it and inserts, and needs no check.

  Related: a variable you declared as possibly-absent no longer complains when you assign a
  possibly-absent value back into it after a guard.  It is doing what you declared it to do.

**Appending a record keeps what you put in it.**

- **A record you append keeps the fields you computed from the same collection.**  `s.rows += [Row
  { id: i, prev: last(s.rows) }]` built the new row first and only then worked out its field
  values, so a field value that read — or added to — the very collection being appended to was
  written into a row that had already moved.  The fields are now worked out first, and the row is
  added once they are all known.
- **Two ways a list inside a record you append could come back empty or stale are fixed
  (compiled backend).**  A list the compiler had already decided to build inside the element it
  was going to be appended to came back empty if you gave that list a new value in between
  (`p = []; if c { p = points(n) }; out += [Op { pts: p }]`), and a view you had taken into the
  same collection before that point could read freed memory.  Both are compile-time decisions the
  compiler now declines to take in those shapes; the interpreter was never affected.
- **A function that hands back one of several things it was given, and a reused result buffer,
  both keep their contents.**  A function whose result may be any one of its arguments handed back
  a value the caller then copied wrongly, and a function whose result space is reused between
  calls could leave the previous result's text or lists allocated with nothing to free them.  Both
  are fixed; neither needed a change to the code that calls them.

**A value with a release hook is released exactly once.**

- **A reassigned droppable is released.**  `s = S { h: open(a) }; s = S { h: open(b) }` never
  closed `a`: the hook ran at scope end only, and the first record was rebuilt over or freed
  without it.  It now runs at the reassignment, after the new value is computed, on both
  backends — for a rebind from a literal, a call, to `null`, and inside a loop of a local
  declared outside it.  A field or element overwritten in place is unchanged (the documented
  boundary), and a literal handed into a nested field or an element is released once by its
  container instead of twice.
- **A copied droppable is released once.**  `t = s` on a record whose type defines `OpDrop`
  — or holds a field that does — ran the hook for both records, so a copied file handle was
  closed twice; a copy returned from a function ran it three times, the first two before the
  caller had read what it was handed.  The copy now owns the resource and the source stops
  dropping, the same move a struct field or a collection element already made, on both
  backends.  A copy taken from a parameter leaves the caller as the owner.  Two copies of
  one value are reported by the `double-move` warning, as two containers built from it
  already were.
- **A function that returns one of its locals releases the others.**  A type with an `OpDrop`
  hook (a file, a socket, a transaction) could miss its release, or get it twice, when a function
  returned one local out of several.  Three shapes did this, silently and on both backends:
  - `return a ?? b`, `return if c { a } else { b }` and the `match` form never released the local
    they did not return;
  - a later `return b`, after an earlier `return a`, released `b` twice;
  - reassigning the returned local before the `return` (`a = open(x); a = open(y); return a`)
    never released the first value.

  Each resource is now released exactly once: the returned one by the caller, every other one when
  the function returns.

**A function that returns one of two things now hands back a value of its own.**
`fn pick(p, q, first) -> Node? { if first { p } else { q } }` gave the caller the *second*
argument itself, so writing to the result changed the caller's own variable — while the first
argument was correctly copied. Both are copies now, and so is the plain `-> Node` version,
which had the same problem despite being the documented way around it, and so is the generic
`fn pick<T>(p: T, q: T, …) -> T?`.
which had the same problem despite being the documented way around it.

**loft refuses a standard library that does not match it.**  When the `default/` it loads was
built for a different loft (two checkouts, an old install beside a new build), the run used to
end in a corrupt-reference crash far from the cause.  It now stops before anything runs and
says which operator sits where the binary expects another, and how to rebuild.

**A tuple returned with a list in a `hash` member keeps the list's records.**
`fn f() -> (hash<K[k]>, integer) { v = [K { … }]; return (v, 2); }` compiled, and the caller
read an empty hash. A `sorted` member answered the wrong record for a key, and an `index` kept
only one. Each record is now inserted by its key, as it already was for a struct field.

**A `&(…)` tuple parameter can be used whole.**  `fn f(p: &(integer, integer))` could read
and write `p.0` and `p.1`, but passing `p` on, returning it, copying it (`q = p`) or assigning
it a new tuple (`p = (8, 9)`) stopped the compiler with an internal error.  All four work now,
on both backends and whatever the members are: `p = (p.1, p.0)` swaps the caller's pair, and
`q = p` is a copy, so changing `q` leaves the caller alone.  A tuple with a `text` member could
not be assigned whole either; it can now.

**A comprehension builds the vector its destination declares.**  `v: vector<integer> = [for i
in 0..n { i % 7 }]` was refused ("cannot change type from `vector<integer>` to
`vector<integer(-6, 6)>`"), and the same comprehension in a struct field — `Grid { cells: [for
i in 0..w*h { (i * seed) % 7 }] }` — compiled and answered garbage: the elements were stored at
the one-byte width the remainder's range implies and read back at the field's eight, so a 4×4
grid read `[435735401677195014, …]` and a larger one crashed.  An integer body in a
`vector<float>` field read back the same way.  Now the body converts into the declared element
type, as a literal's elements always have, and a struct literal refuses a vector of another
element width with the same message the assignment gives.

**A struct returned through a function parameter is released once, and never takes what the
function captured.**  With `fn build(f: fn(integer) -> S, …)`, a loop calling
`height(f(i))` kept every result until `build` returned, so 70 000 calls ran out of stores and
stopped the program.  Each result is now released as soon as it has been used.  Binding it
first (`s = f(i)`) was already released, but if the function you passed sometimes returns
something it captured (`fn(i: integer) -> S { if i > 9 { S { v: 1.0 } } else { cap } }`), that
release freed the captured value, and later reads of it answered garbage without any error.
The result is now a copy in that case, so the captured value is left alone.  A write through the
result (`s.v = 42.0`) no longer changes the captured value either.

**`insert` and `reverse` work on every vector of structs.** Once any `hash`, `sorted` or other
keyed collection over a struct exists anywhere in a program, loft stores vectors of that struct
differently, and `insert` and `reverse` on those vectors corrupted them: `[1,2,3]` with an
element inserted at 1 read back `1,2,0,null`, and reversed read back `null,null,3`. Both now
give the right answer, and an element inserted into a vector that shares its records with a
keyed collection is found there too.

**A test run no longer fails at random when a library is being installed at the same time.**
loft reads each source file twice while compiling it. If another process was still unpacking a
library into the shared package folder, or an editor saved a file, between those two reads, the
compiler saw two different programs and stopped with an internal error (`pass-2-only
definition …`); the next run passed. Each file is now read once per compile.

**A built-in function kept in a variable now runs when you call it.** `g = env_variable;
g("HOME")` answered an empty text when the program was interpreted. It answered the variable
under `--native`. The built-in was never called, and nothing said so. The same happened to any
built-in without a loft body (`store_memory`, `directory`, `now`, …) called through a variable,
a vector of functions or a parameter.

A function that grows the collection a text element lives in, handed that element and the
collection together (`grow(h.names[0], h)`), is now refused at compile time. The same program
crashed.

The same goes for a `&` link to a number or text *inside* a collection:
`c = &v[1]; v += [x]; c = 99` is refused, because the growth may move the element `c` names.
Before, that write was lost, as it already was refused for a link to a record.

**The debugger tells you the truth about those locals.**  A narrow local your program takes
the address of is stored differently from one it does not, and every reader that did not
know — the locals view, `stack_trace()`, a `setValue` edit, a watchpoint — reported a
plausible wrong number rather than failing.  An `i8` holding `-1` displayed as `127`, a
`limit(1000, 1100)` holding `1050` as `50`, and typing `-5` into the debugger resumed the run
with `123`.  All four now decode.  If you ever debugged one of these and distrusted what you
saw, you were right.

**`loft self-update` and `loft install` download over a patched TLS stack.**  A
dependency audit now runs every night, and its first run found that the TLS library
loft downloads with carried a published advisory (RUSTSEC-2026-0285); the fixed version
ships from this release on.  Nothing in a program changes.

**A `for` over a text that a call answers evaluates the call once.**  `for c in line.trim()`
and `for c in "a" + b` used to re-evaluate their source three times per character — a side
effect in the call ran with every one of them, and a text the call builds was built again
and again.  The source is now evaluated once, before the loop, in the statement and in
`[for c in f() { … }]` alike; a text variable or a field is walked as before.

**A record copied from a local whose name an earlier block also used reads right on the
interpreter.**  `r = P {…}` in one loop and, in a later loop, `r = P {…}; c = r` — the second
`r` is a new variable under the old name, and on `--interpret` the copy `c = r` was handed the
original instead of a copy, after which every value read past that loop was garbage and the
program could abort.  `--native` was right throughout.  The copy is a copy now on both
backends.

**A `!` that can never be true is now reported wherever you write it.**  `if !x` asks *is
this absent*, and on a type with no room for an absent value the answer is always no.  That
was reported for a struct field and silently accepted for a local variable or a vector
element of the very same type, so `a: u8 = 250; if !a { … }` was code that could never run,
with nothing said about it.

**A crash in a browser page names the loft functions it was in again.**  A page built with
`--html` printed only wasm function indices under a panic, so a report said where in the
generated code the program stopped and nothing about what the program was doing.  The frame
names had been switched off with the debug tier: a production browser client ships no
live-flip channel on purpose, and the leaner call frames that decision enables were also
carrying the names.  Naming is now its own setting — a page keeps its frame names unless you
ask for a lean build with `--lean`, on every backend.

**Writing past the end of a vector no longer stops the program.**  `items[9] = thing` on a
shorter vector does nothing, which is what it has always meant; on compiled and interpreted
programs alike it had begun ending the run instead.  A negative index still counts from the
end and writes a real element.

**`loft introspect` shows the program as it is parsed.**  When a program had already run
once, the startup cache answered the next `introspect` from its bundle, and the dump then
named every variable `65535` with a `-` where its slot number and span belong — two runs of
the same command on the same file did not print the same thing.  `introspect` now always
parses; ordinary runs keep the cache.

### Smaller things you may notice

- A `&` link to a list that may be absent (`vector<T>?`) writes through, as one to a list
  that may not: `c = &n; c = a` used to point `c` at a copy and leave `n` alone, the annotated
  `c: &vector<T>? = n` read a wrong length (and did not compile with `--native`), and `p = [1,
  2, 3]` through a `&vector<T>?` parameter appended instead of replacing.
- A name you write that starts with `_` is yours.  `fn f(_b: Box) { _b = Box { n: 1 }; }`
  changed the CALLER's record, where `fn f(b: Box)` never does, and `_x = S { a: _x.b }` read
  the record before its old fields were kept — because the compiler took any `_` name for one
  of its own temporaries.  Both now answer what the same code with a plain name answers, on
  both backends.
- A tuple with a heap member is a value: `u = t` copies the member, `(s, 5)` copies a struct
  member in, and `a = t.0` / `(a, b) = t` copy a collection member out of a tuple you own —
  on both backends.  A struct member read out is still a view, as a struct field is; and the
  `lost-write` warning no longer fires on a write through that view.
- `scripts/install.sh` — the `curl | sh` path — installs the whole bundle now: the README,
  the examples and the reference PDF beside `bin/` and `default/`, which is also what
  `loft self-update` installs. It used to copy the runtime only and then hand
  `loft verify-self` the manifest of the full bundle, so every installation it made ended
  in *the installation does not verify*. A test now runs the script against a bundle built
  the way a release builds one.
- `try { … }` is refused by name, saying what loft does instead (an operation that can fail
  answers a value you test with `== null` or `??`), where it used to stop at a bare
  *"Expect token ;"*.
- `v = later(); v[0] = 2.5; v[1]` compiles when `later` is declared further down the file.
  The element store used to be read as a store into `v` itself, and the program was
  refused with *"Indexing a non vector — keyed collections …"*, which named a construct it
  never used.  When the function does not exist, that message used to hide the
  *"Unknown function"* error, and with it the `use` cure the error names.
- Two files that `use` each other answer the same whichever one the package loads first.
  A qualified `errand::Errand` in one of them used to be reported as the undefined type
  `errand`.  A bare `Errand` behind a bare `use errand;` compiled in one order and was
  refused in the other, and is now refused in both, as a bare `use` says.  A missing
  qualified type is named in full: *"Undefined type errand::Nope"*.
- `if w(v[0] ?? Helper { })` with `Helper` not in scope reports the unknown type, not
  *"Expect token )"*.
- A name two plain imports deep (your file uses `render`, which uses `graphics`, which
  uses `mesh3d` for itself) names the library that has it and the `use` that imports it.
  It used to be a bare *"Undefined type Mesh — did you mean 'hash'?"*.
- `loft api <lib>` and `loft doc <lib>` show every field of a struct and every variant of an
  enum, with their comments, and a signature that spans several lines in full — its return
  type was cut off at the first line break.  A constant documented by a comment at the end
  of its line shows that comment.  `loft search` gets the same, library by library, as each
  one is next published.
- `loft search` puts the package that answers first: `load png` finds `imaging`, `format
  date` finds `time`, `overlap` finds `shapes`.  It used to list every package with a
  passing mention alphabetically, matched `date` inside `update`, and read only the first
  word of an unquoted query.  Five functions print per package, best first; when nothing
  has every word, the closest matches are shown and labelled as such.
- An un-imported type names the package that has it, the way an un-imported function already
  did: *"Undefined type Canvas — the `graphics` package provides it"*.  `Rect` used to
  suggest *"did you mean 'text'?"*.
- `x = ;` and `x += ;` are refused with *"Expected a value after `=`"*.  They compiled: the
  first bound null, the second lost the program's later output.  `3 + ;` names the `+` too,
  instead of an internal operator's missing argument.
- The `parser` library reads `while`, `match`, both lambda forms, `if` and blocks as values,
  typed locals, tuples and qualified names, as the compiler does, and it now counts an
  invalid program (`x = ;`, a stray `}`) as invalid.  Its guide page lists what its grammar
  does not cover yet.
- A `loft` binary copied onto the PATH, or installed with `cargo install`, runs without a
  `default/` directory beside it: it uses the standard library built into it.
- A `par` loop's variable ends with the loop, as a `for` loop's does: `for e in v par(…)`
  followed by `for e in v` compiles, and so do two `par` loops over the same name.  A
  destructuring `par` loop, `for (a, b) in v par(r = add(a, b), 2)`, no longer stops the
  compiler with an internal error.
- Inside `par(…)`, a `self` function is also called by its free-function spelling:
  `par(b = get_value(a), 2)`.
- `for i in 0.. { … }` counts up until the body breaks out or returns, as in Rust.  It used to
  read the body as the range's end and fail with *"Cannot break outside a loop"*.

---

## 2026-09

The **say-what-you-do** release. Two threads, and they turned out to be one: every page of
the language reference was read against the compiler that ships, and most of what came back
was not a wrong sentence but a promise nothing was keeping.

**Every text buffer a frame mints is released.**  A handful of shapes answered the right
value on both backends while the interpreter left one text buffer behind per call: a
lambda returning a captured text through `??`, a nullable text local returned, a
generic's early return of a loop variable and a generic forwarding a nested generic, a
`par` loop discarding text elements, a function whose result reads its own return
buffer, a `??` consumed by a number (`len(s.name ?? "")`) or by an `if` whose arm
returns, and a `parallel` arm passing a formatted string.  A loop over any of them grew
without bound.  Each now frees, or hands its text to the caller's buffer, the way the
plain spelling always did.  The release's valgrind sweep is the instrument that saw it,
and it now runs nightly.

**A value chosen by `if`, `match` or `??` now binds like any other value.**
`b = if c { a } else { [0, 0] }` used to alias `a` — a later write to `a` showed through
`b` — and a branch mixing a fresh value with an existing one could leak the fresh one on
every pass of a loop, or copy on one backend and alias on the other.  Every arm now binds
the way a plain `b = a` or `b = f(x)` would, on both backends: a variable copies, a call's
result is owned, a view stays a view.  The same rule reaches `x = f(v) ?? d`, a local
re-bound inside a loop from a closure that may hand its argument back, and a local bound at
two places from two sources.  A closure answering a view of a keyed field is no longer freed
under its caller — a regression this cycle had introduced.

**A function that returns text from an early `return` no longer leaks a buffer per call.**
`if !w { return lo(n) ?? "" }`, `return t[0][0]`, `return s.name` inside a loop or a nested
arm — each answered the right text and quietly left one String behind on the interpreter,
so a loop grew without bound while every value stayed correct.  Every `return` now delivers
through the same caller-owned buffer the function's tail already used.  The same census
found that on the compiled backend a function with a `&text` parameter of your own could
write its returned text INTO that parameter; it no longer can.

**A closure that answers a keyed collection, a `?` value or a tuple now carries the right
borrow fact to its caller.**  The bridge that turns a callee's parameter numbers into the
caller's variables handled four shapes and passed the rest through untranslated, so an `if`
choosing between such a call and a local could read a stale number as one of your
variables.  The bridge now covers every shape; the nightly invariant gate that had been
red on it is green.

**Four returns now do what the rules say.**  A `match` on a boolean that spells out `true`
and `false` no longer warns that its result might be null.  A function returning `vector<T>?`
that answers a field of its argument hands back a copy, so a later write to that field no
longer shows through the result.  A nullable record chosen by an `if`, or reassigned from a
call, is copied on the interpreter as it always was on the compiled backend.  And a lambda
declared `-> vector<T>?` or `-> S?` accepts a non-null tail, as a named function always did.

**`--lib` tells you when it lost.**  A project's own `lib/` is searched before a `--lib`
directory, so an override passed on the command line from inside such a project was
ignored without a word.  It still is — that order may well be right — but loft now says so,
naming the file that answered and the one the flag would have used.

**Tuples with text or collections behave the same from a lambda as from a named function.**
A lambda returning `(vector<T>, text)` used to hand its vector out as a view of the caller's
field; it now returns a copy, as a named function always did.  And an `if` that chooses
between such a function's result and a tuple you wrote inline compiles now, whichever arm is
which.  A nullable record answered by a lambda and chosen by an `if`, or reassigned, is
copied on the interpreter as it was on the compiled backend.

**The reference is now read end to end — 40 chapters of 40.** The Standard Library section
was the last and the worst: its generator read three of the seven `default/*.loft` files, so
the entire JSON and reflection API — `json_parse`, `to_json`, `json_errors`, `reflect_type`,
`stack_trace` — was absent from the published reference while the JSON chapter and the
feature catalogue documented it. Forty-three more entries shipped as a bare signature,
`sin`, `sqrt`, `floor` and `split` among them, because a blank line between a doc comment
and its declaration silently orphaned the doc. All 214 public functions are published now,
every one with its documentation, in four new sections.

Elsewhere the pass found a first-run page telling new users to pretend `.loft` is Rust while
the repository ships a VS Code extension and a language server; a roadmap calling a release
from four months earlier "current"; two comparison pages that told Rust and Python
programmers loft lacks features it has; and, on the pages that DO run their examples, cells
that could not fail — a debugger transcript whose expected output was already in the prompt
above it, and an `--explain` demonstration on a program with no diagnostics.

**The other thread is what a function may do to the values you hand it.** A whole-value
replacement of a parameter — `p = [...]` — is local to the callee; growing or writing
through it reaches the caller. That rule held for one spelling out of six, and several of
the rest answered one thing interpreted and the opposite thing compiled — a divergence the
ownership rules say cannot happen. They agree now: a heap parameter's rebind is local
however it is written, a keyed parameter's too, a `&` write-back reaches every heap kind
rather than the two it was written for, and a rebind written inside a CLOSURE — which could
reach past two frames and silently replace a caller's collection — is refused, because a
capture has no route back to the binding it would have to rebind.

### Writing `null` into a record or a collection now says so, like a number already did

```loft
struct Row { v: integer }
fn find(k: integer) -> Row { if k > 0 { return null; } Row { v: 1 } }
```

> warning: `null` is stored into the return value of the non-null type `Row` — the slot
> holds null; declare it `Row?` to make that explicit

The reference has always said you cannot store a `null` into a plain `integer`, `text` **or
`Row`**, and for the scalars the compiler said so. For a record, a collection or an enum it
said nothing — at a field, a return, a vector element and a call argument alike — so a
function could hand back a value whose type promised it was there, and the null travelled on
with nothing to read. It is the same notice the scalars get, and like theirs it is a warning:
your program still runs, and the fix is the `?` the message names.

### Copying a value no longer depends on whether it can be empty

```loft
a: vector<integer>? = [41, 42];
b = a;          // b is its own vector
a[1] = 99;      // b[1] is still 42
```

Giving one variable the value of another COPIES it — that is what `b = a` has always meant,
and writing to `a` afterwards does not reach `b`. Unless `a` could be `null`: then `b` was
the *same* vector, and every later write to either one showed up in the other. The same for a
record. Keyed collections (`hash`, `sorted`, `index`) were unaffected, which is what made it
hard to see — the rule held everywhere you were likely to check it.

Absence survives the copy too, which is the other half: if `a` is `null`, `b` is `null`, not
an empty vector. Those are different values, and a copy that quietly turned one into the
other would have been its own bug.

If you relied on the old behaviour to share a value, `&` is how you say so — `b = &a` links
the two, and always did.

### A linked list can say its last link is empty

```loft
struct Node { value: integer, next: reference<Node>? }   // now compiles
```

`reference<T>` is loft's shared pointer between records, and until now it could not be
written `reference<T>?`. On a type that points back at itself — a list, a tree, anything with
a terminator — that spelling did not compile at all, so the last link had to be a `null` in a
field whose type said it could not be one. Every linked structure in the language was written
that way because there was nothing else to write.

The `?` had been quietly turning the pointer into a *copy*. `reference<Leaf>?` and `Leaf?`
were laid out identically, so on a type where it did compile, writing the `?` gave you a
private copy of the record instead of a link to it — the same program printed `11` where a
pointer prints `22`, and nothing said the sharing was gone. A `?` on a pointer now means only
what it says: the pointer may be absent. It keeps its own bytes, `&pool[i]` still binds it, and
a write through the record is still seen through the field.

Two smaller things fell out. `&` in a struct literal works wherever the field's type asks for
it, not only when that field is written last — `Trail { link: &pool[0], id: 7 }` was rejected
for the comma. And the null-into-a-record warning above now reaches the linked-list terminator
too, naming `reference<Node>?` — the field's own type, where it used to name `Node?`, which is a
different type and, on a self-referencing struct, not one you can write.

### A `for` loop over your own iterator yields every kind of item

```loft
fn next(self: Reader) -> Line? { ... }    // Line, text, vector<T>, an enum — any type
for line in reader { use(line); }
```

A custom iterator whose `next` answered anything heap-carried — a struct, `text`, a
collection, a struct-enum — aborted the compiler outright, and the `server` package's own
documented `for req in srv` was one of them. Where it did compile, two item types ended the
loop before its first turn and exited cleanly with no output: the loop asked whether the
item was *falsy* rather than whether it was *null*, so a `boolean` iterator stopped on its
first `false`. It asks one question now, for every item type — the same one `x == null`
asks — so a `0`, an `""` and a `false` are ordinary elements and the loop hands them to you.

### A JSON field that is not a boolean answers null

```loft
cfg = json_parse(raw);
on = cfg.field("enabled").as_bool();   // null when it is absent, a number, or "true"
if on ?? false { start(); }
```

`as_bool` is `boolean?` now. It answered `false` for every mismatching kind — an absent
field, a number, the string `"true"` — which cannot be told from a field that really says
`false`. Its three siblings already answered null; a two-state boolean simply had nowhere to
put one until the return type could carry it.

### Two generic functions may both call their type variable `T`

```loft
fn largest<T: Ordered>(a: T, b: T) -> T { if a > b { a } else { b } }
fn total<T: Addable>(a: T, b: T) -> T { a + b }
```

Both compile. A header introduces its own type variable; before, one placeholder stood for
every `T` in the program and the second header's calls were checked against a parameter list
its author never wrote — order-dependently, so which one broke depended on which came first.

### A bound gives exactly the operators it declares

`a - b` under `<T: Numeric>` compiled and computed `-a`, discarding the second operand on
both backends with no diagnostic: `-` is one name at two arities, and the bound's unary
negation answered for the binary spelling. Bound satisfaction compares the whole signature
now, so the binary form is refused and you write the subtraction at a concrete type.

### Piping loft into `head` or `less` no longer aborts

A closed pipe is the normal end of `prog | head`. It used to panic on `EPIPE`, and when
stderr shared the pipe the panic printer failed too and the process aborted with a crash
report naming an interpreter opcode and a stdlib line — a false trail for the most ordinary
shell idiom there is.

### Smaller things you may notice

- A struct or vector yielded from a generator's LOOP body compiles on `--native`, and the
  consumer reads the value as it was at the yield; the statements after the loop run too
  (they were silently dropped).
- `yield from` a record generator inside an `if` no longer reports a wrong free on the
  interpreter.
- A capturing closure in a collection is refused with the struct-field route named, not a
  plan that never landed: a collection takes non-capturing lambdas, a struct field holds a
  capturing one.
- `loft check` prints `ok`, not an absolute path and an internal cache entry.
- `yield from` passes its arguments, and a parameterised sub-generator compiles on
  `--native`.
- An `i32` that overflows reads as `null`, like a plain `integer`; the reference now states
  which widths can and which answer their type's default, and why.
- A format hole holding an escaped quote — `"{shout("a\"b")}"` — no longer ends the
  enclosing item early.
- A `par` worker over nested vectors is handed its own row rather than every second one.
- A walker over a self-referencing record — `cur: Node? = a; while cur != null { cur =
  cur.next }` — no longer leaks the copy it starts from, and copying a value into a variable
  that currently views another record no longer writes into that record on `--native`.
- A value handed back through a nullable return (`-> S?`) that is a view of a local is
  copied before it leaves the function; it used to hand back a record the function had
  already released.
- On Windows, a `log.conf` `[levels]` key ending in `/` raises a file's level as documented,
  and `loft check`'s machine-readable line names the source in the spelling the live host
  compares against.
- Every public type in the distribution now has a description on its API page — a third of
  the structs had none, `Stage`, `Canvas` and `Server` among them, each named in dozens of
  signatures with nothing saying what it was. And the reference pages no longer end a
  function's description with a bookkeeping tag (`Example: @RND-001`, `@PLN110`, `loft#…`):
  those were notes to the maintainers, and a reader could open none of them.
- The reference had been warning you off four things that work. The parser library reads
  index expressions, `??` and format literals; production mode logs and continues on the
  compiled backend too, not only interpreted; a text element of a value tuple parameter can
  be written on `--native`; and a generic's result may be used inline without leaking a
  record. Each was a limitation that had since been fixed, with the warning left behind.
- Appending a payload-less variant of a struct-enum to a vector — `xs += [V.Null]` where
  `V` also has variants with fields — no longer leaks a record per site. Spelled `[Null]`
  it never did; the two spellings were built by two copies of one routine.
- A tuple carrying text can be handed to an `if` binding and the original still read
  afterwards on `--native` — `t = if c { pair } else { (0, "z") }; pair.1` used to refuse
  to compile, because the arm had moved the value.

---

## 2026-08

The **heap-correctness** release. Almost everything here is one theme seen from a
dozen angles: a value that outlived the storage it pointed into, or storage that
outlived the value. Closures that build structs, elements taken out of what a
function just returned, keyed collections that drop entries, captures that changed
meaning with declaration order — all of them read correctly once and wrongly later,
which is the shape that cannot be found by reading the code. They are fixed, and the
detectors that would have caught them earlier are now part of the nightly gate.

Alongside that: a store can give its file back (`store_reclaim`, plus automatic
compaction at load), `reserve(v, n)` for vectors you know the size of, a crash report
that survives being piped somewhere, and a `u32` local and field that finally agree
(the top of the range stays reserved as the null sentinel, by design).

Late in the cycle, three more: **`loft install` no longer lets a package's own manifest
decide where on disk it lands** (a name like `../../escaped` wrote outside `~/.loft/lib`
entirely); an **`i32` local now stays inside `i32`** when `+=` pushes it past the top, the
way `u8` and `i16` already did; and **generics work inside tuples** — a `T?` element, a
defaulted `T? = null` reaching a tuple, and a plain `-> (text?, integer)` return all
compiled to the wrong thing or refused to compile at all, on one backend or both.

### Appending to a keyed field you never constructed works

```loft
struct N { h: hash<E[k]>? }

n = N { };          // the field is absent, not empty
n.h += rows;        // crashed the program
```

An absent collection field and an empty one are the same thing to an append — there are no
records either way, and the append builds the collection. The vector side had always read it
that way; the keyed side followed the "no collection here" marker as if it were a record, and
the first lookup took the program down. `hash`, `sorted` and `index` all did it, on both
backends. Constructing the field empty (`N { h: [] }`) was the workaround and is no longer
needed.

### `x ?? d += e` now says what is wrong with it

`?` and `??` build the same thing internally and mean different things on the left of an
assignment. `x?` names one place and says what to read when it is null; `x ?? d` names two
values and no place at all, so there is nothing to write through — on the null path it hands
back a fresh default that the write lands in and nothing can read back.

Only the first was handled. The second reached the machinery below it and each type answered
its own way, none of them right:

```loft
g.data ?? [] += [Ec { k: 7 }];   // the field appended to ITSELF — one record became four,
                                 // and the keyed sibling of its group never saw the record
b.d ?? [] += [Ec { k: 9 }];      // null field: the write simply disappeared
b.n ?? 0 += 1;                   // "Not implemented operation + for type integer"
b.t ?? "" += "cd";               // internal compiler error
```

All four are now one message that names the two spellings that do work — `x += …`, or
`x? += …` when the read needs discharging.

### `const` holds through a `?` inside the place

A `const` parameter could be modified after all, if the write went through a nullable field on
the way:

```loft
fn touch(h: const Holder) {
  h.inner?.x = 99;           // compiled, ran, and the CALLER saw 99
  h.inner.x  = 99;           // refused correctly — the same write, dense
}
```

The promise `const` makes is about the write's root, and a `?` does not change which binding a
write reaches — it changes what a read answers. The same gap made an ordinary write
unreachable from the other side: `a.i?.nm = "cd"` on a `text` member reported that *a
file-scope `NAME: text = …` is a CONSTANT*, about code nobody had written, while the `integer`
member beside it wrote through fine. Both are one missing case, on both backends.
### A `?` on a value no longer buys it past a rule the plain value obeys

Appending one element to a vector needs brackets — `v += [x]`, not `v += x` — because
`vector<vector<T>> += vector<T>` would otherwise be both "push one element" and "concatenate".
That rule applies to every element type. It was not applied to a nullable one:

```loft
struct D { c: vector<integer> }

i: integer = 9
d.c += i          // error: vector `+= elem` is ambiguous; use `+= [elem]`
n: integer? = 9
d.c += n          // …accepted
```

So the `?` spelling of a statement was *more* permissive than the plain one, which is backwards
for a marker whose whole job is to make you handle a value more carefully. Both now ask for the
brackets, and `d.c += [n]` does what you meant.

Nullability and bracketing stay two separate questions about the same line, and both still reach
you: the brackets are this message, and *"a nullable `integer?` is stored into … the non-null
type"* is the other.

### Every `+=` on a collection now either appends or says why not

`c += v` had a list of routes and no `else`, so a source matching none of them went one of two
ways, both quiet.

A **vector** had a catch-all — a route that writes the value as one element without ever
comparing its type — so an unrelated source was written raw:

```loft
struct D { c: vector<integer> }

d = D { c: [] }
f: float = 2.5
d.c += f          // len 1, and the element reads 4612811918334230528
```

That is the IEEE-754 bit pattern of `2.5` read back as an integer. A `boolean` stored `8705`, a
`text` took the process down inside the allocator, and appending a struct — or an integer to a
`vector<text>` — ended in a segfault. `--native` refused to compile any of them, so the two
backends disagreed about the same program.

A **keyed** collection had no catch-all, so the same source reached nothing at all and the
append simply vanished with `len` reading 0.

Both now report:

```
error: cannot append `float` to `vector<integer>` — a `+=` source must be one `integer`
       element written `[…]`, or a `vector<integer>` of them
```

### Appending a record to a keyed field no longer needs a literal

The same list of routes was incomplete in the other direction: a source the collection *can*
hold sometimes reached no route either, and was dropped in silence.

```loft
struct E { k: integer, n: integer }
struct D { h: hash<E[k]> }

d = D { h: [] }
e = E { k: 2, n: 8 }
d.h += e          // used to add nothing; len read 0
```

A keyed field took `d.h += E { k: 2, n: 8 }` and `d.h += [e]`, and a keyed *local* took the bare
`h += e` — three spellings of one question, and only one of them was wrong. All five keyed kinds
were affected.

**If you wrote that statement, check what it was doing for you.** Two collections over the same
element type are a linked *group* — two routes to a single record set — so appending to one
already puts the record in the other:

```loft
struct Counter { ordered: vector<Word>, by_text: hash<Word[text]> }

c.ordered += [w]      // this alone puts the record in BOTH; `c.by_text["apple"]` finds it
c.by_text += w        // a no-op before this release; now a SECOND append
```

Code that filled both members was relying on the second statement doing nothing, and it now adds
every record twice. The vector member is the only one that shows it — a hash keeps one entry per
key either way — so a test that checks the lookup will not notice while the vector's length has
doubled. The fix is to delete the redundant append; `examples/collections.loft` was written this
way and is corrected in this release. Two more of the same shape are fixed with it: appending a variant to a vector over
its enum (`b.items += Named { … }`) grew the vector by three instead of one and now asks for the
usual brackets, and appending a whole keyed collection to another of the same type wrote nothing
and now says so.

### `x? += …` accumulates from the type's zero

`?` on the left of an assignment says *which value to read when this place is null*; the write
still lands in the place. That is the accumulate-from-nothing idiom:

```loft
hits: integer? = null;
hits? += 1;                  // 1     — the `?` read the zero
misses: integer? = null;
misses += 1;                 // null  — no `?`, so the null propagates through `+`
```

It did not work. On a vector field the appended record was built into the destination and the
destination was then appended to itself, so a one-element field grew to four; on a null place
the write disappeared and the field stayed null; a keyed sibling of the vector was never
re-indexed; a `text` place crashed the compiler; and a scalar place was refused with a message
about the operator. All of it silent, and identical on both backends.

For a **collection** the `?` was always redundant — `b.d += [r]` on a null field already builds
the empty collection first — and that spelling was correct throughout. `(a ?? d) += e` stays
refused: it names two values and no place.

### A nullable inside a collection literal says so too

```loft
n: integer? = null;
v: vector<integer> = [n];    // was: silent — and `v[0]` read back null
```

Now it warns, the way `x: integer = n` and `d.c += n` already did. The gap mattered because it
was the cure the language names: `d.c += n` is refused with *"use `+= [n]`"*, and `+= [n]` was
the spelling nothing checked — so following our own advice took you from warned to silent. The
same check now covers a field assignment (`d.c = [n]`), a constructor field (`D { c: [n] }`) and
nested literals.

It is a warning and never an error, including for narrow element types like `u8` where a null
does not really fit: the store already compiled and ran, and refusing it now would break code
that works today. Write `[n?]` or `[n ?? 0]` to say what you mean.

### `c += null` now compiles with `--native`

Appending a bare `null` to a collection worked in the interpreter and had never compiled
natively — `rustc` rejected the generated code for `integer`, `float`, `single`, `character`,
narrow-int and struct element types. A published package (`arguments`) relied on it, so it built
on one backend only. Both backends now agree at every element type.

### Appending a nullable value to a collection says so, instead of crashing

```loft
struct D { c: vector<integer> }
s: vector<integer>? = [1, 2];
d.c += s;                    // was: interpreter panic; `--native` would not compile
```

Now it warns — *"a nullable `vector<integer>?` is stored into … the non-null type
`vector<integer>`"* — and appends, which is what the same value does when you write
`d.c = s`. A keyed field took the value silently before and now warns too. The warning names
the two cures it always had: `d.c += s?` or `d.c += s ?? []`. Appending a value that really is
null appends nothing.

### Appending to a nullable collection works

```loft
struct Bag { rows: vector<Row>?, by_id: hash<Row[id]>? }
b.rows += more;              // was: "No matching operator 'Add' on 'vector<Row>?'"
b.by_id += more;             // was: added nothing at all, and said nothing
```

A `vector<τ>?` or `hash<τ[k]>?` field takes the same append its dense twin does. The two
halves failed differently and both are fixed: the vector was refused outright, and the keyed
one was **silent** — the records vanished and `len` read 0 with no diagnostic anywhere. Only
a *non-literal* source was affected, so `b.rows += [r]` was correct all along, which is what
made the silent half easy to miss. Appending to a field that is actually absent builds the
empty collection first, as it always did for a dense one.

### Appending to a nullable text field works

```loft
struct Row { note: text? }
r.note += "cd";              // was: internal compiler error
```

One append to a `text?` struct field took the compiler down, on both backends. The dense
`text` field beside it and the `text?` local were always fine. Appending to a field that is
*actually* null still leaves it null — `+=` propagates — and `--native` now agrees with the
interpreter about that, which it did not while the crash was hiding the shape.

### A vector rebuilt from itself keeps its contents

The ordinary "drop the last element" idiom quietly produced an **empty** vector:

```loft
st: vector<integer> = [1, 2, 3, 4, 5];
st = [for q in 0..(st.len() - 1) { st[q] ?? 0 }];   // was []; now [1,2,3,4]
```

A comprehension builds a fresh vector and hands it over, so everything inside it — the
source, the range bound, the `if` guard, the body — should read what the variable held
when the line started.  It was reading the empty result being built instead.

The source did not even have to be the vector being assigned.  This kept the right
length and got every value wrong, which is the version that survives a test suite:

```loft
a = [7, 8, 9];
b = [1, 2, 3];
a = [for x in b { x + (a[0] ?? 0) }];   // was [1,3,4]; now [8,9,10]
```

It was found in a breadth-first search whose worklist used the pop idiom: the search
stopped after one expansion, so sets that really were connected were reported as
disconnected, and nothing anywhere threw.  A worklist holding a single item gives the
same answer either way, which is why small cases looked fine.

The same defect had two more faces, and both are fixed with it.  Assigned to a struct
**field** it reads, the comprehension emptied the field the same way.  Appended with
**`+=`** to a vector whose length it measured, it never finished at all — the loop's own
appends grew the length it was testing, so the program hung (and `--native` overflowed),
climbing in memory the whole time:

```loft
s.v = [for i in 0..s.v.len() { s.v[i] ?? 0 }];   // was []; now the elements
a  += [for i in 0..a.len()   { a[i]  ?? 0 }];    // hung; now appends a copy
```

`.map` and `.filter` onto their own receiver were correct all along, on all three —
`s.v = s.v.map(…)` and `a += a.map(…)` both did the right thing.  That is what the
comprehension now does too, so the two spellings of one operation finally agree.  The
temporary (`t = [for …]; a = t;`) was the workaround and still works.
### A width or an alignment now works on every kind of value

`"{name:>10}"` has always padded text and numbers.  On a **character**, a **vector**, a
**struct** or an enum that carries fields, the width was thrown away without a word:

```
c = 'x';
println("[{c:>5}]");     // printed [x]      — now prints [    x]

v = [1, 2];
println("[{v:>12}]");    // printed [[1,2]]  — now prints [       [1,2]]
```

The value was rendered correctly and then simply not padded, so a column of output that
looked aligned in a small test drifted as soon as the values differed in length.  A spec
now applies to whatever the value renders as, for every type.

Two details worth knowing.  Flags that choose *how* a value renders — `#`, and `:j` for
JSON — are unchanged, and combine with a width as you would expect.  And a **null
character renders as nothing**, so `"{c:>3}"` on one gives three spaces: a width pads
whatever the value rendered as, and nothing is still something to pad.

If you had worked around this by rendering to a text first (`t = "{v}"; "{t:>12}"`), that
still does exactly the same thing — you can keep it or drop it.

### A slice with a calculation in it can be wrapped in brackets

`(s[i + 1..])` was refused, with a message naming `OpAddInt` — an internal name — at a
caret pointing past the slice:

```
error: missing argument for parameter 'v2' of `OpAddInt`
```

Nothing in that said *slice*, *index*, or *brackets*, so it read as a problem with
whatever came after.  The same slice without the round brackets always worked, and so did
`(s[i..])` and `(s[2..])` — it needed brackets, a slice, and a **number** written right
before the `..` all at once, which is why it could sit in a file for a while looking like
a puzzle.

It compiles now.  If you hoisted the slice into its own variable to get around it, that is
still perfectly good code.

### A failed `assert` names the line it is on

If a function above it took a `const` (or a `&`) parameter it never modifies, every
message after that function pointed at the wrong line — always by the same amount, so
nothing looked odd:

```
error: assertion failed: repeat call, two params
  --> game.loft:177:1
177 |   assert(inner == 13, "by-value: callee sees its own writes");
```

The message belongs to line 184; line 177 is a different assertion, which is what made
the report so convincing.  The caret of a warning, the file and line in a runtime error,
and the line a failed `assert` prints all come from the same place, so all three moved
together.  They are right now, and a test file whose nineteen assertions had all been
reporting seven lines early reads correctly again.

### A function that picks between a fresh value and a local no longer piles up records

This shape is everywhere, and it was leaking one record on every call:

```loft
fn pick(c: boolean) -> Wind {
  w = prevailing(…);
  if c { Wind { … } } else { w }     // `w` on the arm that is NOT taken
}
```

The answer was always right, so nothing looked wrong — until the calls added up.  A
climate model calling it once per tile per season retained about 16,000 records per
planet, and a program holding four planets at once died with *"store table exhausted"*.
Now the record that loses the branch is released, and the count stays flat however
many times you call it.

Two neighbours of the same shape were answering **wrongly**, quietly, and are fixed with
it: a choice between *two* locals gave you a blank record instead of the first one
(`if c { u } else { w }` handed back an empty `u`), and writing the choice down before
returning it (`r = if c { … } else { w }; r`) blanked the fresh side the same way.  Both
gave the same wrong answer whether you ran interpreted or native, which is why they had
gone unnoticed.

If you had worked around any of this by making both arms build a fresh value, that code
is still correct — you can now simply return the local.

### A browser page can bring its own assets

A `--html` page has no disk, so a program that reads a pack could only get it over the
network — and that costs a gallery page the one thing it is for: being a single file you
can open.  Now the page carries what it reads:

```toml
[[embed]]
path = "assets/game.pack"
```

`loft --html` puts the file in the page, under the name the program reads it by.  The
same line of loft works either way:

```loft
ok = store_load(q, "assets/game.pack")   // from disk, and from inside the page
```

Add `source = "build/game.pack"` when the file is generated somewhere else — `path`
stays what the program passes.  Both are read from beside the **program**, the same
place loft looks when the program itself opens the file, so the two really are the same
file.  A library can declare its own files, and a consumer's page brings them along.

This is for what a page needs before its first fetch, and for a page that has to be one
self-contained file.  Bigger asset sets are still better served over HTTP, where only
the bytes a lookup touches cross the wire — and the page grows by about a third more
than the file, so the size `--html` reports is worth a look.

If a declared file is not there, or is named in a way the program could never ask for
(an absolute path, or `./assets/x` where the program says `assets/x`), the build stops
and says which — before it spends a minute compiling a page that would have drawn
nothing.

### A browser game can bring its own font

A game that draws text in the browser used to get whatever family the browser guessed
from the file name, and there was no way to say otherwise without hand-writing CSS.  Now
the font is a line in `loft.toml`:

```toml
[[font]]
family = "PressStart2P"
native = "fonts/PressStart2P.ttf"     # the file every other target uses
url    = "fonts/PressStart2P.woff2"   # what the page fetches
```

`--html` puts the `@font-face` in the page (or a `<link>`, if you name a provider's
stylesheet instead), and waits for the font to arrive before your program starts — a
webfont that turns up after the first frame is drawn is a fallback nobody was told about.
Declare only `family` and the page brings nothing: that is the case where the browser
already has the font.

The name has to match the path your program passes to `gl_load_font`, and the build now
**says so** instead of quietly drawing in the wrong face.  A font that still cannot be
found reports itself once in the browser console rather than silently substituting.

### A range-read no longer refuses a collection because one field is an enum

Reading one key out of a big store over HTTP range copies that record's fields into
your own store, and the check for *"can this field be moved?"* knew about structs and
about struct-enum variants but not about a plain `enum`. So a single `kind:` field made
the whole collection unreadable a key at a time — and the refusal blamed a
`vector<text>`, which the type did not have, sending you looking for the wrong thing.

An enum's value is a tag byte stored in the record, so there was never anything to
relocate. It reads now, variant and payload alike.

The refusal message also **names the field** it is actually about, rather than always
naming the same two types. A refusal you cannot act on is barely better than a silent
one.

### `store_load` cannot hang any more

Loading a store image compacts it, and compaction rebuilt the image into a fresh
store whose root block was recorded one word shorter than it actually owned. That
stray word became a block owning nothing, and the allocator walks a block chain by
stepping over each block's own size — so it stepped over nothing, for ever. The
symptom was a `store_load` that never came back: no error, no output, no bound of
its own, on a call the program had only asked to READ a file.

It needed a container of several keyed collections — an asset pack's shape — holding
values big enough for a later allocation to reach the linear scan, which is why it
had not been seen before.

Two things changed. The rebuild now records the block at the size it was actually
given, and the allocator's walk can no longer fail to advance: a malformed chain
says so on stderr and the store grows past it, so the worst case is a few leaked
words with a message rather than a program that stops responding.

### ⚠ Asking `git` a question outside a repository now FAILS instead of answering nothing

**This changes behaviour**, so it belongs here rather than being discovered: if you called
`lib/git` from a directory that is not a git repository, every query used to answer *empty* —
no commits, no changed files, no diff. It now halts with

```
git: not a git repository: /path/you/asked/about
```

The old answer was indistinguishable from a real one. "This repository has no commits" and
"this is not a repository" arrived as the same empty vector, so a program that branched on
*"nothing changed, nothing to do"* looked correct while asking a question that could not be
answered at all. That is the failure the language calls **silent-wrong**, and it is the one
kind of bug a green test run cannot see.

**If you relied on the old behaviour**, check for a repository before asking, rather than
reading an empty answer as one.

⚠ An *empty repository* is unchanged and still answers empty — that is a real answer to a
real question. Only "cannot be asked at all" became a fault.

Why now: adding a fault is a **one-way door**. loft's compatibility promise lets the error
surface only ever *shrink* after the contract freeze, so a place where loft is too permissive
— silently accepting something dubious, or handing back a plausible-wrong value where it
should refuse — is a last chance to add the error. Afterwards it could only be loosened, never
tightened. See [COMPATIBILITY.md § The error surface is one-directional](doc/claude/COMPATIBILITY.md).

### A failed `assert` reads the same way whichever backend ran it

```
$ loft p.loft            # the default backend, before
thread '<unnamed>' (2466378) panicked at /tmp/loft_native_2466316.rs:966:18:
p.loft:1 plain assert
```

That names a Rust file in the temporary directory that loft generated and you have never
seen. The same program under `--interpret` named *your* source. Now both print the loft
diagnostic — and both print the functions the fault happened inside, which neither did
before:

```
error: assertion failed: n was 9
  --> game.loft:12:1
  |
12|     assert(n < 5, "n was {n}");
  | ^
  in fn inner() ← called from
        fn middle()
        fn main()
```

Inside a `par` worker the frames are the worker's own, and the halt is reported once
however many workers hit it at the same moment.

### A `par` worker no longer ignores what you wrote as its first argument

The first argument of a `par` worker is the loop element — the loop hands each element to
the worker itself. Writing anything else there used to be accepted and quietly replaced:

```loft
for a in rows par(b = takes_int(a.n), 2) { println("b={b}"); }
```

That ran `takes_int(a)` — the whole record, reinterpreted as an `integer` — so a
`Sq { tag, n }` element answered `tag * 100` and never read `n`. Move `n` to the front of
the struct and the same program answered differently. `f(5)` and `f(other)` were replaced
the same way.

All of these are now compile errors that say what to write instead, including a worker
whose first parameter cannot take the element at all — the check the ordinary
`b = takes_int(a)` has always made. The documented form is unchanged: pass the element
first, read what you need inside the worker, and pass extra context after it.

### Runaway recursion stops at the same place on both backends

A program that recurses without end is stopped at 10 000 stack frames. Which frame that
is no longer depends on which backend ran it: the default backend allowed one call fewer
than `--interpret`, so a program that recursed almost that deep could print its answer
under one and die under the other.

The report reads the same way now too — the loft diagnostic, naming the function that was
running when the stack filled up:

```
error: call stack overflow — exceeded 10000 stack frames
  --> game.loft:3:1
  |
3 | fn walk(room: Room) -> integer {
  | ^
  in fn walk() ← called from
        fn walk()
        … (9995 more frames)
```

The default backend used to print its own shorter line with no source position, no caret
and a different frame layout.

### Less memory for a variable reassigned in several branches

```loft
fn classify(k: integer) -> integer {
  total = 0;
  z = [k, k];
  if k == 0 { z = [1, k]; total += z[0]; }
  else if k == 1 { z = [3, k]; total += z[0]; }
  else { z = [k, k]; total += z[1]; }
  total
}
```

Each branch built its own storage, and all of it stayed alive until the function returned —
even though only one branch ever runs. The cost grew with the number of branches you wrote,
not with the work done: sixteen branches held twenty stores for one taken arm. Now each
branch releases its own, and the count stays flat however many you add.

Nothing about your program changes except how much memory it holds while running. A
variable still read *after* the branches keeps the old behaviour, deliberately — releasing
early there would hand back the wrong value on the branch that did not run.

### An enum may be called `T`

```loft
fn main() { d = T.N; print("{match d { N => 1, S => 2 }}\n"); }
enum T { N, S }
```

This reported `Expect token ;`, pointing at a semicolon whose syntax is fine. `T` is the
name the standard library uses for a generic type parameter, and that internal placeholder
was sitting in the same namespace your own types live in — so the name was quietly taken.
It is now invisible outside the library that declares it, which is what it always claimed
to be.

Your own generics are unaffected: `fn pick<T>(a: T, b: T) -> T` still works, in a file that
also declares an `enum T` or in one that does not. Writing both in the SAME file is still
refused, because loft has one namespace for names — `pick a different name` says so.

### Enums and their variants work before they are declared

`loft` files are meant to read in whatever order suits them — that is what the two-pass
parser is for. Enums did not cooperate. All three of these were refused, and all three
work now:

```loft
fn main() {
  p = Priority.High;
  r = match p { High => 10, Low => 20 };   // "cannot change type from void to integer"

  s = Circle { r: 2 };                     // "unknown type 'Circle'"

  d = D.N;                                 // "Unknown variable 'D'"
}
enum Priority { High, Low }
enum Shape { Circle { r: integer }, Square { w: integer } }
enum D { N, S }
```

Each had a different cause and the same shape: the first pass had to guess something the
second pass already knew. `match` gave up and called the result `void`. A variant literal
left a placeholder that the enum declaration never claimed, though a plain `struct` in the
same position always worked. And a one-letter name was assumed to be a mistyped constant,
because the rule that keeps `N` reporting as an unknown *variable* looks for a lowercase
letter in the name — so `enum D` had none, while `enum Dx` was fine.

Naming an enum `T` still does not work, and that one is not about order: `T` is the name
the standard library uses for a generic type parameter. Pick another name.

### Arithmetic on a function declared further down the file

A function may be used above where it is written — that is what the two-pass parser
is for.  But mixing one with a plain number did not work:

```loft
fn run() -> float {
  a = f() - 1;        // was: Variable 'a' cannot change type from integer to float
  a
}
fn f() -> float { 4.5 }
```

The first pass saw `unknown - 1`, decided from the `1` that this was integer
arithmetic, and wrote that down.  The second pass found out `f()` returns a float,
and the assignment was refused.  Moving `f` above `run` fixed it, which is the tell:
declaration order was deciding a type.  Writing the type down yourself did not help
either — `a: float = f() - 1` was refused too, with the message reversed.

Now the type comes from the operand that is really there, whichever side it is on
and whichever operator you use.  A genuine mismatch is still reported, and still
names the real type: `f() < true` says *"No matching operator '<' on 'float' and
'boolean'"*.

### Leaving out an argument that defaults to `null` gives you the type's zero

```loft
fn f(a: integer? = null) -> integer { a? }
f();                  // was 65535 on the interpreter — now 0
```

`float?` was similarly wrong (a denormal), and a `boolean?` parameter of this shape stopped
`--native` compiling the program at all. Passing the argument explicitly, and the same thing
written as a local, were always correct — it was only the omitted-default path.

`character?` had two problems of its own, now fixed with it — see below.

### An omitted `character?` argument, and a `character?` discharge on `--native`

`character`'s null is codepoint 0 — the same `'\0'` its default is. Three places in loft agreed
on that and two did not, so `a == null` on an omitted `character? = null` answered `true` on the
interpreter and `false` on `--native`:

```loft
fn f(a: character? = null) -> boolean { a == null }
f();                  // was false on --native — now true on both
```

Separately, discharging one with `?` would not compile on `--native` at all — in any form,
including inside a comparison:

```loft
fn g(a: character? = null) -> boolean { (a?) == '\0' }
```

Note the one thing that has NOT changed: a `character` holding `'\0'` reads as null, because
that codepoint IS the reserved sentinel. `'\0' as integer` therefore answers `null` rather than
`0`, on both backends — the documented cost of storing the null inside the value.

### A generic `T? = null` parameter you leave out gives you `T`'s zero

The same shape as the first entry, once the type is a type variable:

```loft
pub fn g<T>(v: vector<T>, a: T? = null) -> T { a? }
g([1]);               // was 34359738369 — now 0
g([1.5]);             // was a denormal  — now 0.0
g(["q"]);             // was a crash     — now ""
```

A record `T` now gets its own field defaults, where before it got an empty record of the type
VARIABLE — a value of no type at all, which also leaked.

### Returning a generic's discharged `T?` is safe, and stops growing the heap

```loft
pub fn g<T>(x: T, a: T?) -> T { a? }
g("q", "z");          // was a crash on a poisoned arena, and leaked 8 bytes every call
```

At `T = text` this answered correctly and then handed the caller memory it had already
written off — invisible on an ordinary run, a crash under the arena poison detector. It also
kept the text it returned, once per call, so a loop over it grew without bound.

Both came from the same place: a generic instantiated at a concrete type was compiled by a
different route than the identical function written out by hand. It now takes the same one,
so it returns its text through the caller's buffer like every other text-returning function.
`T = integer` and a struct `T` were never affected.

### A generic function can be a parallel worker

```loft
pub fn idf<T>(x: T) -> T { x }
for e in [1,2,3] par(r = idf(e), 1) { … }   // was "'idf' is not a function"
```

The name resolved everywhere else in the same file; only the `par(...)` position refused
it, because that path looked the function up and never instantiated it. Workers over
integers, floats and booleans all work, and one generic worker can serve several element
types in the same program.

Still out of reach for now, and it says so instead of miscompiling: a generic worker
called from inside a *generic function*.

### A tuple with a nullable element can be a declared local

```loft
c: (text?, integer) = ("c0", 3);   // was refused — now works
d: (text?, integer) = (null, 3);   // and the null element really is null
```

The same tuple type was already accepted as a function's return type, so this only ever
affected the annotated-local spelling. A `null` element now becomes that element's own
null, where before it quietly became the empty text and would not compile at all with
`--native`.

### A `limit(...)` range is stored the way it is declared, and reads back what you wrote

```loft
v: vector<integer limit(10,255)> = [12, 200];
v[0];                       // was 22 — the element read back exactly `lo` too high
"{v}";                      // was a row of huge negative numbers — now [12,200]
```

A range-annotated integer stores in the smallest width that holds its range, and a
collection's element stride is that width — but only the `u8`-style spelling was narrowing
the STORAGE, while both spellings narrowed the READ. So a `vector<integer limit(10,255)>`
kept 8-byte elements that were read one byte at a time, and every element came back `lo`
too high. It disappeared at `lo == 0`, which is why the common spellings looked fine, and a
struct field of the identical type was always correct.

The two spellings are now one layout, pinned by the golden layout test — which could only
see the `u8` spelling before, and that is what let them drift apart.

### A bound too wide to store is refused instead of quietly shrinking

```loft
c: integer limit(0,5000000000) = 4999999995;   // was 0 — now a compile error
```

`limit(0, 5000000000)` accepted the declaration and then could not hold a value inside its
own declared range: the bound was silently truncated to 705032704, and every value above
that became the range's low end. `0` is an ordinary value of the type, and it is also what
a genuine out-of-range write produces, so nothing at the read could tell you which had
happened. Bounds that fit are untouched, and the error names the widest one that does.

### A null in a narrow slot prints as null

```loft
v: vector<u16?> = [300, null];
"{v}";                      // was [300,-2147483648] — now [300,null]
n: vector<i16?> = [-300];
"{n}";                      // was [-301] — a PRESENT value, one too low
```

Reading one element answered `null`; rendering the whole collection printed the slot's raw
sentinel as a plausible number. And a nullable SIGNED narrow slot sacrifices its bottom
value to make room for that sentinel, so its present values printed one too low — as a
field and as an element, on both backends. Both halves came from the same place: the render
re-derived "is this null?" instead of asking, and the schema was registered with a
different offset than the one the reads and writes use.

### Concatenating two vectors that store their elements differently is refused

```loft
u: vector<u8> = [1, 250];
w: vector<integer> = [7, 8];
u + w;                      // was [1,250,7,0] — now a compile error naming the cure
```

A concatenation copies element BYTES, so it cannot re-encode: `u8` and `integer` are both
"integer" to the type checker, and the copy put 8-byte values into 1-byte slots. Same-width
mixes were wrong too — `vector<u8> + vector<i8>` turned `[-5, 5]` into `[123, 133]`, because
the two encodings count from different places. Append element by element instead, which
converts each value; a narrowing step takes the checked cast loft asks for everywhere else.

### A qualified enum variant works as a value

```loft
f = std::Format.NotExists;  // was "Unknown variable 'std'"
```

`std::abs(-5)`, `lib::CONST`, `lib::Struct { … }` and `f: std::Format = NotExists` all
resolved; only the VALUE spelling of a variant did not, and the error named the library
rather than the enum. It bit hardest under `use lib as a;`, where the qualifier is the
whole point.

### A `text?` crosses into a generator, and out of a tuple, on `--native`

```loft
fn h(a: text?) -> iterator<text> { yield "x"; }   // did not compile natively
f: (text?, integer) = (null, 3);
f.0 == null; f.0 ?? "N";                          // did not compile natively
```

Both backends now build both. A nullable text is stored exactly like a text — the absence
is a sentinel in the same bytes — but a dozen places in the native backend asked "is this
text?" without looking through the `?`, so a `text?` was treated as a scalar: a generator's
captured parameter was filled with the wrong Rust type and moved out of itself, and reading
a tuple element CONSUMED it, so a null test followed by a read would not compile. Each
group of sites now shares one answer.

### A range you declare is enforced however you spell it

```loft
l: integer limit(0,255) = 250;  l += 10;   // was 260 — now 0, like the u8 spelling
w.f = 5;  w.f -= 10;            // f: u32     was 4294967291 — now 0, like the local
```

`u8` and `integer limit(0,255)` name the same range, so they now bound a `+=` the same way;
before, only the `u8` spelling did. And a `u32` or `i32` **field** wrapped around where the
local beside it stopped at the edge — the two now agree, and so does a vector element.

Four-byte ranges were the gap in both directions, so `integer limit(0,70000)` was wrong
everywhere and is fixed too. Plain `integer` is unchanged: it declares no range and still
counts past four bytes.

### A generator can be called before it is written, and a generic can return one

```loft
fn main() { for y in count() { … } }      // was a crash — now runs
fn count() -> iterator<integer> { yield 1; yield 2; }

fn each<T>(v: vector<T>) -> iterator<T> { for e in v { yield e; } }
for y in each([1, 2, 3]) { … }            // was a crash; y was unusable — now an integer
```

Three separate things, all reached from one report.

A generator **called above its own declaration** crashed the interpreter. The call site
records where to write the function's address once the body has been compiled, and the
arithmetic that found that spot assumed the instruction was one byte wide. Generator calls
use one of the wide instructions, so the address landed a byte early, on top of the frame
size — which then read as tens of kilobytes, and the interpreter subtracted it from a much
smaller number. Declaration order is not supposed to matter, and now it does not.

A generator **given a list literal** — `each([1, 2, 3])` — did not compile with `--native`.
Neither needed a generic to go wrong.

And a **generic returning `iterator<T>`** never learned what `T` was, so its loop variable
stayed abstract: it could not be added up or put in a message, `--native` refused the
program, and one generic iterating another's generator corrupted the heap. `vector<T>`,
`(T, T)` and `T?` returns already worked; `iterator<T>` now joins them.

Yielding a struct or a vector from inside a generator's loop is still `--native`'s one
remaining gap here, and says so.

### An accessor that sometimes borrows and sometimes builds is safe on `--native`

```loft
fn view_at(self: const Stage, i: integer) -> View {
    if i < 0 or i >= len(self.views) { return View { … }; }   // builds one
    self.views[i] ?? View { … }                                // hands one back
}
```

Written as a METHOD and called in a loop, every read after the first out-of-range one answered
zeros on `--native` — the receiver's records had been freed and the slot reused. Writing the
same body as a plain function was always correct, which is what hid it. Both spellings agree now.

### Leaving out a nullable record argument no longer grows the heap

```loft
fn f(a: P? = null) -> P { a? }
for i in 0..1000 { b = f(); … }     // leaked one record per call
```

Passing the argument, and passing a variable that happens to be null, were both always fine — it
was only the omitted spelling.

### `sum(v)` — the identity is optional now

```loft
sum([10, 20, 12])      // 42   — the element type's own zero starts it
sum([10, 20, 12], 0)   // 42   — unchanged
sum([1.5, 2.5])        // 4.0  — and for float that zero is 0.0
```

This is also what makes `loft fix` able to apply the one rewrite it offers on `sum_of`:
`sum_of(v)` becomes `sum(v)`, and the fix now verifies instead of being rejected for a missing
argument. Every existing `sum(v, init)` call is unchanged.

### A `??` default that calls a function no longer leaks

```loft
m = v[i] ?? mk();     // one leaked record per index MISS, unbounded in a loop
```

A struct **literal** default was always fine, and the compiler's refusal of a struct-valued
constant points you at the function spelling — so the leaking form was the recommended one.
Fixed for both backends; the hit path and the literal default are unchanged.
`character?` still has this problem and is tracked separately.

### `loft fix` can repair a text slice that stops short

`s[i..len(s)]` looks like "to the end" and is not — `len` counts characters while a slice bound
is a byte offset, so it truncates any text with an accented character. loft warned about it;
now `loft fix` can also repair it, by taking the bound off entirely:

```loft
t = s[0..len(s)];     // "héllo" -> "héll"
t = s[0..];           // what loft fix writes -> "héllo"
```

Works for `s.len()` as well as `len(s)`.

### Naming a `both` method where a value goes now tells you what is wrong

Handing a method to `map`, `filter` or a `fn(...)` parameter does not work — a method is not a
function value — and loft says so. It said so only for `self` methods. A `both` one was silent:

```loft
fn tripled(both: P) -> integer { both.n * 3 }
x = tripled;                      // was: bound null, no message at all
apply(tripled, p);                // was: "expected fn(P) -> integer, got null"
```

Both spellings now give the same message, naming the receiver type and the two cures (wrap it
in a lambda, or declare it with a plain first-parameter name).

### `loft verify-self` tells you when it could not check anything

On an install built from source there is no release manifest to compare against. The command
said so — and exited **0**, which is the same answer it gives when everything verified. Anyone
who wired it into a script (`loft verify-self && deploy`) got a green light from a check that
never ran.

It now exits `2` for "could not verify", keeping `0` for verified-and-intact and `1` for
verified-and-wrong.

### Proximity queries on a `spatial` collection cover every direction

`xs[(x,y)..]` and `xs[(x,y)..:n]` are documented as walking **outward** from a point. They
walked *onward* instead — along the collection's internal order — so half the neighbourhood
was unreachable, and what you got depended on where your query happened to sit:

```loft
for m in s[(20, 20)..:3] { … }    // asked for 3, got 1
for m in s[(99, 99)..:3] { … }    // asked for 3, got nothing at all
```

Worse, the nearest thing could be invisible: from `(12, 11)` a mob two steps away was never
returned while one twelve steps away was. Both forms now walk outward, so `..:n` answers `n`
records from any query point and the nearest ones come first. The walk is approximate — it
orders by the collection's space-filling curve, so a very close point can occasionally arrive
a place late; `xs[(x1,y1)..(x2,y2)]` is still the exact form when you need a guarantee.

### `filter` no longer breaks the collection it read

Filtering a vector whose elements are themselves vectors quietly damaged the source. It kept
its length and its contents still read back, but any later loop over it ran zero times:

```loft
nv = [[1], [2]];
f = filter(nv, |x| { true });
c = [for x in nv { 1 }];          // was: 0 elements, not 2
```

### `loft test` runs your tests, not every function in the file

A file that names any `test_*` function now runs exactly those. A `setup` helper no longer
runs (and can no longer fail your suite from an `assert` inside it), and a `main` no longer
executes during a test run with whatever it prints or writes. A file with no `test_*` at all
is unchanged — every zero-argument function still runs, which is what makes `--tests` usable
on a plain script.

If you had given a function an unused parameter just to keep it out of the run, you can drop
that now.

**And on `--native`, tests in a file with a `main` were being reported as passing without
being run** — a failing test could show green there and red on the interpreter. They run.

### `loft fix` can act on warnings, not just errors

`loft fix` only ever applied fixes attached to errors. Four more now carry a real edit it can
apply and verify: dropping a needless `&` or `const` on a parameter, replacing an empty `{}`
with `[]`, and deleting a deprecated `not null`. The `&` and `const` notices also point at the
token itself now, instead of at a spot inside the function body.

### Passing a tuple containing text now compiles with `--native`

```loft
fn take(p: (integer, text)) -> integer { p.0 }
a: (integer, text) = (3, "three");
take(a);                          // was: --native refused the whole program
```

The same tuple written directly at the call site always worked, which made this an easy one to
trip over. Nested tuples (`((integer, text), text)`) are fixed too.

### `map`, `filter` and friends work on a `value struct` vector

Every vector builtin that walks to the end — `map`, `filter`, `reduce`, `all`, `count_if`,
and the `[for x in v { … }]` comprehension — **hung forever** when the element was a
`value struct`. `any` did stop, but by reading one element past the end and answering from
it, so it could report `true` where the answer is `false`.

```loft
value struct V { x: integer }
vs = [V{x:1}, V{x:2}];
m = map(vs, |v| { v.x * 10 });    // never returned
```

The same code with a plain `struct` was always fine, and so was a `for` statement over the
same vector — which was the workaround. All of them now agree: these loops end after
exactly `len(v)` elements, whatever the elements are.

### `break` naming the wrong variable now tells you, instead of crashing the compiler

`x#break` and `x#continue` leave a loop by naming the variable that loop binds. Naming
something else that happens to be a declared local — easy to do, since it looks like any
other name — crashed the compiler with an internal error and a nonsense index:

```loft
k = 0;
for j in 1..=3 { if j == 2 { k#break } }   // was: internal compiler error
```

It now says `k` is not a loop variable, and lists what you can write instead — a plain
`break`, or the enclosing loops by name, innermost first.

### A library can import itself again

A package whose own test file is named after the package — `tests/hex_world.loft` saying
`use hex_world;`, which is how essentially every loft library is laid out — stopped
seeing its own functions in this cycle. The import bound the test file rather than the
package, so the library's entry never loaded and every call read *"Unknown function"*.

`use <name>` inside the package called `<name>` means the package. Nothing you write needs
to change; if you hit this, it is fixed.

### A type with `OpIndex` can be subscripted with more than one index

Giving your type `OpIndex` lets it be subscripted like a built-in collection — and the
documented motivating case is a matrix, which wants `m[row, col]`. That spelling was a
parse error (`Expect token ]`, pointing at the comma), even though the two-index method
was accepted and `OpIndex(m, row, col)` worked. So you could write the method the feature
is for and never reach it with brackets.

```loft
fn OpIndex(self: Mat, r: integer, c: integer) -> integer { … }
m[1, 2]        // was: error: Expect token ]
```

However many indices your `OpIndex` declares, that is what the brackets take. Getting the
count wrong now says so against your own signature, naming the method as you wrote it.

A slice, `x[a..b]`, still does not work on your own type — there is no range value in loft
for a method to receive, so it needs more than a parser change. It now says that, and what
to write instead, rather than `Expect token ]`.

### A built-in with no native implementation now fails the build instead of doing nothing

`loft --native` already refused to compile a program calling a built-in that has no native
implementation, naming the function — but only when that function returned something. One
returning nothing was emitted as an empty body: it compiled, it was called, and it did
nothing at all, on `--native` only. That is how a parallel loop with an empty body came to
run no workers for as long as it did.

Both now fail the same way. Nothing you can write in loft changes behaviour here — every
built-in that looked implemented still is; the one deliberate do-nothing on this target,
`yield_frame`, says so in its own declaration and keeps working.

### Reflection reports what a field was declared, for every field type

`FieldInfo.nullable` answers *"was this field declared `T?` rather than `T`?"* — the fact
a generated `CREATE TABLE` needs for `NOT NULL`. It was right for the scalar types and a
constant `true` for the other four: a struct, an enum, a vector, and a keyed collection.
So a generic serialiser or ORM emitted every one of those columns as nullable, dropping a
`NOT NULL` the declaration had asked for.

The declaration really does decide — a `Thing` field cannot hold null and a `Thing?` one
can — so this was a fact being lost, not two things that are really one. It now follows
the declaration for every field type, whether the type is declared above the struct or
below it.

One field type is deliberately exempt: `reference<T>`, which is a pointer. A pointer field
can be cleared with `null` and starts as `null` when you leave it out, so it reports
nullable whether or not you write the `?` — the `?` is not what decides it there.

One side effect worth knowing: the redundant-null-check warning can now see these fields
too, so comparing a non-nullable struct, enum, vector or collection field against `null`
is reported the way the scalar ones already were. The comparison was always pointless;
nothing said so before.

### A lazy store that is not a store now says so

`store_bind_lazy` reported every failure to *reach* a source and none to *read* it. A
missing file, an HTTP 404 and a refused connection each raised a fault with a reason. An
empty file, a truncated download, a directory, or a URL answering `200` with an HTML
error page raised nothing at all — `store_lazy_faults` stayed `0`, `store_lazy_error`
stayed empty, `store_verify` said true, and every key came back `null`. That is exactly
what a valid store with no such key looks like, so a program could not tell "the dataset
is empty" from "the dataset never loaded".

The URL case is the one that bites: a stale CDN path, a bucket serving its own 404
document, or a half-finished upload binds successfully and answers `null` forever, with
the health channel reporting fine.

A store image begins with a four-byte marker, and binding now checks it. Any source that
is reachable but is not an image raises a fault with a reason, the same way a missing
file always did.


One thing changed for a *damaged* image: a file whose first four bytes are gone is now
refused rather than read. It used to answer correctly if the pages your keys needed
happened to be intact, which was luck rather than a promise. A merely truncated image is
unaffected — those pages are still read.

### A `match` at the end of a function no longer frees its locals too early

A `match` written as the **last statement** of a function, with a `return` in **any** arm,
released that function's locals *before* the arms ran:

```loft
fn use_it() {
    x = Box { id: 1, items: [7] };
    match 0 {
        0 => { println("items[0] = {x.items[0]}") },   // read a released value
        _ => { return }
    }
}
```

What you saw depended on what the local held. A number came back as `null(oob)` with
`--native` and correctly under the interpreter — the same program, two answers, no
diagnostic. A text came back **empty** on both. A value with a drop was released once
before the arm and again at the `return`, which is a use-after-free: the interpreter ran
the drop twice, and `--native` stopped with an out-of-bounds index.

`break` and `continue` in the same position were always fine, and so was a single
statement after the `match` — which was the workaround. All of it now behaves the same:
one release, after the arm that runs.

### A multi-line block with a value in it is now indented like one without

A backtick block loses the indentation you wrote it at, so the text can sit where it
belongs in your source without that showing up in the output. Unless it contained a
`{…}` — then it was not dedented at all, and kept its trailing blank line too. One value
anywhere in the block, before or after the affected lines, was enough:

```loft
page = `
    <h1>hello {name}</h1>
    <p>bye</p>
    `;
```

That printed four spaces in front of every line and a line of spaces at the end. The
same block without `{name}` printed flush. So the feature served the block with nothing
in it and quietly stopped serving the template, which is what it is for.

The base indentation is now taken from the block's **first content line** instead of
from the closing backtick, which is what lets a block with values in it be measured at
all. In the ordinary layout — content indented to one level, closing backtick a level
out — that is the same number as before and nothing moves. Two things do move, both
only in blocks laid out unusually:

- a block whose closing backtick sits at a *different* column than its own lines now
  follows the lines. This kept four spaces in front of `select 1` and is now flush:

  ```loft
  sql = `
          select 1
      `;
  ```

- a line indented *less* than the base comes out flush rather than keeping its own
  indentation, so it can no longer end up further right than lines that were indented
  past it.

A blank line does not set the base (a template may open with one), and a tab-indented
block is still left alone — a tab is not a space, so there is nothing to count.

### A stray `{` in a message now tells you what to write

The two ways of getting a literal brace wrong got very different answers. A lone `}`
named itself, gave the fix, and stopped there. A lone `{` said `Formatter error` and
then five more errors, the last of which blamed the closing brace of the function:

```loft
println("a lone open { here");
```

`{` opens a value slot, and a slot has to close on the line it opened. When nothing on
that line can close it, that is now a single error pointing at the `{`, naming the cure
(`{{`), and the rest of the file parses as usual.

### A parallel loop with an empty body works with `--native`

```loft
for a in rows par(b = work(a), 4) { }
```

Running the workers purely for their effect and ignoring what they return compiled fine
in the interpreter and failed `--native` with a raw compiler error out of `rustc`. Giving
the body something to do was the workaround.

It compiles now. Two quieter problems came out with it, both in the interpreter and both
invisible for the same reason — a loop that discards every result has nothing to compare:
the row reached the worker in the wrong shape, so a worker taking an `integer` read
nonsense, and a worker returning a `text` could crash the process outright. Every return
type now behaves the same as it does in a loop whose body uses the result.

### A parallel worker declared below its loop no longer mistypes the result

A `par` worker returning a `float` typed the result variable as `integer` when the
worker was declared *after* the loop that used it — so a running total refused to add:

```loft
fn main() { t = 0.0; for a in 1..=4 par(b = half(a), 4) { t += b; } }
fn half(v: integer) -> float { v * 0.5 }
```

*"Variable 't' cannot change type from float to integer"*, on a line where nothing is an
integer. Moving the worker above the loop fixed it, and so did writing `t = t + b`
instead of `t += b`, neither of which is a hint about the cause. Declaration order no
longer decides the type.

### A package keeps its own files, whoever else is in the build

If two libraries both had a file called `skin.loft`, only one of them got to be `skin`.
The other one's file never loaded, so the functions in it were simply missing — reported
against a line inside a library whose author had never seen the problem, in a program they
did not write. Which one lost depended on the order the *consumer* happened to list them
in, and swapping those two lines moved the breakage to the other library.

A library now always gets its own files. `use skin;` inside a package means *this
package's* `skin.loft`, so two libraries can both have one and both work, in any order.
Naming a dependency still wins over a file of the same name, so nothing can shadow what it
depends on.

One thing to know: if both files happen to export the *same* name and you call it without
saying which you mean, you now get an error naming both, instead of one of them being
picked for you. Give one an alias (`use skin as s;`) or import the name you want directly.

### Reading a field the value's variant doesn't have now answers null instead of nonsense

Enum variants carry named fields you read directly:

```loft
enum Node { Named { label: text, n: integer }, Anon { k: integer } }
```

Reading `a.n` when `a` happens to be an `Anon` answered a number — `Anon`'s `k`, handed
back as if it were `Named`'s `n` — and writing `a.label` stored the text in the `Anon`
value, which went on calling itself an `Anon` ever after. Nothing said a word.

Reading fields straight off an enum is still the way loft works, and a field that *every*
variant declares is unaffected. What is new is that reading one only *some* of them have
now **checks which variant you actually have**: the read answers `null` — the same answer
you get from a missing key or an index past the end — and the write is ignored instead of
landing in the wrong field. The value's own fields are left alone, and it goes on being
the variant it was.

You are still told about it, with the variants that have the field and the `match` or `is`
form that binds it for the one you hold, because a write that quietly does nothing is
rarely what anyone meant. Set `LOFT_NO_VARIANT_FIELD=1` to turn the message off; the check
itself stays either way.

One case is left unchecked, and it says so: when the thing you read the field *from* is
itself a call (`shape_of(x).radius`), checking the tag would mean calling it twice. Bind it
to a local first.

Related, and fixed with it: adding to a list through something that isn't there —
`s.v += [1]` where `s` is null — stopped the program with an internal message instead of
doing nothing. Setting a plain field that way was already ignored; adding to a list now is
too.

### Writing `Thing { }` works wherever the struct is declared

An empty struct literal — the way you ask for a value with every field at its default —
was a parse error if the struct happened to be declared *below* the function using it:

```loft
fn main() { a = Cfg { }; }
struct Cfg { port: integer }        // declared after — used to break the line above
```

Naming a single field (`Cfg { port: 0 }`) worked, and moving the struct above worked, so
the error pointed at a line that had nothing wrong with it. Both spellings now work in
either order.

### Tests now see the same warnings a program does

A handful of checks — the lost-write warning, the double-move warning, and the
`#superseded` signpost check — only ran when you ran your code as a *program*. Under
`loft test` they were silent, which is the wrong way round: a library is checked by its
tests, so exactly the code most in need of them was the code that never got them. A
library could publish a signpost pointing at a function that does not exist, or a helper
whose writes all land in a copy, with a completely green suite.

They now run on both paths, once per file, and `--deny-warnings` fails on them as you
would expect.

### Dividing a float by zero gives one answer everywhere

`1.0 / 0.0` answered two different things depending on where the result went. Written
straight into a message it was `inf`; assigned to a variable, or handed back from a
function, it was `null` — the same expression, both backends, nothing said a word. So a
check that looked unnecessary on one line was load-bearing on the next.

There is one answer now, and it is the one the rest of the language already used: `NaN`
is the float null, so `0.0 / 0.0` is null, and `1.0 / 0.0` is `inf` — a real value, which
is why `?? 0.0` does not replace it. That was already true of float *overflow*
(`1.0e308 * 10.0` has always been `inf` wherever it went), so division now agrees with its
own sibling. Dividing by zero without a guard still prints its warning and still keeps
going.

If you were relying on `?? 0.0` to catch a divide by zero, note that it only catches
`0.0 / 0.0`. Test the divisor (`if d != 0.0`) when any numerator is possible.

### A value that doesn't fit a limited field no longer becomes a different one

For a field declared with a range —

```loft
struct Pixel { r: integer limit(0, 255) }
```

— writing something outside it did one of three things, and never said so: `256` came back
as `0`, `260` left the old value untouched, and on a two-byte field `70000` came back as
`4464`. A number you never wrote, sitting in a field that looks fine.

Now anything outside the declared range stores the field's **default** — the lowest value
in that range, or `null` if it is nullable. Nothing is wrapped, aliased, or quietly
dropped, and you get a warning saying so. Ranges that don't start at zero work the same:
`limit(300, 400)` and `limit(-200, 0)` still pack into a single byte, still hold every
value they declare, and now refuse the ones they don't — `500` into a `limit(300, 400)`
gives you `300`, not `500`.

The same is true of a **variable**, which used to ignore its range entirely:

```loft
count: integer limit(10, 20) = 12;
count = 99;   // 10 — the bottom of its range, and a warning
```

In-range code is untouched and costs nothing: the check is only emitted where the value
might actually fall outside.

### A function that sometimes hands back what you gave it, and sometimes something new

A helper with two ways out — one returning what it was passed, the other building a fresh
value —

```loft
fn rotate(st: Stencil, seen: boolean) -> Stencil {
  if !seen { return st; }      // hand back what came in
  Stencil { cells: turned }    // or build a new one
}
```

— never released the value it built. Every call left one behind, so a loop that rotated a
stencil a few thousand times quietly grew by a few thousand stencils. Nothing was wrong
with the answers, nothing was printed, and the program exited 0; it just used more and
more memory the longer it ran. The same happened to the far more common lookup-with-a-
fallback shape:

```loft
fn get(b: Bag, k: text) -> Item { b.items[k] ?? Item { name: "missing", limbs: [] } }
```

where every miss left its fallback record behind.

The trouble was that a function got to give one answer, once, to "who cleans this up?" —
and these functions need two, because which one is right depends on which way the call
actually went. That is now decided per call instead: a value the function built is cleaned
up by the caller, and one that was already yours is left alone. Writing the same thing in
the caller was the workaround, and it is no longer needed.

One shape is still left out and still leaks: a helper whose *collection parameter itself*
is the thing looked in (`fn get(items: hash<Item[name]>, k: text)` rather than a struct
holding it). Passing the struct, or binding the lookup in the caller, avoids it.

### An `if` that answers a new value on one side and an existing one on the other

Choosing between building something and pointing at something already stored —

```loft
it = if fresh { Item { name: "fresh", limbs: [] } } else { b.items["one"]? };
```

— quietly threw away the record `it` was pointing at, once the function returned.  The
first read was correct; the next allocation anywhere in the program took over the freed
space, and every read after that answered out of whatever landed there.  The entry could
even stop being found in the collection it was still filed under.

The giveaway was that swapping the two sides around fixed it, which is nobody's idea of a
difference that should matter.  It doesn't now.  A value that could have come from either
side of an `if`, an `else if`, or a `match` is treated as possibly pointing at whatever
either side points at — so nothing it might still be using is released.  Building on both
sides is unaffected: those really are new values, and they are still cleaned up.

### Filling in a list inside an enum variant works

A struct-enum whose variant carries a collection —

```loft
enum Shape { Circle { limbs: vector<float> }, Square { s: float } }
```

— could be built with its contents (`Circle { limbs: [1.0, 2.0] }`), but adding to that
list afterwards, or replacing it, stopped the program with an internal message and no
line number. It made no difference how the list was reached: a local, an element of a
vector of shapes, a function parameter, a field of some other struct. Reading was fine,
which is what made building the value up in steps look like a mistake in your own code.

Both work now, for every kind of collection a variant can hold.

### A helper that looks something up no longer breaks what it looked in

Reading a record out of a collection through your own small helper —

```loft
fn part(ps: PartSet, name: text) -> Part? { ps.parts[name] }
```

— handed back the right record and then, on the way out of the caller, released the
storage it had borrowed from `ps`. Nothing said so: the first read was correct, and the
next allocation anywhere in the program took over the freed space, so later reads
answered out of whatever landed there. In dryopea a tower drew 96 triangles the first
time and nothing the second. Writing the same lookup inline at the use site was correct,
which is what made it look like a data problem rather than a language one.

The signature now says what the helper hands back: a view into its argument, which the
caller borrows and does not free. Both backends, and the same for a helper that binds a
local first, reaches through two fields, takes the collection itself as the parameter, or
is discharged with `?` or `??` at the call site.

### A one-file script takes the newest release, and stops writing files at you

`use arguments;` in a script with no `loft.toml` already resolved the newest release —
and then left a `loft.lock` in whatever directory you happened to be standing in. That
file pinned the script forever, from then on: the "latest" it took once became the
version it took always, decided by something the run itself produced. Run the same
script from a second directory and it re-resolved and dropped a second lock there.

Now nothing is written by running. A script with no declaration means *the newest
release, re-decided every run*; where you stand is not part of the answer; and if the
registry cannot be reached, the newest copy already in your cache answers instead of a
"library not found" in a directory holding five copies of it.

That covers a project too, which is the shape that hurt most: a project with a
`loft.toml` but no `loft.lock` yet used to resolve through whatever `loft.lock` happened
to sit in the directory you ran from. Same project, same manifest, three directories,
three library versions — and the error you got when the wrong one loaded said the
function was missing, never that a directory had chosen the version.

Where you DO have a declaration — a `loft.toml` in the project, or a
`<script>.loft.lock` from `loft pin` — nothing changes: it governs, exactly as before.
`loft install cbor@0.1.2` in a directory that is not a package now writes the small
`loft.toml` that makes that pin stick, and says so.

### A pinned version is installed, not just loaded

`loft pin my_script.loft` writes the versions that script runs against, and that held as
long as those versions were already in your package cache. On a machine where they were
not — a colleague's laptop, a fresh CI runner — the run installed the *newest* release
instead and said nothing, so the same pinned script ran different code on two boxes. It
now installs exactly what the pin names. The same applies to a project whose
`loft.lock` names a version the box has not downloaded yet.

If you have edited `loft.toml` since (say `^0.1` to `^0.2`) and not re-installed, the
manifest still wins — a lockfile is the resolved form of what the manifest asks for, so
it cannot outrank it.

### Your build says once when a pin has fallen behind

A lockfile has no expiry, so a pinned version holds forever — including through a
release that fixes something you would want. `cbor` 0.1.3 turned one encoder from
O(n³) to O(n²) (a few hundred entries went from "effectively hung" to milliseconds)
with no API change at all: a project pinned at 0.1.2 keeps hanging, and nothing it can
read explains why.

When a pin governs and the registry index you already have says there is a newer
release, the build mentions it once:

```
[registry] cbor 0.1.2 is pinned; 0.1.3 is the newest release — run: loft install cbor
```

It never fetches anything to say this, never speaks for a library's own dependencies,
stays quiet when you are current or offline, and can be turned off with
`LOFT_NO_UPGRADE_NOTICE=1`.
### A `par` loop no longer depends on where its worker is declared

`for a in v par(b = work(a), 4) { … }` compiled with `work` declared above it and
failed with `Expect token ;` on the next line with `work` declared below it. The loop
was being read as a value rather than a statement: when the worker cannot be resolved
yet — the ordinary state of a forward reference on the first parse pass — the recovery
path left no statement behind, so the parser demanded a semicolon after the closing
brace. Four such exits now all leave one, on both backends.

The same change stops a malformed `par` clause from swallowing its own error. `par(b =
x, 4)`, where a worker call belongs, used to report `Expect token ;` pointing at the
following line; it now says what is wrong, where it is wrong:

```
error: Expect '.' after 'x' in parallel clause (use a.method() or func(a))
  --> p.loft:4:24
4 |   for x in v par(b = x, 4) {
  |                        ^
```

### `x.method(name: value)` — named arguments reach the method spelling

loft has had named arguments for a while, and they only worked on the free spelling of a
call. `render(cfg, dry: true)` compiled; `cfg.render(dry: true)` was a parse error — the
same function, the same argument, the same default. Both work now, in any order, mixed
with positional arguments, on both backends.

It mattered most where loft sends you to use it. When a function ends in two boolean
parameters, loft advises *"give them defaults so callers pass only what they change"* —
but on a method, only a named argument can change a flag that is not the first one. Take
the advice and the only spelling left was `f(false, true)`: the very shape the advice was
complaining about, now with a default in front of it.

Two smaller things fell out of the same seam, both of which made a legal program depend on
where its types were DECLARED rather than on what it said:

* `grid.cells[1, 2]` — a lookup in a collection with a compound key — parsed only when the
  types were declared above the caller, and reported `Expect token ]` below it.
* An unresolved method called with a named argument cascaded into five errors that never
  mentioned the real one. `s.nosuch(width: 3)` now reports `Unknown field S.nosuch`, once.

### A default that reads an earlier parameter is a read

`fn window(rows: integer, height: integer = rows * 10)` was reported as *"Parameter rows is
never read"*, offering to drop `rows` and its callers' argument — which deletes what the
default reads. A default is an expression evaluated at the call, and reading a parameter
there counts. A parameter genuinely nobody reads still warns.

### A closure capture is no longer reported as a dead assignment

`s = 10; show = fn() -> integer { s }; s = 20;` hands `show` the 10 — and loft used to
call that first line a dead assignment and offer to delete it. The offer was wrong: the
capture reads the value where it is written, which is what makes a snapshot a snapshot,
and taking the advice changes what the program answers. The warning now stays silent on
any variable a closure captures. A variable no closure touches is unaffected.

### Adding a file no longer changes a library's answer in silence

Two `.loft` files in different packages can share a basename, but only one of them can be
the module of that name — so if your project adds `src/catalogue.loft` and a library you
depend on already had one, the library's own file never loads and *its* `use catalogue;`
picks up yours. The library then computes with your data: in the reported case it answered
100 where, on its own, it answers 42. Nothing in the library changed, and its own tests
still pass.

loft has named that collision for a while, but as `advice` — and advice is routinely
filtered out of build logs, which is exactly what happened. When the file that wins is
*your project's* and the one that loses belongs to a *dependency*, it is now a **warning**:

```
warning[module-name-shadowed]: this project's '…/src/catalogue.loft' captured the
  module name 'catalogue', which dependency module '…/dep/src/catalogue.loft' was
  already using … The dependency now answers differently than it does on its own.
  Rename this project's 'catalogue.loft'; the dependency's author can end it for
  every consumer by writing `use self::catalogue`
```

The other direction — your own module losing its name to a file elsewhere in the graph —
stays advice, because published libraries legitimately overlap that way today and the cure
there (`use self::<module>`) is yours to apply.

### loft tells you when a library is not in your `loft.toml`

`use hex_grid;` works even when your `loft.toml` never mentions `hex_grid`, as long as the
package is installed on the machine. That is deliberate — it is what makes a one-file
script Just Work — but in a project it meant nothing recorded whether you *depend* on a
library or merely *have* it. You could delete a line from `[dependencies]` and every test
still passed, so "is this dependency still load-bearing?" was a question no check could
ask.

Now it says so, once, and keeps running:

```
advice[undeclared-dependency]: `hex_grid` resolved from the registry, but
  `…/loft.toml` does not declare it — so nothing here says whether the project
  depends on `hex_grid` or merely runs on a box that has it installed
  fix  run `loft install hex_grid` to record it under `[dependencies]`
```

Worth doing: an undeclared library is not pinned either. It resolves to the newest version
present, so two machines can quietly build against two different versions of it.

Single-file scripts hear nothing — there is no manifest to declare into — and neither do
you about a library's own dependencies, which are its author's to record. Silence it with
`LOFT_NO_UNDECLARED_DEP=1`.

### `loft install` installs what your project depends on

Typed on its own in a project directory, `loft install` now reads your `loft.toml` and
resolves every dependency it declares — the same thing `npm install` and `cargo fetch`
do, and the thing `loft api` has always told you to run when it reports a dependency as
missing.

It used to install **your own project** into `~/.loft/lib/`, and do nothing about the
dependencies. So the one hint the tool gave was for the one case the command did not
handle — and the copy it left behind could quietly take priority over the published
version of a package with the same name.

If you wanted the old behaviour, it has always had its own spelling:

```bash
loft install          # resolve what loft.toml declares
loft install cbor     # install one package from the registry
loft install .        # install THIS package into ~/.loft/lib for global use
```

A dependency declared as `{ path = "../somewhere" }` needs no install at all — it is
read from the path it names — so `loft install` mentions one only when that path leads
nowhere. And an install is now filed under the name in your `[package] name`, not under
whatever your checkout directory happens to be called.

### A constant list with a negative number in it works

```loft
const OFFSETS: vector<integer> = [10, -5, 9];
```

That read back **empty** — `len()` gave 0, every index gave null, and a `for` over it ran
zero times. No error, no warning, on both backends. One negative number anywhere in the
list was enough; all-positive lists of any length were fine, and the same list written
inside a function was fine.

Worth knowing even if you never hit it: a loop over an empty list runs its body zero
times, so *every check inside it passes*. A test built on such a constant is green
because it is measuring nothing.

### `map` can change the element type

`map` is documented as `fn(T) -> U` answering a `vector<U>`, and now it is:

```loft
xs = [1, 2];
v = map(xs, |x| { "n{x}" });     // vector<text> — used to be refused
```

Before, every `U` other than `T` was rejected, and the error pointed *inside your own lambda*
("expected integer, got text") or at the assignment ("cannot change type from vector<integer>
to vector<text>"). Naming the destination did not help. The only shape that worked was a
transform back to the same type.

The same fix removes two crashes that had nothing to do with changing the type:
`xs.map(|s| { "{s}!" })` on a list of text, and `map(xs, some_text_function)`, both of which
used to report an internal compiler error.

### `reduce` can build text

```loft
joined = words.reduce("", |a, w| { "{a}{w}" });   // one string from a list of them
```

This used to crash the compiler. Once it compiled, it was worse: the fold reused a single
buffer across the turns, so it kept only the *last* step and quietly answered `"c"` for
`"abc"`.

Folding into a **list** is still refused — with a message pointing at the loop to write
instead, rather than the internal compiler error it used to be.

### A `?` on a list or map field now works

You could always write it, and it never did anything:

```loft
struct Config { tags: vector<text>?, }

c = Config { tags: null };
c.tags == null            // said false
```

A collection field stores a record number, and zero already meant "empty" — so `null` and `[]`
were written identically and the check could never come out true. loft warned you about this
at the declaration and told you to drop the `?`.

Now the two are different things, and the warning is gone:

```loft
Config { tags: null }.tags == null      // true  — absent
Config { tags: [] }.tags   == null      // false — present, and empty
```

`len()` still answers 0 for both, which is usually what you want; `== null` is there for when
the difference matters. Works for every collection kind — `vector`, `hash`, `sorted`, `index`,
`spatial`, `trie` — on both backends, and nothing about how your data is stored changed.

### Checking a collection field against `null` no longer damages the record

Comparing a `vector` field with `null` freed the storage of the struct it was read out of. The
next read of that field then returned whatever had since been put in its place:

```loft
h = Holder { vec: [71, 82, 93] };
x = h.vec == null;
filler: vector<integer> = [11, 22, 33, 44, 55, 66, 77, 88];
len(h.vec ?? [])          // said 8 — the filler's length — instead of 3
```

No warning, no crash, on both backends: one variable quietly reading another's data. Fixed.

### Using a type inside a tuple before you declare it

loft lets you use a struct before the line that declares it — except inside a tuple, where
it did not work at all:

```loft
fn main() { t: (integer, Player) = (1, Player { id: 7 }); }
struct Player { id: integer }
```

That reported `cannot change type from (integer, unknown) to (integer, unknown)` — the same
type printed twice — and some spellings reported an internal compiler error instead. It now
works, in every place a tuple can appear: a local, a vector element (with or without writing
the type), a struct field, a nested tuple, a function parameter.

One case is still not supported, and now says so plainly instead of crashing: a function that
*returns* a tuple containing a type declared further down. Move that declaration above the
function and it works — the error message tells you exactly that.

### Lists of tuples you did not have to write the type of

Writing the type out worked; letting loft work it out did not.

```loft
v = [(7, 8), (9, 10)];      // "cannot build this record — its type never resolved"
```

Every tuple shape was refused this way, including one with no structs in it at all, and so was
the version that puts the tuple in a variable first (`t = (7, 8); v = [t]`). The declared
spelling — `v: vector<(integer, integer)> = [(7, 8)]` — was fine, so the fix is not a new
feature: it is the same list, written the shorter way.

A tuple with a struct in it had a second problem, and this one did not need a list at all:

```loft
t = (Player { id: 1 }, 50);   // "internal compiler error"
```

Both are fixed. Tuples of any shape now work whether you write the type or not, nested tuples
included, and a struct can sit in any position.

One related case is still open ([#944](https://github.com/loft-lang/loft/issues/944)): a
struct used in a tuple *above* the line that declares it. Declare it first, and everything
here works.

### A vector of tuples that start with a struct

Pairing a record with a number and keeping a list of them is an ordinary thing to want:

```loft
scores: vector<(Player, integer)> = [(Player { id: 1, name: "ana" }, 50)];
```

Written that way round it did not work, and it went wrong differently depending on what you
did with it — reading one back crashed, two or more in the same literal refused to compile,
and building the list with `+=` gave you back a player whose fields were all zero, with no
message at all. Writing the number first (`vector<(integer, Player)>`) worked fine, which made
the whole thing look like several unrelated bugs.

It was one: the first thing inside the brackets was being built directly into the list's own
slot, which is right for `[Player { … }]` but not for a tuple, where each part has its own
place in the element. Both orders now work, and so do three-part tuples and tuples of two
structs.

### Taking a collection out of a tuple return, in a loop

A function can hand back several things at once, and the natural way to use one is to
destructure it straight back into the variable you passed in:

```loft
fn find_or_add(keys: vector<integer>, k: integer) -> (vector<integer>, integer) { … }

for item in items {
  (keys, at) = find_or_add(keys, item.id);
}
```

From the second turn of that loop, `keys` was empty. Not an error — just empty, and
`--native` gave the right answer while the interpreter gave the wrong one. If the function
appended to the vector instead of only reading it, the run crashed rather than lying.

The value a tuple return is built in belongs to the call, and the next turn of the loop
reclaimed it while the variable was still pointing at it. Destructuring now takes a copy the
variable owns, so it keeps its value for as long as the variable does. The same fix covers a
struct taken out of a tuple, which was quietly losing its fields the same way.

### Two `for` loops in one function can share a name

`for i in names { … }` followed by `for i in 0..3 { … }` used to be a compile error —
the second loop was handed the first loop's variable, so the name could only ever hold
one type per function. Consumers worked around it by prefixing every loop variable with
something per-function (`wt_i`, `tslr_w`), which carries no meaning and is what a reader
meets first in every loop.

Each `for` now binds its own variable, so two loops can spell the name the same way at any
element types. Reading the variable after the loop still works and still gives the last
loop's value, so nothing that relied on that changes.

Nested loops are the exception — `for i { for i { } }` is still rejected, because the inner
binding would take over `i` for the rest of the outer body — and so is a loop variable that
lands on a plain local you already have, which the compiler names and tells you how to fix.

### A struct field you declared with `?` can now actually be empty

Writing `?` on a struct-typed field is how you say "this may be absent". Until now it did
not do that. A field declared `maybe: Inner?` was stored exactly like a field without the
`?`, so there was nowhere to record that nothing was there:

```loft
struct Inner { z: integer }
struct H { maybe: Inner?, tag: integer }

h = H { maybe: null, tag: 0 };
println("{(h.maybe ?? Inner{z:-1}).z}");   // was 0  — now -1
println("{h.maybe == null}");              // was false — now true

h.maybe = Inner { z: 9 };
h.maybe = null;                            // was ignored — now clears
println("{h.maybe == null}");              // was false — now true
```

All three readings of that declaration disagreed with it: `??` never reached its default,
`== null` was always false, and assigning `null` kept the value that was already there.
A program that stored `null` to let go of something optional quietly held on to it, and a
program that checked for `null` before using a field took the "it's there" branch every
time. Both on both backends, and neither said anything.

The field now carries a small marker saying whether it holds a value, which is the same
representation `vector<Inner?>` elements have used for a while — so `??`, `== null`, plain
reads and assignment all agree with each other and with what you wrote. A field with **no**
`?` is unchanged: it cannot be absent, so it stores exactly what it did before and pays
nothing for the marker.

Two smaller things came with it. A struct literal that simply left such a field out did not
compile at all under `--native`; it does now. And a `?` field costs 8 bytes more than it
did — `sizeof` on a struct containing one has grown, which matters only if you were
depending on the exact number.

### A struct literal that leaves a field out will mention it

Leaving a field out of a struct literal gives it that type's zero. That is documented and
unchanged — but nothing distinguished it from someone writing the zero on purpose, and it
goes wrong exactly where zero is a real value:

```
advice[omitted-field-zero]: `EditorInput` literal omits the field `palette_index`, which
takes the type's zero — nothing in the declaration chose that value
```

The cure already existed and was simply hard to find: give the field a default where you
declare it (`palette_index: integer = -1`). Adding one is additive, so callers that already
pass the field keep working.

This is advice, never an error, and it stays quiet where the code already says what it
means: a field **with** a declared default, a nullable field, a collection or text field
(whose zero is "empty", which is the only default you could declare anyway), and a bare
`Thing {}` — that asks for the whole default record, and reads that way. It only speaks for
the partial literal, where some fields were singled out and a reader cannot tell whether the
rest were considered. `LOFT_NO_OMITTED_FIELD=1` turns it off.

### A mistyped key field says so, instead of crashing the compiler

Naming a key a collection's element type does not have — a typo, or the `hash<key, Value>`
spelling most other languages use — used to crash the compiler with an internal error and
point at a line that was fine. It now says what is wrong, where you wrote it:

```
error: Field `idx`: `ca_kye` is not a field of `At`, so it cannot be a key — did you mean
`ca_key`? A keyed collection names its keys as FIELDS OF ITS ELEMENT — write
`hash<Element[key_field]>`, not `hash<key, Element>`
```

All five keyed kinds are covered: `hash`, `index`, `sorted`, `spatial` and `trie`.

### `loft test` stops recompiling your library once per test file

A suite of test files that all `use` the same library used to compile that library
again for every one of them — twice for each, in fact, since the parser reads a file
twice. Nothing was shared between the files, so the cost was the *product* of how many
test files you have and how big your library is: a new module slowed down every test
file, and a new test file re-paid for every module.

```
20 test files over a 25-module library     1.32 s  ->  0.43 s
20 test files over a 50-module library     2.44 s  ->  0.81 s
dryopea's real suite (81 files, 1161 tests)  238 s  ->   209 s
```

Test files that open with the same `use` lines now share one parse of those libraries.
Nothing to change in your code, and nothing about what a run reports changes — each
file is still compiled on its own, still sees only the libraries it named, and still
raises exactly the diagnostics it did before. Running a *single* file is untouched:
sharing needs a second file to share with, so `loft test one_file.loft` costs what it
always did.

### Reading a vector in a loop is about twice as fast

`v[i]` has to work out three things before it can read anything: which store the vector
lives in, which record holds its elements, and how long it is. In a loop that only *reads*,
none of those can change — but every one of them was worked out again for every single
element, and the Rust compiler could not lift them out for us.

Now the compiled backend works them out once, before the loop:

```loft
for j in 0..n {
  ax = qx - (sx[j] ?? 0.0f);      // ~19 ns per iteration before
  ay = qy - (sy[j] ?? 0.0f);      // ~8.5 ns after
  az = qz - (sz[j] ?? 0.0f);
}
```

Nothing to change in your code, and nothing to be careful about: the moment anything in the
loop can write to a collection — appending, removing, clearing, assigning, or calling
something that does — the loop goes back to working it out per element, because then it
genuinely can change. The interpreter is unaffected.

### Filling a vector is as fast written the obvious way

`[for _ in 0..n { -1 }]` — a vector of `n` copies of one value — ran the full
element-by-element build protocol, once per element, for a value that never changed.
The other spelling, `[-1; n]`, has always claimed one element and copied it, and was
about five times faster.

Now the obvious spelling compiles to the fast one. Building a million-element vector
went from 74.6 ms to 14.4 ms on this machine; `[-1; n]` takes 14.7 ms, so the two are
the same code. Nothing to learn and nothing to rewrite — if you already use `[x; n]`,
it is unchanged.

This only applies when the body really is the same value every time. A body that reads
the loop variable, or calls anything at all, still runs once per element:

```loft
[for _ in 0..n { -1 }]        // one value, copied n times
[for i in 0..n { i * 2 }]     // n different values — unchanged
[for _ in 0..n { next() }]    // n calls — unchanged
```

### A program can ask its environment a question it might not answer

`host_input()` reads until whoever is writing hangs up. That is right for a compute
program reading a file on its input, but it makes one question unaskable: *is anyone
out there?* A program that does

```loft
host_output("MODE?");
mode = host_input();
```

got an answer in a web page whose JavaScript replies — and waited forever anywhere
else, because nothing that is absent ever hangs up.

`host_input` now takes an optional wait:

```loft
mode = host_input(200);        // "" => nobody is listening, carry on locally
```

`host_input(0)` takes whatever has already arrived and returns straight away, a
positive number waits that many milliseconds for the first byte, and plain
`host_input()` still reads the whole stream exactly as before. So a request and its
reply are now a conversation you can have outside the browser too — ask, wait a
moment, and treat silence as an answer instead of a hang.

Characters are never torn in half by the wait: a read that arrives mid-character
hands over the part that is whole and keeps the rest for the next read.

### A library can say "my own module", so a consumer cannot change its answer

If your library has `src/catalogue.loft` and says `use catalogue;`, it did not
necessarily get *your* file. Module names are shared across the whole dependency graph,
and building a package reads every file under `src/` — so a program that uses your
library and happens to add its own `src/catalogue.loft` takes the name, and **your**
code starts calling **their** function:

```loft
// your library                        // their program
pub fn part_list() -> integer { 41 }   pub fn part_list() -> integer { 99 }

dep_answer()   // 42 on its own … and 100 in their tree
```

Nothing in your library changed. Nothing in their program imported `catalogue`. Write
`use self::catalogue;` and that cannot happen — it always means your file:

```loft
use self::catalogue;             // this package's own src/catalogue.loft
use self::catalogue as cat;      // …with a qualifier: cat::part_list()
```

Two packages can now both have a `catalogue` module and both work, which is the part
that could not be fixed just by preferring the nearer file.

Bare `use catalogue;` still behaves exactly as before, so nothing you have written
changes — add `self::` where you want the guarantee. The advice that already warns you
about a shared module name is the signpost for where.

### A browser page's crash tells you which of your functions crashed

When an `--html` page traps, the browser hands over a full backtrace, and until now
none of it could be read:

```
[exception] RuntimeError: unreachable
    at wasm://wasm/0168beca:wasm-function[1073]:0x56a035
    at wasm://wasm/0168beca:wasm-function[1054]:0x567983
```

Those numbers name the failing function and everything that called it, but a page
carried nothing to turn a number into a name — so the only way forward was moving a
`println` through your source, rebuilding, and reloading the browser, over and over.

Build with `--names` and they resolve:

```
loft --html --names game.loft
```

The page grows by roughly 10–15 %, which is why you ask for it rather than always
getting it. Reach for it the moment a page traps, and drop it when you ship.

One thing to know: `--names` also keeps your functions from being folded into their
callers, which is what leaves a frame to put a name on. That makes it a slightly
different build — so if a trap happens without `--names` and stops happening with it,
that is worth knowing rather than worth ignoring.

### A test that names a helper the way its library does

A package whose test file defined `fn defaulted(…)` while its library had a private
helper of the same name ran fine on the interpreter and would not compile with
`--native`: `cannot find function n_defaulted in this scope`, on eight tests at once.

Two functions can share a name when they come from different files, and the generated
Rust renames one of them to keep them apart — but one place that writes a CALL spelled
the original name. Both spellings work now, and neither needs renaming to avoid the
other.

### `[x; n]` gives you n elements — of whatever `x` is

Writing `[7; 3]` built **four** elements, and the fourth held whatever was in memory — a
wrong length and unpredictable contents, on both backends, with nothing said about it.

`[7; 0]` was worse: it crashed the process inside the system allocator, because the copy
count wrapped around and wrote past the end of the vector. A count that came out
**negative** — `[7; a - b]` where `b` is the larger — did the same thing.

And `["abc"; 4]` gave you `"abc"` once, then junk: only the first element was really the
text you asked for. The same went for a struct or a nested vector, and for a text field
inside a repeated struct. The length was right and the first element was right, so it read
as correct until something looked past it.

All fixed: `[x; n]` now holds exactly `n` copies of `x` — for any `n`, including zero and
negative, whether the count is written in the source or worked out while the program runs,
and whatever kind of value `x` is.

Worth knowing if you build big arrays: `[x; n]` is currently about **five times faster**
than the equivalent `[for _ in 0..n { x }]`, so it is the spelling to reach for when you
are filling a vector with one repeated value.

### Storing the wrong type into a struct field now says so

Assigning a value of the wrong type to a **field** was accepted and then did nothing. The
old value stayed, no diagnostic appeared, and the program carried on:

```loft
st.view = graphics::mat4_look_at(eye, target, up);   // `view` is a vector<float>,
                                                     // mat4_look_at returns a Mat4
```

That compiled clean and stored nothing, so the page drew every frame through whatever the
field held before — a picture that looks like a camera bug. The identical assignment to a
**local** was refused, which is what made it look like a hole rather than a decision.

It was also not only a lost write. A `text` field given an integer carried that number
into the text machinery as if it were a handle and crashed the process; a `+=` in the same
shape wrote into read-only memory and panicked.

All of it is now one error, naming the field's type and the cast that would make it
deliberate:

```
error: Cannot assign Wrap to a field of type vector<float> — use 'as vector<float>' to
cast explicitly
```

Correct stores are untouched, including the ones where the two types genuinely differ:
building a `hash` or `sorted` field from a vector of its elements, storing `null` into a
nullable field, an integer into a `float` field, and integer-spelled elements in a
`vector<float>` literal.

One thing to know if you read binary files: a sized `f#read` answers a raw byte buffer, so
reading it back into a typed vector field needs the `as` that turns those bytes into
elements — `b.data = f#read(n * sizeof(single)) as vector<single>`. Without it the field
was silently left EMPTY. This is what the documentation always said; now the compiler says
it too.

### A write through a struct a function returned no longer disappears in silence

The same element, reached three ways — and only two of them were a mutation you could see:

```loft
hurt(first(s), 10.0);             // 0  — the write went nowhere
hurt(s.es[0] ?? E {}, 10.0);      // 10 — landed
for e in s.es { hurt(e, 10.0); }  // 20 — landed
```

Returning a struct hands back a **copy**, and that copy is released at the end of the
statement — so the write lands in something nobody can read. Nothing at the call site
distinguished the three: same types, no warning, no error. Found while giving enemies HP in
a game, where six tests failed at once and every one of them read as a bug in the thing
being mutated rather than in the one-line accessor.

The behaviour is unchanged — value semantics for a returned struct is the rule — but the
silence is gone:

```
warning[lost-write]: `hurt` writes to `e`, but the argument here is a value RETURNED by a
call — a temporary that is freed at the end of this statement, so the write is LOST.
```

It stays quiet where nothing is lost: a value the function built from scratch, the
write-it-and-return-it builder idiom, and a result you bind to a variable first (that copy
is still yours to read).

### `=` on a hash, sorted or index now replaces it, instead of adding to it

Assigning a list to a keyed collection added to whatever it already held:

```loft
h: hash<Entry[k]> = [];
h = [Entry{k:1}, Entry{k:2}];
h = [Entry{k:5}, Entry{k:6}];
println("{len(h)}");     // was 4 — all four entries, keys 1, 2, 5 and 6
```

`=` now means what it says: the collection holds exactly what you assigned. `+=` still
adds, unchanged. This applies to `hash`, `sorted` and `index`, as a local or as a struct
field — a plain `vector` always replaced correctly, which is part of why this went
unnoticed for so long. So did a single assignment onto a fresh `[]`, which is what most
code does; you only saw it if you assigned the same collection twice.

The loudest version was a struct holding **two** keyed collections of the same element
type. Those two fields are deliberately two views of one set of records, so filling either
one fills both — and the second assignment then added to a collection you thought you had
just replaced, giving a length of 4 for two elements. That case is fixed too, in the same
release; see below.

### Two keyed collections over one element type no longer destroy each other's records

A struct can hold several keyed collections over the same element type, and they are
deliberately several routes to ONE set of records — filling either fills both. Emptying
either one, however, used to free the shared records, so the other was left reporting its
old length over memory that had already been given back:

```loft
struct H { keyed: hash<E[k]>, ordered: sorted<E[k]> }
h.keyed = [E{k:1,n:"alpha"}, E{k:2,n:"beta"}];
h.ordered = [];                     // empty the other view
for e in h.keyed { … }              // was 4294967296:null — freed memory
```

The records now have an owner. The first-declared collection holds them; every later one
over the same element type is a view of them, and only the owner's records are ever freed.

Assigning to any of them replaces the whole set, so they always agree — which is the same
rule adding already followed: `h.by_k += [e]` has always added to every collection in the
group, not just the one you named. So `h.by_k = []` empties the set, and
`h.by_k = [e]` makes the set exactly `[e]`. The alternative — letting you empty one view
on its own — cannot work for a non-empty list, because the elements still go into the
group: you would be left with an index that does not index most of the records it is over,
and nothing to rebuild it with.

This is also what the documented `vector<T>` + `hash<T[k]>` pairing needed — there the
vector is the owner — and it holds for three or more collections, and for a group nested
inside another struct.

### …and removing one entry takes it out of every collection in the group

Removing a single entry used to be wrong in both directions. Through the secondary
collection it freed the record the primary still held, so the entry was still there and
its text read back `null`:

```loft
struct H { v: vector<E>, by_k: hash<E[k]> }
h.by_k[1] = null;                   // remove through the index
for e in h.v { … }                  // was 1:null — the record was freed underneath
```

And through the primary it never reached the secondary, which went on reporting an entry
over a record that was gone.

The entry now leaves every collection in the group and its record is freed once, whichever
one you spell the removal through — the same rule adding and clearing already follow. The
alternative, dropping one index entry and leaving the record in the primary, has no
sensible next step: `h.by_k[1] = null` followed by `h.by_k[1] = E{k:1,…}` would remove one
entry and then add to the whole group, leaving the primary with two records under one key
and nothing able to repair it.

Two smaller things had to be right for this to work, and are fixed with it: removing an
entry from the `vector` half of a group always removed the FIRST one regardless of which
you asked for, and removing through the `hash` half leaked the record.

### …and `e#remove` in a loop removes one element, not two

`#remove` inside a `for` loop takes the element out of the group too, and it removes
exactly one:

```loft
struct A { v: vector<E> }
struct B { by_k: hash<E[k]> }       // anywhere in the program
for e in a.v { if e.k == 2 { e#remove; } }
for e in a.v { … }                  // was 1:alpha — it took gamma with it
```

That one is worth reading twice: `struct B` is a different struct, and deleting it made
the same loop correct. A `vector<E>` is stored differently once any keyed collection over
`E` exists, and `#remove` was measuring the elements in the wrong unit for that layout —
so whether the loop worked depended on a declaration somewhere else entirely. The removed
element's record is now freed as well, so a long-lived collection that is filled and
drained no longer grows.

Three more things `#remove` now gets right: it takes the element out of every collection
in the group, the way `coll[key] = null` already did; walking backwards with
`for e in rev(v)` no longer skips the next element (or visits one twice, on a `sorted`);
and on a `sorted` collection that shares its records, `--native` used to remove nothing at
all while the interpreter removed correctly. `v.remove(i)` had the same
wrong-unit problem and is fixed with it.

### Walking a `sorted` collection backwards, or over a range, when it shares its records

Three ways of walking a `sorted<T[k]>` did not work once a keyed collection over the same
element type existed anywhere in the program — which changes how the collection is stored:

```loft
for e in rev(s.a)   { … }       // walked FORWARD, silently
for e in s.a[2..4]  { … }       // visited every element, all values zero
for e in rev(s.a[2..4]) { … }   // crashed
```

All three now answer what the same loop answers on a collection that does *not* share its
records — which is the point: how a collection is stored is not something you asked for,
so it must not change what your loop means. `index` collections were unaffected and are
unchanged.

### Two `index` collections over one element type now say so, instead of crashing later

Declaring two `index` fields with the same key over the same element type in one struct
was accepted, filled fine, and then panicked deep inside the compiler on the first
removal. An index keeps its tree links inside the element's record, so the two fields were
never two indexes — they were one, reached two ways. It is now refused where you write it:

```
error: 'also_by_k' and 'by_k' are both 'index<E[k]>' in the same structure — two indexes
cannot share records, because an index keeps its tree links in a field of the record and
one field of links cannot hold two trees. Give the second route a different kind ('hash'
or 'sorted' over the same records), or index a different key
```

Both cures work today. Two indexes on **different** keys were never affected — that is a
genuinely useful pair (two orders over one record set) and it fills and removes correctly.

### A `sorted` collection emptied entry-by-entry accepts new entries again

Emptying a `sorted<T[k]>` with `coll[key] = null` and then adding to it gave back the entry
you last removed — with its text already freed — and dropped the one you added:

```loft
s.a = [E{k:1,n:"alpha"}, E{k:2,n:"beta"}];
s.a[1] = null; s.a[2] = null;       // now empty
s.a += [E{k:9,n:"zz"}];
for e in s.a { … }                  // was 2:null, not 9:zz
```

Emptying it with `s.a = []` was always fine, and so were `hash` and `index`. Only the
by-removal route reached it, because that is the one that leaves the collection empty while
it still holds its allocation.

### …and the second route is actually filled, for every pair of kinds

Filling either collection is supposed to fill both. For three pairings the second one
never got the elements, and nothing said so:

```loft
struct HI { a: hash<E[k]>, b: index<E[k]> }
z.a = [E{k:1,n:"alpha"}, E{k:2,n:"beta"}];
len(z.b)                            // was 1 — the index kept the first, dropped the rest
```

`sorted` + `sorted` and `vector` + `sorted` stayed empty entirely, and `hash` + `hash`
built the right *number* of entries with every one of them naming the first record — so a
length check passed and every lookup but one missed. A secondary index that silently does
not contain your records is worse than one that fails to build: every lookup through it
answers "not found" for records that are demonstrably there, and a smoke test with a
single element passes.

All of it came from one fact. Every collection in a group finds its elements by record
number, so each element needs a record of its own — and two shapes did not give it one: a
`hash` normally packs its entries together for speed, and a `sorted` stores its elements
inline. Both now switch to one record per element when the collection is part of a group,
which is what the `vector<T>` + `hash<T[k]>` pairing already did. A collection that is
*not* part of a group is unaffected and keeps the faster layout.

One consequence worth knowing if you ever compared behaviour across files: whether a
`sorted<T[k]>` was record-backed used to depend on whether an `index<T[..]>` over the same
element type was declared *anywhere else in the program*, so the same two lines behaved
differently in two files. That is gone — group membership alone decides it.

### …and building the pair with a `{…}` literal fills it too, whichever field you write first

Everything above is about the collections once they exist. Building them in one literal
had its own hole, and which field you happened to write first decided whether you hit it:

```loft
struct S { data: vector<E>, lookup: hash<E[k]> }

a = S { data: [E{k:1,v:10}, E{k:2,v:20}] };              // len(a.lookup) was 0
b = S { data: [E{k:1,v:10}, E{k:2,v:20}], lookup: [] };  // len(b.lookup) was 0
c = S { lookup: [], data: [E{k:1,v:10}, E{k:2,v:20}] };  // len(c.lookup) was 2
```

The records were all there — `a.data[0].k` read `1` — but `a.lookup[1]` answered null,
which is exactly what a key that was never inserted answers. The two spellings of "not
found" are indistinguishable to the caller, so the fault read as missing DATA and sent you
to the insert.

A collection field is a small header, and each one used to be cleared at its own position
in the literal. Since putting a record in through one member also files it under the
others, a member written *after* the one holding the records wiped the index it had just
been given — and a member you left out was cleared later still. The whole group is now
cleared once, up front, before any of it is filled. All three lines above read `2`.

One thing follows from this that is worth knowing. If you fill **two** members in one
literal, you now add to the group **twice**:

```loft
struct HS { by_k: hash<E[k]>, by_v: sorted<E[v]> }
s = HS { by_k: [E{k:1,v:10}], by_v: [E{k:2,v:20}] };
len(s.by_k)                          // 2 — one record set, holding both
```

That is the same thing `s.by_k += …; s.by_v += …` has always done, and it is what "two
routes to one set of records" means. If you wanted two independent collections, give them
different element types — sharing one element type is what makes them a pair.

### A vector of keyed collections says so at the declaration, instead of failing later

`vector<hash<E[k]>>` used to parse. It could not do anything else: putting an element in
by literal was a type error, putting one in from a variable crashed the compiler, and
compiling the program natively failed with an error from `rustc`. Only the "declare it and
never fill it" path worked, and that one silently reported length 0.

It is now refused where you write it, with the shape that does work:

```
a `hash` cannot be a vector ELEMENT — a keyed collection has no element form anything
can write, so `vector<hash<…>>` could only ever be declared and stay empty. Hold it in
a struct and make a vector of THAT: the extra record is what the element would have
been anyway.
```

```loft
struct Box { by_k: hash<E[k]> }
boxes: vector<Box> = [];
boxes += [Box { by_k: [E{k:1, v:10}] }];
boxes[0].by_k[1].v                        // 10
```

`sorted`, `index`, `spatial` and `trie` all say the same thing. Nothing changes for
`vector<vector<T>>`, which was never affected.

### Reading a file straight into a struct field no longer leaks

```loft
b.data = f#read(8) as vector<single>;
```

held on to one store for the rest of the run. Storing any freshly-allocated value into a
vector field did — the assignment builds a hidden temporary to hold the right-hand side,
and that temporary was described as borrowing the struct rather than owning its own
storage, so it was never released. Passing the same value through a variable first was
fine, which is why this looked like a problem with the `as` cast.

### Reading a file works the same whether or not you name the result

```loft
println("{len(f#read(8) as vector<single>)}");     // was 1 — there are two
```

Using a `f#read(…) as vector<T>` on the spot — straight into `len(…)`, a `for … in` loop, a
call argument, or a struct literal — used to disagree with the same read bound to a
variable first. On the interpreter it answered a length one short and started one element
in, so iterating those eight bytes yielded `2.5` alone. With `--native` the same line did
not compile at all, reporting Rust errors against generated code. Both are fixed; a read
now behaves identically bound or unbound, and no longer holds on to a store either way.

The wrong value depended on the rest of the file, which is what made it so unpleasant:
declaring a `vector<single>` anywhere — even on a later line, even for something entirely
unrelated — made the read correct again, and deleting that line made it wrong. So a working
program could start returning wrong numbers because a variable somewhere else was removed.

### Taking an element out of a keyed collection you just built

`return lookup(n)[key]` — reading one record straight out of a `hash`, `index`, `sorted` or
`trie` that a function just returned — handed back a pointer into storage that same
function released on its way out. The record you got was whatever landed there next.

It usually looked fine, because released storage normally still holds its old contents, and
`--native` happened to make a defensive copy that hid it entirely. So the same program was
correct compiled and quietly wrong interpreted.

Every keyed collection is fixed, for every number of key fields, with or without a `??`
fallback — and so are the three shapes around it, which were separate faults with the same
shape:

- Reading through a **field** of what a function returned (`make_bag().items[k]`). The
  record lives in the bag's storage, and nothing named the bag, so nothing copied the
  record out before the bag was released. This one also caught the plain `vector` field on
  both backends.
- Binding what a function returned to a **local** first and reading that. Two things
  released the same storage — the collection's move and the temporary holding it — and the
  second release stole whichever storage had been handed that slot in between. Returning a
  record allocated in exactly that window, which is why the shape looked so narrow.
- Binding an element to a local before returning it (`e = make()[key] ?? d; e`) answered an
  empty record.

`e = make_bag().rows[i]` and `return make().rows` are both correct on both backends now.

### A `sorted` collection that quietly kept nothing

`s[key] = value` on a `sorted<T[k]>` inserted **nothing** — `len(s)` stayed 0 and every
lookup answered its fallback — if any struct anywhere in the program declared an
`index<T[…]>` field over the same element type. The struct did not have to be used, or
even constructed; declaring it was enough, and the collection that broke could be in a
different file.

Declaring that pair switches `sorted` to a different internal representation, and the
insert path did not know about it, so every write went to a lookup that missed. Removal
(`s[key] = null`) already knew; only the insert beside it did not.

### A native library that forgot to wire up a function now says so

If a library's native code exports a function but never registers the glue loft calls it
through, that function is dead — and you only found out when something called it, deep in a
program, possibly long after the library shipped.

loft now reports it when the library loads, naming the library and each affected function,
and tells the author how to generate the wiring so it cannot drift out of step with the
declarations again.

### A field's default now applies when you read JSON into it

A field declared with a default — `height: float = 1.5` — got that default from a struct
literal and not from a `text as Struct` cast, which wrote `0` instead. The same field had
two different "absent" values depending on how the record was made, and a key the document
simply omits is exactly the question a default is there to answer.

A default that is a plain value — `= 1.5`, `= 7`, `= "hi"`, `= true` — is now part of the
type, so it answers a missing key, an explicit `null`, and a struct literal alike. A key
the document actually carries still wins.

A default that has to be *computed* — `= 1 + 2`, `= mk()`, `= [1, 2]` — still applies
only where the record is constructed, because reading JSON does not run your code. If you
need one of those after a cast, put the field in the JSON or assign it afterwards.

### A function returning `T?` no longer leaks what it built

A function whose answer is an optional struct or vector — `fn pick(n) -> Cell?` — leaked
the record it allocated whenever the result was not bound to a variable. Writing the
call inline was enough: as an argument, inside a `??`, in an interpolation, or as a
statement on its own whose answer you did not need. One record per call, so a loop grew
the heap for as long as it ran.

Nothing pointed at it. The run was correct, the value was right, and the only signal was
a store-count warning at exit that a long-running or embedded program never reaches.

Binding the result first was always clean, and that is exactly what the compiler now
writes for you.

### "Native function not loaded" when the library was there all along

A program that calls into a native library could fail with

```
native function not loaded: its library's native cdylib is missing or stale
```

when nothing was missing and nothing was stale — and then succeed on the next run.

It only happened where one process runs more than one program: a debugger or REPL
session that loads a second file, an embedder, a test suite. Each compile recorded which
native functions it had stubbed, but that record was kept per PROCESS rather than per
program, so a second compile replaced the first one's. The first program then wired
nothing, kept its placeholder, and the placeholder is what raised — long after the
compile that caused it, and blaming the library.

The record now belongs to the program it describes. The message stays as it is: when a
cdylib really is missing or stale, that is still what it says.

### An early `return` no longer leaks what that path built

A function that answers a vector, whose LAST expression hands back one of its arguments —
or a field of one — leaked a store for every early `return` that built something fresh:

```loft
fn pick(n: integer, other: vector<integer>) -> vector<integer> {
  if n <= 0 { tmp: vector<integer> = [7, 8, 9]; return tmp; }
  other
}
```

Every answer was correct, which is what made it quiet. The only signal was a store-count
warning at exit, and one per early return — so a caller in a loop leaked once an
iteration, and a long-running or embedded program never sees that warning at all.

A function that answers a vector fills a buffer its caller owns. When the last expression
borrows an argument, only that last expression was being filled in; the early returns
still handed back a vector of their own, which the caller never adopts and nobody frees.
Every `return` in such a function now delivers into the same buffer. The same function
written to end in a call, or in a fresh local, was always clean — which is why this hid
for so long.

### Taking an element out of what a function just returned

A function whose answer is an index into a call — `make(n)[0] ?? Cell {}`, whether it is
the last expression or an explicit `return` — read the fallback for every input, and
crashed with an out-of-bounds index when compiled with `--native`.

The vector the inner call built was mistaken for the buffer the CALLER had allocated for
the result, so the callee cleared a single record as though it were a vector and built
into it; the index that followed then found nothing. A `??` fallback is exactly where a
wrong answer is designed to look plausible, and in a tower-defence dogfood this landed as
every enemy stepping onto the hex it was already standing on, from a three-line function
that reads correctly.

Binding the call to a local first was always right and still is — it just is no longer
the difference between a correct program and a silent one.

### A function that builds a vector and hands it back

`fn cells() -> vector<Cell> { c = [...]; c }` could deliver an EMPTY vector when its
result was used to fill a struct field, while the same function called directly in the
same run answered all 1024 elements. The write that followed then landed out of bounds
without saying so, which showed up as content disappearing from a neighbouring layer
while every write reported success.

The function's own return buffer and a scratch buffer inside its body could end up as the
same slot, and the second use silently retyped the first. Both spellings of building the
vector — a comprehension and an append loop — were affected, and what actually decided it
was how the value was handed back.

### Printing a struct that has a `hash` field

Interpolating a record with a `hash<…>` field — `println("{field}")`, or the message of a
failing assertion — segfaulted the interpreter and exited without a word on `--native`.
So did `to_json()` on the same record, which meant such a record could not be serialised
at all.

The formatter walked the hash with an out-of-date picture of how its entries are stored.
It now renders in key order, like every other collection, and round-trips through JSON:

```
{cells: [{q: 1, r: 2, v: 7}, {q: 3, r: 4, v: 8}], n: 2}
```

The cost of this one was mostly in finding it: an assertion message is evaluated only when
the assertion fails, so a test that should have said what went wrong crashed instead.

### Reading JSON into a struct no longer puts `null` in a field that cannot hold it

A field written plainly — `height: float`, not `height: float?` — is not allowed to be
null, and the compiler will tell you so if you guard it. But parsing JSON into such a
struct put a null there anyway, whenever the JSON said `"height": null`, whenever it
left the key out, and whenever the parse failed outright. The result was a value that
compared `<= x` as true and `> x` as false, so a check like `if height > climb` read a
wall as walkable — the right answer for the wrong reason. Write `?? 0.0` to defend it
and the compiler told you the guard was redundant.

Such a field now reads as its type's zero, and only a field you wrote `float?` /
`integer?` can be null. Ranged fields (`u8`, `u16`, `i32`) always behaved this way,
which is what made it look like a quirk of `float` and `integer`.

When a parse fails, `#errors` is what says so; the value is no longer a second, quieter
signal for the same thing.

One visible consequence: printing a struct skips its null fields, so fields that were
wrongly null used to be missing from the output and now appear as `0`. Printing a parsed
struct therefore fills it in rather than echoing what you fed it — and what it prints
reads back as itself.

Text fields follow the same rule now: a plain `text` the JSON leaves out reads as the
empty string, not as the one-character null. Write `text?` when "the document did not say"
has to be tellable from "the document said nothing much". The suite's own assertions were
the demonstration — `assert(!user.name, "missing name is null")` passed only because of
this, on a line where the compiler said it never could.

### A vector of narrow integers can be built by a comprehension

`[for i in 0..n { i as i32 }]` returned instantly at twelve elements and never returned
at thirteen. Each element was written eight bytes wide into a four-byte slot, so it
overwrote its neighbour, and past the initial allocation the write reached the vector's
own length — after which the append never finished.

Every narrow width was affected (`i8`, `u8`, `i16`, `u16`, `i32`, `u32`), just at
different sizes. Two things hid it: `vector<integer>` is genuinely eight bytes wide, so
it was always fine, and the `+=` append loop already wrote the right width, so the
obvious workaround worked and the comprehension looked like the odd one out.

### Parsing JSON into a struct or a vector works wherever you write it

`file(path).content() as vector<Row>` as a function's last expression answered an EMPTY
vector when compiled with `--native` — no error, just nothing, which every caller read
as "the file was empty". The same cast into a plain struct crashed the interpreter
outright, and refused to compile at all on `--native`.

The cast builds a new value out of the text it reads, but it was recorded as if it were
a *view into* that text. Anything borrowed has to be handled specially on the way out of
a function, and that handling is what lost — or corrupted — the result. What you got
depended only on where the text came from, which is why passing a filename worked and
passing the file's contents did not.

### An unknown function says its own name again

Calling a function that does not exist, and then reading a tuple out of the result, used
to report this and nothing else:

```
error: Expect token ;
  --> app.loft:3:18
  |
3 |     first = pair.0;
  |                   ^
```

The line it points at is correct as written; the mistake is on the line above. Across a
library boundary — one missing `use` — every file in the package went red this way and
nothing named the import. Now the call names itself, with a spelling suggestion where
there is one.

The same gap also rejected code that was always valid: a function declared *later* in
the file returning a tuple could not have its result tuple-accessed at all.

### Redefining a stdlib function says so once, and says where

Naming your own function after one the standard library already provides is refused —
but for some names the refusal came with a second error that was not real:

```
error: Cannot redefine 'sum'
error: Syntax error: unexpected '->'      ← there is nothing wrong with the `->`
```

Now there is one message, and it points at the function you collided with:

```
error: Cannot redefine 'sum' (already defined at default/01_code.loft:1657:53)
```

### Reading a tuple out of a vector is now as cheap as reading a struct

`v[i]` on a `vector<(float, float, float)>` was about **fourteen times** slower than
the same read on a vector of structs — enough that rewriting a mesh generator to use
tuples made it *slower* overall, even though the arithmetic got much faster. Every such
read was quietly allocating a scratch record, copying the element into it, and throwing
it away again. It now reads the element where it already lives: **379 ms → 12 ms** on
the reporter's benchmark, against 11 ms for the struct version.

The same mistake had a sharper edge. If you passed a `vector<(…)>` to a function, read
an element from it, and called that function twice, the first call could free the
vector's storage out from under the caller — after which the second call appended into
whatever had taken its place. On the interpreter that ended in a crash naming a record
of "-99 words"; compiled with `--native` it did not complain at all. Both are fixed.

### When a value might be null, the error now tells you something that works

`guess = (guess + x / guess) / 2.0` was refused, correctly: a variable divisor can be
zero, so the division might be null and `guess` cannot hold null. But the error
suggested casting with `as` — and the cast is refused for exactly the same reason, and
casting to `float?` instead came straight back to the first error. Following the
compiler's advice went in a circle.

It now names the cures that work:

```loft
guess = (guess + (x / guess)?) / 2.0;   // `?` — the type's default when null
guess = (guess + (x / guess ?? 0.0)) / 2.0;   // or your own fallback
```

### A big generated file compiles in a second, not a quarter of an hour

A program holding one long vector literal took time proportional to the *square* of
its length. A generated terrain file — a single 86 400-element `vector<integer>` —
took **over 13 minutes**, at 99 % CPU, printing nothing. Nothing was wrong with it;
it compiles correctly if you wait. But nothing says *"still working"* either, so it
reads as a hang, and five build targets that imported it simply stopped being run.

It now takes **under a second**, and the time grows with the length of the literal
rather than its square.

If you split a generated file into chunks to work around this, you can stop: the
cost was never per-literal, so chunking one function into several literals did not
help anyway.

### Every run starts in half the time

Running a loft file has a fixed cost before your program does anything, and you pay it
on every single run — which is the whole story for the edit-rerun loop, or a script you
invoke in a sweep a few hundred times.

Most of that cost was work with no result. The compiler consults a handful of small
tables while it checks your program, and each is decided entirely by the program's own
definitions, so each is the same answer every time. They were being recomputed for
every question asked — thousands of times per run, each one re-reading every definition
there is. A `println`-sized program rebuilt them **9 000 times**.

They are now worked out once. A run that hits the startup cache went from **18 ms to
9 ms**; one that does not, from **54 ms to 30 ms**. Nothing about your program changes —
the compiled result is byte-for-byte what it was.

### A library adding a function no longer takes a word away from you

If a library you use gained a `pub fn turn`, then `turn = 0` stopped compiling
anywhere in your program — a break that arrived on someone else's release, that
nothing announced, and that you could not prepare for. One package doing this took a
consumer's whole test gate red across 109 rows, on a commit that consumer never made.
Every short verb a library exports — `turn`, `step`, `run`, `wait`, `next`, `open`,
`send` — was a word its users could not name a variable.

A local may now carry a function's name, and the function is still there to call:

```loft
chr = 65;                  // a local, not an error
println("{chr(chr)}");     // …and this still calls the function → "A"
```

The parentheses are what pick between the two. This was already true of a parameter, a
`for` variable and a struct field — `fn go(chr: integer) { chr(chr + 1) }` has always
compiled — so what changed is that plain assignment, the typed local `chr: integer = 65`
and a tuple-destructuring element now agree with them instead of refusing.

Shadowing a name you actually rely on is still worth avoiding. It is now your call
rather than a library's.

### A page can save its work

A loft program exported with `--html` could draw, play audio, talk over a
WebSocket — and could not write a file. Every file call compiled and every one of
them quietly answered as if the file were not there, so a drawing editor in a page
looked like it saved and stored nothing. Finding that out meant grepping the
emitted page for `fs_`.

A page now has a filesystem, and it answers exactly what the interpreter and
`--native` answer for the same program:

```loft
fn main() {
  w = file("world.hxw");
  w += render_world();
  println("saved {file("world.hxw")#size} bytes");
}
```

`file(p)` with `#size` / `#next` / `#read(n)` / `+=`, `read_bytes` /
`write_bytes`, `delete` / `move` / `mkdir` / `mkdir_all` / `list_dir` / `is_dir`
/ `is_file` / `exists` — the whole surface.

It is the *page's* filesystem, not the visitor's disk. A browser cannot read
`/home/you/data.csv`, and nothing here pretends otherwise. What the page gets is
an immutable **base tree** you supply, plus every write it makes, kept in
`localStorage`:

```html
<script>
  loftBaseFS = { "/data/parts/tree.obj": "...", "/data/parts/rock.obj": "..." };
</script>
```

Reads take your writes first and fall back to the base tree, so closing the tab
keeps the user's work and `resetToBase()` throws it away. Set
`loftFSPersist = false` if you would rather it lasted only as long as the tab.

A program that only stores still gets the small engine-less page — the
filesystem does not drag a WebGL2 shim in with it.

### A vocabulary you ship, not one you download

A `trie<T[k]>` can already be read a page at a time — `store_load_prefix(local,
"vocab.store", "kerk", 20)` fetches what the prefix walk touches instead of the
whole file. But the records it returns sat wherever they were INSERTED, so
answering 20 of them meant 20 scattered reads, and most of the saving went back.

`store_persist_copy` writes the image with each record in its collection's own
order — key order for a trie — so one prefix is one run. On a 74,692-word
vocabulary, one 20-record query:

| | requests | fetched |
|---|---|---|
| a bound image | 19.9 | 1.28 MB |
| `store_persist_copy` | **4.9** | **0.32 MB** |
| downloading it whole | 1 | 5.17 MB |

```loft
words: trie<Word[w]> = []
for w in vocabulary() { words += [Word { w: w }] }
store_persist_copy(words, "vocab.store")   // ship this file
```

It is a second call rather than a change to `store_persist_bind` because binding
promises your references stay valid, and in a store a record's number *is* its
position — so the promise and the layout are the same thing. This writes a
rebuilt copy and leaves your collection untouched: nothing moves, every reference
still reads, and the file is not bound, so later writes do not reach it. Use it
when the data is final; keep `store_persist_bind` for a store you go on writing.

### A generator's memory follows what it is writing, not what it has written

Binding a store to a file first already keeps a big build small — the file is the
arena, and file-backed pages can be reclaimed where ordinary memory cannot. But the
kernel only works out which pages are finished by evicting some wrong ones first, and
a generator streaming a country's worth of data pays for every wrong guess.

`store_release(collection)` says it outright: *everything I have written so far is
finished*. It starts writing that out to the file and stops holding it in memory.

```loft
tiles: hash<TTile[tkey]> = []
store_persist_bind(tiles, "tiles.store")   // bind FIRST — the file is the arena
for cell in cells {
  // …fill the tile…
  store_release(tiles)                     // this one is done
}
```

On a 20 000-record build, calling it after every record: peak memory **44.3 MB → 2.2
MB**, and the wall clock does not move. Nothing about your data changes — no record
moves, nothing is freed, and a reference you were already holding still reads the same
value. Reading a released record just fetches it back from the file. So it is a hint:
call it too often and you lose a little speed, never an answer.

It pays when you write **in key order** and do not go back. A build that keeps many
records open at once leaves the store scattered with gaps that the allocator keeps
re-reading, and the same call then gives back nothing at all. If your generator streams
in cell order this is close to free — and if it does not, this is a good reason to sort
it first.

It is not `store_reclaim`: that hands back the file's unused tail and changes its size,
while this changes only what is held in memory.

### BLAS, LAPACK and any Fortran routine now bind through `#c`

A `vector` reaching C used to be a pointer **and** a count, always. That is right for
a C library written for loft, and wrong for every numeric library there is: Fortran
passes each argument by reference, so a BLAS routine takes a list of bare pointers and
learns the length from a separate `n`. Neither way of writing the declaration worked —
the honest one was refused for arity, and the one loft accepted handed each count to
the callee where it expected the next pointer.

**The C signature now decides.** Write the signature the header shows you and the count
appears exactly where the header puts one:

```loft
pub fn dgemm(transa: text, transb: text, m: vector<integer>, n: vector<integer>,
             k: vector<integer>, alpha: vector<float>, a: vector<float>,
             lda: vector<integer>, b: vector<float>, ldb: vector<integer>,
             beta: vector<float>, c: vector<float>, ldc: vector<integer>);
#c "dgemm_" "void(const char*, const char*, const int64_t*, const int64_t*, const int64_t*, const double*, const double*, const int64_t*, const double*, const int64_t*, const double*, double*, const int64_t*)"
```

Nothing is copied at the boundary — C writes its result straight into your vector — and
a Fortran argument list costs one slot per argument, so even LAPACK's largest drivers
fit without a shim. Existing declarations are unaffected: a signature that names a count
still gets one.

This is measured against **real OpenBLAS** — `daxpy_`, `dgemm_`, `dgesv_`, `ddot_` and
`dnrm2_` as the library exports them — on both backends, against a C program computing
the same answers.

**A routine that returns a `double` binds too.** The level-1 BLAS functions answer by
value (`ddot_`, `dnrm2_`, `dasum_`, and LAPACK's `dlange_`), and they used to be refused
with advice to write an ANSI-C shim for each one:

```loft
pub fn ddot(n: vector<i32>, x: vector<float>, incx: vector<i32>,
            y: vector<float>, incy: vector<i32>) -> float;
#c "ddot_" "double(const int*, const double*, const int*, const double*, const int*)"
```

A `double` comes back as `float` and a C `float` as `single`. Passing a float *into* C
by value is still refused, and still wants the 1-element-vector idiom — Fortran passes
everything by reference, so numeric bindings never need it.

**And the element type now has to match the C header.** A `vector` reaches C as a pointer
into loft's own element bytes, so `vector<integer>` (8-byte elements) against a
`const int *` was C reading every element from the wrong offset — and where C writes,
straight past the end of your vector. Both used to run to completion with wrong numbers.
The declaration is now refused, naming both widths:

```
parameter 5 is `vector<integer>` — 8-byte integer elements — but C parameter 5 is
`int *`, striding 4 bytes, so C reads every element after the first from the wrong
offset — and where C writes, past the end of the vector.
```

Write the element type the C header spells (`vector<i32>` for `int *`, `vector<float>`
for `double *`), or `void *` in C if the bytes really are opaque. **Note for BLAS
specifically:** the usual Linux build is LP64, so Fortran `INTEGER` is `int`, not
`int64_t` — and that is one thing loft cannot check for you, because both builds export
the same symbol names.

**Libraries that keep your buffer** — FFTW's plan/execute split, zlib's `z_stream`,
`sqlite3_bind_text(…, SQLITE_STATIC)` — bind by letting C own the memory. Allocate on
the C side, hold the pointer as an `integer`, and copy in and out with `memcpy` (libc,
so no shim and no `[c] libs` entry):

```loft
inp = fftw_malloc(n * 16);
p = plan_dft_1d(n, inp, outp, -1, 64);
load(inp, src, n * 16);      // #c "memcpy" "void*(void*, const void*, size_t)"
execute(p);
```

Handing such a library a loft `vector` instead is a use-after-free — loft frees the
vector at its last use, which is the call that handed the pointer over, and C reads
whatever took its place. For FFTW the C-owned form is what its own documentation
recommends anyway, since `fftw_malloc` is where the SIMD alignment comes from.

### Reflection can now read a value, not only a type

`type_of` tells you a record has a `text` at byte 16. `field_value` reads what is
actually there:

```loft
t = type_of(row);
for f in t.fields {
  v = field_value(row, f.position);
  if v.is_null { println("{f.name} is null") }
  else if v.kind == TextKind { println("{f.name}={v.t}") }
  else { println("{f.name}={v.i}") }
}
```

That is the half a generic serialiser or an ORM was missing — walking a value
without naming a single field. A field inside an inline struct is reached with a
path, `field_value(doc, [8, 0])` for `doc.origin.x`, because a nested record
reports its fields relative to itself. The offsets are walked one step at a time
and never added up: each step has to BEGIN a field of the type it is read
against, which is what keeps this a field read rather than a pointer.

Three answers stay apart, because code that confused them would write the wrong
row: nothing begins at that position, something begins there with no single value
to read (a vector, a keyed collection, a nested record), and the scalar holds
`null` — which is not `""`, `0` or `false`. Inside a generic body it is a compile
error rather than an empty answer, since an empty answer there is a row with no
columns.

### A hash costs a third less memory, and fills faster

`hash<T[key]>` used to give every entry a store record of its own — a header word each,
plus the allocator's rounding. Its entries now sit packed at a fixed stride in an arena
the collection owns:

| 1M integer keys | before | after |
|---|---|---|
| filling it (pre-sized) | 330 ms | **258 ms** |
| bytes per entry | 27.7 | **18.6** |
| store records for 2000 entries | ~2000 | **9** |

Lookups are unchanged. That is worth saying plainly, because the change was designed
expecting them to get faster: a lookup reads two random places — the bucket, then the
entry — and packing the entries moves where the second one lands without making it any
less of a cache miss. Density pays when you read things near each other, and a hash
lookup never does.

Nothing about your code changes. A store file written by an older loft is **refused**
rather than misread, because entries live somewhere new inside it; re-write it with this
version to load it again.

Building it also turned up an older bug worth naming, because it could lose data
silently: after a `for` loop over a keyed collection finished, the little scratch it
had used could be handed back twice, and the second time it might read whatever had
since taken its place — occasionally deciding to throw away the whole store the
collection lived in. A long-running program that iterated a collection and then kept
using it could find it empty, with nothing reported. That is fixed.

### Reading a binary file as text says so now

`file(p).content()` returns **null** when there is no text to read — the file is
missing, the path is a directory, or the bytes are not valid UTF-8:

```loft
write_bytes("logo.png", bytes);
c = file("logo.png").content();     // null — those bytes are not text
d = file("empty.txt").content();    // "" — that file really is empty
```

It used to answer `""` for all of them, which is the same thing an empty file
says. That does not just lose information, it inverts tests: a check of the shape
*"write bytes, read them back, compare"* **passed** on binary data, because both
sides were `""`. Reading the file was never the problem — asking for it as text
was. `read_bytes(path)` reads it exactly and round-trips with `write_bytes`.

Add `?? ""` where the distinction does not matter. The stderr warning that names
both readers now appears under `--native` too; it used to be printed only by the
interpreter, so the compiled build read binary in silence.

### git, as a library you call rather than a command you run

loft does not have `run(cmd, args)` and is not getting one: it hands back bytes
and an exit status, and every caller then re-parses text loft already knows how
to type. So the command lives inside a library instead:

```loft
use git;
for c in log(20) { println("{c.sha} {c.date} {c.subject}"); }
for f in changed("main") { println("{f.status} {f.path}"); }
```

`lib/git` answers `vector<Commit>`, `vector<Change>` and `vector<Stat>` — typed
values, not lines to split. It runs in a worker process, so the one library in
the tree that starts an external program is contained. And nothing composes a
command line: the library names a question and loft builds the command, so a
branch name or a path cannot turn into an option. Reading a repository needs the
`git#read` capability, separately from reading files.

The first thing it replaced is `tools/viewer/refresh.sh` — 135 lines of bash that
existed only because loft could not call git, and the review dashboard's
dependency on `jq` along with it. It also fixed a bug on the way: the bash split
`git log` output on tabs, and a commit subject may contain one.

The second was the tracker indexer, which used to walk a hard-coded list of
source directories minus a hand-written list of names that mean "ignored"
(`target`, `node_modules`, `pkg`…). It asks git now. That list had drifted both
ways: four tracked source trees were never indexed at all, and a leftover test
scratch directory was.

### A library can run in its own process, and you cannot tell from the code

A library adds one line to its own `loft.toml`:

```toml
[library]
placement = "process"
```

and its consumers do not change — the same `use`, the same typed calls, the same
values back. What changes is containment: a crash inside the library ends the
call as a loft error instead of taking the program's data with it.

Structs and vectors cross too, in both directions and at any depth — a `text`
field, a struct inside a struct, `vector<text>`, `vector<vector<T>>`. They are
not encoded into some second format on the way; they cross as themselves, in a
store both processes map. That is why a bigger value is not proportionally more
expensive to pass: a sixteen-element vector costs a fifth of a microsecond more
than a two-field struct, and a four-thousand-element one adds nothing you can
measure.

Passing by reference keeps meaning what it means. A library function that writes
to a struct parameter, or appends to a vector one, changes the caller's
value — placed or not. Passing the same value twice stays one value. And where
you have written `const` on a parameter, the crossing knows the library cannot
have changed it and skips carrying it home — about a tenth off a call taking a
twenty-thousand-element vector, for a word you were probably writing anyway.

If the library crashes, the call ends as an ordinary loft error naming the
library, and your own data is checked before you are told — not left to the
argument that it must be fine.

Or on another machine — `placement = "remote"`, with
`loft --lib-server <host:port> <library>` where it should run and
`LOFT_REMOTE_<NAME>=<host:port>` where it is called from. Still the same source,
still the same values; a `vector<Order>` goes on the socket as its own bytes
rather than as an encoding of itself. A library with nowhere to run refuses and
says which variable to set, rather than quietly running here on the wrong data.

A call that leaves the process costs around a microsecond, and one that leaves
the machine around 25 — almost all of it the round trip, not what you passed. So
this is for libraries you call to do real work, not for a getter inside a loop.
It is Linux only, and it does not apply under `--native`, which compiles the
library into your binary; in both cases the library simply runs in-process, which
is the same program without the isolation. Set `LOFT_REQUIRE_PLACEMENT=1` if you
would rather be told than quietly lose it.

`--lib-server` serves exactly the library you name and nothing else, but it is
not authenticated and not a sandbox — bind it where only what should reach it
can.

The engine host went through this first: its sockets, clients and event queue now
run in a worker if you ask them to, and a browser on the other end cannot tell.
Two things came out of doing it that apply to any library you want to place —
make the native private and let the public name be a wrapper over it, and give
the surface a call that answers a whole value instead of a cursor you step. Both
are better in-process too, which is usually how you know.

### A library whose native build cannot be used runs interpreted

`use <lib>` compiles a library to a native cdylib behind your back, and the deal
has always been that anything it cannot compile simply interprets. One case broke
the deal: a cdylib that **built** but that this run could not dispatch through —
linked against a different loft build, missing a system library, or replaced by
another `loft` running at the same moment — took the program down at the first
call to it, with the loft version of the function sitting right there in memory.

It now checks that it can actually reach each function before routing calls to
it, so anything it cannot reach interprets, with the same results. Running
several `loft` programs at once is no longer a way to lose one of them. You get
one line per library saying what fell back and that it costs only speed;
`LOFT_REQUIRE_NATIVE=1` turns that into a refusal instead, and
`LOFT_NO_NATIVE_LIBS=1` (now in `--help`) opts out of the whole mechanism.

The same runs turned up a second way to lose a library: loft keeps only the
eight most recent build artifacts per package, and it was counting the small
C shim a `[c] shim = "…"` package builds beside them. That shim is built once
and never again, so it was always the oldest file — and the first deleted, which
took every `#c` function in the package with it. Housekeeping now only tidies up
after itself.

### `loft update` reads loft.toml, not just loft.lock

Adding a dependency to `[dependencies]` and running `loft update` now locks it.
Before, `update` walked the lockfile alone, so a package the manifest had gained
was never looked up — and the summary counted lock entries, so it announced `all
1 packages up-to-date` with two declared. The lock silently kept lagging the
manifest, which is precisely what a lockfile exists to prevent.

`loft update --check` fails when the lock does not describe the manifest, so CI
catches the gap; a declared package that cannot be resolved at all is named
rather than skipped; and with no lockfile yet, `loft update` writes one.

### Words, and the prefix you actually wanted

`trie<T[k]>` keys a collection on one **text** field and answers what no other
kind could:

```loft
words: trie<Word[w]> = [];
words += [Word { w: "kerk" }, Word { w: "kerkweg" }, Word { w: "lonneker" }];

for x in words["kerk"..] { … }      // kerk, kerkweg — in key order
for x in words["kerk"..:20] { … }   // the first 20 of them
```

The prefix IS the query. Doing this on a `sorted` means inventing a successor
string — `words["kerk".."kerl"]` — which you have to construct, which is easy to
get wrong at a byte boundary, and which asks for a key *interval* rather than a
prefix. So loft refuses `t[a..b]` on a trie and tells you `sorted` is the kind
that answers an interval.

It also shares everything you already know: `+=`, `for` iteration (key order, no
sort), `.len()`, and `t["kerk"]` for the one record — `null` when absent, never a
neighbour.

And it does not have to be in memory. A persisted trie is read **a page at a
time**, so a phone typing one letter reads a few kilobytes instead of the whole
vocabulary:

```loft
words: trie<Word[w]> = [];
store_load_prefix(words, "https://…/vocab.store", "kerk", 20);   // ~4 pages
```

`store_load_key_text` answers one key the same way, and `store_bind_lazy` accepts
a trie image, so a lookup that misses simply fetches. The count is what makes it
worth having: the pages a query touches depend entirely on where the tree's nodes
sit in the file, so persisting now writes them in a cache-oblivious order — which
took one prefix query from 27 pages to under 3. The limit caps the *walk*, not
just the answer: asking for 20 of 459 matches reads 20 records' worth of pages.

And the mistake that prompted it now gets caught. `spatial<Word[w]>` on a text
key used to compile, count correctly, and then answer `null` for a key you had
just inserted — indistinguishable from "not found" wherever you called it. It is
refused at the declaration now, and the message points at `trie`. The mirror too:
a numeric key under `trie` points back at `spatial`, or at `sorted` / `index` for
an order on a number.

### An `i8`, `i16` or `limit(...)` key finds its record too

The last of the key widths that could be stored but not looked up. A collection
keyed on `i8`, `i16`, or `integer limit(min, max)` with a non-zero minimum
accepted every insert and counted them all, and then found none of them again:

```loft
prices: hash<Price[at]> = [];
prices += Price { at: 120, name: "a" };   // at: integer limit(100, 300)
prices[120]                               // was null — now the record you stored
```

Those widths store a value as `val - min` to save space, and the key was being
read back without adding the `min` again, so the two sides differed by exactly
that amount and never matched.

Two more things travelled with it. A `u16` key of 32768 or more came back
negative, so it too was unfindable — the same read, sign-extended. And a
collection keyed on any of these could be built and counted but never walked:
under `--native` a `sorted` iterated in the wrong order and a ranged scan came
back empty, while the interpreter stopped with `Unknown key type`.

As before, nothing about the stored data was wrong, only the reading of the key,
so an existing collection starts answering correctly as soon as you re-run.

### A variant satisfies the interface its enum satisfies

Passing a struct-enum variant to a function with an interface bound accepted the
call and then returned an empty value — `""` from a text method, `0` from an
integer one — with nothing said. Under `--native` it stopped with
`not yet implemented`.

```loft
x = AsA { a: A { nm: "ada" } };   // x is the VARIANT AsA, not the enum Any
c1(x)                             // was "" — now "ada"
```

Calling the method directly, `x.one()`, always worked and reached the method
declared on the enum. Now the generic reaches the same one. A variant that
declares its own version of the method still gets its own — the enum's is only
the fallback, exactly as on the direct call.

The workaround, annotating the binding with the enum type
(`x: Any = AsA { … }`), keeps working and is still worth writing where you mean
it; it is no longer required.

### A `float` key finds the record you stored under it

A `hash`, `sorted` or `index` keyed on a `float` or `single` field accepted every
insert, counted them all, and then found almost none of them again — and a `sorted`
kept only the last one. The key was being read one byte at a time, so `0.5`, `1.5`
and `2.0` were all the same key:

```loft
prices: sorted<Price[at]> = [];
prices += Price { at: 0.5, name: "a" };
prices += Price { at: 1.5, name: "b" };
prices += Price { at: 2.5, name: "c" };
len(prices)        // was 1 — now 3
prices[1.5]        // was null — now the record you stored
```

Nothing about the stored data was wrong; only the reading of the key. So an
existing collection starts answering correctly as soon as you re-run — there is
nothing to rebuild.

### A `u8` or `i32` key works under `--native` too

The same story on one backend only: a collection keyed on a sized integer
(`u8`, `u16`, `i32`, `u32`) looked up correctly under the interpreter and missed
every record under `--native`, where a `hash` answered "not found" and a `sorted`
answered a record whose fields all read `null`. Both backends now build the
lookup key the same way.

The remaining shifted widths — `i8`, `i16`, and `integer limit(min, max)` with a
non-zero minimum — are fixed too; see above.

### Inserting into a keyed collection is a little under twice as fast

`collection += Item { … }` used to build the item in a scratch record, then copy
that record into the collection and free the scratch — one allocation and one
deep copy per insert, for a value that was freshly written and had nowhere else
to be. It is now written straight into the collection's own slot. A million
inserts of a two-field record went from 933 ms to 505 ms.

Nothing changes about what you write. `collection += existing_item` still copies,
because there the item genuinely exists elsewhere.

Looking a key up got about a fifth faster too, on both backends — the work of
deciding *how* to compare a key is now done once per lookup instead of once per
record examined.

### `reserve(h, n)` for a hash you know the size of

`reserve` already gave a vector room for `n` elements. It now takes a `hash` as
well, where it sizes the bucket table:

```loft
cache: hash<Entry[key]> = [];
reserve(cache, expected_rows);
for row in rows { cache += Entry { key: row.id, value: row.value }; }
```

A hash rebuilds its whole table each time it outgrows one — filling a
million-entry hash rebuilds it seventeen times, re-placing every entry it already
holds. Saying the size up front skips all of that: a million inserts went from
618 ms to 352 ms, and the finished table came out **half the size** (10.2 MB →
5.3 MB), because growing doubles past what it needed while reserving asks for
exactly what you said.

Same promise as the vector form: it changes capacity and nothing else — not
`len(h)`, not the records, not which keys are found. Guessing low just means
growth resumes from there, and reserving a hash that already holds entries is
safe. `sorted`, `index`, `spatial` and `trie` have no capacity to set, and say so
if you ask.

### A collection can fetch what it is asked for

Bind a collection to a source and stop writing a loading step. A lookup that misses
fetches exactly that one record and keeps it, so the next lookup for the same key is
an ordinary read:

```loft
persons: hash<Person[id]> = [];
store_bind_lazy(persons, "sqlite:people.db");

p = persons[42];        // one SELECT, one row
q = persons[42];        // never leaves the process
```

There is no cache to manage, because the collection *is* the cache. The source can
be a `.store` image, an `http(s)://` URL served with Range, or a real SQLite
database — and for the database nothing has to be written down: the table, the
columns and the `WHERE` are all derived from the collection's own type. loft binds
to tables that already exist, reads only, and refuses a binding it cannot turn into
a query rather than serving it wrongly.

Traversal is the point. Reaching the same person by a key lookup, by
`store_lazy_query(persons, "name LIKE 'Ada%'")`, and by walking from their employer
gives you the **same record** — identity falls out of the collection, so there is no
identity map to keep in step.

Two things stay honest on purpose. `len` is the count of what you have fetched, not
of what the table holds, and iteration walks the same. And a fetch that could not
reach the source never answers `null`: `store_lazy_error` says why, and
`store_lazy_faults` keeps counting until you acknowledge it — so a traversal that
lost data cannot report itself healthy.

That last promise had a hole, and a refused binding fell through it. A `.store`
image is read a page at a time, which only a `hash` supports — so binding a
`trie`, `sorted`, `index` or `spatial` to one could never work. It used to answer
`true` anyway, then `null` at every lookup, with `store_lazy_error` empty (whose
documented meaning is *"reachable, genuinely no such key"*) and zero faults. A
search box bound to a source it could not page showed "no results" forever, in
perfect health.

```loft
if !store_bind_lazy(words, "vocab.store") {
  store_load(words, "vocab.store");     // whole-image, and it carries every kind
}
```

`store_bind_lazy` now answers `false` for a kind it can never serve — at the call
that is wrong, not at some later lookup, because the kind is known without reading
anything. The refusals it can only learn while fetching (a foreign layout, an entry
holding a `vector<text>`) were equally silent and now reach `store_lazy_error` too.
An unreachable source still reports its own connection error, and a binding that
works still says nothing at all.

**A database loft has no built-in driver for is served by a driver you write**, in
loft — and a program may now have one per collection type:

```loft
fn lazy_fetch(coll: hash<Person[id]>, source: text,
              key_int: integer, key_text: text) -> integer { … }
fn lazy_fetch_orders(coll: hash<Order[id]>, source: text,
                     key_int: integer, key_text: text) -> integer { … }
```

The name after `lazy_fetch_` is yours; what a driver serves is read from its
collection parameter. That matters beyond convenience: with one driver per
program, a *second* lazily-bound collection was filled by the first one's driver
whatever it was written for, so a `Person` landed in a `hash<Order[id]>` and came
back out as an `Order` — a record that looks like data and is not. A collection
whose type has no driver now says so, naming the type, and no driver runs for it.

Helpers may share the prefix: past the exact name `lazy_fetch`, a function only
counts as a driver if it takes a keyed collection first — so `lazy_fetch_row(n)`
is just a function.

### An enum works above the line that declares it

Order stopped mattering for enums, the way it already did not matter for functions
and structs:

```loft
fn probe() -> text { c = Colour.Green; return "{c}"; }
enum Colour { Red, Green }
```

That used to be `Unknown variable`, and across two files in a package it was
`Unknown type null — did you mean 'JNull'?` — naming a type and a suggestion the
author never wrote, because an unresolved name was being handed on as a resolved
type of `null` instead of as "not known yet".

Underneath it was something worse, and quieter. An enum a module names before the
importer declares it is reached through a shared definition, and that definition was
never getting a runtime type — so every variant of it rendered as `unknown`. The
same gap gave the enum zero width at layout time, which meant a struct field
declared *after* an enum-typed field lost its position entirely:

```loft
struct Sess { s_a: integer, s_c: Colour, s_b: integer }   // s_b had no position
```

Both are fixed, and the enum keeps its identity: it compares, matches and renders as
the variant you wrote, on both backends.

### Two libraries can no longer both answer a bare name

If `use hex_world;` and `use hex_voxel;` each export a `Chunk`, writing bare
`Chunk` used to bind to whichever was imported **first** — so swapping the two
`use` lines, and changing nothing else, changed what the source meant. A struct
gave itself away eventually (`Unknown field Chunk.ck_cells`, naming the struct you
did not mean); a shared function or constant did not, because both orders compiled
and ran and simply answered differently.

Now it is an error that names both:

```
error: `Chunk` is declared by more than one package here —
       write hex_voxel::Chunk or hex_world::Chunk to say which
```

It is reported where you write the bare name, not at the `use` line, so two
libraries sharing a name your program never writes bare keeps working. Qualifying
always works, and your own definition still shadows both.

### Advice that no longer sends you to an import you already wrote

Calling a function loft cannot find used to suggest the package that publishes it
— even when your build had already resolved a *different* package of the same
name, from `--lib`. The advice was to add an import that was on line two, and
following it changed nothing. Now that case says what is actually wrong: the
resolved package does not have the function and the published one does, so these
are two different packages sharing a name.

### Using a type no longer depends on having written its name down

Inside a package, a module could name a type its entry declares later only where the
name appeared in a *declaration*. The same type in an expression was rejected — so
`r: Roofs = Roofs { ... }` compiled and `r = Roofs { ... }` did not, and adding the
annotation was the fix for an error that never mentioned it. Constructions, vector
literals, `for` loops over them, `sizeof(T)` and `type` aliases all work now.

And one mistake gives one error again. An error inside a module used to abandon the
file that was waiting on it, so the types *that* file declared quietly vanished and
the run added a second error saying one of them was undefined — pointing at a line
where the declaration was plainly visible.

### A field can name a type from a module that loads later

Inside a package, a struct field whose type is declared in a module the package
loads *after* the one that names it was left out of that struct's storage. The
field could be written, and the write landed outside the record — in whatever
record happened to sit next to it. That is why it read as random: the same program
gave a crash on one run, a runaway allocation on the next, and a clean pass on the
third, and the failure never pointed at the field.

Only the load order decided it, so the same code was correct or corrupt depending
on which module `use`d which. It is now correct either way — including when the
field is a `vector<T>`, a `T?`, or a struct that itself holds one.

### A C binding says what it does on wasm

A library bound straight to a C library (`#c`) cannot work in a browser or in a
wasm module: there is no way to open a shared library there. That used to be
discovered late and badly — one build linked against the wasm sysroot's own libc
and then crashed at the call, another printed a page of Rust errors naming loft's
internals. Now both wasm targets say it once, in a sentence:

```
error: loft: `client_info` is bound to the C symbol 'mysql_get_client_info' with #c
       (package `mariadb`), and the wasm (wasip2) target has no C ABI to reach it —
       a wasm module cannot open a shared library. …
```

Only a call is refused, so a library may declare `#c` bindings and still build for
wasm as long as the wasm program does not reach one. And
`c_library_available("…")` — the question to ask before calling into an optional
backend — now compiles there too, answering `false`.

### A sandboxed script cannot call C on a capability alone

Granting a sandboxed script a capability such as `db#read` used to let it through
to a `#c` binding, and from there into arbitrary C. A capability describes what
data a script may touch; it cannot describe "and any machine code may run here".
That second question has always had its own answer — `native_ffi` — and C bindings
are now gated by it, exactly like Rust ones. Allow-listing a whole library still
admits it: that is you vetting the library.

### `store_verify` on a collection inside a struct

`store_verify(firm.people)` reported a corruption that was not there — it read the
collection's root as if it were the wrapping struct. Verifying the struct itself
was always right, which is what made the false alarm convincing. Both now report
what is true.

### Reflection knows which fields can be null

`type_of` and `type_named` now report `nullable` on every field, so a generated
schema can carry the constraint:

```loft
for f in t.fields {
  col = "{f.name} {sql_type(f.kind)}";
  if !f.nullable { col += " NOT NULL" }
}
```

It is not something the stored bytes could tell you — a `text?` occupies exactly
the same space as a `text` — so it reaches you only because the compiler records
it. Whether a field is `const` is deliberately not reported: that constrains loft
code rather than the data.

### `type_named("Row")` when you only have the name

`type_of` needs a value. When the type name arrives from a config file, a
database catalogue or a command line, there is nothing to pass it:

```loft
t = type_named(wanted);
if t == null { println("no such type") } else { println("{t.name} has {len(t.fields)} fields") }
```

`TypeInfo?` — a name this program has no type for answers null rather than an
empty-looking shape, so a typo cannot read as a type with no fields.

### `type_of(x)` tells you the shape of a type

A program can now ask what a type IS — its fields, their types, their byte
offsets, an enum's variants — without a JSON round-trip and without writing the
shape down a second time:

```loft
t = type_of(row);
println("{t.name} ({t.size} bytes)");
for f in t.fields { println("  {f.name}: {f.type_name} @{f.position}") }
```

`t.kind` says which of the rest to read: a record has `fields`, an enum has
`variants`, a vector has an `element`. Empty is the honest answer for a kind that
has no such thing.

The argument is read for its **type** and is not evaluated — the same contract
C's `sizeof` has — so pass a variable, a field or a parameter rather than an
expression with a side effect. It also does not work inside a generic, where the
type parameter has no concrete type yet.

This is what a generic serialiser, an ORM mapping or a schema check needs, and
until now only a JavaScript reader of a loft value could see it.

### `{x:j}` produces JSON for two shapes that used to break it

A struct holding an **enum field** wrote the variant name bare:

```
{"kind":Circle {"r":2}}      // not JSON — `Circle` is an unquoted token
```

so `json_parse` rejected the whole document and *no* field of that struct could
be read back, not just the enum. It now nests the same object a bare enum
always produced:

```
{"kind":{"Circle":{"r":2}}}
```

And a **`text?` holding null** came back as a one-character string containing a
NUL rather than as JSON `null` — an absent value arriving as a present, corrupt
one. It is `null` now, so absent and empty stay the two different answers the
type exists to keep apart:

```loft
"{ Note { note: null, n: 4 } :j}"   // {"note":null,"n":4}
"{ Note { note: "",   n: 4 } :j}"   // {"note":"","n":4}
```

Both round-trip through `.parse` in both directions. `{x}` — the debug form —
is unchanged.

### A format string can hand a value of your own type to the type it builds

A format string whose target type implements the interpolation contract already
handed over its parts — the bytes you wrote go to `lit`, an interpolated value to
`hole_<kind>`. Holes had to be scalars. Now a hole can be a value of your own
struct or enum, and its method is named after the type:

```loft
fn hole_sql_ident(self: SqlText, v: SqlIdent?)    // SqlIdent -> hole_sql_ident
```

That is what lets a builder treat one hole differently from the rest. A SQL table
name cannot be a bound parameter — no placeholder stands for it — so a safe query
builder has to put it in the statement itself. Making it a *type* is what keeps
that safe: nothing constructs a `SqlIdent` but a constructor that refuses anything
which is not a name, so there is one place to check rather than a rule to remember.

```loft
tbl = ident("orders");                              // null if it is not a name
q: SqlText = "SELECT id FROM {tbl} WHERE name = {n}";
```

`tbl` becomes syntax; `n` becomes a bound value; and a refused `tbl` leaves the
statement with no text to send at all.

A hole kind your type does not accept is still a compile error naming the method
to add, and never a quiet fall back to rendering the value into the text.

### `chr(65)` gives you `"A"`

There was no way to turn a code point back into text — `ch as integer` took a
character apart, and nothing put one together. `chr` does:

```loft
chr(65)       // "A"
chr(20013)    // "中"
chr(128512)   // "😀"
```

Use it to decode an escape (`\u{...}`, an HTML entity) or to rebuild text a
character at a time. A number that names no character gives you `""` rather than
an error — a surrogate, anything past `U+10FFFF`, a negative number, and `0`.

Its byte-level partner `text_from_bytes` has been there for two releases; it was
listed on the wrong reference page, which is why it reads as new. Both are now
under **Text**, together with `byte_at`.

### `for` over text no longer stops at a NUL

A text can hold a NUL — `text_from_bytes([65, 0, 66])` builds one, and `len`, `size`,
`byte_at`, `find` and slicing all read straight past it. Only the loop stopped there:

```loft
s = text_from_bytes([65, 0, 66]);
for c in s { n += 1; }          // n was 1, while len(s) said 3
```

Everything after the first NUL was dropped, silently, and any check written in terms
of the length agreed the data was there. It bit exactly the code `text_from_bytes`
exists for — a decoder that assembles bytes and then walks the result.

A loop over text now yields `len(s)` characters however the text is spelled, the way
a loop over a vector yields `len(v)` elements whatever the elements are. The NUL
position reads as `null`, which is what `s[1]` has always answered there.

Do keep in mind that a NUL survives a round trip through *bytes*, not through
*characters*: `character`'s null is code point 0, so the two cannot be told apart.
To preserve NULs, walk `for i in 0..size(s) { s.byte_at(i) }` and keep the data as
`vector<u8>`.

### A builder function can return the string it builds

A type that builds itself from a format string could be reached by assigning to it
or by passing it to a function, but not by returning it — which is the shape such a
type most wants:

```loft
fn where_name(name: text) -> Query { "SELECT * FROM t WHERE name = {name}" }
// was: expected Query, got text on return from block
```

Every builder had to route through a local first, for no reason an author could
see. It now works from a block tail, from an explicit `return`, and from an `if`
tail whose branches each build one. What a value can be built from is unchanged —
a string written inside a `{…}` hole is still a value handed to the type, not a
second thing being built.

### A tuple pattern the compiler cannot accept now says so

Writing a `..` rest in a tuple pattern used to stop the compiler dead:

```loft
match t { (first, ..) => "got {first}", _ => "no" }
```

No error, no output — the parser looped on that token forever. loft puts no time
bound on itself by default, so an editor calling the compiler simply stopped
answering. Tuple arity is fixed by design, so there is nothing a rest could stand
for; the point is that unsupported syntax has to be *refused*, and this said
nothing at all.

Both that and a pattern with more elements than the tuple has (`(a, b, c, d)` on a
three-element tuple) now come back as one error naming what to write instead. The
arm loop also carries the rule it was missing — every arm must consume something —
so a shape nobody has thought of yet ends in a message rather than a stuck build.

### A destructured name may be a stdlib name

`trim = 7` has always made an ordinary local — `trim` being a stdlib method does not
stop you. The same name in a destructuring did stop you:

```loft
(chq, chr) = px_to_hex(cx, cz);      // "requires plain variable names"
```

The message was the puzzle: `chr` *is* a plain variable name as far as the author
knows, none of the three errors named `chr`, and the fix was a rename that ordinary
assignment would never have needed. Both forms now agree on what a name may be — and
where one is genuinely refused (a global function like `chr` or `print`), you get one
error that says so by name.

### `return x ?? "fallback"` gives you the fallback

A function that returned a fallback text straight from a `??` handed back an empty
string instead — silently, exit 0 — while writing the same thing through a local
first was right:

```loft
fn label(row: Row) -> text {
  got = row.name();
  return got ?? "<unnamed>";     // gave back "", not "<unnamed>"
}
```

`--native` did not compile the same program at all, which is the only reason it
was not worse: an empty string where a fallback belongs is a wrong ANSWER, and
`<unnamed>` never appearing looks like the data was fine. The same fault reached
any `if` or `match` in return position whose arms build text, `return if x { "a-{n}" } else { "b" }`
included.

Alongside it, `text?` is now one type however you obtained it. A `match` whose
arms call the same method on different types could be refused with a message that
quoted the same name twice —

```
error: cannot unify: text? and text?
```

— which is now what it looks like: two identical types, and they unify.

### A function ending in `v[i].field` gives you the field

A function whose body ended in a value read out of a collection — no `return`, the
expression on its own as the last line — handed back an EMPTY vector when compiled
with `--native`, while the same program run with `--interpret` was right:

```loft
fn bytes_of(w: World, tag: integer) -> vector<u8> {
  at = section_at(w, tag);
  if at < 0 { return []; }
  w.sections[at].bytes        // gave back nothing, on --native only
}
```

Writing `return` in front of the same expression worked, which is what made it so
hard to see — the fault was in a four-line getter, and it showed up as the data
being absent somewhere else entirely. Records and struct-enums had the same hole.

### A `vector<integer>` is no longer accepted as a `vector<u8>`

Handing a `vector<integer>` to something that asked for a `vector<u8>` compiled
without a word, and then read each 8-byte number as eight separate bytes:

```loft
b: vector<integer> = [72, 105];
print(text_from_bytes(b));      // "H " — silently, exit 0
```

`len()` agreed the whole time (the count is stored), so any check written in terms
of the length passed while only the bytes were wrong. Writing the same mistake as
a literal was already refused, so the two spellings disagreed. Now both are
refused, and you convert the elements yourself — which is what the machine would
have had to do anyway.

### A `&File` parameter works

`fn write_all(f: &File, …)` was accepted and then nothing you can do with a file
worked through it — `f#read`, `f#exists`, `f#format = …` and `f += value` each
failed, and one of them complained about a loop you had not written. `File` was
the only type whose `&` form was special. All four work now. (`&` on a parameter
is still only worth writing when you REASSIGN the whole binding — loft will say so
if you do not.)

### A generator's store file is the size of what it holds

A collection bound with `store_persist_bind` keeps its file as its working
storage, and that storage grows in jumps and never shrinks by itself. So the file
left at the end was whichever jump the build happened to stop on — up to 57% bigger
than the data, and two builds could differ by 133% holding identical records:

```
40,000 features   ->  7,196,280 bytes
60,000 features   ->  7,196,280 bytes     // half as much data again, same file
```

That is fixed: letting go of the collection gives the spare room back, so the file
a program leaves behind measures its content. Nothing to change — if you were
calling `store_reclaim` at the end of a build, it now has nothing left to find and
you can drop it. It is still the right call in the MIDDLE of a run, when something
has been unloaded for good.

### The compiler produces the same bytecode every time

Compiling one file twice with the same binary could produce different bytecode and
different stack slots. Every run computed the right answer, so nothing was visibly
wrong — but a compiled build was not reproducible, and neither was any before/after
comparison of generated code.

### A format string can build a value, not just text

`"… {x} …"` normally joins everything into one `text`. When the type it is
assigned to says so, it now **builds that type instead**, and the type is told
which bytes you wrote and which came from a value:

```loft
name = "ada";
q: Query = "SELECT * FROM t WHERE name = {name}";
// calls q.lit("SELECT * FROM t WHERE name = ") then q.hole_text(name)
```

A type opts in by defining `lit` plus a `hole_…` method per value kind it takes.
There is no new syntax — the type you assign to (or a parameter, or a return
type) is what decides — and plain `text` behaves exactly as before.

This is what lets a library build a SQL statement, a shell command, an HTML
fragment or a file path in which **an interpolated value can never become
syntax**: the value has no route into the text, because the only path in is
`lit`, and `lit` only ever receives bytes from your source file. Once a value has
been rendered into text it is indistinguishable from text you wrote, so the fix
is not to render it.

The database clients use it, so a query is written the way you would write it
anyway, with no placeholders to count:

```loft
q: SqlText = "SELECT id FROM users WHERE name = {name}";
db.db_rows(q)
```

See [LOFT_LITERALS.md § Building a value instead of text](doc/claude/LOFT_LITERALS.md).

### Removing from a container you hold a reference into no longer loses your write

Handing a function an element of a vector *and* the vector, where the function
removes from it, threw the write away:

```loft
fn shift_then_write(target: &Box, all: &vector<Box>) {
  all.remove(0);        // the element `target` names moves down one
  target.n = 99;        // went nowhere
}
shift_then_write(boxes[2], boxes);
```

Removing renumbers the remaining elements, so `target` kept pointing at the slot
the element used to occupy. Nothing said so — no warning, no crash, just a value
that never changed. The same thing happened without a call, with the removal and
the reference in one function.

loft now **refuses the program**:

```
error: cannot remove from `v` while `c` references an element of it — a removal
  renumbers the remaining elements, so a write through `c` would no longer reach
  the element it names. Move the removal after the last use of `c`, or bind
  without `&` to work on a copy
```

The same applies to the other two things that can end the place a reference names:
**writing a key field** through it (which would leave the element reachable by no key)
and **replacing the container** it points into. Both used to hand you a copy and a
warning; both are now errors.

It only fires while the reference is still in use — finish with it before the
removal and nothing changes:

```loft
c = &v[0];  c.n = 99;  v.remove(2);   // fine — `c` is done before `v` changes
c = &v[0];  v.remove(2);  c.n = 99;   // refused
```

For the call version, pass the **index** instead and read the element again after
the removal:

```loft
fn shift_then_write(idx: integer, all: &vector<Box>) {
  all.remove(0);
  all[idx - 1].n = 99;
}
```

Plain (non-`&`) bindings are unaffected: `c = v[0]` still gets its own copy when
the container changes underneath it, and still tells you it did. The difference is
what you asked for — a plain bind already meant "give me a value", so a copy is
consistent with it; `&` meant "give me a live link", and quietly handing back a copy
would make that a lie.

The error is also the choice that keeps the door open. loft can always *drop* an error
later, so if it ever gains the machinery to follow a reference through these changes,
every program that compiles today keeps compiling and the refused ones start working.
Shipping the silent copy instead would have made that copy permanent.

### An element taken out of a returned value stays valid

Binding an element out of a struct a function just returned gave you a reference
into storage that had already been handed back:

```loft
plan = roof_plans().items[0] ?? RoofPlan {};
```

It read correctly at first and turned to zeroes once other allocations reused
that memory. In the program that reported it, the same binding answered three
questions correctly and the fourth wrongly, in one function with nothing between
them but ordinary library calls — a test asserted a roof's ridge height and got
its eave's. A value that is right the first time and wrong the fourth cannot be
found by reading the code, which is the worst shape this kind of bug takes.

The same expression **inside a loop** was a second, separate fault with the same
cause and a different trigger. There the damage depended on what else the loop
did: with an allocation between the bind and the read, the element was read out
of memory that had already been reused, so

```loft
for i in 0..50 {
  e = make().items[0] ?? P {};
  o = other(i);              // claims the memory `e` points into
  sum += e.a;                // read 0, 1, 2 … instead of e's real value
}
```

summed the loop counter instead of the element. Without such an allocation it
returned the right answer while still reading freed memory, so it was invisible
until the arena poison detector was pointed at it.

Both are fixed. The workaround the issues documented — binding the returned value
to a local first, then indexing it — is no longer needed:

```loft
held = roof_plans();                          // no longer necessary
plan = held.items[0] ?? RoofPlan {};
```

### A closure that builds a struct no longer crashes

A closure that captured something and called a function returning a struct
crashed the interpreter outright:

```loft
k = 4.0;
pt = fn(i: integer) -> Point { make_point(k) };
p = pt(0);                       // SIGSEGV
```

Worse, the compiled build got it right, so the same program behaved differently
depending on how you ran it. Both halves were needed to trigger it — a closure
that captures nothing was fine, and so was one that builds the struct inline
instead of calling for it — which is why it survived so long and then hit a real
program doing something perfectly ordinary.

It is fixed, and the two backends agree again.

Using such a result *inline* also leaked one record per call — the buffer holding
the returned struct had no variable to hang its free on, so nothing released it.
That is fixed as well, and neither form leaks now:

```loft
total += pt(r).a;            // no longer leaks
p = pt(r); total += p.a;     // and neither does binding it first
```

### Removing from a keyed collection, without the crashes

Three ways of removing from a keyed collection went wrong, all now fixed:

- Removing entries from an `index<T[..]>` whose records own a `text` could
  crash while the loop was still running.
- Simply *declaring* a struct with both a `sorted<T[..]>` and an `index<T[..]>`
  over the same element type was enough to break that type everywhere — the
  interpreter hung and the compiled build produced wrong code. No removal
  needed; the declaration did it.
- Removing by key from a `spatial` collection is covered in its own entry below.

### `spatial` collections answer to a point

A `spatial<Mob[x, y]>` could be appended to, iterated, counted and range-sliced,
but the plain point subscript did not work — in three different ways, which is
why it read as one small bug:

```loft
mobs: spatial<Mob[x, y]> = [];
m = mobs[3, 6];                          // crashed
mobs[3, 6] = Mob { x: 3, y: 6, hp: 10 }; // could destroy the collection
mobs[3, 6] = null;                       // corrupted the store
```

Reading a point crashed the interpreter with an index-out-of-bounds while the
compiled backend answered correctly, so the same program behaved differently
depending on how you ran it. Assigning at a point that held nothing did not
insert — it wrote over the collection itself, and four elements read back as
one. Removing was the case that got reported, and it either corrupted the store
or refused to compile.

All three now work, and behave as they do on a `hash`: `xs[x, y]` reads (`null`
when the point is empty), `xs[x, y] = value` inserts or replaces, and
`xs[x, y] = null` removes. Note the coordinates are separate subscripts here —
`xs[3, 6]` — where the range forms parenthesise them, `xs[(3,6)..(9,9)]`.

### A crash report you can still read afterwards

When loft dies of a segfault it prints what it was doing: the last opcode, where
it was in the program, and which function. That went to stderr only — so a build
that filters stderr threw it away, and the one run that could explain the crash
was also the one run you cannot repeat.

The report is now written to a file as well: `.loft/loft-crash-<pid>.txt` next to
the package, or your temp directory when there is no `.loft/`. The report on
stderr names the file it wrote. Set `LOFT_CRASH_FILE` to put it somewhere
specific, or set it to empty for the old stderr-only behaviour. A run that does
not crash writes nothing.

### Removing from a collection now gives the memory back

Removing an element unlinked it and stopped there. The element's storage — and
anything it owned, a `text` or a nested `vector` — was never released, so a
program that keeps a collection at a steady size still grew forever:

```
cycle 0: 300 records live, 0.10 MB claimed
cycle 5: 300 records live, 0.56 MB claimed     // same 300 records
```

Emptying a collection and refilling it grew the store rather than reusing the
space. Every collection kind was affected and every element shape; records
holding only numbers leaked least, which is why this could sit unnoticed.

Now `c[key] = null` and `e#remove` release what the element owned, the space
returns to the free list, and refilling reuses it — a long-running program that
adds and removes stays flat instead of climbing. Nothing to change in your code.

If you were working around it by reusing element objects instead of removing
them, you can stop.

### Reading a collection no longer costs it anything

`for r in collection` over a `hash`, `spatial` or `index` walks a key-ordered
snapshot, and that snapshot was left behind in the collection's own storage
afterwards — about 4 bytes per element, on every pass. A program that reads a
collection inside a loop grew for as long as it ran, without adding anything:

```
built:            2,000 records, 0.29 MB
after 50 reads:   2,000 records, 0.67 MB     // same 2,000 records
```

For a collection bound to a file with `store_persist_bind` it was worse, because
the storage is the file and the file outlives the program. Each run started from
what the last one left, so a program that only ever READ a 4,000-record
collection took its file from 566 KB to 1.3 MB over sixteen runs.

Reading is free now, in memory and on disk. Nothing to change in your code — and
if you had a rule about not iterating a bound collection, or about stat-ing the
file before touching it, you can drop it.

### `store_reclaim` leaves a little room

`store_reclaim` trimmed a store to its exact contents, which sounds like the
point of it and was not: the store is still in use, and it grows by 7/3 when it
runs out, so the very next thing the program did made it 2.33× bigger. On a bound
collection that meant the call gave back 40% of a file and the next read took
more than that back.

It now keeps an eighth of the content as room to grow — the same margin a freshly
bound file gets. So the number it reports is a little smaller, a store that is
already the right size reports `0` instead of shrinking into the cliff, and
calling it no longer makes a file bigger than never calling it.

### `reserve(v, n)`, for when many vectors grow at once

Appending to a vector doubles it when it runs out, which is the right default and
almost never something you think about. It becomes something you think about when
*many* vectors grow together — a generator reading a stream and appending each
item to whichever collection owns it. Every vector is then sitting immediately
before another one, so no growth can extend in place, and each one copies itself
to a new block roughly log N times on the way up.

```loft
for tile in tiles { reserve(tile.points, expected_count(tile)); }
for feature in stream { tiles[feature.tile].points += [feature.point]; }
```

`reserve` only ever changes how much room a vector has. It cannot change its
length, its contents, or anything holding a reference to it, and asking for less
room than it already has does nothing.

The saving shows up on disk too, because a persisted store carries each vector's
claimed capacity rather than its length: on a 125-record × 2312-coordinate store,
reserving took the file from 3,816,152 to 2,609,736 bytes for byte-identical
data.

### `directory("sub")` now appends the subpath it always advertised

`directory`, `user_directory` and `program_directory` each take an optional
subpath, and each quietly ignored it:

```
directory("sub")            // was: /home/you/project      now: /home/you/project/sub
program_directory("assets") // was: /usr/local/bin/loft    now: /usr/local/bin/assets
```

The argument doubles as the buffer the answer comes back in, and it was cleared
before being read. Nothing reported this — you got a valid directory, just not
the one you asked for.

`program_directory()` also returns what its name says now: the directory
**containing** the executable, not the executable's own path. Appending to the
old value produced `/usr/local/bin/loft/assets`, a path that can never exist,
and the browser build already answered with a directory — so the two targets
disagreed. If you were compensating for this by trimming the binary name
yourself, drop that step.

### A file outside your project is now equally out of reach for writing

`file("../notes.txt")` reported the file absent, as paths outside the project
always have — but `f.write(…)`, `f += …` and `write_bytes(…)` went ahead and
created it. The documented way to append,

```
f#next = f.size;   // seek to the end
f += "more";
```

then read `f.size` as 0 and overwrote the file from the start, silently. Reads
and writes now agree: a path outside the project cannot be written either, and
the attempt is visible — `f.write(s).ok()` is `false`, `write_bytes` returns
`false`. Move the file inside your project, or use an absolute path (an
absolute path is not restricted; build one with `directory()` or
`user_directory()`).

### A browser build no longer refuses calls it cannot serve

Naming a builtin the browser has no handler for — `gl_screenshot`, say — failed
the `--html` build outright, so one source had to become two entry points
differing only in which calls they were allowed to mention. It builds now: the
call returns its usual failure value (`false`) and reports itself once in the
browser console, which is what a caller checking the result already handles. The
build still tells you which calls those are.

### Declaration order no longer changes what a closure sees

Loft lets you use a struct before you declare it, and that is meant to be invisible.
Inside a lambda it was not:

```
fn take(w: World) -> float {
  chunk = w.chunks[1];                                   // World declared further down
  f = fn(x: float) -> float { chunk.cells[2].v * x };
  f(2.0)
}
```

That failed with `Unknown field text.cells` — a complaint about `text`, in a program with
no `text` anywhere. Moving the `struct World` above the function fixed it, which is a
confusing thing to have to discover.

The capture now resolves exactly as it does when the declaration comes first, whatever it
was projected out of — a field, a vector element, a whole vector, or a scalar read out of
one. Declaration order is invisible again.

### The last corner of mutable text captures

Making mutated parameter captures work (below) left exactly one combination refused with
a message: mutating a captured `text` **parameter** inside a function that itself returns
`text`. That works now too, so the rule for closures is finally uniform — a mutated
capture behaves the same whether it started as a local or a parameter, and whatever the
enclosing function returns.

What was behind it: a text value the function *returns* is already handled specially (the
caller supplies the buffer), and the compiler had been keying off "does this function
return text?" rather than "is this the value being returned?". The first question is the
wrong one — a function can return one text while a closure mutates another, and only the
second question tells them apart.

### A closure can now count with one of your parameters

The accumulator closure is an old friend:

```
total = 0;
add = fn(n: integer) { total = total + n; };
```

It worked over a local, and crashed the moment `total` was a **parameter** of the
enclosing function — with a garbage function id, a segfault, or, on the compiled
backend, generated code that would not build. Every scalar type was affected, and you
did not even have to call the closure: creating it was enough.

Now a mutated parameter behaves like a mutated local, which is what it looks like. The
closure's writes are visible for the rest of the function, and your **caller's value is
untouched** — a scalar parameter is still passed by value. Mutating a `const` parameter
through a closure is refused, as it is anywhere else.

### A lambda that captures your value no longer eats it

Handing a lambda a value from the surrounding scope is the ordinary way to give a
library a function it can call:

```
sampler = fn(x: float, z: float) -> float { terrain_y(x, z, world) };
rest = ground_axle(sampler, cx, cz, yaw, half, radius);
```

If `world` was a **parameter** of the enclosing function, that closure destroyed the
caller's `world`. Nothing said so at the time — the value stayed readable for a
while — and the failure landed later, in some unrelated function that happened to
touch the same value next, with a crash pointing hundreds of lines away from the
lambda. Capturing a value that only *views* into another (`chunk = world.chunks[1]`,
or a `for` loop's element) did the same thing.

The rule is now the one you would expect, and it needs nothing from you: capturing a
value the function **owns** hands it to the closure, which is what lets a factory
return a closure over its own local; capturing a **parameter** or a view **borrows**,
because the real owner outlives the closure either way. So passing a value into a
function that captures it in a lambda cannot damage your copy, and a returned closure
never reads something already freed.

Nothing you can write got stricter — code that avoided closures over store-backed
values by hand keeps working, and can now stop avoiding them.

### Changing a value you matched on now sticks

Destructuring in a `match` gives you a **view** of what you matched, so writing
through it changes the value:

```
match e {
    Holder { items } => { items += "y"; }     // `e`'s payload really is longer now
    _ => { }
}
```

That is what it always looked like it did, and for a vector payload it is what it did.
For a `text` payload the write was silently thrown away — same syntax, same shape, no
warning, and nothing in the code to tell you which one you had written. It now behaves
the same whatever the payload type, including through nested patterns like
`Wrap { inner: Holder { items } }`, where the write used to vanish for every type.

Two crashes in the same corner are gone with it. A function that returns an enum,
calls itself, and edits the payload before returning it used to segfault the
interpreter while the compiled backend quietly got the right answer — a
particularly unpleasant pair, because the browser runs the interpreter. And three
enums in one file that happen to share a variant name (`Nil`, say) used to abort
the compiler with an internal error, on perfectly ordinary code.

If you had worked around any of these by rebuilding the value instead of editing it
in place, that code keeps working — nothing you can write got slower or stricter.

### A big function no longer breaks its own loops

A function whose body grew past about 32 KB started behaving impossibly: a
`while true` would run its body **once** and then simply carry on past the loop,
and the program would exit reporting success. No error, no warning, no hang. Every
`println` inside the body still ran exactly once, so a log ended mid-story with
nothing wrong in it — there was nothing to follow.

The cause was that the interpreter recorded "how far to jump" in a 16-bit number.
Past 32 KB that number no longer reached, and the jump landed somewhere arbitrary.
It affected **every** kind of jump — `while`, `for`, `break`, and skipping over an
`if` or `else` body — because they all recorded the distance the same way. The
compiled backend (`--native`) was never affected.

Jump distances are now 32-bit, which covers any program loft can hold, so this
cannot come back at a larger size. Nothing to change in your code: functions that
were too big simply work now. (Reported from moros, whose editor server sat right
on the edge — adding two `println` lines made it exit before any client could
connect.)

### A `vector<vector<u8>>` finally reads back what you put in

Nesting a **narrow** number inside a vector — `vector<vector<u8>>`, `<u16>`, `<i16>`,
`<i32>`, `<u32>` — used to be misread the moment you did anything with the whole
collection. Printing one packed two 2-byte values into a single 8-byte slot
(`[[1001,2002],…]` came back as `[[131204073,0],…]`); with a 1-byte inner it crashed
outright. Slicing gave the right number of rows with the contents emptied. Reading one
element at a time was always correct, which is what made this so easy to miss: a length
check passes, a spot-check of `v[0][0]` passes, and only a full comparison shows the
damage. If your byte vectors carry real data — a file, a hash, a ciphertext — that is a
silent corruption, and it is what the consumer who reported this was carrying.

The cause was that loft's type table could not actually *say* "vector of vector of
`u16`": a nested element collapsed to its inner scalar, so a declared
`vector<vector<u16>>` registered as `vector<vector<integer>>` and nothing downstream
could know the real width. Seven different places had each worked out the element's
storage width for themselves, and they agreed only when that element happened to be 8
bytes wide — exactly the boundary where the bug started. They now all read one answer,
so a reader can no longer stride differently from the writer. Nesting depth 3+, every
construction path (literal, typed local, `+=`, function return), slicing, printing,
concatenating and binding into a struct field are all covered by the new guard.

Two related fixes came with it. `((v[i] ?? 0) & 255) as u8` — pulling a byte out of a
`vector<u8>`, masking it, and casting — now compiles on `--native`; it used to fail with
a raw `rustc` type error unless you bound the value to a local first, and that workaround
can go. And reading an **unsigned** narrow integer from a binary file on `--native` now
zero-extends: a `u16` of `0xBEEF` read back as `-16657` in some contexts.

One deliberate change comes with this: `size(v)` on a nested vector now reports each row
as its 4-byte reference rather than the inner scalar's width — so
`size(vector<vector<integer>>)` with two rows is 8, not 16. That is what `size`'s
contract already promised ("a heap element counts as its record pointer, never the
target's content"); the number had been following the stride bug. `len` is unaffected,
and no on-disk layout changes.

### `u32` finally holds every `u32`

Three fixes to narrow-width integers, all found by the crawler consumer building a
collision grid, all affecting the interpreter and `--native` alike.

**`x as u32?` used to return null for every value.** The checked-cast range guard was
built at 32-bit width, and `u32`'s maximum wraps there — so the test became "is the value
at most -2?", which nothing satisfies. This was silent rather than loud: the cast handed
back null, the idiomatic `?? 0` supplied a plausible-looking zero, and a grid of zeroes
reads as *not filled in yet* rather than *corrupt*. A constant like `70000 as u32?` worked,
which is why it only ever showed up through a helper function.

**`v[i] = x` now works on a `vector<u16>` and a `vector<i16>`.** It used to fail to
compile outright ("Cannot assign to attribute on type 'OpGetShortRaw'"), even though the
same write to a `u16` *struct field* was fine.

**A `u32` above 2 147 483 647 now round-trips.** Storage for 4-byte integers was
signed-only, so `4000000000` read back as `-294967296` — in vectors and in struct fields.
Worse, `2147483648` collided with the internal null marker and read back as `null`. Both
are fixed: `u32` now covers its full documented range, and the reserved code sits at the
top (`4294967295`), where no legal `u32` value can reach it. The stored bytes are a plain
native `u32`, so binary formats see exactly what they expect. `i32` is untouched.

If you worked around any of this by using `i32` where you wanted `u32`, or `integer` where
you wanted `u16`, you can now use the narrow type — and get the smaller footprint with it.

## 2026-07

The **stability and type-safety** release. Two things anchor it: parsing text into a
number is now *honestly fallible* (it hands you a nullable instead of quietly
inventing a `0`), and a long-standing class of heap / memory bugs — leaks and
use-after-free corruption around returns, reassignment, and `match` — has been
retired wholesale and is now guarded on every night's CI. The registry, the sandbox,
and reference binding all move forward too.

### Patch `2026.7.2` — the `len`/`size` text flip (breaking, pre-1)

**Breaking (contract 0 — before the 1.0 promise):** `len(text)` now returns the
**character** count and `size(text)` the **byte** count — swapped from earlier
`2026.7.x`, where `len(text)` was bytes. This aligns `len` with every mainstream
language (a text's length is how many characters it holds) and gives byte-level work
an explicit, honest home in `size`. A program that used `len(text)` to mean a **byte**
length must move those sites to `size(text)`; a default-on lint flags the common
`for i in 0..len(s) { s[i] }` shape, where a character count was driving a byte index.

Because this changes observable behaviour, published libraries that depend on the new
meaning now declare `loft = ">=2026.7.2"`, so an **older** loft cleanly refuses to load
a too-new library at load time rather than silently misreading multi-byte text.

This point release also carries the accumulated stability and type-safety work landed
since `2026.7.1`: the compatibility-contract groundwork (@PLN102), PEG `match` patterns
(@PLN35), the state-of-the-distribution catalogue (@PLN112), layout-aware zero-copy FFI
(@PLN105), and a wide store-lifetime / leak / use-after-free sweep now guarded on every
night's CI. Full technical history:
[doc/claude/CHANGELOG_TECHNICAL.md](doc/claude/CHANGELOG_TECHNICAL.md).

### Patch `2026.7.1` — the downloadable binaries

`2026.7.0` shipped without its pre-built binaries: a release-pipeline bug published
the release before the platform builds could attach, and the published release was
immutable. `2026.7.1` is that same release with the four platform bundles actually
attached — Linux (`x86_64-musl`), macOS (Intel + Apple Silicon), and Windows — plus
the pipeline fix (binaries are now built into a draft *before* publish) so it cannot
recur. The loft binary itself is unchanged from `2026.7.0`.

### Parsing a number can fail — `text as integer` now gives you a nullable

This is the one change most existing code will need to look at.

- `"42" as integer` used to *always* hand back an integer, silently producing `0`
  when the text wasn't actually a number — a wrong answer that looked like a real
  one. Casting text to a number is now an honest **fallible parse**: `text as
  integer`, `text as float`, and `text as single` return a **nullable** (`integer?`,
  `float?`, `single?`), and yield `null` when the text isn't a valid number.
- `"42" as integer` is `42`; `"oops" as integer` is `null`.
- Handle the `null` at the cast site, most often with `??`:
  `count = field as integer ?? 0`, or keep the `integer?` and test it
  (`n = field as integer; if n { … }`).

> **Upgrading:** anywhere you wrote `x = some_text as integer` (or `as float` /
> `as single`) and then used `x` as a plain number, add a default —
> `x = some_text as integer ?? 0` — or give `x` a nullable type. The parse silently
> returning `0` on bad input is exactly the bug this closes, so the compiler now
> makes you say what should happen. `null as integer?` is how you write an explicit
> typed null.

### Float math that can't answer now hands back a nullable

The same honesty reaches floating-point arithmetic. A handful of operations have no
real answer for some inputs — `/` and `%` when the divisor is `0`, and `sqrt`, `ln`,
`log2`, `log10`, `asin`, `acos`, and `pow` outside their domain. Those now produce a
**nullable** (`float?` / `single?`) instead of a silent `NaN`, and the nullability
**propagates**: a value computed from a `float?` stays `float?` until you settle it.

- `sqrt(x)` and `a / b` are `float?`. Storing one into a spot that must hold a real
  number — a `-> float` return, a `not null` field — is where you discharge it:
  `sqrt(dx*dx + dy*dy) ?? 0.0`, or keep the `float?` and test it.
- A **literal operand known to be in range keeps the result non-null** — `x / 2.0`,
  `pow(x, 2.0)`, and `sqrt(2.0)` stay plain `float`, so most everyday arithmetic is
  untouched. `+`, `-`, and `*` on non-null floats are always `float`.
- This is a **warning, not an error**. Existing programs keep compiling and keep
  their old runtime behaviour; the compiler just marks each place a possibly-null
  float lands somewhere that expects a definite number.

> **Upgrading:** if a `-> float` function ends in a variable division or a
> `sqrt`/`pow`/`ln`/… of a variable, add a default at the boundary — `… ?? 0.0` — or
> widen the type to `float?`.

### A written compatibility contract — and a command to check it

loft now states its **compatibility contract** in writing
([COMPATIBILITY.md](doc/claude/COMPATIBILITY.md)): at contract level 1, a program
that runs today keeps running — the language, its error behaviour, and its libraries
all included. Both changes above fit inside it, which is exactly why the
nullable-parse and float-null shifts surface as **warnings** rather than breakage.

A new `loft api-surface` command makes the contract checkable. `loft api-surface
<file>` prints the public surface of a program or library — its `pub` functions,
types, sizes, and signatures — and `loft api-surface --diff <base> <new>` compares
two versions and reports a plain verdict (drop-in, or a break), exiting non-zero on a
break so a CI check can guard it.

### Error messages now point at the problem

Every error — parser, type, or runtime — now shows the file, line, and column,
the offending source line, and a caret under the exact token:

```
error: expected integer, got text on argument 2 of call to add
  --> game.loft:3:14
  |
3 |   x = add(1, "two");
  |              ^
```

- **Did-you-mean suggestions.** A misspelled variable, function, field, method,
  type, or enum variant suggests the near match — `unknown variant Color::Bleu —
  did you mean 'Blue'?`.
- **Concrete type mismatches** name both sides, the operation, and (for calls)
  the argument index — no more bare "type mismatch".
- **A mistyped `match` pattern** that can never match its subject (a text arm on
  an integer subject) is now a clear error instead of a silently-dead arm.
- Prefer the old single-line format? Set `LOFT_ERRORS=compact` (or pass
  `--errors=compact`).

Runtime faults (divide-by-zero, index out of bounds, null dereference,
narrowing-cast overflow) keep loft's rule of never aborting a running program:
they yield loft's usual sentinel (`null`, `0`, …) so a game or server keeps
running, and the fault is recorded with its source position instead of vanishing
silently.

### A whole class of memory bugs is gone

loft stores structs, vectors, and keyed collections on a managed heap. That heap had
a long tail of hard-to-see faults — a store leaked once per loop iteration, or a
value was freed while something still pointed at it (use-after-free) — clustered
around returning a value, reassigning one, and binding records out of `match` arms.
This release **retires that class**: whole-value binds copy and projections stay
views under one consistent rule, and the lifetime checker that decides when a store
is freed now reads a single source of truth instead of re-deriving it per site.

It stays fixed because three independent guards run continuously: a
poison-allocator test suite (every freed store is scribbled over, so any later read
is caught), an `Arbitrary`-driven program fuzzer, and a **nightly differential
oracle** that runs a growing corpus through *both* the interpreter and the `--native`
compiler and fails CI on any divergence in output, exit, or leak.

### Dense vectors and predictable copies

Vectors now default to dense storage, and the copy-versus-view model is spelled out
and enforced: a whole-value bind (`b = a`) **copies**, while a projection (`a.field`,
`v[i]` of a struct) stays a **view** onto the original. Narrowing casts are checked
rather than silently truncating.

### `&` — references you can write back through

A `&`-annotated binding creates a reference: pass `f(&x)` and the function can write
back to your `x`, or bind `a = &b` to alias a value for in-place update. It works on
scalars, heap values, and parameters, on both backends.

**Now including whole vectors.** A plain `d = v` (or `d = self.data`) *copies* the
vector — bind it, and the copy is independent. Write `d = &v` (or `d = &self.data`) and
you get a live, writable window instead: `d[i] = x` and `d += […]` write **through** to
the source. This is the ergonomic primitive for vector-heavy code — grab a sub-vector,
mutate it in place, no copy:

```loft
fn bump(self: Grid) {
  row = &self.cells;                 // a writable view of the field, not a copy
  for i in 0..len(row) { row[i] = row[i] + 1; }
}
```

The rule is one sentence now: **a plain bind copies; a `&` bind aliases** — the same for
scalars and vectors. (Reading a struct-typed field or element is still a view without
`&`, since it names an interior place, not a whole value.)

### Running untrusted code — the sandbox subset

A new compile-time **sandbox** lets you run untrusted loft with capability limits —
what a restricted caller may call, which parameters and fields it may touch, and what
it may mutate — enforced as a compile-time admission check, with an adversarial
escape suite proving the boundary holds.

### Games and the browser

`--html` gains **engine-less web modules** (a plain loft program compiles to a
self-contained WASM page), a `host_input()` primitive for feeding browser input in,
and asyncify resume that keeps running in headless / hidden tabs. A WebSocket WASM
bridge brings networked (and zero-trust crypto) programs to the browser.

### A pile of fixes

Among them: a keyed range or partial-key slice used as a value (`x = idx[lo..hi]`)
is now a clear compile error instead of a crash; `.map` on a literal receiver, a
nested-vector element-stride mismatch, and a native miscompile that returned an empty
vector from a struct field are all fixed. The four utility libraries touched by the
parse change — `arguments`, `random`, `regex`, and `cbor` — are migrated to the new
nullable-parse contract and republished.

## 2026-06

**New versioning.** Starting here, loft moves to a **monthly,
calendar-versioned cadence**: releases are named for their month — this one
is **`2026-06`** — which `Cargo.toml` spells `2026.6.0` (year.month.patch;
the patch digit is reserved for in-month security fixes). A deliberate step
up from the old `0.8.x` line.

This release rounds out loft's **library system** — toolchain-free native
libraries, signature-verified installs, and (with the namespace change below)
per-library namespaces instead of one shared flat space.

### Use a native library without a Rust toolchain

Native libraries (like `graphics` or `imaging`) used to compile their Rust
`cdylib` from source the first time you `use` them — needing `rustc`, `cargo`,
and the right system dev headers. loft can now fetch a **prebuilt** cdylib for
your platform and load it directly: no toolchain, no ~90-second first-use
compile. Building from source stays the automatic fallback when no prebuilt is
published for your platform.

### Registry installs are now signature-verified

`loft install` verifies the registry's index against a **trust root** embedded
in the loft binary before trusting any of it — every install is
cryptographically signed end to end, and a tampered index is refused. The trust
root is three independent keys, so a lost signing device can be retired without
disrupting anyone. Maintainers sign with a review-then-sign tool that shows
exactly what's going into a signature — re-downloading each library tarball to
confirm its checksum — before the key is ever used.

### Names that don't fight each other — enum-scoped variants, shadowing, import aliases

Naming got a lot less cramped (`@PLN22`):

- **Two enums can share a variant name.**  `enum Color { Red, Green }` and
  `enum Light { Red, Amber }` now coexist — a bare `Red` resolves from its
  context (the match subject, the declared type, a comparison, a function
  argument), and you can always qualify it as `Color.Red` when there's no
  context.  Defining a *new untyped variable* straight from a bare variant
  (`x = Red`) is a deliberate error — qualify it or give `x` a type — so adding a
  second enum with that variant can never silently re-point existing code.
- **Your names can shadow the standard library.**  `enum E`, `struct File`,
  `pub PI = 3` are all legal even though the stdlib already has `E` / `File` /
  `PI`; your definition wins bare lookup, and `std::E` still reaches the original.
  (The built-in *type* keywords — `integer`, `vector`, `iterator`, … — stay
  reserved.)
- **Import aliases.**  Rename a whole library or individual names on import:
  `use lib as m;` (qualifier `m::fn`), `use lib::Name as Alias;`, and grouped
  `use lib::(a as x, b, c);`.  Multiple names from one library must be
  parenthesised — `use lib::a, b;` is no longer accepted.

### Small integer types hold their full range — and won't silently null

The fixed-width integer types `u8`, `i8`, `u16`, `i16` pin a field to one or two
bytes; this release makes their ranges predictable and their edges safe.

- **`not null` gives the full native range.**  A `not null u16` now holds the
  whole `0..=65535` (before, `65535` read back as `null`); a `not null i8` holds
  `-128..=127` — exactly what the name promises.
- **A nullable field keeps one value aside for `null`**: `u8` is `0..=254` and
  `u16` `0..=65534` (the top trimmed), `i8` is `-127..=127` and `i16`
  `-32767..=32767` (kept symmetric).  Storing that one reserved value used to turn
  into `null` silently — now it's caught.  A literal is a compile error that tells
  you the fix (*"255 is reserved as the null sentinel of a nullable u8 (usable
  0..=254); declare the field `not null` for the full range, or cast with `as
  u8`"*); a value computed at run time gets a rate-limited warning that points you
  at the field while developing and stays quiet in a shipped game.
- **Narrow-element vectors match the fields.**  `vector<u16>` now holds `65535`
  and `vector<i16>` holds `32767`, just as `vector<u8>` already held `255`.

> Upgrading: if existing code stored the reserved edge value into a *nullable*
> narrow field (e.g. `255` into a `u8`), it will now flag instead of silently
> becoming `null` — declare the field `not null` for the full range, or cast.

### Windowed games without a server — `engine_host::run_local`

The games kernel gains a third way to run, next to the server (`run`) and the
network client (`run_client`): `run_local(tick_interval_us, on_event, on_tick)`
drives a **local windowed game** — steady ticks (one tick = one frame), the
kernel resting the CPU when nothing happens, and live build swaps — with no
server and no socket.  Close the window, call `client_stop()`, and the loop
returns.  When your game goes online later, you swap that one line for
`run_client` and keep your handlers exactly as they are.

### Window input as game events — `engine_host::post`

Post a local event from anywhere in your game — `engine_host::post("K:left")`
— and it arrives in your `on_event` handler like any network message
(`ev.cid == -1` tells you it came from this machine).  Key presses stop
slipping between frames, and your handlers no longer care whether input is
local or remote.  Servers with a window got their exit too: call
`engine_host::stop()` and `run` returns when the window closes.

### The debugger now tells you when a breakpoint can't work

Setting a breakpoint over `loft debug --rpc` answers with `verified` per
breakpoint: `false` means that line can never fire (no code on it, or a file
your program doesn't use) — so you find out immediately instead of waiting on
a stop that never comes.  Tracepoints also got friendlier: `"log": "expr"`
now works as a single expression (before, only the `["expr"]` array form did).

### An interactive prompt — `loft repl`

Run `loft` with no file (or `loft repl`) to get an interactive prompt where you
type loft one line at a time and see the result immediately:

```
loft> x = 40 + 2
loft> x
42
loft> fn dbl(n: integer) -> integer { n + n }
loft> dbl(x)
84
```

Names you bind stay available, functions and structs you define persist for the
session, multi-line input is supported, and a typo or run-time error doesn't end
the session.  Built-in commands inspect what you've defined — `:fns`, `:vars`
(each variable with its current value), `:bytecode`, `:rust`, `:slots` — and
`:help` lists them.

The prompt has **arrow-key history, in-line editing, and Tab completion** (of
function names, types, your variables, and `:`-commands), and it **remembers
your session**: the next time you start it, the variables and definitions from
last time are already there.  Start clean with `loft repl --fresh`.  See
[doc/claude/REPL.md](doc/claude/REPL.md).

### Look inside a program — `loft introspect`

`loft introspect <file>` prints a program's bytecode, the Rust loft generates
for it, per-function variable slot tables, and inferred types — side by side, in
one command.  Sub-flags pick one view (`--show-bytecode`, `--show-rust`, …) or a
single function (`--fn`).  This replaces hunting through `LOFT_LOG=…` dumps for
everyday inspection.

---

## 0.8.5 — 2026-06-07 — Language Maturity

This release is about the language itself getting solid.  Closures finally
work the way you'd expect, bounded generics carry types correctly through
methods and tuples, the native backend ships as production, and a
browser-based **branch review viewer** lets you read your in-flight code
from any device with `make view` + an SSH port-forward.

### Closures that capture what they should

The biggest user-visible fix.  Closures now hold a **live reference** to
captured variables, not a snapshot — they see the latest value, mutations
through one closure are visible to another, and a closure that captures a
struct field reads the field as it currently is.

```loft
counter = make_counter()  // returns a closure pair (inc, get)
counter.inc(); counter.inc(); counter.inc()
println(counter.get())    // 3 — was 1 before this release (snapshot bug)
```

- Closures returned from functions keep their captured environment alive.
- Multiple closures sharing the same captured cell see each other's
  writes.
- Closure-captured vector / struct / nested-struct fields read live, not
  stale.
- Validation matrix in `tests/closure_matrix.rs` cross-checks 30+ shapes
  on interpreter + `--native`.

### Bounded generics + interfaces

Write generic functions with type constraints; the compiler picks the
right per-type implementation at the call site.

```loft
fn show_pair<T: Printable>(a: T, b: T) -> text {
    "{a.to_text()} & {b.to_text()}"
}
println(show_pair(3, 7))           // 3 & 7   (built-in to_text)
println(show_pair("hi", "ho"))     // hi & ho (text passes through)
```

- `<T: Bound>` constraints — `Ordered`, `Equatable`, `Addable`, `Numeric`,
  `Scalable`, `Printable`, plus user-defined interfaces.
- Bound-typed values round-trip through tuples, vectors, struct fields,
  and `for` loops — the compiler now substitutes T's concrete type
  everywhere it appears.
- Generic functions returning `(T, T)` work with text, references, and
  user types — not just primitives.
- Format-string interpolation `"{x}"` where `x: T` routes through the
  bound's `to_text` method automatically.

### Tuples cross-validated end-to-end

Tuples now ship as a fully validated value type.  40 cross-mode test cells
cover 5 element types (scalars, text, nested tuples, closures, struct
references) across 3 storage destinations (local, direct stack, struct
field) — interpreter and `--native` produce byte-identical output.

```loft
fn split_message(s: text) -> (text, text) {
    n = s.len() / 2
    (s[0..n], s[n..s.len()])
}
left, right = split_message("hello world")
```

### Branch review viewer (`make view`)

`make view` launches a browser-accessible doc + code review surface for
the current loft branch.  Dashboard shows files changed vs `main`,
recent commits, uncommitted state — all with status badges.  Click any
file for a rendered view (`.md` rendered via the new `lib/markdown`
library, others as line-numbered code), toggle between
`Rendered ¦ Diff vs main`, click any commit for the per-file diff,
click any tracker tag (`@P-id` / `@PLAN-id`) for cross-doc references.
SSH-port-forward 8765 from the host.  Built entirely in loft (web
server, markdown rendering, JSON parsing, file walking) + a small bash
wrapper for `git` calls; no Python, no external markdown library, no
syntax-highlighter dependency.  See
[doc/claude/DEBUG_VIEW.md § Branch review viewer](doc/claude/DEBUG_VIEW.md#branch-review-viewer-make-view).

A `/welcome` landing page surfaces project status at a glance: open
problems, recently closed bugs (last 30 days), active and recently
finished plans, future plans by category — all built from a live tracker
index that updates on every commit.

### Tracker index (`make index`)

A small file-based index of every `@P<id>` / `@PLAN<id>(-segment)*`
reference across the project, queryable from the command line.  The
viewer surfaces the same data; CI uses it to catch broken tracker
references at commit time.

```bash
make index                            # rebuild index/tags.json
./scripts/idx tag:@P259               # all references to a P-issue
./scripts/idx prefix:@PLAN37          # all PLAN37-* phase refs
./scripts/idx incoming:doc/claude/PROBLEMS.md   # backlinks to a doc
./scripts/idx broken                  # broken @-references
./scripts/idx broken-links            # broken markdown links
```

A loft-native scanner port (`make index-loft`) reproduces the bash
scanner's output via the loft language itself — exercises long-running
file-walking + JSON emission shapes that no other loft program touches.

### Native compilation goes production

The `--native` backend (loft → Rust → rustc → standalone binary) is now
the default.  108 / 108 native tests pass; closures, generics, tuples,
JSON, and the viewer all compile + run identically under `--native` and
`--interpret`.  Use `--interpret` only when bisecting a native-only
regression.

Eight previously-tracked native codegen bugs closed (use-after-free in
heap-typed tail returns, text-concat type-dispatch, generic vector
struct returns, closure-tuple-field layout, parallel-queue native
runtime, and four more).

### `lib/markdown` — markdown renderer in loft

A standalone library: headings, bold, italic, inline code, fenced code,
links with anchor support, tables (with alignment), lists (ordered +
unordered + nested), images, autolinks for tracker tags, autolink
prefix configuration, image-URL rewriting.  Pure loft — no external
parser.  Used by the branch-review viewer and any future loft
documentation tool.

```loft
use markdown
html = markdown::render(source, "/tag/", "/img/", "")
```

### Smaller language wins

- **`@P274`** — `text + integer` concat now correctly converts the
  integer (was emitting `OpAppendText` with a raw i64; SIGSEGV in
  interp / E0614 in native).
- **`@P275`** — module-scope `const vector<T>` works under the
  default `--native` path (was only initialised under
  `--native-release`; default emit panicked at
  `stores.const_refs[NNN]`).  Side-fix: nested `OpConstRef` calls
  no longer accumulate `stor` prefixes in their substituted form
  (a substring-of-its-own-output bug in the codegen template
  rewriter).
- **`@P276`** — `(s[i] ?? '<c>') == '<c>'` now type-checks under
  `--native` (was rustc E0308: the pre-evaluated block holding
  the character lifted as `i32`, then the outer
  `OpConvIntFromCharacter` template compared it against `char`).
  Bind-then-compare (`c = s[i] ?? '*'; if c == 'b'`), else-if
  chains, and ordering compares (`<`/`>`) all work too.
- **`@P283`** — format-string interpolation of a self-slice-
  reassigned text PARAMETER no longer crashes either backend.
  Pattern: `fn f(rb: text, id: text) -> text { …; rb = rb[a..b];
  "[{id}] {rb}" }` was SIGSEGVing the interpreter and rejecting
  with rustc E0368 in native.  The work-buffer parameter
  promoted by `text_return` is `RefVar(Text)` (`&mut String`),
  but the codegen for `OpAppendText` / `OpClearText` /
  `OpFormatText` / `OpFormat{Int,Float,Single,Database}` /
  `OpAppendCharacter` on these targets emitted the local-String
  variants — interp treated the refvar slot as a `String` →
  SIGSEGV; native emitted `var += &*(…)` on `&mut String` →
  E0368.  Fix dispatches to the matching `Stack` variant for
  RefVar(Text) targets on both backends (mirrors the existing
  B7 OpAppendCharacter dispatch).
- **`@P259`-`@P261`** — closure / store-allocation / vector-field
  fixes (the closure-cell trio).
- **UTF-8** — `json_parse` now decodes 2/3/4-byte UTF-8 codepoints
  correctly (was widening byte-by-byte; `→` became `âââ`).
- **WebSocket binary frames** — `lib/server` exercises the binary
  path in production; multi-client games use it.
- Eight new P-issues filed from dogfood discovery (native codegen +
  parser quirks surfaced by writing real loft consumers); fixes
  scheduled across the next few releases.

### Workflow + project-management

- New `## Open work` sections in reference docs catalog
  enhancement opportunities discovered while building real consumers.
- DEVELOPMENT.md documents the "fix-on-the-spot vs canonical-home"
  workflow for handling discovered language gaps mid-feature work.
- Plan documentation reorganized: `plans/` for core-language work
  (capped at 2-3 active), `lib_plans/` for library work, `ROADMAP.md`
  as the prioritization view.
- Every PROBLEMS.md row now self-tags with `**@P<n>**` so the
  index unambiguously links each row to its references.

### Relative file paths are now program-relative — portable "program + assets" bundles

A relative file path — `file("assets/font.ttf")`, `read_file("data.bin")`,
`delete("out.tmp")` — now resolves against **the program's own directory** (the
source dir under `--interpret`, the executable's dir under `--native`), not the
process working directory.  An asset addressed relative to your program loads no
matter where the program is launched from:

```loft
f = file("assets/level1.dat");   // beside the program, wherever it runs from
```

This is what #255 needed: a bundled font worked from the source tree but vanished
under `--native` (which runs from a temp dir), because the path resolved against
the cwd.  **Absolute paths are never rewritten.**  Resolution is uniform across
`file()`, `exists()`, `read_file`/`write_file`, the `File` methods,
`delete`/`move`/`mkdir`, and image loads.

**CLI tools opt back into cwd** with a one-line file-top directive — a
*user-supplied* relative path then resolves against the working directory:

```loft
#cwd
fn main(args: vector<text>) { data = read_file(args[1]); }
```

Per-invocation, `LOFT_PATHS=program` / `LOFT_PATHS=cwd` overrides both.
`source_dir()` returns the anchor and now works under `--native` (was empty
before).

**Breaking change** — a program that read or wrote a relative path expecting the
*working directory* now needs `#cwd` at the top.  The in-tree corpus that did so
(13 file-I/O tests) was migrated in this release.

### Faster startup, automatically — the program cache is on by default

Running the same program again is now **~3× faster to start**: the first
run caches the fully-parsed program (the standard library, every library
you `use`, and your script) next to your other caches, and later runs of
the unchanged program skip parsing entirely.  It just works — no flag to
set.  If anything the program reads changes, the cache notices and
re-parses, so you never get a stale result.

- **Turn it off** with `LOFT_NO_CACHE=1` (e.g. for one-shot batch jobs
  where the first-run save isn't worth it).
- **Cap its size** with `LOFT_CACHE_MAX_MB` (default 512 MiB); the oldest
  bundles are evicted past the limit.
- It automatically stays **off inside `cargo run` / `cargo test`**, so
  building the compiler never serves a stale parse.

### File `+=` is now append-only — and `file.sync()` lets you flush

`f += value` now **appends** to the end of the file, matching how
`vector += [elem]` and `text += "more"` work on the other collection
types.  Earlier writes are preserved when you re-open the file:

```loft
{f = file("log.txt"); f += "first\n";  f.sync(); }
{f = file("log.txt"); f += "second\n"; f.sync(); }
{f = file("log.txt"); f += "third\n";  f.sync(); }
// Result: 19 bytes — "first\nsecond\nthird\n", not just "third\n".
```

Use `f.sync()` between log records or block boundaries to guarantee
the buffered bytes have landed on disk before the next write is
issued.  Returns `true` on success; on `Directory` / `NotExists` the
call short-circuits to `false`.

**Breaking change** — code that relied on `f += …` truncating the file
on first re-open now needs to call `f.set_file_size(0)` (or
`f#size = 0`) explicitly before the first write.  Updated call sites
in this release: `tools/audience-demo/single_port_server.loft`,
`lib/world/src/world.loft`, `lib/graphics/src/glb.loft`,
`scripts/build-playground-examples.loft`.  Explicit offsets via
`f#next = N` still overwrite at offset `N`, so the snapshot idiom
(fixed-slot headers, overwrite-in-place) keeps working.

### Interpreter no longer corrupts memory on deep recursion

The interpreter's value stack now grows on demand.  Previously it was
a fixed 8 KB buffer that never expanded, so a program that nested
function calls deeply enough (roughly 40+ frames carrying a handful of
locals) would silently write past the buffer and corrupt the heap —
usually surfacing as a confusing "double free or corruption" abort
*after* the program had finished printing its output.  Deeply
recursive interpreted programs now run correctly (the `--native`
backend was never affected, as it uses the real machine stack).

## 0.8.4 — 2026-04-24 — Awesome Brick Buster

This release focuses on **the web**: your loft programs can now fetch
URLs, serve HTTP, parse JSON, and even run entirely inside a browser tab.
The headline is **Brick Buster** — a full arcade game, paddle + ball +
powerups + music + levels + high score, that you can share with a friend
via a single URL.

### JSON — read and write structured data

```loft
v = json_parse("{\"name\":\"Alice\",\"age\":30}")
println(v.field("name").as_text())   // Alice
println(v.to_json_pretty())          // formatted output
```

- `json_parse(text)` turns JSON into a value you can explore.
- Bad input returns a null value instead of crashing.  Ask
  `json_errors()` what went wrong.
- Build JSON from code with `json_number`, `json_string`,
  `json_array`, `json_object`, ...
- Read it back with `field("key")`, `item(index)`, `len()`, `keys()`.
- `MyStruct.parse(json_value)` fills a struct from JSON in one line.

### HTTP — talk to the web

```loft
use web
r = http_get("https://example.com")
if r.ok() { println(r.body) }
```

- `http_get`, `http_post`, `http_put`, `http_delete` — straightforward
  blocking calls that return an `HttpResponse` with `.status`, `.body`,
  and `.ok()`.
- `..._h` variants accept custom headers: `http_get_h(url, ["Accept: application/json"])`.
- A simple HTTP **server** is also available: `for req in listen(8080) { respond(req, ...) }`.

### Lighting that actually lights

The 3D renderer's PBR shader now uses the light colours and intensity
you pass in.  Previously the `Light` struct was accepted by the
scene-graph but the shader ignored `color_r/g/b`, `intensity`, and all
point lights — every scene looked as if lit by a single neutral-white
directional.

- A directional light's `intensity` scales its contribution.
- A scene's first **point light** is now rendered (quadratic
  attenuation; no shadow yet).
- Goldens for five of the graphics examples are checked in as
  regression guards — a shader tweak that breaks lighting is caught by
  a pixel-diff test.

### Games in the browser

- **Brick Buster** — a complete arcade game (paddle, ball, powerups,
  music, levels, high score) that runs in your browser and on the
  desktop.  Try it at
  <https://loft-lang.org/loft/brick-buster.html>.
- **Graphics gallery** — 24 WebGL demos, from hello-triangle to
  physically-based rendering.
- `loft --html program.loft` produces a single folder you can drop on
  any static web host.

### Easier code, clearer errors

- `parallel { }` really runs in parallel now (one OS thread per arm).
- `x ?? return err` — one line instead of a two-line null check.
- `type Handler = fn(Request) -> Response` — name function and tuple
  types.
- Any type with `fn next(self) -> Item?` can be used in `for x in val`.
- When the interpreter hits a fatal error, it now tells you *which
  function and line* triggered it before exiting.

### A gentler language

- `integer` is now 64-bit everywhere.  Big numbers like
  `9_876_543_210` just work — no suffix required.
- The old `long` type and `33l` literal suffix are gone; use `integer`
  and `33`.
- Three crashes involving `match` on complex types are fixed —
  character interpolation, uneven match arms, and chained native calls
  no longer leak memory.

### Native editor & tooling

- **Native Moros editor** — a full OpenGL editor ships as a standalone
  app you can distribute without installing loft.
- `loft --dump file.loft` — show the compiled bytecode without running
  the program.  Handy when something compiles oddly.
- New test runner: `scripts/find_problems.sh --bg` runs the whole suite
  in the background; check in with `--peek` or `--wait`.

---

### Closures you can return

Functions that return a closure now work correctly, including when the
closure captures variables from the enclosing scope:

```loft
fn make_greeter(prefix: text) -> fn(text) -> text {
    |name| { "{prefix}, {name}!" }
}
hello = make_greeter("Hi")
println(hello("Ada"))   // Hi, Ada!
```

Capturing closures also work with `map` and `filter`:

```loft
factor = 10
big = map(nums, |x| { x * factor })
```

### Quality-of-life fixes

- **Typos stop compilation.**  `y = unknown_thing` now fails with a
  clear error instead of silently creating a garbage value.
- **`rev(vector)`** — you can now iterate a plain vector in reverse.
- **Format strings** — `"{n:<5}"` (left-align), `"{n:^5}"` (centre) and
  `"{f:.0}"` (zero decimals) all behave the way you'd expect.
- **File reading** — `file.lines()` now returns text after the last
  newline, not just full lines.
- **Sorted collections** — descending primary-key ranges return
  correct results in every mode.
- **Windows paths** — native compilation correctly escapes `\` in file
  paths.

### Faster programs

- The compiler does arithmetic at compile time where it can, so
  `[for i in 0..100 { i * 2 }]` becomes a ready-made vector instead of
  a loop.
- `par(...)` automatically picks a lighter, faster worker when your
  work doesn't need its own scratch memory — no syntax change.

### Better docs

- New pages on **pattern matching** and **format strings**.
- Expanded chapters on images, threading, and generics.
- 137-page PDF reference regenerated.

---

## 0.8.3 — 2026-03-27 — WebAssembly!

Loft now runs in the browser.  The playground at
<https://loft-lang.org/loft/playground.html> compiles and executes
loft programs entirely in your browser tab — no server involved.

Behind the scenes:

- A virtual in-memory filesystem for browser tests.
- Captured `println` output for the playground.
- A stable plugin protocol so native extensions (imaging, random, web)
  can be loaded at runtime.
- String-heavy programs are faster thanks to format-string
  pre-allocation.

---

## 0.8.2 — 2026-03-24

### Lambdas

Write throw-away functions inline:

```loft
doubled = map([1, 2, 3], |x| { x * 2 })
```

The short form `|x| { ... }` infers types from where you use it.  Use
the long form `fn(x: integer) -> integer { ... }` when you want them
explicit.

### Named arguments and defaults

```loft
fn connect(host: text, port: integer = 80, tls: boolean = true) { ... }

connect("localhost")                       // uses both defaults
connect("localhost", tls: false)           // skips port by name
```

### Native compilation

Ship your loft program as a real native binary:

- `loft --native file.loft` — compile and run via `rustc`.
- `loft --native-emit out.rs` — save the generated Rust source.
- `loft --native-wasm out.wasm` — compile to WebAssembly.

### JSON, computed fields, field constraints

- `"{value:j}"` serialises any struct to JSON.
- `Type.parse(json_text)` parses JSON back into a struct.
- `computed(expr)` fields are recalculated on every read, no storage
  needed: `area: float computed(PI * $.r * $.r)`.
- `assert(...)` clauses on struct fields validate every write.

### Small but welcome

- Workers started with `par(...)` can now return `text` and enum
  values, not just numbers.
- `fn` prefix dropped on function references: write `apply(double, 7)`,
  not `apply(fn double, 7)`.
- `pub` is now required to expose a definition to other files — this
  keeps your module boundaries tidy.

### Clearer errors

- Using `string` as a type suggests `text` instead of a generic error.
- Six common mistakes now come with a fix suggestion.
- Several crashes on unusual input have become proper error messages.

### Bug fixes

- `c + d` on two characters now produces text, not a crash.
- Empty vector literal `[]` as an argument no longer crashes.
- `v += other_vec` on text-bearing vectors no longer corrupts data.
- `map`, `filter`, and `reduce` no longer trip over their own internal
  slots.

---

## 0.8.0 — 2026-03-17

### Match expressions

Pattern-match enums, structs, and scalars:

```loft
match shape {
    Circle { r } => PI * pow(r, 2.0),
    Rect { w, h } => w * h,
}
```

- The compiler checks that you cover every case.
- Supports `North | South =>` (or-patterns), `if r > 0.0` (guards),
  `1..=9` (ranges), null patterns, character patterns, and full
  `{ ... }` block bodies.

### Formatter

- `loft --format file.loft` — format in place.
- `loft --format-check file.loft` — fails if not formatted; useful in
  CI.

### Imports

- `use mylib::*` — bring in everything.
- `use mylib::Point, add` — pick out just what you need.
- Local definitions always win over imported ones.

### Higher-order helpers

```loft
doubles = map(numbers, fn double)
evens   = filter(numbers, fn is_even)
total   = reduce(numbers, fn add, 0)
```

### Testing made easier

- `loft --tests file.loft::test_name` — run a single test.
- `loft --tests 'file.loft::{a,b}'` — run a selection.
- `loft --tests --native` — compile tests to a native binary first.

### New standard-library helpers

- `now()` — milliseconds since 1970.
- `ticks()` — microseconds since program start, monotonic.
- `mkdir(path)` / `mkdir_all(path)` — make directories.
- `vector.clear()` — empty a vector.

### Clearer warnings

- Division or modulo by a constant zero.
- Unused loop variables (silence with `for _i in ...`).
- Unreachable code after `return`, `break`, or `continue`.
- Redundant null checks on `not null` fields.

### Bug fixes

- `x << 0` and `x >> 0` now return `x` instead of null.
- `NaN != x` now returns `true` (it was wrongly `false`).
- `??` works correctly with floats.
- Using `if` as an expression without `else` is now a compile error
  rather than silently returning null.
- Assigning `null` to a struct field no longer crashes.
- `sorted[key] = null` and `hash[key] = null` remove the entry, as
  documented.

---

## 0.1.0 — 2026-03-15 — First release

The core language, in one place.

### Types and values

- **Static types with inference** — no type annotations on locals; the
  compiler figures out the type from the first assignment.
- **Null safety** — every value may be null unless declared `not
  null`; null propagates through arithmetic; `?? default` supplies a
  fallback.
- **Primitives** — `boolean`, `integer`, `long`, `float`, `single`,
  `character`, `text`.
- **Structs** — named records: `Point { x: 1.0, y: 2.0 }`.
- **Enums** — both plain enums and struct-enums (variants with fields
  and per-variant methods).

### Control flow

- `if`/`else`, `for`/`in`, `break`, `continue`, `return`.
- For-loop extras — inline filter (`for x in v if x > 0`), loop
  attributes (`x#first`, `x#count`, `x#index`), in-loop removal
  (`v#remove`).

### Working with collections

- `[for x in v { expr }]` — vector comprehensions.
- `vector<T>` (dynamic array), `sorted<T>` (ordered tree),
  `index<T>` (multi-key tree), `hash<T>` (hash table).

### Text and formatting

- `"Hello {name}, score: {score:.2}"` — string interpolation with
  format specifiers.

### Other

- **Parallel execution** — `for a in items par(b=worker(a), 4) { ... }`
  spreads the work across CPU cores.
- **File I/O** — read, write, seek, directory listing, PNG images.
- **Logging** — `log_info`, `log_warn`, `log_error` with source
  location and rate limiting.
- **Libraries** — `use mylib;` imports from `.loft` files.

---

## Version comparison links

- [Unreleased vs 2026-06](https://github.com/loft-lang/loft/compare/v2026.6.0...main)
- [2026-06 (2026.6.0)](https://github.com/loft-lang/loft/compare/v0.8.5...v2026.6.0)
- [0.8.5](https://github.com/loft-lang/loft/compare/v0.8.4...v0.8.5)
- [0.8.4](https://github.com/loft-lang/loft/compare/v0.8.3...v0.8.4)
- [0.8.3](https://github.com/loft-lang/loft/compare/v0.8.2...v0.8.3)
- [0.8.2](https://github.com/loft-lang/loft/compare/v0.8.0...v0.8.2)
- [0.8.0](https://github.com/loft-lang/loft/releases/tag/v0.8.0) — the first tagged release
- 0.1.0 — pre-dates tagging (no release tag exists)
