# Handoff 2026-12-16 — a reference handed to a callee done with it (for the lil agent)

Two Rust changes on `tuxedo-loft2` that the port does not mirror yet.  They are left to the lil
agent because `tuxedo-pln204-next` rewrites `selfhost/src/scope_view_walk.loft`, the port's
home of the first one, and a second writer there would collide with that work.

1. `2909d5a1ec` — the view walk defers a callee's growth or removal, for a view the statement
   reads only as an argument whose parameter the callee is done with before it disturbs
   (`dead_handed_views`, applied in `disturb_callees` and released at the end of `leaf`).
   The parameter is judged by `param_dead_at_disturbance`, and only a parameter that can name
   an element is asked (`param_names_an_element`, now shared with the call-site check).  The
   walk that judges a callee's parameter does not ask again.
2. `c2fb11ac86` — the refusal drops the walk's report of a compiler temporary handed to a
   callee where the call-site check refuses the same call on the same line.

The suite sections they owe, each folded into a program that is already a holdout, so the
count stays at the ceiling and each row keeps its verdict:

- `rules/binding/B-Ref-Reshape/an-element-handed-with-its-container-follows-it-across-the-callees-growth-or-removal.loft`,
  `test_a_callee_done_with_the_element_before_its_removal`;
- `rules/binding/B-Ref-Reshape/a-link-across-a-vectors-growth-or-removal-is-refused.loft`,
  section `a-reference-a-callee-reads-after-its-removal-is-refused-once`.
