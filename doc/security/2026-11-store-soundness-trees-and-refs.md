# Store soundness walk skipped index B-trees, spatial/trie radix trees, and stored references

## What was wrong

Even when a store file was opened through `store_load_untrusted` or checked with `store_verify`, corrupted record pointers inside `index` B-tree nodes, `spatial` or `trie` radix-tree nodes, or `reference<T>` fields were not walked: a cycle in a B-tree leaf hung the process, and an out-of-range node or reference read arbitrary store words or crashed.

## Who could reach it and how

Anyone supplying a crafted `.store` image containing an `index`, `spatial`, `trie`, or `reference` field to a program calling `store_load_untrusted`, `store_verify`, or `store_load_url`.

## Cause in the code

The initial `@FR-S-Sound` walk in `src/database/image_sound.rs` and `src/c/loft_image.h` validated top-level struct, vector, and text claims, while leaving B-tree internals (`src/btree.rs`), radix-tree nodes (`src/radix_tree.rs`), and stored `reference<T>` targets unchecked (existing `btree::validate` helpers asserted in debug builds rather than returning validation errors).

## Cure

`src/btree.rs` (`sound`), `src/radix_tree.rs` (`sound`), `src/database/image_sound.rs`, and `src/c/loft_image.h` extend `@FR-S-Sound` on both backends to walk every `index` B-tree node (checking parent/leaf links, counts, and cycle-free visitation), every `spatial` and `trie` radix tree, and every non-null stored `reference<T>` against claimed records.

Fixed in `loft` commit `e6d995a7af` (PR #2606, merging `8c4af37cb3` and `2b2941463b`), first installable from the `2026-11-21` daily build of `e6d995a7af`.

## Tests that guard it

- `tests/store_image_sound.rs` — `a_tree_or_a_reference_that_does_not_hold_refuses_the_load` and `a_spatial_or_trie_tree_that_does_not_hold_refuses_the_load` (corrupted index B-trees, self-looping leaves, spatial/trie nodes, and invalid references verified on both backends).
