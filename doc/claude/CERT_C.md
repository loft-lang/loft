<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# CERT_C.md — the CERT C rules against loft

This page answers one question: which rules of the SEI CERT C Coding Standard still bind
someone who writes loft, and what checks each one.  It covers the standard's 120 rules, not its
recommendations.  The rule list is the standard's; it was read from the `rules.csv` table of
`github/codeql-coding-standards`, which carries every rule's id and title.

loft's own software is written in three languages, and the rules meet each differently:

| Surface | How much of CERT C applies | Checked today by |
|---|---|---|
| loft source (programs, libraries, loft in loft) | 41 of 120 rules have something to apply to; 12 of those are left to the programmer | the compiler, and nothing for the 12 |
| the C runtime (`src/c/*.h`) and the C that `--native` writes | all of it — this is C | warnings held at zero, sanitizer sweeps; no CERT checker |
| the Rust compiler | none — it is not C | clippy and the Rust compiler |

## The verdict on each rule, for loft source

| Verdict | Rules | Meaning |
|---|---:|---|
| **gone** | 79 | loft has nothing the rule can apply to |
| **held** | 20 | the hazard exists and the compiler, the runtime or a library refuses it |
| **defined** | 9 | the hazard exists; where C leaves the result undefined, loft gives one answer, the same on every backend |
| **open** | 12 | the rule binds a loft programmer as it binds a C programmer, and nothing checks it |

A verdict of "held" or "defined" is a claim with a check behind it, named in its row.  The
probe programs that gave the answers below are in
[CERT_C-history.md](CERT_C-history.md).

### Open — the programmer's to keep

| Rule | What it asks | In loft |
|---|---|---|
| `ERR33-C`, `POS54-C` | detect and handle a library call's failure | A file call answers a `FileResult` or a `boolean`, and a statement that discards it compiles without a word: `delete(p);`, `f.write(t);`.  A failed write prints a line and the program continues. |
| `FLP30-C` | no floating-point loop counter | `while x != 1.0 { x += 0.1; }` compiles and never ends; `while y < 1.0 { y += 0.1; }` runs 11 times, not 10. |
| `FLP36-C` | keep precision converting an integer to floating point | `9007199254740993 as float` gives `9007199254740992`, silently. <!-- doc-lint: ok --> |
| `FIO45-C`, `POS35-C` | no check-then-use race on a file | `if exists(p) { … file(p) … }` is the same race as in C. |
| `FIO32-C` | no file operation on a device | A path from outside may name a device; `file(path)` opens what it is given. |
| `MSC30-C`, `MSC32-C` | no weak or unseeded random generator | The standard library has no generator.  A program that needs numbers nobody can predict chooses its source. |
| `MSC41-C` | no secret written in source | A text literal is in the program's image. |
| `POS39-C` | the right byte order for data that travels | A binary file's order is `f#format`, chosen by the program. |
| `DCL39-C` | nothing leaks across a trust boundary in a structure | The program decides which fields a store image or a message carries.  A removed record does not reach the image `store_persist_copy` writes. |

### Defined — one answer where C has none

What is left of each rule is one duty: read the answer.  The answer is null unless the row says
otherwise, an unguarded site also writes a line to the runtime log, and `--dev-soft-halt` names
each one with its position during development (`@FR-E-Report`).

| Rule | Hazard | loft's answer | Still the programmer's |
|---|---|---|---|
| `INT30-C`, `INT32-C` | integer overflow | null, and no log line | `x ?? d` where a wrong total matters |
| `INT33-C` | division or remainder by zero | null; a float division gives `inf`; a constant zero is `divide-by-constant-zero` | the null |
| `INT34-C` | shift by a negative count or by the width | null; a constant count is `shift-amount-out-of-range` | the null |
| `ARR30-C` | index out of range | a read gives null; a write is dropped and logged (`@FR-H-Write-Else`) | **a negative index counts from the end**: `v[-1]` is the last element, so a `-1` that means "not found" reads a real element |
| `EXP34-C` | use of an absent value | a field of an absent record reads null; `x!` halts | the null, or the `!` |
| `EXP30-C` | order of evaluation | left to right: operands, arguments, then the store (`@FR-F-Args`, [formal/operational.md § Evaluation order](formal/operational.md)) | nothing |
| `FLP32-C` | a math function outside its domain or range | outside the domain the answer type is `float?` and the value null (`sqrt(-1.0)`); outside the range it is `inf` (`log(0.0, 10.0)`, `pow(10.0, 400.0)`) | the `inf` |
| `FLP34-C` | a float that does not fit the target | `as integer` gives null; `as single` gives `inf` | the `inf` |

