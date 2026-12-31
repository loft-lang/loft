/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * C validation suite for `selfhost/front/loft_host.h` (`@I85`, Part 8 row 19):
 * ports every test of `src/host.rs` and `tests/host_call.rs` into a C host
 * program loading loft programs compiled to C units by the port.
 */
#include "../../front/loft_host.h"
#include <math.h>
#include <time.h>

static int g_passed = 0;

#define CHECK(cond, ...) do { \
    if (!(cond)) { \
        fprintf(stderr, "FAIL %s:%d: ", __FILE__, __LINE__); \
        fprintf(stderr, __VA_ARGS__); \
        fputc('\n', stderr); \
        exit(1); \
    } \
    g_passed++; \
} while (0)

static const char *BASIC_SRC =
    "fn add(a: integer, b: integer) -> integer { a + b }\n"
    "fn greet(name: text) -> text { \"hi {name}\" }\n"
    "fn is_big(n: integer) -> boolean { n > 100 }\n"
    "fn dbl(x: single) -> single { x + x }\n"
    "fn boom(n: integer) -> integer { assert(n > 0, \"must be positive\"); n }\n"
    "fn taint(v: integer) -> integer { v }\n"
    "fn thru_u8(v: u8) -> integer { v }\n"
    "fn thru_i8(v: i8) -> integer { v }\n"
    "fn thru_i16(v: i16) -> integer { v }\n"
    "fn thru_i32(v: i32) -> integer { v }\n"
    "fn thru_u32(v: u32) -> integer { v }\n"
    "fn ret_i8(v: i8) -> i8 { v }\n"
    "fn ret_i16(v: i16) -> i16 { v }\n"
    "fn ret_i32(v: i32) -> i32 { v }\n"
    "fn ret_u8(v: u8) -> u8 { v }\n"
    "fn dotted(src: text) -> text {\n  cs: vector<character> = [];\n  for c in src { cs += [c]; }\n"
    "  out = \"\";\n  for c in cs { out += \"{c}.\"; }\n  if out == \"\" { out } else { out + \"|\" }\n}\n"
    "fn unsup_f64(v: float) -> float { v }\n";

