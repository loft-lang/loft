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

Still without cells then, with their `S4` counts (`loft-libs-world` at `00f2347`,
`loft-libs-graphics` at `58e5fc7`): the 17 world libraries, 358 signatures (`hex_shape` 51,
`hex_field` 47, `tile_world` 43, `hex_edge` 41), and the 18 graphics libraries, 159 (`stage`
31, `tiles` 22, `canvas` 21, `graphics` 20).

## Library cells: the world libraries, 2026-12-12

`loft-libs-world` at `00f2347`, all 17 libraries.  The same answers on both backends for
every cell, and every pair was run a second time by a checker that resolves the library's
declared dependencies itself.  A library was held to about 16 cells, so the ones with the
most flagged signatures keep the most without a cell.

| Library | Cells | Controls | Rung 3 | Rung 4 | Rung 5 | Flagged with no cell |
|---|---|---|---|---|---|---|
| hex_grid 0.1.5 | 16 | 10 | 0 | 4 | 12 | 4 |
| hex_field 0.1.14 | 16 | 11 | 1 | 2 | 13 | 36 |
| hex_form 0.1.10 | 16 | 13 | 0 | 4 | 12 | 10 |
| hex_shape 0.1.12 | 16 | 10 | 0 | 1 | 15 | 41 |
| hex_body 0.3.8 | 16 | 10 | 0 | 2 | 14 | 3 |
| hex_terrain 0.1.9 | 14 | 8 | 0 | 1 | 13 | 7 |
| hex_world 0.2.5 | 16 | 9 | 1 | 0 | 15 | 0 |
| hex_edge 0.2.12 | 16 | 11 | 0 | 1 | 15 | 31 |
| hex_way 0.1.10 | 15 | 8 | 0 | 1 | 14 | 2 |
| hex_roof 0.1.13 | 16 | 10 | 0 | 1 | 15 | 4 |
| hex_draw 0.1.13 | 16 | 9 | 0 | 3 | 13 | 16 |
| hex_place 0.1.9 | 16 | 10 | 0 | 1 | 15 | 8 |
| hex_ground 0.1.7 | 16 | 13 | 0 | 1 | 15 | 4 |
| tile_world 0.14.3 | 25 | 13 | 0 | 1 | 24 | 27 |
| hex_walk 0.1.2 | 16 | 12 | 0 | 1 | 15 | 11 |
| hex_recover 0.1.8 | 12 | 7 | 0 | 5 | 7 | 0 |
| hex_fit 0.1.7 | 14 | 7 | 0 | 5 | 9 | 0 |

272 cells: none on rung 2, 2 on rung 3 (both the standard library's own report of a path
that cannot be written), 34 on rung 4, 236 on rung 5.  No world library says anything of its own about a wrong call.

Two calls end the process on both backends and have no cell (a cell must answer):

- `tile_world::shortest_path(w, 0, 0, 4, 2, 0, 20000)` — `Vector capacity overflow:
  count=1600080001 size=8`.  The search grid is a square of `2 * limit + 1` a side, so a
  generous `limit` is fatal where the doc reads as "search further".
- `hex_walk::walk_floors(q, 0, 0.0001)` — `Vector capacity overflow: count=4294967295
  size=8`: a small `cell` sizes the grid past what a vector holds.

What recurs in the rung 5 cells, by kind:

- **A count that is not what was stored.**  `hex_shape::wall_write_run` with material 300
  answers 16 edges marked and stores none; `hex_place::seat_write` and `combine_cut` on a
  set whose window lies elsewhere answer 7 written and 10 cut where 0 were;
  `hex_field::edge_set_surf` with a surface past the range stores 0 and counts 1;
  `hex_world::world_load` of a save cut short answers the count in its header.
- **Degrees where steps are asked.**  `hex_field::cell_rot(2, 0, 60)`,
  `hex_place::cells_turn(…, 60)`, `hex_form::plan_new(…, 60, …)` and
  `hex_shape::box_new(…, 90, …)` leave the thing unturned; `hex_form::head_step(90)`
  answers the west step.
- **An index one past the range read as another valid one.**  `hex_grid` direction 6 and
  corner 6 answer as the last; `hex_field::layer_name(ly, layer_index(ly, "nope"))` answers
  the last layer's name, -1 read as last; `hex_terrain::terrain_surface_at` with material
  -1 reads the last type.
