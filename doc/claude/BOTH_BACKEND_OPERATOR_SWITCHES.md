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

**`LOFT_NO_ENUM_DECLARED_ORDER=1`** (`@FR-Op-EnumNum`, `@FR-Op-Bound`, `@C204`, parse time and
the monomorph) takes a plain enum's order out of `<=>` and `Ordered`: `a <=> b` on one is refused
as having no `operator compare`, `sort`, `min_of`, `max_of` and a bounded generic refuse it as
not meeting `Ordered`, and an `operator compare` of its own is admitted beside the declaration.
`<` on a plain enum stays its declaration's either way.  The cells:
`rules/operators/Op-EnumNum/a-plain-enum-is-ordered-by-its-declaration.loft` and the two
refusals beside it.

**`LOFT_NO_CONST_OPERANDS=1`** (`@FR-Op-Const`, `@C205`, parse time) makes an operator's heap
operand a parameter like any other again: a `plus` or `compare` body that writes `self` or its
other operand is admitted, and the write reaches the caller's operand (`@FR-F-ParamHeap`).
The cells: `rules/operators/Op-Const/` — the two refusals pass only with the rule on, and the
admitted cases answer the same either way.
