---
render_with_liquid: false
---
# Questions for the owner — @PLN254

What the preparation found and does not decide itself.  Each has the answer that is worked
to until it is ruled, so nothing waits on one unless it says so.  A ruling goes to
[README.md](README.md) as an `R<n>` and its row leaves here.

## These hold work up

| # | Question | Worked to until ruled |
|---|---|---|
| 1 | How fast is loft in loft to be for the switch (S6)?  Proposed: the check of a pull request in 45 minutes with no more machine time than the 136–180 minutes of today; for the cut, an empty program in 0.3 s and one of 419 lines in 1 s. | The largest gaps against Rust first (R14) |
| 2 | May a branch be made in `loft-lang/loft-suite`?  New rule cells, and R18's change of the `Path-Sep` cell, are pinned from there. | The tests stay in `tests/scripts` |
| 3 | What does a write through `place!` mean?  With `n` null, `r.n! += 1` stores 1 with Rust and stays null without the mark; on a local it is "Not implemented operation". | Not touched; a halt is proposed, as `!` says "this is there" |
| 4 | How is a running program told that its path holds a `\` (R18)?  A log line and the operation's own failure answer, or a halt? | The log line and the failure answer, as for every other refused path (`@FR-Path-Refuse`) |

## Where the two compilers differ, or both are wrong

| # | Question | Proposed |
|---|---|---|
| 5 | `--migrate-long`: loft in loft rewrites `long` inside a text's `{ … }` and leaves nested texts; Rust does the reverse. | Rust follows |
| 6 | In 176 of 684 error programs only the column differs: loft in loft points at the start of the wrong word, Rust at where its reader stood, often after it. | Loft in loft keeps its place where it is the better one |
| 7 | Diagnostics of loft in loft carried no fixes. | Done: ported (Part 8 row 5) |
| 8 | A stored image whose field changed between `integer` and `integer?` is read raw by both. | The layout gate refuses it |
| 9 | Done: the sandbox's memory rule missed a text grown by formatting (`t += "{i}"`) in both. | Cured in both |
| 10 | `json_parse("-9223372036854775808")` answers a `JInteger` whose value is null, in both. | A float, as `9223372036854775808` gives |
| 11 | In a release build the C runtime does not check a record number or a block copy against the store; Rust stops with "Store access out of bounds". | Only in checking builds: `LOFT_STRICT_STORES` has it now (`src/c/tests/strict.c`).  Measured at the one place most reads and writes go through, it would take 7 to 20 % more instructions in every program (`bench/` 16 +7 %, 15 +15 %, 21 +19 %, 23 +20 %) |
| 23 | One call too many in a production run: @C66 says such a run never aborts, but the refused call has no answer.  The interpreter went on with whatever stood on the stack (loft#3146). | Logged, then the run ends, on every road |
| 24 | A field, a return and a `??` declared `boolean`: Rust takes a number, a text, an enum or a record there and asks whether it is one; through a `&` link and in a tuple it refuses.  Loft in loft refuses in a field (loft#3162 is the tuple). | Refused everywhere: `as boolean` says it |

## Tool and release

| # | Question | Proposed |
|---|---|---|
| 12 | How is loft in loft stamped with its day?  It calls itself `2026.12.0` where Rust answers `2026.12.20261225`; until then a floor that names a day in its own month counts as met. | The release script writes the day in one constant |
| 13 | `loft package` compresses with its own compressor, so the registry's repack check does not match a package packed by Rust. | Compare the unpacked tar |
| 14 | The stale-release check of `registry_maintain.sh` never fires: Rust ignores the directory after `--tarball-only`. | The script is corrected |
| 15 | The prebuilt `loft_auto_*` files of a release serve only libraries compiled by Rust. | What they give a user, a program that starts without a compiler, loft in loft gives as well (R20); then the Rust ones have no reader |
| 16 | Every registry command checks a 9 MB index in loft: about 1 s of SHA-512. | A digest in the C runtime |
| 17 | The standard library's `move` refuses a destination that exists, so a file cannot be replaced in one step. | A `replace` beside it |
| 25 | A program cannot ask where a symbolic link leads, so the port names a dependency reached through one by the link, where Rust names it by the file. | A `real_path` beside `is_symlink`; until then only a kept build state is made anew |
| 26 | Of the profiler, three parts are not ported: `LOFT_OP_NGRAMS` (which operators follow each other), the bytes copied in `LOFT_OP_CENSUS`, and `LOFT_NET_PROFILE`. The first two chose the Rust interpreter's fused operators. **Decided**: all three ported, no debugging feature is lost ([PORT_WORK](PORT_WORK.md#11-every-debugging-feature-on-every-platform)) |
| 27 | An Android or Tanmatsu app carries the project's `loft.toml`, in both compilers: the runtime's logger names that file, and a file the C names is packed.  It holds the key's name and where its password is read, never the password. | Left out unless the program names it |
| 28 | The debugger steps back by keeping a copy of the process at each stop (`fork`); Windows has no such call. The Rust copies its own memory on every platform. **Decided**: offered on every platform, by keeping only what each step changed ([PORT_WORK](PORT_WORK.md#11-every-debugging-feature-on-every-platform)) |
| 29 | An editor starts `loft-lsp` and `loft-dap`; the port has `loft lsp` and `loft dap`. | Two small launchers installed beside `loft` |
| 30 | An installed loft in loft needs the C runtime's sources and `index/features.json` beside `default/`. | `make install` puts both in `share/loft` |
| 31 | A `[sandbox]` list over several lines is refused, by both compilers now, though every other list of a `loft.toml` may be written so (loft#3175). | Left as it is: it is safe and says how to write it. Reading such a list is a small change in both |
| 32 | A library may ask for a process of its own, or another machine (`[library] placement`, `PLACEMENT.md`; 3,010 lines of Rust in `src/lib_placement/`). Loft in loft runs every library inside, as the Rust does on Windows and under `--native`. | `LOFT_REQUIRE_PLACEMENT` refuses that and names the library; without it the program runs without the isolation. Written again before the Rust goes, or dropped from the Rust first? |
| 33 | 285 switches of the Rust put a cure off, so that a test can show the fault once more, or an improvement, to compare speed. Loft in loft has few of them. | They leave with the Rust: a guard says which commit it was red at, and an improvement is compared between two builds. One that a released page of the manual names stays |
| 18 | `delete`, `rmdir` and `move` still look for a second spelling, which a suite cell pins (R19). | Left as it is |
| 19 | `scripts/claim.py` uses GraphQL, which a cloud session is refused. | The script uses REST |

## Of this plan's paperwork

| # | Question |
|---|---|
| 20 | May the issue of @PLN246 be closed? |
| 21 | May the tracker issue of this plan be brought up to R17–R22 and S7? |
| 22 | @C136's number against the C reference: waits for the owner's table on the separate machine. |
