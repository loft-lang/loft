# Refusals priced against their routines

The decline census (`make decline-census`, [REWRITE_REASONS.md](../../../doc/claude/REWRITE_REASONS.md))
counts the sites each rewrite matched and then refused, by reason.  It counts SITES, not
time.  This file takes the slowest routines of the laptop's C ship lane, finds the refusals
that sit in their hot functions, and prices each one: the C the rule would have produced,
or the loft source rewritten into the shape the rule admits, against the emitted unit as it
is.  It answers one question: which loosening of an existing rule would make a real program
faster, in the way #2714 (`(R-DecodeView)`'s structure clause) and #2715 (`(R-LoopRecord)`
admitting owned call-bind destinations) did.

## Method

- **Body:** the decline census at `9b4bfd893d` (61 programs, 111 283 admissions, 8 415
  refusals over the 64 rules that report them).  Routines picked from
  `bench/portal/results/laptop.tsv` at `645133d85f`, the C ship lane's ratio over 2.2×.
- **Where the time goes:** the ship lane's unit (`LOFT_RELEASE_PASS_PROBE=1 loft --emit-c`),
  built `cc -std=c11 -O3 -g` ([`hand_price_c.sh`](../hand_price_c.sh)), run under
  `valgrind --tool=callgrind`; a routine's figure is `--n 6` minus `--n 2`, so the setup
  cancels.  Instruction counts, never wall clock: the full portal run was measuring on the
  same machine.
- **Which refusals:** `scripts/decline_census.py --functions <bench.loft> <fn>` on every
  function carrying 5 % or more of the routine.
- **A price** counts only when the result hash and sink are identical between the base and
  the variant.  The edit scripts and patches are in [`refusals/`](refusals/).
- **Not yet timed.**  Each price below is an instruction count; the loosenings worth building
  are A/B'd with [`ab.py`](../ab.py) on gcc and clang before they are built.

## Findings, by what they are worth

| routine | × | the lever | priced | kind |
|---|--:|---|--:|---|
| `hex_recover/field_digest` | 2.91 | `(R-Header)` admits a `&vector` parameter | **−71.3 %** | a rule's MATCH misses a type; no refusal logged |
| `cbor/decode` | 2.69 | `(R-DecodeView)` admits a frame held in a local of the root | −58.7 % by instructions; **not built**: no program but the bench holds a frame in a local | the bench's shape, not a rule's gap |
| `14_stdlib_vector/sum` | 2.72 | `loft_vector_sum_int` written so gcc vectorises it cleanly | −38 to −40.5 % | a runtime kernel, no rule |
| `hex_shape/parts_fill` | 2.41 | `(R-RecPtr)`'s held-element clause admits the `!` discharge (`pt = parts[pi]!`) | **−20.2 %** | a pattern miss; no refusal logged |
| `slope_path_with_undo` | 2.57 | `(R-RecPtr)` binds a view put to an existing element after a `null` init; `(R-CompleteWrite)`'s field arm | −9.4 %, −11.0 % with both | a refusal the census does not count |
| `arguments/parse` | 2.72 | `(R-TextBorrow)`'s versioned clause on the C, then `(R-SliceBorrow)` on the borrow | −4.8 %, −11.5 % with slices | a clause in the formal text, never built on the C |
| `arguments/parse` | 2.72 | parked work texts never used | −3.2 % | codegen leftover, no rule |
| `hex_roof/roof_match` | 2.66 | `loft_vh_lim`'s bound check; the null test in `loft_i2f` | −5.0 %, −5.7 % | runtime and parameter proof, no rule |
| `drawing/fill_circle` | 2.29 | the span fill called out of line | −30.0 % by instructions; **timed a net loss** (graphics +5–9 % on both compilers) | runtime (`loft_fill4`), not built |
| `zttext/flow_layout_full` | 2.89 | a parked work text not moved into its local (`R-BufferReturn/bind`); the argument copy of an arena text kept; `(R-RecPtr)`'s parameter clause after the buffer's mint | −9.3 %, −5.0 %, −2.2 % (−16.5 % together) | two no-rule codegen sites and one refusal |
| `23_lru/lru_mixed` | 2.98 | `(R-RecPtr)` "the remainder may grow a store" (all three sites) | −0.08 % | **a refusal that does not matter** |
| `17_consumer_moros_dryopea/map_json` | 2.35 | the C runtime's JSON reader (84 %) | — | runtime (`src/c/loft_json.h`), no rule |