- **An absent thing answering a distance.**  `hex_edge::surf_distance` and
  `hex_way::track_distance` answer the sentinel 1000000; `hex_way::seg_distance` on an
  absent segment answers the distance to the origin; `hex_roof::roof_ridge_faces` on a
  track with no segments answers roof faces at height -499995.
- **A call out of its order.**  `hex_draw::details_cut` twice doubles the opening,
  `details_add` before `details_cut` draws nothing; `hex_ground::ground_hill` after
  `ground_seat` lifts the footprint off level; `hex_field::doc_write` twice to one path
  appends, and `doc_read` then answers the first document (`hex_world::world_save`
  replaces).
- **Sight and passage through a wall.**  `hex_edge::sweep_path_from` given the wrong start
  cell answers a clear path through a wall; `material_add` with height and opacity swapped
  lets sight pass a solid wall; `tile_world::set_edge` with side and kind swapped removes
  the east fence.

Reported beside the cells, not settled here: `hex_recover::field_norm_text`'s doc says the
answer does not depend on orientation and the code's does; `hex_fit::draft_draw` draws a
run `draft_fits` refuses; `hex_draw`'s `placed` stores `pd_on` and no path that was run
reads it; `hex_ground::ground_cell_near(0.0, 6.0, 0.0)` answers `(null, 1)` and
`hex_draw::spiral_height_at` with pitch 0 answers `(true, null)`.

### A binary read past the end of a file

Found while reading why `hex_world::world_load` loses a whole cell from a save cut short.
It is the standard library's, not the library's.  In this shape the interpreter answers
`null` for the `u16` read past the end and the C backend answers `5643`, the two bytes
(11, 22) the iteration before it read; both runs are stable:

```loft
struct Rec { a: u8, b: u8, c: u16 }
struct Box { cells: vector<Rec> }

fn load(b: &Box, path: text) -> integer {
  f = file(path);
  f#format = LittleEndian;
  cells = &b.cells;
  for n in 0..3 {
    idx = f#read as u16;
    r = Rec{a: 0, b: 0, c: 0};
    r.a = f#read;
    r.b = f#read;
    r.c = f#read;
    println("read{n}|{idx} {r.a} {r.b} {r.c}");
    if idx < len(cells) { cells[idx] = r; }
  }
  3
}
```

called on a 6-byte file holding one record (`2 as u16`, `11 as u8`, `22 as u8`, `333 as
u16`) and a `Box` of four cells.  The same loop written in `main` with no vector agrees on
both backends, and there the fields read past the end are 0, 0 and 65535 where this shape
prints them as null.  On the interpreter `null < len(cells)` is true, so the test a loader
writes to keep a bad index out lets the absent one in.  Measured on the branch's debug
build only; not filed.

## Library cells: the graphics libraries, 2026-12-12

`loft-libs-graphics` at `58e5fc7`, 13 of its 18 libraries.  The same answers on both
backends for every cell.  `gpu` is run on `gpu_record`, the backend that writes its calls
down, so the cells of `gpu`, `gpu_paint`, `scene3d`, `graphics` and `stage` need no device.
`gpu_gl`, `gpu_metal` and `gpu_vulkan` need one and have no cells.  `gpu_host` has none
either: with no display every open answers null, the right call as the wrong one, so
nothing it answers is fit for a control.  `graphics` uses `mesh3d` and `glb`, which were
resolved from an installed copy and not from the measured sources.

| Library | Cells | Controls | Rung 3 | Rung 4 | Rung 5 | Flagged with no cell |
|---|---|---|---|---|---|---|
| tween 0.1.4 | 20 | 7 | 0 | 0 | 20 | 0 |
| shapes 0.5.6 | 17 | 7 | 0 | 0 | 17 | 0 |
| imaging 0.6.2 | 14 | 5 | 0 | 10 | 4 | 0 |
| canvas 0.1.2 | 29 | 19 | 0 | 4 | 25 | 4 |
| tiles 0.8.0 | 27 | 13 | 0 | 8 | 19 | 7 |
| text2d 0.5.1 | 20 | 12 | 0 | 2 | 18 | 0 |
| drawing 0.6.1 | 27 | 13 | 0 | 8 | 19 | 11 |
| gridmesh 0.3.0 | 22 | 11 | 0 | 0 | 22 | 0 |
| gpu 0.6.1 (on gpu_record 0.3.3) | 34 | 16 | 0 | 9 | 25 | 0 |
| gpu_paint 0.2.5 | 16 | 5 | 0 | 4 | 12 | 0 |
| scene3d 0.9.0 | 16 | 11 | 0 | 3 | 13 | 1 |
| graphics 0.16.3 | 19 | 10 | 3 | 5 | 11 | 8 |
| stage 0.23.0 | 37 | 19 | 0 | 1 | 36 | 8 |

