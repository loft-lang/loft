# C23 — What the language keeps for itself in a program's namespaces

**Status: evaluated 2026-12-09; C23-R3 to C23-R8 ruled: mechanism 1 taken with its filter
where a written name is resolved (C23-R6); mechanism 2 taken as the kind of a name in its
type (C23-R7), after its first form (not entered) was found not to hold.  Built: C23-R5, `(I-LoopWord)` in [formal/iteration.md](../../formal/iteration.md) — an assignment, a `&` argument and a `&` link of a loop word are refused on both front ends.  C23-R6, R2 and R8, `(F-Std)` in [formal/calls.md](../../formal/calls.md): a written name reaches the stdlib's `pub` items only (`Data::written_nr`), the compiler's `def_nr` answers a private stdlib item before a program's definition of that name, the nine types and `yield_frame` are `pub` and the five lowering targets are not, `OpAdd(…)` is unknown, the `parallel_` tests ask for the stdlib's definition, and the four self-hosted calls use the `pub` surface, and the self-hosted front end takes the same lookups (`el::def_nr`, `written_nr`, `written_or_own`, `look_written`); the guard is `tests/stdlib_namespace.rs` (446 names, 99235 on both backends: the 97461 above was counted before those `pub` changes).  Built 2026-12-11, after the daily release of 2026-12-10: a program's `fn Op…` is refused for its capitals, with `retired-operator-function` naming the operator to write where one backs the name (`Parser::refuse_op_named_function`, `(Op-Std)`).**  Measured on `main` at
`3a1ff6f65`, interpreter and `--native`.  The companion of
[c23-named-hooks.md](c23-named-hooks.md), which holds the definitions the compiler calls by
their name; the cells are in [probes/c23-named-hooks/](probes/c23-named-hooks/) (`inside/`,
`helpers/`, `names/`, `reach/`, `private/`, `door/`).

