# `loft self-update` re-read its verified archive through a predictable `/tmp` path

## What was wrong

`loft self-update` verified the SHA-256 of a downloaded release archive in memory, wrote the archive to `/tmp/loft-self-update-<version>-<pid>` using `create_dir_all`, and then re-opened the archive from disk to unpack and install it.

## Who could reach it and how

Another local user on a shared multi-user Unix machine could pre-create `/tmp/loft-self-update-<version>-<pid>` or swap files inside it between the hash check and extraction; if `loft self-update` was invoked under `sudo`, that race crossed into root.

## Cause in the code

`src/self_update.rs` and `src/main.rs` staged the archive under `std::env::temp_dir()` using a deterministic name derived from version and process ID, did not require exclusive creation or `0700` permissions on the staging directory, and unpacked from the re-opened file path rather than the verified in-memory slice.

## Cure

`src/self_update.rs` now unpacks directly from the verified in-memory byte slice into an exclusively created staging directory (`create_dir` with mode `0700` on Unix and a random suffix, failing closed if the path already exists) located beside the target installation directory when writable.

Fixed in `loft` commit `99ec82dc5b` (PR #2602, merging `0b55d4f306` and `f80473b139`), first installable from the `2026-11-20` daily build of `99ec82dc5b`.

## Tests that guard it

- `src/self_update.rs` — `a_bundle_whose_hash_the_index_does_not_name_is_never_unpacked`, `a_zip_entry_that_escapes_the_staging_directory_lands_nowhere`, `a_bundle_listing_an_escaping_path_is_refused`, and `a_bundle_listing_an_absolute_path_is_refused`.
