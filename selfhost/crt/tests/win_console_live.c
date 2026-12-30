/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * Standalone C99 unit tests for `selfhost/crt/shim/crt_win_console.h` (@PLN254 Part 13.11b):
 *   1. Win32 virtual-key -> ANSI CSI escape translation (`VK_UP`, `VK_DOWN`, `VK_RIGHT`,
 *      `VK_LEFT`, `VK_HOME`, `VK_END`, `VK_DELETE`) and UTF-16 BMP + surrogate-pair -> UTF-8.
 *   2. `GetConsoleScreenBufferInfo` column detection, `ENABLE_VIRTUAL_TERMINAL_PROCESSING` on
 *      stderr, and `0` on non-console pipes/files/NUL.
 *   3. `GetConsoleMode` / `SetConsoleMode` raw key mode arming, `wRepeatCount` expansion, noise
 *      filtering, and exact mode restoration on disarm.
 *   4. `loft_win_input_waiting` across `FILE_TYPE_PIPE` (`PeekNamedPipe`), `FILE_TYPE_DISK`, and
 *      `FILE_TYPE_CHAR` consoles (both raw key mode and cooked `ENABLE_LINE_INPUT` mode).
 *   5. `SetConsoleCtrlHandler` (`CTRL_C_EVENT` / `CTRL_BREAK_EVENT`) console pause interrupt. */

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdint.h>

static int g_passed = 0;
static int g_failed = 0;

#define CHECK(cond, msg) do { \
    if (!(cond)) { \
        fprintf(stderr, "FAIL %s:%d: %s\n", __FILE__, __LINE__, (msg)); \
        g_failed++; \
    } else { \
        g_passed++; \
    } \
} while (0)

#if defined(_WIN32)
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <fcntl.h>
#include <io.h>
#include <wchar.h>
#include "../shim/crt_win_console.h"
#else

/* Exact Win32 console ABI mock on POSIX so every `#if defined(_WIN32)` line in
 * `crt_win_console.h` is compiled and exercised under ASan + UBSan on Linux and macOS too. */
#define LOFT_WIN_CONSOLE_MOCK 1
typedef void *HANDLE;
typedef uint32_t DWORD;
typedef uint16_t WORD;
typedef int16_t SHORT;
typedef uint16_t WCHAR;
typedef int BOOL;
#define WINAPI
#define TRUE 1
#define FALSE 0
#define INVALID_HANDLE_VALUE ((HANDLE) (intptr_t) -1)
#define STD_INPUT_HANDLE  ((DWORD) -10)
#define STD_ERROR_HANDLE  ((DWORD) -12)
#define FILE_TYPE_UNKNOWN 0x0000u
#define FILE_TYPE_DISK    0x0001u
#define FILE_TYPE_CHAR    0x0002u
#define FILE_TYPE_PIPE    0x0003u
#define ENABLE_PROCESSED_INPUT 0x0001u
#define ENABLE_LINE_INPUT      0x0002u
#define ENABLE_ECHO_INPUT      0x0004u
#define KEY_EVENT              0x0001u
#define MOUSE_EVENT            0x0002u
#define CTRL_C_EVENT           0u
#define CTRL_BREAK_EVENT       1u
#define CTRL_CLOSE_EVENT       2u

typedef struct { SHORT X; SHORT Y; } COORD;
typedef struct { SHORT Left; SHORT Top; SHORT Right; SHORT Bottom; } SMALL_RECT;
typedef struct {
    COORD dwSize;
    COORD dwCursorPosition;
    WORD wAttributes;
    SMALL_RECT srWindow;
    COORD dwMaximumWindowSize;
} CONSOLE_SCREEN_BUFFER_INFO;

typedef struct {
    BOOL bKeyDown;
    WORD wRepeatCount;
    WORD wVirtualKeyCode;
    WORD wVirtualScanCode;
    union {
        WCHAR UnicodeChar;
        char AsciiChar;
    } uChar;
    DWORD dwControlKeyState;
} KEY_EVENT_RECORD;

typedef struct {
    WORD EventType;
    union {
        KEY_EVENT_RECORD KeyEvent;
    } Event;
} INPUT_RECORD;

