<!-- size-exempt: a record companion, read by anchor and grep (DOC_QUALITY § Maintainer docs 2) -->
# LIBRARY_DOC_REVIEW-history.md — the timeline of [LIBRARY_DOC_REVIEW.md](LIBRARY_DOC_REVIEW.md)

The protocol and the current watermarks are next door; this file keeps what each pass
found and how the table came to its shape.

## Watermark notes carried by LIBRARY_DOC_REVIEW.md until 2026-10-01

Each row's notes accumulated one clause per pass; the working table keeps only what holds
now.  The rows as they stood:

| library | reviewed through | at commit | notes |
|---|---|---|---|
| `default` | 2026-10 | `892ff4743` | @STD-001..012 authored across text / collections / JSON / files-IO; docs read while tagging. 2026-09: the only change since is two compiler-internal ops (`OpDistinctStore`, `OpRefAlias`), non-`pub` and undocumented by design — the reference chapter's promises are unchanged. 2026-09-04 re-read: loft#1348 removed every tracker tag from the published descriptions and rewrote the `min`/`max` section, `sum_of` and `File.format` for their readers; `Walkable`, `tree_walk`'s cap edge and the three interfaces documented; the `assert_eq` and `03_text` maintainer notes moved off the page. Each authored behaviour sentence was probed on both backends and holds 2026-10: every published section read against the release and each authored sentence probed on both backends (the docs pass; `.doc_review_ledger` 264/264); since then `len`/`size` of an absent text answer 0, `log10`/`log2` are exact at powers, `StackFrame.arguments` lists the parameters, and only `///` lines are published (loft#1808) — each probed; no `pub fn` line moved |
| `lib/git` | 2026-10 | `892ff4743` | @GIT-001..005 tagged to live uses in `scan.loft` + `refresh.loft`; 13 pub fns read while tagging. 2026-09: a query that cannot be ASKED now halts instead of answering `""` (loft#1061) and the doc above `git_query` and `branch` moved with the code 2026-10: one maintainer comment re-pointed from a design-decision id to the plan that records the decision; no `pub fn` moved |
| `lib/lexer.loft` | 2026-10 | `892ff4743` | @LEX-001 (matches/test/identifier), @LEX-002 (anchor/revert backtracking) — both tagged to live uses in `parser.loft` (`function`, `object`), exercised by the `16-parser` doc test; format-protocol/comment fns still owe examples (need a non-rendered demo). 2026-09: `Anchor.start` (a revert can land at a token's START), `split_token` (maximal munch undone for a nested `>>`) and `offset` (a stalled-loop guard) — each documented with its reason and with live callers in `lib/parser.loft`. 2026-09-04: `Lexer` itself documented (the token/keyword tables must be set before the first parse); no `pub fn` moved 2026-10: one keyed read discharges with `?? []` (no entry means no token starts there); no `pub fn` moved |
| `lib/parser.loft` | 2026-10 | `892ff4743` | First review. One `pub fn` (`parse`), doc read against the body and found current; @PAR-001 tags the doc test `tests/docs/16-parser.loft`, which is the clearest call site there is. Its prelude load names `default/01_code.lav`, an extension this repo has never had — filed as loft#1339, not fixed here because dropping it renumbers `cur_file`. 2026-09-04 after loft#1339: the phantom `.lav` prelude load is gone, with the comment saying why a real one would regress `parse`'s count; no `pub fn` moved 2026-10: the grammar grew `while`, `match` with guards, both lambda forms, `::` names and the optional `;` after a block (loft#1800); `parse`'s doc still states its contract, and `tests/docs/16-parser.loft` now asserts both what it parses and the listed constructs it does not |
| `lib/code.loft` | 2026-10 | `892ff4743` | First review. 24 `pub fn`, no doc comment on any of them and no module header; header written naming what `Code` is, what `cur_arg` switches, and which half is reached. `deferred` in `examples-exempt.tsv`: the emitter half has no call site to cite. Two defects it hides — `null_value` emits `Boolean`, `blocks` is popped but never pushed — filed as loft#1340. 2026-09-04 re-read after loft#1340: `add_block`/`add_loop`/`add_if` record the header they open, `end_if` spans are consistent, `null_value` emits `Null`; `Code` and `Structure` documented. Still `deferred` — the emitter has no caller to cite 2026-10: the `as Block` / `as If` / `as Loop` downcasts are now guarded by an `is` test and two keyed reads discharge with `?? 0` / `?? []`; the module header and type descriptions still describe it. Still `deferred` |
| `lib/testlib.loft` | 2026-10 | `892ff4743` | First review. `exempt` in `examples-exempt.tsv` — a fixture for `tests/docs/17-libraries.loft` and `tests/diagnostic_reach.rs`, deliberately trivial, so a call site teaches nothing its signature does not. Docs read; nothing stale. 2026-09-04: `Point` and `Bag` documented as the fixtures they are; no `pub fn` moved 2026-10: no source change beyond the join; nothing stale |
| `lib/audience_crystal` | 2026-10 | `892ff4743` | @ACR-001..003 tagged to the `01-editor-helpers` test (picking inverse, incr editor loop, erase) 2026-10: the `gridmesh` dependency moved to 0.2.3 with `use gridmesh::*`; one maintainer comment restated without its history; no `pub fn` moved |
| `lib/engine_host` | 2026-08 | `7786d28c` | @EHK-001..004 tagged to CI-spawned audience-demo kernels (run loop, broadcast, sync lanes, run_client drain); 37 pub fns read while tagging |

`7786d28c` is the commit that authored every in-tree worked-example tag (squash-merged
PR #971, 2026-08-18) — the 2026-08 pass *was* that tagging, so it is the pass's real
end ref rather than the `(bootstrap)` placeholder these rows carried first.

## The placeholder rows removed in 2026-08

Six placeholder rows had gone stale by 2026-08: `lib/html` and `lib/markdown` had moved
out to the `loft-libs-docs` repo, two more were spelled differently from the tree they
named, and two were prose standing in for a list — a four-library cell, and a catch-all
"registered libs (…)" row that named six of thirty-four.  That is why a row now means a
review happened, and the backlog is derived.

## Type descriptions — 2026-09 (loft#1342)

The 2026-09 pass found the published distribution documents its functions and not
its types: 34 `pub struct`/`pub enum` declarations carried no description, 33 of them
named in other public signatures of their own library (`Stage` in 111 of `stage`'s).
Every one now has a one-line description directly above its declaration, on the
`doc-types-2026-09` branch of each library repo that had one — `loft-libs-graphics`,
`-world`, `-net`, `-core`, `-assets` and `-docs` (`game` and `plugins` had none);
parse-checked as 19 packages, 0 errors. The count is taken over the REGISTRY's
published surface, so the `34 type` figure `make libraries-review` prints moves only
once those branches merge and the libraries republish: the branches are the fix, the
release is the owner's step.

## Older dated lines moved from LIBRARY_DOC_REVIEW.md on 2026-10-01

- **Why the examples gate only advises in a library repo.**  Before the gate was tiered it bit
  in both directions: `exindex` landed in loft on 2026-08-18 and reddened loft-libs-game's next
  PR for a file it never touched (last green run 2026-08-17), and switching a library
  checkout's branch turned loft's own run red with two dangling tags.

## Watermark notes carried by LIBRARY_DOC_REVIEW.md until 2026-11-29

| library | reviewed through | at commit | notes |
|---|---|---|---|
| `default` | 2026-11 | `9701f0e6` | Read at the #2482 join: `u32` at its whole width, `bits` / `float_from_bits`, the `f64` / `i64` spellings; `File.size` is `i64` (STDLIB_FILES.md corrected); float `divided_by` answers inf on a zero divisor (comment corrected) |
| `lib/git` | 2026-11 | `46ec215e` | @GIT-001..005 tagged to live uses in `scan.loft` + `refresh.loft`; 13 pub fns read. A query that cannot be ASKED halts instead of answering `""` (loft#1061), and the doc above `git_query` and `branch` says so |
| `lib/lexer.loft` | 2026-11 | `231a813a` | @LEX-001 (matches/test/identifier), @LEX-002 (anchor/revert backtracking) — both tagged to live uses in `parser.loft` (`function`, `object`), exercised by the `16-parser` doc test; format-protocol/comment fns still owe examples (need a non-rendered demo). `Lexer`, `Anchor.start`, `split_token` and `offset` documented with their reasons |
| `lib/parser.loft` | 2026-11 | `a8cc8a38` | One `pub fn` (`parse`); @PAR-001 tags the doc test `tests/docs/16-parser.loft`, the clearest call site there is. Its doc states the contract of the grammar it has — `while`, `match` with guards, both lambda forms, `::` names, the optional `;` after a block (loft#1800) — and the doc test asserts both what it parses and the listed constructs it does not |
| `lib/code.loft` | 2026-11 | `cdd792e8` | `define` writes one record set; no signature or doc statement moved |
| `lib/process` | 2026-11 | `c3122aa5` | Pre-tag: one join since `3de09bde`, no `pub` line changed.  12 `pub` items read against `src/process_run.rs` and probed: `Run.code`'s `128 + n` / `-1` hold; `hole_float` promised a "shortest" form that `1.0e20` does not get, and `args` now says a `-`-led word refuses the command even after `--`. `deferred` in `examples-exempt.tsv` until a @PLN179 port calls it |
| `lib/audience_crystal` | 2026-11 | `3de09bde` | @ACR-001..003 tagged to the `01-editor-helpers` test (picking inverse, incr editor loop, erase) |
| `lib/engine_host` | 2026-11 | `46ec215e` | @EHK-001..004 tagged to CI-spawned audience-demo kernels (run loop, broadcast, sync lanes, run_client drain); 37 pub fns read while tagging |
| `arguments` | 2026-11 | `1b276274` | Every doc probed on both backends; three untrue promises fixed in code (0.2.4): a value option takes the next word whatever it looks like, `-h`/`-V` go to the program's own option, a short-only option is queried by its short name |
| `cbor` | 2026-11 | `4c152941` | 0.1.13: `read_value` takes slices (internal); catalogue matches |
| `crypto` | 2026-11 | `1b276274` | Malformed base64 decoded to other bytes at every door; strict decode, each door refuses (0.3.11). The `+=` CAUTION on `base64_to_bytes` was stale and is gone. Two `pub` TEST-ONLY HPKE fns remain a surface question |
| `random` | 2026-11 | `1b276274` | `RandStream` described; `rand_indices`' negative case named (0.3.4) |
| `regex` | 2026-11 | `3e23a2cf` | `regex_find`'s supersession named the wrong `search`; roadmap's FFI-gap cause was stale (0.4.2) |
| `zttext` | 2026-11 | `0b3f1eb6` | Guide written and falsified; `zttext_version()` answers the manifest; design pointers name where the notation lives (0.1.3) |
| `assets` | 2026-11 | `7108f355` | 0.5.2: a version and a test; no doc statement moved |
| `glb` | 2026-11 | `ca791ae3` | 0.1.8: a light's rotation is bound before the `if` that chooses it (internal) and a test; no doc statement moved |
| `mesh3d` | 2026-11 | `ac5049fe` | Guide written; `mat4_scale` is per-axis, not uniform; the bare-import claim predated @C98 (0.1.3) |
| `drawing` | 2026-11 | `a4981c41` | 0.5: `Brush.img`, `Layer.px` and `hair_brush`'s answer are `vector<u32>`; the README names no element type and the catalogue carries the new signature |
| `graphics` | 2026-11 | `badee5f7` | README listed `mesh3d` and `glb` as sub-modules it does not pass on; every listed function exists, the wasm PNG and blend claims measured (0.9.5) |
| `gridmesh` | 2026-11 | `ed4d1575` | 0.2.7: a test's guard clause; no doc statement moved |
| `imaging` | 2026-11 | `72464377` | README only: `--native-wasm` builds and decodes as the interpreter does; @IMG-002 described as RGBA with alpha carried (0.4.2) |
| `shapes` | 2026-11 | `72464377` | Guide written; a depth is the distance out, not the part inside (0.5.2) |
| `stage` | 2026-11 | `4c18041f` | 0.20.0, two declared breaks (`gl_stage`, `add_mask`'s `vector<u8>`); README's 102 names exist; the local catalogue was stale and is rebuilt |
| `text2d` | 2026-11 | `4c18041f` | The bench hashes a canvas's u32 pixels; no source or doc statement moved |
| `tween` | 2026-11 | `e780c015` | Guide and @TWN-001..003 written; the README's fixstep example did not compile under @C98 (0.1.2). Found loft's misleading bare-variant import advice (fixed in loft) |
| `fixstep` | 2026-11 | `45a02641` | Guide written: a frame clock banking its remainder, a rate through a `Bank`, a cooldown firing once. The `--native-wasm` row was "not yet exercised"; measured, it answers as the interpreter does (0.1.3) |
| `input` | 2026-11 | `bd5a7404` | 0.3.0, a declared break: `input_tick(self, w, events)` and the device calls; README, guide and catalogue carry the new signatures |
| `time` | 2026-11 | `e34fb068` | Read at 0.4.0, the @PLN182 P5 release (operator definitions; loft-libs-game#16). Every README claim measured on both backends; its bare `use time;` example did not compile — the @C98 qualifier and, under it, no operator of the type (D-opr-1, fixed in loft); the README imports the names. Floored on the dated daily `>=2026.10.20261002` |
| `game_protocol` | 2026-11 | `0c37bcf8` | Guide written (JSON on the wire with `:j` and `GameEnvelope.parse`); the README promised framing and ack/retransmit the package does not have — it is message types and constructors (0.1.5) |
| `ssh` | 2026-11 | `b4075f3f` | 0.1.5: the natives are loft's `net` component; README and manifest rewritten and read against `src/c/loft_ssh.h` |
| `server` | 2026-11 | `0b6f2463` | Read at 0.7.3 (`next` is an `operator next`; loft-libs-net#29). Its three `use server;` examples iterated `for req in srv`, unreachable through a bare `use` (D-opr-1, fixed in loft); they import the names, and all five README blocks compile warning-clean. Floored on `>=2026.10.20261002` |
| `web` | 2026-11 | `0c37bcf8` | `byte_at`'s argument order was reversed in the README; the browser `fetch()` backend described as shipped, with what the browser does differently; `pack_u32_le` keeps the low 32 bits of a 64-bit `integer` (0.4.3) |
| `hex_body` | 2026-11 | `f5291ead` | Guide written; history in README and source restated (0.3.3) |
| `hex_draw` | 2026-11 | `a237c97a` | The bench's Rust twin only; catalogue matches (23 fns) |
| `hex_edge` | 2026-11 | `15b93718` | Guide written; a material does not open a gate — `passable` reads only the surface mark; `SURF_NONE` slot is i32, not u16 (0.2.2) |
| `hex_field` | 2026-11 | `f5291ead` | Status said stencils, the document format and the edge layer were "landing next"; all ship. `tests/08-hex-grid-parity.loft` keeps the restated lattice equal to `hex_grid` (0.1.4) |
| `hex_fit` | 2026-11 | `f5291ead` | Guide written; comments cited a `tests/fit.loft` the package lacks (0.1.3) |
| `hex_form` | 2026-11 | `f5291ead` | README and USAGE cited hexbody's SPEC / ROUNDTRIP.md, unreachable from the package (0.1.6) |
| `hex_grid` | 2026-11 | `dc5e100a` | Five packages build on it, not "four"; `hex_field` and `hex_world` do not (0.1.3) |
| `hex_place` | 2026-11 | `a931ce7b` | Guide written; USAGE omitted the seat_* family and five more functions (0.1.2) |
| `hex_recover` | 2026-11 | `f5291ead` | Guide written; comments cited a `tests/trip.loft` the package lacks (0.1.4) |
| `hex_roof` | 2026-11 | `f5291ead` | Guide written; `roof_match` answering `ROOF_UNKNOWN` dropped the closest ridge's far end — fixed in code and guarded (0.1.6) |
| `hex_shape` | 2026-11 | `c4c907e8` | Guide written; the wall-direction error is 1.1021°, the header said 4.11° (0.1.4) |
| `hex_terrain` | 2026-11 | `f5291ead` | Guide written; the README example was refused under @C98 (0.1.5) |
| `hex_way` | 2026-11 | `f5291ead` | Guide written; the README listed six of seven examples and half the surface (0.1.3) |
| `hex_world` | 2026-11 | `f5291ead` | Guide written; the README named two consumers that do not use it. Ships `src/overland.loft` and `src/wall.loft`, which fail `--check` and nothing reaches — left for the owner to remove (0.2.2) |
| `pluginabi` | 2026-11 | `66fabda1` | 0.1.10: `request` decodes each payload once; catalogue matches (12 fns) |
| `html` | 2026-11 | `defa6704` | @HTM-001..002 written: escaping is one pass but not idempotent (escape once, at the output), and the apostrophe keeps a single-quoted attribute closed. "`&` is escaped first" described a replace chain the function is not (0.1.2) |
| `markdown` | 2026-11 | `dd260f04` | @MKD-001..003 written: a non-empty `base_dir` routes relative links through `/file/` (undocumented until now), a heading's text is raw with `render`'s slug, `html_escape` leaves `'`. Only `@P<n>` / `@PLAN<n>` mentions are linked (0.2.4) |

## Watermark notes carried by LIBRARY_DOC_REVIEW.md until 2026-12-25

The rows whose notes the halfway pass of 2027-01 rewrote, as they stood:

| library | reviewed through | at commit | notes |
|---|---|---|---|
| `default` | 2026-12 | `5a1cfc86` | `path_inside(root, path)` confines untrusted relative paths (`@FR-Path-Inside`); `store_load_url` pins `.dschema` with `schema_sha256`; refused paths return `FileResult.Other` (`@FR-Path-Refuse`); `exp` calls libm; all `///` prose verified on both backends |
| `lib/lexer.loft` | 2026-12 | `5a1cfc86` | `@LEX-001..002` cite `lib/parser.loft` (`16-parser.loft`); 26 `pub fn`s and token/escape docs match their bodies |
| `lib/parser.loft` | 2026-12 | `5a1cfc86` | `parse` (`@PAR-001` -> `tests/docs/16-parser.loft`) documents the supported grammar and matches `16-parser.loft` |
| `lib/code.loft` | 2026-12 | `5a1cfc86` | `type_name` and `def_type` guard out-of-range indices; `Code` and `Structure` documented; `deferred` in `examples-exempt.tsv` pending an emitter caller |
| `lib/docs.loft` | 2026-11 | `a8cc8a38` | `exempt` in `examples-exempt.tsv` — one unfinished function writing heading-only pages. Comments restated as rules instead of the loft#1339 story; its gating nullable warnings (and two in `lib/lexer.loft`) discharged |
| `lib/process` | 2026-12 | `5a1cfc86` | 20 `pub` items match `src/process_run.rs` and `loft.toml` carries `description`; `deferred` in `examples-exempt.tsv` pending an external caller |
| `lib/audience_crystal` | 2026-12 | `5a1cfc86` | `@ACR-001..003` cite `01-editor-helpers.loft`; `crystal_mesh_to_lines` documents `graphics` line upload and `loft.toml` carries `description` |
| `script` | 2026-12 | `276986c2` | 0.4.0: all 11 `pub` items documented, `set(words)` builder trigger and `use script;` import rule documented in README/source, `@SCP-001..002` tagged; owes `docs/*.loft` guide |
| `glb` | 2026-12 | `52556752` | 0.1.9: `save_glb` and `save_scene_glb` surface, manifest metadata, and guide match |
| `drawing` | 2026-12 | `0cb67ffb` | 0.5.4: `width32 = true`, `i64` colour fields for 32-bit parity, and `--ship` benchmark docs match API and guide |
| `gpu` | 2026-12 | `30b80cb9` | 0.4.3: all 73 `pub` items carry `///` docs (`pointer_y`, `present_into`, `capture`, `into`, `close`), README and new `docs/01-getting-started.loft` guide compile and run on both backends, `@GPU-001..002` tagged |
| `gpu_gl` | 2026-12 | `1a283f6d` | 0.3.6: all 6 `pub fn`s (`table`, `renderer`, `checked`, `check`, `faults`, `check_catches`) documented for the OpenGL 3.3 / GLES3 / WebGL2 backend; owes `examples-exempt.tsv` verdict and README Rust-backend cleanup |
| `gpu_host` | 2026-12 | `0cb67ffb` | 0.1.1: all 4 `pub fn`s (`backends`, `open`, `open_fullscreen`, `open_on`) documented (`Metal -> OpenGL -> Vulkan` order and `GPU_HOST` override); owes worked-example verdict and `docs/*.loft` guide |
| `gpu_metal` | 2026-12 | `5a3e66c3` | 0.2.3: all 5 `pub fn`s (`table`, `checked`, `check`, `faults`, `check_catches`) documented for the macOS Metal backend (`msl` + `gpu_position`); owes `examples-exempt.tsv` verdict and README Rust-backend cleanup |
| `gpu_paint` | 2026-12 | `30b80cb9` | 0.2.1: all 9 `pub` items, `p.resize` table row, C-backend target prose, and `@GPP-001` match README and tests; owes `docs/*.loft` guide |
| `gpu_record` | 2026-12 | `f2f1dd23` | 0.3.1: all 5 `pub fn`s (`table`, `log`, `reset`, `live`, `refuse_source`) documented for headless GPU call logging (exercised by `gpu/docs/01-getting-started.loft`); owes worked-example verdict |
| `gpu_vulkan` | 2026-12 | `1a283f6d` | 0.2.4: all 5 `pub fn`s (`table`, `checked`, `check`, `faults`, `check_catches`) documented for the Linux Vulkan 1.3 backend (`spirv` via `spirv.py`); owes `examples-exempt.tsv` verdict and README Rust-backend cleanup |
| `graphics` | 2026-12 | `30b80cb9` | 0.14.5: all 123 `pub` items carry `///` docs (including `blend_pixel`, `save_png`, `load_png`, `load_png_bytes`, `rgba`) over `gpu`, `width32 = true`, README and guide match |
| `gridmesh` | 2026-12 | `0cb67ffb` | 0.2.9: `width32 = true` and `loft.toml` metadata; 32-item surface and docs match |
| `imaging` | 2026-12 | `1cca065f` | 0.5.6: lodepng `[c] shim`, `width32 = true`, `Pixel.rgba() -> i64`, and `File.png(max_pixels = 67108864)` (`@IMG-006`) match README, guide, and manifest |
| `scene3d` | 2026-12 | `0cb67ffb` | 0.6.2: all 23 `pub` items (`Scene`, tiles, cell light, 64-torch reach/flicker, billboard cards, hero cut-away, fixed/free cameras) carry `///` docs matching README; owes `@S3D` citation and `docs/*.loft` guide |
| `stage` | 2026-12 | `30b80cb9` | 0.21.3: `gl_stage(w)` / `gl_render(g, w, ...)`, `i64` `opaque`, `width32 = true`, and the 6 place-returning `node`/`layer`/`view` (`_ref`) accessors match README and guide |
| `text2d` | 2026-12 | `0cb67ffb` | 0.4.9: `width32 = true` and `graphics >=0.14.3` floor; vector-glyph surface and docs match |
| `tiles` | 2026-12 | `30b80cb9` | 0.7.2: all 30 `pub` items carry `///` docs (`colour_count`, `free_sheet`, `free_surface`, `free_layer`, `get_cell`), `use tiles;` README example and `test_rgb565` verified, `@TIL-001` tagged; owes `docs/*.loft` guide |
| `time` | 2026-12 | `64596af1` | 0.4.2: `categories = ["time", "game"]` in `loft.toml`; operator and proleptic-Gregorian docs and `@TIM-001..002` match |
| `server` | 2026-12 | `ab1806d1` | 0.8.0: `net` component works on both `--interpret` and `--native`, `srv.allow_origins` and `WsEvent.headers` / `ev.header(name)` documented in README and `src/server.loft` |
| `hex_body` | 2026-12 | `9e5a1910` | 0.3.x: `width32 = true` and `loft.toml` metadata; guide and surface docs match |
| `hex_draw` | 2026-12 | `9e5a1910` | 0.1.10+: straight cell walls, openings, and rooms (`cellwalls`, `cellopen`, `cellrooms`) documented in `USAGE.md` and `docs/02-walls-from-cells.loft`; `width32 = true` and `[dependencies]` match |
| `hex_edge` | 2026-12 | `9e5a1910` | 0.2.7+: `loft.toml` metadata and explicit `[dependencies]`; guide and `passable` surface docs match |
| `hex_field` | 2026-12 | `9e5a1910` | 0.1.12: `trace_edges` (`EdgeMap`), stencil queries, `const` `height_get`/`label_get`, and `width32 = true` match README and guide |
| `hex_ground` | 2026-12 | `9e5a1910` | 0.1.4: all 23 `pub` items (`Ground`, terraces, hill, seat, dig, `ground_cliffs`, `ground_sharpen`, `ground_height_on`), `USAGE.md`, and `docs/01-getting-started.loft` match; owes `@HGR` citation |
| `hex_roof` | 2026-12 | `9e5a1910` | 0.1.10+: `width32 = true`, explicit `[dependencies]`, and guide/surface docs match |
| `hex_shape` | 2026-12 | `9e5a1910` | 0.1.11: multi-rectangle `box_part` / `parts_fill` / `parts_reach` documented in `USAGE.md`; `[dependencies]` and `loft.toml` metadata match |
| `hex_way` | 2026-12 | `9e5a1910` | 0.1.7+: `width32 = true` and explicit `[dependencies]`; guide and README match |
| `hex_world` | 2026-12 | `9e5a1910` | 0.2.x: `width32 = true`; guide and README match (unreached `src/overland.loft` and `src/wall.loft` remain for owner removal) |
| `tile_world` | 2026-12 | `da81b94a` | 0.14.2: all 60 `pub` items carry `///` docs (`changed_since` monotonic-counter contract, `shades`, `copy`, `walkable_kind`, `thing_height`, `VOID`), all 7 `tests/*.loft` run `test_*` functions, `@TLW-001..002` tagged; owes `docs/*.loft` guide |

The pass read each library's README against its `pub` surface and the changes since the
row's commit.  A library with no change to its surface or documents keeps its note under the
new commit.  The in-tree `lib/loft_*` packages (the compiler's own parts) have no row: they were not
read.  `lavition_ui` has none either: every published version of it is withdrawn.
