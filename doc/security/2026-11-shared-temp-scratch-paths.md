# Native builds and other staging used predictable paths in the shared temp directory

## What was wrong

A native build wrote its generated C source and binary as `loft_native_c_<pid>.c` and `loft_native_bin_<pid>` directly in the system temp directory and then executed the binary. The `--html`, wasm and Android staging, the library placement wires and several other sites did the same: files under names built from the process id, written and then executed or read back.

## Who could reach it and how

Another local user on a machine whose temp directory is shared (`/tmp` on Linux). Process ids are guessable, so they could create those names first, as files, directories or links, and have loft execute or read what they placed there.

## Cause in the code

`platform::scratch_dir()` (`src/platform.rs`), used by `src/c_driver.rs`, `build_scratch_dir`, the html/wasm/android staging and others, fell back to `std::env::temp_dir()` itself. Other sites called `std::env::temp_dir()` directly: the placement wires and arenas (`src/lib_placement/wire.rs`), the build swap's snapshot and ready file (`src/engine_host.rs`, and `loft_sw_tmp` in `src/c/loft_engine.h`), the live rebuild output, the served world layout (`src/repl.rs`), journal blobs, a library's parse-alone source (`src/native_artifact.rs`), the store-layout probe it compiles and runs (`src/store/layout.rs`), the `LOFT_CGEN` unit, the crash-report fallback, compat and self-update staging, the date probe and the fuzz harnesses.

## Cure

`scratch_dir()` now defaults to `platform::private_temp_dir()`: `loft-<uid>` under the system temp directory, created with mode `0700` and used only while it is a real directory (not a link) owned by the user with no group or other bits; otherwise a fresh randomly named `loft-<uid>-<random>` that this call creates. `LOFT_TMPDIR` still overrides. That part reached `main` in `e6d995a7af` (PR #2606). In `9e84211ef8` every remaining site listed above was moved onto `scratch_dir()`, and the C runtime gained `loft_private_temp_dir` (same rule, `lstat` owner and mode check, else `mkdtemp`) for its swap and rebuild staging. On Windows the system temp directory is already per-user and is used as is.

Fixed on `main` in `9e84211ef8` (PR #2657), first in daily build `9e84211ef8` (2026-11-26), release v2026.12.0.

## Tests that guard it

- `tests/p254_cache_poisoning.rs` — `private_temp_placement::native_build_stages_in_a_directory_private_to_the_user` (Unix) — runs `loft --native` with `TMPDIR` pointing at a test directory where `loft-<uid>` is absent, planted as an open `0777` directory, or planted as a link; the kept C source must lie in a `0700` directory owned by the user, never the planted one, with nothing written through the plant or directly in the temp directory.
- The other moved sites (swap, rebuild, placement wires) need live processes and have no test of their own.