typedef BOOL (WINAPI *PHANDLER_ROUTINE)(DWORD);

static struct {
    DWORD in_type;
    DWORD err_type;
    int in_is_console;
    int err_is_console;
    DWORD in_mode;
    DWORD err_mode;
    SHORT win_left;
    SHORT win_right;
    DWORD pipe_avail;
    int pipe_ok;
    INPUT_RECORD events[64];
    size_t ev_head;
    size_t ev_tail;
    unsigned char fallback_bytes[32];
    size_t fb_pos;
    size_t fb_len;
    PHANDLER_ROUTINE ctrl_handler;
} mock_win;

static void mock_reset(void) {
    memset(&mock_win, 0, sizeof mock_win);
    mock_win.in_type = FILE_TYPE_CHAR;
    mock_win.err_type = FILE_TYPE_CHAR;
    mock_win.in_is_console = 1;
    mock_win.err_is_console = 1;
    mock_win.in_mode = ENABLE_PROCESSED_INPUT | ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT;
    mock_win.err_mode = ENABLE_PROCESSED_INPUT;
    mock_win.win_left = 0;
    mock_win.win_right = 119;
    mock_win.pipe_ok = 1;
}

static void mock_push_key(BOOL down, WORD vk, WCHAR wc, WORD repeat) {
    INPUT_RECORD *r = &mock_win.events[mock_win.ev_tail++];
    memset(r, 0, sizeof *r);
    r->EventType = KEY_EVENT;
    r->Event.KeyEvent.bKeyDown = down;
    r->Event.KeyEvent.wRepeatCount = repeat;
    r->Event.KeyEvent.wVirtualKeyCode = vk;
    r->Event.KeyEvent.uChar.UnicodeChar = wc;
}

static void mock_push_mouse(void) {
    INPUT_RECORD *r = &mock_win.events[mock_win.ev_tail++];
    memset(r, 0, sizeof *r);
    r->EventType = MOUSE_EVENT;
}

static HANDLE GetStdHandle(DWORD which) {
    if (which == STD_INPUT_HANDLE) return (HANDLE) (intptr_t) 1;
    if (which == STD_ERROR_HANDLE) return (HANDLE) (intptr_t) 2;
    return INVALID_HANDLE_VALUE;
}

static DWORD GetFileType(HANDLE h) {
    if (h == (HANDLE) (intptr_t) 1) return mock_win.in_type;
    if (h == (HANDLE) (intptr_t) 2) return mock_win.err_type;
    return FILE_TYPE_UNKNOWN;
}

static BOOL GetConsoleMode(HANDLE h, DWORD *out) {
    if (h == (HANDLE) (intptr_t) 1 && mock_win.in_is_console) { *out = mock_win.in_mode; return TRUE; }
    if (h == (HANDLE) (intptr_t) 2 && mock_win.err_is_console) { *out = mock_win.err_mode; return TRUE; }
    return FALSE;
}

static BOOL SetConsoleMode(HANDLE h, DWORD mode) {
    if (h == (HANDLE) (intptr_t) 1 && mock_win.in_is_console) { mock_win.in_mode = mode; return TRUE; }
    if (h == (HANDLE) (intptr_t) 2 && mock_win.err_is_console) { mock_win.err_mode = mode; return TRUE; }
    return FALSE;
}

static BOOL GetConsoleScreenBufferInfo(HANDLE h, CONSOLE_SCREEN_BUFFER_INFO *info) {
    if (h != (HANDLE) (intptr_t) 2 || !mock_win.err_is_console) return FALSE;
    memset(info, 0, sizeof *info);
    info->srWindow.Left = mock_win.win_left;
    info->srWindow.Right = mock_win.win_right;
    return TRUE;
}

static BOOL PeekNamedPipe(HANDLE h, void *b, DWORD bs, DWORD *br, DWORD *avail, DWORD *left) {
    (void) h; (void) b; (void) bs; (void) br; (void) left;
    if (!mock_win.pipe_ok) return FALSE;
    if (avail) *avail = mock_win.pipe_avail;
    return TRUE;
}

