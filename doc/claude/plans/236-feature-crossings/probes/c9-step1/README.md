<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# C9 step 1 — the operator key probe

`op-key-probe.patch` keys `operator plus` as `#plus` (registration, interface members,
`find_op_method`, `operator_member`, `operator_member_with`, the name comparisons in
`bounds.rs`) and carries the call-by-name refusal helper (`refuse_operator_by_name`).  Apply it
with `git apply` on the tree it was cut from (`tuxedo-loft2` @ 04391a34a1) to repeat the probe;
step 2 generalises `Data::op_key` to every form.

`p1.loft` — operators, compound assignment, `sum` and generic bounds at `integer` and a user
type, a user interface's `operator plus` member (`V9 V12 6 V12 9 V5 7`).  `p2.loft` — a
program's own `fn plus` on `integer` and a plain `plus` method (`5 7`).  `p3.loft` — a call of
the operator by name finds no method.
