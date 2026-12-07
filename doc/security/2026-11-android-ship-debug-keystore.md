# A `--ship` Android build was signed with the debug keystore

## What was wrong

`--native-android` signed every APK, `--ship` builds included, with a per-tree debug keystore whose password is the public value `android`. A shipped app was therefore signed with a key that is not a release key and whose password everyone knows.

## Who could reach it and how

Whoever holds a copy of that keystore, which sits in the build tree. Android accepts an update signed with the same key as the installed app, so they could sign a modified APK that installs as an update of the shipped one. No APK shipped under the debug key was found.

## Cause in the code

`src/android.rs` (`ensure_debug_keystore`, called from the packaging step) created or reused `loft-debug.keystore` and passed `--ks-pass pass:android --key-pass pass:android` to `apksigner` for every build; there was no way to name another key.

## Cure

`src/android.rs` decides how a build is signed before it starts (`signing`):

- A build that is not `--ship` signs with the debug keystore, as before.
- A `--ship` build signs with the key the nearest `loft.toml` names in a new `[android]` table (`keystore`, `key_alias`, `ks_pass`, optional `key_pass`; `src/manifest.rs`). The passwords are given in `apksigner`'s own syntax (`env:NAME`, `file:PATH`, `stdin`) and handed on unread; `apksigner` runs in the `loft.toml` directory so a relative `file:` resolves there.
- A `--ship` build with no key named writes the aligned, unsigned APK and prints the exact `apksigner sign` command and the `[android]` table to add. It never falls back to the debug key.
- A password written into the manifest (`pass:…`) or a bare value is refused on every build, without echoing it; so are a keystore without `key_alias`/`ks_pass` and, on `--ship`, a named keystore that is missing.

A `--ship` APK is now unsigned unless a key is configured, which is a deliberate change of a documented surface.

Fixed on `main` in `9e84211ef8` (PR #2657), first in daily build `9e84211ef8` (2026-11-26), release v2026.12.0.

## Tests that guard it

- `src/android.rs` — `a_ship_build_signs_with_the_key_its_manifest_names` — with a fake `apksigner` that logs its working directory and arguments: the exact arguments, `env:` and `file:` passed verbatim, the `loft.toml` directory as working directory, the debug key never asked for, and a missing keystore refused.
- `src/android.rs` — `a_password_written_into_the_manifest_is_refused` — `pass:` in `ks_pass` or `key_pass`, and a bare value, are refused for ship and debug builds; `env:`, `file:` and `stdin` are taken.
- `src/android.rs` — `a_ship_build_without_a_key_is_left_unsigned` — with no `loft.toml`, or one without `[android]`, a `--ship` build is unsigned, its output is the aligned bytes, the debug key is never asked for, and the printed command is checked.
- `src/android.rs` — `a_debug_build_signs_with_the_debug_key` — with `[android]` configured, a debug build still signs with the debug keystore.
- These run against a fake `apksigner`; no real APK was signed and checked with `apksigner verify` in the test suite.
