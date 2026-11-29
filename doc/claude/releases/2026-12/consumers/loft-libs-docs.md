<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `loft-libs-docs` — 2026-12 library review

Audited on `origin/main` @ `dd260f0` (packages `markdown` and `html`).

## 1 — `lifted`: slice workaround & manifest metadata

- **`markdown/src/markdown.loft:717-727`:** Replaces `src[tag_start..tag_end]` with a character-by-character `while bi < tag_end { bare += "{(src[bi] ?? '\0')}"; bi = bi + 1; }` loop to dodge an old parser `"Invalid index on string"` refusal on computed slice bounds.  Replace with guarded `src[tag_start..tag_end]`.
- **`markdown/loft.toml` & `html/loft.toml`:** Add `description`, `categories`, and `width32`; update `--native-release` comments and `#915` prefixed loop vars (`rd_k`, `hd_k`, `bi_r`) in `{markdown,html}/bench/bench.loft`.

## 2 — `beliefs`

- None standing beyond the slice-index note above.

## 3 — `canon`

- `markdown/src/markdown.loft:209-740` uses `50+` `(line[i] ?? '\0')` indexing checks; prefer `line.byte_at(i)` where ASCII delimiter bytes are tested so byte vs character intent stays explicit.

## 4 — `reinvented`

- **`markdown::html_escape` (`markdown.loft:81-97`) vs `html::escape_html` (`html.loft:21-40`):** `markdown::html_escape` escapes 4 entities (omitting `'`, requiring a `⚠` warning at `L78`), whereas `html::escape_html` escapes all 5 (`&#x27;`).  Have `markdown` delegate to `html::escape_html` (or escape `'` identically).

## Outcome

- Merged in <https://github.com/loft-lang/loft-libs-docs/pull/9> (`markdown 0.2.6` guarded byte-slice tag extraction + `html 0.1.4` manifest metadata, `width32`, and `--ship` bench headers).
