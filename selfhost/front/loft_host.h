/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * C -> loft host-call API (`@I85`, port of `loft::host` over the C units a loft
 * program is compiled to).
 *
 * Loads a loft source snippet, `.loft` file, library package directory, or
 * prebuilt shared library once, compiles its split `@LOFT_UNIT` C units
 * into a shared object (`.so` / `.dylib` / `.dll`), and calls any function by
 * name with typed C arguments and typed answers or structured `loft_host_err`
 * results.
 */
#ifndef LOFT_HOST_H
#define LOFT_HOST_H

#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <direct.h>
#include <process.h>
#else
#include <dlfcn.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <unistd.h>
#endif

typedef struct {
    uint16_t store_nr;
    uint32_t rec;
    uint32_t pos;
} loft_host_ref;

#define LOFT_HOST_REF_NULL ((loft_host_ref){ 0xFFFFu, 0u, 0u })

typedef enum {
    LOFT_HV_VOID = 0,
    LOFT_HV_BOOL = 1,
    LOFT_HV_INT = 2,
    LOFT_HV_FLOAT = 3,
    LOFT_HV_TEXT = 4,
    LOFT_HV_REF = 5
} loft_host_val_kind;

typedef struct {
    int32_t kind;
    uint8_t b;
    int64_t i;
    double f;
    const char *s_ptr;
    size_t s_len;
    char *s_owned;
    uint16_t r_store;
    uint32_t r_rec;
    uint32_t r_pos;
} loft_host_abi_val;

typedef struct {
    int32_t kind;
    size_t expected;
    size_t got;
    size_t index;
    char expected_type[64];
    char got_type[64];
    char message[512];
} loft_host_abi_err;

typedef void (*loft_host_free_str_fn)(char *);

typedef struct {
    loft_host_val_kind kind;
    uint8_t b;
    int64_t i;
    double f;
    const char *s_ptr;
    size_t s_len;
    char *s_owned;
    loft_host_free_str_fn s_free;
    loft_host_ref r;
} loft_host_val;

typedef enum {
    LOFT_HE_OK = 0,
    LOFT_HE_PARSE = 1,
    LOFT_HE_UNKNOWN_FN = 2,
    LOFT_HE_ARG_COUNT = 3,
    LOFT_HE_ARG_TYPE = 4,
    LOFT_HE_UNSUPPORTED = 5,
    LOFT_HE_RETURN_TYPE = 6,
    LOFT_HE_RUNTIME = 7
} loft_host_err_kind;

typedef struct {
    loft_host_err_kind kind;
    size_t expected;
    size_t got;
    size_t index;
    char expected_type[64];
    char got_type[64];
    char message[512];
} loft_host_err;

typedef struct loft_host_program {
    void *dl_handle;
    void (*unit_init)(void);
    void (*unit_fini)(void);
    void (*unit_free_str)(char *);
    const void *(*unit_table_ptr)(void);
    uint32_t (*unit_store_count)(void);
    uint32_t (*unit_store_epoch)(void);
    int (*unit_has_fn)(const char *);
    int (*unit_call)(
        const char *, const loft_host_abi_val *, size_t,
        uint16_t, uint32_t, uint32_t,
        loft_host_abi_val *, loft_host_abi_err *);
    size_t unit_count;
    char scratch_dir[1024];
} loft_host_program;

static inline loft_host_val loft_hv_void(void) {
    loft_host_val v;
    memset(&v, 0, sizeof v);
    v.kind = LOFT_HV_VOID;
    return v;
}

static inline loft_host_val loft_hv_bool(int b) {
    loft_host_val v;
    memset(&v, 0, sizeof v);
    v.kind = LOFT_HV_BOOL;
    v.b = (uint8_t)(b != 0);
    return v;
}

static inline loft_host_val loft_hv_int(int64_t x) {
    loft_host_val v;
    memset(&v, 0, sizeof v);
    v.kind = LOFT_HV_INT;
    v.i = x;
    return v;
}

static inline loft_host_val loft_hv_float(double x) {
    loft_host_val v;
    memset(&v, 0, sizeof v);
    v.kind = LOFT_HV_FLOAT;
    v.f = x;
    return v;
}

static inline loft_host_val loft_hv_text_n(const char *s, size_t len) {
    loft_host_val v;
    memset(&v, 0, sizeof v);
    v.kind = LOFT_HV_TEXT;
    v.s_ptr = s ? s : "";
    v.s_len = len;
    return v;
}

