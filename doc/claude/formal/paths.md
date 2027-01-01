<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# formal/paths.md — what a path means to a loft program (strict)

**Catalogue:** @F40 (file & directory I/O), @PLN184 (loft fully functional on Windows).

> **Rules then deviations** (see [README](README.md)).  A loft program reaches the file system
> only through the stdlib's path-taking functions (`file`, `exists`, `list_dir`, `write_bytes`,
> `delete`, `move`, `mkdir*`, `rmdir`, the `store_*` loaders) and is handed paths back by a few
> (`temp_dir`, `cache_dir`, `files`, `path_sep`).  The rules make one program answer the same on
> every platform: what one platform cannot do, no platform does.

## The model in one line

A loft path is names separated by `/` (or `\`, read as `/`); a name means exactly its spelling; a path no platform could
hold is refused everywhere; a path loft hands out is in that same form.

## Rules

```
  (Path-Sep)    A path a program HANDS loft may separate with `/` or `\` on every platform —
                a Windows user's `C:\data\x.txt` argument works, and means the same on Linux
                (no name may hold a `\`, by Path-Name, so nothing is lost).  A path loft GIVES
                a program (`temp_dir`, `cache_dir`, `files()`'s paths) uses `/` only and carries
                no trailing separator; `path_sep()` answers '/'.  On Windows an absolute path is
                handed out as `C:/…`.

  (Path-Name)   A name that is illegal on ANY platform is refused on EVERY platform:
                a control character or one of  < > : " \ | ? * ,  a device name CON PRN AUX NUL
                COM1–COM9 LPT1–LPT9, also with a raised ¹ ² ³ for the digit (any case, with or
                without an extension, and with spaces before its dot), or a name ending
                in `.` or a space (`.` and `..` themselves are names of the walk, not refused).
                The one `:` allowed is a drive prefix `C:` leading an absolute path.

  (Path-Utf8)   A name loft text cannot spell — bytes that are not UTF-8 on Linux, an unpaired
                UTF-16 half on Windows — is refused on every platform.  A listing (`files()`,
                `list_dir`) still shows the entry, spelled with U+FFFD for what cannot be
                spelled, and one log line names the directory that holds it.  No operation
                reaches such an entry: a spelling that names an entry only through that U+FFFD
                — the listed one, or the one two such names collapse to — reads as missing and
                is refused for creating, as Path-Case refuses a second spelling.  A name that IS spelled
                with U+FFFD on disk is its own exact spelling and is not refused.  What else
                the host hands a program as text (an argument, an environment variable, the
                directories loft gives) is spelled the same way, never null and never a stop;
                a file, a directory or a name loft itself is asked for in such bytes is
                refused by the command line, naming the argument.

  (Path-Case)   A name means exactly its spelling.  No operation creates a name that matches an
                entry of its directory only when case is ignored, so `b.txt` and `B.txt` are
                never one file on one platform and two on another.  Asked for or read, such a
                spelling names nothing: it is missing, as any other absent name is.  Where the
                file system folds case loft looks for it and says so on the log line of
                Path-Refuse; where it keeps case apart the read simply finds no file.  `delete`,
                `rmdir` and a `move` from it answer FileResult.Other, touching nothing.

  (Path-Inside) loft opens the path it is given: no operation holds a path to a directory,
                and `..` and an absolute path mean what they say (a check on the path's text
                is not a boundary, and a refusal there reads as a missing file).  A program
                that takes a path from elsewhere asks: `path_inside(root, path)` answers the path
                under `root`, read by these rules — both separators, `.`, `..` — or null
                when it leaves `root`, is absolute, or names a drive.  Null is OUTSIDE, an
                answer of its own and not Path-Refuse's.  A link inside `root` is followed.

  (Path-Refuse) A refused path is the operation's own failure answer — `exists` false,
                `list_dir` / `content` / `read_bytes` null, `write` / `delete` / `move` /
                `mkdir` FileResult.Other — and one log line naming the path and the rule.
                Never a runtime error (@C80).
```

**In words.**  loft programs are meant to run unchanged wherever loft runs.  A path is the one
place the host leaks in by default: Windows has a second separator, refuses names Linux allows,
and folds case.  Each rule picks the answer that is possible on every platform, so a program
that works on Linux works on Windows, and one that fails, fails the same way.

*Anchors:* `Stores::resolve_path` (`src/database/mod.rs`) — the one home every path-taking
operation of both backends routes through — and `file_access::program_path`
(`src/file_access/mod.rs`); `tests/scripts/a-program-cannot-tell-which-platform-it-runs-on.loft`,
and for Path-Utf8 `file_access::read_dir`, `PathText::from_os` and
`tests/windows_rules.rs::a_name_that_is_not_text_is_listed_and_never_reached`; for Path-Inside
`inside` (`default/02_files.loft`) and
`tests/path_inside.rs`.

## Deviations

**OPEN: 0.**  The five this chapter has opened — the Windows separator and directories,
names one platform takes and another refuses, case folding, `\` meaning two things, and a name
that is not text — are closed; the record is in [paths-history.md](paths-history.md).
