// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// Benchmark 13: the standard library's TEXT routines — the C reference twin.
//
// Each routine is what a C author writes for the same job with libc alone: text is a byte
// buffer with an explicit length, a piece of it is a (pointer, length) slice, `memchr` walks
// the separators, a small string builder collects output, numbers are formatted with
// `snprintf` and parsed with `strtod`.  Same inputs, same order of work, same result per op
// as bench.loft — the hash is the receipt.
#include "../cref.h"
#include <math.h>
#include <stdarg.h>
#include <stddef.h>

// A borrowed piece of text.
typedef struct {
  const char *p;
  size_t len;
} Str;

// A string builder: a growable byte buffer, kept NUL-terminated.
typedef struct {
  char *data;
  size_t len, cap;
} Sb;

static void sb_reserve(Sb *b, size_t extra) {
  if (b->len + extra + 1 <= b->cap) return;
  size_t cap = b->cap ? b->cap * 2 : 256;
  while (cap < b->len + extra + 1) cap *= 2;
  b->data = realloc(b->data, cap);
  if (!b->data) abort();
  b->cap = cap;
}
static void sb_add(Sb *b, const char *s, size_t len) {
  sb_reserve(b, len);
  memcpy(b->data + b->len, s, len);
  b->len += len;
  b->data[b->len] = '\0';
}
#if defined(__GNUC__) || defined(__clang__)
__attribute__((format(printf, 2, 3)))
#endif
static void sb_printf(Sb *b, const char *fmt, ...) {
  sb_reserve(b, 63);
  for (;;) {
    va_list ap;
    va_start(ap, fmt);
    int w = vsnprintf(b->data + b->len, b->cap - b->len, fmt, ap);
    va_end(ap);
    if (w < 0) abort();
    if ((size_t)w < b->cap - b->len) {
      b->len += (size_t)w;
      return;
    }
    sb_reserve(b, (size_t)w);
  }
}
static void sb_free(Sb *b) {
  free(b->data);
  b->data = NULL;
  b->len = b->cap = 0;
}

// The next piece of [*cur, end) up to `sep`; a trailing separator leaves one empty piece.
// `*cur` is NULL once the last piece is handed out.
static int split_next(const char **cur, const char *end, char sep, Str *piece) {
  if (!*cur) return 0;
  const char *p = *cur;
  const char *q = memchr(p, sep, (size_t)(end - p));
  piece->p = p;
  piece->len = (size_t)((q ? q : end) - p);
  *cur = q ? q + 1 : NULL;
  return 1;
}

// The byte position of `needle` in the piece, or -1.
static ptrdiff_t str_find(const char *hay, size_t hay_len, const char *needle, size_t len) {
  if (len == 0) return 0;
  const char *p = hay, *end = hay + hay_len;
  while ((size_t)(end - p) >= len) {
    p = memchr(p, needle[0], (size_t)(end - p) - len + 1);
    if (!p) return -1;
    if (memcmp(p, needle, len) == 0) return p - hay;
    p++;
  }
  return -1;
}

static Sb make_text(int64_t lines, int64_t salt) {
  Sb out = {0};
  for (int64_t i = 0; i < lines; i++)
    sb_printf(&out, "  Item-%lld: alpha,beta;GAMMA delta=%lld.%lld  \n", (long long)(i + salt),
              (long long)((i * 7 + salt) % 1000), (long long)(i % 100));
  return out;
}

static Sb make_numbers(int64_t count, int64_t salt) {
  Sb out = {0};
  for (int64_t i = 0; i < count; i++) {
    if (i > 0) sb_add(&out, " ", 1);
    sb_printf(&out, "%lld.%lld", (long long)((i * 37 + salt) % 5000), (long long)(i % 4 * 25));
  }
  return out;
}

// A list of words: the slices point into one buffer.
typedef struct {
  Sb text;
  Str *items;
  size_t count;
} Words;