static inline loft_host_val loft_hv_text(const char *s) {
    return loft_hv_text_n(s, s ? strlen(s) : 0u);
}

static inline loft_host_val loft_hv_ref(loft_host_ref r) {
    loft_host_val v;
    memset(&v, 0, sizeof v);
    v.kind = LOFT_HV_REF;
    v.r = r;
    return v;
}

static inline void loft_hv_free(loft_host_val *v) {
    if (!v) return;
    if (v->s_owned) {
        if (v->s_free) v->s_free(v->s_owned);
        else free(v->s_owned);
        v->s_owned = NULL;
    }
    v->s_ptr = NULL;
    v->s_len = 0;
}

static inline const char *loft_hv_kind_name(loft_host_val_kind k) {
    switch (k) {
    case LOFT_HV_VOID: return "void";
    case LOFT_HV_BOOL: return "boolean";
    case LOFT_HV_INT: return "integer";
    case LOFT_HV_FLOAT: return "single";
    case LOFT_HV_TEXT: return "text";
    case LOFT_HV_REF: return "struct/vector";
    default: return "unknown";
    }
}

static inline int loft_hv_as_int(const loft_host_val *v, int64_t *out) {
    if (!v || v->kind != LOFT_HV_INT) return 0;
    if (out) *out = v->i;
    return 1;
}

static inline const char *loft_hv_as_text(const loft_host_val *v) {
    if (!v || v->kind != LOFT_HV_TEXT) return NULL;
    return v->s_ptr ? v->s_ptr : "";
}

static inline int loft_hv_into_text(loft_host_val *v, char **out, loft_host_err *err) {
    if (!v || v->kind != LOFT_HV_TEXT) {
        if (err) {
            memset(err, 0, sizeof *err);
            err->kind = LOFT_HE_RETURN_TYPE;
            snprintf(err->expected_type, sizeof err->expected_type, "text");
            snprintf(err->got_type, sizeof err->got_type, "%s",
                     v ? loft_hv_kind_name(v->kind) : "void");
            snprintf(err->message, sizeof err->message, "return is %s, not text",
                     err->got_type);
        }
        return 0;
    }
    const char *src = v->s_ptr ? v->s_ptr : "";
    char *copy = (char *)malloc(v->s_len + 1u);
    if (!copy) return 0;
    if (v->s_len) memcpy(copy, src, v->s_len);
    copy[v->s_len] = '\0';
    loft_hv_free(v);
    *out = copy;
    return 1;
}

static inline void loft_host_set_err(loft_host_err *err, loft_host_err_kind k, const char *msg) {
    if (!err) return;
    memset(err, 0, sizeof *err);
    err->kind = k;
    if (msg) snprintf(err->message, sizeof err->message, "%s", msg);
}

static inline void *loft_host_sym(void *h, const char *name) {
#ifdef _WIN32
    return (void *)GetProcAddress((HMODULE)h, name);
#else
    return dlsym(h, name);
#endif
}

static inline loft_host_program *loft_host_open_shared(const char *so_path, loft_host_err *err) {
#ifdef _WIN32
    void *h = (void *)LoadLibraryA(so_path);
#else
    void *h = dlopen(so_path, RTLD_NOW | RTLD_LOCAL);
#endif
    if (!h) {
#ifdef _WIN32
        char msg[256];
        snprintf(msg, sizeof msg, "LoadLibraryA failed (%lu) for %s",
                 (unsigned long)GetLastError(), so_path);
        loft_host_set_err(err, LOFT_HE_PARSE, msg);
#else
        const char *dl_e = dlerror();
        loft_host_set_err(err, LOFT_HE_PARSE, dl_e ? dl_e : "dlopen failed");
#endif
        return NULL;
    }
    loft_host_program *p = (loft_host_program *)calloc(1, sizeof *p);
    if (!p) {
#ifdef _WIN32
        FreeLibrary((HMODULE)h);
#else
        dlclose(h);
#endif
        loft_host_set_err(err, LOFT_HE_PARSE, "out of memory");
        return NULL;
    }
    p->dl_handle = h;
    *(void **)&p->unit_init = loft_host_sym(h, "loft_host_unit_init");
    *(void **)&p->unit_fini = loft_host_sym(h, "loft_host_unit_fini");
    *(void **)&p->unit_free_str = loft_host_sym(h, "loft_host_unit_free_str");
    *(void **)&p->unit_table_ptr = loft_host_sym(h, "loft_host_unit_table_ptr");
    *(void **)&p->unit_store_count = loft_host_sym(h, "loft_host_unit_store_count");
    *(void **)&p->unit_store_epoch = loft_host_sym(h, "loft_host_unit_store_epoch");
    *(void **)&p->unit_has_fn = loft_host_sym(h, "loft_host_unit_has_fn");
    *(void **)&p->unit_call = loft_host_sym(h, "loft_host_unit_call");
    if (!p->unit_init || !p->unit_call || !p->unit_has_fn) {
#ifdef _WIN32
        FreeLibrary((HMODULE)h);
#else
        dlclose(h);
#endif
        free(p);
        loft_host_set_err(err, LOFT_HE_PARSE, "missing loft_host_unit_* exports");
        return NULL;
    }
    p->unit_init();
    if (err) memset(err, 0, sizeof *err);
    return p;
}

