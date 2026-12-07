# `tools/viewer` served arbitrary filesystem paths and stdlib lacked a root-containment path helper

## What was wrong

The local documentation viewer (`tools/viewer`) passed URL request paths directly to `file(...)`, allowing requests such as `/raw//etc/hosts` or `..` segments to read files outside the project directory, and the standard library had no helper to resolve a relative path safely under a root directory.

## Who could reach it and how

A web page probing the local viewer port (where reachable) or another user reaching an exposed viewer instance.

## Cause in the code

`tools/viewer/src/main.loft` concatenated or forwarded raw URL path segments to `file()`, and `default/02_files.loft` provided no lexical/canonical root-containment check.

## Cure

`default/02_files.loft` adds `path_inside(root, path)` (`@FR-Path-Inside`, specified in `doc/claude/formal/paths.md`), which resolves `path` relative to `root` and returns `null` whenever `..`, leading slashes, drive prefixes, NUL bytes, or symlinks escape `root`. `tools/viewer/src/main.loft` routes every `/raw/`, `/file/`, and `/tree/` lookup through `path_inside`, answering `403` when outside the project root.

Fixed in `loft` commit `05481eed9c` (PR #2604, merging `2a7b262ec6` and `0a73428d6b`), first installable from the `2026-11-21` daily build of `05481eed9c` (end-to-end viewer route test added on `main` in `9e84211ef8`).

## Tests that guard it

- `tests/path_inside.rs` — `a_path_from_elsewhere_stays_inside_its_root` (16 traversal, absolute, NUL, and symlink escape cases on both backends).
- `tests/viewer_markdown.rs` — `the_viewer_serves_only_paths_under_the_project_root`.
