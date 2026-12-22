# @PLN251 R2 — the reads of another body's row, mapped

R2 counts every read of a body-filled column that does not come through `row_of`.  This is
the map it starts from: a first reading of the source at a1d665fa45 (2026-12-18), each row
read at its writer and at one reader; the counts are to be re-measured by the trace R2
builds, not trusted from here.

## The body-filled columns

Facts a caller asks of a callee are mostly not stored: parameter writes, the return's
ownership class and `placed_facts::FACTS` are each computed, on demand, from the callee's
`code` and `variables`.  So the columns R2 guards are few:

| column | written by the body walk at | note |
|---|---|---|
| `Definition.code`, `.variables` | `finish_body` (expressions.rs), `parse_function` (definitions.rs) | `Null` until the walk ends; every computed fact reads these |
| `returned`: its deps, its `?`, its buffer dep | `block_result`, `text_return`, `ref_return`, `set_delivered_*_return` (control.rs) | the header sets the shape; the body rewrites the rest |
| `returned_ref_param`, `returned_ref_ool` | `finalize_place_return_body` (control.rs) | `u16::MAX` until then; most readers fall back to 0 |
| hidden attributes (`__work_*`, `__retbuf` of a ref return) | `text_return`, `ref_return` (control.rs) | a `__retbuf` the signature implies is a header fact (`parse_function`) |
| a lambda's `mutated_captures`, `closure_record`; `scalars_to_box` | vectors.rs, closures.rs | the lambda's walk ends inside its parent's; `scalars_to_box` writes the PARENT |
| `Data.compound_place_params` | compound_place.rs | written on pass 1 on purpose |

## The readers, by fact

| fact | entry point(s) | guarded today |
|---|---|---|
| parameter writes | `callee_param_writes` (closures.rs) via `find_written_vars` (mod.rs) and its callers; `writes_node` (length_locals.rs); `MemberWalk::writes` (passes.rs) | `calls.rs` and `places.rs` by `row_of`; `MemberWalk` by `pass2_bodies`; the rest only by `is_native_callee` |
| parameter reassigns / rebinds / whole writes | `callee_param_reassigns`, `callee_param_rebinds_owned` (mod.rs), `callee_param_whole_writes` (closures.rs) | none |
| the return's deps | `call_dependencies` (call_args.rs) on every call; `classify_text_call`, `ref_return`, `forwarded_call_views` (control.rs); walk_follow.rs, read_values.rs, members.rs, place_values.rs, monomorph.rs, generics.rs, use_analysis.rs | `call_args.rs`'s empty-dep fallback and `tret_bind_ok` by `row_of`; the rest none |
| `returned_ref_param` / `_ool` | `call_nr` (calls.rs), `is_amp_place` (places.rs), `collection_bind_source` (expressions.rs), definitions.rs, generics.rs, dispatch.rs, place_values.rs | none |
| the return's ownership | `Ownership::return_ownership` (use_analysis.rs) from closures.rs, control.rs, expressions.rs, operators.rs | none |
| `FACTS` while walking | `callee_forwards_foreign_store` (control.rs), `sub_rule_is_pure` (match_fields.rs), `buffer_exits` (expressions.rs) | `placed_fact` first, then the body; none |

## The instrument

The entry points take `&Data`, not `&Parser`, so the rule moved to `Data` (`src/rows.rs`:
`Data::row`, the walked set and `unit_first_def`), and `Parser::row_of` asks it.  While a body's
walk is open (`parse_code`; the selfhost's `parse_function`), `Rows::reading` names its reader,
and each entry point above calls `Data::trace_row_read`.  Under `LOFT_TRACE_ROWS=1` a read of a
body that is not final is collected, and the outermost walk prints its set sorted when it
closes, so the report does not depend on when an analysis asks or how often; the selfhost
prints the same lines (`lil_diff --channels LOFT_TRACE_ROWS` agrees on the probes).

`scripts/row_reads.py` counts the lines over tests/scripts and tests/docs into the ratchet
`index/row_reads.tsv`.  First count: 1109 reads in 48 of 646 programs — `call_dependencies`
1073, `return_ownership` 36; none in the corpus at `callee_param_writes` (the probe
`index_trust` has one).  860 of them are five programs that `use`
the parser library, whose bodies call functions declared below them.

A declaration that never gets a loft body (an operator, a `#rust` function) has no row to fill,
so it is final (`Data::is_native_callee`).  That changed no program: introspect_diff IDENTICAL
3283/3283.

Not yet traced: the readers of `returned` deps outside `call_dependencies`, and of
`returned_ref_param` outside `call_nr` (the table above).  Each is hooked as it is moved, and
the count may rise when one is hooked: the ratchet is rewritten in that commit.