static inline void loft_host_rm_dir(const char *dir) {
    if (!dir || !*dir) return;
    char cmd[1400];
#ifdef _WIN32
    snprintf(cmd, sizeof cmd, "rmdir /s /q \"%s\" >NUL 2>&1", dir);
    for (size_t i = 0; cmd[i]; i++) if (cmd[i] == '/') cmd[i] = '\\';
#else
    snprintf(cmd, sizeof cmd, "rm -rf \"%s\" >/dev/null 2>&1", dir);
#endif
    int rc = system(cmd);
    (void)rc;
}

static inline void loft_host_close(loft_host_program *p) {
    if (!p) return;
    if (p->unit_fini) p->unit_fini();
    if (p->dl_handle) {
#ifdef _WIN32
        FreeLibrary((HMODULE)p->dl_handle);
#else
        dlclose(p->dl_handle);
#endif
    }
    if (p->scratch_dir[0]) loft_host_rm_dir(p->scratch_dir);
    free(p);
}

static inline int loft_host_has_fn(const loft_host_program *p, const char *func) {
    return (p && p->unit_has_fn && func) ? p->unit_has_fn(func) : 0;
}

static inline const void *loft_host_table_ptr(const loft_host_program *p) {
    return (p && p->unit_table_ptr) ? p->unit_table_ptr() : NULL;
}

static inline uint32_t loft_host_store_count(const loft_host_program *p) {
    return (p && p->unit_store_count) ? p->unit_store_count() : 0u;
}

static inline uint32_t loft_host_store_epoch(const loft_host_program *p) {
    return (p && p->unit_store_epoch) ? p->unit_store_epoch() : 0u;
}

static inline int loft_host_call_into(
    loft_host_program *p,
    const char *func,
    const loft_host_val *args,
    size_t nargs,
    loft_host_ref retbuf,
    loft_host_val *out,
    loft_host_err *err)
{
    if (!p || !p->unit_call) {
        loft_host_set_err(err, LOFT_HE_PARSE, "null program");
        return 0;
    }
    loft_host_abi_val *abi_args = NULL;
    if (nargs > 0) {
        abi_args = (loft_host_abi_val *)calloc(nargs, sizeof *abi_args);
        if (!abi_args) {
            loft_host_set_err(err, LOFT_HE_RUNTIME, "out of memory");
            return 0;
        }
        for (size_t i = 0; i < nargs; i++) {
            abi_args[i].kind = (int32_t)args[i].kind;
            abi_args[i].b = args[i].b;
            abi_args[i].i = args[i].i;
            abi_args[i].f = args[i].f;
            abi_args[i].s_ptr = args[i].s_ptr;
            abi_args[i].s_len = args[i].s_len;
            abi_args[i].r_store = args[i].r.store_nr;
            abi_args[i].r_rec = args[i].r.rec;
            abi_args[i].r_pos = args[i].r.pos;
        }
    }
    loft_host_abi_val abi_out;
    loft_host_abi_err abi_err;
    memset(&abi_out, 0, sizeof abi_out);
    memset(&abi_err, 0, sizeof abi_err);
    int rc = p->unit_call(
        func, abi_args, nargs, retbuf.store_nr, retbuf.rec, retbuf.pos, &abi_out, &abi_err);
    free(abi_args);
    if (rc != 0) {
        if (err) {
            memset(err, 0, sizeof *err);
            err->kind = (loft_host_err_kind)abi_err.kind;
            err->expected = abi_err.expected;
            err->got = abi_err.got;
            err->index = abi_err.index;
            memcpy(err->expected_type, abi_err.expected_type, sizeof err->expected_type);
            memcpy(err->got_type, abi_err.got_type, sizeof err->got_type);
            memcpy(err->message, abi_err.message, sizeof err->message);
        }
        return 0;
    }
    if (out) {
        memset(out, 0, sizeof *out);
        out->kind = (loft_host_val_kind)abi_out.kind;
        out->b = abi_out.b;
        out->i = abi_out.i;
        out->f = abi_out.f;
        out->s_ptr = abi_out.s_ptr;
        out->s_len = abi_out.s_len;
        out->s_owned = abi_out.s_owned;
        out->s_free = p->unit_free_str;
        out->r.store_nr = abi_out.r_store;
        out->r.rec = abi_out.r_rec;
        out->r.pos = abi_out.r_pos;
    } else if (abi_out.s_owned && p->unit_free_str) {
        p->unit_free_str(abi_out.s_owned);
    }
    if (err) memset(err, 0, sizeof *err);
    return 1;
}

