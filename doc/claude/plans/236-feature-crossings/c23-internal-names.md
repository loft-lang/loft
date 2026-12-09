# C23 — What the language keeps for itself in a program's namespaces

**Status: evaluated 2026-12-09; C23-R3 and C23-R4 ruled, the mechanisms recommended and
not ruled.**  Measured on `main` at
`3a1ff6f65`, interpreter and `--native`.  The companion of
[c23-named-hooks.md](c23-named-hooks.md), which holds the definitions the compiler calls by
their name; the cells are in [probes/c23-named-hooks/](probes/c23-named-hooks/) (`inside/`,
`helpers/`, `names/`, `reach/`, `private/`).

## The question, and the goal it serves

The owner (2026-12-09): *"evaluate what we can push out of the namespace that is only used
internally"*, *"include the internal only variables we define here too"*, and the goal:
*"lets get rid of the python curse where language internals bleed into any program with more
than passing complexity."*

**C23-R3 (owner): a program neither writes nor meets a name the language made for itself.**
The inventory below is every such name that sits in a space where a program writes names:
functions, types and variables.

## The inventory

Counted from `default/` (every declaration), `src/` (every name the compiler gives a
variable), and held against every program on this machine: 3 libraries and `lib/`
(327 files), 4 consumer applications (407), the suite (3,083), `tests/` (1,355) and the
self-hosted compiler (572).

| what the language keeps | how many | a program can define the name | a program can use it | a library or consumer uses it |
|---|---|---|---|---|
| operator functions `Op…` | 390, in 22 groups | `fn OpMine` is accepted; a stdlib name is refused | 18 of 22 group names answer a call (`reach/r01`) | none |
| compiler-only functions, not `pub` | 52: 20 `parallel_…`, 9 `__…`, 23 others | refused, "reserved" (`helpers/p02`, `p05`) | callable (`helpers/p01`–`p06`) | none |
| compiler-only functions that are `pub` | 5: `struct_from_jsonvalue`, `struct_to_json`, `struct_to_json_pretty`, `reflect_field`, `reflect_field_path` | refused, "reserved" (`inside/t02`) | callable, with a raw type number as argument (`inside/t01`) | none; no program anywhere, no user doc |
| internal types | 4: `__word`, `__fword`, `enumerate`, `keys_definition` | — | nameable (`names/n05`, `inside/t03`) | none |
| hooks written as a plain `fn` | 3 families | [c23-named-hooks.md](c23-named-hooks.md) | | none |
| the compiler's own variables | 246 name families: 183 start `__`, 63 start `_` | **yes — a program writes `_x` today** | — | below |

Two of the 52 are met by a program today, and they point opposite ways.  `yield_frame` is
called by a test program and described where it is declared as a function for programs: it
is the one that belongs `pub`.  `get_store_lock` is read in one test's assertion.  The
self-hosted compiler's runtime calls three (`os_temp_dir`, `os_cache_dir`,
`get_store_lock`) and declares four functions of its own under the stdlib's names.

`pub` in `default/` is therefore not what separates the two kinds today: one function for
programs is not `pub`, five the compiler alone emits are.

## The compiler's own variables

The compiler tells its own variables from a program's by the name.  34 places test for a
leading `_`, about 95 more for a leading `__`, and others for one family (`_mv_`, `_elm_`,
`_ncr_`, `__ref_`, `__vdb_`).  Fourteen small programs were run under every one of the 246
family names, numbered as the compiler numbers them, against the same program with the
variable named `zz`.  A variable's name must not change an answer.

| a program's variable is named | what changes, both backends | cells |
|---|---|---|
| **anything starting with `_`** | **a bind of a struct element or field is a view where every other name copies**: `_e = v[1]; _e.a = 9` writes the vector, and `_e` reads a later write to `v[1]` | `inside/v01`–`v04` |
| `__work_1` | 12 of the 14 programs: a wrong value (`xxy` for `xay`), an empty line, a crash, a Rust panic | `names/n01`, `n02`, `inside/v07` |
| `__ref_1` | another record is read, then a store is freed twice | `names/n03` |
| `__vdb_1` | five programs refused, naming a type no program wrote (`main_vector<integer>`) | `inside/v05` |
| `_elm_1` | a Rust panic on the interpreter; `null null 8589934495` and a store freed twice compiled | `inside/v06` |
| `__brk_1`, `_vec_1`, `_elm_1` as a loop variable | refused, by a message about `#break` or a local nobody wrote | — |

The first row is not a collision with one temporary: it is every underscore name.  The rule
ruled in P2 (a bind copies, `&` is the link) holds for `e` and not for `_e`.  No library or
consumer binds a struct element to an underscore name and writes through it, so no shipped
program answers wrong today; the names are in daily use all the same — 55 binds and 215 loop
variables in the consumers, 212 loop variables and 31 parameters in the libraries.  The user
docs searched state no meaning for a leading underscore.

## Ruled — C23-R4 (owner, 2026-12-09)

*"1. is off the table... __ is nothing special.. we keep everything we define OUT of the
namespace"*, *"and Op is also nothing special, we keep the stdlib definitions private there
so they can be defined freely outside of stdlib and influence nothing"*, and *"as I said..
we create a clean namespace.. create simple mechanisms to get it there."*

**No spelling is the language's.**  A program may write any identifier — `__x`, `_e`,
`OpAddInt`, `parallel_for` — and it is the program's own name: it defines nothing of the
language's, reaches nothing of the language's and changes no answer.  What the language
defines for itself is not in a namespace a program writes in.

