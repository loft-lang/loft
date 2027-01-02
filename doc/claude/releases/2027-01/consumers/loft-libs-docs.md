<!--
Copyright (c) 2027 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `loft-libs-docs` — 2027-01 library review

Read at `d4e9f78` (`origin/main`).  Every probe ran on `origin/main` @ `3effb36ab`, interpreter and `--native`.

## 1 — `lifted`

None.

## 2 — `beliefs`

None that a probe contradicts.

## 3 — `canon`

None outside the benches.

## 4 — `reinvented`

- `markdown`: `strip_cr` is `t.replace("\r", "")`.
- `markdown::html_escape` looks like `html::escape_html` but is different on purpose, and says so.

## Outcome

- Not changed from here: this session may not write to the `loft-libs-*` repositories.  Handed to an agent with a checkout of them: `strip_cr` in `markdown`.