static void test_basic_host_calls(void) {
    loft_host_err err;
    loft_host_program *p = loft_host_from_source(BASIC_SRC, &err);
    CHECK(p != NULL, "compile BASIC_SRC failed: %s", err.message);
    /* Verify split C units were compiled (>= 2 units: shared + file/runtime). */
    CHECK(p->unit_count >= 2, "expected split C units, got %lu", (unsigned long)p->unit_count);

    /* 1. a_call_shares_the_definition_table (src/host.rs) */
    const void *t0 = loft_host_table_ptr(p);
    CHECK(t0 != NULL, "definition table pointer must be non-null");

    /* 2. int_in_int_out */
    loft_host_val out = loft_hv_void();
    loft_host_val a2[2];
    a2[0] = loft_hv_int(2);
    a2[1] = loft_hv_int(3);
    CHECK(loft_host_call(p, "add", a2, 2, &out, &err), "add(2,3): %s", err.message);
    CHECK(out.kind == LOFT_HV_INT && out.i == 5, "got %lld", (long long)out.i);
    CHECK(loft_host_table_ptr(p) == t0, "table pointer changed across call 1");

    a2[0] = loft_hv_int(40);
    a2[1] = loft_hv_int(2);
    CHECK(loft_host_call(p, "add", a2, 2, &out, &err), "add(40,2): %s", err.message);
    CHECK(out.kind == LOFT_HV_INT && out.i == 42, "got %lld", (long long)out.i);
    CHECK(loft_host_table_ptr(p) == t0, "table pointer changed across call 2");

    /* 3. text_in_text_out + into_text / ReturnType mismatch */
    loft_host_val a1 = loft_hv_text("Ada");
    CHECK(loft_host_call(p, "greet", &a1, 1, &out, &err), "greet: %s", err.message);
    CHECK(out.kind == LOFT_HV_TEXT && strcmp(loft_hv_as_text(&out), "hi Ada") == 0,
          "greet got '%s'", loft_hv_as_text(&out));
    char *owned = NULL;
    CHECK(loft_hv_into_text(&out, &owned, &err) && strcmp(owned, "hi Ada") == 0, "into_text");
    free(owned);
    loft_host_val not_txt = loft_hv_int(9);
    CHECK(!loft_hv_into_text(&not_txt, &owned, &err) && err.kind == LOFT_HE_RETURN_TYPE,
          "into_text on int must return LOFT_HE_RETURN_TYPE");

    /* 4. boolean_and_single_returns */
    a1 = loft_hv_int(500);
    CHECK(loft_host_call(p, "is_big", &a1, 1, &out, &err) && out.kind == LOFT_HV_BOOL && out.b == 1,
          "is_big(500)");
    a1 = loft_hv_int(5);
    CHECK(loft_host_call(p, "is_big", &a1, 1, &out, &err) && out.kind == LOFT_HV_BOOL && out.b == 0,
          "is_big(5)");
    a1 = loft_hv_float(9.0);
    CHECK(loft_host_call(p, "dbl", &a1, 1, &out, &err) && out.kind == LOFT_HV_FLOAT && fabs(out.f - 18.0) < 1e-6,
          "dbl(9.0) = %f", out.f);

    /* 5. a_narrow_argument_does_not_inherit_the_previous_calls_bytes */
    a1 = loft_hv_int(1);
    CHECK(loft_host_call(p, "thru_u8", &a1, 1, &out, &err) && out.i == 1, "thru_u8(1) before taint");
    a1 = loft_hv_int(0x0F0F0F0F0F0F0F0FLL);
    CHECK(loft_host_call(p, "taint", &a1, 1, &out, &err) && out.i == 0x0F0F0F0F0F0F0F0FLL, "taint");
    a1 = loft_hv_int(1);
    CHECK(loft_host_call(p, "thru_u8", &a1, 1, &out, &err) && out.i == 1,
          "u8 inherited upper bytes: %lld", (long long)out.i);

    /* 6. narrow_integers_keep_their_sign_across_a_host_call */
    struct { const char *fn; int64_t v; } narrow_cases[] = {
        { "thru_i8", -1 }, { "thru_i8", -128 }, { "thru_i8", 127 },
        { "thru_i16", -1 }, { "thru_i16", -32768 },
        { "thru_i32", -1 }, { "thru_i32", -2147483648LL },
        { "thru_u8", 255 }, { "thru_u32", 4294967294LL },
        { "ret_i8", -1 }, { "ret_i8", -128 },
        { "ret_i16", -1 }, { "ret_i16", -32768 },
        { "ret_i32", -1 }, { "ret_i32", -2147483648LL },
        { "ret_u8", 255 }
    };
    for (size_t i = 0; i < sizeof(narrow_cases) / sizeof(narrow_cases[0]); i++) {
        a1 = loft_hv_int(narrow_cases[i].v);
        CHECK(loft_host_call(p, narrow_cases[i].fn, &a1, 1, &out, &err),
              "%s(%lld): %s", narrow_cases[i].fn, (long long)narrow_cases[i].v, err.message);
        CHECK(out.kind == LOFT_HV_INT && out.i == narrow_cases[i].v,
              "%s(%lld) -> %lld", narrow_cases[i].fn, (long long)narrow_cases[i].v, (long long)out.i);
    }

    /* A text answer beside a list the function builds: two hidden buffers, each in its place. */
    static const char *const dotted[][2] = { { "ab", "a.b.|" }, { "", "" }, { "xyz", "x.y.z.|" } };
    for (int i = 0; i < 3; ++i) {
        a1 = loft_hv_text(dotted[i][0]);
        CHECK(loft_host_call(p, "dotted", &a1, 1, &out, &err), "dotted: %s", err.message);
        CHECK(out.kind == LOFT_HV_TEXT && strcmp(loft_hv_as_text(&out), dotted[i][1]) == 0,
              "dotted(\"%s\") got '%s'", dotted[i][0], loft_hv_as_text(&out));
    }

    /* 7. unknown_function */
    CHECK(!loft_host_has_fn(p, "nope") && loft_host_has_fn(p, "add"), "has_fn");
    CHECK(!loft_host_call(p, "nope", NULL, 0, &out, &err) && err.kind == LOFT_HE_UNKNOWN_FN,
          "unknown_function kind=%d", (int)err.kind);

    /* 8. arg_count_mismatch */
    a1 = loft_hv_int(1);
    CHECK(!loft_host_call(p, "add", &a1, 1, &out, &err)
          && err.kind == LOFT_HE_ARG_COUNT && err.expected == 2 && err.got == 1,
          "arg_count_mismatch kind=%d exp=%lu got=%lu",
          (int)err.kind, (unsigned long)err.expected, (unsigned long)err.got);

    /* 9. arg_type_mismatch */
    a2[0] = loft_hv_text("x");
    a2[1] = loft_hv_int(2);
    CHECK(!loft_host_call(p, "add", a2, 2, &out, &err)
          && err.kind == LOFT_HE_ARG_TYPE && err.index == 0,
          "arg_type_mismatch kind=%d idx=%lu", (int)err.kind, (unsigned long)err.index);

    /* 9b. unsupported signature */
    a1 = loft_hv_float(1.5);
    CHECK(!loft_host_call(p, "unsup_f64", &a1, 1, &out, &err) && err.kind == LOFT_HE_UNSUPPORTED,
          "unsupported signature kind=%d", (int)err.kind);

    /* 10. runtime_error_surfaces (and program remains usable afterwards) */
    a1 = loft_hv_int(0);
    CHECK(!loft_host_call(p, "boom", &a1, 1, &out, &err)
          && err.kind == LOFT_HE_RUNTIME && strstr(err.message, "must be positive") != NULL,
          "boom(0) kind=%d msg='%s'", (int)err.kind, err.message);
    a1 = loft_hv_int(7);
    CHECK(loft_host_call(p, "boom", &a1, 1, &out, &err) && out.kind == LOFT_HV_INT && out.i == 7,
          "boom(7) after fault failed: %s", err.message);

    /* 11. parse error surfaces cleanly */
    loft_host_program *bad = loft_host_from_source("fn broken( -> integer { }", &err);
    CHECK(bad == NULL && err.kind == LOFT_HE_PARSE, "broken source must return LOFT_HE_PARSE");

    loft_host_close(p);
}

