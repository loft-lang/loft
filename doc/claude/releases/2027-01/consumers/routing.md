<!--
Copyright (c) 2027 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `routing` — 2027-01 service review

Read at `3ac66f3` (2026-12-30).  Every probe ran on `origin/main` @ `3effb36ab`, interpreter and `--native`.

## 1 — `lifted`

- 55 places name `store_persist_bind`, which loft no longer has.  None is a call: they are notes and headers.  The name to give is
  `store_persist_copy`.
- `tools/gen-names-index.loft:14`, `gen-tiles.loft:7`, `gen-names.loft:12` and six notes give `--native-release`, which loft refuses:
  `--ship`.
- All cited loft issues (234 places) are closed.

## 2 — `beliefs`

- `lib/basemap/src/basemap.loft:200` and `client/web_basemap_kernel.loft:128` say that a trie cannot be read in pages (loft#802).  No
  longer true: `store_load_key_text`, `store_load_keys_text` and `store_load_prefix` read parts of a trie, and the paged reader serves
  one (REMOTE_STORES.md, LAZY_STORES.md).  Read from our documents, not probed.  Whether it pays for an index of 5.5 MB is the
  project's to measure.
- `client/web_basemap_kernel.loft:47`: the paged loaders refuse a store in a field.  Not probed.

## 3 — `canon`

The index loops walk two lists at once.

## 4 — `reinvented`

None.

## Outcome

- Handoff to the project's own agent: nothing was changed in its repository.  The three commands in `tools` first: as written they fail.
