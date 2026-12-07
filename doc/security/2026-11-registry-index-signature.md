# Registry index signature waived by default on `loft install` and bypassed by malformed `.sig`

## What was wrong

`loft install` accepted an unsigned registry index without requiring an opt-in flag, treated a `.sig` file of the wrong byte length as if no signature existed rather than as a verification failure, and accepted a raw-signed `index.json` served in place of `advisories.json` as a valid advisory feed containing zero advisories.

## Who could reach it and how

Anyone able to control what the configured registry URL or mirror served to a client — a compromised mirror, a misconfigured proxy, or an attacker on an unencrypted custom registry URL — could strip or truncate `index.json.sig` so `loft install` accepted modified package entries, or replay `index.json` and `index.json.sig` at the advisory URL to suppress published advisories.

## Cause in the code

`src/main.rs` defaulted `loft install` to permissive signature handling instead of strict verification; `src/install.rs` treated a signature parse error (wrong length or non-hex bytes) the same as a missing signature under permissive mode; and `src/registry_advisories.rs` defaulted a missing `"advisories"` JSON array to an empty list while sharing the same Ed25519 trust roots as `index.json`.

## Cure

`src/main.rs` and `src/install.rs` make `loft install` require a valid index signature by default unless `--allow-unsigned` is passed explicitly, and treat any present but malformed signature as an unconditional verification error even when `--allow-unsigned` is set. `src/registry_advisories.rs` requires an explicit `"advisories"` array so a signed package index cannot parse as an empty advisory feed.

Fixed in `loft` commit `99ec82dc5b` (PR #2602, merging `fed0d8454d`), first installable from the `2026-11-20` daily build of `99ec82dc5b`.

## Tests that guard it

- `tests/registry_e2e.rs` — `a_wrong_length_signature_is_not_an_unsigned_index`.
- `src/registry_advisories.rs` — `an_index_is_not_a_feed_of_no_advisories`.