The census is a poor guide to the cost by itself.  Four of the five rule finds are sites
the census does not count: the rule never matched at `field_digest` and `parts_fill`,
`decode`'s blocker returns before it logs, and `slope_path_with_undo`'s refusal
(`bound null`) returns before `view_extent_verdict` counts.  None of `drawing`'s large
census counts (`(R-Place)` 122, `(R-Reuse)` 104, `(R-RecPtr)` 95) sits in `fill_circle`'s
hot path.  The largest refusal counts (`(R-RecPtr)`'s growth reason,
427 sites) moved nothing on the routines priced here, which agrees with
[`recptr-remainder.md`](recptr-remainder.md); on `slope_path_with_undo` admitting two of
them made the routine SLOWER.

## `hex_recover/field_digest` — `(R-Header)` misses `&vector` parameters

96.5 % of the routine is `sort_keys(v: &vector<integer>)`, an insertion sort.  Every element
access goes through `loft_vec_get` / `loft_vec_get_at`: a store lookup, a record walk and a
bounds check, six times per inner step.  The loop only sets elements in place, so it passes
`(R-Header)`'s gate, but it never reaches the gate.  The candidate test at
`src/opt/header.rs:202` reads

```rust
!path.1.is_empty() || matches!(vars.tp(path.0).base(), Type::Vector(_, _));
```

and a `&vector` parameter's `base()` is `RefVar(Vector)`.  `Type::peel_link`
(`src/data.rs:1968`) is the call that looks through the link, and `(R-Inputs)` already uses
it (`src/opt/hoist.rs:1535`).

- **Price:** `sort_keys(v: vector<integer>)` in a scratch copy
  ([`refusals/hex_recover_v1.patch`](refusals/hex_recover_v1.patch)) makes `(R-Header)` fire:
  the header is taken once before the loop, and the accesses go through `loft_vh_*`.
  466.7 M → 133.8 M instructions per 4 ops, **−71.3 %**, hash `4fba3baf` unchanged.
- **Sound:** `(R-Header)` needs that nothing in the loop moves the record or changes its
  length.  The `&` link does neither.  A rebind through `&` inside the loop lowers to
  `OpClearVector` + `OpAppendVector`, which the gate already refuses.
- **How general:** five `&vector` parameters in the body; `sort_keys` is the only one that
  gains.  Crawler's `talus_relax` already holds its header by another path, and the others
  grow their vectors, which the gate refuses anyway.
- **The change:** `.base()` → `.peel_link()` in `indexed_vectors`.  That function also feeds
  the apart clauses (`src/opt/hoist.rs:767`, `:836`); `owned_local`
  (`src/opt/body_writes.rs:225`) and the apart test exclude `RefVar`, which the build has to
  confirm.  Guard: a loft-suite cell under `@FR-R-Header` holding an in-place sort through
  `&vector`, one vector passed as two `&` parameters, and a rebind through `&` inside the
  loop that must stay refused.
- **The instrument gap, closed:** the candidate filter logs "the indexed variable does not
  type as a vector" (`R-Header`), so a site of this class is counted.

## `cbor/decode` — `(R-DecodeView)`'s local-frame clause

66.4 M instructions per op against the twin's ≈ 25 M.  `read_value` is 85 % inclusive: about
380 instructions per decoded value, most of it the frame (a parked work text taken, set and
put back on every call; eleven release checks on references that are always null), byte
reads through `loft_vec_get`, and a store resolve per field write.

- **The refusal is not the one the census names.**  The census lists "a decoded value
  returned out of its frame" at `n_decode` and `n_read_value`; the same label stays when the
  clause fires.  The blocker logs nothing: `decode_op` holds its frame in a local, and
  `root_frame` (`src/lower/decode_view.rs:919`) answers `None` for any frame that is not a
  parameter.  `(R-DecodeView)`'s own text lists "a frame held in a local of the root" as not
  yet admitted.
- **Price:** wrapping the decode in `fn dec_next(frame) { decode(frame).next }`
  ([`refusals/cbor_local_frame.patch`](refusals/cbor_local_frame.patch)) admits the root and
  emits the shape twin: 66.4 M → 27.4 M, **−58.7 %**, about 1.1× the twin.
- **The bench reads only `.next`.**  With the clause admitted, the row would time a
  validating walk while the twin builds the whole tree.  That gain would be the bench's
  shape, not a real program's: the bench has to read part of the decoded value before this
  clause is built or priced.
