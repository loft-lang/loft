<!-- size-exempt: a record companion, read by anchor and grep (DOC_QUALITY § Maintainer docs 2) -->
# CAVEATS-history.md — records moved out of [CAVEATS.md](CAVEATS.md)

The working doc lists the caveats that hold now; what is here is finished work kept for the
reasoning it records.

## Moved from CAVEATS.md on 2026-12-14

### C60 (shipped) — Hash iteration in key order, DONE 2026-04-13

Shipped on branch `quality`.  `for e in h { ... }` walks the hash in
ascending key order, yielding `reference<T>` — same shape as
`sorted`/`index`.  Implementation: the parser substitutes the iterated
expression with a `hash_sorted(h, tp)` call that builds a u32-stride
rec-nr scratch in the hash's own store (allocation co-location lets
the yielded `DbRef{store, rec, pos=8}` resolve directly to live hash
records).  Iteration routes through the existing `Ordered` (`on=3`)
bytecode — no new opcodes, no new runtime mode.

Commits: pieces 1 (`e50fffe`), 2 (`8d4d573`), edit A (`2e20ba2`),
edit E (`63226b8`), piece 3 (`2145a8d`), native (`0b85cd2`), Step 9
`#remove` diagnostic (`705338e`), docs Step 4 (`363ed12`).  Six
acceptance tests green in `tests/issues.rs::c60_hash_iter_*`.

The original design is § C60 (original design) below.

Its decision-table row read:

| ~~C60~~ | — | **Done** 2026-04-13 — `for kv in hash` yields a `HashEntry` with `.key` / `.value` in insertion/deletion-aware order via the internal ordered index.  See CAVEATS.md § C60 long-form |

The entry above was written when it shipped: today a hash walk takes `on=4`, not `on=3`, and its
scratch holds `(record, offset)` pairs (DATABASE_INDEXES.md § What a walk over the buckets holds).

## Moved from CAVEATS.md on 2026-09-30

### C60 (original design) — Hash iteration in key order (designed 2026-04-13)

A collection type you can't iterate breaks the "vector, hash, sorted,
index" promise.  **Decision (revised):** `for e in hash` iterates in
**ascending key order**.  Determinism wins over efficiency — the lift
costs O(n log n) per loop, and users who care about that use `sorted`
or pair the hash with a `vector<K>`.  This is *not* the earlier
"unspecified order" decision; deterministic order is worth paying for.

#### Syntax

Mirror the other collection types — the loop variable is the
**record**, not a tuple:

<!-- from tests/reference/hash-order.loft -->
```loft
struct Entry { name: text, count: integer }
struct Bag   { data: hash<Entry[name]> }
```
<!-- from tests/reference/hash-order.loft -->
```loft
b = Bag { data: [
    Entry{name:"zebra", count:1},
    Entry{name:"apple", count:5},
    Entry{name:"mango", count:3},
] };

for e in b.data {              // visits apple, mango, zebra (ascending name)
    seen += "{e.name}={e.count} ";
}
```

No new tuple-destructuring syntax is required (keeps the for-loop
head simple and consistent with `for e in vector`, `for e in sorted`,
`for e in index`).  Users read the "key" via plain field access on
the iterated record.

#### Multi-field and descending keys

- `hash<T[a, b]>` iterates in lexicographic order of `(a, b)`.
- `hash<T[-score]>` iterates descending — the `-` prefix matches the
  existing `sorted`/`index` convention.
- `hash<T[region, -date]>` combines both.

#### Iteration invariants (documented)

- **Order**: ascending on each key field, `-` flips per-field.
- **Mutations during iteration**: adding/removing entries is unspecified
  (may miss, may double-visit); modifying a key field on an iterated
  record is unspecified (order invariants break).  Loft does not
  guarantee snapshot iteration — the sorted scratch references the
  original records.
- **Empty hash**: zero iterations.
- **Loop attributes**: `#index` (0-based position in the sorted
  iteration), `#count` (iterations so far), `#first` (true on first).
  `#remove` is **not** supported (invalidates the sort order).
- **Filter clause**: `for e in h if e.count > 10 { … }` works — same
  as other collection filters.

#### Implementation sketch

**Parser** (`src/parser/fields.rs:599`): replace the current
`"Cannot iterate a hash directly"` error with a new iteration code
(`on = 4` alongside Vector=1, Sorted=2, Index=3).  Route it to a new
helper `parse_iter_hash` in `src/parser/collections.rs`.

**Lift at loop setup**: before the loop body, codegen emits a
pre-loop block that:

