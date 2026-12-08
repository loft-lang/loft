# A library file in the working directory outranked the version the lock pins

## What was wrong

For `use <name>`, the resolver tried `lib/<name>.loft` and `<name>.loft` in the working directory before the version the governing lock pins. A file that merely lay in the directory a program was run from replaced a pinned library without a word, for a project's `loft.lock` and for a script's sidecar pin (`loft pin`) alike.

## Who could reach it and how

Anyone who gets a user to run a loft program from a directory they supplied (an unpacked archive, a cloned repository). A `lib/<name>.loft` or `<name>.loft` placed there, named after a library the program uses, ran in place of the pinned library with the user's rights.

## Cause in the code

`src/parser/packages.rs` (`lib_path`) took the first copy along a search that started in the working directory, so those probes answered before a `path =` dependency, before `--lib`, and before the lock's pin. The dependency-shadowing guard also fell back to a working-directory `<name>.loft` when it blocked a candidate, which made it a no-op when run from the package's own directory.

## Cure

Resolution is one rule (design decision `@C173`): what the run says, then what the project declares, then what lies in a directory. In ranks: the importing package's own name; a `--lib` directory of the command line, which outranks a pin and says so (`advice[lib-flag-override]`) but never rebinds a module beside the importing file; a `path =` dependency, a module beside the importing file, and the lock's pin; and only for a name nothing pins or declares, the implicit places (the working directory and `lib/`) as before. A pinned name never loads from the working directory or a `lib/`. The same order holds for a run, `loft test`, a debug session, a library's hosted unit and the trigger walk in `src/parser/imports.rs`. The shadowing guard now clears a blocked candidate instead of falling back.

To work on a pinned library, `--lib` serves for one run, and the new `loft develop <name> [--path <dir>]` puts an editable copy in as a path dependency; `loft develop --done <name>` restores the manifest exactly.

A name that nothing pins or declares still resolves from the working directory, as before.

Fixed on `main` in `7c6972f869` (PR #2640), first in daily build `fb49c3f12c` (2026-11-25), release v2026.12.0.

## Tests that guard it

- `tests/lib_flag_override.rs` — `a_pinned_name_loads_its_pin_whatever_lies_in_a_directory` — with a `lib/probepkg.loft` and a `probepkg.loft` in the working directory and a `lib/probepkg.loft` in the package, a pinned `probepkg` loads its pin, run from another directory, from the package, and for a bare script with a sidecar pin.
- `tests/lib_flag_override.rs` — `a_declared_path_dependency_outranks_a_stray_lib` — a `path =` dependency wins over a `lib/` in the working directory.
- `tests/lib_flag_override.rs` — `a_lib_flag_outranks_a_pin_and_says_so`, `a_lib_flag_outranks_the_working_directorys_lib`, `a_lib_flag_inside_the_package_outranks_a_pin`, `a_module_beside_the_script_is_not_rebound_by_a_flag` — the rest of the order.
- `tests/loft_develop.rs` — the `loft develop` command.
