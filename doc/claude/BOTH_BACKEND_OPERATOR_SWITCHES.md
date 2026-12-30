<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Both-backend switches: operators

Which switch gives back the previous meaning of an operator form — what a form reaches on a
type, which types meet an operator bound, and which reads take the operator that logs no fault.  Each change is made at parse time or in the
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

**`LOFT_NO_REPORT_ONCE=1`** (`@FR-E-Report`, parse time) lets every copy of one written place keep
the operator that reports a fault: an element of an enum with fields is read for its tag and again
for its payload, `v[i].x += 1` names the place twice, and each copy then logs an index out of range.
With the rule on, the first copy evaluated reports and the others take the silent operator
(`src/parser/report_once.rs`).  The value is the same either way.

**`LOFT_NO_SILENT_PLACE=1`** (`@FR-B-View`, parse time and the scope pass) leaves `OpGetVectorNullable`
and `OpVectorRefNullable`, the silent reads of `v[i]`, out of the projections
(`use_analysis::is_projection_op`), so a pass that asks which list an element came out of does not
see it behind a guarded read.

The guard of both is `tests/scripts/an-index-out-of-range-is-logged-once-and-a-guarded-one-never.loft`,
whose log is compared line by line.