static inline int loft_host_call(
    loft_host_program *p,
    const char *func,
    const loft_host_val *args,
    size_t nargs,
    loft_host_val *out,
    loft_host_err *err)
{
    return loft_host_call_into(p, func, args, nargs, LOFT_HOST_REF_NULL, out, err);
}

static inline const char *loft_host_cc(void) {
    const char *cc = getenv("LOFT_CC");
    if (cc && *cc) return cc;
    cc = getenv("CC");
    if (cc && *cc) return cc;
#ifdef _WIN32
    return "gcc";
#else
    return "cc";
#endif
}

static inline char *loft_host_read_all(const char *path, size_t *out_len) {
    FILE *f = fopen(path, "rb");
    if (!f) return NULL;
    if (fseek(f, 0, SEEK_END) != 0) { fclose(f); return NULL; }
    long sz = ftell(f);
    if (sz < 0 || fseek(f, 0, SEEK_SET) != 0) { fclose(f); return NULL; }
    char *buf = (char *)malloc((size_t)sz + 1u);
    if (!buf) { fclose(f); return NULL; }
    size_t n = sz > 0 ? fread(buf, 1, (size_t)sz, f) : 0u;
    fclose(f);
    buf[n] = '\0';
    if (out_len) *out_len = n;
    return buf;
}

static inline int loft_host_write_all(const char *path, const char *data, size_t len) {
    FILE *f = fopen(path, "wb");
    if (!f) return 0;
    size_t n = len > 0 ? fwrite(data, 1, len, f) : 0u;
    fclose(f);
    return n == len;
}

/* Split `unit_c_path` on `\x2f*@LOFT_UNIT ` boundaries, compile each C unit separately to `.o`,
 * and link the unit objects into a shared library at `out_so_path`. Sets `*out_nunits`. */
