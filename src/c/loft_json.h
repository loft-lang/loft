#ifdef LOFT_JSON
#include <errno.h>
/* ── JSON and loft-literal text (src/json.rs's `JParser`, src/lexer.rs's JSON mode) ──────────
 * A PORT: `JParser` reads its tokens from loft's own lexer in `LexConfig::json()` — the tokens
 * `{ } [ ] : , - .`, no keywords, no comment, no interpolation, JSON string escapes — and
 * `loft_jl_*` below reproduce exactly what that lexer answers there: the token at a cursor, its
 * start (`token_at`; a string's is its first content byte) and the decoded text of a string,
 * escapes and their quirks included (`\b` and `\f` are not loft escapes and read as `?`; an
 * unpaired high surrogate takes the backslash after it).  Numbers, string errors and every
 * delimiter are read from the raw bytes as `JParser` reads them, so a value's parse, its
 * errors, their offsets and the JSON pointer of the failing value are the Rust's.  The
 * emitter defines `LOFT_JSON` only for a unit that parses text. */

#define LOFT_JT_END 0
#define LOFT_JT_NONE 1
#define LOFT_JT_TOK 2
#define LOFT_JT_STR 3
#define LOFT_JT_NUM 4
#define LOFT_JT_IDENT 5
#define LOFT_JT_OTHER 6

/* `Parsed`: the value tree a JSON read builds. */
#define LOFT_JV_NULL 0
#define LOFT_JV_BOOL 1
#define LOFT_JV_NUMBER 2
#define LOFT_JV_INT 3
#define LOFT_JV_STR 4
#define LOFT_JV_IDENT 5
#define LOFT_JV_ARRAY 6
#define LOFT_JV_OBJECT 7
#define LOFT_JV_CTOR 8

typedef struct loft_jv {
    int kind;
    int b;
    double n;
    int64_t i;
    loft_text s;          /* a string, an identifier, a constructor's tag, a number's `digits` */
    size_t off;           /* a constructor's tag offset; the length of `src` */
    const uint8_t *src;   /* a number just read: where the document spells it */
    struct loft_jv *kids; /* an array's items, an object's member values, a constructor's body */
    loft_text *keys;      /* an object's member names */
    size_t *key_offs;     /* an object's member key offsets */
    size_t nkids, cap;
} loft_jv;

/* A code point onto `t` as UTF-8. */
static void loft_jv_push_cp(loft_cx *cx, loft_text *t, uint32_t cp) {
    char buf[8]; /* loft_utf8 writes at most 4; the room keeps gcc's bounds check quiet */
    size_t n = loft_utf8(cx, cp, buf);
    if (n) loft_push(cx, t, buf, n);
}

/* Release a tree of any depth: a value with children waits in a list of its own, so nothing here
 * goes a call deeper per level (`@FR-F-Render-Child`). */
static void loft_jv_free(loft_cx *cx, loft_jv *v) {
    loft_jv room[8], *todo = room, at = *v;
    size_t n = 0, cap = 8;
    memset(v, 0, sizeof *v);
    for (;;) {
        loft_text_free(cx, &at.s);
        for (size_t i = 0; i < at.nkids; i++) {
            if (at.keys) loft_text_free(cx, &at.keys[i]);
            if (!at.kids[i].nkids && !at.kids[i].kids) {
                loft_text_free(cx, &at.kids[i].s);
                continue;
            }
            if (n == cap) {
                loft_jv *more = (loft_jv *) malloc(cap * 2 * sizeof *more);
                if (!more) { fputs("loft: out of memory\n", stderr); abort(); }
                memcpy(more, todo, n * sizeof *more);
                if (todo != room) free(todo);
                todo = more;
                cap *= 2;
            }
            todo[n++] = at.kids[i];
        }
        free(at.kids);
        free(at.keys);
        free(at.key_offs);
        if (!n) break;
        at = todo[--n];
    }
    if (todo != room) free(todo);
}

static loft_jv *loft_jv_push(loft_cx *cx, loft_jv *v, int keyed) {
    if (v->nkids == v->cap) {
        size_t n = v->cap ? v->cap * 2 : 4;
        v->kids = (loft_jv *) realloc(v->kids, n * sizeof *v->kids);
        if (keyed) {
            v->keys = (loft_text *) realloc(v->keys, n * sizeof *v->keys);
            v->key_offs = (size_t *) realloc(v->key_offs, n * sizeof *v->key_offs);
        }
        if (!v->kids || (keyed && (!v->keys || !v->key_offs))) { fputs("loft: out of memory\n", stderr); abort(); }
        v->cap = n;
    }
    loft_jv *k = &v->kids[v->nkids++];
    memset(k, 0, sizeof *k);
    if (keyed) {
        v->keys[v->nkids - 1].p = 0;
        v->keys[v->nkids - 1].len = v->keys[v->nkids - 1].cap = 0;
        v->key_offs[v->nkids - 1] = 0;
    }
    return k;
}

/* The token the lexer answers: its kind, `token_at`, the cursor after it, the token character,
 * and a string's decoded text. */
typedef struct {
    int kind;
    size_t at, end;
    char tok;
    loft_text text;
} loft_jtok;

/* A failure: the message and the byte offset it applies to (`Fault`). */
typedef struct {
    char msg[96];
    size_t at;
} loft_jfault;

/* A line's extent, cached across the tokens on it (`loft_jl_eol_at`). */
typedef struct {
    size_t from, end;
    int valid;
} loft_jline;

typedef struct {
    const uint8_t *b;
    size_t len;
    int lenient;
    size_t value_end;
    size_t cur;   /* the lexer's cursor */
    uint32_t depth; /* the arrays and objects that enclose the value being parsed */
    int typed;      /* a typed read (`T.parse`), which takes a document of any depth */
#if defined(__wasm__)
    uint32_t nest;  /* the same, counted from the top of the document a typed read is in */
#endif
    loft_jtok pk; /* the token at the cursor */
    /* `err_path`: the JSON pointer segments of a failing value, innermost first. */
    loft_text *path;
    size_t npath, path_cap;
    /* `JParser::tuples`: for each tuple being read, the number of its next member. */
    uint32_t *tuples;
    size_t ntuples, tuples_cap;
    /* The line the cursor is on, [line_from, line_end]: no newline lies between them, so a
     * token anywhere in it ends its line at line_end.  A one-line document of N tokens then
     * finds its line end once instead of once per token. */
    loft_jline line;
} loft_jp;

static size_t loft_jl_ws(loft_cx *cx, const uint8_t *b, size_t len, size_t i) {
    while (i < len && (b[i] == ' ' || b[i] == '\t' || b[i] == '\n' || b[i] == '\r')) i++;
    return i;
}

static size_t loft_jl_utf8(loft_cx *cx, const uint8_t *b, size_t len, size_t i) {
    uint8_t c = b[i];
    size_t n = c < 0x80 ? 1 : c >= 0xF0 && c <= 0xF7 ? 4 : c >= 0xE0 ? 3 : c >= 0xC0 ? 2 : 1;
    return i + n > len ? len : i + n;
}

static int loft_jl_hex(loft_cx *cx, uint8_t c) {
    return c >= '0' && c <= '9' ? c - '0' : c >= 'a' && c <= 'f' ? c - 'a' + 10 : c >= 'A' && c <= 'F' ? c - 'A' + 10 : -1;
}

/* The end of the line `i` is on: the lexer reads the text a line at a time (`split('\n')`). */
static size_t loft_jl_eol(loft_cx *cx, const uint8_t *b, size_t len, size_t i) {
    while (i < len && b[i] != '\n') i++;
    return i;
}

/* `read_hex4`: four hex digits at `*i`, leaving `*i` AT the fourth (the caller steps past it);
 * at a non-hex character `*i` stays on it and the answer is -1. */
static int32_t loft_jl_hex4(loft_cx *cx, const uint8_t *b, size_t eol, size_t *i) {
    int32_t v = 0;
    for (int k = 0; k < 4; k++) {
        int d = *i < eol ? loft_jl_hex(cx, b[*i]) : -1;
        if (d < 0) return -1;
        v = (v << 4) | d;
        if (k < 3) (*i)++;
    }
    return v;
}

/* `loft_jl_eol` for a position on the line `line` last answered: the same end, found once per
 * line instead of once per token. */
static size_t loft_jl_eol_at(loft_cx *cx, const uint8_t *b, size_t len, size_t i, loft_jline *line) {
    if (line->valid && i >= line->from && i <= line->end) return line->end;
    line->from = i;
    line->end = loft_jl_eol(cx, b, len, i);
    line->valid = 1;
    return line->end;
}

/* `Lexer::string` in JSON mode (`close` '"') or `Lexer::char` (`close` '\'') from the opening
 * quote `q`, whose line ends at `eol`: the decoded text and the cursor past the closing quote,
 * or 0 when the lexer cannot close the literal on its line.  A character literal steps past an
 * escape's last character even where a string's over-read does not. */
