# Handoff 2026-12-16 — a walk follows a removal its callee makes (for the lil agent)

One Rust change on `tuxedo-loft2` (`3a6c18ff21`) that the port does not mirror yet.  It is left
to the lil agent because `tuxedo-pln204-next` changes `selfhost/src/el_walk_position.loft`,
where the port decides a walk's plain form, and the follow half lives beside it.

The change (`@FR-I-Index`, `@FR-I-Item`, @PLN236 C13 step 4, P3-D39; switch
`LOFT_NO_WALK_CALL_FOLLOW`):

1. **The decision** (`src/parser/walk_position.rs`, `callee_removals_masked` and
   `mask_followable_calls`).  A forward walk over a whole vector whose decline reason is
   `move_callee` or `move_body_callee` is decided again on a clone of its loop where each user
   call that hands the walked vector (`resolve_vec_place` + `places_match_same_vec` +
   `names_exactly`) to a callee `followable_call` admits is replaced by
   `OpRemoveVector(<that arg>, 0, null)`.  Where that clone reads `move_body`, the walk takes
   the plain form, and `followable_body_moves` reads the clone.
2. **What a callee must be** (`src/parser/walk_follow.rs`, `followable_call`, `removes_once`): a
   Function with code, not the function being lowered, not yet `done`, whose answer carries
   no deps, called with every argument, no hidden, made or `__` attribute, no `@` in its name;
   exactly one argument names the walked vector, at a `vector` parameter `p`; every other
   parameter holds no reference and is not `&`.  Its body has no loop, no call through a
   function value, no `yield`, no `p = …`, no move but one `OpRemoveVector(p, …)`, does not
   hand `p` to a user call, and uses `p` otherwise only to read (`OpGet*`, `OpLength*`,
   `OpVectorRef*`).
3. **The form** (`walk_followed_form`, `FormSite::rewrite`, `own_and_keep`).  A twin
   `<callee>@wf<p>` (`@wfk<p>` where the walk keeps its element), tag
   `Assumption::WalkFollowed(p)`, with params appended by `insert_param`: `&integer` index,
   `&integer` cursor, and with a keep `&R?` keep and `&boolean` own.  Its removal becomes a
   `walk follow remove` block: the position into `walk_move_at` when not a variable; with a
   keep, `own = (k < 0 ? k + len : k) == index` and `if own { if !keep { keep = <param_install
   block: a work ref set null, OpDatabase(w, kt), w> }; OpCopyRecord(v[index], keep, kt) }`;
   `walk_removed = OpRemoveVector(…)`; `if walk_removed { removal_fixup(k, v, Own::Next(next)) }`;
   then `walk_removed`.
4. **The call** (`followed_call`, run first in `follow_in`; `calls_as_removals` in
   `loop_views`).  Only with `Own::Next` and no bound.  The call becomes the form with
   `OpCreateStack(index)`, `OpCreateStack(next)` and, with views, `own = false`,
   `OpCreateStack(keep)`, `OpCreateStack(own)`; a non-void answer goes to `walk_answer`; then a
   `walk follow reaim` block (`if own { x = OpGetField(keep, 0, kt) } else { reaim }`); the whole
   in a `walk follow remove` block of the call's type.  `loop_views` and `MoveOrder` read each
   such call as the removal it makes, so a second call after it keeps the copy.

The suite it owes, folded into a program that is already a holdout, so the count stays at the
ceiling and the row keeps its verdict:

- `rules/iteration/I-Position/a-walk-follows-a-removal-through-a-function-value-that-may-hold-any-function.loft`,
  section `a-walk-follows-a-removal-its-callee-makes`.

When the port lands, the section moves to its own cell
`rules/iteration/I-Position/a-walk-follows-a-removal-its-callee-makes.loft`, and the assertion
of `x#index` after `drop_at(v2, 0)` (it reads 1) goes back into
`I-Position/a-vector-walk-follows-its-elements.loft`'s `test_remove_at_before_after_and_combo`.