static BOOL GetNumberOfConsoleInputEvents(HANDLE h, DWORD *n) {
    if (h != (HANDLE) (intptr_t) 1 || !mock_win.in_is_console) return FALSE;
    *n = (DWORD) (mock_win.ev_tail - mock_win.ev_head);
    return TRUE;
}

static BOOL PeekConsoleInputW(HANDLE h, INPUT_RECORD *buf, DWORD len, DWORD *got) {
    if (h != (HANDLE) (intptr_t) 1 || !mock_win.in_is_console) return FALSE;
    size_t avail = mock_win.ev_tail - mock_win.ev_head;
    DWORD n = avail < (size_t) len ? (DWORD) avail : len;
    for (DWORD i = 0; i < n; i++) buf[i] = mock_win.events[mock_win.ev_head + i];
    *got = n;
    return TRUE;
}

static BOOL ReadConsoleInputW(HANDLE h, INPUT_RECORD *buf, DWORD len, DWORD *got) {
    if (h != (HANDLE) (intptr_t) 1 || !mock_win.in_is_console) return FALSE;
    size_t avail = mock_win.ev_tail - mock_win.ev_head;
    DWORD n = avail < (size_t) len ? (DWORD) avail : len;
    for (DWORD i = 0; i < n; i++) buf[i] = mock_win.events[mock_win.ev_head++];
    *got = n;
    return n > 0 ? TRUE : FALSE;
}

static int _read(int fd, void *buf, unsigned int cnt) {
    if (fd == 0 && cnt == 1 && mock_win.fb_pos < mock_win.fb_len) {
        *((unsigned char *) buf) = mock_win.fallback_bytes[mock_win.fb_pos++];
        return 1;
    }
    return 0;
}

static BOOL SetConsoleCtrlHandler(PHANDLER_ROUTINE fn, BOOL add) {
    mock_win.ctrl_handler = add ? fn : 0;
    return TRUE;
}

#include "../shim/crt_win_console.h"
#endif /* !_WIN32 */

static void test_pure_key_and_utf8_translation(void) {
    uint16_t hi = 0;
    uint8_t out[4];

    /* Navigation keys -> exact ANSI sequences `lil_line.loft::key` reads. */
    CHECK(loft_win_translate_key_once(1, LOFT_VK_UP, 0, &hi, out) == 3
          && memcmp(out, "\x1b[A", 3) == 0, "VK_UP -> ESC [ A");
    CHECK(loft_win_translate_key_once(1, LOFT_VK_DOWN, 0, &hi, out) == 3
          && memcmp(out, "\x1b[B", 3) == 0, "VK_DOWN -> ESC [ B");
    CHECK(loft_win_translate_key_once(1, LOFT_VK_RIGHT, 0, &hi, out) == 3
          && memcmp(out, "\x1b[C", 3) == 0, "VK_RIGHT -> ESC [ C");
    CHECK(loft_win_translate_key_once(1, LOFT_VK_LEFT, 0, &hi, out) == 3
          && memcmp(out, "\x1b[D", 3) == 0, "VK_LEFT -> ESC [ D");
    CHECK(loft_win_translate_key_once(1, LOFT_VK_HOME, 0, &hi, out) == 3
          && memcmp(out, "\x1b[H", 3) == 0, "VK_HOME -> ESC [ H");
    CHECK(loft_win_translate_key_once(1, LOFT_VK_END, 0, &hi, out) == 3
          && memcmp(out, "\x1b[F", 3) == 0, "VK_END -> ESC [ F");
    CHECK(loft_win_translate_key_once(1, LOFT_VK_DELETE, 0, &hi, out) == 4
          && memcmp(out, "\x1b[3~", 4) == 0, "VK_DELETE -> ESC [ 3 ~");

    /* Key-up and modifier-only events produce 0 bytes. */
    CHECK(loft_win_translate_key_once(0, LOFT_VK_UP, 0, &hi, out) == 0, "key-up ignored");
    CHECK(loft_win_translate_key_once(1, 0x10 /* VK_SHIFT */, 0, &hi, out) == 0, "modifier ignored");

    /* Non-ASCII BMP ('é' U+00E9) and UTF-16 surrogate pair ('🦀' U+1F980 = D83E DD80). */
    CHECK(loft_win_translate_key_once(1, 0, 0x00E9u, &hi, out) == 2
          && out[0] == 0xC3u && out[1] == 0xA9u, "U+00E9 -> C3 A9");
    CHECK(loft_win_translate_key_once(1, 0, 0xD83Eu, &hi, out) == 0 && hi == 0xD83Eu,
          "high surrogate buffered");
    CHECK(loft_win_translate_key_once(1, 0, 0xDD80u, &hi, out) == 4 && hi == 0
          && out[0] == 0xF0u && out[1] == 0x9Fu && out[2] == 0xA6u && out[3] == 0x80u,
          "low surrogate completes 4-byte UTF-8");

    /* Readiness in raw vs cooked line mode. */
    CHECK(loft_win_console_event_ready(1, 1, LOFT_VK_LEFT, 0, 0) == 1, "raw arrow ready");
    CHECK(loft_win_console_event_ready(1, 1, 0, 'a', 1) == 0, "cooked partial char not ready");
    CHECK(loft_win_console_event_ready(1, 1, 0, '\r', 1) == 1, "cooked Enter ready");
}