static inline int loft_host_compile_units_to_shared(
    const char *unit_c_path,
    const char *work_dir,
    const char *out_so_path,
    size_t *out_nunits,
    loft_host_err *err)
{
    size_t clen = 0;
    char *csrc = loft_host_read_all(unit_c_path, &clen);
    if (!csrc) {
        loft_host_set_err(err, LOFT_HE_PARSE, "cannot read generated host C unit");
        return 0;
    }
    char marker[16];
    marker[0] = '/';
    memcpy(marker + 1, "*@LOFT_UNIT ", 13);
    size_t mlen = 13;

    const char *starts[128];
    size_t lens[128];
    size_t nunits = 0;

    const char *p = strstr(csrc, marker);
    if (!p) {
        starts[0] = csrc;
        lens[0] = clen;
        nunits = 1;
    } else {
        while (p && nunits < 128) {
            const char *next = strstr(p + mlen, marker);
            starts[nunits] = p;
            lens[nunits] = next ? (size_t)(next - p) : (size_t)((csrc + clen) - p);
            nunits++;
            p = next;
        }
    }

    const char *cc = loft_host_cc();
#ifdef _WIN32
    const char *pic = "";
    const char *libs = "-lws2_32 -lbcrypt";
#elif defined(__APPLE__)
    const char *pic = "-fPIC";
    const char *libs = "-lm -lpthread";
#else
    const char *pic = "-fPIC";
    const char *libs = "-lm -lpthread -ldl";
#endif

    size_t objs_cap = nunits * 1100u + 2048u;
    char *link_cmd = (char *)malloc(objs_cap);
    if (!link_cmd) {
        free(csrc);
        loft_host_set_err(err, LOFT_HE_PARSE, "out of memory");
        return 0;
    }
    int pos = snprintf(link_cmd, objs_cap, "%s -shared %s -O1", cc, pic);

    for (size_t i = 0; i < nunits; i++) {
        char u_c[1100];
        char u_o[1100];
        char err_f[1100];
        char cmd[3600];
        snprintf(u_c, sizeof u_c, "%s/unit_%lu.c", work_dir, (unsigned long)i);
        snprintf(u_o, sizeof u_o, "%s/unit_%lu.o", work_dir, (unsigned long)i);
        snprintf(err_f, sizeof err_f, "%s/cc_%lu.err", work_dir, (unsigned long)i);
        if (!loft_host_write_all(u_c, starts[i], lens[i])) {
            free(link_cmd);
            free(csrc);
            loft_host_set_err(err, LOFT_HE_PARSE, "cannot write split C unit");
            return 0;
        }
        snprintf(cmd, sizeof cmd, "%s -std=c11 -O1 -w %s -c \"%s\" -o \"%s\" 2>\"%s\"",
                 cc, pic, u_c, u_o, err_f);
        if (system(cmd) != 0) {
            char *ce = loft_host_read_all(err_f, NULL);
            loft_host_set_err(err, LOFT_HE_PARSE, ce && *ce ? ce : "C unit compile failed");
            free(ce);
            free(link_cmd);
            free(csrc);
            return 0;
        }
        pos += snprintf(link_cmd + pos, objs_cap - (size_t)pos, " \"%s\"", u_o);
    }
    free(csrc);

    char link_err[1100];
    snprintf(link_err, sizeof link_err, "%s/link.err", work_dir);
    snprintf(link_cmd + pos, objs_cap - (size_t)pos, " -o \"%s\" %s 2>\"%s\"",
             out_so_path, libs, link_err);
    int lrc = system(link_cmd);
    free(link_cmd);
    if (lrc != 0) {
        char *le = loft_host_read_all(link_err, NULL);
        loft_host_set_err(err, LOFT_HE_PARSE, le && *le ? le : "shared library link failed");
        free(le);
        return 0;
    }
    if (out_nunits) *out_nunits = nunits;
    return 1;
}

static inline int loft_host_make_scratch(char *out, size_t cap) {
    static unsigned long seq = 0;
    seq++;
    const char *base = getenv("LOFT_TMPDIR");
    if (!base || !*base) base = getenv("TMPDIR");
#ifdef _WIN32
    if (!base || !*base) base = getenv("TEMP");
    if (!base || !*base) base = ".";
    unsigned long pid = (unsigned long)_getpid();
#else
    if (!base || !*base) base = "/tmp";
    unsigned long pid = (unsigned long)getpid();
#endif
    snprintf(out, cap, "%s/loft_host_c_%lu_%lu", base, pid, seq);
    for (size_t i = 0; out[i]; i++) if (out[i] == '\\') out[i] = '/';
#ifdef _WIN32
    return _mkdir(out) == 0;
#else
    return mkdir(out, 0700) == 0;
#endif
}