static Words make_words(int64_t count, int64_t salt) {
  Words w = {{0}, malloc((size_t)count * sizeof(Str)), (size_t)count};
  if (!w.items) abort();
  for (int64_t i = 0; i < count; i++) {
    size_t at = w.text.len;
    sb_printf(&w.text, "w%lld", (long long)((i * 13 + salt) % 977));
    w.items[i].len = w.text.len - at;
  }
  const char *p = w.text.data; // the buffer no longer moves
  for (size_t i = 0; i < w.count; i++) {
    w.items[i].p = p;
    p += w.items[i].len;
  }
  return w;
}
static void words_free(Words *w) {
  sb_free(&w->text);
  free(w->items);
}

// Split into a list of slices, then walk the list.
static int64_t t_split(const Sb *src) {
  Str *parts = NULL;
  size_t count = 0, cap = 0;
  const char *cur = src->data, *end = src->data + src->len;
  Str piece;
  while (split_next(&cur, end, '\n', &piece)) {
    if (count == cap) {
      cap = cap ? cap * 2 : 16;
      parts = realloc(parts, cap * sizeof(Str));
      if (!parts) abort();
    }
    parts[count++] = piece;
  }
  int64_t n = (int64_t)count;
  for (size_t i = 0; i < count; i++) n += (int64_t)parts[i].len;
  free(parts);
  return n;
}

static int64_t t_lines(const Sb *src) {
  int64_t n = 0;
  const char *cur = src->data, *end = src->data + src->len;
  Str line;
  while (split_next(&cur, end, '\n', &line)) n += (int64_t)line.len + 1;
  return n;
}

static int64_t t_search(const Sb *src) {
  int64_t n = 0;
  const char *cur = src->data, *end = src->data + src->len;
  Str line;
  while (split_next(&cur, end, '\n', &line)) {
    if (str_find(line.p, line.len, "GAMMA", 5) >= 0) n++;
    n += (int64_t)str_find(line.p, line.len, "delta=", 6);
  }
  return n;
}

static int64_t t_replace(const Sb *src) {
  Sb out = {0};
  const char *p = src->data, *end = src->data + src->len;
  for (;;) {
    ptrdiff_t at = str_find(p, (size_t)(end - p), "alpha", 5);
    if (at < 0) break;
    sb_add(&out, p, (size_t)at);
    sb_add(&out, "omega-omega", 11);
    p += at + 5;
  }
  sb_add(&out, p, (size_t)(end - p));
  int64_t n = (int64_t)out.len;
  sb_free(&out);
  return n;
}

static int is_space(char c) { return c == ' ' || (c >= '\t' && c <= '\r'); }

// Trim each line and lower-case it into a scratch buffer.  Only ASCII letters have a case
// here; any other byte passes through.
static int64_t t_lower(const Sb *src) {
  int64_t n = 0;
  Sb low = {0};
  const char *cur = src->data, *end = src->data + src->len;
  Str line;
  while (split_next(&cur, end, '\n', &line)) {
    while (line.len > 0 && is_space(line.p[0])) line.p++, line.len--;
    while (line.len > 0 && is_space(line.p[line.len - 1])) line.len--;
    low.len = 0;
    sb_reserve(&low, line.len);
    for (size_t i = 0; i < line.len; i++) {
      char c = line.p[i];
      low.data[i] = (c >= 'A' && c <= 'Z') ? (char)(c + 32) : c;
    }
    low.len = line.len;
    low.data[low.len] = '\0';
    n += (int64_t)low.len;
    if (low.len >= 4 && memcmp(low.data, "item", 4) == 0) n++;
  }
  sb_free(&low);
  return n;
}

// Walk the code points of UTF-8 text: a continuation byte (10xxxxxx) starts none, and a
// lead byte of 0x80 or more starts a code point beyond ASCII, so it compares above '9'.
static int64_t t_chars(const Sb *src) {
  int64_t n = 0;
  for (size_t i = 0; i < src->len; i++) {
    unsigned char c = (unsigned char)src->data[i];
    if ((c & 0xC0) == 0x80) continue;
    if (c == 'a' || c == 'e' || c == 'i') n++;
    if (c > '9') n += 2;
  }
  return n;
}

