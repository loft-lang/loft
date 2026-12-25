# The port's next work, in order

One list for whoever works on the port, so a part can be taken at once.  A part is done when it
is pushed; take the parts in this order, and inside a part the rows in theirs.  Remove a row in
the commit that ends it.  The goal behind all of it is [README § The switch](README.md).

**Before you start:** merge `origin/integration-ready` (`python3 scripts/integration.py update`;
never a rebase); it fetches loft and the check tools of that branch ready built
([DEVELOPMENT.md § The integration branch](../../DEVELOPMENT.md#the-integration-branch)).  Where
this file is newer on the branch `tuxedo-merger`, that one counts:
`git fetch origin && git show origin/tuxedo-merger:doc/claude/plans/254-rust-out/PORT_WORK.md`.
How to read the results of its checks:
[LOFT_IN_LOFT_WORKFLOW.md](../../LOFT_IN_LOFT_WORKFLOW.md).

## Part 0 — Programs that Rust runs and loft in loft does not

Rust is right on both backends for each.  The first one answers wrong and says nothing, so it
comes before everything else.  Each ends with a suite cell: the suite does not guard them yet.

| Order | Program | Loft in loft |
|---|---|---|
| 1 | in a loop, `v = if i == 2 { if c { break; } else { null } } else { mk(2) }` with `v: Res?` | drops the `break`: null where Rust answers 2 |
| 2 | `q = &v; q = if c { q } else { mk(3) }` | refuses an `if` arm that is itself a link |
| 3 | `a[0]! = <value>` | refuses the target |

## Part 1 — The same C as Rust, byte for byte

[C_DIFFERENCES.md](C_DIFFERENCES.md) has each cause with its smallest program.  In this order:

| Order | Item there | Why here |
|---|---|---|
| 1 | 14, "a reference expected, a Void found" | a correct program is refused |
| 2 | 1, other hidden variables | the most programs |
| 3 | 2, a default argument that calls a method | one missing lookup |
| 4 | 3, dispatch on an enum with a text answer | one buffer more in Rust |
| 5 | 5, a removal through a field | reads the element twice |
| 6 | 6, `d += e + [len(d)]` on a return buffer | other statements, not only other names |
| 7 | 4, an index or a field read written another way | |
| 8 | 11, 12 and 13 | the same answer already, only the text differs |

One difference in the IR has no program with other C yet: the work variable of `param_install`
names no source (`q`) in its deps here and is hoisted; Rust does neither.  Take it with row 2.

Not part of this: item 8 (the table of type names, with the type numbers of @PLN253), items 9
and 10 (speed).  Item 7 (`--ship`) is built; it stays listed until the comparison has run in
that form.

The comparison of `a214a43c2b` had 237 of 3611 functions with other C.  The programs with the
most of them, to see what a cause is worth:

| Program | Functions that differ |
|---|---|
| `tests/scripts/164-view-field.loft` | 43 of 139 |
| `tests/scripts/a-decoded-value-is-read-at-its-position.loft` | 41 of 125, and 40 that only loft in loft writes |
| `tests/scripts/164-element-place.loft` | 33 of 97 |
| `tests/scripts/1990-a-nullable-result-that-joins-a-dense-leaf-returns-in-registers.loft` | 30 of 78 |
| `rules/binding/B-Scope/1700c-a-later-bind-splits-where-pass-one-cannot-type-the-ended-binding.loft` | 11 of 43 |
| `rules/ownership/O-Buffer/1618-a-returned-nullable-vector-local-is-delivered.loft` | 8 of 41 |
| `rules/calls/F-Default/1758-a-text-tuple-default-answers-what-its-argument-would.loft` | 8 of 45 |

```bash
scripts/emit_compare.py --out DIR PROG.loft               # emit-c; DIR/<nr>-<program>.diff
scripts/emit_compare.py --form run --out DIR PROG.loft    # the C that a run compiles
```

**Done when** both forms say "same" for the programs of a row, and the program that showed the
cause runs with the same answer on both of the port's backends.

## Part 2 — The port's interpreter reports a defect when it is asked to

A condition of the switch (S7, R21).

What a run says today, on six programs broken with Part 9's patch: a double free stops all four
backends, no switch needed.  A use after free is named by the Rust on both backends under
`LOFT_STRICT_STORES`, in three of the six, and by the port on neither.  Its interpreter does not
read the switches.  Its C has the checks, as build flags, and the wrapper the port is run with,
`selfhost/bench/lil_loft.py`, calls the C compiler without them.  The command line in loft passes
them (`selfhost/src/lil_c_driver.loft:110-115`; read, not run), so that half ends with P2.

A program armed with `LOFT_STRICT_STORES=1` or `LOFT_POISON=1` is an ordinary run on the port's
interpreter: with a cure switched off on purpose, Rust on both backends and the port's C report
the defect, and the port's interpreter passes.  Of 102 programs that arm a switch, 67 therefore
prove nothing there.

| Switch | Program | Cure to switch off, to see the report |
|---|---|---|
| `LOFT_STRICT_STORES=1` | `rules/closures/L-CapOne/2363-an-owner-slot-passes-its-store-to-the-record-that-outlives-it.loft` | `LOFT_NO_OWNER_WITNESS=1` |
| `LOFT_STRICT_STORES=1` | `rules/heap/H-Free/a-block-read-inline-as-an-argument-frees-the-record-its-tail-made.loft` | `LOFT_NO_BLOCK_TAIL_LIFT=1` |
| `LOFT_STRICT_STORES=1` | `rules/closures/L-CapOwn/2873-a-closure-in-an-enum-payload-is-released-with-its-variant.loft` | `LOFT_NO_VARIANT_RELEASES_MEMBERS=1` |
| `LOFT_POISON=1` | `rules/ownership/O-Witness/2699-a-coalesce-temp-in-a-loop-hands-its-store-to-the-witness.loft` | `LOFT_NO_NCC_WITNESS_HANDOVER=1` |
| `LOFT_POISON=1` | `rules/closures/L-CapOwn/a-fn-field-rewritten-in-its-own-frame-over-one-store-releases-it-once.loft` | `LOFT_NO_EXIT_CAPTURE_HANDOVER=1` |

**Done when** each row fails on the port's interpreter with the cure off and passes with it on,
with and without the switch.  Then run every armed program there: a new red is a real defect of
the port that nothing showed before.  Send that list, also when it is long.

## Part 3 — The test runner does what the Rust wrappers do

[runner-handoff.md](runner-handoff.md) has the seven features and the 31 Rust tests that wait on
them.  Feature 1 is mostly Part 2.  Then 4 (an expected output), 3 (one file run several ways),
2 (a leak of a text buffer), 5, 6 and 7.

**Done when** the equivalent of a row fails on a build with its defect.  Mark the row in
[test-ledger-closed.tsv](test-ledger-closed.tsv).

## Part 4 — Programs the port accepts or answers wrong

Found while reading what the port owes ([@PLN246](../246-port-rule-citations/README.md)), and run
again on a build of `tuxedo-merger` @ `61df71c2`: Rust refuses each of these, the port does not.  `main` @ `f5688e67f3` has all six, on both of the
port's backends, so each is filed.
The probes are under `../246-port-rule-citations/probes/`.

| Order | Program | Rust | The port |
|---|---|---|---|
| 1 | loft-lang/loft#3033, `owed-probes/b0_19_brace.loft` — `println("a } b")` | `format-unescaped-brace` | prints `a b`, exit 0: the brace and a space are gone |
| 2 | loft-lang/loft#3034, `owed-probes/b1_9_tuple_vec.loft` — `"{v}"` of a vector of tuples | `Cannot format type … it reaches the tuple` (`@FR-F-Render`) | prints `[{_0:1,_1:"a"},…]`, exit 0 |
| 3 | loft-lang/loft#3035, `owed7/lrec_int.loft` — a cursor sub-rule that calls itself first | `sub-rule … is left-recursive` (`@FR-P-Rule`) | accepted; the program runs |
| 4 | loft-lang/loft#3036, `owed-probes/b0_18_bang.loft` — `b = a !;` | `Expect token ;` | accepted, prints `5` |
| 5 | loft-lang/loft#3037, `owed-probes/b2_8b_deep.loft` — a chain of 3,000 `+` | `expression nesting too deep: more than 300 levels` | exit 245, nothing printed.  At 310 terms the port now refuses as Rust does |
| 6 | loft-lang/loft#3037, `owed-probes/b3_12_depth.loft` — 1,200 nested `[` | the same refusal | `call stack overflow` inside its own parser (`vector_lit`) |

Rows 5 and 6 are one cause: the depth is counted on the operator chain and not where the parser
descends.  Two findings of the same reading are cured since: the write to an out-of-line tuple
member that cleared its neighbour (`owed7/c182.loft`) and the cursor walk over one
(`owed-probes/b0_7_walk.loft`) answer as Rust does.

The issues are the port's: claim each with `python3 scripts/claim.py take N` when you start on it,
and put `Fixes #N` in its commit.

**Done when** each program is refused with Rust's text on both of the port's backends, and its
register line under `selfhost/citations/` is a carry.

## Part 5 — The port's package tool does what it says

From the ledger of the tests inside `src/` ([README § The registry and
installing](README.md#the-registry-and-installing)): `selfhost/src/lil_registry.loft` and
`lil_project.loft` against the Rust tool.  These are the faults that are the port's own, in
order; the unported rest (the resolver, advisories, self-update, the manifest's other tables)
is P2's and P4's work and has its rows in [src-ledger.tsv](src-ledger.tsv).  Read in the
source, none run.

| Order | Fault | Where | Checked |
|---|---|---|---|
| 1 | No signature is verified: `--allow-unsigned` is taken and ignored, and the sha256 that is compared comes from the index nobody checked | `run_install` | in the source |
| 2 | The file hash falls back, in silence, to an FNV hash of the text when neither `sha256sum` nor `shasum` runs, and is still called sha256; it verifies downloads and `verify-self` | `sha256_of_file` | in the source |
| 3 | `loft pin` writes `<script>.loft.lock` — `s.loft.loft.lock` — and the port's resolver reads `s.loft.lock`: a pin governs nothing | `run_pin`; `governing_lock` in `el_def_package.loft` | in the source |
| 4 | With `LOFT_HOME` set the installer writes `$LOFT_HOME/registry` and the compiler reads `$LOFT_HOME/.loft/registry`: what the port installs it does not find | `user_loft_home`; `home_dir` in `el_def_package.loft` | in the source |
| 5 | A version is taken from a `latest` field the index does not have; yanked, deprecated and prerelease marks are not read; `--allow-stale` and `--allow-prerelease` do nothing | `run_install` | the field and the flags in the source |
| 6 | `self-update` prints a fixed line and answers 0; `audit` prints "0 advisories" and reads no feed | `lil_registry.loft` | `self-update` in the source |
| 7 | The index and the lock are written in place, so a reader can meet half a file; a lock of a newer schema is read and appended to | `ensure_cached_index`, `write_lock_entry` | read by the ledger's pass |
| 8 | A manifest: `version` read only under `[package]`; a missing name becomes `main`, so the refusals of a nameless package cannot fire; an inline table with two fields is cut from the first quote to the last | `read_project_manifest` | read by the ledger's pass |

**Done when** each row has a test that needs no Rust and goes red on the fault, and the row of
that test in `src-ledger-judged.tsv` reads `made` with its name.

## Part 6 — Refusals the port does not give: the sandbox and the lexer

From the ledger of the tests inside `src/` ([README § The compiler
front](README.md#the-compiler-front)).  Each program is in `probes/src-ledger/`; the Rust
refuses it, the port runs it.  Run on the builds of this tree, not on `main`.

| Order | Program | The Rust says | The port |
|---|---|---|---|
| 1 | `sandbox_totality.loft`, with the `loft.toml` beside it | `sandboxed code rejected — 2 admission violation(s)` | the loop warning, then `ran 3 0` |
| 2 | `lex_big_integer.loft` | `Problem parsing number` | prints `0` |
| 3 | `lex_suffix.loft` | `` `ea` is not a numeric suffix `` | prints `1.12` |
| 4 | `lex_escape.loft` | `Unknown escape sequence` | prints `1?2` |

Read beside row 1 and not run: the profile's limits are parsed in `selfhost/src/sandbox.loft`
and never used; a sandbox may allow-list its own library; no refusal of a symbol of an
external native package; `index/stdlib_ungated.txt` has no reader outside `src/`.  Rows 2 to 4
are in `src/c/loft_lex.h`, which puts no `Bad` token for them.

**Done when** each program is refused with the Rust's words and is a cell that needs no Rust.

## Part 7 — What only the Rust produces, and one path the port reads otherwise

From the ledger of the tests inside `src/` ([README § The C writer, JSON, file access and the
IR readers](README.md#the-c-writer-json-file-access-and-the-ir-readers)).

| Order | What | State |
|---|---|---|
| 1 | A source path with a backslash on a host where it is a name: `probes/src-ledger/backslash.sh` makes `weird\name.loft` and `weird/name.loft`; the Rust runs the first, the port the second | run on the builds of this tree |
| 2 | The TLS sources: the port is handed ready `tls_lines` that `src/c/mod.rs` fills; nothing else lists the BearSSL files or builds the archive | read |
| 3 | The wide ledger: `scripts/wide_ledger.py` and its Makefile targets read `LOFT_WIDE_LEDGER` output of the Rust binary | read |
| 4 | The `.loft` tests in `selfhost/tests/` are run by `tests/selfhost.rs` alone | the callers searched |
| 5 | Splitting into units leaves the two heading comments of the link directives behind, where the Rust takes them along (`cgen_units.loft`) | read |
| 6 | The steer away from a `#superseded` function goes by bare name over the entry file and one fixed name; one declared in a library is not steered (`post_scope_lints.loft`) | read |
| 7 | A JSON number of more than 399 bytes is cut before it is read (`loft_jp_scan_number`) | read |

**Done when** row 1 refuses the path (R18: `\` is an error on every host) and has a
cell, rows 2 to 4 have a producer or a runner that needs no Rust, and rows 5 to 7 are probed.

## Part 8 — The tool's safeguards the port does not have

From the last tranches of the ledger of the tests inside `src/` ([README § The rest of the
tool](README.md#the-rest-of-the-tool)).  The security rows first.  "In the source" means the
line was read here; the rest is the ledger pass's reading; none was run.

| Order | Fault | Where | Checked |
|---|---|---|---|
| 1 | A cached native binary is run on `exists && is_file`: no refusal of one that is group-writable, a link or setuid | `lil_c_driver.loft` | in the source |
| 2 | `verify-self` checks no path escape, no file added to `default/`, no signed index, and reads the `combined` trailer as a file | `run_verify_self` in `lil_registry.loft` | read |
| 3 | The `#c` check carries arity only: no refusal of a record, nullable or float parameter or a return mismatch; `long` is 64 bits and `char` signed on every target | `el_definitions.loft`, `cgen_clibs.loft` | read |
| 4 | A package name is joined into paths as written: no refusal of `..`, `/` or `\` | `lil_project.loft`, `lil_registry.loft` | read |
| 5 | A sandbox path selector matches three shapes only; `**/x.loft`, `?` and a bare `*.loft` designate nothing | `path_selector_matches` in `sandbox.loft` | read |
| 6 | The standard library's image is named by the version alone; an edited `default/` answers from the old image | `lil_cli.loft` | in the source |
| 7 | A C shim is taken by its date, with no key over its source and headers | `lil_c_driver.loft` | read |
| 8 | The operator table is not compared with the standard library at load; an operator added mid-list shifts every later one | `lib/loft_vm` | read |
| 9 | `--migrate-long` is three text replaces: inside strings and comments, with no word boundary | `migrate_one_source` in `lil_intel.loft` | in the source |
| 10 | A path with more `..` than it has directories resolves to a file at the root | `per_file::found_file` | read |
| 11 | The store-records checker has no keyed re-mint rule | `store_records*.loft` | read |
| 12 | The image gate cuts the facts off before comparing, and the sidecar's byte order is a constant | `loft_image_gate_text` in `src/c/loft_image.h`; `sidecars.loft` | read |
| 13 | One GET and no retry on 502, 503, 504; a child never waited for stays in a table of 256 | `src/c/loft_net.h`, `loft_process.h` | read |

Stand-ins that answer success: `debug`, `develop`, `compat check`, `cache prune`,
`self-update`, `audit`.  Their rows are in [src-ledger.tsv](src-ledger.tsv).

**Done when** each row has a test that needs no Rust and goes red on the fault.

## Part 9 — The lifetime report finds what the Rust's finds, and the inspector shows it

A condition of the switch (S7, R21).  Both compilers have the report, `LOFT_LIFETIME_CHECK=-`.

1. **The same faults** — holds, measured on `406ea2f6` with the patch: the
   port reports the 40 and is quiet at the 88, as the Rust is.  [plant.patch](probes/planted-free/plant.patch) adds a switch to both
   compilers, in a scratch copy and never in a commit: `LOFT_SABOTAGE_PLAIN_FREE=<function>` makes each
   guarded free of that function a plain one.  [sites.tsv](probes/planted-free/sites.tsv) has
   128 places and what the Rust's checker says at each: `reported` for 40, `quiet` for 88.
   A quiet place is not always a miss: the plain free often harms nothing.
2. **The rule the port lacks**: a re-mint through a key that ends the record the caller's store
   held (`src/store_records/call.rs`, `shapes.rs`; off with `LOFT_RECORDS_NO_KEYED_REMINT_ENDS`).
3. **The inspector.**  `introspect --show-ownership` prints the report's lines for the function
   it shows.  The Rust gets this first; the port follows.

**Done when** item 1 still reads so, the port has a test for each of the 15 rows of
`use_analysis.rs`, and both compilers' inspectors show the lines.

## What others have in hand

Do not take these up: the type numbers and a file compiled alone (@PLN253) — with it the nine
programs of [per-file-handoff.md](../246-port-rule-citations/per-file-handoff.md), where a callee
placed from a header is trusted as a native: all nine still go wrong on `61df71c2` — the time of
`lil_elab` and `lil_middle`, the constant vectors and `inline`, the `--ship` form of
`emit_compare.py`, and the store that
`rules/ownership/O-Complete/a-place-answer-discharged-with-a-default-owns-nothing.loft` leaks on
the port's interpreter.

**Files to leave alone until loft#3021 is joined** (a bind that copies the element or field it
names; both halves are being changed).  In `selfhost/src/`: `scope_copy_events` and
`scope_view_places` (both new), `scope_view_walk`, `scope_call_writes`, `scope_value_struct`,
`scope_placed_facts`, `scope_phase`, `scope_fn`, `scope_par_writes`, `scope_check`,
`scope_const_fn`, `scope_scan`, `scope_reshape_refusals`, `scope_capture_builds`,
`scope_capture_adoption`, `el_walk_places`, `ir_gen_inline`, `ir_elem_pairs`,
`post_scope_lints`, `header_write`.  A row that needs one of them waits: take the next one and
name the row and the file in the commit message.

## How to hand it over

One push per row or per few rows, each with the C comparison of its programs in the commit text
and `Contract: settled — …` or `strained — …`.  Say which commit is finished; only a commit
named finished is joined.
