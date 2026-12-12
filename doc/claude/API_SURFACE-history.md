<!-- size-exempt: a record companion, read by anchor and grep (DOC_QUALITY § Maintainer docs 2) -->

<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# API_SURFACE-history.md — the measurements behind the open work

The record behind [API_SURFACE.md § Open work](API_SURFACE.md#open-work).

## The first census and the first misuse cells, 2026-12-12

Taken to see whether "hard to misuse, kind to errors" separates one library from another, and
whether today's tool sees any of it.  `scripts/api_lint.py -c` on the crypto library read 0
findings.

### The signature census

A throwaway script over every `pub fn` of each library's `src/*.loft` (`loft-libs-core`, the
non-compiler libraries under `lib/`, and `default/`).  "Swap": two adjacent parameters after
the receiver share one primitive type (`integer`, `float`, `single`, `text`, `boolean`,
`character`, `long`; a `?` ignored).  "With the receiver": only the receiver and the first
parameter do.

| Library | `pub fn` | Swap | With the receiver | Bare flag | Nullable result |
|---|---|---|---|---|---|
| arguments | 21 | 6 | 0 | 0 | 2 |
| cbor | 2 | 0 | 0 | 0 | 0 |
| crypto | 27 | 16 | 0 | 0 | 0 |
| random | 16 | 2 | 0 | 0 | 5 |
| regex | 8 | 1 | 5 | 0 | 4 |
| script | 10 | 1 | 3 | 2 | 0 |
| zttext | 65 | 15 | 0 | 2 | 0 |
| `lib/process` | 13 | 0 | 0 | 0 | 1 |
| `lib/git` | 14 | 1 | 0 | 0 | 0 |
| `lib/audience_crystal` | 40 | 20 | 0 | 0 | 0 |
| `lib/engine_host` | 37 | 4 | 0 | 1 | 0 |
| stdlib | 219 | 19 | 17 | 2 | 27 |

Read by hand, the swaps are real: `aes256gcm_seal(key_b64, nonce_b64, aad_b64, plaintext_b64)`,
`ed25519_verify(public_key_b64, message_b64, signature_b64)`,
`option(self, opt_short, opt_long, arg_name, desc)`, `hex_distance(x1, y1, x2, y2)`,
`delete_range(d, a, b)`.  A fifth count, a `boolean` result of a function whose name is no
predicate, was dropped: its hits were `has`, `ok`, `wants_help`, `alive`, `…_verify`.

### The misuse cells

Run on the interpreter against the libraries' sources (`--lib <library>/src`).  The right call
came first in each program, so a cell that answered nothing could not pass for a failure: the
right `aes256gcm_seal` gave 40 characters that opened to the message, the right `search` gave
offset 6.

| Call | Answer | Reported | Rung |
|---|---|---|---|
| `aes256gcm_seal(nonce, key, aad, msg)` — key and nonce swapped | `""` | nothing | 4 |
| `aes256gcm_seal(key, nonce, msg, aad)` — associated data and message swapped | 36 characters that open, under the same swap, to the associated data | nothing | 5 |
| `aes256gcm_seal("not base64 !!", nonce, aad, msg)` | `""` | nothing | 4 |
| `aes256gcm_seal(key, nonce, aad, "attack at dawn")` — a message that is not base64 | `""` | nothing | 4 |
| `aes256gcm_open` of an authentic empty message | `""`, the answer for a forged one | nothing; the function's doc says so | 5 |
| `line.search("([0-9]+")` — a pattern that does not compile | null, the answer for no match | a warning with the cause in `.loft/log.txt`, nothing on stderr | 3 for the report; its value is also the answer for no match |
| `line.replace_on("#", "[0-9]+")` — pattern and replacement swapped | the line unchanged | nothing | 5 |
| `"[0-9]+".search(line)` — subject and pattern swapped | null | nothing | 5 |

`aes256gcm_seal(key_b64: key, nonce_b64: nonce, aad_b64: aad, plaintext_b64: msg)` answered
the same bytes as the positional call: named arguments are there for the cure.

## The two instruments on the standard library, 2026-12-12

`scripts/api_lint.py` gained `S4` and `S4f`, and `scripts/misuse_census.py` its first target,
`tools/misuse/stdlib.loft`.  Measured on a debug build of the branch, gcc 13.3.

