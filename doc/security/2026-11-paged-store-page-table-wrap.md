# A paged remote store's page table wrapped on a 32-bit target, and paged reads trusted their transport unsaid

## What was wrong

A paged remote store (`store_load_key` on a URL) reads an image page by page with HTTP range requests, and the size of the image is whatever the server states. The C reader in `src/c/loft_paged.h` keeps one pointer per 64 KiB page and allocated that table with `calloc((size_t) npages, …)`, while every later bound check used the 64-bit page count. On a 32-bit target, the browser page among them, a stated size of 2^50 bytes plus five pages cut the table to five entries, and the 64-bit page numbers then indexed past it.

Separately, nothing pinned what a paged read receives. `store_load_url`'s SHA-256 pin covers a whole-image download, not a paged one, and that trust was stated nowhere: a page read over plain `http://` from another machine could be changed by anyone on the network path, without a word.

## Who could reach it and how

The wrap: a hostile store server, or anyone on a plain-`http://` path to it, stating a size whose page table does not fit a 32-bit `size_t`, against a program built for a 32-bit target (`--html` pages, 32-bit C builds) that opens a paged store from it. The result was memory access outside the table: in the browser a trap, on a native 32-bit build reads and writes through stray pointers.

The trust: anyone between the program and a plain-`http://` paged store on another machine could change the pages it reads. The soundness walk (`store_verify`, @C178) keeps a bad page from reaching memory it does not own, but not from carrying wrong data.

## Cause in the code

`loft_pg_open` in `src/c/loft_paged.h` computed `npages` in 64 bits and cast it to `size_t` for the allocation without checking that it fits. The paged loaders' documentation and `doc/claude/REMOTE_STORES.md` described range reads without saying whom they trust.

## Cure

- A stated size whose page table does not fit this target's `size_t` is refused when the store opens (`npages > SIZE_MAX / sizeof(uint8_t *)` in `loft_pg_open`): the load answers `false`, the reason names it ("the store is larger than this build can address"), and the program runs on.
- The trust model is stated in `REMOTE_STORES.md` § Trust and in `store_load_key`'s documentation: a paged store trusts its server the way a mapped file trusts its filesystem, and an untrusted source is read with `store_load_url` and its pin.
- The first plain-`http://` paged read from another machine in a run prints one line, `loft: <host> is read over plain http: anyone on the network path can change what is read; serve it over https`, on both backends (`plain_http_remote_host` and `note_plain_http` in `src/paged_reader.rs`, `loft_pg_note_plain_http` in `src/c/loft_paged.h`, called from `loft_pg_begin`). Loopback and `https://` say nothing.

Still open: paged reads carry no integrity check of their own. The decision (2026-11-26) rejected per-page hash tables and refusing plain `http://` (a working path); the real fix is zero-trust paged stores, each page sealed under a per-version image key, planned as loft-lang/plans#230.

Fixed on `main` in `9e84211ef8` (PR #2657), first in daily build `9e84211ef8` (2026-11-26), release v2026.12.0.

## Tests that guard it

- `tests/paged_browser.rs` — `a_stated_size_past_a_32_bit_page_table_is_refused_in_the_browser` — the node harness states 2^50 bytes and five pages for a real image; the page built with `--html` refuses the load with its reason and runs on. Without the refusal the page traps with `memory access out of bounds`.
- `tests/store_paged_hostile.rs` — `a_plain_http_read_of_another_machine_says_so_once` — the line is printed once per host on both backends, and not for loopback or `https://`.
- `src/paged_reader.rs` — `a_plain_http_remote_host_is_told_from_loopback_and_https` — the host classifier.