#if !defined(_WIN32)
static void test_mock_win32_console_session(void) {
    /* 1. Columns and VT processing on stderr; non-console returns 0. */
    mock_reset();
    CHECK(loft_win_input_columns() == 120, "120 columns from srWindow 0..119");
    CHECK((mock_win.err_mode & ENABLE_VIRTUAL_TERMINAL_PROCESSING) != 0,
          "VT output enabled on stderr");

    mock_win.in_is_console = 0;
    mock_win.in_type = FILE_TYPE_PIPE;
    CHECK(loft_win_input_columns() == 0, "pipe stdin answers 0 columns");
    CHECK(loft_win_input_keys(1) == 0, "pipe stdin refuses raw console mode");

    /* 2. Raw console key reading, repeat counts, mouse/key-up noise, and mode restore. */
    mock_reset();
    DWORD orig_mode = mock_win.in_mode;
    CHECK(loft_win_input_keys(1) == 1, "raw console mode armed");
    CHECK((mock_win.in_mode & (ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT)) == 0,
          "line, echo, and processed flags cleared");

    mock_push_mouse();
    mock_push_key(FALSE, 'A', 'a', 1);
    mock_push_key(TRUE, LOFT_VK_UP, 0, 1);
    mock_push_key(TRUE, 0, 0x00E9u, 2); /* 'é' repeated twice */
    mock_push_key(TRUE, 0, 3, 1);       /* Ctrl-C as byte 3 in raw mode */

    CHECK(loft_win_input_waiting() == 1, "waiting drains leading mouse/key-up and sees VK_UP");
    CHECK(loft_win_input_byte() == 27, "ESC");
    CHECK(loft_win_input_byte() == '[', "[");
    CHECK(loft_win_input_byte() == 'A', "A");
    CHECK(loft_win_input_byte() == 0xC3 && loft_win_input_byte() == 0xA9, "first é");
    CHECK(loft_win_input_byte() == 0xC3 && loft_win_input_byte() == 0xA9, "repeated é");
    CHECK(loft_win_input_byte() == 3, "Ctrl-C byte");
    CHECK(loft_win_input_waiting() == 0, "queue empty -> not waiting");

    CHECK(loft_win_input_keys(0) == 1, "raw console mode disarmed");
    CHECK(mock_win.in_mode == orig_mode, "original console mode restored");

    /* 3. Cooked console input_waiting vs pipe vs disk. */
    mock_reset();
    mock_push_key(TRUE, 'P', 'p', 1);
    CHECK(loft_win_input_waiting() == 0, "cooked console without Enter does not block _read");
    mock_push_key(TRUE, 0x0D, '\r', 1);
    CHECK(loft_win_input_waiting() == 1, "cooked console with Enter is ready");

    mock_reset();
    mock_win.in_is_console = 0;
    mock_win.in_type = FILE_TYPE_PIPE;
    mock_win.pipe_avail = 0;
    CHECK(loft_win_input_waiting() == 0, "empty open pipe -> 0");
    mock_win.pipe_avail = 17;
    CHECK(loft_win_input_waiting() == 1, "non-empty pipe -> 1");
    mock_win.pipe_avail = 0;
    mock_win.pipe_ok = 0;
    CHECK(loft_win_input_waiting() == 1, "closed pipe EOF -> 1");

    mock_reset();
    mock_win.in_is_console = 0;
    mock_win.in_type = FILE_TYPE_DISK;
    CHECK(loft_win_input_waiting() == 1, "disk file -> 1");

    /* 4. Console Ctrl-C / Ctrl-Break pause handler. */
    loft_win_watch_interrupt(1);
    CHECK(mock_win.ctrl_handler != 0 && loft_win_take_interrupt() == 0, "armed, none yet");
    CHECK(mock_win.ctrl_handler(CTRL_C_EVENT) == TRUE, "CTRL_C_EVENT handled");
    CHECK(loft_win_take_interrupt() == 1 && loft_win_take_interrupt() == 0, "taken once");
    CHECK(mock_win.ctrl_handler(CTRL_BREAK_EVENT) == TRUE && loft_win_take_interrupt() == 1,
          "CTRL_BREAK_EVENT handled");
    CHECK(mock_win.ctrl_handler(CTRL_CLOSE_EVENT) == FALSE, "other events not swallowed");
    loft_win_watch_interrupt(0);
    CHECK(mock_win.ctrl_handler == 0, "handler removed on disarm");

    /* 5. Profile console Ctrl-C / Ctrl-Break one-shot flush handler (`SA_RESETHAND` twin). */
    volatile int asked = 0;
    loft_win_profile_signals(&asked);
    CHECK(mock_win.ctrl_handler != 0 && asked == 0, "profile handler armed");
    CHECK(mock_win.ctrl_handler(CTRL_C_EVENT) == TRUE && asked == 130, "CTRL_C_EVENT -> 130");
    CHECK(mock_win.ctrl_handler == 0, "profile handler auto-unregistered after first event");
    asked = 0;
    loft_win_profile_signals(&asked);
    CHECK(mock_win.ctrl_handler != 0, "profile handler re-armed");
    CHECK(mock_win.ctrl_handler(CTRL_BREAK_EVENT) == TRUE && asked == 143 && mock_win.ctrl_handler == 0,
          "CTRL_BREAK_EVENT -> 143 and auto-unregistered");
}
#else
static void push_win_key(INPUT_RECORD *r, BOOL down, WORD vk, WCHAR wc, WORD repeat) {
    memset(r, 0, sizeof *r);
    r->EventType = KEY_EVENT;
    r->Event.KeyEvent.bKeyDown = down;
    r->Event.KeyEvent.wRepeatCount = repeat;
    r->Event.KeyEvent.wVirtualKeyCode = vk;
    r->Event.KeyEvent.uChar.UnicodeChar = wc;
}

