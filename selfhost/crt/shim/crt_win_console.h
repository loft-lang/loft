/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * @PLN254 Part 13.11b — Windows console prompt (`loft_crt_input_columns`, `loft_crt_input_keys`,
 * `loft_crt_input_byte`, `loft_crt_input_waiting`) and interactive console Ctrl-C pause
 * (`loft_crt_watch_interrupt`, `loft_crt_take_interrupt`).
 *
 * Pure ISO C99 UTF-8 / Win32 virtual-key translation routines sit outside `#if defined(_WIN32)`
 * so `src/c/tests/win_console.c` verifies every key, UTF-16 surrogate pair, and console-event
 * readiness rule on Linux, macOS, and Windows alike. */
#ifndef LOFT_CRT_WIN_CONSOLE_H
#define LOFT_CRT_WIN_CONSOLE_H

#include <stdint.h>
#include <stddef.h>

/* Win32 virtual-key codes and console constants (guarded with `#ifndef` so standalone C tests
 * or lean Windows SDK configurations always see the exact Win32 values). */
#ifndef LOFT_VK_END
#define LOFT_VK_END    0x23u
#define LOFT_VK_HOME   0x24u
#define LOFT_VK_LEFT   0x25u
#define LOFT_VK_UP     0x26u
#define LOFT_VK_RIGHT  0x27u
#define LOFT_VK_DOWN   0x28u
#define LOFT_VK_DELETE 0x2Eu
#endif

/* Encode one Unicode scalar value `cp` into 1..4 UTF-8 bytes in `out`.  Answers byte count. */
static size_t loft_win_encode_utf8(uint32_t cp, uint8_t out[4]) {
    if (cp <= 0x7Fu) {
        out[0] = (uint8_t) cp;
        return 1;
    }
    if (cp <= 0x7FFu) {
        out[0] = (uint8_t) (0xC0u | (cp >> 6));
        out[1] = (uint8_t) (0x80u | (cp & 0x3Fu));
        return 2;
    }
    if (cp >= 0xD800u && cp <= 0xDFFFu) {
        cp = 0xFFFDu;
    }
    if (cp <= 0xFFFFu) {
        out[0] = (uint8_t) (0xE0u | (cp >> 12));
        out[1] = (uint8_t) (0x80u | ((cp >> 6) & 0x3Fu));
        out[2] = (uint8_t) (0x80u | (cp & 0x3Fu));
        return 3;
    }
    if (cp > 0x10FFFFu) {
        cp = 0xFFFDu;
    }
    out[0] = (uint8_t) (0xF0u | (cp >> 18));
    out[1] = (uint8_t) (0x80u | ((cp >> 12) & 0x3Fu));
    out[2] = (uint8_t) (0x80u | ((cp >> 6) & 0x3Fu));
    out[3] = (uint8_t) (0x80u | (cp & 0x3Fu));
    return 4;
}

/* Translate one Win32 `KEY_EVENT_RECORD` `(key_down, vk, wchar_code, *pending_high_surrogate)`
 * into the byte stream `lil_line.loft` expects (UTF-8 text, control bytes, or ANSI CSI escape
 * sequences for navigation keys).  Returns the number of bytes written to `out` (0..4); `0`
 * means this event produces no byte yet (key-up, modifier press, or high surrogate waiting for
 * its low surrogate). */
static size_t loft_win_translate_key_once(int key_down, uint16_t vk, uint16_t wc,
                                          uint16_t *high_surrogate, uint8_t out[4]) {
    if (!key_down) {
        return 0;
    }
    if (*high_surrogate != 0) {
        uint16_t hi = *high_surrogate;
        *high_surrogate = 0;
        if (wc >= 0xDC00u && wc <= 0xDFFFu) {
            uint32_t cp = 0x10000u + (((uint32_t) (hi - 0xD800u) << 10) | (uint32_t) (wc - 0xDC00u));
            return loft_win_encode_utf8(cp, out);
        }
    }
    if (wc >= 0xD800u && wc <= 0xDBFFu) {
        *high_surrogate = wc;
        return 0;
    }
    if (wc == 0) {
        switch (vk) {
            case LOFT_VK_UP:     out[0] = 27; out[1] = '['; out[2] = 'A'; return 3;
            case LOFT_VK_DOWN:   out[0] = 27; out[1] = '['; out[2] = 'B'; return 3;
            case LOFT_VK_RIGHT:  out[0] = 27; out[1] = '['; out[2] = 'C'; return 3;
            case LOFT_VK_LEFT:   out[0] = 27; out[1] = '['; out[2] = 'D'; return 3;
            case LOFT_VK_HOME:   out[0] = 27; out[1] = '['; out[2] = 'H'; return 3;
            case LOFT_VK_END:    out[0] = 27; out[1] = '['; out[2] = 'F'; return 3;
            case LOFT_VK_DELETE: out[0] = 27; out[1] = '['; out[2] = '3'; out[3] = '~'; return 4;
            default: return 0;
        }
    }
    return loft_win_encode_utf8((uint32_t) wc, out);
}