1. Allocates a scratch `vector<reference<T>>`.
2. Walks the hash's record-store for the struct type and collects a
   reference to each live record into the scratch.  The walk uses the
   existing `Stores::walk_records(db_tp, callback)` pattern already in
   `src/database/search.rs` — new helper needed if none matches
   exactly, otherwise the "validate" walk at `search.rs:327` is the
   right shape.
3. Sorts the scratch by extracting key fields from each reference.
   The sort comparator is generated from the hash's `Vec<u16>` key
   field indices (stored in `Type::Hash(content, key_fields, _)`).
4. Iterates the scratch as a normal `vector<reference<T>>` loop —
   reusing the existing vector-iteration codegen path.

**Native codegen**: same sequence in emitted Rust.  Each key-field
access becomes a direct field read; the sort uses Rust's
`slice::sort_by` with a generated comparator.

**Interpreter**: new opcode `OpHashCollect(hash_ref) -> DbRef` that
walks the hash's records into a fresh vector and returns it.  The
sort is a separate pass using existing vector-sort machinery.
Alternative: a single `OpHashIterSetup(hash_ref) -> DbRef` that
produces a sorted vector in one step — saves a bytecode op at the
cost of less composability.

**Scope honestly**: **M–MH**.  New opcode + database walk + sort
integration + parser route.  Two days of work if nothing else bites,
up from the "medium" rough estimate — but the design is concrete and
the scope is bounded (no tuple-destructuring, no new iterator
protocol, no bucket-walk in `src/hash.rs`).

#### Implementation: 9 independently-testable steps

Each step lands as its own PR with its own test.  A later step may
depend on an earlier one, but nothing requires "land it all at once".
A session that runs out of time mid-way leaves the codebase in a
working state with partial feature coverage.

**Step 1a (DONE 2026-04-13)** — `hash::records` Rust primitive in
`src/hash.rs` walks the bucket array in internal order.  `#[allow(dead_code)]`
until a loft-level caller lands in Step 3.  Tests:
`tests/data_structures.rs::hash_records_walk`, `hash_records_empty`.

**Step 2 (DONE 2026-04-13)** — `hash::records_sorted` sorts the
Step 1 output by the hash's key fields using the existing
`keys::compare`.  Covers multi-field lexicographic order for free
(Step 6 merged here).  Ascending-only; the `-` descending prefix
(original Step 7) turns out to be out-of-scope — hash keys are
ascending-only at the schema level per
`src/parser/definitions.rs:1198`.  Tests:
`hash_records_sorted_single_field`, `hash_records_sorted_multi_field`.

**Step 3 — Parser accepts `for e in hash` (locked path 2c,
2026-04-13).**  Replace the "Cannot iterate a hash directly" error at
`src/parser/fields.rs:599` with a route that emits `on=4`, a new
hash-iteration mode handled entirely by the runtime.

Three paths were evaluated after the session-2 parser desugar
attempt (commit `f5d4272`, reverted) revealed the layout pitfall.
Path 2c is chosen because it preserves the design mandate —
**hashes behave like any other data structure** — most directly:
the parser change is a two-line update to `fill_iter`, and
everything else (loop attributes, filter clause, field access) is
handled by existing Sorted/Ordered iteration code reused unchanged.

**Rejected paths:**

- **2a (first-class `Type::Ordered`).** Correct but crosscuts type
  inference, parse_type_full, serialisation, and the `get_type`
  resolver.  Weeks of work; `Parts::Ordered` today is purely a
  database-level degradation of `sorted<T[k]>` (`src/database/types.rs:261`)
  with no user-facing type.  Overkill for "let me iterate a hash".
- **2b (parser IR desugar).** Emits explicit low-level loop
  (`Insert([Set(scratch, hash_sorted(h)), Loop(...)]))`) that reads
  rec-nrs from a scratch vector and synthesises references at
  pos=8.  Requires a new IR primitive — "construct `Reference<T>`
  from `(store, rec, pos)`" — that loft doesn't have.  Adding it
  opens questions about lifetime/dep tracking for synthetic refs.
  Verbose and leaks the desugaring into every hash-iteration user's
  IR dumps.

**Chosen path 2c — runtime `on=4` mode.**

The parser treats `Type::Hash` identically to `Type::Sorted` in
`fill_iter`: emit iterator setup with `on=4, arg=<hash type id>`.
At runtime, the existing `OpIterate` / `OpStep` dispatch on `on`;
adding `on=4` arms is a non-invasive extension (no new opcode slot
— the dispatch is a `match on & 63 { 1=>…, 2=>…, 3=>…, _=>panic }`
at `src/state/io.rs:575` and `:720`).

**`iterate()` on=4 arm (src/state/io.rs:551):**

