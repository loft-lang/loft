# The package registry — findings in depth

**Draft**, part of [the first review](2026-11-first-review.md); published with it.

Fetching, verifying, unpacking and vetting packages, plus remote store pinning.

Each finding: what was wrong, who could use it, where the code is, and the cure. *Reproduced* means a program or file showed the defect before the fix; *read only* means it rested on a reading of the code.

## Fixed

### sec#3 — Registry index: a wrong-length signature was accepted, and `install` did not verify by default

- **What:** `loft install` waived the index signature by default and the waiver let a signature of the wrong length through. The public index, signed by the same keys, also parsed as an advisory feed of no advisories.
- **Needs:** a position on the network or registry path.
- **Where:** `src/install.rs`, `src/registry_advisories.rs`, `src/main.rs`
- **Cure:** A present, malformed signature is a hard failure; `install` is strict by default; an advisory feed must carry an explicit `advisories` array. `loft` `99ec82dc5b` (`fed0d8454`). Tests: `tests/registry_e2e.rs` (`a_wrong_length_signature_is_not_an_unsigned_index`), `src/registry_advisories.rs` (`an_index_is_not_a_feed_of_no_advisories`).
- **Evidence:** reproduced.

### sec#34 — `update`, `pin`, `bundle export`, `registry sync` and `compat` waived a missing index signature

- **What:** Only `loft install` was made strict in `sec#3`; the sibling commands still accepted an unsigned index without `--allow-unsigned`.
- **Needs:** a position on the network or registry path on a machine's first fetch or refresh.
- **Where:** `src/main.rs`
- **Cure:** Strict signature verification by default plus `--allow-unsigned` on `update`, `pin`, `bundle export`, `registry sync` and `compat`. `loft` `e6d995a7af` (`27b5917c1`). Test: `tests/registry_e2e.rs` (`pin_refuses_an_unsigned_index_without_the_flag`).
- **Evidence:** confirmed and tested.

### sec#35 — Replay of old signed indexes/feeds and installs without an advisory feed

- **What:** `updated` timestamps were parsed and never compared against cached copies, a failed advisory fetch proceeded as if zero advisories existed, and cached feeds never expired.
- **Needs:** a position on the network or registry path, or blocking the advisory URL.
- **Where:** `src/install.rs`, `src/registry_advisories.rs`, `src/registry_index.rs`, `scripts/registry-heartbeat.sh`
- **Cure:** Refuses any fetched index or feed older than the cached verified copy; ships a signed registry seed in every loft bundle; fails closed when no verified advisory feed can be read or when the last verified read is over 30 days old; and re-signs the registry at least weekly (`scripts/registry-heartbeat.sh`). `loft` `e6d995a7af` (`f0c198fd8`) and `9e84211ef8` (`d57c5b799`, `dcb679644`). Tests: `tests/registry_e2e.rs` (`an_index_older_than_the_cached_one_is_refused`, `a_replayed_older_feed_does_not_hide_the_advisory_already_here`, `a_blocked_feed_on_a_fresh_machine_reads_the_seed`, `a_feed_that_cannot_be_read_stops_the_install`, `a_seed_read_a_month_ago_is_too_old_to_install_with`).
- **Evidence:** reproduced.

### sec#36 — Index and advisory feed shared one signature domain

- **What:** Both documents were signed as raw unprefixed bytes under the same Ed25519 keys.
- **Needs:** a position on the network or registry path.
- **Where:** `src/registry_signing.rs`, `src/registry_index.rs`, `src/registry_advisories.rs`, `scripts/registry-sign.sh`
- **Cure:** Purpose-prefixed `.sig2` signatures (`loft-registry-index-v1\0`, `loft-registry-advisories-v1\0`) published beside `.sig` and verified first by clients. `loft` `e6d995a7af` (`a3bb87039`). Tests: `src/registry_signing.rs` (`a_prefixed_signature_binds_its_purpose`), `src/registry_index.rs` (`the_prefixed_signature_travels_beside_the_raw_one`).
- **Evidence:** confirmed by reading and tested.

### sec#37 — `bundle import` installed from an unverified bundle index

