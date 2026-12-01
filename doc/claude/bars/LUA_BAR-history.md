<!-- size-exempt: a record companion, read by anchor and grep (DOC_QUALITY § Maintainer docs 2) -->
<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# LUA_BAR — history

The dated measurements behind [LUA_BAR.md](LUA_BAR.md)'s rows.

## LF1 operator overloading

Documented 2026-09-21 before it was measured, then measured that day: PASS on both backends.
Re-measured 2026-11-30 in the `operator` spelling (`operator plus` / `operator times`), after
`fn OpAdd` stopped backing `+` (@C132): PASS on both backends (`2 3`).
