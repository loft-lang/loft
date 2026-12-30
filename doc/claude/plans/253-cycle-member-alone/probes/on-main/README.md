# Programs `main` answers wrong, found by `record_circles.py --absent`

Not of @PLN253; each is right on release 2026.12.0 unless said otherwise.

- `325.loft`, `386.loft`, `573.loft`: stop with "panic: kids[0] is null" on both backends.
- `325-short.loft`: the first of them made shorter; the same stop.
- `branch-of-a-part-or-a-call.loft`: values right; `s = if f { x.code } else { source(x.code, k) }`
  never frees what `source` built.  The release leaks it too.
