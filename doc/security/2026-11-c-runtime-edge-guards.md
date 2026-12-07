# Three C runtime defects on inputs at the edge of their range

## What was wrong

Three functions of the C runtime went wrong on unusual input:

- `mkdir` / `mkdir_all` of a path that resolves to nothing read past the end of the path buffer.
- A number formatted with a radix marker (as in `{255:#06x}`, `0x00ff`) takes the marker's width from the field's width; when that width was null, the subtraction overflowed and produced a width near the largest value.
- `loft_reserve`, which grows a text's room, doubled its capacity until it covered the need; once the doubling wrapped to zero (on a 32-bit target, past 2 GiB) it looped for ever.

## Who could reach it and how

A compiled (`--native` / `--ship`) program given such input. The empty path is reached from loft code with `.`, `q/..` or `""` when paths resolve against the working directory (`#cwd` / `LOFT_PATHS=cwd`). The null width is not handed over by the format parser in normal use, and the endless reserve loop needs a 32-bit target and a text of over 2 GiB.

## Cause in the code

`loft_fs_mkdir` (`src/c/loft_io.h`) walked a path's parents starting one past its first character, which for a path of no characters is past its end. `loft_format_prefixed` (`src/c/loft_rt.h`) computed `width - (int64_t) loft_chars(prefix)` without testing for the null width. `loft_reserve` (`src/c/loft_text.h`) ran `while (cap < need) cap *= 2;` with no bound.

## Cure

`loft_fs_mkdir` treats a path that resolves to nothing as the working directory (`.`), as the interpreter does; only `mkdir("")` answers `NotFound`. `loft_format_prefixed` keeps a null width null. `loft_reserve` stops with `loft: out of memory` when the size sum wraps and asks for exactly the need instead of doubling past the largest size. The three guards reached `main` in `e6d995a7af` (PR #2606); the first `mkdir` guard answered `NotFound` where the interpreter answers `Ok`, and was corrected in `9e84211ef8`, which also added the tests.

Fixed on `main` in `9e84211ef8` (PR #2657), first in daily build `9e84211ef8` (2026-11-26), release v2026.12.0.

## Tests that guard it

- `tests/c_runtime_edges.rs` — `mkdir_of_a_path_that_names_the_working_directory` — `mkdir_all` and `mkdir` of `""`, `.` and `q/..` under `LOFT_PATHS=cwd` answer `all Ok Ok Ok` / `one NotFound Other Other q false` on the interpreter, the C build and the C build under AddressSanitizer and UBSan.
- `tests/c_runtime_edges.rs` — `a_radix_marker_beside_a_null_width_pads_nothing` — a harness calls the runtime's formatter with a null width under UBSan; it pads nothing.
- `tests/c_runtime_edges.rs` — `a_text_whose_room_would_double_past_the_largest_size_is_out_of_memory` — a harness asks for a room past half the largest size; the run stops with `loft: out of memory` instead of looping.
- The sanitizer cells skip, saying so, where `cc` has no sanitizer runtime.
