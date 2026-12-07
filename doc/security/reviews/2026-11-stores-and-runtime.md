# Stores and the runtime — findings in depth

**Draft**, part of [the first review](2026-11-first-review.md); published with it.

Saved stores, the C runtime's size arithmetic and the parsers of external data. The compiled build bounds no ordinary store access, so most of these are worse there than in the interpreter.

Each finding: what was wrong, who could use it, where the code is, and the cure. *Reproduced* means a program or file showed the defect before the fix; *read only* means it rested on a reading of the code.

## Fixed

### sec#8 — A store image's record numbers and lengths were believed without a check

- **What:** With one number changed in a saved store the C build walked 1000 elements out of a 3-element record or died silently; the interpreter read other records as elements. `store_verify` missed a text length and a too-small record.
- **Needs:** someone who supplies a file. Anyone who supplies a save, pack or store file.
- **Where:** `src/database/image_sound.rs`, `src/c/loft_image.h`
- **Cure:** One walk (`@FR-S-Sound`), record-exact, run by `store_verify`, `store_load_untrusted` and the URL loaders; `store_load` does not run it. `loft` `99ec82dc5b` (`2a816845c`, `86ced1e73`). Test: `tests/store_image_sound.rs` (`a_number_inside_an_image_that_does_not_hold_refuses_the_load`, 9 cells, both backends).
- **Evidence:** reproduced.

### sec#9 — A damaged or torn store was read as whatever its bytes said

- **What:** No check that a store file is the one that was written.
- **Needs:** someone who supplies a file. Not an attack by itself: power loss, a damaged file.
- **Where:** `src/store_guard.rs`, `src/c/loft_image.h`
- **Cure:** Opt-in guard file (`@FR-S-Guard`, SHA-256 of image and sidecar): `store_load` warns, `store_load_untrusted` refuses. No guard is written automatically by a save. `loft` `99ec82dc5b` (`efbcbd841`, `b01fd6b24`, `86ced1e73`). Test: `tests/store_image_guard.rs` (`the_guard_says_whether_a_store_is_the_one_that_was_written`).
- **Evidence:** reproduced.

### sec#10 — C layout reader: heap overflow on a wide struct and on a repeated group fact

- **What:** The type walk pushed once per field onto a stack sized by type count: a struct with 60 text fields overran it (an ordinary program crashed converting its store). A second `group=` line kept the first one's count over a smaller allocation.
- **Needs:** someone who supplies a file. Anyone who supplies a store's `.dschema` sidecar; the wide struct needs no attacker.
- **Where:** `src/c/loft_upgrade.h`
- **Cure:** Dynamic work-stack growth and clean replacement on duplicate `group=` lines. `loft` `99ec82dc5b` (`2b066dbd7`); sanitizer test in `9e84211ef8`. Tests: `tests/store_upgrade.rs` (`cell_a_struct_wider_than_its_layout_has_types`, `cell_a_repeated_group_fact_replaces_the_first`).
- **Evidence:** reproduced.

### sec#11 — A vector sized from input wrapped its size arithmetic

- **What:** `[x; n]` with `n` of 3,000,000,000: the C runtime read the size as negative and filled from a small record; the interpreter's arithmetic wrapped in release.
- **Needs:** someone who supplies a file. Anyone who controls a count a program sizes a vector with.
- **Where:** `src/c/loft_rt.h`, `src/c/loft_store.h`, `src/database/structures.rs`, `src/vector.rs`
- **Cure:** Checked sum and product, one message on both backends. `loft` `99ec82dc5b` (`c61901bb3`). Test: `tests/vector_capacity.rs` (`a_vector_too_large_for_a_store_stops_the_program`).
- **Evidence:** reproduced.

### sec#16 — `json_parse`: deep nesting overflowed the stack

- **What:** The parser goes one call deeper per array or object: two million `[` crashed both backends.
- **Needs:** a remote stranger or a web page. Anyone who sends JSON to a program that parses it.
- **Where:** `src/json.rs`, `src/c/loft_json.h`
- **Cure:** Refused past 512 levels in `json_parse` (typed `T.parse` stream chains unaffected). `loft` `05481eed9c` (`0682f9f0a`, `132848a0c`). Test: `tests/json_corpus_nesting.rs` (`a_document_nested_too_deep_is_refused_not_a_crash`).
- **Evidence:** reproduced.

### sec#24 — The soundness walk did not read index nodes, tree leaves or stored references

