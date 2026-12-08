# `json_parse` overflowed the call stack on deeply nested arrays or objects

## What was wrong

Passing a string of deeply nested `[` or `{` delimiters (for example two million `[` bytes) to `json_parse` recursed once per bracket on the call stack and crashed both the interpreter and the compiled C binary.

## Who could reach it and how

Any remote client or file supplier providing untrusted JSON text to a loft program that calls `json_parse`.

## Cause in the code

Both `src/json.rs` (interpreter) and `src/c/loft_json.h` (compiled C runtime) parsed nested JSON arrays and objects recursively with no nesting-depth ceiling.

## Cure

`src/json.rs` and `src/c/loft_json.h` track container nesting depth in `json_parse` and return a parse error once nesting exceeds 512 levels (leaving typed `T.parse` stream chains unaffected).

Fixed in `loft` commit `05481eed9c` (PR #2604, merging `0682f9f0aa` and `132848a0c8`), first installable from the `2026-11-21` daily build of `05481eed9c`.

## Tests that guard it

- `tests/json_corpus_nesting.rs` — `a_document_nested_too_deep_is_refused_not_a_crash` (verifies depth 512 parses and deeper nesting is refused cleanly on both backends).