static int loft_jl_quoted(loft_cx *cx, const uint8_t *b, size_t eol, size_t q, uint8_t close, loft_text *out, size_t *end) {
    size_t i = q + 1;
    out->p = 0;
    out->len = out->cap = 0;
    for (;;) {
        size_t run = i;
        while (i < eol && b[i] != close && b[i] != '\\') i++;
        if (i > run) loft_push(cx, out, (const char *) b + run, i - run);
        if (i >= eol) break;
        if (b[i] == close) {
            *end = i + 1;
            return 1;
        }
        i++; /* the backslash */
        if (i >= eol) break;
        uint8_t c = b[i];
        if (c == '"' || c == '\'' || c == '\\' || c == '`' || c == '/') {
            loft_push(cx, out, (const char *) &c, 1);
        } else if (c == 't') {
            loft_push(cx, out, "\t", 1);
        } else if (c == 'r') {
            loft_push(cx, out, "\r", 1);
        } else if (c == 'n') {
            loft_push(cx, out, "\n", 1);
        } else if (c == '0') {
            loft_push(cx, out, "", 1);
        } else if (c == 'x') {
            /* \xNN, ASCII only; the caller steps past the second digit. */
            i++;
            int ok = 0;
            if (i < eol) {
                int d1 = loft_jl_hex(cx, b[i]);
                size_t j = loft_jl_utf8(cx, b, eol, i);
                if (j < eol) {
                    i = j;
                    int d2 = loft_jl_hex(cx, b[i]);
                    if (d1 >= 0 && d2 >= 0 && ((d1 << 4) | d2) < 0x80) {
                        char ch = (char) ((d1 << 4) | d2);
                        loft_push(cx, out, &ch, 1);
                        ok = 1;
                    }
                } else {
                    i = j;
                }
            }
            if (!ok) loft_push(cx, out, "?", 1);
            if (i >= eol) break;
        } else if (c == 'u') {
            i++;
            if (i < eol && b[i] == '{') {
                /* loft's own \u{N…}: 1-6 hex digits and a closing brace. */
                i++;
                size_t h = i;
                uint32_t cp = 0;
                while (i < eol && loft_jl_hex(cx, b[i]) >= 0) {
                    cp = (cp << 4) | (uint32_t) loft_jl_hex(cx, b[i]);
                    i++;
                }
                if (i >= eol || b[i] != '}' || i == h || i - h > 6 || cp > 0x10FFFF || (cp >= 0xD800 && cp <= 0xDFFF)) {
                    loft_push(cx, out, "?", 1);
                } else {
                    loft_jv_push_cp(cx, out, cp);
                }
                if (i >= eol) break;
            } else {
                int32_t cp = loft_jl_hex4(cx, b, eol, &i);
                if (cp < 0) {
                    loft_jv_push_cp(cx, out, 0xFFFD);
                } else if (cp < 0xD800 || cp > 0xDFFF) {
                    loft_jv_push_cp(cx, out, (uint32_t) cp);
                } else if (cp >= 0xDC00) {
                    loft_jv_push_cp(cx, out, 0xFFFD);
                } else {
                    i++; /* past the high surrogate's fourth digit */
                    int paired = 0;
                    if (i < eol && b[i] == '\\') {
                        i++;
                        paired = i < eol && b[i] == 'u';
                    }
                    if (!paired) {
                        /* Over-read: the cursor is past the escape already — for a string;
                         * a character literal steps on regardless. */
                        loft_jv_push_cp(cx, out, 0xFFFD);
                        if (close == '"') continue;
                        if (i >= eol) break;
                        i = loft_jl_utf8(cx, b, eol, i);
                        continue;
                    }
                    i++;
                    int32_t low = loft_jl_hex4(cx, b, eol, &i);
                    if (low >= 0xDC00 && low <= 0xDFFF) {
                        loft_jv_push_cp(cx, out, (uint32_t) (0x10000 + ((cp - 0xD800) << 10) + (low - 0xDC00)));
                    } else if (low >= 0) {
                        loft_jv_push_cp(cx, out, 0xFFFD);
                        loft_jv_push_cp(cx, out, low >= 0xD800 && low <= 0xDFFF ? 0xFFFD : (uint32_t) low);
                    } else {
                        loft_jv_push_cp(cx, out, 0xFFFD);
                    }
                }
                if (i >= eol) break;
            }
        } else {
            loft_push(cx, out, "?", 1);
        }
        i = loft_jl_utf8(cx, b, eol, i); /* the caller's step past the escape's last character */
    }
    loft_text_free(cx, out);
    *end = eol;
    return 0;
}

