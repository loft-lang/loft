# `loft bundle import` copied an offline bundle's index and advisories into the cache without verifying signatures

## What was wrong

`loft bundle import` wrote a bundle archive's `index.json`, signature files, and `advisories.json` straight into the local registry cache and unpacked bundled package tarballs without verifying the index or advisory signatures first.

## Who could reach it and how

Anyone supplying a modified offline bundle archive (for example over a shared artifact store, mirror, or removable drive) to a developer or air-gapped CI runner executing `loft bundle import`.

## Cause in the code

`src/main.rs` (`bundle_import`) copied metadata files directly into the local registry directory before calling `verify_or_explain` or `verify_feed`, and extracted package archives directly rather than through the validated package placement helper.

## Cure

`src/main.rs`, `src/install.rs` (`verify_or_explain`), and `src/registry_advisories.rs` (`verify_feed`) verify the bundle's index signature and advisory feed signature in memory before writing any file into the registry cache, require `--allow-unsigned` to import an unsigned bundle, and unpack packages exclusively through `place_package` after checking each tarball's SHA-256 against the verified index.

Fixed in `loft` commit `e6d995a7af` (PR #2606, merging `baf0b46179`), first installable from the `2026-11-21` daily build of `e6d995a7af`.

## Tests that guard it

- `tests/registry_e2e.rs` — `bundle_import_refuses_an_unsigned_index` and `bundle_import_refuses_a_tarball_without_its_directory`.
