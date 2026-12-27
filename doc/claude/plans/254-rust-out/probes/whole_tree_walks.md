# Walks of a whole tree in `lil_middle`

`scope_fn::children` and `unspan` hand out copies of the nodes below, so a recursive walk copies each
node once for every level above it.  A walk that starts again at every statement or every local is
quadratic on top of that.  The cure is a walk by link (`&` or `const &`) that copies nothing, and one
walk of a function's body that answers for all its locals.

In the port 232 files hold 1026 recursive walks over `children`.  Files with most of them:
`scope_capture_adoption` 30, `scope_variants` 24, `el_ex_closure` 22, and 21 each in
`scope_view_walk`, `scope_phase`, `post_scope_dead_stores` and `scope_closure_keep`.

Where the time goes: 314 samples of `lil_middle` on `selfhost/tests/lower_test.loft`, with
`mentions_of`, `only_bind_find` and `leaves_as_value` walking by link.  Before that, 85 % of the
samples were copies of records under those three.

| Walk | Asked by | Samples |
|---|---|---|
| `binds_argument` | `walk_view_of_argument` | 24 |
| `def_in` | `drop_hook_nr`, `droppable_walk` | 22 |
| `value_call_params` | | 13 |
| `count_sets_of` | `rebound_view_locals` | 6 |
| `has_group_write_for` | | 6 |
| `arg_roots` | | 4 |
| `ro_walk`, `unspan_path` | | 4 |
| `reads_any` | `join_released_per_arm` | 4 |
| `collect_binds` | | 3 |

The rest is spread thinner than that.

What the three cured walks bought: `lil_middle` on `lower_test` went from not done after 560 s to
289 s.  Over 112 ordinary programs it takes the same time as before (230 s and 228 s in all; the
largest, 1614 lines, 25 s and 28 s), and every closed image is the same byte for byte.