/* The token at cursor `i` (`Lexer::scan_once` in JSON mode). */
static loft_jtok loft_jl_token(loft_cx *cx, const uint8_t *b, size_t len, size_t i, loft_jline *line) {
    loft_jtok t;
    memset(&t, 0, sizeof t);
    i = loft_jl_ws(cx, b, len, i);
    t.at = i;
    if (i >= len) {
        t.kind = LOFT_JT_END;
        t.at = len;
        t.end = len;
        return t;
    }
    uint8_t c = b[i];
    if (c >= '0' && c <= '9') {
        /* A number as `Lexer::number` reads it: digits, a base marker after a leading 0,
         * separators; a `.` that a digit follows is a fraction, one that a `.`, a letter or
         * `_` follows ends the integer; a fraction or an exponent with no digits is no token;
         * a float takes a letter suffix.  What the parser takes is read again from the raw
         * text. */
        size_t j = i;
        int base = 0;
        while (j < len) {
            uint8_t d = b[j];
            if (d >= '0' && d <= '9') {
                j++;
            } else if ((d == 'x' || d == 'b' || d == 'o') && !base && j == i + 1 && b[i] == '0') {
                base = d == 'x' ? 16 : 2;
                j++;
            } else if (base == 16 && ((d >= 'a' && d <= 'f') || (d >= 'A' && d <= 'F'))) {
                j++;
            } else if (d == '_') {
                j++;
                if (!(j < len && b[j] >= '0' && b[j] <= '9')) break;
            } else {
                break;
            }
        }
        int fl = 0;
        if (j < len && b[j] == '.') {
            uint8_t n = j + 1 < len ? b[j + 1] : 0;
            if (n == '.' || (n >= 'a' && n <= 'z') || (n >= 'A' && n <= 'Z') || n == '_' || n >= 0x80) {
                t.kind = LOFT_JT_NUM;
                t.end = j;
                return t;
            }
            j++;
            size_t f0 = j;
            while (j < len && b[j] >= '0' && b[j] <= '9') j++;
            if (j == f0) {
                t.kind = LOFT_JT_NONE;
                t.end = j;
                return t;
            }
            fl = 1;
        }
        /* An `e` is an exponent only where a digit follows it, after an optional sign: the
           lexer's `exponent` (P5-D3).  Otherwise the number ends before it. */
        size_t ed = j + 1 < len && (b[j + 1] == '+' || b[j + 1] == '-') ? j + 2 : j + 1;
        if (j < len && (b[j] == 'e' || b[j] == 'E') && ed < len && b[ed] >= '0' && b[ed] <= '9') {
            j++;
            if (j < len && (b[j] == '+' || b[j] == '-')) j++;
            size_t e0 = j;
            while (j < len && b[j] >= '0' && b[j] <= '9') j++;
            if (j == e0) {
                t.kind = LOFT_JT_NONE;
                t.end = j;
                return t;
            }
            fl = 1;
        }
        if (fl && j < len && ((b[j] >= 'a' && b[j] <= 'z') || (b[j] >= 'A' && b[j] <= 'Z')) && b[j] != 'f') {
            while (j < len && ((b[j] >= 'a' && b[j] <= 'z') || (b[j] >= 'A' && b[j] <= 'Z') || (b[j] >= '0' && b[j] <= '9') || b[j] == '_'))
                j++;
        }
        if (fl && j < len && b[j] == 'f') j++;
        t.kind = LOFT_JT_NUM;
        t.end = j;
        return t;
    }
    if (c == '"') {
        if (loft_jl_quoted(cx, b, loft_jl_eol_at(cx, b, len, i, line), i, '"', &t.text, &t.end)) {
            t.kind = LOFT_JT_STR;
            t.at = i + 1;
        } else {
            t.kind = LOFT_JT_NONE;
        }
        return t;
    }
    if (c == '\'') {
        /* A character literal (`Lexer::char`): everything to the next `'` on the line, escapes
         * read as a string's, its `token_at` after the quote; none when the line ends first. */
        loft_text lit = { 0, 0, 0 };
        t.at = i + 1;
        t.kind = loft_jl_quoted(cx, b, loft_jl_eol_at(cx, b, len, i, line), i, '\'', &lit, &t.end)
            ? LOFT_JT_OTHER : LOFT_JT_NONE;
        loft_text_free(cx, &lit);
        return t;
    }
    if (c == '{' || c == '}' || c == '[' || c == ']' || c == '(' || c == ')' || c == ':' || c == ',' || c == '-' || c == '.') {
        t.kind = LOFT_JT_TOK;
        t.tok = (char) c;
        t.end = i + 1;
        return t;
    }
    if ((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || c == '_') {
        size_t j = i;
        while (j < len && ((b[j] >= 'a' && b[j] <= 'z') || (b[j] >= 'A' && b[j] <= 'Z') || (b[j] >= '0' && b[j] <= '9') || b[j] == '_'))
            j++;
        t.kind = LOFT_JT_IDENT;
        t.end = j;
        return t;
    }
    if (c == '`') {
        t.kind = LOFT_JT_OTHER;
        t.end = loft_jl_eol_at(cx, b, len, i, line);
        return t;
    }
    /* An unrecognized character: consumed, and no token. */
    t.kind = LOFT_JT_NONE;
    t.end = loft_jl_utf8(cx, b, len, i);
    return t;
}

static void loft_jp_peek(loft_cx *cx, loft_jp *p) {
    loft_text_free(cx, &p->pk.text);
    p->pk = loft_jl_token(cx, p->b, p->len, p->cur, &p->line);
}

/* `Lexer::cont`: past the token at the cursor. */
static void loft_jp_cont(loft_cx *cx, loft_jp *p) {
    p->cur = p->pk.end;
    loft_jp_peek(cx, p);
}

static size_t loft_jp_at_token(loft_cx *cx, const loft_jp *p) { return p->pk.at < p->len ? p->pk.at : p->len; }

static int loft_jp_is(loft_cx *cx, const loft_jp *p, char tok) { return p->pk.kind == LOFT_JT_TOK && p->pk.tok == tok; }

/* `JParser::at_object`: an object at the cursor.  In the lenient dialect a tuple `(a,b)` is one,
 * whose members are named `_0`, `_1`, … by their place (`@FR-F-Render`). */
static int loft_jp_at_object(loft_cx *cx, const loft_jp *p) { return loft_jp_is(cx, p, '{') || (p->lenient && loft_jp_is(cx, p, '(')); }

/* `JParser::is_tuple`: the object opened at `start` is written as a tuple. */
static int loft_jp_is_tuple(const loft_jp *p, size_t start) { return start < p->len && p->b[start] == '('; }

static void loft_jp_advance_past(loft_cx *cx, loft_jp *p, size_t end) {
    while (p->pk.kind != LOFT_JT_END && p->pk.kind != LOFT_JT_NONE && loft_jp_at_token(cx, p) < end) loft_jp_cont(cx, p);
}

static size_t loft_jp_after_value(loft_cx *cx, const loft_jp *p) { return loft_jl_ws(cx, p->b, p->len, p->value_end); }

#define LOFT_JSON_MAX_NESTING 512u

static int loft_jfail(loft_cx *cx, loft_jfault *f, size_t at, const char *msg) {
    snprintf(f->msg, sizeof f->msg, "%s", msg);
    f->at = at;
    return 0;
}

static void loft_jp_path(loft_cx *cx, loft_jp *p, const char *seg, size_t n) {
    if (p->npath == p->path_cap) {
        p->path_cap = p->path_cap ? p->path_cap * 2 : 8;
        p->path = (loft_text *) realloc(p->path, p->path_cap * sizeof *p->path);
        if (!p->path) { fputs("loft: out of memory\n", stderr); abort(); }
    }
    loft_text *t = &p->path[p->npath++];
    t->p = 0;
    t->len = t->cap = 0;
    loft_push(cx, t, seg, n);
}

/* `JParser::open`: a reader at the start of `text` (a leading BOM stripped, a `#!/` first line
 * skipped as the lexer skips it), and the offset its value is expected at. */
static size_t loft_jp_open(loft_cx *cx, loft_jp *p, const uint8_t *text, size_t len, int lenient) {
    memset(p, 0, sizeof *p);
    if (len >= 3 && text[0] == 0xEF && text[1] == 0xBB && text[2] == 0xBF) {
        text += 3;
        len -= 3;
    }
    p->b = text;
    p->len = len;
    p->lenient = lenient;
    if (len >= 3 && text[0] == '#' && text[1] == '!' && text[2] == '/') {
        size_t e = loft_jl_eol(cx, text, len, 0);
        p->cur = e < len ? e + 1 : len;
    }
    loft_jp_peek(cx, p);
    return loft_jl_ws(cx, text, len, 0);
}

static void loft_jp_close(loft_cx *cx, loft_jp *p) {
    loft_text_free(cx, &p->pk.text);
    for (size_t i = 0; i < p->npath; i++) loft_text_free(cx, &p->path[i]);
    free(p->path);
    free(p->tuples);
}

/* `json_string_validate`: the offset past the closing quote, or the first error. */
static int loft_jp_validate(loft_cx *cx, const uint8_t *b, size_t len, size_t start, size_t *end, loft_jfault *f) {
    size_t i = start + 1;
    while (i < len) {
        uint8_t c = b[i];
        if (c == '"') {
            *end = i + 1;
            return 1;
        }
        if (c == '\\') {
            if (i + 1 >= len) return loft_jfail(cx, f, i, "unterminated escape");
            i++;
            c = b[i];
            if (c == '"' || c == '\\' || c == '/' || c == 'b' || c == 'f' || c == 'n' || c == 'r' || c == 't') {
                i++;
            } else if (c == 'u') {
                if (i + 4 >= len) return loft_jfail(cx, f, i + 1, "truncated \\uXXXX escape");
                for (int k = 1; k <= 4; k++)
                    if (loft_jl_hex(cx, b[i + k]) < 0) return loft_jfail(cx, f, i + 1, "invalid hex in \\uXXXX escape");
                i += 5;
            } else {
                /* `other as char`: the byte as a code point, so a UTF-8 lead byte reads as
                 * its Latin-1 character. */
                char m[32], ch[4];
                size_t n = loft_utf8(cx, c, ch);
                snprintf(m, sizeof m, "invalid escape \\%.*s", (int) n, ch);
                return loft_jfail(cx, f, i, m);
            }
        } else if (c < 0x20) {
            char m[48];
            snprintf(m, sizeof m, "raw control byte 0x%x in string", c);
            return loft_jfail(cx, f, i, m);
        } else {
            i = loft_jl_utf8(cx, b, len, i);
        }
    }
    return loft_jfail(cx, f, start, "unterminated string");
}

/* `JParser::scan_number`: a JSON number from the raw text at `start`. */
static int loft_jp_scan_number(loft_cx *cx, const loft_jp *p, size_t start, loft_jv *v, size_t *end, loft_jfault *f) {
    const uint8_t *b = p->b;
    size_t len = p->len, i = start;
    if (i < len && b[i] == '-') i++;
    if (i >= len || b[i] < '0' || b[i] > '9') return loft_jfail(cx, f, i, "expected digit in number");
    if (b[i] == '0') {
        i++;
    } else {
        while (i < len && b[i] >= '0' && b[i] <= '9') i++;
    }
    int fractional = 0;
    if (i < len && b[i] == '.') {
        fractional = 1;
        i++;
        if (i >= len || b[i] < '0' || b[i] > '9') return loft_jfail(cx, f, i, "expected digit after `.`");
        while (i < len && b[i] >= '0' && b[i] <= '9') i++;
    }
    if (i < len && (b[i] == 'e' || b[i] == 'E')) {
        fractional = 1;
        i++;
        if (i < len && (b[i] == '+' || b[i] == '-')) i++;
        if (i >= len || b[i] < '0' || b[i] > '9') return loft_jfail(cx, f, i, "expected digit in exponent");
        while (i < len && b[i] >= '0' && b[i] <= '9') i++;
    }
    if (!fractional) {
        /* What `strtoll` over the whole span answers, read in place: an optional `-` and digits
         * only, within int64 — anything else (an exponent, an overflow) is the float parse's. */
        size_t k = start;
        int neg = k < i && b[k] == '-', ok = 1;
        uint64_t acc = 0;
        if (neg) k++;
        if (k == i) ok = 0;
        for (; ok && k < i; k++) {
            unsigned d = (unsigned) b[k] - '0';
            if (d > 9 || acc > (UINT64_MAX - d) / 10) ok = 0;
            else acc = acc * 10 + d;
        }
        if (ok && acc <= (neg ? UINT64_C(9223372036854775808) : UINT64_C(9223372036854775807))) {
            v->kind = LOFT_JV_INT;
            v->src = b + start;
            v->off = i - start;
            v->i = neg ? (int64_t) ((uint64_t) 0 - acc) : (int64_t) acc;
            *end = i;
            return 1;
        }
    }
    v->kind = LOFT_JV_NUMBER;
    v->src = b + start;
    v->off = i - start;
    v->n = loft_float_of_text(cx, (loft_str) { (const char *) b + start, i - start });
    *end = i;
    return 1;
}

static int loft_jp_value(loft_cx *cx, loft_jp *p, size_t at, loft_jv *v, loft_jfault *f);

static int loft_jp_number(loft_cx *cx, loft_jp *p, loft_jv *v, loft_jfault *f) {
    size_t start = loft_jp_at_token(cx, p), end = 0;
    if (!loft_jp_scan_number(cx, p, start, v, &end, f)) return 0;
    p->value_end = end;
    loft_jp_advance_past(cx, p, end);
    return 1;
}

/* `JParser::take_string`: the string at the cursor, validated against JSON's grammar. */
static int loft_jp_take_string(loft_cx *cx, loft_jp *p, loft_text *out, loft_jfault *f) {
    size_t quote = loft_jp_at_token(cx, p) - 1, end = 0;
    if (!loft_jp_validate(cx, p->b, p->len, quote, &end, f)) return 0;
    p->value_end = end;
    *out = p->pk.text;
    p->pk.text.p = 0;
    p->pk.text.len = p->pk.text.cap = 0;
    loft_jp_cont(cx, p);
    return 1;
}

/* `scan_bare_ident`: the bare identifier from `start`, `.`-joined segments included. */
static size_t loft_jp_bare_ident(loft_cx *cx, const uint8_t *b, size_t len, size_t start) {
    size_t j = start + 1;
    for (;;) {
        while (j < len && ((b[j] >= 'a' && b[j] <= 'z') || (b[j] >= 'A' && b[j] <= 'Z') || (b[j] >= '0' && b[j] <= '9') || b[j] == '_'))
            j++;
        if (j + 1 < len && b[j] == '.' && ((b[j + 1] >= 'a' && b[j + 1] <= 'z') || (b[j + 1] >= 'A' && b[j + 1] <= 'Z') || b[j + 1] == '_'))
            j++;
        else
            break;
    }
    return j;
}

/* `JParser::word`: the bare word at the cursor in full — its value, offset, and whether a `{`
 * follows an identifier (a `Tag{…}` constructor's tag). */
static int loft_jp_word(loft_cx *cx, loft_jp *p, loft_jv *v, size_t *off) {
    *off = loft_jp_at_token(cx, p);
    size_t end = loft_jp_bare_ident(cx, p->b, p->len, *off);
    p->value_end = end;
    loft_jp_advance_past(cx, p, end);
    size_t n = end - *off;
    const char *w = (const char *) p->b + *off;
    if (n == 4 && memcmp(w, "null", 4) == 0) {
        v->kind = LOFT_JV_NULL;
    } else if (n == 4 && memcmp(w, "true", 4) == 0) {
        v->kind = LOFT_JV_BOOL;
        v->b = 1;
    } else if (n == 5 && memcmp(w, "false", 5) == 0) {
        v->kind = LOFT_JV_BOOL;
        v->b = 0;
    } else {
        v->kind = LOFT_JV_IDENT;
        loft_push(cx, &v->s, w, n);
    }
    return v->kind == LOFT_JV_IDENT && loft_jp_is(cx, p, '{');
}

static int loft_jp_nested(loft_cx *cx, loft_jp *p, size_t at, loft_jv *v, loft_jfault *f);

static int loft_jp_ident_value(loft_cx *cx, loft_jp *p, loft_jv *v, loft_jfault *f) {
    if (p->lenient) {
        size_t off = 0;
        if (loft_jp_word(cx, p, v, &off)) {
            /* `Tag{…}`: the tag, its offset, and the object as the one child. */
            v->kind = LOFT_JV_CTOR;
            v->off = off;
            return loft_jp_nested(cx, p, off, loft_jv_push(cx, v, 0), f);
        }
        return 1;
    }
    size_t off = loft_jp_at_token(cx, p);
    uint8_t c = off < p->len ? p->b[off] : 0;
    if (c == 'n' || c == 't' || c == 'f') {
        const char *word = c == 'n' ? "null" : c == 't' ? "true" : "false";
        size_t n = p->pk.end - off;
        if (n == strlen(word) && memcmp(p->b + off, word, n) == 0) {
            v->kind = c == 'n' ? LOFT_JV_NULL : LOFT_JV_BOOL;
            v->b = c == 't';
            loft_jp_cont(cx, p);
            p->value_end = off + n;
            return 1;
        }
        char m[64];
        snprintf(m, sizeof m, "expected `%s` at offset %zu", word, off);
        return loft_jfail(cx, f, off, m);
    }
    char m[64];
    snprintf(m, sizeof m, "unexpected byte 0x%x at offset %zu", c, off);
    return loft_jfail(cx, f, off, m);
}

/* `@FR-F-Render-Child`: how deep a document may nest on wasm, where every level a read goes
 * deeper is on the one stack the host gave the module.  The bound is `json_parse`'s, counted the
 * same way: every `[` and `{` from the top of the document.  The other targets have none. */
#if defined(__wasm__)
#define LOFT_JP_ENTER(p) ((p)->nest++)
#define LOFT_JP_LEAVE(p) ((p)->nest--)
static int loft_jp_too_deep(loft_cx *cx, loft_jp *p, loft_jfault *f) {
    if (p->nest < LOFT_JSON_MAX_NESTING) return 0;
    loft_jfail(cx, f, (size_t) -1, "nested more than 512 deep");
    return 1;
}
#else
#define LOFT_JP_ENTER(p) ((void) 0)
#define LOFT_JP_LEAVE(p) ((void) 0)
#define loft_jp_too_deep(cx, p, f) 0
#endif

/* `JParser::open_array`: the array's offset, and where its first element is expected, or
 * none for `[]`, read in full. */
static int loft_jp_open_array(loft_cx *cx, loft_jp *p, size_t *start, size_t *at) {
    *start = loft_jp_at_token(cx, p);
    loft_jp_cont(cx, p);
    if (loft_jp_is(cx, p, ']')) {
        size_t close = loft_jp_at_token(cx, p);
        loft_jp_cont(cx, p);
        p->value_end = close + 1;
        return 0;
    }
    *at = loft_jl_ws(cx, p->b, p->len, *start + 1);
    LOFT_JP_ENTER(p);
    return 1;
}

/* `JParser::next_item`: 1 with `*at` set when another element follows, 0 at `]`, -1 on error. */
static int loft_jp_next_item(loft_cx *cx, loft_jp *p, size_t start, size_t *at, loft_jfault *f) {
    size_t d = loft_jp_after_value(cx, p);
    if (d >= p->len) return loft_jfail(cx, f, start, "unterminated array") - 1;
    if (p->b[d] == ',') {
        loft_jp_cont(cx, p);
        *at = loft_jl_ws(cx, p->b, p->len, d + 1);
        return 1;
    }
    if (p->b[d] == ']') {
        loft_jp_cont(cx, p);
        p->value_end = d + 1;
        LOFT_JP_LEAVE(p);
        return 0;
    }
    char m[64];
    snprintf(m, sizeof m, "expected `,` or `]` in array, got 0x%x", p->b[d]);
    return loft_jfail(cx, f, d, m) - 1;
}

static int loft_jp_array(loft_cx *cx, loft_jp *p, loft_jv *v, loft_jfault *f) {
    v->kind = LOFT_JV_ARRAY;
    size_t start = 0, at = 0;
    int more = loft_jp_open_array(cx, p, &start, &at);
    while (more == 1) {
        loft_jv *item = loft_jv_push(cx, v, 0);
        if (!loft_jp_value(cx, p, at, item, f)) {
            char seg[24];
            snprintf(seg, sizeof seg, "%zu", v->nkids - 1);
            loft_jp_path(cx, p, seg, strlen(seg));
            return 0;
        }
        more = loft_jp_next_item(cx, p, start, &at, f);
        if (more < 0) return 0;
    }
    return 1;
}

/* `JParser::parse_object_key`: a quoted key, or (lenient) a bare identifier key. */
static int loft_jp_key(loft_cx *cx, loft_jp *p, loft_text *name, size_t *key_at, loft_jfault *f) {
    if (p->pk.kind == LOFT_JT_END || p->pk.kind == LOFT_JT_NONE) return loft_jfail(cx, f, p->len, "expected object key");
    if (p->pk.kind == LOFT_JT_STR) {
        *key_at = loft_jp_at_token(cx, p) - 1;
        return loft_jp_take_string(cx, p, name, f);
    }
    if (p->pk.kind == LOFT_JT_IDENT && p->lenient) {
        *key_at = loft_jp_at_token(cx, p);
        loft_push(cx, name, (const char *) p->b + p->pk.at, p->pk.end - p->pk.at);
        loft_jp_cont(cx, p);
        return 1;
    }
    return loft_jfail(cx, f, loft_jp_at_token(cx, p), "expected string key in object");
}

/* `JParser::member`: a member's key and its `:` in the object opened at `start`, and where its
 * value is expected.  A tuple's member is named by its place. */
static int loft_jp_member(loft_cx *cx, loft_jp *p, size_t start, loft_text *name, size_t *key_at, size_t *at, loft_jfault *f) {
    if (loft_jp_is_tuple(p, start) && p->ntuples) {
        uint32_t nr = p->tuples[p->ntuples - 1]++;
        char key[16];
        snprintf(key, sizeof key, "_%u", (unsigned) nr);
        loft_push(cx, name, key, strlen(key));
        *at = loft_jl_ws(cx, p->b, p->len, (nr ? loft_jp_after_value(cx, p) : start) + 1);
        *key_at = *at;
        return 1;
    }
    if (!loft_jp_key(cx, p, name, key_at, f)) return 0;
    if (!loft_jp_is(cx, p, ':')) {
        size_t off = p->pk.kind == LOFT_JT_END || p->pk.kind == LOFT_JT_NONE ? p->len : loft_jp_at_token(cx, p);
        return loft_jfail(cx, f, off, "expected `:` after object key");
    }
    size_t colon = loft_jp_at_token(cx, p);
    loft_jp_cont(cx, p);
    *at = loft_jl_ws(cx, p->b, p->len, colon + 1);
    return 1;
}

/* `JParser::next_member`: 1 when another member follows, 0 at its `}` (a tuple's `)`), -1 on
 * error. */
static int loft_jp_next_member(loft_cx *cx, loft_jp *p, size_t start, loft_jfault *f) {
    size_t d = loft_jp_after_value(cx, p);
    int tuple = loft_jp_is_tuple(p, start);
    if (d >= p->len) return loft_jfail(cx, f, start, tuple ? "unterminated tuple" : "unterminated object") - 1;
    if (p->b[d] == ',') {
        loft_jp_cont(cx, p);
        return 1;
    }
    if (p->b[d] == (tuple ? ')' : '}')) {
        loft_jp_cont(cx, p);
        p->value_end = d + 1;
        if (tuple && p->ntuples) p->ntuples--;
        LOFT_JP_LEAVE(p);
        return 0;
    }
    char m[64];
    snprintf(m, sizeof m, tuple ? "expected `,` or `)` in tuple, got 0x%x" : "expected `,` or `}` in object, got 0x%x", p->b[d]);
    return loft_jfail(cx, f, d, m) - 1;
}

/* `JParser::open_object`: the object's offset, and whether it has a member (a tuple always has
 * one: `()` is no value). */
static int loft_jp_open_object(loft_cx *cx, loft_jp *p, size_t *start) {
    *start = loft_jp_at_token(cx, p);
    loft_jp_cont(cx, p);
    if (loft_jp_is_tuple(p, *start)) {
        if (p->ntuples == p->tuples_cap) {
            p->tuples_cap = p->tuples_cap ? p->tuples_cap * 2 : 8;
            p->tuples = (uint32_t *) realloc(p->tuples, p->tuples_cap * sizeof *p->tuples);
            if (!p->tuples) { fputs("loft: out of memory\n", stderr); abort(); }
        }
        p->tuples[p->ntuples++] = 0;
        LOFT_JP_ENTER(p);
        return 1;
    }
    if (loft_jp_is(cx, p, '}')) {
        size_t close = loft_jp_at_token(cx, p);
        loft_jp_cont(cx, p);
        p->value_end = close + 1;
        return 0;
    }
    LOFT_JP_ENTER(p);
    return 1;
}

static int loft_jp_object(loft_cx *cx, loft_jp *p, loft_jv *v, loft_jfault *f) {
    v->kind = LOFT_JV_OBJECT;
    size_t start = 0;
    int more = loft_jp_open_object(cx, p, &start);
    while (more == 1) {
        loft_jv *val = loft_jv_push(cx, v, 1);
        size_t i = v->nkids - 1, at = 0;
        if (!loft_jp_member(cx, p, start, &v->keys[i], &v->key_offs[i], &at, f)) return 0;
        if (!loft_jp_value(cx, p, at, val, f)) {
            loft_jp_path(cx, p, v->keys[i].p ? v->keys[i].p : "", v->keys[i].len);
            return 0;
        }
        more = loft_jp_next_member(cx, p, start, f);
        if (more < 0) return 0;
    }
    return 1;
}

/* `JParser::nested` (`MAX_NESTING`): the array or object at the cursor, one level deeper.  The
 * parser goes a call deeper per level, so the input decides how deep: past 512 a document read as
 * JSON is refused, and a typed read goes on over a fresh stack (`@FR-F-Render-Child`,
 * `loft_deep_call`), which on wasm it has not (`loft_jp_too_deep`). */
typedef struct {
    loft_cx *cx;
    loft_jp *p;
    loft_jv *v;
    loft_jfault *f;
    int ok;
} loft_jp_nest;
static void loft_jp_nest_run(void *a) {
    loft_jp_nest *n = (loft_jp_nest *) a;
    n->ok = n->p->pk.tok == '[' ? loft_jp_array(n->cx, n->p, n->v, n->f) : loft_jp_object(n->cx, n->p, n->v, n->f);
}
static int loft_jp_nested(loft_cx *cx, loft_jp *p, size_t at, loft_jv *v, loft_jfault *f) {
    if (!p->typed && p->depth >= LOFT_JSON_MAX_NESTING) return loft_jfail(cx, f, at, "nested more than 512 deep");
    if (loft_jp_too_deep(cx, p, f)) return 0;
    loft_jp_nest n = { cx, p, v, f, 0 };
    p->depth++;
    if (p->depth % LOFT_DEEP_SEGMENT) loft_jp_nest_run(&n);
    else if (!loft_deep_call(loft_jp_nest_run, &n))
        n.ok = loft_jfail(cx, f, (size_t) -1, "out of memory: no stack to read a document nested this deep");
    p->depth--;
    return n.ok;
}

/* `JParser::parse_value`: the value expected at `at`. */
static int loft_jp_value(loft_cx *cx, loft_jp *p, size_t at, loft_jv *v, loft_jfault *f) {
    switch (p->pk.kind) {
    case LOFT_JT_END:
    case LOFT_JT_NONE:
        /* No token where a value is expected: the raw byte says whether a string or a number
         * the lexer could not read is there. */
        if (at < p->len) {
            if (p->b[at] == '"') {
                size_t end = 0;
                if (loft_jp_validate(cx, p->b, p->len, at, &end, f)) return loft_jfail(cx, f, p->len, "unexpected end of input");
                return 0;
            }
            if (p->b[at] == '-' || (p->b[at] >= '0' && p->b[at] <= '9')) {
                size_t end = 0;
                if (!loft_jp_scan_number(cx, p, at, v, &end, f)) return 0;
                p->value_end = end;
                loft_jp_advance_past(cx, p, end);
                return 1;
            }
        }
        return loft_jfail(cx, f, p->len, "unexpected end of input");
    case LOFT_JT_NUM:
        return loft_jp_number(cx, p, v, f);
    case LOFT_JT_STR:
        v->kind = LOFT_JV_STR;
        return loft_jp_take_string(cx, p, &v->s, f);
    case LOFT_JT_IDENT:
        return loft_jp_ident_value(cx, p, v, f);
    case LOFT_JT_TOK:
        if (p->pk.tok == '-') return loft_jp_number(cx, p, v, f);
        if (p->pk.tok == '[' || loft_jp_at_object(cx, p)) {
            return loft_jp_nested(cx, p, at, v, f);
        }
        /* fall through - a misplaced structural token */
    default: {
        size_t off = loft_jp_at_token(cx, p);
        char m[64];
        snprintf(m, sizeof m, "unexpected byte 0x%x at offset %zu", off < p->len ? p->b[off] : 0, off);
        return loft_jfail(cx, f, off, m);
    }
    }
}

/* `JParser::finish`: nothing but whitespace follows the document's one value. */
static int loft_jp_finish(loft_cx *cx, const loft_jp *p, loft_jfault *f) {
    size_t end = loft_jp_after_value(cx, p);
    if (end == p->len) return 1;
    char m[64];
    snprintf(m, sizeof m, "unexpected trailing byte at offset %zu", end);
    return loft_jfail(cx, f, end, m);
}

/* `render_path`: the JSON pointer of the failing value, outermost first, `~` and `/` escaped. */
static void loft_jp_render_path(loft_cx *cx, const loft_jp *p, loft_text *out) {
    for (size_t k = p->npath; k > 0; k--) {
        const loft_text *s = &p->path[k - 1];
        loft_push(cx, out, "/", 1);
        for (size_t i = 0; i < s->len; i++) {
            if (s->p[i] == '~') loft_push(cx, out, "~0", 2);
            else if (s->p[i] == '/') loft_push(cx, out, "~1", 2);
            else loft_push(cx, out, &s->p[i], 1);
        }
    }
}

/* `stores.last_json_errors`: the errors of the last parse, in order; `json_errors()` reads them
 * joined by `|`. */

static void loft_jerr_clear(loft_cx *cx) {
    for (size_t i = 0; i < cx->jerr_n; i++) loft_text_free(cx, &cx->jerr[i]);
    cx->jerr_n = 0;
}

/* One more error, its text taken over. */
static void loft_jerr_take(loft_cx *cx, loft_text t) {
    if (cx->jerr_n == cx->jerr_cap) {
        cx->jerr_cap = cx->jerr_cap ? cx->jerr_cap * 2 : 4;
        cx->jerr = (loft_text *) realloc(cx->jerr, cx->jerr_cap * sizeof *cx->jerr);
        if (!cx->jerr) { fputs("loft: out of memory\n", stderr); abort(); }
    }
    cx->jerr[cx->jerr_n++] = t;
}

static void loft_jerr_push(loft_cx *cx, loft_str msg) {
    loft_jerr_take(cx, loft_text_own(cx, msg));
}

/* `json::parse_with`: the whole of `text` as one value; 0 with the fault and the failing
 * value's JSON pointer on an error. */
static int loft_json_parse(loft_cx *cx, const uint8_t *text, size_t len, int lenient, loft_jv *v, loft_jfault *f, loft_text *path) {
    loft_jp p;
    size_t at = loft_jp_open(cx, &p, text, len, lenient);
    memset(v, 0, sizeof *v);
    int ok = loft_jp_value(cx, &p, at, v, f) && loft_jp_finish(cx, &p, f);
    if (!ok) loft_jp_render_path(cx, &p, path);
    loft_jp_close(cx, &p);
    return ok;
}
#endif

#ifdef LOFT_JV_SIZE
/* ── The JsonValue tree in a store (native.rs `json_parse_into_stores` and the readers) ──
 * A JsonValue is an enum record: its variant's discriminant at byte 0, the payload at the
 * offsets the emitter defines (LOFT_JV_* below) from the program's own type table.  An array's
 * items and an object's JsonField members are vectors in the root's store, so the tree goes
 * with it. */
#define LOFT_JD_NULL 1
#define LOFT_JD_BOOL 2
#define LOFT_JD_NUMBER 3
#define LOFT_JD_STRING 4
#define LOFT_JD_ARRAY 5
#define LOFT_JD_OBJECT 6
#define LOFT_JD_INT 7


static uint8_t loft_jd(loft_cx *cx, loft_ref v) {
    return *loft_at(cx, loft_store_of(cx, v), v.rec, v.pos);
}

/* A decimal number's text as what it is worth: its digits from the first that is no zero (at `d`) to the
 * last such one, `nd` of them with a `.` among them not counted, and the power of ten of the first. */
typedef struct loft_dec { const char *d; size_t nd; loft_word exp; int neg; } loft_dec;

static loft_dec loft_dec_of(loft_str t) {
    loft_dec r = { t.p, 0, 0, 0 };
    size_t i = 0, digits = 0, first = 0, whole = 0;
    int point = 0;
    if (i < t.len && t.p[i] == '-') { r.neg = 1; i++; }
    for (; i < t.len && t.p[i] != 'e' && t.p[i] != 'E'; i++) {
        if (t.p[i] == '.') { point = 1; continue; }
        if (t.p[i] != '0') {
            if (!r.nd) { r.d = t.p + i; first = digits; }
            r.nd = digits - first + 1;
        }
        digits++;
        if (!point) whole++;
    }
    loft_word e = 0;
    int down = 0;
    if (i < t.len) i++;
    if (i < t.len && (t.p[i] == '+' || t.p[i] == '-')) down = t.p[i++] == '-';
    for (; i < t.len; i++) if (e < INT64_C(1000000000000)) e = e * 10 + (t.p[i] - '0');
    r.exp = (loft_word) whole - 1 - (loft_word) first + (down ? -e : e);
    return r;
}

/* Is the number `a` spells the one `b` spells, to the last digit?  Zero has no sign. */
static int loft_dec_same(loft_str a, loft_str b) {
    loft_dec x = loft_dec_of(a), y = loft_dec_of(b);
    if (x.nd != y.nd) return 0;
    if (!x.nd) return 1;
    if (x.neg != y.neg || x.exp != y.exp) return 0;
    const char *p = x.d, *q = y.d;
    for (size_t k = 0; k < x.nd; k++, p++, q++) {
        if (*p == '.') p++;
        if (*q == '.') q++;
        if (*p != *q) return 0;
    }
    return 1;
}

/* The whole part of the number `t` spells, digit for digit; 0 where no `integer` holds it. */
static int loft_dec_whole(loft_str t, loft_word *out) {
    loft_dec d = loft_dec_of(t);
    *out = 0;
    if (!d.nd || d.exp < 0) return 1;
    if (d.exp > 18) return 0;
    uint64_t acc = 0;
    const char *p = d.d;
    for (size_t k = 0; k <= (size_t) d.exp; k++) {
        unsigned at = 0;
        if (k < d.nd) {
            if (*p == '.') p++;
            at = (unsigned) (*p++ - '0');
        }
        acc = acc * 10 + at;
    }
    if (acc > UINT64_C(9223372036854775807)) return 0;
    *out = d.neg ? -(loft_word) acc : (loft_word) acc;
    return 1;
}

/* `@FR-N-Json`: does the document's own text say more than the number `n` read from it does, once that is
 * written?  Fifteen digits come back as they were from any `loft_fword` of an ordinary size. */
static int loft_jv_says_more(loft_cx *cx, loft_str t, loft_fword n) {
    if (!isfinite(n)) return 1;
    loft_dec d = loft_dec_of(t);
    if (!d.nd || (d.nd <= 15 && d.exp > -300 && d.exp < 300)) return 0;
    loft_text w = { 0, 0, 0 };
    loft_push_shortest(cx, &w, n, 0);
    int same = loft_dec_same(t, loft_view(cx, &w));
    loft_text_free(cx, &w);
    return !same;
}

/* The digits `t` keeps for the number `n`: `t` when it is a JSON number that reads as `n`, and nothing for
 * a text that is not, such as one a program left there when it gave the number another value. */
static int loft_jv_digits_ok(loft_cx *cx, loft_str t, loft_fword n, loft_jv *v) {
    if (loft_str_is_null(cx, t) || !t.len) return 0;
    loft_jp p;
    loft_jfault f;
    size_t end = 0;
    memset(&p, 0, sizeof p);
    p.b = (const uint8_t *) t.p;
    p.len = t.len;
    memset(v, 0, sizeof *v);
    if (!loft_jp_scan_number(cx, &p, 0, v, &end, &f) || end != t.len) return 0;
    return (v->kind == LOFT_JV_INT ? (loft_fword) v->i : v->n) == n;
}

/* A number's own spelling where its value says less, else a text of no length. */
static loft_str loft_jv_digits(loft_cx *cx, const loft_jv *v) {
    loft_str none = { "", 0 };
    if (v->kind == LOFT_JV_NUMBER && v->s.len) return loft_view(cx, &v->s);
    if (!v->src) return none;
    loft_str t = { (const char *) v->src, v->off };
    if (v->kind == LOFT_JV_INT) return v->i == INT64_MIN ? t : none;
    return v->kind == LOFT_JV_NUMBER && loft_jv_says_more(cx, t, v->n) ? t : none;
}

static void loft_jv_set_digits(loft_cx *cx, loft_ref slot, loft_str t) {
    if (t.len) loft_set_text(cx, slot, LOFT_JV_DIGITS, t);
    else loft_set_u32(cx, loft_store_of(cx, slot), slot.rec, slot.pos + LOFT_JV_DIGITS, 0);
}

/* `materialise_primitive_into`: tree `v` written at `slot`. */
static void loft_jv_into(loft_cx *cx, loft_ref slot, const loft_jv *v) {
    switch (v->kind) {
    case LOFT_JV_NULL: loft_set_byte(cx, slot, 0, LOFT_JD_NULL); break;
    case LOFT_JV_BOOL:
        loft_set_byte(cx, slot, 0, LOFT_JD_BOOL);
        loft_set_byte(cx, slot, LOFT_JV_BOOL_VALUE, (uint8_t) (v->b != 0));
        break;
    case LOFT_JV_NUMBER:
        loft_set_byte(cx, slot, 0, LOFT_JD_NUMBER);
        loft_set_float(cx, slot, LOFT_JV_NUMBER_VALUE, v->n);
        loft_jv_set_digits(cx, slot, loft_jv_digits(cx, v));
        break;
    case LOFT_JV_INT:
        if (v->i == INT64_MIN) {
            /* The least `integer` is the null: the number that lies there is held by its digits. */
            loft_set_byte(cx, slot, 0, LOFT_JD_NUMBER);
            loft_set_float(cx, slot, LOFT_JV_NUMBER_VALUE, -9223372036854775808.0);
            loft_jv_set_digits(cx, slot, loft_lit(cx, "-9223372036854775808", 20));
            break;
        }
        loft_set_byte(cx, slot, 0, LOFT_JD_INT);
        loft_set_int(cx, slot, LOFT_JV_INT_VALUE, v->i);
        break;
    case LOFT_JV_STR:
    case LOFT_JV_IDENT:
        loft_set_text(cx, slot, LOFT_JV_STRING_VALUE, loft_view(cx, &v->s));
        loft_set_byte(cx, slot, 0, LOFT_JD_STRING);
        break;
    case LOFT_JV_ARRAY: {
        loft_set_byte(cx, slot, 0, LOFT_JD_ARRAY);
        loft_ref items = slot;
        items.pos += LOFT_JV_ITEMS;
        loft_set_u32(cx, loft_store_of(cx, slot), slot.rec, items.pos, 0);
        for (size_t i = 0; i < v->nkids; i++) {
            loft_ref e = loft_vec_append(cx, items, LOFT_JV_SIZE);
            loft_jv_into(cx, e, &v->kids[i]);
            loft_vec_finish(cx, items);
        }
        break;
    }
    case LOFT_JV_OBJECT: {
        loft_set_byte(cx, slot, 0, LOFT_JD_OBJECT);
        loft_ref fields = slot;
        fields.pos += LOFT_JV_FIELDS;
        loft_set_u32(cx, loft_store_of(cx, slot), slot.rec, fields.pos, 0);
        for (size_t i = 0; i < v->nkids; i++) {
            loft_ref e = loft_vec_append(cx, fields, LOFT_JF_SIZE);
            loft_set_text(cx, e, LOFT_JF_NAME, loft_view(cx, &v->keys[i]));
            loft_ref val = e;
            val.pos += LOFT_JF_VALUE;
            loft_jv_into(cx, val, &v->kids[i]);
            loft_vec_finish(cx, fields);
        }
        break;
    }
    case LOFT_JV_CTOR: {
        /* Lenient only: the single-member object `{tag: body}`. */
        loft_jv obj;
        memset(&obj, 0, sizeof obj);
        obj.kind = LOFT_JV_OBJECT;
        obj.nkids = 1;
        obj.kids = v->kids;
        obj.keys = (loft_text *) &v->s;
        loft_jv_into(cx, slot, &obj);
        break;
    }
    }
}

/* `jv_alloc`: a JsonValue root in a store of its own, zeroed. */
static loft_ref loft_jv_alloc(loft_cx *cx) {
    loft_ref r = loft_ref_null(cx);
    uint32_t words = (LOFT_JV_SIZE + 7) / 8 + 1;
    if (words < 2) words = 2;
    loft_database(cx, &r, (words - 1) * 8);
    return r;
}

/* `jv_null_sentinel`: the one JNull the readers answer for a miss, in a store nothing frees. */
static loft_ref loft_jv_null(loft_cx *cx) {
    if (!cx->jv_sentinel_made) {
        cx->jv_sentinel = loft_jv_alloc(cx);
        loft_set_byte(cx, cx->jv_sentinel, 0, LOFT_JD_NULL);
        cx->stores[cx->jv_sentinel.store_nr].pinned = 1;
        /* Locked as well, as the interpreter's `jv_null_sentinel` locks its own: a write to the
         * sentinel is refused, and a hosted unit's sentinel is skipped by the interpreter's leak
         * scan, which reads locked stores and not pinned ones (loft#2758). */
        cx->stores[cx->jv_sentinel.store_nr].read_only = LOFT_RO_LOCK;
        cx->jv_sentinel_made = 1;
    }
    return cx->jv_sentinel;
}

/* `json::format_error(input, err, 2, 1)`: where, the path, the message, and the lines around
 * the fault with a caret under its column. */
static void loft_json_format_error(loft_cx *cx, loft_text *out, const uint8_t *in, size_t len, const loft_jfault *f,
                                   loft_str path) {
    size_t line, col;
    loft_line_col(in, len, f->at, &line, &col);
    char head[160];
    int n = snprintf(head, sizeof head, "parse error at line %zu col %zu (byte %zu):\n  path: ", line, col, f->at);
    loft_push(cx, out, head, (size_t) n);
    if (path.len) loft_text_append(cx, out, path); else loft_push_cstr(cx, out, "(root)");
    loft_push_cstr(cx, out, "\n  ");
    loft_push_cstr(cx, out, f->msg);
    loft_push_char(cx, out, '\n');
    /* `str::lines`: split at '\n', a "\r\n" ending's '\r' dropped, no line after a final '\n'. */
    size_t nlines = 0;
    for (size_t i = 0; i < len; i++) if (in[i] == '\n') nlines++;
    if (len && in[len - 1] != '\n') nlines++;
    size_t lo = line > 3 ? line - 3 : 0;
    size_t hi = line + 1 < nlines ? line + 1 : nlines;
    int width = snprintf(0, 0, "%zu", hi);
    size_t at = 0;
    for (size_t idx = 0; idx < hi; idx++) {
        size_t e = at;
        while (e < len && in[e] != '\n') e++;
        if (idx >= lo) {
            size_t ce = e;
            if (e < len && ce > at && in[ce - 1] == '\r') ce--;
            n = snprintf(head, sizeof head, "    %*zu \xe2\x94\x82 ", width, idx + 1);
            loft_push(cx, out, head, (size_t) n);
            loft_push(cx, out, (const char *) in + at, ce - at);
            loft_push_char(cx, out, '\n');
            if (idx + 1 == line) {
                n = snprintf(head, sizeof head, "    %*s \xe2\x94\x82 ", width, "");
                loft_push(cx, out, head, (size_t) n);
                for (size_t c = 1; c < col; c++) loft_push_char(cx, out, ' ');
                loft_push_cstr(cx, out, "^\n");
            }
        }
        at = e + 1;
    }
}

/* `json_parse`: the document as a fresh JsonValue tree, or JNull with the error kept. */
static loft_ref loft_json_parse_value(loft_cx *cx, loft_str raw) {
    loft_jv v;
    loft_jfault f;
    loft_text path = { 0, 0, 0 };
    int ok = loft_json_parse(cx, (const uint8_t *) raw.p, raw.len, 0, &v, &f, &path);
    loft_ref r = loft_jv_alloc(cx);
    loft_jerr_clear(cx);
    if (ok) {
        loft_jv_into(cx, r, &v);
    } else {
        loft_set_byte(cx, r, 0, LOFT_JD_NULL);
        loft_text e = { 0, 0, 0 };
        loft_json_format_error(cx, &e, (const uint8_t *) raw.p, raw.len, &f, loft_view(cx, &path));
        loft_jerr_take(cx, e);
    }
    loft_jv_free(cx, &v);
    loft_text_free(cx, &path);
    return r;
}

static loft_text loft_json_errors(loft_cx *cx) {
    loft_text t = { 0, 0, 0 };
    for (size_t i = 0; i < cx->jerr_n; i++) {
        if (i) loft_push_char(cx, &t, '|');
        loft_text_append(cx, &t, loft_view(cx, &cx->jerr[i]));
    }
    return t;
}

/* The collection record of a container's items or members, 0 for none. */
static uint32_t loft_jv_kids(loft_cx *cx, loft_ref v, uint8_t want) {
    if (loft_jd(cx, v) != want) return 0;
    return loft_u32(cx, loft_store_of(cx, v), v.rec, v.pos + (want == LOFT_JD_ARRAY ? LOFT_JV_ITEMS : LOFT_JV_FIELDS));
}

static int64_t loft_jv_count(loft_cx *cx, loft_ref v, uint32_t rec) {
    return rec == 0 ? 0 : (int64_t) loft_u32(cx, loft_store_of(cx, v), rec, 4);
}

/* `field`: the member named `name` of an object, in place; the JNull sentinel (`loft_jv_null`) otherwise. */
static loft_ref loft_jv_field(loft_cx *cx, loft_ref v, loft_str name) {
    uint32_t fr = loft_jv_kids(cx, v, LOFT_JD_OBJECT);
    int64_t n = loft_jv_count(cx, v, fr);
    loft_store_t *s = loft_store_of(cx, v);
    for (int64_t i = 0; i < n; i++) {
        uint32_t at = 8 + (uint32_t) i * LOFT_JF_SIZE;
        if (loft_str_eq(cx, loft_store_str(cx, s, loft_u32(cx, s, fr, at + LOFT_JF_NAME)), name)) {
            loft_ref r = v;
            r.rec = fr;
            r.pos = at + LOFT_JF_VALUE;
            return r;
        }
    }
    return loft_jv_null(cx);
}

static uint8_t loft_jv_has_field(loft_cx *cx, loft_ref v, loft_str name) {
    uint32_t fr = loft_jv_kids(cx, v, LOFT_JD_OBJECT);
    int64_t n = loft_jv_count(cx, v, fr);
    loft_store_t *s = loft_store_of(cx, v);
    for (int64_t i = 0; i < n; i++)
        if (loft_str_eq(cx, loft_store_str(cx, s, loft_u32(cx, s, fr, 8 + (uint32_t) i * LOFT_JF_SIZE + LOFT_JF_NAME)), name))
            return 1;
    return 0;
}

/* `item`: element `index` of an array, in place; the JNull sentinel (`loft_jv_null`) otherwise. */
static loft_ref loft_jv_item(loft_cx *cx, loft_ref v, int64_t index) {
    int32_t i = (int32_t) index;
    uint32_t ir = loft_jv_kids(cx, v, LOFT_JD_ARRAY);
    if (i < 0 || i >= loft_jv_count(cx, v, ir)) return loft_jv_null(cx);
    loft_ref r = v;
    r.rec = ir;
    r.pos = 8 + (uint32_t) i * LOFT_JV_SIZE;
    return r;
}

/* `len`: an array's items or an object's members; null for anything else. */
static int64_t loft_jv_len(loft_cx *cx, loft_ref v) {
    uint8_t d = loft_jd(cx, v);
    if (d != LOFT_JD_ARRAY && d != LOFT_JD_OBJECT) return LOFT_NULL;
    return loft_jv_count(cx, v, loft_jv_kids(cx, v, d));
}

static loft_text loft_jv_as_text(loft_cx *cx, loft_ref v) {
    if (loft_jd(cx, v) != LOFT_JD_STRING) return loft_text_own(cx, loft_null_text(cx));
    return loft_text_own(cx, loft_get_text(cx, v, LOFT_JV_STRING_VALUE));
}

static double loft_jv_as_number(loft_cx *cx, loft_ref v) {
    uint8_t d = loft_jd(cx, v);
    if (d == LOFT_JD_NUMBER) return loft_get_float(cx, v, LOFT_JV_NUMBER_VALUE);
    if (d == LOFT_JD_INT) return (double) loft_get_int(cx, v, LOFT_JV_INT_VALUE);
    return NAN;
}

static int64_t loft_jv_as_long(loft_cx *cx, loft_ref v) {
    uint8_t d = loft_jd(cx, v);
    if (d == LOFT_JD_INT) return loft_get_int(cx, v, LOFT_JV_INT_VALUE);
    if (d == LOFT_JD_NUMBER) {
        loft_fword x = loft_get_float(cx, v, LOFT_JV_NUMBER_VALUE);
        loft_str t = loft_get_text(cx, v, LOFT_JV_DIGITS);
        loft_jv of;
        loft_word n;
        if (loft_jv_digits_ok(cx, t, x, &of)) return loft_dec_whole(t, &n) ? n : LOFT_NULL;
        x = trunc(x);
        return x > -9223372036854775808.0 && x < 9223372036854775808.0 ? (loft_word) x : LOFT_NULL;
    }
    return LOFT_NULL;
}

static uint8_t loft_jv_as_bool(loft_cx *cx, loft_ref v) {
    if (loft_jd(cx, v) != LOFT_JD_BOOL) return 255;
    return *loft_at(cx, loft_store_of(cx, v), v.rec, v.pos + LOFT_JV_BOOL_VALUE) != 0;
}

static loft_text loft_jv_kind(loft_cx *cx, loft_ref v) {
    static const char *names[] = { "JUnknown", "JNull", "JBool", "JNumber", "JString", "JArray", "JObject", "JInteger" };
    uint8_t d = loft_jd(cx, v);
    return loft_text_own(cx, loft_lit(cx, names[d <= 7 ? d : 0], strlen(names[d <= 7 ? d : 0])));
}

/* `keys`: an object's member names, in order, in a fresh vector; empty for anything else. */
static loft_ref loft_jv_keys(loft_cx *cx, loft_ref v) {
    loft_ref vec = loft_ref_null(cx);
    loft_database(cx, &vec, LOFT_TEXT_SIZE * 8 - 8);
    loft_set_u32(cx, loft_store_of(cx, vec), vec.rec, vec.pos, 0);
    uint32_t fr = loft_jv_kids(cx, v, LOFT_JD_OBJECT);
    int64_t n = loft_jv_count(cx, v, fr);
    for (int64_t i = 0; i < n; i++) {
        loft_store_t *s = loft_store_of(cx, v);
        loft_text name = loft_text_own(cx, loft_store_str(cx, s, loft_u32(cx, s, fr, 8 + (uint32_t) i * LOFT_JF_SIZE + LOFT_JF_NAME)));
        loft_ref e = loft_vec_append(cx, vec, LOFT_TEXT_SIZE);
        loft_set_text(cx, e, 0, loft_view(cx, &name));
        loft_vec_finish(cx, vec);
        loft_text_free(cx, &name);
    }
    return vec;
}

static void loft_jv_render(loft_cx *cx, loft_text *out, loft_ref v, int pretty, int depth) {
    switch (loft_jd(cx, v)) {
    case LOFT_JD_BOOL:
        loft_push_cstr(cx, out, *loft_at(cx, loft_store_of(cx, v), v.rec, v.pos + LOFT_JV_BOOL_VALUE) ? "true" : "false");
        return;
    case LOFT_JD_NUMBER: {
        double n = loft_get_float(cx, v, LOFT_JV_NUMBER_VALUE);
        loft_jv of;
        loft_str t = loft_get_text(cx, v, LOFT_JV_DIGITS);
        if (loft_jv_digits_ok(cx, t, n, &of)) loft_text_append(cx, out, t);
        else if (isfinite(n)) loft_push_shortest(cx, out, n, 0);
        else loft_push_cstr(cx, out, "null");
        return;
    }
    case LOFT_JD_INT: loft_push_i64(cx, out, loft_get_int(cx, v, LOFT_JV_INT_VALUE)); return;
    case LOFT_JD_STRING: loft_push_json(cx, out, loft_get_text(cx, v, LOFT_JV_STRING_VALUE)); return;
    case LOFT_JD_ARRAY:
    case LOFT_JD_OBJECT: {
        int obj = loft_jd(cx, v) == LOFT_JD_OBJECT;
        uint32_t kr = loft_jv_kids(cx, v, loft_jd(cx, v));
        int64_t n = loft_jv_count(cx, v, kr);
        if (n <= 0) { loft_push_cstr(cx, out, obj ? "{}" : "[]"); return; }
        loft_push_char(cx, out, obj ? '{' : '[');
        for (int64_t i = 0; i < n; i++) {
            if (i > 0) loft_push_char(cx, out, ',');
            if (pretty) loft_nl(cx, out, depth + 1);
            loft_ref e = v;
            e.rec = kr;
            if (obj) {
                uint32_t at = 8 + (uint32_t) i * LOFT_JF_SIZE;
                loft_store_t *s = loft_store_of(cx, v);
                loft_text name = loft_text_own(cx, loft_store_str(cx, s, loft_u32(cx, s, kr, at + LOFT_JF_NAME)));
                loft_push_json(cx, out, loft_view(cx, &name));
                loft_text_free(cx, &name);
                loft_push_char(cx, out, ':');
                if (pretty) loft_push_char(cx, out, ' ');
                e.pos = at + LOFT_JF_VALUE;
            } else {
                e.pos = 8 + (uint32_t) i * LOFT_JV_SIZE;
            }
            loft_jv_render(cx, out, e, pretty, depth + 1);
        }
        if (pretty) loft_nl(cx, out, depth);
        loft_push_char(cx, out, obj ? '}' : ']');
        return;
    }
    default: loft_push_cstr(cx, out, "null"); return;
    }
}

/* `dbref_to_parsed`: the tree at `src` read back into `v`, so a builder copies it whole into
 * its own store. */
static void loft_jv_read(loft_cx *cx, loft_ref src, loft_jv *v) {
    memset(v, 0, sizeof *v);
    switch (loft_jd(cx, src)) {
    case LOFT_JD_BOOL:
        v->kind = LOFT_JV_BOOL;
        v->b = *loft_at(cx, loft_store_of(cx, src), src.rec, src.pos + LOFT_JV_BOOL_VALUE) != 0;
        return;
    case LOFT_JD_NUMBER: {
        loft_fword n = loft_get_float(cx, src, LOFT_JV_NUMBER_VALUE);
        loft_str t = loft_get_text(cx, src, LOFT_JV_DIGITS);
        int kept = loft_jv_digits_ok(cx, t, n, v);
        /* Digits that would be read as a `JInteger` say no more than the number does. */
        if (kept && v->kind == LOFT_JV_INT && v->i != INT64_MIN) kept = 0;
        memset(v, 0, sizeof *v);
        v->kind = LOFT_JV_NUMBER;
        v->n = n;
        if (kept) v->s = loft_text_own(cx, t);
        return;
    }
    case LOFT_JD_INT: v->kind = LOFT_JV_INT; v->i = loft_get_int(cx, src, LOFT_JV_INT_VALUE); return;
    case LOFT_JD_STRING:
        v->kind = LOFT_JV_STR;
        v->s = loft_text_own(cx, loft_get_text(cx, src, LOFT_JV_STRING_VALUE));
        return;
    case LOFT_JD_ARRAY:
    case LOFT_JD_OBJECT: {
        int obj = loft_jd(cx, src) == LOFT_JD_OBJECT;
        v->kind = obj ? LOFT_JV_OBJECT : LOFT_JV_ARRAY;
        uint32_t kr = loft_jv_kids(cx, src, loft_jd(cx, src));
        int64_t n = loft_jv_count(cx, src, kr);
        for (int64_t i = 0; i < n; i++) {
            loft_jv *k = loft_jv_push(cx, v, obj);
            loft_ref e = src;
            e.rec = kr;
            if (obj) {
                uint32_t at = 8 + (uint32_t) i * LOFT_JF_SIZE;
                loft_store_t *s = loft_store_of(cx, src);
                v->keys[v->nkids - 1] = loft_text_own(cx, loft_store_str(cx, s, loft_u32(cx, s, kr, at + LOFT_JF_NAME)));
                e.pos = at + LOFT_JF_VALUE;
            } else {
                e.pos = 8 + (uint32_t) i * LOFT_JV_SIZE;
            }
            loft_jv_read(cx, e, k);
        }
        return;
    }
    default: v->kind = LOFT_JV_NULL; return;
    }
}

/* The builders: a fresh JsonValue of their variant, the last error cleared. */
static loft_ref loft_jv_build(loft_cx *cx, const loft_jv *v) {
    loft_ref r = loft_jv_alloc(cx);
    loft_jv_into(cx, r, v);
    loft_jerr_clear(cx);
    return r;
}

static loft_ref loft_json_null(loft_cx *cx) {
    loft_jv v;
    memset(&v, 0, sizeof v);
    return loft_jv_build(cx, &v);
}

static loft_ref loft_json_bool(loft_cx *cx, uint8_t b) {
    loft_jv v;
    memset(&v, 0, sizeof v);
    v.kind = LOFT_JV_BOOL;
    v.b = b;
    return loft_jv_build(cx, &v);
}

/* `json_number`: a non-finite value is stored as JNull, and says so in `json_errors()`. */
static loft_ref loft_json_number(loft_cx *cx, double n) {
    loft_jv v;
    memset(&v, 0, sizeof v);
    if (isfinite(n)) {
        v.kind = LOFT_JV_NUMBER;
        v.n = n;
        return loft_jv_build(cx, &v);
    }
    loft_ref r = loft_jv_build(cx, &v);
    loft_text e = { 0, 0, 0 };
    loft_push_cstr(cx, &e, "json_number: non-finite value ");
    loft_push_cstr(cx, &e, isnan(n) ? "NaN" : n < 0 ? "-inf" : "inf");
    loft_push_cstr(cx, &e, " stored as JNull");
    loft_jerr_take(cx, e);
    return r;
}

static loft_ref loft_json_string(loft_cx *cx, loft_str t) {
    loft_jv v;
    memset(&v, 0, sizeof v);
    v.kind = LOFT_JV_STR;
    v.s = loft_text_own(cx, t);
    loft_ref r = loft_jv_build(cx, &v);
    loft_jv_free(cx, &v);
    return r;
}

/* `json_array` / `json_object`: the elements of a vector of JsonValue or JsonField, copied
 * whole into the new value's store. */
static loft_ref loft_json_container(loft_cx *cx, loft_ref vec, int obj) {
    loft_jv v;
    memset(&v, 0, sizeof v);
    v.kind = obj ? LOFT_JV_OBJECT : LOFT_JV_ARRAY;
    int64_t n = loft_vec_len(cx, vec);
    if (n > 0) {
        loft_store_t *s = loft_store_of(cx, vec);
        uint32_t kr = loft_collection_rec(cx, s, vec.rec, vec.pos);
        for (int64_t i = 0; i < n; i++) {
            loft_jv *k = loft_jv_push(cx, &v, obj);
            loft_ref e = vec;
            e.rec = kr;
            if (obj) {
                uint32_t at = 8 + (uint32_t) i * LOFT_JF_SIZE;
                v.keys[v.nkids - 1] = loft_text_own(cx, loft_store_str(cx, s, loft_u32(cx, s, kr, at + LOFT_JF_NAME)));
                e.pos = at + LOFT_JF_VALUE;
            } else {
                e.pos = 8 + (uint32_t) i * LOFT_JV_SIZE;
            }
            loft_jv_read(cx, e, k);
        }
    }
    loft_ref r = loft_jv_build(cx, &v);
    loft_jv_free(cx, &v);
    return r;
}

static loft_ref loft_json_array(loft_cx *cx, loft_ref items) {
    return loft_json_container(cx, items, 0);
}

static loft_ref loft_json_object(loft_cx *cx, loft_ref fields) {
    return loft_json_container(cx, fields, 1);
}

/* `fields`: an object's members, each value copied whole, in a fresh vector; empty for
 * anything else. */
static loft_ref loft_jv_fields(loft_cx *cx, loft_ref v) {
    loft_ref vec = loft_ref_null(cx);
    loft_database(cx, &vec, LOFT_JF_SIZE * 8 - 8);
    loft_set_u32(cx, loft_store_of(cx, vec), vec.rec, vec.pos, 0);
    if (loft_jd(cx, v) != LOFT_JD_OBJECT) return vec;
    loft_jv tree;
    loft_jv_read(cx, v, &tree);
    for (size_t i = 0; i < tree.nkids; i++) {
        loft_ref e = loft_vec_append(cx, vec, LOFT_JF_SIZE);
        loft_set_text(cx, e, LOFT_JF_NAME, loft_view(cx, &tree.keys[i]));
        loft_ref val = e;
        val.pos += LOFT_JF_VALUE;
        loft_jv_into(cx, val, &tree.kids[i]);
        loft_vec_finish(cx, vec);
    }
    loft_jv_free(cx, &tree);
    return vec;
}

static loft_text loft_jv_to_json(loft_cx *cx, loft_ref v) {
    loft_text t = { 0, 0, 0 };
    loft_jv_render(cx, &t, v, 0, 0);
    return t;
}

static loft_text loft_jv_to_json_pretty(loft_cx *cx, loft_ref v) {
    loft_text t = { 0, 0, 0 };
    loft_jv_render(cx, &t, v, 1, 0);
    return t;
}
#endif
