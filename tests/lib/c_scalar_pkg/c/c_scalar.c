/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * The native part of `c_scalar_pkg`: six C functions behind `#c` declarations.  The
 * values are the oracles the package's tests assert (tests/answer.loft). */
#include <math.h>
#include <stdint.h>

int64_t ns_answer(void) {
    return 42;
}

/* -1: the value that makes an integer-width mismatch visible, as 4294967295. */
int64_t ns_sentinel(void) {
    return -1;
}

/* The low 16 and 8 bits of `x`, as a signed number: results narrower than `int`, which a machine
 * hands back in a register whose upper half means nothing. */
short ns_low16(unsigned int x) {
    int low = (int) (x & 0xffffu);
    return (short) (low > 32767 ? low - 65536 : low);
}

signed char ns_low8(unsigned int x) {
    int low = (int) (x & 0xffu);
    return (signed char) (low > 127 ? low - 256 : low);
}

/* Writes 100, 101, … into the `n` elements loft hands over. */
void ns_fill(int64_t *out, int64_t n) {
    for (int64_t i = 0; i < n; i++) out[i] = 100 + i;
}

/* Half of `x`, rounded down: a call into the C math library, which the shim must name itself
 * (`floor` resolves from `libm`, not from the C library).  Called through a volatile pointer:
 * a compiler that knows the instruction set computes a direct `floor` in place (`vroundsd`),
 * and that shim calls nothing the guard could ask it to name. */
int64_t ns_floor_half(int64_t x) {
    double (*volatile through)(double) = floor;
    return (int64_t) through((double) x / 2.0);
}