/* Whether a peeked Win32 console event `(event_type_is_key, key_down, vk, wc)` indicates
 * non-blocking input ready for reading under `line_input_on` (`(mode & ENABLE_LINE_INPUT) != 0`).
 * In cooked line mode, `ReadFile` / `_read(0)` blocks until Enter (`\r` / `\n`) or Ctrl-Z (`26`);
 * in raw key mode, any key-down that translates to >= 1 byte (or a high surrogate) is ready. */
static int loft_win_console_event_ready(int is_key_event, int key_down, uint16_t vk, uint16_t wc,
                                        int line_input_on) {
    if (!is_key_event || !key_down) {
        return 0;
    }
    if (line_input_on) {
        return wc == '\r' || wc == '\n' || wc == 26;
    }
    if (wc >= 0xD800u && wc <= 0xDBFFu) {
        return 1;
    }
    uint16_t hi = 0;
    uint8_t tmp[4];
    return loft_win_translate_key_once(1, vk, wc, &hi, tmp) > 0;
}

#if defined(_WIN32) && !defined(LOFT_WIN_CONSOLE_MOCK)
#include <fcntl.h>
#include <io.h>
#endif

#if defined(_WIN32) || defined(LOFT_WIN_CONSOLE_MOCK)

#ifndef ENABLE_VIRTUAL_TERMINAL_PROCESSING
#define ENABLE_VIRTUAL_TERMINAL_PROCESSING 0x0004
#endif

static DWORD loft_win_saved_in_mode = 0;
static int loft_win_keys_held = 0;
static uint8_t loft_win_key_q[64];
static size_t loft_win_key_q_pos = 0;
static size_t loft_win_key_q_len = 0;
static uint16_t loft_win_hi_surrogate = 0;

static void loft_win_key_q_reset(void) {
    loft_win_key_q_pos = 0;
    loft_win_key_q_len = 0;
    loft_win_hi_surrogate = 0;
}

static int64_t loft_win_input_columns(void) {
    HANDLE h_in = GetStdHandle(STD_INPUT_HANDLE);
    HANDLE h_err = GetStdHandle(STD_ERROR_HANDLE);
    DWORD in_mode = 0, err_mode = 0;
    if (!h_in || h_in == INVALID_HANDLE_VALUE || !h_err || h_err == INVALID_HANDLE_VALUE) {
        return 0;
    }
    /* `GetConsoleMode` succeeds iff the handle is a real Win32 console (never a pipe, file, or NUL). */
    if (!GetConsoleMode(h_in, &in_mode) || !GetConsoleMode(h_err, &err_mode)) {
        return 0;
    }
    /* Enable ANSI CSI cursor/erase sequences (`\x1b[K`, `\x1b[nC`) for `lil_line::draw` on stderr. */
    (void) SetConsoleMode(h_err, err_mode | (DWORD) ENABLE_VIRTUAL_TERMINAL_PROCESSING);
    CONSOLE_SCREEN_BUFFER_INFO csbi;
    if (!GetConsoleScreenBufferInfo(h_err, &csbi)) {
        return 80;
    }
    int64_t cols = (int64_t) csbi.srWindow.Right - (int64_t) csbi.srWindow.Left + 1;
    return cols > 0 ? cols : 80;
}