### `api_lint.py -c`

| Target | `S4` swap | `S4f` flag | Receiver and next parameter | Nullable result |
|---|---|---|---|---|
| `default/*.loft` | 21 | 0 | 21 | 33 |
| crypto | 16 | 0 | — | — |
| regex | 1 | 0 | 6 | 4 |
| script | 1 | 2 | — | — |
| arguments | 6 | 0 | — | — |
| zttext | 15 | 2 | — | — |
| cbor | 0 | 0 | — | — |
| random | 2 | 0 | — | — |

A dash is a count not written down.  The stdlib's 21 differ from the throwaway script's 19 by
its reader: the tool reads a parameter list by balanced parentheses, the script by a pattern
that lost a declaration with an effect annotation.  The 21 went into `.api_lint_baseline`;
`--check default/*.loft` read `0 active, 21 baselined`, and `doc_review.py default` read the
same with the baseline as before the change (no section `auto ☐`), and ten sections `auto ☐`
with the baseline moved away.  A scratch `pub fn bad(a: integer, b: integer, loud: boolean)` read one `S4`, one
`S4f`, exit 1.

### The stdlib's cells

Thirteen cells, the same answers on `--interpret` and `--native`:

| Rung | Cells |
|---|---|
| 3 | `file(…).write` into a directory that is not there: `Other`, with `cannot create a file for writing` on stderr |
| 4 | `mtime` of a missing file (0), `move` and `delete` of one (`NotFound`), `content` of one (null) |
| 5 | `clamp(5, 10, 0)` → 0; `approx(1.0, 1.0, -0.1)` → false; `"a-b-c".replace("+", "-")` → unchanged; `"hello".char_slice(4, 1)` → `""`; `text_from_byte_range(bytes, 4, 1)` → `""`; `mtime` of an absent path → a real time; `lines` of a missing file → none; `path_inside("a/b.txt", "root")` → `a/b.txt/root` |

The right `text_from_byte_range(bytes, 1, 4)` read `ell` beside the reversed call.  With no
cell: `assert`, `assert_eq`, `assert_ne`, `panic`, `log_info`, `log_warn`, `log_error`,
`log_fatal` (the compiler fills `file` and `line`) and five that need a store file on disk:
`store_lazy_range`, `store_load_key_text`, `store_load_prefix`, `store_load_range`,
`store_load_url`.  The census read exit 1 with two `moved:` lines on a copy of the table with
one answer and one report changed, and exit 2 on a target that is not there.

## The first extension census, 2026-12-12

Taken to see whether "extensible" (S8) separates one library from another.  A throwaway script
over each library's `src/**/*.loft` in local clones of `loft-libs-game`, `loft-libs-graphics`,
`loft-libs-world` and `loft-libs-core`: 46 libraries.

| | Count | Where |
|---|---|---|
| `pub enum` | 10 | `tween` 3, `stage` 2, `drawing` 2, `graphics` 1, `cbor` 1, `zttext` 1 |
| Families of three or more numbered `pub const`s under one prefix | 22 | `graphics` 6, `hex_draw` 4, `gpu` 3, `hex_edge` 2, seven libraries with 1 |
| Function-typed fields of a `pub struct` | 2 | `hex_draw`'s `DetailKind` |
| Function-typed parameters of a `pub fn` | 21 | `zttext` 18, `hex_draw` 3 |
| Interfaces | 0 | |

Read by hand: `tween`'s `Curve` is a closed enum in a library with no function-typed
parameter, so a game cannot bring an easing curve of its own; its `Shape { In, Out, InOut }`
is closed by its nature.

`hex_draw`'s `tests/04-details.loft` defines a lamp beside the library's four kinds and hangs
it from the anchor a door offers.  Run with `loft test` on a scratch copy of the clone
(`loft-libs-world` at `e704cbe`) with a debug build of the branch: 26 tests in 3 files passed,
on the interpreter only.  The copy needed one change first: `hex_field.loft` wrote `f#next` on
a `File` in four places, which the build refuses and names `f#after` for.  Whether the
published `hex_field` holds that change was not checked.

Not run: a cell that merges two buildings and hands the result back, and one that places a
merged building inside a bigger one.  `hex_place`'s `hexcombine.loft` was read, not run, and
the function that places one building inside another was not found.

