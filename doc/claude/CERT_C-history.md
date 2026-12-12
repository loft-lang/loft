<!-- size-exempt: a record companion, read by anchor and grep (DOC_QUALITY § Maintainer docs 2) -->

<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# CERT_C-history.md — the readings behind the verdicts

The record behind [CERT_C.md](CERT_C.md).

## First reading, 2026-12-12

Measured on main `54e9fe880` plus a formatter-only diff (branch commit `aa5265b09`), Linux
x86_64.  The rule list: `rules.csv` of `github/codeql-coding-standards` at `3d08a04`, 120 rows
with standard `CERT-C` and obligation `Rule` (three more rows are recommendations).

### The probes

Each line is one small program, run on `--interpret` and on `--native`; the six marked *ship*
also on `--native --ship`.  The backends gave the same answer on every probe but the one on
descriptors.  Run-time values come from `len(args)` so nothing folds at compile time.

| Rule | The program does | Answer |
|---|---|---|
| `INT32-C` *ship* | `9223372036854775800 + n`, a product, a difference and a negation past the range | null, four times |
| `INT33-C` *ship* | `42 / z`, `42 % z`, `1.5 / 0.0` with `z == 0` | null, null, `inf`; printed plain, `42 / z` shows `null` |
| `INT34-C` *ship* | `1 << 64`, `1 << -1`, `256 >> 70`, `1 << 63` | null, four times (`1 << 63` is the null value itself) |
| `INT31-C` | `n as u8`, `n as i16`, and a literal storing wide values into `u8`, `i16`, `i32` fields | five errors: "narrowing cast … may not fit", "cannot implicitly narrow" |
| `FLP34-C`, `FLP36-C` *ship* | `1.0e30 as integer`; `0.0 / 0.0`; `9007199254740993 as float as integer`; `1.0e300 as single` | null; null; `9007199254740992`; `inf` |
| `FLP30-C` | `while x != 1.0 && n < 100 { x += 0.1; n += 1; }`; `while y < 1.0 { y += 0.1; c += 1; }` | 100 iterations (never equal); 11 |
| `FLP32-C` | `sqrt(-1.0)`, `log(0.0, 10.0)`, `acos(2.0)`, `pow(10.0, 400.0)`, `pow(2, 70)` | null, `-inf`, null, `inf`, null |
| `EXP33-C` | `n: integer;` with no value; a literal that omits fields | a parse error; `""`, an empty vector and `0`, with `omitted-field-zero` for the integer |
| `EXP34-C` *ship* | `p.x` and `p.name` where `p: P?` is null | `null`, `null`, no diagnostic |
| `ARR30-C` *ship* | `v[7]`, `v[-1]`, `v[-9]` and `v[7] = 99` on a vector of three; `t[9]` on a text of three | null, the last element, null, the vector unchanged, an empty text.  `--dev-soft-halt` names each but `v[-1]` |
| `MSC37-C` | a function `-> integer` whose last statement is an `if` without `else` | "expected integer, got void on return from block" |
| `EXP45-C` | `if x = 5 { … }` | "A condition needs a value, and this expression answers nothing" |
| `EXP46-C` | `t(z) & t(z + 1)` on booleans | "No matching operator '&' on 'boolean' and 'boolean'" |
| `EXP30-C` | `s(1) + s(2) * s(3)`, `three(s(4), s(5), s(6))`, `v[s(1)] = s(7)`, each `s` logging its argument | the log reads `1,2,3,4,5,6,1,7` |
| `EXP40-C` | a `const` local and a file-scope constant assigned | two errors |
| `ERR33-C` | `delete(…);` `move(…);` `f.write(…);` `sqrt(-1.0);` on paths that do not exist, each a whole statement | no diagnostic; the write prints "cannot create a file for writing … write skipped"; exit 0 |
| `ERR34-C` | `s as integer`; then `s as integer ?? -777`, an out-of-range literal `as integer?`, `"1e999" as float ?? -7.5` | `text-parse-may-fail`; `-777`, null, `inf` |
| `MEM30-C` | a link into a hash entry, then the entry removed; a link into a vector, then `clear()`; a link to a scalar element, then 5,000 appends; a link to a record element, then 5,000 appends and a write through it | three errors ("cannot remove from", "cannot overwrite", "cannot grow"); the record link still reaches `list[0]` |
| `DCL30-C` | a function answering a function value that captured its local counter, and one that captured a local vector | `41 42 30`: the captured locals live on |
| `CON43-C` | a `par` worker with a `&` parameter | "a par worker's inputs are read-only" |
| `FIO30-C`, `FIO47-C` | a text holding `{secret} %s %n` printed directly and through a hole; `"{n:zz}"` | printed as it is; "`zz` is not a format spec" |
| `FIO42-C` | 2,000 writes through a `File` made in the loop body, with 64 descriptors allowed | interpreter: all written.  `--native`: "Too many open files" at the 61st — [loft#2897](https://github.com/loft-lang/loft/issues/2897).  `content()`, `lines()`, `exists()` and `size` keep none on either backend |
| `DCL39-C` | 202 records in a hash, one removed, `store_persist_copy` to a file | the kept record's text is in the file; the removed record's is not |
| `DCL37-C`, `EXP35-C` | `fn OpAdd(…)`; `get(s).hp = 3` on a call's answer | `retired-operator-function`; `lost-write` |
| a `match` that misses a variant; a collection added to inside its own walk | — | "match on Color is not exhaustive"; "Cannot add elements to 'v' while it is being iterated" |

### The open rules counted in loft's own source

675 `.loft` files, 358,390 lines under `selfhost/`, `lib/`, `default/`, `tools/`.

| Pattern | Sites |
|---|---:|
| `ERR33-C`: a file call's answer discarded | 33 (`selfhost` 10, `lib` 12, `tools` 11) |
| `FLP30-C`: a `while` bounded by a float comparison | 5, each a normalising loop (`lib/loft_syntax/src/lex.loft`, `tools/audience-demo/projector.loft`) |
| a float compared with `==` or `!=` against a literal | 26 |
| `MSC41-C`: a secret-looking name bound to a text literal | 0 |
| `FIO45-C`: a call of `exists(` | 76 |
| `POS39-C`: `#format` set | 4 |

### The C runtime under the CERT checks

One unit emitted for a 15-line program: 41,039 lines, the program's own code from line 40,858.

`clang-tidy -checks='-*,cert-*'`, 1.3 seconds, 375 findings, all in the runtime:

| Check | Findings | On |
|---|---:|---|
| `cert-err33-c` | 366 | `fputs` 140, a runtime macro 74, `fprintf` 37, `snprintf` 35, `fflush` 19, `fclose` 16, `fputc` 14, `sprintf` 11, `fwrite` 10, and 10 more |
| `cert-err34-c` | 5 | `atoi`: two exponents in the number parser, three on the schema version line |
| `cert-dcl37-c` | 2 | `_POSIX_C_SOURCE`, `_XOPEN_SOURCE`, which a program must define |

The Clang static analyzer (`core`, `unix`, `security`, `deadcode`), 2 minutes 25 seconds, 15
findings, none read against the code yet:

| Check | Function | Says |
|---|---|---|
| `unix.Malloc` | `loft_keep_give` | attempt to free released memory |
| `core.NullDereference` | `loft_trie_refile` | field `keys` read through a null `d` |
| `core.BitwiseShift` | `loft_push_fixed` | right operand negative in a left shift (`1 << (sh - 1)`) |
| `core.UndefinedBinaryOperatorResult` ×2 | `loft_pg_plain_http_remote` | the left operand of `==` is a garbage value |
| `core.CallAndMessage` | `loft_eq_keyed` | a struct passed by value holds uninitialised data (`pad_`) |
| `core.NonNullParamChecker` ×3 | `loft_push_slow`, `loft_print`, `loft_case_clash` | a null pointer to `memcpy`, `memchr`, `memcmp` |
| `security.insecureAPI.strcpy` ×5 | `loft_h_trace_layout`, `loft_normalize`, `loft_case_clash` ×2, `loft_program_directory` | `strcpy` or `strcat` without a bound |
| `deadcode.DeadStores` | `loft_format_long` | a value stored at initialisation is never read |