### Held — refused before the program runs, or kept by the runtime

| Rule | Hazard | What holds it |
|---|---|---|
| `EXP33-C` | read before a value is given | a local has no declaration without a value; a read after its block is `local-out-of-scope` (`@FR-B-Scope`); a field a literal omits takes the type's zero (`omitted-field-zero`) |
| `DCL30-C` | a reference that outlives what it names | a `-> &T` answer must root in a parameter; a function value keeps the locals it captured |
| `MEM30-C` | use after free | removing, overwriting or growing a collection while a link into it is live is an error, and so is adding to a collection inside its own walk |
| `MEM31-C` | memory never released | the compiler decides every release ([RUNTIME_LIFETIME.md](RUNTIME_LIFETIME.md)); a leak is a compiler defect, found by [STORE_RECORDS.md](STORE_RECORDS.md)'s checker |
| `FIO42-C` | a file never closed | the programmer has no close to forget: the runtime closes with the `File` value.  The C backend keeps the descriptor of a write inside a loop until the function returns ([loft#2897](https://github.com/loft-lang/loft/issues/2897)) |
| `INT31-C` | a conversion that loses data | a narrowing cast or store that may not fit is an error; the checked forms are `as u8?`, `?? d` and a mask |
| `ERR34-C` | text to number without an error check | a bare `s as integer` is `text-parse-may-fail` |
| `MSC37-C` | control reaches the end of a function that answers | an error; a `match` that misses a variant is an error as well |
| `EXP45-C` | an assignment where a condition is meant | an error: a store answers nothing |
| `EXP46-C` | a bitwise operator on boolean operands | an error: `&` and `|` are not defined on `boolean` |
| `EXP40-C` | writing a constant | an error |
| `EXP35-C` | writing a value nobody keeps | `lost-write`, a warning that gates |
| `EXP37-C`, `MSC40-C`, `DCL31-C` | a call with the wrong arguments, a broken constraint, a name used before it exists | type errors |
| `DCL37-C` | a name the implementation keeps for itself | the parser's naming rules; `fn OpAdd` is `retired-operator-function` |
| `FIO47-C` | an invalid format | a format is checked when the program compiles |
| `CON34-C`, `CON43-C` | a data race | a `par` worker's inputs are read-only: a `&` parameter or a capturing function is an error ([THREADING_SAFETY.md](THREADING_SAFETY.md)) |
| `ENV33-C` | a command line built from text | `lib/process` runs a program from words, with no shell; a hole in a command can never become syntax |

### Gone — nothing to apply the rule to

| Why | Rules |
|---|---|
| no preprocessor | `PRE30` `PRE31` `PRE32` |
| no pointers, pointer arithmetic or casts between object types | `ARR36` `ARR37` `ARR38` `ARR39` `EXP36` `EXP39` `EXP43` `INT36` `ENV30` `ENV31` `ENV34` `POS30` `POS34` |
| no allocation or release by hand | `MEM33` `MEM34` `MEM35` `MEM36` `ARR32` `WIN30` |
| one `text` type: UTF-8, its length kept, a value and not a buffer | `STR30` `STR31` `STR32` `STR34` `STR37` `STR38` |
| a `File` is a path and a position, not an open stream; a read answers `text?` | `FIO34` `FIO37` `FIO38` `FIO39` `FIO40` `FIO41` `FIO44` `FIO46` |
| a format is source text, never data | `FIO30` |
| one definition per name, no linkage, no `switch`, no `sizeof`, no variadic call | `DCL36` `DCL38` `DCL40` `DCL41` `EXP44` `EXP47` `MSC38` `MSC39` |
| no `volatile`, no padding to compare, one width of `integer` arithmetic | `EXP32` `EXP42` `FLP37` `INT35` |
| no `errno`, no exit handlers, no `asctime` | `ERR30` `ERR32` `ENV32` `MSC33` |
| no signal handlers | `SIG30` `SIG31` `SIG34` `SIG35` `CON37` `POS44` |
| no mutex, condition variable, atomic or thread-local storage: `par` is the one form of concurrency | `CON30` `CON31` `CON32` `CON33` `CON35` `CON36` `CON38` `CON39` `CON40` `CON41` `POS47` `POS48` `POS49` `POS50` `POS51` `POS52` `POS53` |
| no privileges to drop, no `fork` | `POS36` `POS37` `POS38` |

"Gone" is a statement about the loft programmer.  Several of these rules are kept for them by
C that this project writes — the runtime seeks before every read and write (`FIO39-C`), closes
what it opened, holds the locks `par` needs ([LOCKS.md](LOCKS.md)) — and there the rule applies
in full.

## What checks each surface

### loft source

A "held" rule is an error, or a warning that fails a build under `LOFT_DENY_WARNINGS=1`
([DIAGNOSTICS.md](DIAGNOSTICS.md) § Diagnostic tiers).  A "defined" rule has two aids at run
time: the log line at an unguarded site, and `--dev-soft-halt`.

Nothing reads the 12 open rules.  One of them is mechanical, and this counts its sites in
loft's own source:

```bash
grep -rnE '^\s*([A-Za-z_][A-Za-z0-9_.]*\.)?(delete|move|mkdir|mkdir_all|rmdir|write_bytes|set_file_size|seek|sync|write)\(.*\);\s*$' \
  --include=*.loft selfhost lib default tools | wc -l      # ERR33-C: a file call's answer discarded
```

The sites the "defined" rules leave to the programmer are listed before a run: a divide,
remainder, add, subtract, multiply or index read whose null nothing reads
(`scripts/analyze_listing.py`, [plans/248-analyzer](plans/248-analyzer/README.md)).  The
listing is the first phase of the analyzer that plan builds for the "defined" and "open" rows
above; `--dev-soft-halt` names the same sites when a run reaches them.

### The C this project writes

The runtime headers and the C a program compiles to are one translation unit, so one command
reads both:

```bash
loft --native-emit unit.c prog.loft
clang-tidy -checks='-*,cert-*' --quiet unit.c -- -std=c99 -w                       # seconds
clang-tidy -checks='-*,clang-analyzer-core.*,clang-analyzer-unix.*,clang-analyzer-security.*' \
  --quiet unit.c -- -std=c99 -w                                                    # minutes
```

The first run is `clang-tidy`'s own CERT checks, which cover 19 of the rules.  The second is
the Clang static analyzer, which reaches the memory and null rules (`MEM30-C`, `EXP34-C`,
`ARR30-C`, `INT34-C`) that the first does not.  Beside them stand the checks that already run:
`LOFT_C_LINT` holds `-Wall -Wextra` at zero warnings, and `c_sweep.py --asan` runs the corpus
under AddressSanitizer and UBSan every night ([C_BACKEND.md](C_BACKEND.md)).  Those two see a
fault that a test reaches; the static runs see one that no test reaches.

**A text of no bytes reaches no C library call.**  The null text is a view with no pointer
(`@FR-L-Null-Text`), and the C library declares the pointer of `fwrite`, `memchr` and `memcpy`
never null whatever the length (`EXP34-C`).  The runtime writes a view's bytes through
`loft_fput`, which tests the length first; a new site that hands a view's pointer to the C
library does the same.  Guard: `an_absent_text_reaches_no_c_library_call`
(`tests/c_emit.rs`).  The analyzer names one such site in a run and no more, so the instrument
for this rule is the sanitizer: a program that hands an absent text to the function in
question, built with `-fsanitize=undefined`, names every site it reaches.

## Open

1. **No diagnostic for a discarded failure answer** (`ERR33-C`).  The count above is 33.
2. **The C runtime's CERT findings are unread.**  On one emitted unit the CERT run reports 375
   findings, every one in the runtime and none in the C written for the program; 366 are a
   stream call whose answer is discarded (`ERR33-C`).  The analyzer's findings are read: 13
   stand, each held by an invariant the analyzer cannot see, named in
   [CERT_C-history.md](CERT_C-history.md).
3. **The C backend keeps a descriptor per write inside a loop** (`FIO42-C`,
   [loft#2897](https://github.com/loft-lang/loft/issues/2897)).
4. **No check for a float-bounded loop** (`FLP30-C`).  A pattern search finds 5 loops in
   loft's own source, each a normalising loop and none a counter, so a check must tell the two
   apart before it is worth a diagnostic.
