# `LOFT_LEGACY_REGISTRY` bypassed index signatures and package SHA-256 verification

## What was wrong

Setting the environment variable `LOFT_LEGACY_REGISTRY=1` switched `loft install` onto a pre-signing code path that read an unsigned flat `registry.txt`, downloaded a `.zip` archive with no SHA-256 check, and unpacked it through a predictable shared temporary directory.

## Who could reach it and how

Anyone able to set environment variables in a developer shell, CI job, or build wrapper (such as `.envrc`, Makefile, or CI workflow config) and serve or intercept traffic to the registry URL.

## Cause in the code

`src/main.rs` and `src/registry.rs` retained `install_from_registry_legacy` and `registry::download_and_extract` behind `LOFT_LEGACY_REGISTRY` after signed `index.json` installation replaced the flat-list installer.

## Cure

`src/main.rs` and `src/registry.rs` delete `LOFT_LEGACY_REGISTRY`, `install_from_registry_legacy`, and `registry::download_and_extract` so packages can enter the cache only through a verified `index.json` and SHA-256-checked tarball.

Fixed in `loft` commit `e6d995a7af` (PR #2606, merging `baf0b46179`), first installable from the `2026-11-21` daily build of `e6d995a7af` (dedicated flat-list regression test added on `main` in `9e84211ef8`).

## Tests that guard it

- `tests/registry_e2e.rs` — `install_never_fetches_a_package_only_the_unsigned_list_names` (sets `LOFT_LEGACY_REGISTRY=1` against a fixture serving `registry.txt` and `flat-1.0.0.zip` and verifies the zip is never requested and nothing is installed).
