# C hoisted vector loops read and wrote past the record when a loaded length word claimed more than it held

## What was wrong

In the C backend, a loop that holds a vector's header (`loft_vh`, `@FR-R-Header`) takes the vector's length once from the record's length word and reads and writes elements through a raw base. Nothing held that length to what the record actually holds. In a store loaded with plain `store_load`, which did not walk the file, a length word claiming more than its record held sent those reads and writes past the record, and past the store's heap allocation once the index was large enough.

## Who could reach it and how

Anyone who supplies a store file that a compiled (`--native` / `--ship`) program opens with plain `store_load` and then loops over. `store_load_untrusted` walked the store and refused the changed length, so this needed the trusted-file API used on an untrusted file. With a vector's length word changed from 3 to 1,000,000 in an 8 KB image, a loop over 2,000 indices read other records' bytes, and under AddressSanitizer a loop over 200,000 reported a heap-buffer-overflow read in `loft_vh_get_int_nn`; element writes go through the matching `loft_vh_set_*`.

## Cause in the code

`loft_vh_of` in `src/c/loft_rt.h` set `h.len` from the record's length word only, and the C header had no room field. Three paths trusted it: the index test of `loft_vh_get_*` / `loft_vh_set_*` (`LOFT_VH_OUT` against `h.len`), the `@FR-R-Version` fast twins (`loft_vh_at_*`, whose precondition is unchecked in a normal build), and `@FR-R-Base`'s counter clause (`for i in 0..len(v)` reads the same word for its range end).

## Cure

The fix in `f2035b35e3` (PR #2631) gave the held header the room its record holds (`loft_vh_of` and the push header take it from the record's claim, `src/c/loft_rt.h`, `src/c/body.rs`) and held every raw access through it to `min(length, room / size)`: the checked reads and writes, the proven and guarded ones, and a fill's run. The rule `(R-Header)` in `doc/claude/formal/rewrites.md` gained that room clause.

In release v2026.12.0 the same bound is kept a different way (design decision `@C178`): every loader runs the soundness walk on what it loads before anything reads it, so `store_load` refuses an image whose length word claims more than its record holds, and `store_load_untrusted` is removed. With the length guaranteed at the load, the held header carries no room field and accesses are held to the length alone.

Fixed on `main` in `f2035b35e3` (PR #2631), first in daily build `bd5d63b1e3` (2026-11-24), release v2026.12.0.

## Tests that guard it

- `tests/store_image_sound.rs` — `a_hoisted_loop_reads_no_further_than_the_record_holds` — writes an image with a three-element vector and a copy whose length word claims 1,000,000; on `--native` the sound image reads `present 3 sum 60` and its long loop, write loop and twin call answer `long 3 twin 60 written 15`; the changed image is refused by `store_load` (`store_load: refusing`), so no read or write runs over it. On `main` today this test guards the load-time refusal of release v2026.12.0; it no longer exercises the room bound of `f2035b35e3`, which that release removed.
- `tests/store_image_sound.rs` — `a_proven_index_and_an_element_walk_read_no_further_than_the_record_holds` — the same for a counter over `len(v)` and an element walk over records, whose changed image is refused at the load.