static int64_t loft_win_input_keys(int64_t on) {
    HANDLE h_in = GetStdHandle(STD_INPUT_HANDLE);
    if (!on) {
        if (loft_win_keys_held && h_in && h_in != INVALID_HANDLE_VALUE) {
            (void) SetConsoleMode(h_in, loft_win_saved_in_mode);
        }
        loft_win_keys_held = 0;
        loft_win_key_q_reset();
        return 1;
    }
    if (loft_win_keys_held) {
        return 1;
    }
    if (!h_in || h_in == INVALID_HANDLE_VALUE) {
        return 0;
    }
    DWORD cur_mode = 0;
    if (!GetConsoleMode(h_in, &cur_mode)) {
        return 0;
    }
    DWORD raw_mode = cur_mode & ~(DWORD) (ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT);
    if (!SetConsoleMode(h_in, raw_mode)) {
        return 0;
    }
    loft_win_saved_in_mode = cur_mode;
    loft_win_keys_held = 1;
    loft_win_key_q_reset();
    return 1;
}

static int64_t loft_win_input_byte(void) {
    if (!loft_win_keys_held) {
#if defined(_WIN32) && !defined(LOFT_WIN_CONSOLE_MOCK)
        static int bin_in = 0;
        if (!bin_in) {
            (void) _setmode(0, _O_BINARY);
            bin_in = 1;
        }
#endif
        unsigned char c = 0;
        return _read(0, &c, 1) == 1 ? (int64_t) c : -1;
    }
    if (loft_win_key_q_pos < loft_win_key_q_len) {
        return (int64_t) loft_win_key_q[loft_win_key_q_pos++];
    }
    HANDLE h_in = GetStdHandle(STD_INPUT_HANDLE);
    if (!h_in || h_in == INVALID_HANDLE_VALUE) {
        return -1;
    }
    for (;;) {
        INPUT_RECORD ir;
        DWORD got = 0;
        if (!ReadConsoleInputW(h_in, &ir, 1, &got) || got == 0) {
            return -1;
        }
        if (ir.EventType != KEY_EVENT) {
            continue;
        }
        uint8_t seq[4];
        size_t n = loft_win_translate_key_once(
            ir.Event.KeyEvent.bKeyDown != 0,
            (uint16_t) ir.Event.KeyEvent.wVirtualKeyCode,
            (uint16_t) ir.Event.KeyEvent.uChar.UnicodeChar,
            &loft_win_hi_surrogate,
            seq);
        if (n == 0) {
            continue;
        }
        uint16_t rep = (uint16_t) ir.Event.KeyEvent.wRepeatCount;
        if (rep == 0) rep = 1;
        if (rep > sizeof(loft_win_key_q) / 4) rep = (uint16_t) (sizeof(loft_win_key_q) / 4);
        loft_win_key_q_pos = 0;
        loft_win_key_q_len = 0;
        for (uint16_t r = 0; r < rep && loft_win_key_q_len + n <= sizeof(loft_win_key_q); r++) {
            for (size_t k = 0; k < n; k++) {
                loft_win_key_q[loft_win_key_q_len++] = seq[k];
            }
        }
        return (int64_t) loft_win_key_q[loft_win_key_q_pos++];
    }
}

