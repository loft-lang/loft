# C23 — What the language keeps for itself in a program's namespaces

**Status: evaluated 2026-12-09, recommendation not ruled.**  Measured on `main` at
`3a1ff6f65`, interpreter and `--native`.  The companion of
[c23-named-hooks.md](c23-named-hooks.md), which holds the definitions the compiler calls by
their name; the cells are in [probes/c23-named-hooks/](probes/c23-named-hooks/) (`inside/`,
`helpers/`, `names/`, `reach/`).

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

## What can be pushed out — recommended, not ruled

**Everything in the inventory, with three rules and no new mechanism.**

1. **`__` belongs to the language.**  An identifier that starts with `__` is refused where a
   program's source is read.  No program on this machine writes one, so it costs nothing,
   and it closes at one place: the 9 helpers already named so, `__word` and `__fword`, the
   183 variable families, `__lambda_…`, and every one of the 95 tests that take `__` to mean
   "the compiler made this".
2. **What only the compiler uses carries that prefix.**  In `default/`: the 20 `parallel_…`
   and the 22 other helpers, the 5 `pub` lowering targets, `enumerate` and `keys_definition`
   — 49 renames — and `yield_frame` becomes `pub`.  In the compiler: the 63 variable
   families that start with one `_`, and the 34 tests of a leading `_` that mean "the
   compiler made this".  A program's `_e` is then an ordinary name, and `inside/v02`–`v04`
   answer as `v01` does.
3. **`Op…` belongs to the stdlib.**  A function name or a call that starts with `Op` and a
   capital is refused in a program; the hooks leave by C23-R1.

A program's namespaces then hold the stdlib's documented `pub` names, the keywords and
`main`.  Two guards keep it so, both a reading of source and neither a run-time check:
"every free function and type of `default/` is `pub` or starts with `__`", and "no test of a
variable's name in `src/` reads a prefix a program can write".

What the rename frees: a program may define `parallel_for`, `vector_sum_int`,
`struct_to_json` and 44 more names it is refused today.

Measured: every row of both tables on both backends; the counts.  Assumed, not built: that
none of the 34 underscore tests is the lint's "deliberately unused" reading, which a program
is meant to reach — those stay, and they are the ones that change no code; and that the
self-hosted compiler, which is the language and not a program, is admitted to `__` names
the way `default/` is.

## Not probed

The 14 programs are one shape each; a name that changes nothing in them can change another
shape.  A struct field, a function or a type of a program's own named from the 246
families (a parameter and a field were tried once each and answered right).  The 22 other
helpers one by one.  What a library's native part names.
