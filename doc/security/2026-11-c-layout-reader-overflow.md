# C `.dschema` layout reader overflowed its work stack on wide structs and repeated `group=` lines

## What was wrong

In the compiled C backend, loading and upgrading a store whose schema contained a struct with many fields (such as 60 `text` fields) overran a heap-allocated work stack, and a `.dschema` sidecar containing two `group=` lines kept the first line's element count over a smaller second buffer.

## Who could reach it and how

Any ordinary compiled loft program upgrading a legitimate store with a wide struct, or anyone supplying a `.dschema` sidecar with a repeated `group=` entry to a compiled loft program.

## Cause in the code

`src/c/loft_upgrade.h` sized its type-traversal stack to `4 * n_types` entries while pushing once per struct field rather than once per distinct type, and on a second `group=` line freed/reallocated the group buffer without resetting or bounding the previously parsed count cleanly.

## Cure

`src/c/loft_upgrade.h` grows the traversal work stack dynamically when needed instead of assuming `4 * n_types` slots suffice, and replaces any prior `group=` allocation and count cleanly when a duplicate `group=` fact appears.

Fixed in `loft` commit `99ec82dc5b` (PR #2602, merging `2b066dbd76`), first installable from the `2026-11-20` daily build of `99ec82dc5b` (repeated-`group=` sanitizer test added on `main` in `9e84211ef8`).

## Tests that guard it

- `tests/store_upgrade.rs` — `cell_a_struct_wider_than_its_layout_has_types` and `cell_a_repeated_group_fact_replaces_the_first` (run on both backends and under AddressSanitizer).