static int64_t t_bytes(const Sb *src) {
  int64_t n = 0;
  for (size_t i = 0; i < src->len; i++)
    if (src->data[i] == 44) n++;
  return n;
}

static int64_t t_format(int64_t count, int64_t salt) {
  Sb out = {0};
  for (int64_t i = 0; i < count; i++) sb_printf(&out, "%lld:%.2f;", (long long)(i + salt), (double)i * 0.25);
  int64_t n = (int64_t)out.len;
  sb_free(&out);
  return n;
}

// A token that is not wholly a number counts as 0.
static int64_t t_parse(const Sb *nums) {
  double acc = 0.0;
  const char *cur = nums->data, *end = nums->data + nums->len;
  Str tok;
  while (split_next(&cur, end, ' ', &tok)) {
    char *stop;
    double v = strtod(tok.p, &stop); // the buffer is NUL-terminated
    if (tok.len > 0 && stop == tok.p + tok.len) acc += v;
  }
  return (int64_t)llround(acc * 4.0);
}

// Join with ", ": size the result, then copy the pieces in.
static int64_t t_join(const Words *words) {
  size_t total = words->count ? (words->count - 1) * 2 : 0;
  for (size_t i = 0; i < words->count; i++) total += words->items[i].len;
  char *out = malloc(total + 1);
  if (!out) abort();
  char *p = out;
  for (size_t i = 0; i < words->count; i++) {
    if (i > 0) {
      memcpy(p, ", ", 2);
      p += 2;
    }
    memcpy(p, words->items[i].p, words->items[i].len);
    p += words->items[i].len;
  }
  *p = '\0';
  int64_t n = (int64_t)(p - out);
  free(out);
  return n;
}

// Time `n` ops of OP, which sees the repetition number `r`, fold them into the sink and
// print the routine's row with the canonical op's result.
#define TIMED(NAME, ITEMS, OP, CANON)                          \
  do {                                                         \
    int64_t t0_ = cref_now_us(), s_ = 0;                       \
    for (int64_t i_ = 0; i_ < n; i_++) {                       \
      int64_t r = cref_black_box(i_);                          \
      s_ = cref_wrapping_add(s_, (OP));                        \
    }                                                          \
    int64_t us_ = cref_now_us() - t0_;                         \
    sink = cref_wrapping_add(sink, s_);                        \
    cref_row_line(NAME, n, us_, ITEMS, CANON);                 \
  } while (0)

int main(int argc, char **argv) {
  int64_t n = cref_arg_n(argc, argv, 200);
  Sb text[2] = {make_text(200, 0), make_text(200, 1)};
  Sb nums[2] = {make_numbers(2000, 0), make_numbers(2000, 1)};
  Words words[2] = {make_words(2000, 0), make_words(2000, 1)};
  cref_header();
  int64_t sink = 0;

  TIMED("split", 200, t_split(&text[r & 1]), t_split(&text[0]));
  TIMED("split_walk", 200, t_lines(&text[r & 1]), t_lines(&text[0]));
  TIMED("find_contains", 200, t_search(&text[r & 1]), t_search(&text[0]));
  TIMED("replace", 200, t_replace(&text[r & 1]), t_replace(&text[0]));
  TIMED("trim_lower", 200, t_lower(&text[r & 1]), t_lower(&text[0]));
  TIMED("char_walk", (int64_t)text[0].len, t_chars(&text[r & 1]), t_chars(&text[0]));
  TIMED("byte_walk", (int64_t)text[0].len, t_bytes(&text[r & 1]), t_bytes(&text[0]));
  TIMED("format_num", 2000, t_format(cref_black_box(2000), r & 1), t_format(2000, 0));
  TIMED("parse_num", 2000, t_parse(&nums[r & 1]), t_parse(&nums[0]));
  TIMED("join", 2000, t_join(&words[r & 1]), t_join(&words[0]));

  cref_time_line(0, sink);
  for (int i = 0; i < 2; i++) {
    sb_free(&text[i]);
    sb_free(&nums[i]);
    words_free(&words[i]);
  }
  return 0;
}
