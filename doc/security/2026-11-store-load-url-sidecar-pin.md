# `store_load_url` pinned the store image SHA-256 without pinning its `.dschema` layout sidecar

## What was wrong

`store_load_url(r, url, sha256)` verified the `.store` binary image against `sha256`, while fetching `<url>.dschema` with no hash check (and in the Rust loader fetching `<url>.dschema` twice across separate HTTP requests), allowing the server to alter how the pinned bytes were interpreted.

## Who could reach it and how

A compromised or untrusted remote store server (or an on-path attacker on an `http://` store URL) serving a modified `.dschema` sidecar alongside a hash-pinned `.store` image.

## Cause in the code

`default/02_files.loft`, `src/database/allocation.rs`, and `src/c/loft_net.h` accepted only a single SHA-256 parameter for the `.store` payload and performed two unpinned fetches of `.dschema` during layout validation and slot recording.

## Cure

`default/02_files.loft`, `src/database/allocation.rs` (`load_url_verified`), and `src/c/loft_net.h` add an optional fourth parameter `store_load_url(r, url, sha256, schema_sha256 = "")`. When `schema_sha256` is non-empty, `.dschema` must exist and match that SHA-256 on both the interpreter and the C backend or the load is refused; in addition, `.dschema` is fetched once and reused across layout verification and upgrade.

Fixed in `loft` commit `e6d995a7af` (PR #2606, merging `36b7a6512d` and `a189cd6dca`), first installable from the `2026-11-21` daily build of `e6d995a7af`.

## Tests that guard it

- `tests/store_upgrade.rs` — `cell_store_load_url_pins_the_sidecar_when_asked` (verifies matching sidecar pin loads, wrong sidecar hash refuses, and missing sidecar refuses on both backends).
