/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * Where the runtime's lexer (loft_lex.h) says a token stands: every diagnostic, and every fix that
 * edits the source, is placed by it. */
#define LOFT_LEX 1
#include "check.h"
#include "loft_lex.h"

static loft_cx *const cx = &loft_main_cx;

static void places(const char *src, const int (*want)[2], int n) {
    loft_lx_toks t;
    memset(&t, 0, sizeof t);
    loft_lex(cx, (const uint8_t *) src, strlen(src), &t);
    CHECK((int) t.n == n + 1, "`%s` is %d tokens and an end", src, (int) t.n - 1);
    for (int i = 0; i < n; i++)
        CHECK((int) t.t[i].line == want[i][0] && (int) t.t[i].col == want[i][1], "`%s`: token %d is at %d:%d, not %d:%d", src, i,
              (int) t.t[i].line, (int) t.t[i].col, want[i][0], want[i][1]);
    free(t.t);
    free(t.txt.p);
}

/* A number and the dots behind it are two tokens, each at its own first character. */
static void the_dots_after_a_number_stand_by_themselves(void) {
    places("0..n", (const int[][2]) { { 1, 1 }, { 1, 2 }, { 1, 4 } }, 3);
    places("12..=3", (const int[][2]) { { 1, 1 }, { 1, 3 }, { 1, 5 }, { 1, 6 } }, 4);
    places("t.0.1", (const int[][2]) { { 1, 1 }, { 1, 2 }, { 1, 3 }, { 1, 4 }, { 1, 5 } }, 5);
    places("5.abs", (const int[][2]) { { 1, 1 }, { 1, 2 }, { 1, 3 } }, 3);
}

/* A string stands at its first character.  `"é中" 7`: the quote, two characters, the quote, a space:
 * the 7 is sixth. */
static void a_column_counts_characters(void) {
    places("\"\xc3\xa9\xe4\xb8\xad\" 7", (const int[][2]) { { 1, 2 }, { 1, 6 } }, 2);
    places("\"a\\tb\" 7", (const int[][2]) { { 1, 2 }, { 1, 8 } }, 2);
}

/* `x.`, a comment, and then `0.5`: still the field 0 of `x`, and the field 5 of that. */
static void a_comment_is_stepped_over(void) {
    places("x. // note\n0.5 // tail\n// a whole line\ny",
           (const int[][2]) { { 1, 1 }, { 1, 2 }, { 2, 1 }, { 2, 2 }, { 2, 3 }, { 4, 1 } }, 6);
    char *many = (char *) malloc(50000 * 5 + 2);
    for (int i = 0; i < 50000; i++) memcpy(many + i * 5, "// c\n", 5);
    memcpy(many + 50000 * 5, "z", 2);
    places(many, (const int[][2]) { { 50001, 1 } }, 1);
    free(many);
}

int main(void) {
    RUN(the_dots_after_a_number_stand_by_themselves);
    RUN(a_column_counts_characters);
    RUN(a_comment_is_stepped_over);
    DONE();
}