- **What:** An index's B-tree nodes, a spatial's or trie's leaves and the record a stored reference names were not walked.
- **Needs:** someone who supplies a file. Anyone who supplies a store file, even through `store_load_untrusted`.
- **Where:** `src/database/image_sound.rs`, `src/btree.rs`, `src/radix_tree.rs`, `src/c/loft_image.h`
- **Cure:** `@FR-S-Sound` walks B-tree nodes, spatial/trie radix trees, and stored references on both backends. `loft` `e6d995a7af` (`8c4af37cb`, `2b2941463`). Tests: `tests/store_image_sound.rs` (`a_tree_or_a_reference_that_does_not_hold_refuses_the_load`, `a_spatial_or_trie_tree_that_does_not_hold_refuses_the_load`).
- **Evidence:** reproduced.

### sec#25 — Interpreter block copies trusted bounds only in debug builds

- **What:** `Store::copy_block`, `copy_block_between` and `Stores::copy_block` checked bounds only under debug assertions.
- **Needs:** someone who supplies a file. A store loaded without the walk, then modified.
- **Where:** `src/store.rs`, `src/database/structures.rs`
- **Cure:** Always-on store-buffer bounds in all three copy helpers (+0.3 ns per 16-byte copy). `loft` `e6d995a7af` (`1862eb08f`). Tests: `src/store.rs` (`a_block_copy_that_leaves_the_store_stops`, `a_block_copy_between_stores_that_leaves_its_target_stops`).
- **Evidence:** reproduced.

### sec#30 — `read_bytes` on a file over 4 GiB wrapped the vector byte count

- **What:** `loft_vec_prealloc` narrowed `len` to `uint32_t` while `memcpy` copied the 64-bit `len`.
- **Needs:** someone who supplies a file. Anyone who gets a program to read a file over 4 GiB whole.
- **Where:** `src/c/loft_io.h`, `src/database/io.rs`
- **Cure:** Stat/check the file's size against vector capacity before reading or allocating, stopping with `Vector capacity overflow` on both backends. `loft` `e6d995a7af` (`07ed4cd82`) and `9e84211ef8` (`6606c3658`). Test: `tests/vector_capacity.rs` (`a_file_with_more_bytes_than_a_vector_counts_stops_read_bytes`).
- **Evidence:** reproduced (sparse 4 GiB + 10 byte file).

### sec#31 — JSON `$ref` was resolved without checking target type or liveness

- **What:** A `reference<A>` could be bound to a `B` record; a duplicated member left a reference on a freed block; a resolved reference was not registered for `@FR-H-Removed`.
- **Needs:** someone who supplies a file. Anyone who supplies JSON to a typed `T.parse`.
- **Where:** `src/c/loft_parse.h`, `src/database/structures.rs`, `src/store.rs`
- **Cure:** `@FR-F-Read-Ref`: record each path's type, drop freed sub-paths on duplicate keys, and register resolved references on both backends. `loft` `05481eed9c` (`0d45cf5e2`). Test: `tests/json_ref_read.rs` (`a_pointer_names_a_live_record_of_the_references_type`).
- **Evidence:** reproduced.

### sec#54 — Small C runtime defects on edge-of-range inputs

- **What:** `mkdir_all` on a path that normalises to empty read one byte before its buffer; `loft_format_prefixed` subtracted prefix width from a null width; `loft_reserve`'s doubling loop spun once capacity wrapped on 32-bit.
- **Needs:** an insider, or unusual conditions. Specific unusual inputs.
- **Where:** `src/c/loft_io.h`, `src/c/loft_rt.h`, `src/c/loft_text.h`
- **Cure:** Bounds guards at each site and matching empty-path semantics with the interpreter. `loft` `e6d995a7af` (`6bfdcead2`) and `9e84211ef8` (`cfa91826e`, `4e992f30d`). Tests: `tests/c_runtime_edges.rs` (`mkdir_of_a_path_that_names_the_working_directory`, `a_radix_marker_beside_a_null_width_pads_nothing`, `a_text_whose_room_would_double_past_the_largest_size_is_out_of_memory`, including ASan).
- **Evidence:** reproduced under sanitizer/edge harness.

### sec#55 — Reading file bytes as `text` skipped UTF-8 validation

- **What:** `f#read(n) as text` called `String::from_utf8_unchecked` in the interpreter and copied raw bytes in the C runtime.
- **Needs:** an insider, or unusual conditions. Anyone who supplies a file a program reads as text.
- **Where:** `src/state/io.rs`, `src/database/io.rs`, `src/c/body/files.rs`
- **Cure:** Validate UTF-8 on both backends; invalid byte sequences leave the text empty, matching `text_from_bytes`. `loft` `e6d995a7af` (`85e31a0e6`). Test: `tests/binary_io_matrix.rs` (`w7_text_not_utf8_is_empty`).
- **Evidence:** reproduced.

