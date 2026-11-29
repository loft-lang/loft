<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `loft-libs-game` — 2026-12 library review

Audited on `origin/main` @ `8225ce9` (2026-11-26; packages `fixstep`, `time`, `input`, `audio_bus`, `audio`, `screen`).

## 1 — `lifted`: retired `rustc` workaround & incident prose

- **`time/src/time.loft:518-535`:** `operator to_text(self: DateTime, spec: text)` wraps all 7 helper calls in `"{format_date(self.ms)}"` solely to dodge a dead `rustc E0308` (`&str` vs `String`) error, and binds `r = if ...` citing an upstream format-hook tail-`if` bug.  Probe tail `if`/`match` on C `--native` + `--interpret` and drop the 7 interpolation wrappers.
- **`input/src/input.loft:6-10`:** Remove dated incident header (`parked from 2026-06-01 to 2026-06-04 on loft#248 / loft#266`).
- **Missing Tier-1 guides (`make libraries-review`):** `audio` and `screen` still owe `docs/01-getting-started.loft` and their initial watermark rows in `LIBRARY_DOC_REVIEW.md` (along with `audio_bus`).

## 2 — `beliefs`

- `fixstep` comments citing `loft#914` (`omitted-field-zero`) match the current language rule and deliberate per-call `whole` design (`@X080`).

## 3 — `canon` & 4 — `reinvented`

- Clean across all 6 packages (`audio` and `screen` C shims already cover desktop and 32-bit device targets).  *(Sibling UI package `lavition_ui` in `moros/lib/lavition_ui`: un-yank by publishing `0.1.2` with its queued `byte_after_chars` → `text.char_slice` cleanup and dropping closed `loft#976` / `#915` `pb_*` prefixes.)*

## Outcome

- Merged in <https://github.com/loft-lang/loft-libs-game/pull/44> (`time 0.4.2` `DateTime::to_text` simplified without retired `rustc E0308` wrappers, `input 0.3.2` dated incident header removed).
