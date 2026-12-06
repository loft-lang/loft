# C18 step 5c — a recursive `τ?` slot is a link word (handoff)

Branch `tuxedo-performance` (worktree `~/.cache/perf-rel/rw`), pushed with
`git push origin HEAD:tuxedo-performance`.  Never commit on `main`, open no PR: the merger takes
this onto `tuxedo-work` once settled — tell the session named `merger`.

## Built

The place of every `τ?` of a struct on a size cycle is a **link word**: four bytes naming `τ`'s
record, `0` when absent — the field (`t.left`, a holder's `h.u`) and a `vector<τ?>` element
alike.  The `__nullable<τ>` wrapper record of step 5b and its switch `LOFT_NO_LINKED_TAG` are
gone.

| commit | what |
|---|---|
| b9c834b161 | @C182 states guarantees only |
| 0661d99459 | a writable `-> &τ?` of a recursive struct hands back the slot, by name and through a function value (`link_slot_kt`, `link_slot_call`, `step_from_link_slot`) |
| 46a2649a3d | the `vector<τ?>` element: `Data::element_is_link_word` is the one predicate; the element registers as `child_rec<τ>` (`Data::link_word_row`), so every store walker takes the `ChildRec` arm, which reads 0 as absent; each such struct is linked (`Stores::link_record`), so a `vector<τ>` is an `array<τ>` and every `is_linked` site sizes the slot at four bytes; the element reads as an out-of-line field does (`OpRefFromChildRec(OpGetField(OpGetVector(v, 4, i), 0, kt))`) and is written through `out_of_line_set`; appends push an absent slot (`Parser::link_word_push`) |
| c914b28fbc | the link word is the default; the wrapper path is deleted (1226 lines) |

The array-of-links layout the earlier handoff recommended was tried first: every `Parts::Array`
walker reads a 0 entry as the end of the list (`format.rs::write_list` stopped at the first
`null`).  A vector of `child_rec<τ>` slots has the same bytes and the walkers already admit 0.

## Measured

- Place matrix (`LOFT=<binary> python3 probes/p2-recursive/place-matrix/place_matrix.py run [--native]`):
  270/270 on both backends.
- The six recursive suite cells (`L-Null-Which/2609-…`, the two recursive `B-RefType-Return`
  cells, `B-OutOfLine/a-view-into-an-inline-nullable-field-across-its-write`,
  `B-Ref-Uniform/a-link-to-a-nullable-slot-fills-and-empties-it`,
  `H-LongRef/a-linked-type-held-inline-moves-out-with-its-holder`): pass on both backends.
- `21_tree`, ship lane, `bench/portal/ab.py` against the wrapper build (7 rounds, hashes equal):
  `tree_insert` 0.943, `tree_query` 0.861, `tree_delete` 0.833, `list_ops` 0.607,
  `build_rec` 0.891.  Recorded in `bench/portal/results/laptop.tsv`.

## Left

1. **The slot-cell operators' tag-row operands.**  `OpGetSlotRef`, `OpSetSlotRef`,
   `OpMoveSlotRef` and `OpDemoteRec` still take `wkt`/`pp`, always `Data::NO_SLOT_TAG_ROWS` now.
   Removing them changes `default/01_code.loft`, `src/fill.rs` (`make fill`), the target surface
   (`make surface-gen`), the C runtime (`loft_slot_*`, `loft_demote_rec`) and the self-host
   port's mirror (`selfhost/src/cgen_ref.loft`) — coordinate with the port.
2. **Runtime arms for a tagged child** that no layout produces any more: `database/format.rs`
   (≈2317), `c/show.rs` (≈298), `c/loft_rt.h` (≈7097), `c/loft_parse.h` (≈1179), and the IR
   recognisers of the wrapper's payload read in `use_analysis.rs` (≈3128, 8377, 8500) and
   `copy_view.rs` (≈581, 603, 887, 909).
3. **The suite cell's receipt.**
   `loft-suite/rules/binding/B-RefType-Return/a-writable-place-return-of-a-recursive-record-fills-and-empties-its-slot.loft`
   names `LOFT_NO_LINKED_TAG=1` in its `@falsified-at` line; the switch is gone, so the receipt
   wants re-taking against a build that breaks the link-word write (a loft-suite change).

## Traps met

- `Type::base()` peels `Optional`: test `is_optional()` on the type itself first.
- Pass 1 has no layout: `out_of_line_kt` answers `u16::MAX` there.
- A pass trace or IR dump needs `LOFT_NO_CACHE=1`.
- A second spelling of the vector row: `format_vector_row` derived it apart from
  `vector_element_type`; both now ask `Data::link_word_row`.