- **What:** `loft bundle import` copied `index.json`, `.sig`, and `advisories.json` into the cache before checking signatures and unpacked tarballs directly.
- **Needs:** anyone supplying a modified offline bundle archive.
- **Where:** `src/main.rs`, `src/install.rs`, `src/registry_advisories.rs`
- **Cure:** Verifies index and advisory signatures in memory before touching the cache, adds `--allow-unsigned`, and extracts tarballs through `place_package`. `loft` `e6d995a7af` (`baf0b4617`). Test: `tests/registry_e2e.rs` (`bundle_import_refuses_an_unsigned_index`).
- **Evidence:** reproduced.

### sec#38 — A tarball without its top directory unpacked into the cache root

- **What:** `place_package` fell back to unpacking into the cache root when `<pkg>-<version>/loft.toml` was absent.
- **Needs:** a crafted package tarball in an offline bundle or custom registry.
- **Where:** `src/registry_index.rs`
- **Cure:** Both fallbacks removed; archives not rooted at `<pkg>-<version>/loft.toml` are refused. `loft` `e6d995a7af` (`baf0b4617`). Test: `tests/registry_e2e.rs` (`bundle_import_refuses_a_tarball_without_its_directory`).
- **Evidence:** reproduced.

### sec#39 — Prebuilt binaries were written to their load path before their hash was checked

- **What:** Native library downloads were written/renamed to `prebuilt/` or `native-auto/` and deleted only after a hash mismatch.
- **Needs:** whoever controls a release asset or mirror during an interrupted install.
- **Where:** `src/install.rs`, `src/registry_index.rs`, `src/main.rs`
- **Cure:** `download_verified` checks SHA-256 in memory before writing to disk. `loft` `e6d995a7af` (`2b53ea337`). Test: `tests/registry_e2e.rs` (`a_download_that_fails_its_hash_never_reaches_its_destination`).
- **Evidence:** confirmed and tested.

### sec#40 — `store_load_url` did not pin the `.dschema` sidecar beside the image

- **What:** `store_load_url` pinned `.store` by SHA-256 while fetching `.dschema` unpinned (and twice in Rust).
- **Needs:** a hostile store host or on-path `http://` attacker.
- **Where:** `default/02_files.loft`, `src/database/allocation.rs`, `src/c/loft_net.h`
- **Cure:** Optional fourth parameter `schema_sha256` pins `.dschema` on all backends, and the Rust loader fetches `.dschema` once. `loft` `e6d995a7af` (`36b7a6512`, `a189cd6dc`). Test: `tests/store_upgrade.rs` (`cell_store_load_url_pins_the_sidecar_when_asked`).
- **Evidence:** confirmed and tested.

### sec#41 — Paged remote stores: 32-bit page-table wrap and unauthenticated plain-HTTP pages

- **What:** `calloc((size_t) npages)` wrapped on 32-bit targets while bounds checks kept the 64-bit page count; remote paged reads trust the server per page.
- **Needs:** a hostile store server or on-path `http://` attacker.
- **Where:** `src/c/loft_paged.h`, `src/c/loft_paged_load.h`, `src/paged_reader.rs`, `doc/claude/REMOTE_STORES.md`
- **Cure:** Refuses page counts whose table overflows target `size_t`, documents the server trust boundary, prints a one-time notice when reading a non-loopback `http://` paged store, and opens zero-trust paged stores as `@PLN230`. `loft` `e6d995a7af` (`30e03354c`) and `9e84211ef8` (`09a72334d`, `61391784d`). Test: `tests/store_paged_hostile.rs` (plain-HTTP warning cell; 32-bit page-table wrap still carries `no-test`).
- **Evidence:** confirmed by reading; plain-HTTP cell tested.

### sec#50 — `vet-lib.sh` ran a submitted library's tests on laptops holding signing keys

- **What:** `scripts/vet-lib.sh` cloned an external submission and ran its tests locally before native-code review.
- **Needs:** a malicious library submitter targeting a maintainer workstation.
- **Where:** `scripts/vet-lib.sh`; `loft-lang/registry` `.github/workflows/`
- **Cure:** `vet-lib.sh` refuses outside repositories on developer machines unless inside ephemeral CI; submitted libraries run their vetting suite in `loft-lang/registry` pull-request CI where no signing key exists. `loft` `7c6972f869` (`acc0330a7`, #2640) and `loft-lang/registry` `d7274c8dfe` (#34). Verified on GitHub Actions runner (`45615459050`).
- **Evidence:** verified on CI runner.