1. Read the hash `data: DbRef` from the stack (same as on=1/2/3).
2. Call `stores.build_hash_sorted_vec(&data, arg as u16)` — the
   existing helper at `src/database/allocation.rs` (commit
   `deabb62`) builds a fresh `u32`-stride vector of rec-nrs sorted
   by the hash's key fields.  **Rewrite** that helper to write
   `u32` rec-nrs at 4-byte stride (not 12-byte DbRefs) — this is
   the one runtime layout fix beyond the parser tweak.
3. Stash the scratch vector's DbRef in a companion loop-local
   allocated by `parse_for_iter_setup` (src/parser/collections.rs:806)
   — named `{id}#hash_scratch`, 12 bytes, lifetime = the loop.
4. Push `start=0` and `finish=len(scratch)` — same two-u32 protocol
   as on=2/3.

**`step()` on=4 arm (src/state/io.rs:708):**

1. Read the scratch DbRef from the companion slot allocated in
   iterate step 3.
2. Advance `cur` to the next position (trivial: `cur+1` until
   `finish`).
3. Read the u32 rec-nr at `scratch.pos + 8 + cur*4`.
4. Return `DbRef{store_nr = original hash's store, rec = <u32>,
   pos = 8}`.  **Matches Ordered's yield shape identically** —
   field accesses on the loop variable go through the standard
   `reference<T>` field-offset path with pos=8.

**Parser-side:**

- `src/parser/fields.rs:599` (the current "Cannot iterate" error) —
  replace with `Parts::Hash(_, _) => { on = 4; arg = known; }`.
- `src/parser/collections.rs:806` (`parse_for_iter_setup`) — when
  the iterated type is `Type::Hash`, allocate the
  `{id}#hash_scratch` companion variable alongside `{id}#index`.
  Pass its slot offset into `OpIterate`'s operand stream as a new
  `u16` argument.  The existing on=1/2/3 arms ignore this extra
  operand; on=4 consumes it.

**Why this matches the "uniform with other collections" mandate:**

| Aspect | Sorted/Index | Hash (on=4) |
|---|---|---|
| For-loop syntax | `for e in s` | `for e in h` |
| Element type | `reference<T>` | `reference<T>` |
| Yielded `pos` | `8` (+ stride for Sorted) | `8` |
| Loop attributes | `#index`/`#count`/`#first` | same, same dispatch |
| Filter clause | `for e in s if …` | same |
| `#remove` | allowed / diagnosed per-collection | rejected with hint (Step 9) |
| Parser work | `fill_iter` sets `on=1/2/3` | `fill_iter` sets `on=4` |

There is no observable difference at the user level — hash is just
another iterable collection.

**Scope honestly: M.**  One helper rewrite (`build_hash_sorted_vec`
to emit 4-byte rec-nrs), two runtime arms (iterate + step at
on=4), two parser edits (`fill_iter` and `parse_for_iter_setup`
companion variable).  Every piece is bounded; each goes into its
own commit following DEVELOPMENT.md § Commits.

**Piece 1 landed 2026-04-13 (commit `e50fffe`).**
`Stores::build_hash_sorted_vec` now emits u32 rec-nrs at 4-byte
stride.  Unit test `tests/data_structures.rs::hash_sorted_vec_u32_layout`
validates the layout.

**Pieces 2–5 session-2 attempt (2026-04-13, not committed):** fill_iter
hash arm flipped to `on = 4; arg = known;` and the codebase built
clean.  But running `for e in h { println("{e.name}"); }` hit pass-1
"Unknown type null" on the field access — because the type flow
through `parse_for_iter_setup` is NOT just fill_iter.  That function
determines the loop-variable type via `for_type(&in_type)` which for
`Type::Hash` returns something that doesn't land on a struct
reference.  So pieces 2–5 are more tangled than the pure fill_iter
edit suggests.

**Concrete next-session start:** check `for_type` (at
`src/parser/control.rs:1901`) for the `Type::Hash` arm.  It needs to
return `Type::Reference(content, dep)` when the hash is being
iterated, same as Sorted/Index do.  That's the parser-side
prerequisite before flipping fill_iter.  Runtime on=4 arms come after.

**Step 4 — Ship Steps 1–3 as the minimum viable hash iteration.**
Nothing new to implement; just land the combined behaviour, update
`doc/12-hash.html` source, delete the caveat-level documentation of
"cannot iterate".

*Test:* integration — hash iteration used in a real loft program
compiles and runs under both interpreter and `--native`.

**Step 5 — Loop attributes (`#index`, `#count`, `#first`).** Because
Steps 1–3 desugar to a vector iteration, these work "for free" via
the existing vector-iteration path.  Confirm and test.

*Test:* `for e in h { total += e.count * (e#index + 1); }`
produces the expected weighted sum.

**Step 6 (DONE 2026-04-13, merged into Step 2).** `keys::compare`
already supports multi-field lexicographic order.

