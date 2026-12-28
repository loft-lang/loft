# The work of `cloud-no-rust`

How to work, offer and claim: [README.md](README.md).

The owner's rule behind this list: loft in loft is the whole of the Rust version, or better.  It drops nothing
by itself.  A feature goes only when it is unstable in the Rust version too, and then it leaves the Rust first.

Your offer of the ledger, #3353 and #3002 is merged, and the cells you wrote under `cells/rules/` stand in the
language suite now; merge `tuxedo-merger` before you go on.  What you finish next needs a `Ready-to-merge:` line of its own.

| Order | Work | Done when |
|---|---|---|
| first | **A red of the joined version, from #3359**: `src/c/loft_json.h` names a plain `int64_t` or `double` on 35 lines, 26 are allowed (`tests/width32.rs`).  Use `loft_word` and `loft_fword` for what is 64 bits in every build, `loft_int` and `loft_float` for a loft value | `cargo test --test width32` passes and the cell of #3359 too |
| 1 | **The ledger**: verify each row of `src-ledger.tsv` and bring it to the state of today.  First the rows marked `leaves`, and what the Rust does without a row: [PORT_WORK Part 13, 12](../plans/254-rust-out/PORT_WORK.md#12-the-ledger-says-what-is-there-today) | as that part says |
| 2 | **#3359, decided by the owner**: a JSON number that does not fit keeps its digits and is written back unchanged | as the issue says |
| 3 | What the ledger shows as `made` in Parts 5 to 8 of [PORT_WORK](../plans/254-rust-out/PORT_WORK.md) | its rows are `covered` |

Cells that you cannot push to `loft-suite`: `doc/claude/plans/254-rust-out/cells/rules/<chapter>/<Rule>/`.

Leave alone: the test lists in `tests/selfhost.rs`, the debugger and the profiler (`tuxedo-porter`).
