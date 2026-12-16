# Handoff 2026-12-16 — a walked collection handed beside the place a callee replaces (for the lil agent)

One Rust change on `tuxedo-loft2` that the port does not mirror yet.  It is left to the lil
agent because `tuxedo-pln204-next` changes `selfhost/src/el_walk_position.loft` and
`selfhost/src/el_walk_replace.loft`, where the port keeps its cursor twin
(`check_cursor_replace_cross_args`), and a second writer there would collide with that work.

The change: `src/parser/walk_replace_args.rs`, `Parser::report_walk_replace_cross_args`, run by
`isolate_replaced_walk_sources` right after the cursor check (`@FR-I-Replace`, D-iter-26).

1. Each function's hazards: a walk over a parameter's place, and inside its loop a write — in
   the body, or the composed place of a call that replaces (`collect_call_replaced_places`) —
   through ANOTHER parameter that may share its store (`store_sharing_params`), not a bare
   rebind of a non-`&` parameter.  A hazard is `(walked param, steps, replacing param, steps)`.
2. A least fixpoint: a function handing two of its own parameters to a callee with a hazard,
   where they reach the walked and the replaced place, takes the hazard over its own
   parameters (steps capped at 12).
3. A call whose replaced place `replaces` its walked place is refused, once per line and
   callee, unless the cursor check refused that line.  The caller's locals resolve through
   LINKS only — a `&` local, `is_amp_link`, `is_amp_container_link`, `is_place_argument_link`
   — each with every place it is bound from; a plain bind is a copy and names nothing.
4. `build_replaced_params_map` keeps replaces as deep as the deepest call argument's place plus
   the deepest walk source (`deepest_call_argument`), so a callee's replace can be composed
   with a caller's argument.

The message: ``cannot pass both a collection and the place holding it to `f` — `f` gives a part
of `h` a new value while it walks `e`, and the walk would lose the collection it started with;
pass a copy of the collection`` (``gives `h` a new value`` when the replaced place is the
parameter itself).

The suite it owes, folded into a program that is already a holdout, so the count stays at the
ceiling and the row keeps its verdict:

- `rules/binding/B-Ref-Reshape/a-link-across-a-vectors-growth-or-removal-is-refused.loft`,
  section `a-collection-a-callee-walks-beside-the-place-it-replaces-is-refused`.

Its controls, `rules/iteration/I-Replace/a-call-handing-a-collection-apart-from-the-place-its-callee-replaces-runs.loft`,
pass on loft-in-loft as they stand.  When the port lands, the section moves to its own
I-Replace cell beside the cursor one.