static inline loft_host_program *loft_host_build_and_open(
    const char *target_path,
    int is_library_dir,
    const char *stdlib_dir,
    const char *precreated_dir,
    loft_host_err *err)
{
    char dir[1024];
    if (precreated_dir && *precreated_dir) {
        snprintf(dir, sizeof dir, "%s", precreated_dir);
    } else if (!loft_host_make_scratch(dir, sizeof dir)) {
        loft_host_set_err(err, LOFT_HE_PARSE, "cannot create host scratch directory");
        return NULL;
    }
    static char default_emit_cmd[2048] = { 0 };
    const char *emit_cmd = getenv("LOFT_HOST_EMIT_CMD");
    if (!emit_cmd || !*emit_cmd) {
        if (!default_emit_cmd[0]) {
#ifdef _WIN32
            char abs_lil[1024] = { 0 };
            if (_fullpath(abs_lil, "selfhost/bench/lil_loft.py", sizeof abs_lil) != NULL)
                snprintf(default_emit_cmd, sizeof default_emit_cmd, "python \"%s\"", abs_lil);
#else
            char *rp = realpath("selfhost/bench/lil_loft.py", NULL);
            if (rp != NULL) {
                snprintf(default_emit_cmd, sizeof default_emit_cmd, "python3 \"%s\"", rp);
                free(rp);
            }
#endif
            if (!default_emit_cmd[0])
                snprintf(default_emit_cmd, sizeof default_emit_cmd, "python3 selfhost/bench/lil_loft.py");
        }
        emit_cmd = default_emit_cmd;
    }

    char unit_c[1100];
    char emit_err[1100];
    char so_path[1100];
    char cmd[8192];
    snprintf(unit_c, sizeof unit_c, "%s/host_units.c", dir);
    snprintf(emit_err, sizeof emit_err, "%s/emit.err", dir);
#ifdef _WIN32
    snprintf(so_path, sizeof so_path, "%s/host_prog.dll", dir);
#elif defined(__APPLE__)
    snprintf(so_path, sizeof so_path, "%s/host_prog.dylib", dir);
#else
    snprintf(so_path, sizeof so_path, "%s/host_prog.so", dir);
#endif

    if (is_library_dir) {
        if (stdlib_dir && *stdlib_dir) {
            snprintf(cmd, sizeof cmd,
                     "%s --emit-host-c \"%s\" --default \"%s\" --library-dir \"%s\" >\"%s\" 2>&1",
                     emit_cmd, unit_c, stdlib_dir, target_path, emit_err);
        } else {
            snprintf(cmd, sizeof cmd,
                     "%s --emit-host-c \"%s\" --library-dir \"%s\" >\"%s\" 2>&1",
                     emit_cmd, unit_c, target_path, emit_err);
        }
    } else {
        if (stdlib_dir && *stdlib_dir) {
            snprintf(cmd, sizeof cmd,
                     "%s --emit-host-c \"%s\" --default \"%s\" \"%s\" >\"%s\" 2>&1",
                     emit_cmd, unit_c, stdlib_dir, target_path, emit_err);
        } else {
            snprintf(cmd, sizeof cmd,
                     "%s --emit-host-c \"%s\" \"%s\" >\"%s\" 2>&1",
                     emit_cmd, unit_c, target_path, emit_err);
        }
    }

    if (system(cmd) != 0) {
        char *ee = loft_host_read_all(emit_err, NULL);
        char msg[512];
        snprintf(msg, sizeof msg, "parse error: %s", (ee && *ee) ? ee : "failed to compile loft source");
        free(ee);
        loft_host_rm_dir(dir);
        loft_host_set_err(err, LOFT_HE_PARSE, msg);
        return NULL;
    }

    size_t nunits = 0;
    if (!loft_host_compile_units_to_shared(unit_c, dir, so_path, &nunits, err)) {
        loft_host_rm_dir(dir);
        return NULL;
    }
    loft_host_program *p = loft_host_open_shared(so_path, err);
    if (!p) {
        loft_host_rm_dir(dir);
        return NULL;
    }
    p->unit_count = nunits;
    snprintf(p->scratch_dir, sizeof p->scratch_dir, "%s", dir);
    return p;
}

static inline loft_host_program *loft_host_from_file(
    const char *loft_path,
    const char *stdlib_dir,
    loft_host_err *err)
{
    return loft_host_build_and_open(loft_path, 0, stdlib_dir, NULL, err);
}

static inline loft_host_program *loft_host_from_source_with_stdlib(
    const char *source,
    const char *stdlib_dir,
    loft_host_err *err)
{
    char dir[1024];
    if (!loft_host_make_scratch(dir, sizeof dir)) {
        loft_host_set_err(err, LOFT_HE_PARSE, "cannot create host scratch directory");
        return NULL;
    }
    char src_path[1100];
    snprintf(src_path, sizeof src_path, "%s/host_src.loft", dir);
    if (!loft_host_write_all(src_path, source ? source : "", source ? strlen(source) : 0u)) {
        loft_host_rm_dir(dir);
        loft_host_set_err(err, LOFT_HE_PARSE, "cannot write temporary loft source");
        return NULL;
    }
    return loft_host_build_and_open(src_path, 0, stdlib_dir, dir, err);
}

static inline loft_host_program *loft_host_from_source(const char *source, loft_host_err *err) {
    return loft_host_from_source_with_stdlib(source, NULL, err);
}

static inline loft_host_program *loft_host_from_library_dir(
    const char *pkg_dir,
    const char *stdlib_dir,
    loft_host_err *err)
{
    return loft_host_build_and_open(pkg_dir, 1, stdlib_dir, NULL, err);
}

#endif /* LOFT_HOST_H */
