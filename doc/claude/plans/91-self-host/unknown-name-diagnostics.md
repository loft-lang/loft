# @PLN91 — an unknown function or variable is reported, not refused

**The family:** a call of a name nothing defines, and a value named by a name nothing binds.
The port refused both ("a call of an unknown function", "a name that is not a variable"), so
every program expecting Rust's `Unknown function f` / `Unknown variable 'x'` failed its
interpreter half.  C23-R6 (`@FR-F-Std`) made such programs common: a private standard-library
name (`OpAdd`, `get_store_lock`) is now unknown to a program.

**The rule:** `@FR-F-Std` for which names are known; the messages are `Parser::call`'s and
`Parser::report_unknown_var`'s (`src/parser/calls.rs`, `src/parser/objects.rs`).

## What the port takes

- `el_diag::unknown_function` — Rust's last two rungs: `Unknown function f — did you mean
  'g'?` (`unknown-function`) when a function with a body is two edits away
  (`suggest_function_name`: `diagnostics::suggest_similar_capped`, names of four characters
  or more, a private stdlib function never offered), else `Unknown function f`.
- `el_diag::unknown_variable` — `Unknown variable 'x' — did you mean 'y'?`
  (`unknown-variable`) over the function's defined, typed variables
  (`diagnostics::suggest_similar`, names longer than one character), else `Unknown variable 'x'`.
- `levenshtein`, `suggest_similar`, `suggest_similar_capped` in `lib/loft_syntax/src/diagnostics.loft`.

## The rungs still owed

Where one of these could apply, the port keeps its refusal rather than answer differently:

| Rust rung | Kept as a refusal when |
|---|---|
| a lambda's first bind (`first_bind_targets`) | a variable of the name exists |
| the importer's boundary note, the import cure (@C98) | another library defines the name |
| an operator form called by name (`@FR-Op-Name`) | a `#form` definition has the name |
| a generic or a method named as a value | a generic or a `t_…_<name>` method has it |
| `_` read back | the name is `_` |
| the registry's packages (`registry_fn_hint`) | **not detected**: the port answers the plain message where the local registry index names a package exporting the function |

The last row is a difference, not a refusal: porting it means reading the registry index
(`registry_index::packages_exporting_fn`) from loft.

A misspelled variable that pass 1 bound as a forward reference (`_ = reuslt + 1`) does not
reach this report: the scope scan refuses its unknown-typed binding first.