**~~Step 7~~ — Out of scope.** Hash keys are ascending-only at the
schema level today (`src/parser/definitions.rs:1198` rejects
`hash<T[-k]>` with "Structure doesn't support descending fields").
Supporting descending on hash would be a separate schema change,
not part of C60.  Users who need descending iteration can pair the
hash with a `sorted<T[-k]>` field, which does support `-`.

**Step 8 — Filter clause.** `for e in h if e.count > 10 { … }`.
Because Step 3 desugars to vector iteration, the filter clause on
`for` already works via the existing vector path.  Confirm and test.

*Test:* verify filtering skips records whose condition fails.

**Step 9 — Reject `#remove` with a clear diagnostic.** A `hash`,
`trie` or `spatial` loop walks a pre-sorted snapshot; `#remove`
would not reach the collection.  Emit a parse-time error naming the
kind the author wrote:
*"#remove is not supported when iterating a `hash` — the loop walks
a snapshot of the records, so the removal would not reach the
collection; remove by key instead (`hash[key] = null`)"*.

*Test:* parse-error test matching the diagnostic.

Scope per step:
- Steps 1, 2: **S** each (native function + one test).
- Step 3: **S** (parser rewrite, one line of routing).
- Step 4: **XS** (integration + docs).
- Steps 5, 8: **XS** each (confirmation tests, no code).
- Steps 6, 7: **M** together (comparator logic).
- Step 9: **XS** (diagnostic + test).

Total realistic: **one focused day**, down from the earlier "two days"
estimate — the step decomposition removes the speculative overhead.


## #1031 — `u32` one short of its name (until 2026-11-12)

**#1031 — `u32` is one short of its name, by construction.** The local and the field agree
now. `u32 = 4294967295` is still refused: `default/01_code.loft` declares `u32` as
`integer limit(0, 4294967294) size(4)`, keeping the top code back — and per the table above
that reserved code is the one no non-null read tests for, so it buys the refusal without
buying a null — and since @C127 no declared range buys one, whichever end its spare code
sits at. The 2026-08 changelog line "`u32` finally holding every `u32`" overstated the
fix, and is corrected.

Since 2026-11-12 `u32` is `limit(0, 4294967295) size(4)`: the whole width, and `u32?` keeps
the top code for its null as `u8?` does.

## Native build — same-symbol cross-package `#native` collision (until 2026-11-24)

Closed by @PLN225 R3: a package's own native library (`[native] crate`) is refused, so two
packages can no longer each ship one exporting the same symbol; the collide fixtures went with it.

Two native packages (`[native] crate`) that export the **same `#native` symbol**
can't be disambiguated under `--native`: the C-ABI link resolves first-`.so`-wins,
and the interpreter's bridge registry resolves last-loaded-wins (a *pre-existing
both-backend* hazard).  Today `--native` **rejects a reachable call** to such a
symbol with a clear `compile_error!` ("rename one with `#native \"<unique>\"`") —
so you never silently call the wrong fn; two packages sharing an *unused* symbol
still build.  `--interpret` keeps its existing (silent, last-loaded) behavior.

- **Workaround:** rename one of the colliding `#native` symbols (when you own the
  package); the error names the symbol.
- **Deferred fix** (canonical home: [NATIVE.md § Open work](NATIVE.md) —
  @PLN26 and its successor loft#388 are both closed/parked): per-package symbol
  namespacing so same-symbol packages coexist — touches the cdylib export, the
  interpreter registry, and codegen in lockstep; only needed to *call* a symbol
  two un-renameable packages both export (uncommon).
- **Repro / guards:** `tests/lib/collide_a` + `collide_b` (both export
  `collide_shared`), `collide_main` (calls both → rejected) / `collide_unused`
  (unused → builds); in-crate `native_symbol_collision_across_packages_detected`.

## Stale wasm runtime rlib after the i64 migration (until 2026-11-24, @PLN225)

Moved from CAVEATS.md § the integer migration when the rustc writer, and the wasm runtime rlib
its `--html` build linked, were retired (`@C170`):

- **Stale derived artefacts after the migration (discovered
  2026-04-21).**  Neither `cargo test` nor `make ci` rebuilds
  `target/wasm32-unknown-unknown/release/libloft.rlib`.
  A developer who runs `cargo test --release` against a
  post-migration source tree but pre-migration artefacts will see
  **html_wasm failures** that look like real regressions: `--html`
  rustc errors cite `codegen_runtime.rs:1244` (old `cr_rand_int`
  position) vs. current line 1409.
  Rebuild commands are in `DEVELOPMENT.md § Common pitfalls`.
  This class of tripwire is a general post-migration risk, not a
  language bug.