## The stdlib's cells, second pass, 2026-12-12

The cells grew from 13 to 61, with 21 controls beside them, over numbers, text, vectors, files,
JSON and stores read from a file.  The same 82 answers on `--interpret` and `--native`, debug
build of the branch.

| Rung | Cells | Read |
|---|---|---|
| 2 | 0 | |
| 3 | 2 | a write into a directory that is not there, and a write to a directory |
| 4 | 34 | null for a number, an element, a text or a type that is not there; `inf` and `-inf` from the float functions; a `FileResult` that names the cause (`NotFound`, `NotEmpty`, `IsDirectory`) or does not (`Other` for a directory that is already there and for a file in the way of a move) |
| 5 | 25 | below |

The rung 5 cells that the first pass did not have:

- **A file handle keeps what it saw when it was made.**  `early = file(p)` before `p` is there,
  then `early.write("abcdef")` answers `Ok`, and after it `early.exists()` is false and
  `early.content()` is null; a handle made after the write reads `abcdef`.  The other way
  round, a handle made while the file is there answers `exists()` true after `delete(p)`.
  No doc says a handle is a picture of one moment.
- **`exists("")`** is true: an empty path is the program's directory.
- **`"abc".byte_at(9)`** is 0, the byte `"\0"` holds.
- **A reversed range answers what an empty one does**: `"abc"[2..1]`, `v[2..1]`,
  `store_load_range(s, path, 42, 13)`.
- **The store loaders answer 0 or false for every failure**: a file that is not there
  (`store_load_range` 0), path and key the wrong way round (`store_load_key_text` false,
  `store_load_prefix` 0), each the answer for a key the file does not hold.
- **JSON**: `json_parse("{bad")` is `JNull`, the answer for the document `null`, and
  `json_errors()` tells them apart only until the next parse; a missing field is `JNull` as a
  field holding null is; `as_long` of `1.5` is 1 (documented).
- **`ymd_days_ago(-1)`** is today (documented), and `lines` of a directory is no lines.

Where the language already does better: `"12abc" as integer` is refused when compiled unless
the caller writes `?` or `??`; `list_dir` and `read_bytes` of a path that is not there answer
null, apart from the empty vector, and the compiler warns when that null is passed on unread;
`pow(10, 30)` is null, not a wrapped number; a move onto a file that is there is refused and
the file kept.

Functions `S4` names that still have no cell: `store_lazy_range` and `store_load_url`, which
need a database and a server, and the eight whose `file` and `line` the compiler fills.
`store_bind_lazy` of a store file answered false in the cells program, so no lazy cell was
kept.

## The first library cells: crypto and regex, 2026-12-12

Measured against `loft-libs-core` at `32d8bf8` (crypto 0.5.4, regex 0.6.4), not the local
clone of 2026-11-14 the first census read: crypto has 31 `pub fn`s and 19 `S4` signatures
there, where the clone had 27 and 16.  The same answers on `--interpret` and `--native`.

| Library | Cells | Controls | Rung 3 | Rung 4 | Rung 5 | Flagged with no cell |
|---|---|---|---|---|---|---|
| crypto | 26 | 8 | 0 | 17 | 9 | 10 |
| regex | 5 | 3 | 2 | 1 | 2 | 0 |

Crypto's rung 5: associated data and message the wrong way round seal the header and leave
the message readable; `hmac_sha256`, `hkdf_sha256` and `x25519_dh` with two arguments the
wrong way round answer a well-formed value of other input; `ed25519_sign` given the public key
answers a well-formed signature that key does not verify; `aes256gcm_open` and
`base64_decode` answer "" for a failure and for an empty message (both documented).  Every
verifier answered false for its arguments the wrong way round.  With no cell: the ECDSA
pair, `hkdf_extract`, `hkdf_expand`, `constant_time_equal` and the five HPKE functions.

Two controls caught the cells program itself: `base64_decode` of 32 derived bytes is "", so
a control that measured a key by decoding it read 0 for the right call; and a program named
`crypto.loft` is what `use crypto` finds, which refused every call with "the `crypto` this
build resolved does not have it".

## Library cells: arguments, random and script, 2026-12-12

The same sources (`loft-libs-core` at `32d8bf8`), the same answers on both backends.

