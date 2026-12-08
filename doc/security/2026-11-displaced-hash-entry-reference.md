# Reference to a `hash` element kept reading a displaced or reused slot when its key was inserted again

## What was wrong

Under `@FR-H-Removed`, a `reference<T>` to a removed record must read `null`. When a `hash<T[key]>` entry was overwritten by inserting a second element with the same key, a held `reference<T>` to the first element remained non-null: its `text` fields became `null`, its scalar fields still read the old numbers, its record leaked when not arena-owned, and a subsequent insert could reuse the slot under the old reference.

## Who could reach it and how

Anyone supplying data with duplicate keys (for example through typed `T.parse` or repeated inserts) to a loft program that holds `reference<T>` values pointing into a `hash` collection.

## Cause in the code

While explicit hash removal (`remove_owned` / `loft_hash_remove`) called `Store::delete` on non-arena records so `@FR-H-Removed` marked the slot removed, key-collision displacement (`displace_keyed` in `src/database/search.rs` and the C twin in `src/c/loft_hash.h`) released the old entry through `free_hash_slot`, which only recycles arena-owned records and declines store-owned records without marking them deleted.

## Cure

`src/database/search.rs` (`release_hash_entry`), `src/database/structures.rs`, and `src/c/loft_hash.h` unify hash removal and key-collision displacement onto a single release helper on both backends: displaced store-owned entries call `Store::delete` so existing `reference<T>` handles read `null` and the displaced record is freed without leaking.

Fixed in `loft` commit `e6d995a7af` (PR #2606, merging `ca412902e4`), first installable from the `2026-11-21` daily build of `e6d995a7af`.

## Tests that guard it

- `../loft-suite/rules/heap/H-Removed/a-reference-to-a-displaced-hash-entry-reads-null.loft` (and falsification patch `tests/falsified/a-reference-to-a-displaced-hash-entry-reads-null.patch`), testing `text_key_displaced_then_refilled`, `integer_key_displaced`, `displaced_twice`, and `churn_stays_inside_the_heap` on both backends.