The ruling withdraws two rules this page recommended before it — a `__` prefix kept for the
language, and `Op…` kept for the stdlib — and the rename of 49 helpers that went with them.

## The mechanisms — recommended, not ruled

Two.  Each is in the build today for another purpose, and each has one place to be applied.

### 1. The standard library is a library: a program sees its `pub` items

A library already keeps its private definitions out of the program that uses it, on both
backends: a program defines its own `helper` beside a library's private `helper` and each
caller gets its own (`private/q01`); it cannot call the library's (`q02`); it declares its
own `Hidden` beside the library's private type of that name (`q03`).

The stdlib is the one library this does not hold for, at one place.  A name that is not the
program's own is looked up in the stdlib's table next, and that lookup answers with any
definition there, `pub` or not (`lookup_or_std` in `src/data.rs`).  Every stdlib definition
is in every program's namespace through that one line.  Answering with `pub` definitions
only puts the stdlib under the rule its users' libraries obey, and no name changes.

| what leaves a program's namespace | how many | already not `pub` |
|---|---|---|
| operator functions `Op…` | 390 | all 390 |
| compiler-only functions | 52 | all 52 |
| internal types `__word`, `__fword`, `enumerate`, `keys_definition` | 4 | all 4 |
| the lowering targets (`struct_to_json`, `reflect_field`, …) | 5 | none: they drop `pub` |

What it asks of the stdlib and the compiler, counted:

- **9 type names gain `pub`.**  `vector`, `hash`, `sorted`, `index`, `reference`,
  `iterator`, `radix`, `spatial` and `trie` are declared without it and are written in
  every program; `yield_frame` gains it too.
- **The compiler asks the stdlib's own table.**  It looks 33 of the private functions up by
  a literal name at 51 places.  The call that asks one source by number exists
  (`source_nr(0, …)`, 26 uses).
- **A prefix test also asks whose definition it is.**  The five places that take a function
  for a parallel builtin by `starts_with("n_parallel_")` ask in addition whether the
  definition is the stdlib's (`is_stdlib_source`, 46 uses).  A program's `parallel_mine` is
  then not one, and `names/n06` answers `909` with no rename.
- **Three gates that make `Op` special go.**  The "reserved" refusal reads `pub` names only
  (`private/q05`, `q06`, `helpers/p02`, `p05` then compile).  A written call no longer
  reaches the operator table by a group name (`reach/r01`).  The naming rule stops exempting
  `Op…`: a program's `fn OpMine` is refused as `fn FooBar` is, for its capitals, and the
  stdlib's `fn OpAddInt` is admitted for where it is written, not for how it is spelled.

Among the `Op` names only functions leak.  A program's `struct OpAddInt`, `struct OpAdd` and a variant
named `OpDrop` are accepted today and `+` keeps its meaning; so is its `fn OpAdd`, a group
name (`private/q04`).

Open inside this mechanism: the self-hosted compiler calls `os_temp_dir`, `os_cache_dir` and
`get_store_lock` and names `enumerate` and `keys_definition`; one test reads
`get_store_lock`.  Each of the five becomes `pub`, or the self-hosted compiler is loaded on
the stdlib's side of the line.

### 2. A name the compiler makes is one no program can write

`#` is not a character of an identifier.  The build already uses that: a loop's `x#index`
and `x#count`, the operator keys such as `#plus` (@C176), the fields the compiler adds
to a record.  18 places ask a name for it, and the C backend already spells such names.

The compiler's variables do not use it.  They are named from the identifier alphabet
(`__ref_1`, `_elm_1`), and about 400 lines in 116 files decide what a variable is by
reading that spelling — 34 of them read one leading `_`, which is why a program's `_e`
binds as a view (`inside/v02`).  The names are made in few places: one constructor
(`Variables::unique`, 223 callers) for the numbered variables, and 148 `format!` sites in
83 families for the rest — more variables, and the functions and types the compiler makes
(`__lambda_…`, `__tuple…`, `__nullable…`).

The mechanism: those places put `#` in the name, and "the compiler made this" is one
predicate that reads it.  No program name can then equal a compiler name, and no test of a
spelling can take a program's name for the compiler's.  `inside/v02`–`v04` answer as `v01`
does; `names/n01`–`n04` and `inside/v05`–`v07` become ordinary programs.

The hooks are the third group and are ruled already: an `operator` definition, keyed behind
`#` (C23-R1).

### What keeps it so

Two guards, each a reading of source and neither a run-time check.  A generated program
defines every stdlib name that is not `pub`, as a function, and compiles and answers as it
does without them: the stdlib's next helper cannot land in a program's namespace.  And no
line of `src/` decides what a name is by a prefix a program can write.  A message that
prints a name carrying `#` is the same reading turned on the diagnostics; 10 of the 601
messages the probe programs drew show a compiler-made name today.

A program's namespaces then hold what it defines, the stdlib's documented `pub` names and
`main`.

Measured: `private/q01`–`q06` and every row of both tables above on both backends; the
counts; that the type namespace is already free.  Assumed, not built: that every private
stdlib function the compiler needs is reached at one of the 51 literal lookups or the 5
prefix tests (a lookup built from a computed name was not searched for); that none of the 34
tests of a leading `_` is a lint's "deliberately unused" reading, which a program is meant to
reach and which would stay; and that nothing outside this machine calls one of the 57
functions that leave.

## Not probed

The 14 programs are one shape each; a name that changes nothing in them can change another
shape.  A struct field, a function or a type of a program's own named from the 246
families (a parameter and a field were tried once each and answered right).  The 22 other
helpers one by one.  What a library's native part names.
