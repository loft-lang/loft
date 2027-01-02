# Who decides how a list holds its items

The design behind S12 of [the strict rules](strict-rules.md).  Nothing of it is built.

## What goes wrong without it

A `reference<Item>` in a record names an item for as long as that record lives.  An item that lies inside a
`vector` moves when the vector grows, shifts or sorts, and nothing records who names it (@C145).  So loft lays
out every list of a type with linked items (`array`, `ordered`) as soon as one record of the program keeps a
reference to that type (`@FR-H-LongRef`).

A library is compiled before its programs are known.  When a program keeps the first reference to a library's
type, the layout of that type changes after the library was compiled.  Today the library is then parsed and
built again (`per_file_build::layouts_moved`).  Two versions of each routine are no way out: the layout is in
the IR and in every rewrite that reads it, so a routine over several types would need one version for each
combination (owner).

## The rule

**The library decides, for each type, what its users get.**  Both kinds exist, with their rules:

| | Written | May be kept in a record | The list under it |
|---|---|---|---|
| full | `reference<Item>` (`@FR-H-LongRef`) | yes | may grow, shift, sort; its items are linked, which makes every list of `Item` slower to read |
| simple | `&Item` (`@FR-H-ShortRef`) | no: a variable or a parameter | the items lie in the vector; inside one function the link follows its item (`@FR-E-Place`) |

A library offers the full one by having a `reference<Item>` of its own.

**Where a library offers only the simple one, the program chooses** when it keeps a `reference` to an item of its list:

- it does not change that list any more: a plain `vector`, and the reference stays right; or
- the list is an `array<Item>`, whose items never move.

**Neither has to be written where the compiler can tell** (owner).  `vector<Item>` is enough when everything that can
change the list is in view: a local list, or one in a type or a field that is not `pub`, which only its own file
reaches.  A function that is called says which fields it changes.  If the list changes, the compiler makes it an
`array`; if not, it stays a plain vector.

**It is written where the compiler cannot tell**: `const vector<Item>` or `array<Item>`.  That is a `pub` list another
file could change, and a list for which a circle of calls leaves doubt.  The error names the ways out.  A list that
has to be an `array` and goes to a function compiled for a `vector` is an error too.

A program can also keep a reference to a record of its own that holds the library's: `struct Mine { item: Item }` and
`reference<Mine>`.

All of it is decided while compiling.  Nothing is tested while the program runs.

## What was tried

Both backends, on the build of `main`:

| Program | Answer |
|---|---|
| a list in a field `items: const vector<Item>`: `+=`, a link to it that grows it, a call that may change it | refused |
| the same: an item kept by a reference, and the item itself changed | right |
| the same: the whole list replaced | allowed; the kept reference reads null |
| a field that is not `pub`, written or linked from another file | refused |
| a library with a `reference<Item>` of its own; the program keeps an item, also through a function, then inserts | right |
| the record of the program's own around the library's type | right |
| `array<T>` written in a program | no such type yet |

## To show before it is built

Each with a program that has to be refused and one that has to work.

1. The choice the compiler makes is the same for every order of the files, and after an edit of another file.
2. How many known programs have to write `const` or `array`.  By a search of the text, 52 test and compiler files
   keep an item of a list, and in 29 of them the list changes too; no file of the libraries and the games does.
3. The types of a library that only a program keeps today: `ir::Bundle` in loft in loft, and `gpu::Texture` in the
   graphics library, if that is another library than the one that declares it.
4. `array<T>` and `ordered<T[k]>` as written types, in both halves.
5. Settled (owner): a function that answers `reference<Item>` gives a fresh value, as every function does
   (`@FR-F-Ret`); `-> &Item` is the way to answer the item itself.  What is stored in a `reference` field from
   such an answer, or from a plain variable, names that copy, with a warning for the first (loft#3730,
   loft#3731).  Where the caller only reads, the copy is left out by the caller, from a fact in the callee's
   header and with one body of the callee (loft#3171).

The libraries change first, in the order of the tree.  Then each known program is checked against them and changed
where it needs it: this is a change of the language, and S10 does not speak about it.