static void test_live_win32_pipe(void) {
    HANDLE saved_in = GetStdHandle(STD_INPUT_HANDLE);
    int saved_fd0 = _dup(0);

    /* 1. Real Win32 anonymous pipe on stdin: `PeekNamedPipe` readiness + `_O_BINARY` upgrade on
     *    fd 0 (must preserve `\r\n` and `0x1A` Ctrl-Z without MSVCRT `_O_TEXT` translation). */
    HANDLE pr = 0, pw = 0;
    CHECK(CreatePipe(&pr, &pw, 0, 0) != 0, "CreatePipe");
    if (pr && pw) {
        int pfd = _open_osfhandle((intptr_t) pr, _O_RDONLY | _O_TEXT);
        CHECK(pfd >= 0, "_open_osfhandle pipe");
        if (pfd >= 0) {
            CHECK(_dup2(pfd, 0) == 0, "_dup2 pipe -> fd 0");
            _close(pfd);
            pr = (HANDLE) _get_osfhandle(0);
            (void) SetStdHandle(STD_INPUT_HANDLE, pr);

            CHECK(loft_win_input_columns() == 0, "pipe stdin answers 0 columns");
            CHECK(loft_win_input_keys(1) == 0, "pipe stdin refuses raw console mode");
            CHECK(loft_win_input_waiting() == 0, "empty open pipe -> not waiting");

            const unsigned char wire[6] = { 'a', 'b', '\r', '\n', 0x1Au, 'Z' };
            DWORD wrote = 0;
            CHECK(WriteFile(pw, wire, sizeof wire, &wrote, 0) != 0 && wrote == sizeof wire,
                  "WriteFile pipe payload");
            CHECK(loft_win_input_waiting() == 1, "non-empty pipe -> waiting");
            for (size_t i = 0; i < sizeof wire; i++) {
                int64_t b = loft_win_input_byte();
                CHECK(b == (int64_t) wire[i], "pipe byte preserved in binary mode");
            }
            CHECK(loft_win_input_waiting() == 0, "drained open pipe -> not waiting");
            CloseHandle(pw);
            pw = 0;
            CHECK(loft_win_input_waiting() == 1, "closed pipe EOF -> ready");
            CHECK(loft_win_input_byte() == -1, "closed pipe EOF -> -1");
        }
    }
    if (pw) CloseHandle(pw);
    if (saved_fd0 >= 0) {
        (void) _dup2(saved_fd0, 0);
        _close(saved_fd0);
    }
    (void) SetStdHandle(STD_INPUT_HANDLE, saved_in);
}

