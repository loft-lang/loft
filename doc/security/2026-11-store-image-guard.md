# Torn or damaged store files had no optional integrity guard

## What was wrong

A `.store` image or `.dschema` sidecar truncated by power loss or disk corruption was loaded as whatever bytes remained on disk, with no way for an application distributing or archiving a store to attach a checksum sidecar that loaders verify.

## Who could reach it and how

Any user or program opening a `.store` file damaged in transit or by an interrupted write, or opening an untrusted save bundle accompanied by an integrity guard file.

## Cause in the code

Neither `src/database/allocation.rs` nor `src/c/loft_image.h` had a mechanism to check an optional SHA-256 guard file covering both the `.store` binary image and its `.dschema` layout sidecar.

## Cure

`src/store_guard.rs`, `src/database/allocation.rs`, and `src/c/loft_image.h` implement `@FR-S-Guard`: when a `.store.guard` file is present beside a store, both backends hash the image and `.dschema` sidecar against the recorded SHA-256 values. A mismatch logs a warning on `store_load` and refuses the load on `store_load_untrusted`. Ordinary `store_save` writes no guard automatically so save/load latency is unchanged unless a guard is placed beside the file.

Fixed in `loft` commit `99ec82dc5b` (PR #2602, merging `efbcbd841d`, `b01fd6b242`, and `86ced1e738`), first installable from the `2026-11-20` daily build of `99ec82dc5b`.

## Tests that guard it

- `tests/store_image_guard.rs` — `the_guard_says_whether_a_store_is_the_one_that_was_written` (checks intact guard, modified image, modified sidecar, and removed guard across `store_load` and `store_load_untrusted` on both backends).
