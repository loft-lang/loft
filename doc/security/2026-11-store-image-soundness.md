# Saved store record numbers and element lengths were trusted without record-level bounds

## What was wrong

Opening a modified `.store` image let out-of-range record numbers or inflated text/vector length words read past record and store boundaries: in the compiled C runtime a three-element vector edited to claim 1,000 elements walked past the record or crashed, and in both runtimes a record pointer aimed into the middle of another block returned silently wrong values.

## Who could reach it and how

Anyone supplying an untrusted `.store` file — such as a shared game save, level pack, or remote store image — to a program loading it through `store_verify`, `store_load_untrusted`, or `store_load_url`.

## Cause in the code

`store_verify` checked record indices against total store size rather than verifying that each referenced word offset was the start of a claimed allocation block, only sampled the first 16 elements of vectors, and did not verify text byte lengths against their owning record's word claim. The C runtime's `store_load_untrusted` did not run a full record-exact soundness walk before exposing the image.

## Cure

`src/database/image_sound.rs` (`image_sound`, `validate_claims`) and `src/c/loft_image.h` implement one shared `@FR-S-Sound` walk on both backends: every record number must name the start of a claimed block, and every vector and text length must fit inside its own record's claimed byte room. `store_verify`, `store_load_untrusted`, and the URL store loaders run this walk before any user code reads the store (`store_load` leaves it off so trusted local saves keep their load speed).

Fixed in `loft` commit `99ec82dc5b` (PR #2602, merging `2a816845c9` and `86ced1e738`), first installable from the `2026-11-20` daily build of `99ec82dc5b`.

## Tests that guard it

- `tests/store_image_sound.rs` — `a_number_inside_an_image_that_does_not_hold_refuses_the_load` (nine corrupted store cells checked on both the interpreter and the C backend).