static int64_t loft_win_input_waiting(void) {
    if (loft_win_keys_held && loft_win_key_q_pos < loft_win_key_q_len) {
        return 1;
    }
    HANDLE h_in = GetStdHandle(STD_INPUT_HANDLE);
    if (!h_in || h_in == INVALID_HANDLE_VALUE) {
        return 0;
    }
    DWORD ftype = GetFileType(h_in);
    if (ftype == FILE_TYPE_PIPE) {
        DWORD there = 0;
        return !PeekNamedPipe(h_in, 0, 0, 0, &there, 0) || there > 0;
    }
    if (ftype == FILE_TYPE_DISK) {
        return 1;
    }
    if (ftype == FILE_TYPE_CHAR) {
        DWORD mode = 0;
        if (!GetConsoleMode(h_in, &mode)) {
            return 0;
        }
        int line_mode = !loft_win_keys_held && ((mode & ENABLE_LINE_INPUT) != 0);
        for (;;) {
            DWORD nev = 0;
            if (!GetNumberOfConsoleInputEvents(h_in, &nev) || nev == 0) {
                return 0;
            }
            INPUT_RECORD recs[32];
            DWORD ask = nev < 32 ? nev : 32;
            DWORD got = 0;
            if (!PeekConsoleInputW(h_in, recs, ask, &got) || got == 0) {
                return 0;
            }
            DWORD k = 0;
            for (; k < got; k++) {
                int is_key = (recs[k].EventType == KEY_EVENT);
                int down = is_key ? (recs[k].Event.KeyEvent.bKeyDown != 0) : 0;
                uint16_t vk = is_key ? (uint16_t) recs[k].Event.KeyEvent.wVirtualKeyCode : 0;
                uint16_t wc = is_key ? (uint16_t) recs[k].Event.KeyEvent.uChar.UnicodeChar : 0;
                if (loft_win_console_event_ready(is_key, down, vk, wc, line_mode)) {
                    return 1;
                }
            }
            /* In raw key mode, discard non-key / key-up noise records so mouse or window events
             * cannot hide behind the 32-record peek window; in line mode leave the buffer to the
             * OS line editor. */
            if (line_mode) {
                return 0;
            }
            DWORD drained = 0;
            if (!ReadConsoleInputW(h_in, recs, got, &drained) || drained == 0) {
                return 0;
            }
        }
    }
    return 0;
}

static volatile int loft_win_ctrl_c_seen = 0;
static int loft_win_ctrl_armed = 0;

static BOOL WINAPI loft_win_ctrl_handler(DWORD ctrl_type) {
    if (ctrl_type == CTRL_C_EVENT || ctrl_type == CTRL_BREAK_EVENT) {
        loft_win_ctrl_c_seen = 1;
        return TRUE;
    }
    return FALSE;
}

static void loft_win_watch_interrupt(int64_t on) {
    if (on) {
        if (!loft_win_ctrl_armed) {
            loft_win_ctrl_c_seen = 0;
            if (SetConsoleCtrlHandler(loft_win_ctrl_handler, TRUE)) {
                loft_win_ctrl_armed = 1;
            }
        }
    } else if (loft_win_ctrl_armed) {
        (void) SetConsoleCtrlHandler(loft_win_ctrl_handler, FALSE);
        loft_win_ctrl_armed = 0;
        loft_win_ctrl_c_seen = 0;
    }
}

static int64_t loft_win_take_interrupt(void) {
    if (loft_win_ctrl_c_seen) {
        loft_win_ctrl_c_seen = 0;
        return 1;
    }
    return 0;
}

/* One-shot console control handler for profiled servers on Windows (`loft_crt_profile_signals`,
 * matching POSIX `SIGINT` / `SIGTERM` with `SA_RESETHAND`): first Ctrl-C / Ctrl-Break / console
 * close sets `*loft_win_prof_asked` to `130` (`128 + 2`) or `143` (`128 + 15`) and removes itself
 * so a second Ctrl-C terminates an idle blocking read immediately. */
static volatile int *loft_win_prof_asked = 0;
static int loft_win_prof_ctrl_armed = 0;

static BOOL WINAPI loft_win_prof_ctrl_handler(DWORD ctrl_type) {
    if (ctrl_type == CTRL_C_EVENT || ctrl_type == CTRL_BREAK_EVENT || ctrl_type == CTRL_CLOSE_EVENT) {
        if (loft_win_prof_asked) {
            *loft_win_prof_asked = (ctrl_type == CTRL_C_EVENT) ? 130 : 143;
        }
        (void) SetConsoleCtrlHandler(loft_win_prof_ctrl_handler, FALSE);
        loft_win_prof_ctrl_armed = 0;
        return TRUE;
    }
    return FALSE;
}

static void loft_win_profile_signals(volatile int *asked_slot) {
    loft_win_prof_asked = asked_slot;
    if (!loft_win_prof_ctrl_armed) {
        if (SetConsoleCtrlHandler(loft_win_prof_ctrl_handler, TRUE)) {
            loft_win_prof_ctrl_armed = 1;
        }
    }
}

#endif /* _WIN32 || LOFT_WIN_CONSOLE_MOCK */

#endif /* LOFT_CRT_WIN_CONSOLE_H */
