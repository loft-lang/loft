# What loft in loft reads of a function placed from its header

Step 5a of [@PLN253](README.md).  A file built on its own has the bodies of its own functions; it
knows any other function from the lines of its file's header.  Rust writes every line below and
reads each at the site named; loft in loft is brought to the same.  A line is done when it is
written AND read there.

`own::placed_fact(b, d, name)` answers a `@fact` line from the bundle, so any pass can ask:
null for a function that is not placed, `ABSENT` where the header is silent, else the answer.

A fact is about the final body.  Where the body as parsed answered otherwise, the header has a
second line, `@fact <i> <name>@p =<answer>` (`-` for no answer), and a pass before the scope pass
reads that one (`Bundle.scoped`, Rust's `Data::scoped`).  `return_class` has no such line.

## Checks

| Check | What it holds |
|---|---|
| [`placed_callees.py`](probes/lil/placed_callees.py) | nine programs whose answer hangs on one of these lines, the library placed: the answer, or the refusal, the rules give |
| [`placed_answers.py`](probes/lil/placed_answers.py) | a program frees every record a placed function answers it |
| [`per_file_tests.py`](probes/lil/per_file_tests.py) | Rust's own per-file tests (`tests/per_file_build.rs`), run over the self-hosted executable |
| [`header_lines.py`](probes/lil/header_lines.py) | no header line differs from Rust's but `@build`, `@api` and `@components`, each compiler's own |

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
| `disturbs`, `removes` | `scopes/disturbance.rs` | written and read | `scopes_disturbance` |
| `walk_effects` | `parser/walk_position.rs` | written and read; a field step names the struct it sits in (`g0=F8.Acc`), read from the variables of the function the place is in | `parser_walk_position` |
| `keeps_closure` | `parser/closure_flow.rs` | written and read | `parser_closure_flow` |
| `compound` | `parser/compound_place.rs` | written and read | `parser_compound_place` |
| `frame_records` | `capture_takeover.rs` | written and read | `capture_takeover` |
| `return_places` | `use_analysis.rs` | written and read | |
| `return_class` | `use_analysis.rs` | written and read, under `LOFT_PIN_RETURN_CLASS` as in Rust (step 4a) | |
| `swaps`, `whole_ref` | `scopes/nested_ref_args.rs` | written and read | |
| `reassigns_ref` | `scopes/view_walk.rs` | written and read | |
| `dead_at` | `scopes/reshape_refusals.rs` | written and read | |
| `stored_pairs` | `scopes/stored_refs.rs` | written and read | |
| `par_write` | `scopes/par_writes.rs` | written and read | |
| `buffer_exits` | `parser/expressions.rs` | written and read | |
| `host_answers` | `host_store.rs` | written and read | |
| `forwards_foreign` | `parser/return_copy.rs` | written and read | |
| `hands_on` | `scopes/call_writes.rs` | written and read |  |
| `runs_unseen` | `unseen_code.rs` | written and read | `unseen_code` |
| `rebind_safe` | `rebind_place.rs` | written and read | |
| `tuple_reads` | `c/mod.rs` | written and read | |
| none: which parameters a function hands to a `par` worker | `parser/closure_flow.rs` (`worker_params_here`) | open in both: a placed function's body is not here to read, so a record holding a closure that writes its capture passes. No program reaches it while the file holding such a closure is built together with the file that runs it; a member built alone (step 4) is where it would | |

## Other lines

| Line | Loft in loft |
|---|---|
| `@returns`, `@never_mints`, `@buffer`, `@params`, `@writes`, `@calls` | written and read |
| `@mentions @value @declared @closure_params @shared @vector @keyed` | written and read |
| `@holders` | written; a declaration says itself that it is a type variable, so nothing reads the line |
| `@swept` | open, step 3f |
| `@components` | a fixed 0: loft in loft binds no native component (`[native] component`), so no header of it can be out of date for one; it is written with that support |
| the optimiser's `loft_defined` questions (`opt_vr_disturb`, `opt_append_twin`, `opt_range`) | settled: each asks as Rust's does; what `out_of_sight` answers is step 5k |

## Open

Differences between the two halves' headers over the language suite's programs, each placed as a
library (`probes/lil/header_lines.py`).  The two switches of step 4 change none of them.

- `@swept`: step 3f.  Most programs that differ do so in this line alone.
- The program file's own header: Rust writes one where a function of that file can be called from
  another, loft in loft never does.  No build places a program from it, so it stays a known
  difference.

The rest are differences in the code the two halves make, which the header repeats; each is cured
in the elaborator, not in the header's writer:

- A literal vector of records: Rust answers it from a constant (`OpConstRef`), loft in loft builds
  it, so the function's return class and the type keys of its file differ (`(R-Const)`).
- `@fact par_write`: a refusal through a generic's instance is worded by its instance, and one
  through a hook is written in loft in loft alone.
- `@returns` and `@never_mints` of an enum's dispatcher: a borrow of parameter 0 in Rust, of no
  parameter in loft in loft.
- `@buffer`, `@never_mints` and `@returns` of a function that answers a nullable field or joins two:
  Rust writes the answer as a view, loft in loft into a buffer.
- A parameter of a function type that answers a nullable borrow (`fn(H) -> &I?`): loft in loft
  drops which parameter the answer borrows.
- `@bodied` and every line after it, one place apart: a function one half makes and the other does
  not (the `__par_` and `__vb_` workers of a `par` loop, a lambda in a generic, a second lambda of
  one capture).
- `@vector` and `@keyed`: a type of another file is named by another number.
- `@calls`: the order of the callees where one is called in an argument, and a release
  (`OpDropAll`) one half calls and the other does not.
