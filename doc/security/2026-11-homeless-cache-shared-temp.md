# Without HOME, the cache fell back to the shared temp directory with no owner check

## What was wrong

When neither `HOME` nor `XDG_CACHE_HOME` was set, loft's cache (compiled IR, the stdlib image, native binaries, and what a program's `cache_dir()` answers) was placed at `loft` directly under the system temp directory, and whatever was found there was used without checking who owned it.

## Who could reach it and how

Another local user on a machine with a shared temp directory, when loft runs without a home (a service, a CI job, a container). They could create the cache directory first and plant entries that loft would then read or execute.

## Cause in the code

`cache_base_dir()` in `src/cache.rs` fell back to `std::env::temp_dir()`. The C runtime's `cache_dir()` (`loft_os_cache_dir` in `src/c/loft_io.h`) fell back to the shared temp directory the same way.

## Cure

The fallback is now `<private temp dir>/loft`, where the private temp directory is `loft-<uid>` with mode `0700`, used only while it is a real directory owned by the user with no group or other bits, else a freshly created randomly named one (`platform::private_temp_dir()` in Rust, first on `main` in `e6d995a7af`, PR #2606). The C runtime's `cache_dir()` was moved onto the matching `loft_private_temp_dir` in `9e84211ef8`; until then the `--native` side still used the shared directory.

Fixed on `main` in `9e84211ef8` (PR #2657), first in daily build `9e84211ef8` (2026-11-26), release v2026.12.0.

## Tests that guard it

- `tests/p254_cache_poisoning.rs` — `private_temp_placement::cache_without_a_home_falls_back_to_a_directory_private_to_the_user` (Unix) — with `HOME` and `XDG_CACHE_HOME` unset and `loft-<uid>` absent, planted as an open directory, or planted as a link, a program printing `cache_dir()` on `--interpret` and `--native` must get `<private dir>/loft`, the private directory `0700` and owned by the user, never the plant, and every entry loft left in the temp directory private.
