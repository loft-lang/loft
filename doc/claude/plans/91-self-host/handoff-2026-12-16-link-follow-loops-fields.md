# Handoff 2026-12-16 — a link follows a field, a text element, and every move in a loop (for the lil agent)

Three Rust commits on `tuxedo-loft2` that the port does not mirror yet: `48115cefc6`,
`0ff707c61a` and `0f1da95cd4`.  They are left to the lil agent because `tuxedo-pln204-next`
changes `selfhost/src/scope_link_reaim.loft` and `scope_view_walk.loft`, where the port's link
follow lives.

The change (`@FR-B-Ref-Reshape`, `@FR-B-Disturb`, @PLN236 C13 steps 1 and 5, C14; switch
`LOFT_NO_LINK_REAIM`; the rule text is `binding.md` (B-Disturb), the removal sentence):

1. **Which links are followed** (`link_reaim::followable_link`).  A `&` link to a record
   (`is_amp_link`) as before, and now also a `&` link to a vector field (`is_amp_container_link`)
   and a `&text` link (`is_store_text_link`).  Read at the bind recording (`after_statement`),
   at the candidates of `rewrite_program`, and at the loop-edge filter of the view walk.
   `LinkPlace.fields` keeps each field step as `(base, Option<pos>)`; a two-argument
   `OpGetField(base, pos)`, which binds a text field, is accepted only as the outermost step.
2. **What a move keeps** (`link_reaim::follows_move` → `Option<Keep>`, `Keep::{None, Named,
   Holder}`).  A record link keeps the record it names (`Named`).  A vector or text link with
   one field step keeps a copy of the whole element, of the container's element type, and
   reads the field from it (`Holder`).  A vector or text link with no field step (a text
   element) has no copy (`None`).  An insert keeps nothing.  A removal is followed when the
   kept record owns no droppable; otherwise only where `first` holds and the removal's position
   and the link's are both `Value::Int`, the first `>= 0`, and different (`Keep::None`).
   `first` is: the bind is not already moved, and the removal sits in the bind's own block.
3. **One state per bind** (`LinkState`, `KeptLink`, `link_states`).  For each (link, bind)
   the follow writes `ix = k` beside the bind; with a keep, `gone = false` and a keep local.  A
   removal is
   `if !gone { if rm == ix { free keep; new record; copy source; gone = true } }`,
   then `removed = remove(…)`, then `if removed { if !gone { if rm < ix { ix -= 1 } } }`,
   then the rebind.  An insert is
   `if n0 < len { if !gone { if at <= ix { ix += 1 } } }`, then the rebind.  The rebind is
   `link = if gone { kept } else { element(ix) }`; for a text link it is an `if` whose arms are
   bare `Set`s of a call, so `link_set_repoints` reads it as a re-point and not as a write.
4. **Several moves and loops** (`Reaim::moved`, `Reaim::reach`, `under_bind`,
   `followable_bind`, `follow_removal`).  A followed bind moves from `binds` to `moved`, so the
   next move (in a row, or the loop's next turn) finds it again; a new bind of the link, a write
   of it, `start_pass`, `leave_loop` and `merge_arms` take it out.  `reach` maps each
   statement's block to the block above, through a `Block` or a `Loop` alike, with `If` and
   `Span` passed through; `under_bind` walks it up to the bind's block.
5. **The view walk** (`view_walk.rs`).  `followable_move_links(stmt, named, container, takes)`
   takes its candidates from `binds` and `moved`, keeps those under the bind, and passes
   `first`; it returns `(link, Keep)`, and `follow_removal` takes the keep.  At a loop head,
   `disturb_loop_edge` now spares a link whose shake is `Grown` or `Reshaped` with no `via`,
   leaving it to the body's walk, which follows it at the statement or shakes it there.

The suite it owes, folded into programs that are already holdouts, so the count stays at the
ceiling and the rows keep their verdicts:

- `rules/binding/B-Ref-Reshape/a-link-follows-its-element-across-a-removal-or-an-insert-in-its-block.loft`,
  sections `a link to a vector or a text field, or to a text element`, `a link to an element
  with a hook` and `several moves, and moves in a loop` (its reason now reads `refused an
  insert into a vector member of a linked collection group`; `--write` refreshes it).
- `rules/binding/B-Ref-Reshape/an-element-handed-with-its-container-follows-it-across-the-callees-growth-or-removal.loft`,
  section `several moves, and moves in a loop, in the callee`.

The seven refusal cells recast with it pass both halves today, because the port refuses more
than the rule does; they keep passing once the port follows, since each still names a shape
the rule refuses.  The probes are `doc/claude/plans/236-feature-crossings/probes/p3-field-links/linkremove/l21`–`l55`.
