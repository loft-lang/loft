<!-- size-exempt: a record companion, read by anchor and grep (DOC_QUALITY § Maintainer docs 2) -->

# BOTH_BACKEND_SWITCHES-history.md — past measurements of the both-backend switches

The working doc is [BOTH_BACKEND_SWITCHES.md](BOTH_BACKEND_SWITCHES.md).

## `(R-Place)` — the drawing bench's parse row

Measured 2026-09-16 on the drawing bench's parse row: one store fewer per line and the copy
gone, and a WASH on every counter (`perf stat`: instructions, cycles and cache misses equal
within noise) because the record relocated there carries no heap on that scene.

## Store confinement across sibling blocks — before and after

**Store confinement across sibling blocks (default-ON since 2026-08-21, both backends):** a
local reassigned across sibling `if`/`else if`/`match` arms used to keep EVERY arm's store
alive to scope exit, so the watermark grew with the number of reassignment SITES rather than
with how many of them run — a 16-site function peaked at 20 stores whichever single arm was
taken. `recover_backer` confines each block's store to its block: a flat **5** at 2, 4, 8 and
16 sites.

## Exit-vector placement — the cbor decoder's bench

measured on the cbor decoder's bench: decode 34.7 ms → 26.2 ms per op, and stores per
`check_request` 20 → 7.

## `(R-Place)`'s loop clause — the cbor decoder's bench

Measured on the cbor decoder's bench (`--ship`, the tuxedo box): decode 42.6 ms → 34.7 ms per op.

## Return-field placement — pluginabi's `check_request`

Measured on pluginabi's `check_request` driver (`--ship`, the tuxedo box): 0.34 s → 0.33 s per
40 rounds; the copy census of `return p.a` 1 → 0 per call.

## Placed call answers — the drawing bench's parse row

Measured on the drawing bench's parse row: the consumer spells this nowhere — the emission is
byte-identical under the switch — so the gain is structural.

## The free footer — `fronds`

Measured: `fronds` −7.7 % (the § V-u arena's churn), and the class it retires is the
`coalesce_free` cliff PERFORMANCE.md § V-j P2 first measured at 29.5 % of a shared-arena row.

## Lazy free — pluginabi's `check_request`

pluginabi's `check_request` −6 %: the free-tree walks were a quarter of the row.

## `(R-LiteralWalk)` — mesh3d's `mesh_to_floats`

mesh3d's `mesh_to_floats`, whose per-triangle `[t.a, t.b, t.c]` was a buffer reset, three appends
and three element reads through the store before the rewrite.

## The join buffer witness — the consumer's `smooth`

the consumer's `smooth` −26 %.

## `(R-Rebind)`'s own-buffer clause — zttext's insert loop

zttext insert loop 5.01 → 5.95 ms per op with the switch.

## `(R-VecCopy)` — zttext's `insert_text`

zttext `insert_text` 25.4 → 5.95 ms per op.

## `(R-FormatAppend)` — html and zttext

html `escape_html` 10.3× → 2.6× of Rust, zttext `materialise` 24× → 6.9×, `flow_layout_full`
107× → 15×.

## `(R-SliceCopy)`'s byte clause — cbor `encode_bytes`

cbor `encode_bytes` 94.7× → 43.1×; 2.9 → 0.4 ns a byte on the probe.

## The field fill with the block repeat — `lock_curved`

together with the block repeat `lock_curved` 4.2× → 2.2×.

## Slices (`LOFT_NO_SLICE_COPY`, `LOFT_NO_FOREIGN_VIEW`)

Both default-ON since 2026-09-28 (@PLN174 F4a, F4b).  The block copy: forty 200 000-element
slices 0.13 → 0.03 s.  @PLN174 F5 extended `LOFT_NO_FOREIGN_VIEW` to a `#native` bridge's
whole vector answer.

## A value branch of calls (`LOFT_NO_JOIN_BUFFER_WITNESS`)

Before the pairing, the branch paired nothing and every iteration minted and freed a store;
with it, the consumer's `smooth` ran 26 % faster.

## `(R-Place)` in a loop

Measured on the cbor decoder's bench: decode 34.7 ms → 26.2 ms per op, and stores per
`check_request` 20 → 7.

## Placed results (`(R-Place)`, `(R-MoveLast)`'s return-field clause)

Measured on the cbor decoder's bench (`--ship`): decode 42.6 ms → 34.7 ms per op.  On
pluginabi's `check_request` driver (`--ship`): 0.34 s → 0.33 s per 40 rounds; the copy census
of `return p.a` 1 → 0 per call.

## The work-buffer pool (`LOFT_NO_WORK_BUFFER_POOL`)

Before the pool (loft#1697), work buffers were per call site: a 15 500-line library spent 96 s in
the scope pass; with the pool it spends 0.17 s.

## Switches removed with the loop-variable rebind (@PLN236 VP step 4, 2026-12-12)

A whole write to a loop variable is refused (`@FR-I-LoopNoAssign`), so the lowering these switched
off went, and the switches with it.

A whole write of a record to a loop variable — a call's result, another variable, an element of
another collection — is copied into a work reference the function owns, and the variable keeps
the view of its element (`@FR-I-Item`, `@FR-B-Copy`, @C194); **`LOFT_NO_LOOP_REBIND_APART=1`**
binds the value to the variable directly, which makes it an owner: the loop's free of it releases
the walked store (a store freed twice), and `e = u[0]` writes `u`'s record.  Guards
`loft-suite/rules/iteration/I-Item/a-loop-variable-rebound-to-a-call-or-a-variable-gets-a-record-of-its-own.loft`.
A value that may be absent rebound to such a variable is copied only when present, and an absent
one binds the variable null; a variable walking a `vector<S?>` takes a tagged `__nullable<S>`
record of its own, present or absent (`@FR-L-Null-Tag`); **`LOFT_NO_LOOP_REBIND_ABSENT=1`** binds
both directly: an `S` variable rebound to a call answering `S?` leaks each record, a variable
walking a `vector<S?>` so rebound frees a store twice, and a dense `S` written to it is refused as
a type change.  Guards
`loft-suite/rules/iteration/I-Item/a-loop-variable-rebound-to-a-value-that-may-be-absent-gets-a-record-of-its-own-or-null.loft`
and `a-loop-variable-over-a-vector-of-optional-records-takes-a-dense-record.loft` beside it.
