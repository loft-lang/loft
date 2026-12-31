/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * A program and the ones it started (loft_process.h): a child does not outlive its program, and a
 * signal the terminal sends reaches both. */
#define LOFT_PROCESS 1
#include "check.h"
#include "loft_io.h"
#include "loft_process.h"

static loft_cx *const cx = &loft_main_cx;

#if defined(LOFT_POSIX_HOST)
/* `sh -c script`, its output a pipe. */
static loft_child started(const char *script) {
    char *argv[4] = { (char *) "sh", (char *) "-c", (char *) script, 0 };
    size_t lens[3] = { 2, 2, strlen(script) };
    loft_child c;
    loft_text why = { 0, 0, 0 };
    CHECK(loft_spawn(cx, argv, lens, 3, 0, 1, 0, &c, &why), "%.*s", (int) why.len, why.p);
    return c;
}
static void says_ready(int from) {
    char word[6];
    size_t n = 0;
    ssize_t k;
    while (n < sizeof word && (k = read(from, word + n, sizeof word - n)) > 0) n += (size_t) k;
    CHECK(n == 6 && memcmp(word, "ready\n", 6) == 0, "the child said %.*s", (int) n, word);
}
/* How child `pid` ended, waited for at most five seconds. */
static int ended(pid_t pid) {
    int st = 0;
    for (int i = 0; i < 500; i++) {
        pid_t got = waitpid(pid, &st, WNOHANG);
        if (got == pid) return st;
        CHECK(got == 0 || errno == EINTR || errno == ECHILD, "waitpid: %s", strerror(errno));
        loft_proc_nap(cx, 10000);
    }
    kill(pid, SIGKILL);
    CHECK(0, "process %d still ran after five seconds", (int) pid);
    return st;
}

#if defined(__linux__)
/* The program is killed with no chance to tidy up. */
static void a_child_ends_with_its_program(void) {
    int p[2];
    pid_t child = 0;
    CHECK(prctl(PR_SET_CHILD_SUBREAPER, 1) == 0, "an orphan comes to this test");
    CHECK(pipe(p) == 0, "a pipe");
    fflush(stdout);
    pid_t program = fork();
    if (program == 0) {
        loft_child c = started("echo ready; exec sleep 30");
        says_ready(c.out);
        ssize_t w = write(p[1], &c.pid, sizeof c.pid);
        (void) w;
        for (;;) pause();
    }
    close(p[1]);
    CHECK(read(p[0], &child, sizeof child) == (ssize_t) sizeof child, "the child's number");
    close(p[0]);
    kill(program, SIGKILL);
    CHECK(WIFSIGNALED(ended(program)), "the program is gone");
    int st = ended(child);
    CHECK(WIFSIGNALED(st) && WTERMSIG(st) == SIGTERM, "the child ended with %d", st);
    prctl(PR_SET_CHILD_SUBREAPER, 0);
}

#if defined(LOFT_PROC_WATCHER)
/* The watcher alone: a child in the program's own group, as `--native` starts one, ends with it, and one
 * that had ended before is not looked for. */
static void a_child_in_the_programs_group_ends_with_it(void) {
    int p[2];
    pid_t child[2] = { 0, 0 };
    CHECK(prctl(PR_SET_CHILD_SUBREAPER, 1) == 0, "an orphan comes to this test");
    CHECK(pipe(p) == 0, "a pipe");
    fflush(stdout);
    pid_t program = fork();
    if (program == 0) {
        for (int i = 0; i < 2; i++) {
            child[i] = fork();
            if (child[i] == 0) {
                /* (A program that is started holds no end of the pipe.) */
                if (loft_proc_watch_end >= 0) close(loft_proc_watch_end);
                for (;;) pause();
            }
            loft_proc_watch(cx, '+', child[i]);
        }
        loft_proc_watch(cx, '-', child[1]);
        ssize_t w = write(p[1], child, sizeof child);
        (void) w;
        for (;;) pause();
    }
    close(p[1]);
    CHECK(read(p[0], child, sizeof child) == (ssize_t) sizeof child, "the children's numbers");
    close(p[0]);
    kill(program, SIGKILL);
    CHECK(WIFSIGNALED(ended(program)), "the program is gone");
    int st = ended(child[0]);
    CHECK(WIFSIGNALED(st) && WTERMSIG(st) == SIGTERM, "the child ended with %d", st);
    CHECK(kill(child[1], 0) == 0, "the one let go of lives on");
    kill(child[1], SIGKILL);
    ended(child[1]);
    prctl(PR_SET_CHILD_SUBREAPER, 0);
}
#endif
#endif