298 cells: none on rung 2, 3 on rung 3, 54 on rung 4, 241 on rung 5.  A refusal of `gpu`
is read through `dev.refusals()` alone, never stderr or the log, so its refused calls are
rung 4; the list holds 64, and of 73 refused calls the rest read as never made.

Calls that end the process or write outside their memory, on both backends, each
reproduced apart from its cells file and none with a cell:

- `tiles::pixels(s, 1, 1)` on a 256 by 256 surface is a segmentation fault, and
  `pixels(s, 2, 2)` on a 4 by 3 surface answers four values after writing twelve: the
  vector is sized from the caller's `width * height` and `tl_pixels` (`c/tiles.c`) copies
  the surface's own.  A wrong size is not a wrong answer here, it is a write past a vector.
- `gpu::open(64, 48, 48, "swapped")` is a segmentation fault: `gp_of` (`gpu/c/gpu.c`)
  casts whatever integer it is given to a table pointer and reads its version.
  `graphics::open_window_on` takes the same argument and was not run.
- `text2d::write_text(cv, "-", 2, 1, 1, white)`, colour and scale the wrong way round, does
  not return: a `u32` colour is taken where an `integer` scale is asked, and the scale is
  4294967295.  The interpreter was stopped by its time bound; `blit_glyph` has the same
  two parameters and was not run.
- `stage`'s `view(5)`, `layer(-1)` and `layer_ref(4)` stop with `self.st_views[idx] is
  null` at a line of the library: a stop, with a message that names no cure.

What recurs in the rung 5 cells, by kind:

- **A handle outliving what it names.**  `gpu` binds and draws with a pipeline and buffer
  of a closed device, and of another device; a closed device still begins passes and makes
  buffers; `gpu_paint` makes a painter on a closed device; `graphics` and `stage` draw on a
  closed window; a freed `tiles` sheet's handle answers for the next sheet made.
- **A path argument the wrong way round destroys a file.**  `drawing::render_file("ok.png",
  "ok.draw")` overwrites the scene file with an 800 by 800 white picture; a missing scene
  writes the same picture, and a picture path that cannot be written goes unreported.
- **A size of zero or less reaching the arithmetic.**  `gpu_paint` and `scene3d` `resize`
  to 0 and draw on with a matrix that is not finite; `canvas::canvas(-4, -3, c)` holds 12
  pixels nothing reaches; a `shapes` box of negative width subtracts area; sizes of 0 and
  below reach the `gpu` backend as given.
- **Too few values taken as enough.**  `gpu::texture_from` hands one pixel on as 8 by 8
  where `put` holds it back; `stage::add_mask` reads the missing bytes as holes;
  `scene3d::set_tile` with one bad face drops every face after it.
- **A call out of its order.**  Before `compose`, `stage`'s `hits` tests a node at the
  origin where `pick` answers -1; `scene3d::draw` and `stage`'s render inside an open pass
  end the caller's pass; `tween::delay` on a finished tween makes it not done again.
- **A colour in another layout.**  `0xFF0000` blends to nothing on a `canvas`, arrives as
  black through `gpu`'s RGB565 put, and `tiles::clear` with 0xAARRGGBB answers black;
  `canvas::rgba` given alpha first builds another colour.
- **Two things under one key.**  `gridmesh` with two cells at one coordinate finds only
  the later; `enc_coord` with y past its range answers the key of another cell; a `gpu`
  uniforms block is told apart from another pipeline's by its length alone.

Reported beside the cells, not settled here: `tween::ease` with a progress that is no
number answers 0 or 1 where its doc says null; `stage`'s `blur_region` past the canvas
reads black where its doc says it never does; `gpu::pipeline`'s doc says the backend says
why on stderr and a null from a missing source prints nothing; `stage`'s `light_rgb_at`
answers a `Lit` with no `pub` field; `graphics`'s `Material.set_mat4` on a right call ends
an interpreter run with one store not freed.

