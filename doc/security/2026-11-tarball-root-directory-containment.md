# Package tarballs missing a `<pkg>-<version>/` top directory unpacked into the registry cache root

## What was wrong

When a package tarball lacked a single `<pkg>-<version>/loft.toml` top-level directory, `place_package` fell back to moving unpacked entries into the registry cache root directory, where archive entries could collide with or overwrite sibling package directories, `advisories.json`, or `triggers.json`.

## Who could reach it and how

A malicious or malformed package tarball imported via an offline bundle or served by a custom/unsigned registry.

## Cause in the code

`src/registry_index.rs` (`place_package`) contained two fallback branches for archives that did not unpack a `<pkg>-<version>/` directory containing `loft.toml`, copying extracted files into the parent cache directory.

## Cure

`src/registry_index.rs` removes both fallback branches in `place_package` and refuses any package archive that does not unpack cleanly as `<pkg>-<version>/loft.toml` inside a staging directory before atomic rename into the cache.

Fixed in `loft` commit `e6d995a7af` (PR #2606, merging `baf0b46179`), first installable from the `2026-11-21` daily build of `e6d995a7af`.

## Tests that guard it

- `tests/registry_e2e.rs` — `bundle_import_refuses_a_tarball_without_its_directory` (verifies refusal and confirms nothing lands in the cache root).
