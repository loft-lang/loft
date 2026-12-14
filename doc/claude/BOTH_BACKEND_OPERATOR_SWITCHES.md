<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Both-backend switches: operators

Which switch gives back the previous meaning of an operator form — what a form reaches on a
type, and which types meet an operator bound.  Each change is made at parse time or in the
monomorph, so both backends run the same IR, and agreement between them proves nothing:
hand-computed cell values and the switch A/B are the evidence.  The other lowering rewrites are
in [BOTH_BACKEND_SWITCHES.md](BOTH_BACKEND_SWITCHES.md).

**`LOFT_NO_ENUM_DECLARED_ORDER=1`** (`@FR-Op-EnumNum`, `@FR-Op-Bound`, `@C202`, parse time and
the monomorph) takes a plain enum's order out of `<=>` and `Ordered`: `a <=> b` on one is refused
as having no `operator compare`, `sort`, `min_of`, `max_of` and a bounded generic refuse it as
not meeting `Ordered`, and an `operator compare` of its own is admitted beside the declaration.
`<` on a plain enum stays its declaration's either way.  The cells:
`rules/operators/Op-EnumNum/a-plain-enum-is-ordered-by-its-declaration.loft` and the two
refusals beside it.