### sec#61 — A text of one NUL byte was indistinguishable from the null text

- **What:** `(L-Null-Text)` spelled null both as the unset handle (`str_rec == 0`) and as a one-byte `"\0"` record, so a slice or input producing a single NUL byte (`"a\0b"[1..2]`) became `null` and could null a whole expression.
- **Needs:** someone who supplies a file. Anyone supplying binary-clean text or slices containing NUL.
- **Where:** `src/state/text.rs`, `src/database/`, `src/c/loft_text.h`, `doc/claude/formal/`
- **Cure:** A null text is an identity (the unset handle / `text_null`), never a content; legacy stored images holding the old `"\0"` record upgrade cleanly on load. `loft` `7c6972f869` (#2640). Tests: `loft-suite` null-text matrix and `tests/store_upgrade.rs` (`cell_an_image_holding_the_nul_record_reads_null`).
- **Evidence:** reproduced.

### sec#62 — A reference to a displaced `hash` element kept reading the old slot

- **What:** Inserting a duplicate key into `hash<T[key]>` released the displaced entry through the arena slot list rather than `Store::delete`, leaving held `reference<T>` handles non-null and leaking non-arena records.
- **Needs:** someone who supplies a file. Duplicate keys in `T.parse` or repeated inserts while holding a `reference<T>`.
- **Where:** `src/database/search.rs`, `src/database/structures.rs`, `src/c/loft_hash.h`
- **Cure:** Displacement shares the removal release path (`release_hash_entry`), marking store-owned entries deleted under `@FR-H-Removed`. `loft` `e6d995a7af` (`ca412902e`). Test: `loft-suite` `rules/heap/H-Removed/a-reference-to-a-displaced-hash-entry-reads-null.loft`.
- **Evidence:** reproduced.

### sec#63 and sec#66 — Hoisted vector loops trusted an unwalked vector's length word

- **What:** Hoisted vector loops read `len` from word `+4` without clamping it to the record's claimed room at word `+0`, reading or writing past an unwalked store image (`sec#63` in `VecHeader` / the now-retired rustc writer; `sec#66` in the C backend's held vector headers).
- **Needs:** someone who supplies a file. A modified `.store` file opened with plain `store_load`.
- **Where:** `src/store.rs`, `src/vector.rs`, `src/c/`
- **Cure:** Held vector headers carry the record's element room and clamp raw reads, writes and push windows to it on every active backend. `loft` `e6d995a7af` (`be7e3fb49`, `sec#63`) and `bd5d63b1e3` (`afdc78dd3`, `sec#66`). Test: `tests/store_image_sound.rs` (`a_hoisted_loop_reads_no_further_than_the_record_holds`).
- **Evidence:** reproduced.

### sec#64 — The store soundness walk did not check a `hash` table's layout

- **What:** `@FR-S-Sound` checked `index`, `spatial` and `trie` structures (`sec#24`) while trusting `hash` bucket counts, free-list heads and entry pointers inside `store_load_untrusted`.
- **Needs:** someone who supplies a file. Anyone supplying a `.store` image with a `hash` field.
- **Where:** `src/database/image_sound.rs`, `src/hash.rs`, `src/c/loft_image.h`
- **Cure:** Both backends validate inline and arena `hash` headers, bucket arrays, free lists and entry records before accepting the image. `loft` `7c6972f869` (`d076dbcbb`, #2640). Test: `tests/store_image_sound.rs` (`a_hash_table_whose_layout_does_not_hold_refuses_the_load`, 19 cells).
- **Evidence:** reproduced.

## Closed without publishing

### sec#23 — Paged, lazy and mapped stores read without validation (`status:not-a-defect`)

- **Outcome:** 38 corrupted images across `hash`, `trie`, `sorted` and `spatial` collections were run through every working-set loader on both backends; all ended cleanly inside bounds without crashing or reading out of store memory. Guard test landed in `loft` `e6d995a7af` (`a731b0f00`).

### sec#53 — Recursion-depth cap compiled out of `--ship` (`status:not-a-defect`)

- **Outcome:** Ruled ordinary robustness work rather than a security defect (owner): shipped C binaries run without an artificial frame ceiling so devices are not capped below hardware limits, while growable stacks continue as `@PLN177` (`doc/claude/plans/177-growable-stack.md`).
