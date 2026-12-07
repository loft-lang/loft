# The store soundness walk did not check a hash table's layout against its records

## What was wrong

The soundness walk that `store_load_untrusted` ran over a store file read a `hash`'s entries but never checked the table's own layout. An inline table's bucket count, taken from its flags word, was never compared with the table record's size, so the walk itself read buckets past the record. An arena table's chunk records, named in its directory, were never checked to be records of the chunk's size, and its cursor and free-list head were not read at all. A file that passed the walk could then make a later insert into that hash write at a record and offset the file chose.

## Who could reach it and how

Anyone who supplies a store file to a program that loads it with `store_load_untrusted` and then inserts into a hash in it. On the C backend (`--native` / `--ship`) the store accessors do not bound-check, so this was a heap write outside the store; on the interpreter the checked accesses turned it into a crash on a store bound or into wrong data inside the store.

## Cause in the code

The `LOFT_T_HASH` case of `loft_validate_claims_at` in `src/c/loft_image.h`, and its Rust twin in `src/database/image_sound.rs`, followed a hash's entries without validating the table that names them. The layout is decoded in `src/c/loft_hash.h` (`loft_h_hdr`) and used by `loft_ar_alloc_at` / `loft_ar_ensure_chunk`, which trust it.

## Cure

`hash::sound` (`src/hash.rs`) and `arena::sound` (`src/arena.rs`) in Rust, and `loft_vc_hash_entries` and `loft_vc_arena_sound` in `src/c/loft_image.h`, check the layout whole before the walk believes an entry: the stride is the element's (0 only on a borrowing arena table); an inline table's buckets fit its record; no more buckets are in use than the counts say and the counts no more than the buckets, so an insert's probe always ends; every chunk below the cursor is a record of its chunk's size and none is named twice; each bucket names an index below the cursor once, or a record that holds an element; and the free list runs through unnamed indices below the cursor. The rule `(S-Sound)` in `doc/claude/formal/structures.md` says so.

In release v2026.12.0 every `store_load` runs this walk and `store_load_untrusted` is removed (design decision `@C178`), so the check applies to every loaded store.

Fixed on `main` in `7c6972f869` (PR #2640), first in daily build `fb49c3f12c` (2026-11-25), release v2026.12.0.

## Tests that guard it

- `tests/store_image_sound.rs` — `a_hash_table_whose_layout_does_not_hold_refuses_the_load` — an inline and an arena image of one hash load and take thirty inserts with the expected sums on each backend; 19 copies, each with one layout number changed (an inline count past its record, a wrong or zero stride, a short length, a directory past the image or missing, a chunk too small or missing, a cursor behind its entries or past its chunks, a free list on a live entry or past the cursor, a bucket past the cursor or named twice, a record too small for an element), are each refused at the load with a line saying which number. On the build before the fix, 13 of them loaded.