static void test_from_library_dir(void) {
    char dir[1024];
    CHECK(loft_host_make_scratch(dir, sizeof dir), "make scratch for library dir");
    char src_dir[1100];
    snprintf(src_dir, sizeof src_dir, "%s/src", dir);
#ifdef _WIN32
    (void)_mkdir(src_dir);
#else
    (void)mkdir(src_dir, 0700);
#endif
    char toml_p[1150], a_p[1150], b_p[1150];
    snprintf(toml_p, sizeof toml_p, "%s/loft.toml", dir);
    snprintf(a_p, sizeof a_p, "%s/a.loft", src_dir);
    snprintf(b_p, sizeof b_p, "%s/b.loft", src_dir);
    const char *toml = "[package]\nname = \"calc\"\nversion = \"0.1.0\"\n[library]\nentry = \"src/a.loft\"\n";
    const char *a_src = "use b;\npub fn calc_sum(x: integer, y: integer) -> integer { b::twice(x) + y }\nfn hidden_helper() -> integer { 9 }\n";
    const char *b_src = "pub fn twice(x: integer) -> integer { x * 2 }\n";
    CHECK(loft_host_write_all(toml_p, toml, strlen(toml)), "write loft.toml");
    CHECK(loft_host_write_all(a_p, a_src, strlen(a_src)), "write a.loft");
    CHECK(loft_host_write_all(b_p, b_src, strlen(b_src)), "write b.loft");

    loft_host_err err;
    loft_host_program *lp = loft_host_from_library_dir(dir, NULL, &err);
    CHECK(lp != NULL, "from_library_dir failed: %s", err.message);
    CHECK(loft_host_has_fn(lp, "calc_sum") && loft_host_has_fn(lp, "twice"), "pub fns exported");
    CHECK(!loft_host_has_fn(lp, "hidden_helper"), "non-pub fn must not be exported in library mode");

    loft_host_val args[2] = { loft_hv_int(10), loft_hv_int(5) };
    loft_host_val out = loft_hv_void();
    CHECK(loft_host_call(lp, "calc_sum", args, 2, &out, &err) && out.i == 25,
          "calc_sum(10, 5) = %lld (%s)", (long long)out.i, err.message);
    loft_host_close(lp);
    loft_host_rm_dir(dir);
}

static char *call_format(loft_host_program *fmt_p, const char *input) {
    loft_host_val arg = loft_hv_text(input);
    loft_host_val out = loft_hv_void();
    loft_host_err err;
    CHECK(loft_host_call(fmt_p, "format", &arg, 1, &out, &err),
          "format call failed: %s", err.message);
    char *s = NULL;
    CHECK(loft_hv_into_text(&out, &s, &err), "format into_text failed: %s", err.message);
    return s;
}

