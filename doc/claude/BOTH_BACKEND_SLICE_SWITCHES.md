<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Both-backend switches: slices

The switches over a slice `v[a..b]` — copied in one block, viewed in a foreign store, appended
onto a place — and over a vector result's delivery, on the interpreter and `--native` alike.
The conventions every entry follows — the switch as the first bisect step, the falsifiers that
apply, why agreement between the backends proves nothing here — are in
[BOTH_BACKEND_SWITCHES.md](BOTH_BACKEND_SWITCHES.md), which holds the other lowering switches.

**`LOFT_NO_SLICE_COPY=1`** (@PLN174 F4a, `(Slice-Value)`'s block-copy form, default-ON, parse
time, BOTH backends) keeps the per-element loop for a SCALAR-element slice bound to a local
(`s = v[a..b]`, `s += v[a..b]`, and every vector-typed position the coercion serves) — with
it off the span is copied in ONE block (`OpSliceVector`, `Stores::vector_slice`) — the first bisect
step for a wrong slice of a scalar vector.  A heap, struct, type-variable or linked element
keeps the loop either way.  **`LOFT_TRACE_ITERVEC=1`** names an iterator that meets a
vector-typed position and is NOT materialised, with the value's shape — the instrument for
"expected vector, got iterator" surviving at a site the coercion should serve.

**`LOFT_NO_FOREIGN_VIEW=1`** (@PLN174 F4b, `(Slice-Value)`'s view clause, default-ON, RUNTIME,
both backends) copies a slice of a FOREIGN store (a mapped file, a
library's buffer) where a bind into the local's own store takes a VIEW of the bytes
(`OpSliceView` → `Stores::vector_slice_view`; under the switch the same op copies) — the
first bisect step for a wrong byte, a leak or a refused write out of a slice of `file_map`'s
result, and the A/B `tests/foreign_store.rs` runs both cell files under.  The one observable
difference between the forms is that the copy takes a write and the view refuses it.  The
same switch covers a `#native` bridge's whole vector answer bound to a local
(`OpAdoptVector` → `Stores::vector_adopt`, which views a foreign answer and copies under the
switch).  No test exercises that half: its A/B ran on a package's own Rust native library,
which is refused (@PLN225).

**`LOFT_NO_SLICE_INTO=1`** (`@FR-R-SliceInto`, default-ON, scope pass, BOTH backends) keeps a
scalar slice appended to a PLACE — a literal's field `R { f: v[a..b] }`, `x.f += v[a..b]` — as a
slice built in a store of its own and then appended; with it on, the span is appended onto the
place in one block, `OpSliceVector(P, v, lo, hi, tp)` after the slice's bound statements, the
form a local place takes at parse time.  It also turns off the C's transient clause, which
reads that form.  The first bisect step for a wrong or missing span in a vector field.
`LOFT_TRACE_SLICE_INTO=1` names each site taken and each kept with why.

**`LOFT_NO_RETBUF_ADOPT=1`** (`@FR-R-RetAdopt`, default-ON, every backend: the interpreter's
generator and both compiled writers apply `opt::ret_adopt`'s one decision) makes a
vector-returning function keep its delivery copies — with it on, a shape-A result local ADOPTS
the hidden return buffer: built where it must end up, the exits deliver nothing, the backing
reused across calls.  The bisect step for a wrong vector return, a leak at a vector-returning
call, or values accumulating across calls.  `LOFT_TRACE_ADOPT=1` names the declining gate.