| Library | Cells | Controls | Rung 4 | Rung 5 | Flagged with no cell |
|---|---|---|---|---|---|
| arguments 0.2.9 | 10 | 2 | 4 | 6 | `get_or`, `optional`, `required` |
| random 0.5.4 | 7 | 3 | 3 | 4 | none |
| script 0.4.1 | 5 | 5 | 2 | 3 | `walk` |

arguments' rung 5 is one shape six times: `get`, `has` and `get_int` answer "not given" for
an option read before `parse`, never declared, named by its short letter, or not a number.
A second flag under a letter that is taken is accepted and never set.  `parse` itself refuses
loudly: an unknown option, a missing value and a missing required option answer false with
the cause in `error_msg`, and a second `parse` forgets the first.

random: reversed bounds answer null everywhere; `rand_below(0)` and `rand_below(-5)` answer
0.  script: `glob_match` with pattern and name the wrong way round answers false, and
`walk_sorted` of a path that is not there, or of a file, answers no files.

No cells: cbor, zttext, and the game, graphics and world libraries.

## Library cells: zttext, cbor and the game libraries, 2026-12-12

`loft-libs-core` at `32d8bf8`, `loft-libs-game` at `cd161d1`.  The same answers on both
backends; no sound device, no window.

| Library | Cells | Controls | Rung 3 | Rung 4 | Rung 5 | Flagged with no cell |
|---|---|---|---|---|---|---|
| zttext 0.1.7 | 16 | 9 | 0 | 1 | 15 | 11 |
| cbor 0.1.15 | 5 | 4 | 0 | 4 | 1 | 0 |
| time 0.4.3 | 13 | 7 | 0 | 1 | 12 | 8 |
| fixstep 0.1.4 | 13 | 6 | 0 | 0 | 13 | 5 |
| replay 0.1.0 | 6 | 4 | 1 | 1 | 4 | 0 |
| audio 0.2.8 | 10 | 4 | 0 | 7 | 3 | 0 |
| audio_bus 0.2.1 | 16 | 3 | 0 | 9 | 7 | 0 |
| screen 0.2.2 | 11 | 2 | 0 | 7 | 4 | 0 |
| input 0.3.5 | 5 | 1 | 0 | 0 | 5 | 0 |

What the rung 5 cells show, a library at a time:

- **zttext** — `insert_text(d, -3, "!", 0)` on `hello world` answers `!ld!hello world`: a
  document that holds text nobody wrote.  Every other editing call takes a range the wrong
  way round as empty and cuts an offset past the end to fit.  An edit called as a statement
  changes nothing and draws no warning (the README's first thing to know).
- **time** — every part out of its range is carried into the next unit: `from_ymd(2026, 2,
  31)` is the 3rd of March, `from_ymd(2026, 25, 12)` is `2028-01-14`, `parse("2026-13-01")`
  and `combine(day, "25:99")` answer a time.  `month_name(12)` is `Jan` and
  `weekday_name(3)` is `Thu`: the number is read as a time.
- **fixstep** — nothing refuses: a negative rate moves `approach` away from its target, a
  clock made with a step of 0 or less answers a step for every unit, a rate over 0 is kept
  as a rate over 1, and a negative time is taken as none.
- **replay** — text that is no tape, and a file that is not there, play as an empty tape; a
  frame of negative time is dropped.  A recorder for a path that cannot be written reports
  it on stderr and goes on counting frames.
- **audio, audio_bus** — most misuse is refused by the result.  Not refused: a volume
  below 0 or of 40, a voice that is not playing attached to a bus, and a bus that is not
  there answering a gain of 0.
- **screen** — everything before `open` answers a value that is no size and no colour.  A
  frame of another shape is shown in part; after `close` the screen answers the size it
  had.
- **input** — `mouse_button_down` takes a mask: button 0 is never down and any odd number
  answers the left button.  An action or an axis that was never bound answers as one at
  rest.
- **cbor** — every bad byte stream answers `ok` false, trailing bytes included.

Still without cells, with their `S4` counts from the current sources (`loft-libs-world` at
`00f2347`, `loft-libs-graphics` at `58e5fc7`): the 17 world libraries, 358 signatures
(`hex_shape` 51, `hex_field` 47, `tile_world` 43, `hex_edge` 41), and the 18 graphics
libraries, 159 (`stage` 31, `tiles` 22, `canvas` 21, `graphics` 20).
