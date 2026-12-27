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
| 11 | In a release build the C runtime does not check a record number or a block copy against the store; Rust stops with "Store access out of bounds". | Only in checking builds, until its cost is measured |
| 23 | One call too many in a production run: @C66 says such a run never aborts, but the refused call has no answer.  The interpreter went on with whatever stood on the stack (loft#3146). | Logged, then the run ends, on every road |
| 24 | A field, a return and a `??` declared `boolean`: Rust takes a number, a text, an enum or a record there and asks whether it is one; through a `&` link and in a tuple it refuses.  Loft in loft refuses in a field (loft#3162 is the tuple). | Refused everywhere: `as boolean` says it |

## Tool and release

| # | Question | Proposed |
|---|---|---|
| 12 | How is loft in loft stamped with its day?  It calls itself `2026.12.0` where Rust answers `2026.12.20261225`; until then a floor that names a day in its own month counts as met. | The release script writes the day in one constant |
| 13 | `loft package` compresses with its own compressor, so the registry's repack check does not match a package packed by Rust. | Compare the unpacked tar |
| 14 | The stale-release check of `registry_maintain.sh` never fires: Rust ignores the directory after `--tarball-only`. | The script is corrected |
| 15 | The prebuilt `loft_auto_*` files of a release serve only libraries compiled by Rust. | Dropped from Rust first, by its own ruling (R20) |
| 16 | Every registry command checks a 9 MB index in loft: about 1 s of SHA-512. | A digest in the C runtime |
| 17 | The standard library's `move` refuses a destination that exists, so a file cannot be replaced in one step. | A `replace` beside it |
| 25 | A program cannot ask where a symbolic link leads, so the port names a dependency reached through one by the link, where Rust names it by the file. | A `real_path` beside `is_symlink`; until then only a kept build state is made anew |
| 18 | `delete`, `rmdir` and `move` still look for a second spelling, which a suite cell pins (R19). | Left as it is |
| 19 | `scripts/claim.py` uses GraphQL, which a cloud session is refused. | The script uses REST |

## Of this plan's paperwork

| # | Question |
|---|---|
| 20 | May the issue of @PLN246 be closed? |
| 21 | May the tracker issue of this plan be brought up to R17–R22 and S7? |
| 22 | @C136's number against the C reference: waits for the owner's table on the separate machine. |
