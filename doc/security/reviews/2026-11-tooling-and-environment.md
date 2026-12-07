# Developer tooling and the environment — findings in depth

**Draft**, part of [the first review](2026-11-first-review.md); published with it.

Debug channels, temporary files, library lookup order, exported pages and the devices loft runs on.

Each finding: what was wrong, who could use it, where the code is, and the cure. *Reproduced* means a program or file showed the defect before the fix; *read only* means it rested on a reading of the code.

## Fixed

### sec#1 — `loft debug --serve` accepted a WebSocket from any web page

- **What:** The debug server upgraded any WebSocket request and evaluated loft code with the user's file access; a frame's claimed length sized an allocation.
- **Needs:** a remote stranger or a web page visited during a debug session.
- **Where:** `src/serve.rs`, `src/ws_handshake.rs`
- **Cure:** `Host` and `Origin` checked against the server's loopback port; frames capped at 16 MiB. `loft` `99ec82dc5b` (`44294d01d`, `5c17b7075`). Test: `tests/serve.rs` (`serve_refuses_another_sites_page`).
- **Evidence:** reproduced.

### sec#2 — Debug control channel trusted any loopback peer

- **What:** With `LOFT_DEBUG_CONTROL=1` a `D!:` command from any loopback connection could quit the game, read variables or start a named executable.
- **Needs:** any web page visited while a game runs with debug control on.
- **Where:** `src/engine_host.rs`, `src/c/loft_engine.h`, `src/ws_handshake.rs`
- **Cure:** Upgrade checks `Origin`; foreign-origin peers are refused on the control port and their `D!:` frames dropped on the game port. `loft` `99ec82dc5b` (`16f31d42b`). Tests: `tests/engine_host_kernel.rs`, `tests/serve.rs`.
- **Evidence:** reproduced.

### sec#6 — `self-update` re-read its archive from a predictable shared temp directory

- **What:** The archive was hashed in memory, written to `/tmp/loft-self-update-<version>-<pid>` (`create_dir_all`) and re-opened from disk.
- **Needs:** another local user on a shared Linux machine; root if run under `sudo`.
- **Where:** `src/self_update.rs`, `src/main.rs`
- **Cure:** Unpacked directly from the verified in-memory slice into an exclusively created `0700` staging directory. `loft` `99ec82dc5b` (`0b55d4f30`, `f80473b13`). Tests: `src/self_update.rs`.
- **Evidence:** reproduced.

### sec#22 — Exported `--html` pages read `LOFT_*` switches from the URL

- **What:** Every exported `--html` page took `LOFT_*` switches from `location.search`, `--ship` builds included.
- **Needs:** anyone sending a crafted link to a hosted web game.
- **Where:** `src/main.rs`, `doc/loft-env.js`
- **Cure:** `--ship` HTML exports emit a no-op switch installer. `loft` `05481eed9c` (`2c073a488`). Test: `tests/c_emit.rs` (`a_shipped_page_takes_no_switch_from_its_url`).
- **Evidence:** confirmed and tested.

### sec#44 — A file in the working directory outranked lock pins

