# Exported `--html` web games on the same origin shared one `localStorage` save key

## What was wrong

Every `--html` browser export hosted under the same web origin (for example `https://<user>.github.io/game-a/` and `https://<user>.github.io/game-b/`, or gallery pages on one domain) read and overwrote the single `localStorage` key `'loft-fs-delta'`.

## Who could reach it and how

Any sibling `--html` page hosted on the same web origin, causing one game's virtual filesystem writes to clobber or read another game's saved files.

## Cause in the code

`doc/loft-fs.js` hardcoded `'loft-fs-delta'` as the `localStorage` persistence key instead of scoping it to the page's URL pathname.

## Cure

`doc/loft-fs.js` scopes each page's virtual filesystem delta key by pathname (`'loft-fs-delta:' + location.pathname`), migrating an existing legacy `'loft-fs-delta'` entry on first load when the per-page key is still empty so existing player saves are preserved. (Note: `localStorage` remains shared across scripts on the same browser origin; isolating untrusted pages requires distinct origins.)

Fixed in `loft` commit `e6d995a7af` (PR #2606, merging `cc6b64074e`), first installable from the `2026-11-21` daily build of `e6d995a7af`.

## Tests that guard it

- `tools/loft_fs_unit.mjs` (invoked by `tests/html_wasm.rs` — `html_page_filesystem_unit_checks`), verifying per-pathname save isolation and one-time carry-over from `'loft-fs-delta'`.
