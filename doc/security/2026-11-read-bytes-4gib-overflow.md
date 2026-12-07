# `read_bytes` of a file over 4 GiB wrote past the vector it read into

## What was wrong

A vector counts its elements in 32 bits. `read_bytes` read a whole file into memory, narrowed its length to 32 bits to size the vector, and then copied the full length into it. In the compiled build a file of 4 GiB or more was copied into a record sized for the narrowed count, writing past the record and out of the store's memory. The interpreter narrowed the same way but stopped on a slice bound.

## Who could reach it and how

Anyone who can get a compiled (`--native` / `--ship`) loft program to read a file of more than 4 GiB whole with `read_bytes`, for instance by supplying the file or the path.

## Cause in the code

`src/c/loft_io.h` (`loft_read_bytes`) called `loft_vec_prealloc(r, (uint32_t) len, 1)` and then `memcpy(..., data, len)` with the full `size_t` length. `src/database/io.rs` used `data.len() as u32` for the count.

## Cure

Both backends now hold the count at the largest 32-bit value when the file is longer, which the vector capacity check refuses with `Vector capacity overflow: count=4294967295 size=1`; that came first, in `e6d995a7af` (PR #2606). That fix still read the whole file before refusing it (4.3 GB of resident memory for a 4 GiB file). In `9e84211ef8` the file's size is asked first (`fstat` / `_fstat64` in `src/c/loft_io.h`, file metadata in `src/database/io.rs`) and the same check refuses it before a byte is read; the check after the read stays for a file whose size is not known up front or that grew while it was read.

Fixed on `main` in `9e84211ef8` (PR #2657), first in daily build `9e84211ef8` (2026-11-26), release v2026.12.0.

## Tests that guard it

- `tests/vector_capacity.rs` — `a_file_with_more_bytes_than_a_vector_counts_stops_read_bytes` — a sparse file of 4 GiB + 10 bytes stops the program with the capacity message and no output, on the interpreter and the C backend, while a 10-byte file reads back `read 10`. The test skips, saying so, on a file system that cannot make a sparse file.
