# Downloaded prebuilt native library artifacts were placed on their load path before SHA-256 verification

## What was wrong

When downloading a prebuilt native library (`prebuilt/` or `native-auto/`), the installer wrote or renamed the downloaded shared library to its final load path first and deleted it afterwards if its SHA-256 did not match — leaving an unverified binary in place if the process was interrupted or killed in between, or while a concurrent loft process resolved libraries.

## Who could reach it and how

Anyone able to serve a modified release asset on the network path or from a mirror while `loft install` or `loft bundle export` fetched native artifacts.

## Cause in the code

`src/install.rs` (`fetch_prebuilt` and `fetch_auto_artifact`) and `src/main.rs` (`bundle export`) streamed downloads to the destination path and checked the SHA-256 digest after writing.

## Cure

`src/registry_index.rs` (`download_verified`), `src/install.rs`, and `src/main.rs` fetch the artifact into memory (capped), verify its SHA-256 digest against the signed index entry first, and write/rename it to the destination path only after the hash matches.

Fixed in `loft` commit `e6d995a7af` (PR #2606, merging `2b53ea3370`), first installable from the `2026-11-21` daily build of `e6d995a7af`.

## Tests that guard it

- `tests/registry_e2e.rs` — `a_download_that_fails_its_hash_never_reaches_its_destination`.