- **How general — none outside the bench: not built.**  Every decode in the libraries takes
  its frame as a PARAMETER, which the structure clause already admits (`pluginabi`'s
  `check_request`, `reply_is_ok`, `reply_out_b64`, `reply_err_code`; `cbor`'s own
  `read_value` walk), and no consumer decodes.  Only `cbor`'s docs examples and its bench's
  `decode_op` hold a frame in a local, and `decode_op` decodes two local frames (`do_map`,
  `do_arr`) where the model names one frame per root: the clause would need the frame
  switched per call and a proof that each local outlives every span into it — a
  memory-model extension for one bench whose loop reads only `.next`.  The bench now
  decodes the way a program does (loft-lang/loft-libs-core#68): `read_map(frame)` and
  `sum_ints(frame)` take the frame and read the decoded value, as `pluginabi`'s roots do,
  and the twin makes the same reads.  Both are roots under the structure clause as it
  stands; the row measures 2.72× (it read 2.69× in the old shape): the decoder's own
  per-call cost, not a refusal.
- **The instrument gap, closed:** `root_frame` names the test that refused a function handing
  bytes to a decoder (`R-DecodeView`: "the decoded bytes are not a parameter", "another
  parameter may alias the frame", …).

## `17_consumer_moros_dryopea/slope_path_with_undo` — `(R-RecPtr)`'s `bound null`

2.25 M instructions per op, about 1 065 a step.  Inclusive, with `-O3` inlining most
helpers: `n_c_slope_path__fr` self 37 % (`map_set_height`, `map_ensure_chunk` and the
restore loop inlined), `n_undo_push` 27 %, `n_map_get_hex__nn6` 24 %, `n_map_set_hex__nne`
24 %.  The null-checked `%` and `/` of `chunk_idx_32` / `hex_idx_32` are about 12 % across
them; the twin pays that floor division too.

- **`(R-RecPtr)` refuses `bound null`** at `_vr_dst` in both copies of `map_set_hex`.
  `(R-ValueRecord)`'s copy into a place that is not pure binds its destination in two
  statements, `Set(t, Null)` then `OpPutRef(t, place)` (`bind_ref`,
  `src/value_record.rs:2838`).  `record_view_ptr` refuses any view whose bind is `null`
  (`src/opt/hoist.rs:1843`) — a guard for a buffer minted later, which has no place yet —
  and returns before `view_extent_verdict` counts the site.  Here the put-ref names an
  existing element, so the place is fixed (`@FR-H-ShortRef`); the rest of the function is
  `vr_copy`'s `If`, whose null arm copies in place without growing a store.  Each of seven
  field writes per call pays a null test, the write check and a store resolution that gcc
  cannot merge.  Held as an address: **−9.4 %**
  ([`refusals/slope_varS.diff`](refusals/slope_varS.diff)); the same writes as one
  `loft_rec_w` run instead: −9.0 % ([`slope_varW.diff`](refusals/slope_varW.diff)).
- **`(R-CompleteWrite)` "a literal group leaves a field of the record unwritten"** at
  `undo_push`: both arms write all of `ue_prev`, but the scan stops at `(R-ValueRecord)`'s
  `If(present) {setters} else {null copy}` when it targets a FIELD; the whole-record form is
  admitted (`src/opt/loop_records.rs:380`).  The 88-byte prefill of each undo entry: −1.6 %
  alone, **−11.0 %** with the address above
  ([`slope_varSF.diff`](refusals/slope_varSF.diff)).
- **`(R-RecPtr)` "the remainder may grow a store"** at the restore loop's `ue`: −2.0 %
  ([`slope_varU.diff`](refusals/slope_varU.diff)).  Sound, but `ue` lives in `st`'s store
  and the grower is `map_set_hex(m, …)`; `mover_roots` names nothing for a loft callee, so
  the gate cannot prove the two apart.
- **Admitting is SLOWER at the chunk walks:** the same reason at `gh_c` / `sh_c` +1.9 %
  ([`slope_varD.diff`](refusals/slope_varD.diff)), `(R-View)` at `_vector_1` +4.0 %
  ([`slope_varA.diff`](refusals/slope_varA.diff)); a walk of four chunks does not repay a
  held header, and gcc already shares the store resolution between consecutive reads.
- **How general:** `bound null` sites, in-repo benches only: bench 17's two.  The library
  benches are not scanned yet.
- **The change:** `bind_record_ptr` (`src/c/body.rs:3897`) takes only a `Value::Set` at the
  bind; admit an `OpPutRef(Var(r), place)` that directly follows `Set(r, Null)` as the bind,
  take the address after it, and let `record_view_ptr` judge the statements after the
  put-ref instead of refusing.  Count the decline in the census.  A wider alternative is a
  C-emitter peephole that runs consecutive `OpSet*` on one reference as one `loft_rec_w`
  run, as `OpCopyRecordEmitter` already does (`src/c/body/value.rs:315`).

### `map_json` — the runtime's reader

No refusal: the emitted loft code is 0.22 % of the routine.  `loft_record_from_text` is
84 % (`jl_token` 17 %, `pr_struct` 10 %, `jp_validate` 8.5 %, `jl_quoted` 6.8 % — every
string is scanned twice, by `jp_validate` and by `jl_quoted`); the formatter (`loft_show*`)
is 16 %.  The levers are in `src/c/loft_json.h`.

## `zttext/flow_layout_full` — the refusals sit on code that does not run

80.79 M instructions per op.  `layout_tokens_from` 86.6 % inclusive; `place_line` 49.1 %
(13.5 % self); `slice_runs__tr0r__in`, the `(R-Transient)` twin, 43.9 % (28.1 % self, 7.8 %
inlined store reads), about 86 k calls per op at ≈ 410 instructions each; `next_line` 31.6 %;
`seg` 13.4 %; `loft_push_code_slow` 8.1 %; `default_style_in` 5.4 %.  The variants are made
by [`refusals/flow_layout_variants.py`](refusals/flow_layout_variants.py); hashes
`eb888d85` / `ed7dd83a` unchanged in each.

- **The census's zttext counts do not matter here.**  `(R-LoopRecord)` "a heap-owning type"
  and `(R-RecPtr)` at `_elm_1` are refused in the plain `slice_runs`, which is not emitted:
  the twin runs instead (`(R-RecPtr)`'s `p` re-read in the twin: −0.14 %).  `(R-Reuse)` and
  `(R-ExitVector)` in `place_line`, `next_line` and `slice_runs` are refused on unused
  parameters and on `?` fallback records made only when an element is null.  `seg`'s
  `(R-LoopRecord)` and `(R-View)` refusals: its time is the character scan, whose header is
  already held.
- **`(R-RecPtr)` "no fusable field read or write"** at `tok` in `next_line`: −0.64 %.
- **`(R-RecPtr)` "the remainder rebinds the view"** at `default_style_in`'s `__retbuf`: four
  field writes, each resolving the store; the "rebind" is the buffer's own conditional mint,
  after which the reference is fixed.  **−2.2 %**.  The parameter clause should start its
  remainder after that mint (`src/opt/hoist.rs:2492`); 21 sites carry the reason.
- **Not a refusal — a parked work text moved away, −9.3 %.**  `(R-BufferReturn)`'s bind
  clause (`src/c/body.rs:7846`) moves the work text of `s = buf_slice_text(…)` into `s`.
  That empties the buffer `(R-WorkPark)` keeps between calls, so every pass claims fresh
  memory (520 k `loft_push_code_slow` calls) and frees `s`.  Spelling the call inline in the
  `Run` literal already makes the compiler emit the borrowing form (−8.2 %).  The change: a
  local read only as a text before the next call at the site reads the buffer instead of
  taking it.  5 such moves in zttext's unit, 4 across the 23 in-repo bench units.
- **Not a refusal — an argument copy kept, −5.0 %.**  The `@FR-F-ParamText` copy in
  `measure(r.str, resolve(r.style))` stays because `writes_store` answers yes for any call
  through a function value (`src/opt/arg_copy.rs`).  `r.str` is a transient arena text that
  no store growth moves.  Found in zttext only.
- `place_line`'s height loop builds run texts it never reads: −10 % (the old F1 lever;
  `(R-StreamWalk)`, which covered it, went with the rustc writer).

## `hex_shape/parts_fill` — `(R-RecPtr)` misses the `!` discharge

12.09 M instructions per op, the twin 5.18 M (2.33×, matching the timed 2.41×).  gcc
inlines everything into `fill_op`; by origin: the `parts_fill` body 25.0 %, wrapping
`+ - *` 16.5 %, `loft_at` (the store address of `parts[pi]`) 14.7 %, `sign_root3` 11.8 %,
`loft_vh_at_ref` 8.2 %, `part_within` 7.2 %, `memcpy` 4.6 %, `loft_vh_lim` 3.9 %.  The
checked lane's 35.85 M is half checked integer arithmetic (`loft_mul` 37.7 %) and ~9 %
call-depth frame wrappers: fault checks, not refusals.

- **The held-element clause does not match `!`.**  `held_element_bind`
  (`src/c/body.rs:4459`) admits a plain `v[i]`, the `for e in v` head and the `?` discharge
  (`[Set(ncc, v[i]), If(ncc, ncc, default)]`).  `pt = parts[pi]!` (`hexbox.loft:213`,
  `:230`) lowers through `handle_present` (`src/parser/operators.rs:5355`) to
  `Set(ncr, v[i])`, an `If` whose arm halts on null, then `Var(ncr)` — not matched, and
  nothing logged.  Each part read per cell pays `at_ref`, the `rec != 0` test and a
  `loft_rec_ptr` store lookup instead of `base + pi * 32`.
- **Price:** **−20.2 %**, both as a C edit
  ([`refusals/parts_fill_addr.py`](refusals/parts_fill_addr.py)) and as the source spelled
  `parts[pi]?`; −24.2 % with the fields read straight from the element; −32.5 % is the
  ceiling with the parts held apart on the stack.
- **Sound:** on a hit the address equals `loft_rec_ptr(pt)`, which `LOFT_VERIFY`'s
  `LOFT_PROVED` already checks; on a miss the panic fires before any use.  No new proof.
- **How general:** 26 `x = v[i]!;` binds in the library benches (`hex_place` 9, `hex_draw`
  7, `cbor` 6, `hex_shape` 2), not all of them on a counter.
- **The change:** recognise the three-op `!` shape, its halting arm a call of `n_panic`, and
  answer it as the `?` form does; `record_ptr_line` (`src/c/body.rs:4422`) then emits the
  held address when the index is a counter, and the panic test stays.  Log a reason for a
  held-element bind the clause does not match.
- The census's `hex_shape` counts (`(R-WorkBuffer)` 79, `(R-View)` 31) sit in
  `wall_chain_walk` and others; in `fill_op` they are 0.5 % of the routine.

## `drawing/fill_circle` — the span fill, not a refusal

339 k instructions per op, the twin 238 k: 1.43× by instructions where the timed ratio is
2.29×.  The span fill (`loft_fill4` inlined into `polygon_generic`) is 37.5 %,
`polygon_generic` itself 27.8 %, `loft_vh_at_addr` 5.2 %, `loft_pa_i64` 5.0 %.  At the
scanline call site gcc leaves the fill scalar, 4 instructions a pixel; the horizontal-edge
copy of the same fill and the twin's loop are vectorised.  A scalar four-byte store loop is
bound by store throughput, which is why the time diverges from the instructions.  The bench
builds and runs headless.

- The fill moved into its own non-inlined function: **−30.0 %** instructions
  ([`refusals/fill_circle_span.py`](refusals/fill_circle_span.py)).  **Timed, it is a net
  loss — not built.**  `ab.py` over every routine of the six programs that fill (`12_drawing`,
  `14_stdlib_vector`, `16_consumer_shapes`, `18_consumer_crawler`, `drawing`, `graphics`), 107
  comparisons: on gcc `fill_circle` −9.1 %, `fill_star` −16 %, `wide_line` −4.2 %, but
  `graphics`' `fill_rect` +8.9 % and `fill_triangle` +5.3 %; on clang no `drawing` routine
  moved and `fill_polygon` +7.1 %, `fill_rect` +5.4 %, `fill_triangle` +7.8 %.  The premise was
  wrong too: gcc DOES vectorise the inlined span (`-fopt-info-vec`: "loop vectorized using 16
  byte vectors" at each of the four inlined fills of `polygon_generic`); the scalar four-byte
  stores the profile showed are the vector loop's scalar tail, which a short span spends most
  of its elements in.  The out-of-line copy ended its spans differently; that is code layout,
  not a mechanism, and `LOFT_FILL_LONG`'s note records the same trade measured before.  What is
  left of `fill_circle`'s gap is the short spans' tail: `graphics` guards its fills with
  `loft_fill_span(…) >= 8` and keeps short spans in its own loop, `drawing`'s `pil_hline` fill
  (`@FR-R-Fill`'s plain form over `lo..=hi`) has no guard.  Whether the guard pays there is the
  next price, if any.
- `LOFT_VH_OUT` dropped from `loft_vh_at_addr` where the counter proves the index: −4.0 %.
- No refusal here is worth loosening: `polygon_generic`'s and `fill_poly`'s refusals are in
  the edge setup, under 0.5 %.

## `14_stdlib_vector/sum` — the reduction kernel, not a rule

No refusal: `(R-BoundedNest)`'s reduction clause already turns the loop into
`loft_vector_sum_int` (`src/c/loft_rt.h:7646`).  The kernel's eight-lane `hs[8]` / `ss[8]`
arrays (`loft_rt.h:7661–7681`) make gcc vectorise across lanes with shuffles and spill four
accumulators: 73 instructions per 16 elements, 0.835 cycles an element by `llvm-mca`
(alderlake), against 0.25 for the twin's loop.  clang compiles the same kernel cleanly.

Priced kernel forms, gcc, instructions per sum (base 94 258); the generator is
[`refusals/mk_sum.py`](refusals/mk_sum.py):

| form | instructions | saving |
|---|--:|--:|
| eight lanes, `>> 41` taken once on the OR | 85 508 | −9 % |
| one plain loop, the shift hoisted (v2) | 81 000 | −14 % |
| v2 with `#pragma GCC unroll 4` (v4) | 58 580 | −38 % |
| gcc vector extension, two two-lane pairs (v5; needs an MSVC guard) | 56 076 | −40.5 % |

An OR of unsigned values is below 2^41 only when every value is, so the shift on the OR is
exact.  Timed (`ab.py`, against the eight-lane kernel): v5 −43 % on gcc but only −30 % on
clang; v4 −37 % on gcc and −43 % on clang; on clang the unroll hint is worth 7.5 % over v2.
So the kernel takes v5 on gcc and v4 on clang, and the plain loop elsewhere.  The predicted ratio is about 1.6×.  The rest (≈ 2×) is the language: each element
pays the null and overflow test that Rust's wrapping `iter().sum()` skips — `(Perf-Gap)`,
not a twin defect.  The unchecked floor is 50 855 instructions; reaching it needs the
elements' range proven.

## `arguments/parse` — `(R-TextBorrow)`'s versioned clause on the C

140.1 M instructions per op, the twin 47.2 M.  `classify` 75 % inclusive, `find_long_opt`
28 % (a linear `str_eq` and prefix scan, the twin's algorithm too), `find_short_opt` 11 %
(it formats `"{fch}"` once per option), the results text writes 11 %.

- **`(R-TextBorrow)` "the body may write a store"** at `arg` in `classify`: each argv word is
  copied with `malloc`.  Inside the `(R-Alias)` versioned copy, `argv`'s store is already
  tested to differ from the return buffer's, so the word can be a `loft_str` view there.
  The clause is in the formal text but not built on the C: `src/opt/text_borrow.rs:149`
  refuses on `may_write_store`, and `borrowed_texts` in `src/c/body.rs` never revisits that
  inside the versioned copy.  **−4.8 %** ([`refusals/borrow_arg.py`](refusals/borrow_arg.py)).
- **`(R-SliceBorrow)` on the borrowed word:** the slices `body`, `cluster`, `lname`, `lval`,
  `rest` become views once `arg` is one; **−11.5 %** together.
- **How general:** the same rule and reason refuse 45 sites in 12 programs.
- **Not a refusal:** parked work texts never used in `find_long_opt`, `find_short_opt`,
  `names` and `parse_op` are taken and put back on every call: **−3.2 %**
  ([`refusals/dead_work.py`](refusals/dead_work.py)).
- `(R-RecPtr)` "the remainder may grow a store" on the minted `Tok` elements is correct: a
  text field write claims space in the same store.

## `hex_roof/roof_match` — no refusal worth loosening

`ridge_at` 56.3 % (with `hexset_get`, `height_get`, `cellx` / `celly` and `track_distance`
inlined), `seg_distance` 35.6 %, `cone_at` 4.3 %, `dome_at` 2.5 %; `roof_match` itself under
0.15 %.  Its census refusals (`(R-RecPtr)` ×3, `(R-Place)`, `(R-ReturnField)` ×6,
`(R-Transient)`, `(R-ValueLocal)`, `(R-CopyView)`) sit in that 0.15 %.  `(R-Wrapper)` at
`seg_distance`'s `sqrt` prices 0.00 %: gcc inlines the wrapper.

Priced by C edits ([`refusals/hex_roof_r*.cdiff`](refusals/)), none a rule:

- `loft_vh_lim` recomputes `min(len, room / size)` on every access inside a twin that
  receives the header by value: **−5.0 %** without it.
- The null test in `loft_i2f` on `cellx` / `celly`'s `2*q + (r&1)`: **−5.7 %**.  The callers
  pass loop counters, so the parameter proof may be able to drop it.
- `seg_distance` runs out of line with two headers passed by value (≈ 10–15 % of call
  overhead); forcing it inline measured +2.4 %.

## `23_lru/lru_mixed` — the refusals do not matter

8.10 M instructions per op, the twin 3.06 M.  By mechanism: the reference-field get/set
protocol 26 %, the hash table probe, insert and remove 19 %, a record claimed and freed on
every evict and insert 18 % (≈ 400 instructions each; the twin reuses arena slots), SipHash
16 %, the loft functions' own lines 6 %.

- Every refused `(R-RecPtr)` view (`n_get`, `n_put` ×3, the walk in `n_lru_mixed`) has at
  most one scalar access, so a held address resolves the store as often as the plain read:
  all of them together **−0.08 %** ([`refusals/mk_recptr.py`](refusals/mk_recptr.py)).
- A reference-field clause (prev / next / head / tail through one address in `unlink` and
  `push_front`) is outside `(R-RecPtr)`'s pattern: **−0.67 %**
  ([`refusals/mk_refaddr.py`](refusals/mk_refaddr.py)).
- Dropping the tombstone test and the "referenced" mark (unsound, a probe only) saves 17 %:
  the protocol's cost is the weak reference's meaning, not a missed rewrite.
- The levers are outside the rules: reuse a freed record of the same size on
  remove-then-insert (18 %), the table path (19 %), the digest (16 %).  `table-handle.md`
  prices the table path.

## Built

| lever | measured | guard |
|---|---|---|
| `(R-Header)` admits a `&vector` parameter: `indexed_vectors` tests `peel_link()` | `field_digest` 116.7 M → 33.5 M instructions per op (−71.3 %); timed with `ab.py`: gcc 3.90 → 1.28 ms (**−67 %**), clang 2.92 → 1.47 ms (**−50 %**); hash `4fba3baf` unchanged | `loft-suite` `rules/rewrites/R-Header/a-link-parameter-is-read-through-one-header.loft` |
| `loft_vector_sum_int`: gcc two pairs of two-lane vector accumulators, clang the plain loop unrolled four times, the bound test shifted once per block | `sum` timed with `ab.py`: gcc 3 989 → 2 265 ns (**−43 %**), clang 3 856 → 2 193 ns (**−43 %**) | `tests/c_emit.rs` `the_sum_kernel_sums_in_blocks_with_integer_rules`, the `R-BoundedNest` cells |
| `(R-RecPtr)`'s held-element clause reads the `!` discharge (`FnWriter::halts_on_null`) | `parts_fill` timed with `ab.py`: gcc 469 → 434 µs (**−7.4 %**), clang 745 → 668 µs (**−10.3 %**); the −20 % instruction price weighed the cache-hot store lookups at full cost | `loft-suite` `rules/rewrites/R-RecPtr/a-record-taken-by-index-with-bang-is-addressed-off-its-base.loft` |
| `(R-RecPtr)` binds the put-ref `(R-ValueRecord)` writes after a null `Set` (`hoist::view_bind`) | `slope_path_with_undo` timed with `ab.py`: gcc 87.4 → 80.6 µs (**−7.8 %**), clang 67.0 → 56.7 µs (**−15.4 %**); the `(R-CompleteWrite)` field arm (−1.6 %) not built | `loft-suite` `rules/rewrites/R-RecPtr/a-value-record-copied-into-an-element-is-written-through-one-address.loft` |
| `(R-TextBorrow)`'s versioned clause on the C: `opt::text_borrow::versioned_text_walks` (the rustc writer's decision, restored) feeds the tested clause's per-bind store test | `parse` timed with `ab.py` against the same build with the clause off (`LOFT_NO_C_TESTED_BORROW=1`): gcc 7.60 → 6.86 ms (**−9.7 %**), clang 7.61 → 7.35 ms (**−3.5 %**); hashes equal, also under `LOFT_POISON=1` | `tests/versioned_text_walk.rs` (the cells under `LOFT_HOIST_VERIFY` and `LOFT_POISON`, and the trace pin restored) |
| `(R-SliceBorrow)` on the C (a slice of a variable that is a view, with plain bounds), and its walk clause (`slice_roots`: a slice rooted at a borrowing walk, every mention in the walk's body) | `parse` timed with `ab.py` against `LOFT_NO_SLICE_BORROW=1`: gcc 7.53 → 7.09 ms (**−5.8 %**), clang 8.06 → 7.38 ms (**−8.4 %**); `classify`'s `body`, `cluster`, `lname`, `lval`, `rest` view `arg` | `loft-suite` `R-SliceBorrow/a-slice-of-a-walked-word-borrows-for-its-iteration.loft` and the three older cells |
| `(R-CompleteWrite)`'s field arm: a nullable value record copied into a field (`vr_field_copy_covers`; the absent copy listed fresh) | `slope_path_with_undo` timed with `ab.py`: gcc 82.6 → 80.8 µs (−2.2 %, within noise), clang 59.2 → 54.1 µs (**−8.6 %**); `UndoEntry`'s 88-byte prefill gone | `loft-suite` `R-CompleteWrite/a-nullable-value-record-copied-into-a-field-completes-the-literal.loft` |
| The four silent refusals name their test: `indexed_vectors`' candidate filter (`R-Header`), `held_element_miss` beside `held_element_bind` (`R-RecPtr/held`), `root_frame` (`R-DecodeView`), and `record_view_ptr`'s null bind, counted when the view has a scalar field use after it (`R-RecPtr`) | no emission change: the C of all 23 in-repo benches byte-identical, census off and on.  Decline census over the 61 programs: `R-RecPtr/held` 209 admitted, 53 refused (39 "the element's vector is not held for the loop", 13 "the index is neither a variable nor a counter", 1 "the element read stands in a bind the clause has no shape for"); `R-RecPtr` 215 "the view is bound null before its field uses", nearly all `__ref_p2` buffers a mint fills later; `R-DecodeView` 1 "the decoded bytes are not a parameter" (`cbor`); `R-Header`'s filter 0.  Each line fires on a probe or under a planted reversion (`&vector` read through `.base()`; `bind_record_ptr` without its put-ref filter, which counts bench 17's `map_set_hex`) | `tests/decline_reasons.rs` (the held and decode-view reasons) |
| `loft_push_slow` (`src/c/loft_text.h`) no longer `LOFT_COLD`: the first push into an empty text lands there, so a text built per call (`loft_pad_rendered`'s scratch copy of each padded number) took it every time, compiled for size with `rep movsb` copies — the cause of the portal's `time/format_iso` 1.08× → 1.89× | `format_iso` cship gcc 1.83× → **1.10×** (installed main 1.06×), clang **1.08×**; the same run's text rows back: `server/header` 1.37 → 1.02, `format_specs` 0.71 → 0.50, `form_write` 0.56 → 0.45, `par_text` 1.44 → 1.26, `anim_of` 1.79 → 1.51 | `tests/c_emit.rs` `the_text_append_slow_path_is_not_compiled_cold` |

## Order

Every item is built.

## Explained on inspection

- `18_consumer_crawler/binary_read` 2.18× → 2.40×: load.  It reads 1.78× on a quiet box.
- `04_collatz/collatz` 1.32× → 1.50×: code layout.  The emitted C of `collatz_len` and
  `longest` is identical to the installed main's, and so are the arithmetic helpers; gcc
  allocates one more `mov` in the loop and places its even branch about 3.8 KB away.
  +3.4 % instructions and +8.5 % cycles with equal branch misses (27.8 → 30.4 ms per op).
  Not changed: a layout fix is made only when its gain is easy and consistent.
- `(R-PureReuse)` fires in no bench program: the body lost its one shape.  The baseline's
  admission was `pluginabi`'s `check_request` at `66fabda16`, which decoded its frame twice;
  pluginabi 0.1.11 decodes once.  This build still fires it on that source
  (`git archive 66fabda16 pluginabi`, `LOFT_REWRITE_CENSUS`: `n_check_request`, 1).
- The rewrite census's 38 programs "not judged" (their checkouts moved): judged against the
  baseline's own compiler (`9b4bfd893d`, a detached worktree) on the same checkouts.  That
  found one regression of this walk, fixed: `(R-SliceBorrow)`'s `slice_roots` gave a local
  bound to literals alone no root, so it met the store condition and was copied
  (`hex_field` −6 text borrows, `drawing` −1; `tests/literal_text_borrow.rs`).  The rest is
  `arguments`' `R-CSplit`/`R-CTable`/`R-RefParam`, all in `t_4Args_classify`, whose C halved
  under the new borrows and is no longer split.  Blessed at `66774c916d`.
- `lower::plan::plan_program` had no caller: removed, the retired rustc writer's plan.
- `cbor/decode`'s ship lane slower than its checked lane: not reproduced, c 2.72× and cship
  2.70× alone.  The portal's `loft-libs-core` checkout still has the bench as it was before
  loft-libs-core#68 (merged); it moves with the next `checkout_libs.sh`, and the census rows of
  its programs with it.
- The no-default-features clippy leg (`make ship`) failed on 57 items only a feature reaches:
  each now carries its users' `cfg`, and CI runs that clippy leg instead of `cargo check`.
- `find_problems.sh --changed` at its cap: with nothing uncommitted it fell back to the
  curated set (6363 tests), meant for a diff that reaches every binary.  An empty diff now
  runs nothing and names `--changed origin/main`.  The curated run's 4313 finished tests
  found three reds of this walk, fixed: the `refusals/` scripts' encodings and Windows smoke
  rows, and `decline_reasons`' subject.

## Regressions to inspect after the walk

Found on the way and held back so the walk keeps its order.  Each line says where it was seen
and the command that re-reads it; an item leaves this list when it is explained or fixed.

| item | seen | re-read with |
|---|---|---|
| two attic cells fail on `main` too: `attic/scripts/a-variant-compared-in-a-condition-keeps-its-body.loft` and `attic/scripts/the-lexer-decodes-an-escape-once.loft`, both backends — they `use parser;` / `use lexer;`, loft's own `lib/`, which the runner cannot see: it runs every cell from the suite's root (`cwd=ROOT`), where the seeding corpus ran from loft's; awaiting the owner's choice of mechanism, on this branch's builds and on the installed `main` | the suite with `--attic` against `12ab98c174` | `../loft-suite/loft-suite run --attic --loft <loft> <cell>` |
