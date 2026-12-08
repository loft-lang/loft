# `loft update`, `pin`, `bundle export`, `registry sync`, and `compat` accepted unsigned registry indexes by default

## What was wrong

While `loft install` required a signed registry index by default, five sibling CLI commands that resolve, pin, export, mirror, or build registry packages (`loft update`, `loft pin`, `loft bundle export`, `loft registry sync`, and `loft compat`) still accepted an unsigned `index.json` without `--allow-unsigned`.

## Who could reach it and how

Anyone controlling what the configured registry URL served during a first fetch or cache refresh when a developer or CI job ran `loft update`, `loft pin`, `loft bundle export`, `loft registry sync`, or `loft compat`.

## Cause in the code

`src/main.rs` called the permissive index loader in those subcommands instead of requiring signature verification and exposing `--allow-unsigned` consistently across every mutating/fetching registry command.

## Cure

`src/main.rs` makes `loft update`, `loft pin`, `loft bundle export`, `loft registry sync`, and `loft compat` verify `index.json`'s signature by default and accept `--allow-unsigned` explicitly when working against an unsigned local or test mirror (read-only inspection commands such as `search` and `info` remain tolerant).

Fixed in `loft` commit `e6d995a7af` (PR #2606, merging `27b5917c11`), first installable from the `2026-11-21` daily build of `e6d995a7af`.

## Tests that guard it

- `tests/registry_e2e.rs` — `pin_refuses_an_unsigned_index_without_the_flag`.