**What "a release" means for the steps held here (owner, 2026-12-10).**  A daily release counts
([RELEASE.md § Release cadence](../../RELEASE.md#release-cadence)): a step held "for the release
after" or "until a release carries it" may go once a daily build carries the step before it.  The PR of 2026-12-10 is that daily
build for C23: after it the libraries' direction is settled, and the held steps continue on
2026-12-11 —
the lower-case exemption for a program's `fn Op…` (C23-R6), which goes with
C23-R1's old hook spelling (built that day).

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

## The mechanisms — the first ruled (C23-R6), the second recommended

Both are ruled now (C23-R6, C23-R7); the heading keeps its anchor.

Two.  Each is in the build today for another purpose, and each has one place to be applied.

### 1. The standard library is a library: a program sees its `pub` items

**Ruled — C23-R6 (owner, 2026-12-09): taken, the filter where a written name is resolved
(A2).**  *"take A2"*.  For the builder: the parser's resolution of an identifier a program
wrote skips a stdlib definition that is not `pub`; `def_nr` and the compiler's 1,330
lookups stay as they are; the 9 types and `yield_frame` gain `pub`; the three `Op` gates
go; `private/guard_private_names.py` prints `97461` on both backends when it is built.
The self-hosted compiler's five names: ruled C23-R8, below.

A library already keeps its private definitions out of the program that uses it, on both
backends: a program defines its own `helper` beside a library's private `helper` and each
caller gets its own (`private/q01`); it cannot call the library's (`q02`); it declares its
own `Hidden` beside the library's private type of that name (`q03`).

The stdlib is the one library this does not hold for, at one place.  A name that is not the
program's own is looked up in the stdlib's table next, and that lookup answers with any
definition there, `pub` or not (`lookup_or_std` in `src/data.rs`).  Every stdlib definition
is in every program's namespace through that one line.  The compiler's own lookups go
through the same line, so the filter cannot go there without moving them: answering a
program's written names with `pub` definitions only puts the stdlib under the rule its
users' libraries obey, and no name changes.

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
- **The compiler keeps reaching what it needs.**  It asks 183 private stdlib functions by a
  literal name at 1,108 places (1,042 of them an `Op…`), and builds a name at 222 more
  (`OpSet{}`, `t_{}{name}_OpDropAll`, `n_{name}`).  Where the filter goes decides whether
  those sites change: § Where the filter goes, below.  (An earlier count here, 33 names at
  51 places, left the `Op…` functions out.)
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

#### Where the filter goes — the alternatives, counted

Every alternative gives a program the same namespace, so this is the builder's choice by
the owner's rule, and the counts below are what makes one of them simple.

| | A1 — in the fallback | A2 — where a written name is resolved | C — names a program cannot spell |
|---|---|---|---|
| the change | `lookup_or_std` answers a stdlib definition only when it is `pub`; the compiler asks the stdlib's own table (`source_nr(0, …)`) | the parser's resolution of an identifier the program wrote skips a stdlib definition that is not `pub`; `def_nr` is untouched | the 442 functions and 13 types renamed into a spelling the lexer never produces; lookups unchanged |
| sites | 1,108 literal + up to 222 computed lookups switch tables | at most 158 parser lookups by a computed name; which of them resolve a written name is not identified | 503 distinct `Op…` names spelled on 6,712 lines of `src/` and 9,588 times in `selfhost/`; the C backend derives its names from them |
| a site missed | 226 of those sites test for "not found" and take another path: wrong without a word | a private name stays reachable: the guard below reports it | an unknown name: loud |

**Recommended, and ruled (C23-R6): A2.**  It touches the fewest sites, and a site it misses is caught by a guard,
not by a user.  A1 makes a missed site silent at 226 places; C costs a rename of the
operator table for the answer A gives.

**The guard, built.**  `private/guard_private_names.py` writes a program that defines every
stdlib function not marked `pub` (442), each answering its index, and sums them: `97461`
under C23-R4.  Today both backends refuse all 442 as "reserved", so the guard can fail.

**What a library's `pub` names do, and so the stdlib's.**  The rule this mechanism borrows
covers private names only.  A program that defines a `pub` name it imports with
`use lib::*` is refused ("Cannot redefine"); with `use lib;` both live, the program's
bare and the library's qualified.  The stdlib's `pub` names act as the starred import
today: a program's `fn float_from_bits` is refused as "reserved", a program's `abs` on
`integer` is refused, and its `abs` on its own type is admitted beside the stdlib's
(measured, both backends).  Mechanism 1 leaves that as it is.

#### The self-hosted compiler's five names — ruled C23-R8

**Ruled — C23-R8 (owner, 2026-12-09): R, the four calls use the `pub` surface.**  *"take
R"*.  For the builder, with C23-R6: `os_temp_dir()` → `temp_dir() ?? ""` and
`os_cache_dir()` → `cache_dir() ?? ""` in `selfhost/src/natives.loft`; `get_store_lock(e)` →
a write's `else` arm in `selfhost/kernels/stores.loft` and the `tests/scripts` file.  No
name becomes `pub`.

Five private names appear in loft source outside the stdlib.  Read per use, two are not
reached through a program's namespace at all: `"enumerate"` and `"keys_definition"` are
strings the self-hosted compiler looks up in its own tables (`el::def_nr(e, "enumerate")`,
6 + 1 uses), as `def_nr` is in `src/`; C23-R6 does not touch them.  The other three are
calls, at four places: `os_temp_dir()` and `os_cache_dir()` in `selfhost/src/natives.loft`
(the self-hosted runner's own answer to those natives), `get_store_lock(e)` in
`selfhost/kernels/stores.loft` and in `tests/scripts/a-rebind-from-a-fresh-result-moves-on-both-backends.loft`.

| | P — the three become `pub` | L — those files see private names | R — the four calls use the `pub` surface |
|---|---|---|---|
| the change | three documented functions | a kind of source that reads the stdlib's private table: a door C23-R4 closes | `temp_dir() ?? ""`, `cache_dir() ?? ""`, and a write's `else` arm for the lock |
| what a program then has | two spellings of one directory (`""` or null for "none"), and `get_store_lock`, which answers `false` on every record a program can make (`#lock` is removed, @C179) | as today for those files, nothing for any other | as today |
| verified | — | — | equal on both backends: `(temp_dir() ?? "") == os_temp_dir()` and the cache pair are `true` (`q07`, `temp_dir` is `os_temp_dir()` with `""` turned into null); the `else` arm answers `300` as the call does (`q08`, `q09`), since the compiler lowers the arm to that call (`src/parser/store_else.rs:136`) |
| sites | 3 declarations and their docs | a mechanism, plus the two files outside `selfhost/` | 4 lines |

**Recommended, and ruled (C23-R8): R.**  It adds nothing to the public surface and opens no door, and each
replacement answers what the call answers.  The test file and the kernel then reach the
lock the way a program is meant to, through the form that asks it.

### 2. What the compiler makes is not found by a name a program writes

**Ruled — C23-R7 (owner, 2026-12-09): K, the kind of a name in its type.**  *"take K"*.
For the builder: a variable name and a definition name are a program's or the compiler's in
their Rust type; a program's identifier resolves in the program's table, the compiler's
lookups and the pass-2 identity in the compiler's; every constructor call, `set_name` and
lookup says which; the readers of a `__` or `_` prefix read the kind.  `names/n01` then
answers `xay`, and `inside/v02`–`v04` answer as `v01`.

The first form of this recommendation was a character: a compiler-made name carries `#`.
The owner (2026-12-09): *"is # the good namespace barrier? Because that barrier is already
open for #count etc."*  It is not a barrier, and the probes say so.  `#` is the door the
language gave a program into the compiler's loop state, and a list of words is its lock:

| a program writes | today, both backends | cell |
|---|---|---|
| `x#iter_state`, a compiler variable not on the list | refused, "Unknown loop attribute" | `door/d01` |
| `x#index = 2` inside the loop | accepted; the loop ends after one round, nothing is said | `door/d02` |
| `x#count = 7` | accepted; the program reads its own `7` back | `door/d03` |

The listed words are compiler variables a program reads **and assigns**; no doc gives the
assignment a meaning, and a rewrite's rule records that no loft source assigns one.  A
compiler name behind `#` is one entry on that list away from a program.

**The barrier is the table, not a spelling.**  A function's variables are found by name in
one table (`names` in `src/variables/mod.rs`), and a program's identifier is resolved
against it, which is why `__work_1` written by a program is the compiler's text buffer
(`names/n01`: `xxy` for `xay`, both backends).

**What this section said first, and why it does not hold.**  It said a compiler variable is
entered by one line of `new_var`, that the compiler holds its variables by number, and that
not entering them was the whole change.  Read again (2026-12-09):

- **The name is a compiler variable's identity across the parser's two passes.**
  `add_variable` and `add_temp_var` hand back the variable already bound to a name ("due to
  2 passes through the code, we will add the same variable a second time"), and
  `add_variable` lets pass 2's type win for a name spelled `__`.  A variable not in a table
  is minted again on pass 2.
- **The table is written at 10 places**, not one: `new_var`, `add_temp_var`,
  `loop_variable`, `body_local_binding`, `start_loop`, `set_name` (23 callers, the
  restore of a shadowed name), `swap_variables`.
- **The constructors do not separate the two kinds.**  Of 245 calls of the ten
  constructors, about half pass a literal or formatted name and half a name held in a
  variable; `add_variable` (62) and `create_var` (39) make both a program's variables and
  the compiler's.  (`Variables::unique` has 15 callers, not 223.)

So the compiler's names need a table too.  The alternatives, all giving a program the same
namespace:

| | N — not entered (as first written) | S — one table, compiler labels in a spelling the lexer never produces | K — the kind of a name in its type: two tables |
|---|---|---|---|
| the change | drop the entry | every producer of a compiler label spells it with a character no identifier holds; the 144 lines that test `__` or `_` test that character | a name is a program's or the compiler's in its Rust type; the program's identifiers resolve in one table, the compiler's lookups and the pass-2 identity in the other; labels stay as they are |
| sites | — | the producers (95 literal or formatted constructor calls and the 148 `format!` sites behind the rest) and the 144 readers | the 245 constructor calls, 23 `set_name`, about 145 lookups by name, the 144 readers asking the kind |
| a site missed | — | a family keeps a writable spelling: `n01`'s class again, and the readers then take it for the program's — silent | a Rust compile error |
| holds | **no**: pass 2 mints the variable again | yes | yes |

**Recommended, and ruled (C23-R7): K.**  It is the only one whose missed site cannot ship, which is
`design-protocol`'s cure for a rule re-stated at many sites: make omission loud.  Its sites
are of the same order as S's; the type does the finding.  A label may then be shared by a
program's variable and the compiler's, which the bytecode (numbers) and the C backend (a
local spelled by its number first, `var_name`) already allow.  Not measured: how many of
the 245 calls bind an identifier the program wrote; the type makes each one say.

What follows from K, each counted:

- **"The compiler made this" is the kind, read from the variable.**  The 144 lines that
  test a leading `__` or `_` read the kind instead, so a program's `_e` is an ordinary name
  and `inside/v02`–`v04` answer as `v01` does.
- **The same for what the compiler defines beside variables.**  A lambda's function
  (`__lambda_main_0`, `names/n04`) and the types it makes (`__tuple…`, `__nullable…`) carry
  the compiler's kind and are not found by a name the program writes.

The loop words stay what they are, a surface the language chose: a fixed list a program
reads.  Whether a program may assign one is a question of its own, below.

The hooks are the third group and are ruled already: an `operator` definition (C23-R1).

#### The build order — each phase compared before the next

| phase | the change | compared against | goes red when |
|---|---|---|---|
| 0 | `VarName { text, kind: NameKind::{Written, Made, Spelled} }` on every constructor, lookup and `set_name`; two tables in `Function` (`names`, `made_names`); a lookup that misses its own table falls back to the other and says so under `LOFT_NAME_KIND=1`; `Attribute::name_made` carries a hidden parameter's kind | `scripts/introspect_diff.sh` against the build before: every corpus file byte-identical | a table operation that sees one map where it saw one before (`highest_minted` reading `names` only re-used `__ref_1` in a generic instance: the G-Mono tuple cell) |
| 1 | the fallback goes | `names/n01`–`n03`, `n05` answer as written; the sentinel sweep at 0 crossings first | a site whose kind is wrong now misses its variable |
| 2 | the readers of a `_` / `__` prefix and `is_compiler_generated` read the kind | `inside/v02`–`v04` answer as `v01` | a reader still taking `_e` for the compiler's |
| 3 | compiler-made definitions (`__lambda_…`, `__tuple…`) carry the kind | `names/n04` | a program's `__lambda_main_0` reaching the lambda |

`Spelled` is debt: a name whose kind is still read from its `_` prefix (a capture list, a
closure record's field, a boxed scalar, a table read back from an image), exempt from the
sentinel; its sites are counted (`grep -c 'VarName::spelled'`) and go to 0.  Each phase is
mirrored in the self-hosted front end (`el_vars`) and its probes graduate to suite cells
that pass `selfhost/bench/lil_check.py`.

Phase 0 built 2026-12-10: byte-identical on the corpus (3283 files, IR and C), 0 crossings
under `LOFT_NAME_KIND=1` over it, 32 `spelled` sites.  It changes no answer, so no
loft-in-loft comparison can see it; its self-hosted mirror (the kind in `el_vars`' `VarName`
and a second table) lands with phase 1, the first phase that does.

Phase 1 built 2026-12-10: the fallback is gone for `Written` and `Made`; `n01`–`n03`, `v05`
and `v07` answer as written on both backends and on both self-hosted halves, graduated to
`rules/binding/B-Name/` under the new rule `(B-Name)` in [formal/binding.md](../../formal/binding.md).
The stored name table carries the kind (`NameNr::made`, 12 bytes in), so a table read back from
an image — and the self-hosted front end's table between its two passes — keeps it.  In the
self-hosted front end a `Spelled` name lives in the program's table (most of its sites are
still `Spelled`, and most of those name a program's variable), and every literal compiler
label it binds or looks up is `Made`.  `inside/v06` belongs with `v02`–`v04` (phase 2).

**Ruled — C23-R12 (owner, 2026-12-10): a leading `_` has one meaning a program can reach.**
*"The only logic effect for a _e parameter is that we do not warn about it not being used."*
*"the _ in front of any identifier means that it should not create a warning"*.  A local,
loop variable or parameter the program names `_x` draws no `never-read`; every other reading
of a `_` or `__` a program wrote goes — such a name is bound, copied, captured and freed as
any other.

Phase 2's form: a variable's **label** is its name when the compiler made it and empty when
the program wrote it (`Function::label`, a parameter's `Attribute::label`).  Every test of a
compiler prefix or a compiler name reads the label; messages and the C backend's local names
read the name.  A test that reads the name where it meant the label answers as before for
every program the corpus holds, so the gate is the corpus diff (each file whose output moves
must spell a `_` name in its source) and the probes, one per compiler family's label written
as a program's variable.

Phase 2 built 2026-12-10.  About 400 Rust readers moved onto the label; a destructuring
`for`'s loop variable is the compiler's (`Function::destructure_label`); a lambda's capture
context offers only the program's names (`program_names_and_types`), which retired the
`Spelled` capture lookups; the image stores each kind (`Attribute::name_made` at byte 54,
`Variable::made` at byte 79, cache format 22), since a parameter or variable read back from
a cache was otherwise judged by its spelling again.  The probe matrix — 35 compiler
families written as a program's name, 9 positions each (an element and a field bind, its
read after a write, a text and a vector local, a loop variable, parameters, a closure
capture, a record beside a call) — answers as the `qx` control on both backends; before
phase 2 every family failed the three bind positions and two the capture.  The corpus: 6
of 3283 files change (IR), 5 (C), each spelling a `_` name, each passing as before on both
backends; 0 crossings under `LOFT_NAME_KIND=1`.  The `Spelled` sites outside `el_vars` and
`variables/mod.rs`: 0.  A made variable the compiler marks as the program's (`mark_user_named`:
the discard `{ _q = value; }`) is the program's to every pass after, as `is_compiler_generated`
read it before — it stays in the made table, so no written name reaches it.  Loft-in-loft:
2333 of 2918 programs pass both halves, 0 unexpected (585 on the holdout list).

Phase 3's form: a definition carries the kind as a variable does (`Definition::made`, stored
in the image).  The compiler makes nine families whose names a program can also write —
`__lambda_…` (2328 in the corpus), `__closure_…` (1385), `__dflt_…`, `__const_…`, `__cell_…`,
`__upgrade_…`, `__fn_record`, `__par_…_w_…` workers and `__par_template`, `__iface_…`;
`__tuple<…>`, `__nullable<…>` and a generic instance hold a character no identifier has, and
the stdlib's own private names are `@FR-F-Std`'s.  A made definition is entered in a second
index (`Data::made_nr` finds it); `def_nr` and `written_nr` answer only the other, and every
test of a family prefix reads the definition's label.  It is built as phases 0–2 were, each
compared before the next: 3a adds the kind and the index with a fallback reported under
`LOFT_NAME_KIND=1` (the corpus byte-identical, 0 crossings); 3b removes the fallback and moves
the prefix tests onto the label (`names/n04` answers `3 2`; the corpus files that change spell
such a name).  C already gives two functions of one name distinct identifiers
(`disambiguated_fn_ident`).  Graduated to `rules/binding/B-Name/`, two cells:
`a-leading-underscore-gives-a-name-no-meaning` and `an-underscore-name-is-unused-on-purpose`.

Phase 3 built 2026-12-10.  A made definition is keyed `<name>#made` in the one index
(`made_key`), so neither name can reach the other's; `Definition::made` sits at image byte
221 (cache format 23) and a function carries its definition's kind (`Function::made_def`,
installed by one chokepoint, `Data::set_body`, so a body read back, copied or handed to a
`par` worker keeps it).  Two places where two definitions of one name meet needed more than
the index: the schema registers the second under its qualified name (the self-hosted front
end now does as Rust, `qualified_type_name`, where it refused), and the C writer names a made
function `<name>_made_m<hash>` when a written one shares its name and file.  A made function
neither joins nor forms an overload set.  The 3a corpus comparison against phase 2:
byte-identical, IR and C, 3283 of 3283; 0 crossings under `LOFT_NAME_KIND=1` through parse,
scope, bytecode and the C writer.  The matrix (`__lambda_…`, a lambda inside one, `__closure_…`
as a struct, `__cell_integer`, `__dflt_…`, `__fn_record`, `__par_template`, `__const_…`, and a
`qx` control) answers on both backends and both self-hosted halves; phase 2 failed six of
those, one by stopping the compiler.  Graduated as
`rules/binding/B-Name/a-program-may-define-a-name-the-compiler-makes`.  The self-hosted front
end carries the same sentinel (`el::name_kind`: a written lookup only a made definition
answers, the reverse, a family name minted as written); it found the two lookups the port
first missed, the hoisted field default and the capture-owner slots.  Loft-in-loft: 2336 of
2919 programs pass both halves, 0 unexpected; two holdouts left the list (a struct named like
a type the schema already has, which the self-hosted schema now qualifies as Rust does).

### What keeps it so

Two guards, each a reading of source and neither a run-time check.  A generated program
defines every stdlib name that is not `pub`, as a function, and compiles and answers as it
does without them: the stdlib's next helper cannot land in a program's namespace.  And no
line of `src/` decides what a name is by a prefix a program can write.  A message that
prints a compiler-made label is the same reading turned on the diagnostics; 10 of the 601
messages the probe programs drew show a compiler-made name today.

A program's namespaces then hold what it defines, the stdlib's documented `pub` names and
`main`.

Measured: `private/q01`–`q06`, `door/d01`–`d03` and every row of the tables above on both
backends; the counts; that the type namespace is already free; that the C backend spells a
local by its number.  Assumed, not built: that every private
stdlib function a program reaches today is reached through a parser lookup by a computed
name (the 158 counted, which A2 filters); that none of the 34
tests of a leading `_` is a lint's "deliberately unused" reading, which a program is meant to
reach and which would stay; that nothing outside this machine calls one of the 57
functions that leave; and, for mechanism 2, which of the 245 constructor calls bind an
identifier the program wrote (K makes each one say).

## Ruled — C23-R5 (owner, 2026-12-09): a loop word is read, never written

*"do A they were never designed as a variable but as a view."*

**`x#index`, `x#count`, `x#first`, `x#last` and a text's `c#next` are a look at the loop's
state, and no place.**  A program reads one; it does not assign it, pass it to a `&`
parameter or bind it with `&`.  Each of the three is refused at compile time.  A file's
`f#next = pos` is not a loop word and is not covered.

The cells that hold the ruling are `door/d02`–`d07`, `d10` and `d11`: each expects a
refusal and answers a value until the rule is built.  `door/d08` is refused already, by a
message that names `OpEqInt`; under the rule it gets the message the others get.

What the ruling was decided on:

Reading `x#index`, `x#count`, `x#first` and `x#last` is documented.  Assigning one is not,
and is accepted.  What it does today, the same on both backends:

| a program writes | today | cell |
|---|---|---|
| `x#index = 2` in a loop over a vector, a range, `rev(v)` or a filtered loop | a jump: the next round takes the element after it (`10 40 50`) | `door/d04` |
| `x#index = 7; n: integer = v[x#index]` on three elements | **`n` is null in a plain `integer`**, nothing is said | `door/d05` |
| `x#index = 2` on a sorted collection, a hash, a slice or a text | accepted, changes nothing | `door/d06` |
| `c#next = 2` on a text, a byte inside a character | the rest of the text is never visited (`aé`, no `z`) | `door/d07` |
| `x#index = -1` | the loop starts again, without end | — |
| `x#count = 10` | the counter goes on from 10 | `door/d03` |
| `x#first = false`, `x#last = true` | refused, by a message that names `OpEqInt`, or a `??` nobody wrote | `door/d08` |

The second row is the one that matters.  The compiler lets `v[x#index]` go without a `??`
because the loop keeps the index in range.  An assignment takes it out of range, and the
promise of a plain `integer` does not hold.  The loop rewrites rest on the same fact: the
forward walk's rule declines a loop whose index is assigned.

No program assigns one: none in the libraries, the consumers, the suite, `tests/` or the
self-hosted compiler; every match is a comment that describes the compiler's own lowering.

| | A — a loop word is read-only | B — the jump is the language's | C — as today |
|---|---|---|---|
| `x#index = 2` on a vector | refused at compile time | `10 40 50`, a rule to write | `10 40 50`, by accident |
| `v[x#index]` without `??` | holds, as documented | holds only in a loop that assigns no index: the trust is taken per loop | null in a plain `integer` |
| sorted, hash, slice, text | refused | refused | accepted, changes nothing |
| `c#next = n` inside a character | refused | needs a rule of its own | loses the rest of the text |
| a negative or too large index | refused | needs a rule | restarts, or ends |
| `x#count = n` | refused | a second decision | accepted |
| existing programs that change | none | none | none |
| what a jump is written as | `while` with the program's own index (`door/d09`, the same `10 40 50`) | `x#index = n` | `x#index = n` |

**Recommended, and ruled: A, stated as "a loop word is a value, not a place".**  The position of a loop
is the compiler's, which is C23-R3 applied to a variable.  The rule has to be about the
place and not about the `=` sign, because a program reaches the same write three ways, each
the same jump on both backends: the assignment (`door/d04`), a `&` parameter
(`bump(x#index)`, `door/d10`) and a `&` bind (`i = &x#index`, `door/d11`).  A value that is
no place refuses all three with the message a `&` to a temporary already gets.  B makes the
loop's state a place a program writes, and then the trusted index and every loop rewrite
have to ask, per loop, whether it was written — through a callee too; it buys a spelling
for what `while` already says, for no program that wants it.  A file's `f#next = pos` is not
this case: it is documented and in use, and [c23-named-hooks.md](c23-named-hooks.md)
recommends it move to `seek`.

Measured: every row of the first table and the three routes on both backends, the count of
existing use, the `while` form.  Not searched: a fourth route.

## Not probed

The 14 programs are one shape each; a name that changes nothing in them can change another
shape.  A struct field, a function or a type of a program's own named from the 246
families (a parameter and a field were tried once each and answered right).  The 22 other
helpers one by one.  What a library's native part names.
