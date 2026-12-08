# Shipped `--html` exports accepted `LOFT_*` environment switches from the page URL

## What was wrong

Every `--html` browser export — including production `--ship` builds — parsed `?LOFT_*=` query parameters from `location.search` and populated the runtime's environment table from them.

## Who could reach it and how

Anyone able to craft and share a link (`https://example.org/game.html?LOFT_...=...`) to a hosted loft web game, toggling internal runtime or diagnostic switches intended only for local development.

## Cause in the code

`doc/loft-env.js` installed URL query-string `LOFT_*` harvesting unconditionally, and `src/main.rs` emitted the same environment bootstrap into `--html --ship` bundles as into development `--html` builds.

## Cure

`src/main.rs` emits a no-op environment switch installer whenever `--ship` is set, so shipped HTML pages ignore `LOFT_*` query parameters in the URL while development exports keep them for debugging.

Fixed in `loft` commit `05481eed9c` (PR #2604, merging `2c073a488c`), first installable from the `2026-11-21` daily build of `05481eed9c`.

## Tests that guard it

- `tests/c_emit.rs` — `a_shipped_page_takes_no_switch_from_its_url`.
