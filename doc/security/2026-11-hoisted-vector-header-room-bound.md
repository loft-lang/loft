# Hoisted vector loops trusted an unwalked store's vector length word past its record room

## What was wrong

When a `.store` file was opened with plain `store_load` (which skips the `@FR-S-Sound` walk for speed) and had a vector record whose length word claimed 1,000,000 elements inside a 3-element allocation, hoisted vector loops took `VecHeader`'s length word at face value and read or wrote past the end of the record and store image.

## Who could reach it and how

Anyone supplying a modified `.store` file to a compiled loft program that loaded it with `store_load` rather than `store_load_untrusted` and iterated or indexed a vector inside a hoisted loop.

## Cause in the code

`src/vector.rs` (`vec_header`, `get_elem_at`, `vec_set_at`) read the 32-bit element count directly from word `+4` of the vector record without clamping it to the allocation room (`Store::elem_room`) recorded in the block header at word `+0`.

## Cure

`src/store.rs` (`elem_room`) and `src/vector.rs` (`VecHeader`) carry the record's actual element room in `VecHeader` at header load time and bound raw element reads, writes, and push windows to that room (measured at the `-O3` ship tier with zero regression on `mat4_mul`). Note: the `--native-rust` backend (`src/generation/`) where this first surfaced has since been retired, and `tests/store_image_sound.rs` keeps the hoisted-loop room check across all active backends.

Fixed in `loft` commit `e6d995a7af` (PR #2606, merging `be7e3fb495` and `68304c2d6e`), first installable from the `2026-11-21` daily build of `e6d995a7af`.

## Tests that guard it

- `tests/store_image_sound.rs` — `a_hoisted_loop_reads_no_further_than_the_record_holds`.
