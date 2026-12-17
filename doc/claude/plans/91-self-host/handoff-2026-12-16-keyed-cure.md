# Handoff 2026-12-16 — a keyed element's refusal offers its key (for the lil agent)

One Rust change on `tuxedo-loft2` (`fa419cfdb8`) that the port does not mirror yet.  It is left
to the lil agent because `tuxedo-pln204-next` changes `fn message` in
`selfhost/src/scope_reshape_refusals.loft`, where the port writes this text.

The change (`src/scopes/reshape_refusals.rs`, `names_a_keyed_element`): in the reason of
``cannot pass both `x` and a reference into it to `f` — …``, for a callee that grows or removes
from the container, an argument whose element read — below any `OpGetField` steps, through the
temporary `arg_target` names — is `OpGetRecord` (an element of a `hash`, an `index`, a `sorted`)
takes:

- the cure ``Pass the KEY instead and look the element up again after the growth`` (or
  ``… after the removal``) in place of ``Pass the INDEX instead and read the element again
  after the …``;
- for a removal, the reason ``which frees the record its key names`` in place of ``which
  renumbers the remaining elements``.

Which calls are refused does not change.  The two messages in full are pinned in
`rules/binding/B-Ref-Reshape/a-link-across-a-vectors-growth-or-removal-is-refused.loft`, section
`a-keyed-element-handed-with-its-container-is-refused-with-the-key-cure` (a holdout, so its row
keeps its verdict).