static void test_formatter_host_calls(const char *fmt_loft_path) {
    loft_host_err err;
    loft_host_program *p = loft_host_from_file(fmt_loft_path, NULL, &err);
    CHECK(p != NULL, "compile %s failed: %s", fmt_loft_path, err.message);

    /* 1. formatter_survives_a_deep_nest_with_a_wide_line (3 calls) */
    const char *in1 = "fn f() {\n  if a {\n    if b {\n      if c {\n        if d { out += [CmapRange { first: c, last: c, glyph: (g + delta) % 65536, more: 1 }]; }\n      }\n    }\n  }\n}\n";
    const char *w1 = "fn f() {\n  if a {\n    if b {\n      if c {\n        if d {\n          out += [\n            CmapRange { first: c, last: c, glyph: (g + delta) % 65536, more: 1 },\n          ];\n        }\n      }\n    }\n  }\n}\n";
    for (int k = 0; k < 3; k++) {
        char *g = call_format(p, in1);
        CHECK(strcmp(g, w1) == 0, "deep_nest[%d] mismatch:\n%s", k, g);
        free(g);
    }

    /* 2. formatter_spaces_bitwise_operators_and_keeps_closure_bars_tight */
    const char *in2 = "fn f(a: integer, b: integer) -> integer {\n  x = a|b;\n  y = (a ?? 0)|1;\n  z = a&b ^ a<<2 | b>>1;\n  w = &a == &b;\n  g = |p|p * 2;\n  h = |p, q| { p|q };\n  m = map(v, |e| e&255);\n  n = -a | -b;\n  t: vector<vector<integer>> = [];\n  k = || { 1 };\n  x + y\n}\n";
    const char *w2 = "fn f(a: integer, b: integer) -> integer {\n  x = a | b;\n  y = (a ?? 0) | 1;\n  z = a & b ^ a << 2 | b >> 1;\n  w = &a == &b;\n  g = |p| p * 2;\n  h = |p, q| { p | q };\n  m = map(v, |e| e & 255);\n  n = -a | -b;\n  t: vector<vector<integer>> = [];\n  k = || { 1 };\n  x + y\n}\n";
    char *g2 = call_format(p, in2);
    CHECK(strcmp(g2, w2) == 0, "bitwise/closures mismatch:\n%s", g2);
    free(g2);

    /* 3. formatter_keeps_the_three_way_comparison_one_operator */
    const char *in3 = "fn f(a: integer, b: integer) -> integer {\n  c = a <=> b;\n  d = a<=>b;\n  e = a <= b;\n  c + d\n}\n";
    const char *w3 = "fn f(a: integer, b: integer) -> integer {\n  c = a <=> b;\n  d = a <=> b;\n  e = a <= b;\n  c + d\n}\n";
    char *g3 = call_format(p, in3);
    CHECK(strcmp(g3, w3) == 0, "three-way <=> mismatch:\n%s", g3);
    free(g3);

    /* 4. formatter_glues_a_postfix_discharge_beside_closure_bars */
    const char *in4 = "fn f(v: vector<integer>, x: integer?, c: boolean) -> integer {\n  g = |i|v[i]!;\n  y = v[0]!|1;\n  z = ! c;\n  w = x!*2;\n  m = map(v, |e| f(e)!&255);\n  y + w\n}\n";
    const char *w4 = "fn f(v: vector<integer>, x: integer?, c: boolean) -> integer {\n  g = |i| v[i]!;\n  y = v[0]! | 1;\n  z = !c;\n  w = x! * 2;\n  m = map(v, |e| f(e)! & 255);\n  y + w\n}\n";
    char *g4 = call_format(p, in4);
    CHECK(strcmp(g4, w4) == 0, "postfix ! mismatch:\n%s", g4);
    free(g4);

    /* 5. formatter_keeps_a_function_s_type_variables_tight */
    const char *in5 = "fn first < T > (v: vector<vector<T>>) -> T? {\n  v[0][0]\n}\nfn diff<T: Subtractable>(a: T, b: T) -> boolean {\n  a<b\n}\n";
    const char *w5 = "fn first<T>(v: vector<vector<T>>) -> T? {\n  v[0][0]\n}\nfn diff<T: Subtractable>(a: T, b: T) -> boolean {\n  a < b\n}\n";
    char *g5 = call_format(p, in5);
    CHECK(strcmp(g5, w5) == 0, "fn<T> mismatch:\n%s", g5);
    free(g5);

    /* 6. formatter_spaces_a_bracket_after_a_keyword */
    const char *in6 = "fn f(v: vector<integer>) -> vector<integer> {\n  for c in[1, 2] { x = c; }\n  for d in(v) { y = d; }\n  if(x > 1) { return[x]; }\n  while(x > 0) { x -= 1; }\n  assert(x > 0, \"x\");\n  w = v[0] + g(1);\n  return(v);\n}\n";
    const char *w6 = "fn f(v: vector<integer>) -> vector<integer> {\n  for c in [1, 2] { x = c; }\n  for d in (v) { y = d; }\n  if (x > 1) { return [x]; }\n  while (x > 0) { x -= 1; }\n  assert(x > 0, \"x\");\n  w = v[0] + g(1);\n  return (v);\n}\n";
    char *g6 = call_format(p, in6);
    CHECK(strcmp(g6, w6) == 0, "keyword bracket mismatch:\n%s", g6);
    free(g6);

    /* 7. formatter_is_linear_in_nesting_depth */
    char expr[4096];
    snprintf(expr, sizeof expr, "(a9 + 99)");
    for (int i = 39; i >= 0; i--) {
        char next[4096];
        snprintf(next, sizeof next, "((a%d + %d) + %.4000s)", i % 10, i, expr);
        memcpy(expr, next, sizeof expr);
    }
    char in7[4608];
    snprintf(in7, sizeof in7, "fn wide(a0: integer) -> integer {\n  %s\n}\n", expr);
    time_t t0 = time(NULL);
    char *once = call_format(p, in7);
    char *twice = call_format(p, once);
    time_t dt = time(NULL) - t0;
    CHECK(strcmp(once, twice) == 0, "formatter fixpoint");
    CHECK(dt < 60, "formatter_is_linear_in_nesting_depth took %ld s", (long)dt);
    free(once);
    free(twice);

    /* 8. formatter_dogfood */
    char *g8 = call_format(p, "struct P{x:integer,y:integer}\n");
    CHECK(strstr(g8, "struct P {") != NULL && strstr(g8, "x: integer,") != NULL, "dogfood:\n%s", g8);
    free(g8);

    /* 9. formatter_enum_variant_if_body_is_a_block */
    char *g9 = call_format(p, "enum E { A, B }\nfn f(m: E) {\n  if m == E.A {\n    x = 1;\n    print(\"{x}\");\n  }\n}\n");
    CHECK(strstr(g9, ";,") == NULL && strstr(g9, "x = 1;\n") != NULL && strstr(g9, "print(\"{x}\");") != NULL && strstr(g9, "x = 1; print") == NULL,
          "enum variant block:\n%s", g9);
    free(g9);

    /* 10. formatter_qualified_variant_before_block_is_not_a_struct_lit */
    char *g10 = call_format(p, "enum Light { Point }\nfn f(lt: Light) -> text {\n  out = \"\";\n  if lt == Light::Point { aaaaaa = 111111; bbbbbb = 222222; cccccc = 333333; out += \"translation data here\"; }\n  out\n}\n");
    CHECK(strstr(g10, ";,") == NULL && strstr(g10, "aaaaaa = 111111;") != NULL && strstr(g10, "aaaaaa = 111111,") == NULL,
          "qualified variant block:\n%s", g10);
    free(g10);

    /* 11. formatter_width_counts_characters_not_bytes */
    char *g11 = call_format(p, "fn f(a: integer, b: integer) {\n  assert(a == b, \"mismatch \xe2\x80\x94  \xe2\x80\x94  \xe2\x80\x94  \xe2\x80\x94  \xe2\x80\x94  \xe2\x80\x94  \xe2\x80\x94 end padding to reach target length here\");\n}\n");
    CHECK(strstr(g11, "assert(a == b, \"mismatch") != NULL && strstr(g11, "assert(\n") == NULL,
          "char width vs byte width:\n%s", g11);
    free(g11);

    loft_host_close(p);
}

int main(int argc, char **argv) {
    const char *fmt_path = argc > 1 ? argv[1] : "tools/fmt/whole.loft";
    /* One part alone (`calls`, `library`, `formatter`), or all three. */
    const char *part = argc > 2 ? argv[2] : "";
    if (!*part || !strcmp(part, "calls")) test_basic_host_calls();
    if (!*part || !strcmp(part, "library")) test_from_library_dir();
    if (!*part || !strcmp(part, "formatter")) test_formatter_host_calls(fmt_path);
    CHECK(g_passed > 0, "no part is named %s", part);
    printf("host_call_live: %d checks passed\n", g_passed);
    return 0;
}
