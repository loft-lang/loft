# Interpreter store block copies checked bounds only in debug builds

## What was wrong

In release builds of the interpreter, `Store::copy_block`, `Store::copy_block_between`, and `Stores::copy_block` copied raw word slices without checking that the source and destination ranges lay inside their stores' allocated word buffers.

## Who could reach it and how

Anyone supplying an unwalked `.store` file (loaded with `store_load`) whose record or vector metadata caused a subsequent struct/vector copy or reallocation to copy past the end of the store buffer in a release-built interpreter.

## Cause in the code

`src/store.rs` and `src/database/structures.rs` guarded the three block-copy helpers with `debug_assert!` rather than always-on `assert!` bounds checks, assuming callers had already validated offsets and lengths.

## Cure

`src/store.rs` (`block_in_bounds`) and `src/database/structures.rs` enforce always-on store-buffer bounds checks in `Store::copy_block`, `Store::copy_block_between`, and `Stores::copy_block` in release builds as well as debug builds (measured overhead: ~0.3 ns per 16-byte copy).

Fixed in `loft` commit `e6d995a7af` (PR #2606, merging `1862eb08f3`), first installable from the `2026-11-21` daily build of `e6d995a7af`.

## Tests that guard it

- `src/store.rs` — `a_block_copy_that_leaves_the_store_stops` and `a_block_copy_between_stores_that_leaves_its_target_stops`.
