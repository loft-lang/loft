# @PLN91 — `map` and `filter` as generators (prepared subject)

**The family:** every program that calls `map` or `filter`.  The port's front end still builds
each one eagerly, as a `Vector comprehension` block over `_map_vec_N` / `_map_elm_N` /
`_map_result_N`, so its image differs from Rust's for the call and for everything that walks
its result.  Two ports that are already written wait on it: the part of
`selfhost/src/ir_gen_inline.loft` that `settle` runs (`rewrite_program_early`) and
`selfhost/src/ir_cursor_plain.loft` find nothing to rewrite until the front end hands them a
chain.

**The rules:** `@FR-I-Map`, `@FR-I-Filter` and decision `@C212` — one evaluation for a chain,
whatever it is over; a combinator never changes its source.

## Rust's form, measured on d9b5797b4

- **Over a cursor** (`nums(7).map(dbl)`, `(v as iterator<integer>).map(dbl)`): a plain call of
  the standard library's generic generator, instantiated for the item and the answer:
  `___gen_1 = i_15integer#integer_t_8iterator_map(n_nums(7), <dbl>)`, then the cursor loop
  (`OpCoroutineNext`, `OpCoroutineExhausted`).  No vector.
- **Over a vector or a keyed collection** (`v.map(dbl)`): the same call over the source's
  cursor (`Parser::stage_cursor`: `cursor_cast`, then `call`), collected by the comprehension
  a program writes, `[for x in <cursor> { x }]` (`Parser::collect_stage`).
- **Walked at once** — by the next stage, a `for`, a comprehension or `reduce` — the walker
  takes the cursor and the vector is never built (`collected_chain`, read by
  `collected_cursor`, `walk_chain_cursor` and `reduce` in `control.rs`).
- **Refused:** a callback named at the call that writes through its record or collection
  parameter (`report_chain_callback_writes`, read after every body is parsed), and `x#index`,
  `x#last`, `x#remove` in a `for` directly over a chain.

The image the gate compares is taken after the passes of `after_pass2`, so a chain over a
vector that one loop walks is already the counted loop over that vector there
(`@FR-R-GenInline`'s vector clause): the port's `settle` runs the same pass.

## The port's form today, measured with the gate on twelve one-line programs

| program | Rust answers | gate |
|---|---|---|
| `for y in v { s += y; }` | 6 | agree |
| `for y in nums(7).map(dbl)` | 42 | differ: the eager block over the generator |
| `for y in (v as iterator<integer>).map(dbl)` | 12 | differ: one vector too many |
| `w = [for y in nums(7).map(dbl) { y }]; len(w)` | 6 | differ: one vector too many |
| `for y in v.map(dbl)` | 12 | differ |
| `w = v.map(dbl); len(w)` | 3 | differ |
| `for y in v.filter(odd)` | 4 | differ |
| `for y in v.filter(odd).map(dbl)` | 8 | differ |
| `for y in v.map(\|x\| { x * 2 })` | 12 | differ |
| `v.map(dbl).reduce(0, add)` | 12 | differ |
| `for y in nums(7).map(\|x\| { x * 2 })` | 42 | refused |
| `for y in nums(7).filter(\|x\| { x % 3 == k })` | 5 | refused |

`v` is `[1, 2, 3]`, `nums(n)` yields `1..n`, `dbl` doubles, `odd` tests `x % 2 == 1`.  The two
refusals are "a short lambda (`|…|`) with no `fn(…)` its position expects" and "a generic call
whose argument types bind no type": the callback of a generic generator has no hint yet.

## What to code, in this order

1. **Over a cursor.**  Drop the eager form for a source that is an iterator
   (`el_ex_member.loft` ~2049, `el_ex_loop.loft` ~3800) and let the call reach the generic
   `iterator<T>.map` / `.filter` as any method call does.  Carry the two refusals above
   first: the callback's parameter is the cursor's item (`lambda_hint` in Rust).
2. **Over a collection.**  Replace the special cases (`el_ex_member.loft` ~1512, ~2160,
   ~2175; `el_ex_builtin.loft` ~54; the builders in `el_ex_loop.loft` ~3300–3700) with the
   stage cursor — the cursor cast `el_ex_cast.loft` already builds, then the call of step 1 —
   collected by the comprehension builder over that cursor.
3. **The takeover.**  Keep the stage's cursor beside the vector it builds and hand it to the
   next stage, a `for`, a comprehension and `reduce` when they are given exactly that value.
4. **The refusals** of the last bullet above.

## Checking it

```
python3 selfhost/front/elab_gate.py --loft target/debug/loft --diff <probe.loft …>
python3 selfhost/bench/passes_survey.py --loft target/debug/loft <probe.loft …>
```

The second already agrees for a chain over a generator, captured callbacks included (27 of
27 definitions on three programs), and differs when the port's rule is switched off
(`LOFT_PASSES_BIN` pointed at a wrapper that sets `LOFT_NO_GEN_INLINE=1`): the port of the
pass that runs after the scope pass is executed, not only type-checked.  The first is what
will show the same for `rewrite_program_early` and `ir_cursor_plain`.  The guards to pass
then are the programs of `tests/coroutine_vector.rs`, `tests/coroutine_view.rs` and
`tests/coroutine_capture.rs`.

The front-end tool takes over thirty minutes to build with a development `loft`, past the
gate's own bound for it; `BUILD_SECONDS` in `elab_gate.py` is that bound.
