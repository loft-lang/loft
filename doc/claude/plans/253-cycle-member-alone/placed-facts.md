# What loft in loft reads of a function placed from its header

Step 5a of [@PLN253](README.md).  A file built on its own has the bodies of its own functions; it
knows any other function from the lines of its file's header.  Rust writes every line below and
reads each at the site named; loft in loft is brought to the same.  A line is done when it is
written AND read there.

`own::placed_fact(b, d, name)` answers a `@fact` line from the bundle, so any pass can ask:
null for a function that is not placed, `ABSENT` where the header is silent, else the answer.  The
elaborator asks with `parsed` set, for the body as it was before the scope pass.

## Checks

| Check | What it holds |
|---|---|
| [`placed_callees.py`](probes/lil/placed_callees.py) | nine programs whose answer hangs on one of these lines, the library placed: the answer, or the refusal, the rules give |
| [`placed_answers.py`](probes/lil/placed_answers.py) | a program frees every record a placed function answers it |
| [`header_lines.py`](probes/lil/header_lines.py) | no header line differs from Rust's but `@build` |

## `@fact` lines

| Fact | Read in Rust by | Loft in loft | Program |
|---|---|---|---|
| `sub_rule_pure` | `scopes/par_safety.rs` | written and read | |
| `appends_only` | `scopes/link_reaim.rs` | written and read | `scopes_link_reaim` |
| `buffer_complete` | `complete_writes.rs` | written and read | |
| `writes_buffer`, `keeps_offered` | `place_result.rs` | written and read | |
| `vector_writes` | `scopes/args.rs` | written and read | |
| `late_text`: the text buffer a function got after the second pass, and in which round | `Data::withhold_late_text` | written and read | |
| `fills_buffer`, `returns_non_sentinel`, `c_refuses` | `opt/`, `c/emit_per_file` | written and read | |
| `disturbs`, `removes` | `scopes/disturbance.rs` | open: `opt_vr_disturb::params_map` skips a function without a body | `scopes_disturbance` |
| `walk_effects` | `parser/walk_position.rs` | open: `el_walk_position::build_vector_effect_maps` | `parser_walk_position` |
| `keeps_closure` | `parser/closure_flow.rs` | open: `el_closure_flow::check_closure_keeps` | `parser_closure_flow` |
| `compound` | `parser/compound_place.rs` | open: `refuse_variant_for_compound_param` | `parser_compound_place` |
| `frame_records` | `capture_takeover.rs` | open: `captured_params`, `factory_captures` | `capture_takeover` |
| `return_places`, `return_class` | `use_analysis.rs` | open: `opt_vr_disturb::walk_return_places`, the pinned class | |
| `swaps`, `whole_ref` | `scopes/nested_ref_args.rs` | open: `scope_nested_refs::whole_written_ref_params` | |
| `reassigns_ref` | `scopes/view_walk.rs` | open: `scope_view_walk` | |
| `dead_at` | `scopes/reshape_refusals.rs` | open: `callee_param_dead` | |
| `stored_pairs` | `scopes/stored_refs.rs` | open: no summary of linked parameter pairs at all | |
| `par_write` | `scopes/par_writes.rs` | open: `worker_calls_parent_write_deep`, `walk_deep_parent_write` | |
| `buffer_exits` | `parser/expressions.rs` | open: `el_buffer_exits::callee_buffer_exits` | |
| `host_answers` | `host_store.rs` | open | |
| `forwards_foreign` | `parser/return_copy.rs` | open: `forwards_foreign_store` | |
| `rebind_safe` | `rebind_place.rs` | open: loft in loft has no such walk | |
| `tuple_reads` | `c/mod.rs` | open: a tuple handed by pointer | |

## Other lines

| Line | Loft in loft |
|---|---|
| `@returns`, `@never_mints`, `@buffer`, `@params` | written and read |
| `@writes` | written; `opt_length::writes_node` takes a placed function for a native that writes nothing (`parser_length_locals`) |
| a generator placed from its header | open: `scope_handles::is_generator` asks for a body (`scopes_handles`) |
| `@mentions @value @holders @declared @closure_params @shared @vector @keyed` | open |
| `@components` | written as a fixed 0 |
| the optimiser's `loft_defined` questions (`opt_vr_disturb`, `opt_append_twin`, `opt_range`) | open, each after the facts it reads |
