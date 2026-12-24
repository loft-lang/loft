# Handoff: a callee placed from a header is trusted too far

For the agent that builds the port on a local checkout. One piece of work, nine programs that
show it. Part of [@PLN246](README.md); the per-file build itself is @PLN249.

## What is wrong

Under the per-file build a library file is its own unit, and the main file is compiled with
the library's functions **placed from the header**: the signature and a few recorded facts,
no body. The Rust passes ask the header for what they would have read from the body. The
port's passes mostly do not: they take only the `ir::Bundle`, so a placed function looks like
a native with no body, and each pass falls back to what it assumes of a native — it only
appends, it writes no parameter, it keeps no closure, its return is owned.

The header the port writes carries `@bodied`, `@writes`, `@calls`, `@guard_free` and two
facts, `returns_non_sentinel` and `c_refuses` (`scope_placed_facts::facts_of_fn`, written by
`selfhost/src/header_write.loft`). `scope_placed_facts.loft` registers more fact names than
that, which nothing computes or reads, and the header reader (`selfhost/src/el_headers.loft`)
skips `@returns`, `@params` and `@buffer` as unknown directives.

So the fix has one shape for every row below: **compute the fact where the body is in hand,
write it to the header, and read it at the site that today reads an absent body.** The Rust
site of each row names the fact and shows the conservative answer to give when the header
does not carry it.

## The nine programs

Each directory under [probes/per-file/](probes/per-file/) holds `main.loft` and its library.
"Whole" is the port building the program in one piece, which agrees with Rust in every row;
"placed" is main compiled against the library's header.

| Probe | Rust site | Whole | Placed | The port code that trusts the absent body |
|---|---|---|---|---|
| `parser_closure_flow` | `src/parser/closure_flow.rs`, fact `keeps_closure` | refused: a capturing closure cannot be passed to `keep` as `f` | compiles; panics `v[0] is null` | `check_closure_keeps` walks the empty body and finds no kept parameter |
| `parser_compound_place` | `src/parser/compound_place.rs`, fact `compound` | refused: expected `VpShape`, got `VpBox` | compiles; prints `3 7 21` | `refuse_variant_for_compound_param` reads `e.compound_params`, filled only from bodies it parses |
| `scopes_link_reaim` | `src/scopes/link_reaim.rs` | refused: `rm` would remove from `v` | compiles; prints `[2,30,4]` | `callee_appends_only` (`scope_link_reaim.loft`) answers true for any callee without a body |
| `capture_takeover` | `src/capture_takeover.rs`, fact `frame_records` | `107` | `null` | `captured_params`, `factory_captures` (`scope_capture_takeover.loft`) answer nothing for a placed factory |
| `parser_length_locals` | `src/parser/length_locals.rs`, the header's `@writes` | `-1967 -1989` | `843 -1989` | `opt_length::writes_node` reads a placed function as a native that writes no parameter |
| `scopes_disturbance` | `src/scopes/disturbance.rs`, facts `disturbs`, `removes` | `3 3 30 2` | `3 3 40 2` | `opt_vr_disturb::params_map` skips every function without a body |
| `parser_walk_position` | `src/parser/walk_position.rs`, fact `walk_effects` | `126 [5]` | `75 [4,5]` | `build_vector_effect_maps` (`el_walk_position.loft`) skips every body-less function |
| `scopes_handles` | `src/scopes/handles.rs` | `100 3 4 \| 965 9000` | `100 9000 9001 \| 25915 9002` | `is_generator` (`scope_handles.loft`) asks for a body, so no `loft_gen_retain` before the call |
| `use_analysis` | `src/use_analysis.rs`, `@returns` and the return places | `3 3 60 30` | `a store was freed twice: store #2` | `own::return_ownership` and `binds::never_mints` answer from the signature alone |

The first three accept a program the rules refuse. The next five print a wrong value with
nothing said. The last crashes. `parser_length_locals` already has its fact in the header:
only the read is missing.

## Running them

The probes were run with [probes/per-file/build.py](probes/per-file/build.py), which stands
in for the per-file driver: it writes the library's header, compiles main against it, takes
the library's unit from a split whole-program build and links the two by hand.

```bash
LOFT_PORT_CLI=<the port's loft> python3 probes/per-file/build.py probes/per-file/capture_takeover main.loft libc0.loft
```

It prints a `WHOLE` line and a `PLACED` line. `build2.py` is the same with two additions the
hand link needed: it defines the type constants the placed shared unit leaves undefined, and
with `HMAIN=hmain.loft` it writes the headers from a main the whole build accepts (the two
probes that hold an `hmain.loft`). `scopes_link_reaim` writes its headers from `main_ok.loft`
and compiles `main_real.loft`.

**Run each through the real driver first.** What stands above was measured on tools built
from an older commit than this tree, with the library unit linked by hand, and the harness
was not run again after its paths were made portable. The caller's side is the real compile
against the header, so a row that reproduces through `lil_per_file.loft` is confirmed; one
that does not is a fault of the stand-in, and its register line says so.

## What done looks like

- Each of the nine answers as the whole build does when built through the per-file driver.
- Each becomes a guard that fails on the tree before the fix. The Rust twin of
  `parser_walk_position` is `a_placed_callee_answers_what_it_moves_under_a_walk` in
  `tests/per_file_build.rs`; the others want the same form.
- The register line of each Rust file (`selfhost/citations/<rust path>.tsv`, citation
  `@PLN249`) is deleted, the port site cites `@PLN249` in a comment, and `owed.pin` is lowered
  with `python3 scripts/port_citations.py pin`.

## Beside the nine

[owed-per-file-probes.tsv](owed-per-file-probes.tsv) holds every output; the reading behind
all 27 lines of `@PLN249` is in [owed-per-file.tsv](owed-per-file.tsv).

- **The header loses `#package`.** With a `#package` library the placed compile refuses a call
  to a non-`pub` function that the whole build accepts (`value_record`). This kept the
  value-record calling convention from being probed at all.
- **Two rows change the caller's code and not the answer.** `opt_facts`: a field's header is
  hoisted out of a loop across the library call. `scopes_text_replace`: the library sets a
  text in place when only its own callers are in view.
- **Two rows showed no difference**: a `&` parameter the callee reassigns (`scopes_view_walk`)
  and a placed `#pure` function (`shared_call`).
- **Six more lines are owed from reading alone**: the lost refusals for a placed callee that
  swaps or wholly writes a `&` parameter, one that is impure under a cursor `match`, and one a
  `par` worker calls that writes the parent; a valid call refused for want of `dead_at`; the
  missing summary of linked parameter pairs; and the late row of a placed group member.
