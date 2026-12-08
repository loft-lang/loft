# Typed JSON `$ref` pointers resolved without checking target type or record liveness

## What was wrong

In typed `T.parse` JSON deserialization, a `"$ref"` path could bind a `reference<A>` field to a parsed record of an unrelated struct type `B`, or to a record already freed when an object key appeared twice in the same JSON document; in addition, resolved `$ref` targets were written as raw bytes without registering the reference on the store, so deleting the target later did not null the reference.

## Who could reach it and how

Anyone supplying untrusted JSON input to a loft program that deserializes typed structs containing `reference<T>` fields via `T.parse`.

## Cause in the code

`src/database/structures.rs` and `src/c/loft_parse.h` recorded parsed path-to-record mappings without storing each target's type definition number, kept stale path entries when duplicate object keys replaced and freed an earlier child record, and patched resolved `$ref` handles directly into memory without registering them under `@FR-H-Removed`.

## Cure

`src/database/structures.rs` (`read_place`), `src/store.rs` (`note_referenced_new`, `forget_referenced`), and `src/c/loft_parse.h` implement `@FR-F-Read-Ref` on both backends: every recorded path stores its type definition and resolves only when the reference's target type matches, duplicate member overwrites purge freed sub-paths from the `$ref` table, and resolved references are registered so subsequent record deletion nulls them cleanly.

Fixed in `loft` commit `05481eed9c` (PR #2604, merging `0d45cf5e2d`), first installable from the `2026-11-21` daily build of `05481eed9c`.

## Tests that guard it

- `tests/json_ref_read.rs` — `a_pointer_names_a_live_record_of_the_references_type` (checks wrong-type `$ref`, duplicate-member freed `$ref`, and post-parse deletion nulling across interpreter and C backend).
