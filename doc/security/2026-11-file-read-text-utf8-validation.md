# `f#read(n) as text` constructed unvalidated `String` values from arbitrary file bytes

## What was wrong

Reading raw bytes from a binary file as `text` (`f#read(n) as text`) skipped UTF-8 validation on both backends: the interpreter called `String::from_utf8_unchecked` on arbitrary file bytes (violating Rust's `str`/`String` UTF-8 safety invariant and causing undefined behaviour in string operations), and the C backend copied the unvalidated bytes directly into a `text` record.

## Who could reach it and how

Anyone supplying a file containing non-UTF-8 bytes to a loft program that reads fixed-size text slices with `f#read(n) as text`.

## Cause in the code

`src/state/io.rs` and `src/database/io.rs` constructed a Rust `String` with `from_utf8_unchecked`, and `src/c/body/files.rs` emitted a raw byte copy without checking UTF-8 validity.

## Cure

`src/state/io.rs`, `src/database/io.rs`, and `src/c/body/files.rs` validate UTF-8 on `f#read(n) as text` on both backends; when the byte slice is not valid UTF-8, both backends leave the result empty, matching `text_from_bytes`.

Fixed in `loft` commit `e6d995a7af` (PR #2606, merging `85e31a0e65`), first installable from the `2026-11-21` daily build of `e6d995a7af`.

## Tests that guard it

- `tests/binary_io_matrix.rs` — `w7_text_not_utf8_is_empty` (`cross_mode!` test verifying invalid UTF-8 bytes `61 ff 62` yield an empty text on both interpreter and C backend).