- **What:** `lib/<id>.loft` or `<id>.loft` relative to `cwd` was resolved before a project's declared dependencies and `loft.lock` pins.
- **Needs:** anyone getting a developer to run `loft` inside an untrusted directory.
- **Where:** `src/parser/packages.rs`, `doc/claude/PACKAGES.md`
- **Cure:** Decision `@C173`: resolution follows explicit CLI flags (`--lib`, `--path`) first, then declared project dependencies / `loft.lock` pins, and working-directory files only for unpinned names; `loft develop` supports local library overrides explicitly. `loft` `7c6972f869` (`b3711c219`, `61d07997f`, #2640). Tests: `tests/loft_develop.rs`, `tests/manifest_less_resolution.rs`.
- **Evidence:** reproduced and tested.

### sec#45 and sec#49 — Native build scratch and home-less IR cache used shared `/tmp` paths

- **What:** Native C compilation, HTML/WASM/Android staging, `parse_library_alone`, and the `HOME`-less `cache_dir()` fallback wrote and executed files under predictable `/tmp` paths without ownership/mode checks.
- **Needs:** another local user on a shared Unix machine.
- **Where:** `src/platform.rs`, `src/cache.rs`, `src/c_driver.rs`, `src/native_artifact.rs`
- **Cure:** `platform::private_temp_dir()` creates/verifies a user-owned `0700` `loft-<uid>` directory (falling back to an exclusively created random `0700` directory if occupied by another user), used by `scratch_dir()`, `parse_library_alone`, and the home-less cache fallback on both backends. `loft` `e6d995a7af` (`a874b6367`) and `9e84211ef8` (`17356a5db`, `f13fd9ac6`, `c70ed79aa`). Tests: `tests/p254_cache_poisoning.rs` (`native_build_stages_in_a_directory_private_to_the_user`, `cache_without_a_home_falls_back_to_a_directory_private_to_the_user`).
- **Evidence:** reproduced against simulated foreign-owned `/tmp/loft-<uid>`.

### sec#46 — Debug server and control channel lacked a per-run token

- **What:** Origin checks stopped cross-site browser pages (`sec#1`, `sec#2`), leaving other local OS accounts on a multi-user host able to connect without a secret.
- **Needs:** another local user account while a debug session runs.
- **Where:** `src/debug_token.rs`, `src/serve.rs`, `src/engine_host.rs`, `src/c/loft_engine.h`
- **Cure:** Decision `@C172`: every listening debug channel generates a random per-run token printed with its local URL and required on WebSocket upgrades and agent commands across native and WASM hosts. `loft` `7c6972f869` (`828f49dbe`, `11509fc00`, #2640). Tests: `tests/serve.rs`, `tests/engine_host_kernel.rs` (`an_agent_command_on_the_game_port_needs_the_runs_token`).
- **Evidence:** confirmed and tested.

### sec#47 — `LOFT_LEGACY_REGISTRY` installed unsigned zip archives without hashes

- **What:** Setting `LOFT_LEGACY_REGISTRY=1` fetched `registry.txt` and unpacked an unhashed `.zip` in `/tmp`.
- **Needs:** anyone able to set an environment variable in CI or shell config.
- **Where:** `src/main.rs`, `src/registry.rs`
- **Cure:** Deleted `LOFT_LEGACY_REGISTRY` and the legacy zip installer. `loft` `e6d995a7af` (`baf0b4617`); test in `9e84211ef8` (`f13fd9ac6`). Test: `tests/registry_e2e.rs` (`install_never_fetches_a_package_only_the_unsigned_list_names`).
- **Evidence:** tested.

### sec#51 — `--native-android --ship` signed APKs with the debug keystore

- **What:** Every Android APK, `--ship` included, was signed with a generated debug keystore (`password = "android"`).
- **Needs:** anyone holding a copy of that tree's debug keystore, or app stores rejecting debug-signed bundles.
- **Where:** `src/android.rs`, `src/manifest.rs`
- **Cure:** `--native-android --ship` requires an explicit `[android]` signing configuration (`keystore`, `key_alias`, `ks_pass`, `key_pass` using `apksigner` `env:`/`file:` syntax) in `loft.toml` and refuses to sign a shipped APK with the debug key. `loft` `9e84211ef8` (`04818af26`, `62742faa0`). Tests: `src/android.rs` signing unit tests.
- **Evidence:** confirmed and tested.

### sec#52 — All web games on one origin shared one `localStorage` save key

- **What:** `doc/loft-fs.js` stored every page's virtual filesystem delta under `'loft-fs-delta'`.
- **Needs:** another loft page hosted on the same web origin.
- **Where:** `doc/loft-fs.js`
- **Cure:** Keys saves per pathname (`'loft-fs-delta:' + location.pathname`), migrating an older shared save once on first load. `loft` `e6d995a7af` (`cc6b64074`). Test: `tools/loft_fs_unit.mjs` (`tests/html_wasm.rs` `html_page_filesystem_unit_checks`).
- **Evidence:** tested under Node in CI.

## Closed without publishing

### sec#60 — Tanmatsu device firmware and USB tool (`status:not-ours`)

- **Outcome:** Secure boot, flash encryption, badgelink CRC-32 uploads and shared ESP32 NVS Wi-Fi credentials live in the Tanmatsu project's firmware and launcher rather than loft or `loft-libs-*` (`POLICY.md` § What is ours). Upstream patches were prepared in `patches/sec-60/` for the Tanmatsu maintainers.
