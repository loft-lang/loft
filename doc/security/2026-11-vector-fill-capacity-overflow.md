# Vector `[x; n]` size arithmetic wrapped on large counts

## What was wrong

Evaluating `[x; n]` with a count around `3_000_000_000` wrapped 32-bit/signed byte-size calculations: the compiled C runtime treated the wrapped byte count as negative, allocated a tiny record, and wrote elements past the end of the store, while the interpreter wrapped its release-mode byte calculation before hitting a store bound.

## Who could reach it and how

Anyone able to control a repeat count `n` passed to `[value; n]` — for example from a parsed header, network message, or untrusted file.

## Cause in the code

`src/c/loft_rt.h` and `src/c/loft_store.h` multiplied `count * elem_size + header` in unchecked 32-bit/signed arithmetic before resizing the store, and `src/database/structures.rs` lacked an explicit checked capacity helper matching the C runtime's overflow check.

## Cure

`src/vector.rs` (`checked_vec_cap`), `src/database/structures.rs`, `src/c/loft_rt.h`, and `src/c/loft_store.h` check both the element-byte product and header addition against store word limits before claiming memory, stopping cleanly with `Vector capacity overflow` on both backends.

Fixed in `loft` commit `99ec82dc5b` (PR #2602, merging `c61901bb38`), first installable from the `2026-11-20` daily build of `99ec82dc5b`.

## Tests that guard it

- `tests/vector_capacity.rs` — `a_vector_too_large_for_a_store_stops_the_program` (verifies interpreter and C backend stop with the capacity error rather than wrapping).
