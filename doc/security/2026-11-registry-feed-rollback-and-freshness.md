# A validly signed but old registry index or advisory feed was accepted, and an unreadable feed read as no advisories

## What was wrong

The registry's index and advisory feed are signed, but a signature says who wrote a document, not when. Their `updated` stamp was parsed and never compared, so an older signed copy served again replaced a newer cached one: fewer yanks, fewer advisories, older hashes. Freshness was judged from the cache file's modification time. And when the advisory feed could not be fetched, or was refused, `loft install` went ahead as if there were no advisories.

## Who could reach it and how

Whoever controls the transport to the registry or runs a mirror of it. They could replay an older signed index or feed, from before an advisory or yank was published, or block the feed request, and `loft install` would then install a release an advisory names.

## Cause in the code

`src/registry_index.rs` and `src/registry_advisories.rs` verified a fetched document's signature and wrote it over the cache without comparing its `updated` stamp with the cached copy's. The caches' age (`registry_advisories::cache_stale`) was the file's mtime, which any copy resets. In `src/install.rs`, `refuse_by_advisories` read any error from loading the feed (a refused fetch, a signature that did not verify, a network failure) as "no feed" and installed.

## Cure

- A fetched index or feed whose `updated` stamp is older than the verified copy already cached is refused and the cache kept (`registry_index::rollback_refusal`, first on `main` in `e6d995a7af`, PR #2606).
- A refused fetch now falls back to the verified cached copy instead of to no feed. `loft install` refuses when no advisory feed can be had from a registry that publishes one; only a registry that is not the default, carries no seed and answers "not there" installs with no feed.
- Every release and daily bundle ships `registry/`: the registry's signed `index.json` and `advisories.json` with their signatures, verified when the bundle is built (`scripts/make-release.sh`) and by `loft verify-self`. A machine with no cache places the seed's copy first, verified like a fetch (`src/registry_cache.rs`).
- The cache only moves forward: a seed or `loft bundle import` older than the verified copy cached is refused.
- The age of the copy in use is measured from when it was last verified (`<doc>.verified_at`), not from the file's mtime. `loft install` warns past 7 days and refuses past 30 days unless `--offline` or the new `--allow-stale` is given.
- The registry is re-signed at least weekly with a fresh `updated` stamp (`scripts/registry-heartbeat.sh`), and a CI check (`registry-heartbeat` in `.github/workflows/ci.yml`, `scripts/check-registry-heartbeat.py`) fails from 7 days without a re-sign.

- The client completes the heartbeat: a copy that verifies under loft's registry keys is aged by its signed `updated`, not by when it was last read (`registry_cache::current_age`), so a party that keeps serving the latest signed feed after a newer one is published is noticed within a week (a warning) and refused after 30 days (`--allow-stale` and `--offline` waive it). A copy no key of ours signed (a registry of one's own, read with `--allow-unsigned`) promises no re-signing and keeps the read clock. This part is in the loft release after v2026.12.0.

Fixed on `main` in `9e84211ef8` (PR #2657), first in daily build `9e84211ef8` (2026-11-26), release v2026.12.0.

## Tests that guard it

- `tests/registry_e2e.rs` — `an_index_older_than_the_cached_one_is_refused` — `rollback_refusal` refuses an older stamp and takes a newer, equal or missing one.
- `tests/registry_e2e.rs` — `a_replayed_older_feed_does_not_hide_the_advisory_already_here` — a replayed older feed leaves the newer cached feed in use, and its advisory refuses the install.
- `tests/registry_e2e.rs` — `a_blocked_feed_on_a_fresh_machine_reads_the_seed` — a `404` feed on a fresh machine reads the seed, whose advisory refuses the install; without a seed, a registry of one's own that answers `404` installs (the control).
- `tests/registry_e2e.rs` — `a_feed_that_cannot_be_read_stops_the_install` — a `500` feed with nothing cached and no seed stops the install, and nothing is extracted.
- `tests/registry_e2e.rs` — `a_seed_read_a_month_ago_is_too_old_to_install_with` — a freshly placed seed verified 31 days ago is refused, `--allow-stale` installs, and an 8-day-old one installs.
- `tests/registry_e2e.rs` — `a_seed_or_a_bundle_never_moves_the_cache_back` — a seed older than the cached feed leaves it standing, and `loft bundle import` of an older bundle imports nothing.
- `tests/registry_e2e.rs` — `a_replayed_signed_feed_is_as_old_as_its_signature` — the registry's own signed feed of 2026-11-20, replayed and read in the install, is reported as signed that many days ago; the same copy unsigned is as old as its read.
- The weekly re-sign is held by the CI check `registry-heartbeat` (`scripts/check-registry-heartbeat.py`), not by a test.