/* Runs inside a child spawned with `CREATE_NEW_CONSOLE | CREATE_NEW_PROCESS_GROUP` so its
 * `CONIN$` / `CONOUT$` and `GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, 0)` never touch the
 * parent runner's shared console (`STATUS_CONTROL_C_EXIT` = `0xC000013A`). */
static void test_live_win32_isolated_console(void) {
    HANDLE saved_in = GetStdHandle(STD_INPUT_HANDLE);
    HANDLE saved_err = GetStdHandle(STD_ERROR_HANDLE);
    HANDLE h_conin = CreateFileW(L"CONIN$", GENERIC_READ | GENERIC_WRITE,
                                 FILE_SHARE_READ | FILE_SHARE_WRITE, 0, OPEN_EXISTING, 0, 0);
    HANDLE h_conout = CreateFileW(L"CONOUT$", GENERIC_READ | GENERIC_WRITE,
                                  FILE_SHARE_READ | FILE_SHARE_WRITE, 0, OPEN_EXISTING, 0, 0);
    CHECK(h_conin != INVALID_HANDLE_VALUE && h_conout != INVALID_HANDLE_VALUE,
          "open private CONIN$ and CONOUT$ on Windows runner");
    if (h_conin != INVALID_HANDLE_VALUE && h_conout != INVALID_HANDLE_VALUE) {
        (void) SetStdHandle(STD_INPUT_HANDLE, h_conin);
        (void) SetStdHandle(STD_ERROR_HANDLE, h_conout);
        (void) FlushConsoleInputBuffer(h_conin);

        int64_t cols = loft_win_input_columns();
        DWORD err_mode = 0;
        CHECK(cols >= 1, "live Win32 console answers positive columns");
        CHECK(GetConsoleMode(h_conout, &err_mode) != 0
              && (err_mode & ENABLE_VIRTUAL_TERMINAL_PROCESSING) != 0,
              "live Win32 console enables ENABLE_VIRTUAL_TERMINAL_PROCESSING");

        DWORD orig_in_mode = 0;
        CHECK(GetConsoleMode(h_conin, &orig_in_mode) != 0, "GetConsoleMode CONIN$");
        CHECK(loft_win_input_keys(1) == 1, "live Win32 raw console mode armed");
        DWORD raw_mode = 0;
        CHECK(GetConsoleMode(h_conin, &raw_mode) != 0
              && (raw_mode & (ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT)) == 0,
              "live Win32 raw mode clears line, echo, and processed input flags");

        INPUT_RECORD recs[7];
        memset(&recs[0], 0, sizeof recs[0]);
        recs[0].EventType = MOUSE_EVENT;
        push_win_key(&recs[1], FALSE, 'A', 'a', 1);
        push_win_key(&recs[2], TRUE, LOFT_VK_UP, 0, 1);
        push_win_key(&recs[3], TRUE, 0, 0x00E9u, 2); /* 'é' repeated twice */
        push_win_key(&recs[4], TRUE, 0, 0xD83Eu, 1); /* high surrogate of U+1F980 */
        push_win_key(&recs[5], TRUE, 0, 0xDD80u, 1); /* low surrogate of U+1F980 */
        push_win_key(&recs[6], TRUE, 0, 3, 1);       /* Ctrl-C byte 3 in raw mode */
        DWORD written = 0;
        CHECK(WriteConsoleInputW(h_conin, recs, 7, &written) != 0 && written == 7,
              "WriteConsoleInputW 7 events");

        CHECK(loft_win_input_waiting() == 1, "live console drains mouse/key-up and sees VK_UP");
        CHECK(loft_win_input_byte() == 27 && loft_win_input_byte() == '[' && loft_win_input_byte() == 'A',
              "live console VK_UP -> ESC [ A");
        CHECK(loft_win_input_byte() == 0xC3 && loft_win_input_byte() == 0xA9, "live console first é");
        CHECK(loft_win_input_byte() == 0xC3 && loft_win_input_byte() == 0xA9, "live console repeated é");
        CHECK(loft_win_input_byte() == 0xF0 && loft_win_input_byte() == 0x9F
              && loft_win_input_byte() == 0xA6 && loft_win_input_byte() == 0x80,
              "live console UTF-16 surrogate pair -> 4-byte UTF-8");
        CHECK(loft_win_input_byte() == 3, "live console Ctrl-C byte 3");
        CHECK(loft_win_input_waiting() == 0, "live console empty after draining events");

        CHECK(loft_win_input_keys(0) == 1, "live Win32 raw console mode disarmed");
        DWORD restored_mode = 0;
        CHECK(GetConsoleMode(h_conin, &restored_mode) != 0 && restored_mode == orig_in_mode,
              "live Win32 original console mode restored");

        /* Cooked line-input readiness on real CONIN$: partial character waits, Enter is ready. */
        (void) SetConsoleMode(h_conin, orig_in_mode | ENABLE_LINE_INPUT);
        (void) FlushConsoleInputBuffer(h_conin);
        INPUT_RECORD line_ev[2];
        push_win_key(&line_ev[0], TRUE, 'P', 'p', 1);
        CHECK(WriteConsoleInputW(h_conin, &line_ev[0], 1, &written) != 0 && written == 1,
              "WriteConsoleInputW cooked char");
        CHECK(loft_win_input_waiting() == 0, "live cooked console without Enter -> 0");
        push_win_key(&line_ev[1], TRUE, 0x0D, '\r', 1);
        CHECK(WriteConsoleInputW(h_conin, &line_ev[1], 1, &written) != 0 && written == 1,
              "WriteConsoleInputW cooked Enter");
        CHECK(loft_win_input_waiting() == 1, "live cooked console with Enter -> 1");
        (void) FlushConsoleInputBuffer(h_conin);
        (void) SetConsoleMode(h_conin, orig_in_mode);

        /* Real Win32 console control interrupt delivery (`CTRL_BREAK_EVENT` -> pause & profile). */
        loft_win_watch_interrupt(1);
        CHECK(loft_win_take_interrupt() == 0, "no spurious interrupt before event");
        CHECK(GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, 0) != 0,
              "GenerateConsoleCtrlEvent CTRL_BREAK_EVENT for pause");
        for (int i = 0; i < 50 && !loft_win_ctrl_c_seen; i++) Sleep(10);
        CHECK(loft_win_take_interrupt() == 1, "live CTRL_BREAK_EVENT pauses run");
        CHECK(loft_win_take_interrupt() == 0, "live interrupt taken once");
        loft_win_watch_interrupt(0);

        volatile int asked = 0;
        loft_win_profile_signals(&asked);
        CHECK(GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, 0) != 0,
              "GenerateConsoleCtrlEvent CTRL_BREAK_EVENT for profile flush");
        for (int i = 0; i < 50 && asked == 0; i++) Sleep(10);
        CHECK(asked == 143 && loft_win_prof_ctrl_armed == 0,
              "live profile CTRL_BREAK_EVENT sets 143 and auto-unregisters");
    }
    if (h_conin != INVALID_HANDLE_VALUE) CloseHandle(h_conin);
    if (h_conout != INVALID_HANDLE_VALUE) CloseHandle(h_conout);
    (void) SetStdHandle(STD_INPUT_HANDLE, saved_in);
    (void) SetStdHandle(STD_ERROR_HANDLE, saved_err);
}

