# Registry index and advisory feed signatures lacked domain separation

## What was wrong

`index.json` and `advisories.json` were both signed as raw unprefixed bytes under the same Ed25519 root keys, relying only on JSON schema differences rather than cryptographic domain separation to prevent one signed registry document from being substituted for another.

## Who could reach it and how

Anyone controlling registry transport or a mirror who could attempt cross-document signature replay across current or future signed registry artifacts sharing the same trust roots.

## Cause in the code

`src/registry_signing.rs` signed and verified raw document bytes without prepending a document-purpose prefix.

## Cure

`src/registry_signing.rs`, `src/registry_index.rs`, `src/registry_advisories.rs`, `src/bin/loft-keygen.rs`, and `scripts/registry-sign.sh` add purpose-bound `.sig2` signatures (`loft-registry-index-v1\0` and `loft-registry-advisories-v1\0` via `registry_signing::Purpose` and `verify_document`) alongside `.sig`. Clients verify `.sig2` whenever present (and reject a malformed or mismatched `.sig2` unconditionally) while retaining raw `.sig` fallback only during the registry transition window.

Fixed in `loft` commit `e6d995a7af` (PR #2606, merging `a3bb870392`), first installable from the `2026-11-21` daily build of `e6d995a7af`.

## Tests that guard it

- `src/registry_signing.rs` — `a_prefixed_signature_binds_its_purpose`.
- `src/registry_index.rs` — `the_prefixed_signature_travels_beside_the_raw_one` and `the_cache_writes_and_reads_both_signatures`.