static volatile sig_atomic_t t_heard;
static void hears(int sig) { t_heard = sig; }

/* A child has a group of its own, so the terminal's signal reaches this program alone. */
static void an_interrupt_is_passed_on(void) {
    fflush(stdout);
    pid_t program = fork();
    if (program == 0) {
        signal(SIGINT, hears);
        loft_child c = started("trap 'exit 7' INT; echo ready; while :; do sleep 0.05; done");
        says_ready(c.out);
        raise(SIGINT);
        int st = ended(c.pid);
        CHECK(WIFEXITED(st) && WEXITSTATUS(st) == 7, "the child ended with %d", st);
        CHECK(t_heard == SIGINT, "what the program did with it before, it still does");
        _exit(0);
    }
    CHECK(ended(program) == 0, "see above");
}
#endif

#if defined(LOFT_POSIX_HOST)
/* What the driver hands this program is its own (loft#3178); anything else goes on. */
static void a_child_does_not_take_this_programs_place(void) {
    static const char *const own[] = { "LOFT_SOURCE_DIR",  "LOFT_NATIVE_MAIN_FILE", "LOFT_LIVE_SRC",
                                       "LOFT_LIVE_STDLIB", "LOFT_LIVE_LIBS",        "LOFT_LIVE_DRIVER" };
    for (size_t i = 0; i < sizeof own / sizeof *own; i++) setenv(own[i], "/here", 1);
    setenv("LOFT_SOURCE_DIRECTORY", "kept", 1);
    setenv("LOFT_TIMEOUT", "kept", 1);
    loft_child c = started("echo \"$LOFT_SOURCE_DIR$LOFT_NATIVE_MAIN_FILE$LOFT_LIVE_SRC$LOFT_LIVE_STDLIB"
                           "$LOFT_LIVE_LIBS$LOFT_LIVE_DRIVER|$LOFT_SOURCE_DIRECTORY$LOFT_TIMEOUT|${PATH:+path}\"");
    char said[64] = { 0 };
    size_t n = 0;
    ssize_t k;
    while (n < sizeof said - 1 && (k = read(c.out, said + n, sizeof said - 1 - n)) > 0) n += (size_t) k;
    CHECK(strcmp(said, "|keptkept|path\n") == 0, "the child has %s", said);
    CHECK(ended(c.pid) == 0, "it ends");
    /* A program swapped in by a live reload is this one still. */
    CHECK(strcmp(getenv("LOFT_SOURCE_DIR"), "/here") == 0, "this program keeps its own");
    for (size_t i = 0; i < sizeof own / sizeof *own; i++) unsetenv(own[i]);
}
#endif

/* Windows gives the exit code of an MSYS program that a signal ended as the signal times 256. */
static void a_signals_exit_code_reads_as_on_unix(void) {
    static const int64_t said[][2] = {
        { 3840, 143 }, { 2304, 137 }, { 256, 129 }, { 64 << 8, 192 }, { 65 << 8, 65 << 8 },
        { 0, 0 }, { 1, 1 }, { 143, 143 }, { 3841, 3841 }, { -1, -1 }, { -256, -256 }, { 0x40010004, 0x40010004 },
    };
    for (size_t i = 0; i < sizeof said / sizeof *said; i++) SAME(loft_child_code(cx, said[i][0]), said[i][1]);
}

int main(void) {
#if defined(LOFT_POSIX_HOST)
#if defined(__linux__)
    RUN(a_child_ends_with_its_program);
#if defined(LOFT_PROC_WATCHER)
    RUN(a_child_in_the_programs_group_ends_with_it);
#endif
#endif
    RUN(an_interrupt_is_passed_on);
    RUN(a_child_does_not_take_this_programs_place);
#endif
    RUN(a_signals_exit_code_reads_as_on_unix);
    DONE();
}