static void spawn_isolated_console_child(void) {
    wchar_t exe[MAX_PATH];
    DWORD n = GetModuleFileNameW(0, exe, MAX_PATH);
    CHECK(n > 0 && n < MAX_PATH, "GetModuleFileNameW");
    if (n == 0 || n >= MAX_PATH) return;

    SECURITY_ATTRIBUTES sa;
    memset(&sa, 0, sizeof sa);
    sa.nLength = sizeof sa;
    sa.bInheritHandle = TRUE;
    HANDLE out_r = 0, out_w = 0, nul_in = 0;
    CHECK(CreatePipe(&out_r, &out_w, &sa, 0) != 0, "CreatePipe child stdout");
    if (!out_r || !out_w) return;
    (void) SetHandleInformation(out_r, HANDLE_FLAG_INHERIT, 0);
    nul_in = CreateFileW(L"NUL", GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE, &sa,
                         OPEN_EXISTING, 0, 0);

    wchar_t cmd[MAX_PATH + 64];
    swprintf(cmd, MAX_PATH + 63, L"\"%ls\" --isolated-console", exe);
    cmd[MAX_PATH + 63] = 0;

    STARTUPINFOW si;
    PROCESS_INFORMATION pi;
    memset(&si, 0, sizeof si);
    memset(&pi, 0, sizeof pi);
    si.cb = sizeof si;
    si.dwFlags = STARTF_USESTDHANDLES | STARTF_USESHOWWINDOW;
    si.wShowWindow = SW_HIDE;
    si.hStdInput = nul_in;
    si.hStdOutput = out_w;
    si.hStdError = out_w;

    BOOL started = CreateProcessW(exe, cmd, 0, 0, TRUE,
                                  CREATE_NEW_CONSOLE | CREATE_NEW_PROCESS_GROUP,
                                  0, 0, &si, &pi);
    CloseHandle(out_w);
    if (nul_in && nul_in != INVALID_HANDLE_VALUE) CloseHandle(nul_in);
    CHECK(started != 0, "CreateProcessW --isolated-console");
    if (!started) {
        CloseHandle(out_r);
        return;
    }
    CloseHandle(pi.hThread);
    char buf[2048];
    size_t used = 0;
    for (;;) {
        DWORD got = 0;
        if (!ReadFile(out_r, buf + used, (DWORD) (sizeof(buf) - 1 - used), &got, 0) || got == 0) {
            break;
        }
        used += got;
        if (used + 1 >= sizeof(buf)) break;
    }
    buf[used] = '\0';
    CloseHandle(out_r);

    DWORD wait_rc = WaitForSingleObject(pi.hProcess, 30000);
    DWORD exit_code = 999;
    (void) GetExitCodeProcess(pi.hProcess, &exit_code);
    CloseHandle(pi.hProcess);
    if (wait_rc != WAIT_OBJECT_0 || exit_code != 0) {
        fprintf(stderr, "isolated console child failed (wait=%lu, code=%lu):\n%s\n",
                (unsigned long) wait_rc, (unsigned long) exit_code, buf);
    }
    CHECK(wait_rc == WAIT_OBJECT_0 && exit_code == 0,
          "isolated Win32 console child passed all live checks");
}
#endif

int main(int argc, char **argv) {
#if defined(_WIN32)
    if (argc > 1 && strcmp(argv[1], "--isolated-console") == 0) {
        test_live_win32_isolated_console();
        if (g_failed) {
            printf("FAILED isolated_console: %d failed, %d passed\n", g_failed, g_passed);
            fflush(stdout);
            return 1;
        }
        printf("isolated %d passed\n", g_passed);
        fflush(stdout);
        return 0;
    }
#else
    (void) argc;
    (void) argv;
#endif
    test_pure_key_and_utf8_translation();
#if !defined(_WIN32)
    test_mock_win32_console_session();
#else
    test_live_win32_pipe();
    spawn_isolated_console_child();
#endif
    if (g_failed) {
        printf("FAILED win_console: %d failed, %d passed\n", g_failed, g_passed);
        return 1;
    }
    printf("%d passed\n", g_passed);
    return 0;
}
