/* ── lib/process: running a program (src/process_run.rs, src/platform_process.rs) ──────────
 * The one native behind `lib/process`, under its rule that **a stream is never left without a
 * reader**: every pipe a child holds is drained while it runs (one `poll` over all of them, where
 * the interpreter gives each a thread), so no pipe can fill while another is waited on.  The argv
 * arrives as one text, each word length-prefixed (`3:git3:log`); a text that starts with `@<op>:`
 * names one of the library's other operations, its words encoded the same way.  A child leads a
 * process group of its own, so a stop, a timeout and this program's end (Linux:
 * `PR_SET_PDEATHSIG`; macOS: a watcher) reach everything it started; the terminal's signals and `SIGTERM` are passed on to every
 * group this program holds.  `lib/git`'s native (`git_query`) runs git through the same
 * spawn.  On Windows the same rules hold over a job object per child and pipes the pump peeks
 * (@PLN203 C8).  Compiled in for a unit that reaches either (LOFT_PROCESS). */
#ifdef LOFT_PROCESS
#include <ctype.h>
#if defined(LOFT_POSIX_HOST)
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>
#include <dirent.h>
#if defined(__linux__)
#include <sys/prctl.h>
#endif
#elif defined(_WIN32)
/* `windows.h` after every runtime header that names `near` or `far`: only comments and strings
 * from here on, and generated names carry a prefix. */
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN 1
#endif
#ifndef NOMINMAX
#define NOMINMAX 1
#endif
#include <windows.h>
#include <direct.h>
#include <io.h>
#endif
/* A host this program can start another on: POSIX, or Windows (@PLN203 C8). */
#if defined(LOFT_POSIX_HOST) || defined(_WIN32)
#define LOFT_PROC_HOST 1
#endif

/* A Windows exit code read as on Unix: an MSYS/Cygwin program that signal `n` ended answers `n << 8`,
 * which is the `128 + n` it answers there. */
static loft_word loft_child_code(loft_cx *cx, loft_word r) {
    return r > 0 && (r & 0xff) == 0 && (r >> 8) >= 1 && (r >> 8) <= 64 ? 128 + (r >> 8) : r;
}

static const char loft_proc_malformed[] =
    "process: a malformed argv reached the binary — the library and the binary disagree";
static const char loft_proc_empty[] = "an empty command: there is no program to run";

/* The words of a length-prefixed argv, each a NUL-terminated copy (its length beside it); 0 when
 * `enc` is not one. */
typedef struct { char **v; size_t *len; size_t n; } loft_words;

static void loft_words_free(loft_cx *cx, loft_words *w) {
    for (size_t i = 0; i < w->n; i++) free(w->v[i]);
    free(w->v);
    free(w->len);
    w->v = 0;
    w->len = 0;
    w->n = 0;
}

static int loft_words_decode(loft_cx *cx, const char *p, size_t len, loft_words *w) {
    w->v = 0;
    w->len = 0;
    w->n = 0;
    size_t i = 0;
    while (i < len) {
        size_t n = 0, digits = 0;
        while (i < len && p[i] >= '0' && p[i] <= '9') {
            n = n * 10 + (size_t) (p[i] - '0');
            i++;
            digits++;
        }
        if (!digits || i >= len || p[i] != ':' || n > len - i - 1) {
            loft_words_free(cx, w);
            return 0;
        }
        i++;
        w->v = (char **) realloc(w->v, (w->n + 2) * sizeof *w->v);
        w->len = (size_t *) realloc(w->len, (w->n + 1) * sizeof *w->len);
        char *word = (char *) malloc(n + 1);
        if (!w->v || !w->len || !word) { fputs("loft: out of memory\n", stderr); abort(); }
        memcpy(word, p + i, n);
        word[n] = 0;
        w->len[w->n] = n;
        w->v[w->n++] = word;
        w->v[w->n] = 0;
        i += n;
    }
    return 1;
}

/* One answer of the native: the integer the library reads, and its two texts. */
typedef struct { int64_t code; loft_text out, err; } loft_proc_answer;

/* Is `entry` (`NAME=value`) one the driver hands to this program alone: where it lies, and what a live
 * reload builds again?  A program it starts lies elsewhere, and the driver of that one keeps what it
 * finds set (loft#3178). */
static int loft_env_is_own(loft_cx *cx, const char *entry) {
    static const char *const own[] = { "LOFT_SOURCE_DIR=",  "LOFT_NATIVE_MAIN_FILE=", "LOFT_LIVE_SRC=",
                                       "LOFT_LIVE_STDLIB=", "LOFT_LIVE_LIBS=",        "LOFT_LIVE_DRIVER=" };
    for (size_t i = 0; i < sizeof own / sizeof *own; i++)
        if (strncmp(entry, own[i], strlen(own[i])) == 0) return 1;
    return 0;
}

static void loft_proc_say(loft_cx *cx, loft_proc_answer *a, int64_t code, const char *out, const char *err) {
    a->code = code;
    if (out) loft_push_cstr(cx, &a->out, out);
    if (err) loft_push_cstr(cx, &a->err, err);
}

#if defined(LOFT_POSIX_HOST)
/* ── The child: spawn, ask, stop (platform_process.rs) ── */

/* The owned groups a forwarded signal reaches, and what each forwarded signal did before. */
LOFT_STATE volatile sig_atomic_t loft_proc_groups[256];
static const int loft_proc_forwarded[4] = { SIGINT, SIGQUIT, SIGHUP, SIGTERM };
LOFT_STATE struct sigaction loft_proc_previous[4];
LOFT_STATE uint8_t loft_proc_was_ignored[4];

static void loft_proc_forward(int sig) {
    for (size_t i = 0; i < 256; i++)
        if (loft_proc_groups[i] > 0) killpg((pid_t) loft_proc_groups[i], sig);
    for (int i = 0; i < 4; i++) {
        if (loft_proc_forwarded[i] != sig) continue;
        if (loft_proc_previous[i].sa_handler == SIG_DFL) {
            signal(sig, SIG_DFL);
            raise(sig);
        } else if (loft_proc_previous[i].sa_handler != SIG_IGN && loft_proc_previous[i].sa_handler != loft_proc_forward) {
            loft_proc_previous[i].sa_handler(sig);
        }
    }
}

#if defined(__APPLE__) || defined(LOFT_PROC_WATCHER)
/* This program's end on macOS, which has no `PR_SET_PDEATHSIG`: one watcher per program, started with its
 * first child, ends what is still running when the program ends, however it ends.  It is a shell reading
 * `+ <whom>` / `- <whom>` lines, `<whom>` as `kill` takes it (a group below zero, a process above), from a
 * pipe only this program writes: the end of that file IS the program's end (`platform_process.rs`, the
 * same script).  It leads a group of its own and ignores the terminal's signals. */
static const char loft_proc_watcher[] =
    "trap '' INT QUIT HUP TERM\n"
    "gs=' '\n"
    "while read -r op g; do\n"
    "  case $op in\n"
    "    +) gs=\"$gs$g \" ;;\n"
    "    -) n=' '; for x in $gs; do [ \"$x\" = \"$g\" ] || n=\"$n$x \"; done; gs=$n ;;\n"
    "  esac\n"
    "done\n"
    "for g in $gs; do kill -s TERM -- $g 2>/dev/null; done\n"
    "i=0\n"
    "while [ $i -lt 40 ]; do\n"
    "  alive=\n"
    "  for g in $gs; do kill -s 0 -- $g 2>/dev/null && alive=1; done\n"
    "  [ -z \"$alive\" ] && exit 0\n"
    "  sleep 0.05; i=$((i+1))\n"
    "done\n"
    "for g in $gs; do case $g in -*) kill -s KILL -- $g 2>/dev/null ;; esac; done\n";
LOFT_STATE int loft_proc_watch_end LOFT_INIT(-1);
LOFT_STATE int loft_proc_watch_once LOFT_INIT(0);

/* Tell the watcher of `whom`: '+' it runs, '-' it has ended.  Without a watcher (it could not start) the
 * program's own ends stop what it started, as before. */
static void loft_proc_watch(loft_cx *cx, char op, long whom) {
    if (loft_once_begin(&loft_proc_watch_once)) {
        int ends[2];
        if (pipe(ends) == 0) {
            fcntl(ends[1], F_SETFD, fcntl(ends[1], F_GETFD) | FD_CLOEXEC);
            pid_t pid = fork();
            if (pid == 0) {
                setpgid(0, 0);
                int nowhere = open("/dev/null", O_WRONLY);
                dup2(ends[0], 0);
                dup2(nowhere, 1);
                dup2(nowhere, 2);
                if (nowhere > 2) close(nowhere);
                if (ends[0] > 2) close(ends[0]);
                execl("/bin/sh", "sh", "-c", loft_proc_watcher, (char *) 0);
                _exit(127);
            }
            close(ends[0]);
            if (pid > 0) loft_proc_watch_end = ends[1];
            else close(ends[1]);
        }
        loft_once_end(&loft_proc_watch_once);
    }
    if (loft_proc_watch_end < 0 || whom == 0) return;
    char line[32];
    int n = snprintf(line, sizeof line, "%c %ld\n", op, whom);
    ssize_t told = write(loft_proc_watch_end, line, (size_t) n);
    (void) told;
}
#else
static void loft_proc_watch(loft_cx *cx, char op, long whom) { (void) cx; (void) op; (void) whom; }
#endif

LOFT_STATE int loft_fs_loft_proc_track_once LOFT_INIT(0);
static void loft_proc_track(loft_cx *cx, pid_t group, int on) {
    /* `@FR-C-Publish`: the handlers installed loft_fs_loft_proc_track_once, by the first thread that starts a child. */
    if (loft_once_begin(&loft_fs_loft_proc_track_once)) {
        for (int i = 0; i < 4; i++) {
            sigaction(loft_proc_forwarded[i], 0, &loft_proc_previous[i]);
            /* An ignored signal is ignored by the children too: there is nothing to pass on. */
            loft_proc_was_ignored[i] = loft_proc_previous[i].sa_handler == SIG_IGN;
            if (loft_proc_was_ignored[i]) continue;
            struct sigaction act;
            memset(&act, 0, sizeof act);
            act.sa_handler = loft_proc_forward;
            act.sa_flags = SA_RESTART;
            sigemptyset(&act.sa_mask);
            sigaction(loft_proc_forwarded[i], &act, 0);
        }
        loft_once_end(&loft_fs_loft_proc_track_once);
    }
    loft_proc_watch(cx, on ? '+' : '-', -(long) group);
    /* The groups table: any thread that starts or ends a child writes it, and the signal
     * handler reads it — each slot taken or given back by one compare-and-swap. */
    for (size_t i = 0; i < 256; i++) {
        sig_atomic_t expect = on ? 0 : (sig_atomic_t) group;
        if (LOFT_PUB_CAS(loft_proc_groups[i], expect, on ? (sig_atomic_t) group : 0) && on) break;
    }
}

/* A started child: its id (which names its group) and the pipes this program holds, -1 for one
 * it does not. */
typedef pid_t loft_pid;
typedef struct { loft_pid pid; int in, out, err; } loft_child;

static void loft_proc_cloexec(loft_cx *cx, int fd) {
    fcntl(fd, F_SETFD, fcntl(fd, F_GETFD) | FD_CLOEXEC);
}

static void loft_proc_close(loft_cx *cx, int fd) { close(fd); }
static void loft_proc_mkdir(loft_cx *cx, const char *dir) { mkdir(dir, 0777); }
static void loft_proc_nap(loft_cx *cx, int64_t us) {
    struct timespec ts = { (time_t) (us / 1000000), (long) (us % 1000000) * 1000 };
    nanosleep(&ts, 0);
}

extern char **environ;

/* The environment of a started program, for the caller to free; 0 when there is no memory for it. */
static char **loft_child_env(loft_cx *cx) {
    size_t n = 0, k = 0;
    while (environ && environ[n]) n++;
    char **env = (char **) malloc((n + 1) * sizeof *env);
    if (!env) return 0;
    for (size_t i = 0; i < n; i++)
        if (!loft_env_is_own(cx, environ[i])) env[k++] = environ[i];
    env[k] = 0;
    return env;
}

/* Start `argv` in a group of its own: stdin a pipe when `pin` (else empty), stdout and stderr
 * pipes when `pout`/`perr` (else this program's own).  0 and `why` the OS's error, said as
 * `{program}: {error} (os error N)`, when it cannot be started. */
static int loft_spawn(loft_cx *cx, char **argv, const size_t *lens, size_t n, int pin, int pout, int perr, loft_child *c,
                      loft_text *why) {
    for (size_t i = 0; i < n; i++) {
        if (strlen(argv[i]) != lens[i]) {
            loft_push_cstr(cx, why, argv[0]);
            loft_push_cstr(cx, why, ": nul byte found in provided data");
            return 0;
        }
    }
    int in[2] = { -1, -1 }, out[2] = { -1, -1 }, err[2] = { -1, -1 }, report[2] = { -1, -1 };
    if ((pin && pipe(in) != 0) || (pout && pipe(out) != 0) || (perr && pipe(err) != 0) || pipe(report) != 0) {
        int e = errno;
        loft_push_cstr(cx, why, argv[0]);
        loft_push_cstr(cx, why, ": ");
        loft_push_cstr(cx, why, strerror(e));
        return 0;
    }
    int ends[8] = { in[0], in[1], out[0], out[1], err[0], err[1], report[0], report[1] };
    for (int i = 0; i < 8; i++)
        if (ends[i] >= 0) loft_proc_cloexec(cx, ends[i]);
    /* Whatever this program wrote reaches its stream before the child's output does. */
    fflush(0);
    /* Made before the fork: another thread may hold the allocator or the environment at it. */
    char **env = loft_child_env(cx);
    pid_t parent = getpid();
    pid_t pid = fork();
    if (pid == 0) {
        setpgid(0, 0);
#if defined(__linux__) && !defined(LOFT_PROC_WATCHER)
        prctl(PR_SET_PDEATHSIG, SIGTERM);
        if (getppid() != parent) _exit(0);
#else
        (void) parent;
#endif
        /* The dispositions this program changed are not the child's (`std` resets SIGPIPE). */
        signal(SIGPIPE, SIG_DFL);
        sigset_t none;
        sigemptyset(&none);
        sigprocmask(SIG_SETMASK, &none, 0);
        int devnull = pin ? -1 : open("/dev/null", O_RDONLY);
        dup2(pin ? in[0] : devnull, 0);
        if (devnull > 2) close(devnull);
        if (pout) dup2(out[1], 1);
        if (perr) dup2(err[1], 2);
        if (env) environ = env;
        execvp(argv[0], argv);
        int e = errno;
        ssize_t w = write(report[1], &e, sizeof e);
        (void) w;
        _exit(127);
    }
    int e = errno;
    free(env);
    close(report[1]);
    if (pin) close(in[0]);
    if (pout) close(out[1]);
    if (perr) close(err[1]);
    int child_errno = 0;
    ssize_t got = pid > 0 ? read(report[0], &child_errno, sizeof child_errno) : 0;
    close(report[0]);
    if (pid < 0 || got == (ssize_t) sizeof child_errno) {
        if (pid > 0) {
            int status;
            waitpid(pid, &status, 0);
            e = child_errno;
        }
        if (pin) close(in[1]);
        if (pout) close(out[0]);
        if (perr) close(err[0]);
        char m[64];
        snprintf(m, sizeof m, " (os error %d)", e);
        loft_push_cstr(cx, why, argv[0]);
        loft_push_cstr(cx, why, ": ");
        loft_push_cstr(cx, why, strerror(e));
        loft_push_cstr(cx, why, m);
        return 0;
    }
    setpgid(pid, pid);
    loft_proc_track(cx, pid, 1);
    c->pid = pid;
    c->in = pin ? in[1] : -1;
    c->out = pout ? out[0] : -1;
    c->err = perr ? err[0] : -1;
    if (c->in >= 0) fcntl(c->in, F_SETFL, fcntl(c->in, F_GETFL) | O_NONBLOCK);
    return 1;
}

/* Has the child ended?  Asked without reaping it (`WNOWAIT`), so its id stays its own and a stop
 * of its group reaches nothing else; `block` waits.  A child that cannot be asked reads as ended. */
static int loft_child_exited(loft_cx *cx, pid_t pid, int block) {
    for (;;) {
        siginfo_t info;
        memset(&info, 0, sizeof info);
        int r = waitid(P_PID, (id_t) pid, &info, WEXITED | WNOWAIT | (block ? 0 : WNOHANG));
        if (r == 0) return info.si_pid != 0;
        if (errno != EINTR) return 1;
    }
}

/* `exit_code`: the program's own code, `128 + n` for signal `n`, -1 when it cannot be told. */
static int64_t loft_child_reap(loft_cx *cx, pid_t pid) {
    loft_proc_track(cx, pid, 0);
    int status = 0;
    while (waitpid(pid, &status, 0) < 0) {
        if (errno != EINTR) return -1;
    }
    if (WIFEXITED(status)) return WEXITSTATUS(status);
    if (WIFSIGNALED(status)) return 128 + WTERMSIG(status);
    return -1;
}

/* Wait up to `ms` for the child to end, backing off from 1 ms to 20: 1 when it did. */
static int loft_child_wait(loft_cx *cx, pid_t pid, int64_t ms) {
    int64_t until = loft_now_us(cx) + ms * 1000, step = 1000;
    for (;;) {
        if (loft_child_exited(cx, pid, 0)) return 1;
        int64_t now = loft_now_us(cx);
        if (now >= until) return 0;
        loft_proc_nap(cx, step < until - now ? step : until - now);
        step = step * 2 < 20000 ? step * 2 : 20000;
    }
}

/* `stop_tree`: the group is asked to end (`SIGTERM`), given two seconds, then killed, and the
 * child reaped — so its code usually reads as ended by `SIGTERM`. */
static int64_t loft_child_stop(loft_cx *cx, pid_t pid) {
    killpg(pid, SIGTERM);
    int64_t until = loft_now_us(cx) + 2000000;
    while (loft_now_us(cx) < until && !loft_child_exited(cx, pid, 0)) {
        struct timespec ts = { 0, 5000000 };
        nanosleep(&ts, 0);
    }
    killpg(pid, SIGKILL);
    kill(pid, SIGKILL);
    return loft_child_reap(cx, pid);
}

/* One `poll` round over the child's pipes: each output read into its text (EOF closes it), the
 * input fed as far as the pipe takes it (closed once all of it is in, or the child closed its
 * end).  `ms` -1 blocks.  Answers whether any pipe is still open. */
static int loft_child_pump(loft_cx *cx, loft_child *c, loft_text *out, loft_text *err, const char *in, size_t inlen,
                           size_t *fed, int ms) {
    struct pollfd fds[3];
    int nf = 0, io = -1, ie = -1, ii = -1;
    if (c->out >= 0) { fds[nf].fd = c->out; fds[nf].events = POLLIN; io = nf++; }
    if (c->err >= 0) { fds[nf].fd = c->err; fds[nf].events = POLLIN; ie = nf++; }
    if (c->in >= 0) { fds[nf].fd = c->in; fds[nf].events = POLLOUT; ii = nf++; }
    if (nf == 0) return 0;
    if (poll(fds, (nfds_t) nf, ms) <= 0) return 1;
    char buf[65536];
    int *ends[2] = { &c->out, &c->err };
    loft_text *into[2] = { out, err };
    int at[2] = { io, ie };
    for (int k = 0; k < 2; k++) {
        if (at[k] < 0 || !(fds[at[k]].revents & (POLLIN | POLLHUP | POLLERR))) continue;
        ssize_t r = read(*ends[k], buf, sizeof buf);
        if (r > 0) {
            if (into[k]) loft_push(cx, into[k], buf, (size_t) r);
        } else if (r == 0 || (errno != EINTR && errno != EAGAIN)) {
            close(*ends[k]);
            *ends[k] = -1;
        }
    }
    if (ii >= 0 && (fds[ii].revents & (POLLOUT | POLLERR | POLLHUP))) {
        ssize_t w = *fed < inlen ? write(c->in, in + *fed, inlen - *fed) : 0;
        if (w > 0) *fed += (size_t) w;
        /* A child that exits without reading its input closes the pipe: its choice, not a
         * failure of the run. */
        if (*fed >= inlen || (w < 0 && errno != EAGAIN && errno != EINTR)) {
            close(c->in);
            c->in = -1;
        }
    }
    return c->out >= 0 || c->err >= 0 || c->in >= 0;
}

#elif defined(_WIN32)
/* ── The child on Windows (platform_process.rs `os`, Windows) ──
 * A child is assigned to a job object of its own, created with KILL_ON_JOB_CLOSE: everything it
 * starts joins the job, a stop ends the whole job, and when this program ends the OS closes the
 * job and ends what is left.  It stays in the console's group, so the terminal's Ctrl-C reaches
 * it as it reaches this program.  Windows pipes cannot be polled: the pump asks each output pipe
 * what is waiting (`PeekNamedPipe`), napping between rounds when nothing moved, and the input is
 * written by a thread of its own.  A pipe is held as a CRT descriptor; the bytes go through
 * its handle (`_get_osfhandle`), never the CRT's text translation. */
/* What a pipe holds: the system's own answer to 0 is 4 KiB, which a nap of the pump (a tick of
 * the clock, 15 ms) then lets through once: 8 MiB took 23 seconds. */
#define LOFT_WIN_PIPE (1 << 18)
typedef int loft_pid; /* 1 + the child's row in `loft_win_children`; 0 for none */
typedef struct { HANDLE proc, job; } loft_win_child;
LOFT_STATE loft_win_child loft_win_children[256];
typedef struct { loft_pid pid; int in, out, err; } loft_child;

static void loft_proc_close(loft_cx *cx, int fd) { _close(fd); }
static void loft_proc_mkdir(loft_cx *cx, const char *dir) { _mkdir(dir); }
static void loft_proc_nap(loft_cx *cx, int64_t us) { Sleep((DWORD) ((us + 999) / 1000)); }
static void loft_proc_track(loft_cx *cx, loft_pid pid, int on) {
    (void) pid;
    (void) on;
}

static loft_win_child *loft_win_child_of(loft_cx *cx, loft_pid pid) {
    return pid >= 1 && pid <= 256 && loft_win_children[pid - 1].proc ? &loft_win_children[pid - 1] : 0;
}

/* One argument as the MSVC runtime's parser reads it back — `std::process`'s own quoting: quoted
 * when empty or holding a space or tab, a quote escaped, the backslashes before one doubled. */
static void loft_win_quote(loft_cx *cx, loft_text *cmd, const char *arg) {
    int quote = !*arg || strchr(arg, ' ') || strchr(arg, '\t');
    if (quote) loft_push_char(cx, cmd, '"');
    size_t backslashes = 0;
    for (const char *p = arg; *p; p++) {
        if (*p == '\\') {
            backslashes++;
        } else {
            if (*p == '"')
                for (size_t i = 0; i <= backslashes; i++) loft_push_char(cx, cmd, '\\');
            backslashes = 0;
        }
        loft_push_char(cx, cmd, *p);
    }
    if (quote) {
        for (size_t i = 0; i < backslashes; i++) loft_push_char(cx, cmd, '\\');
        loft_push_char(cx, cmd, '"');
    }
}

/* `{program}: {the OS's message} (os error N)`, as Rust's `io::Error` says it. */
static void loft_win_error(loft_cx *cx, loft_text *why, const char *program, DWORD e) {
    char msg[512];
    DWORD n = FormatMessageA(FORMAT_MESSAGE_FROM_SYSTEM | FORMAT_MESSAGE_IGNORE_INSERTS, 0, e, 0, msg,
                             (DWORD) sizeof msg, 0);
    while (n > 0 && (msg[n - 1] == '\r' || msg[n - 1] == '\n' || msg[n - 1] == ' ')) n--;
    msg[n] = 0;
    char tail[48];
    snprintf(tail, sizeof tail, " (os error %lu)", (unsigned long) e);
    loft_push_cstr(cx, why, program);
    loft_push_cstr(cx, why, ": ");
    loft_push_cstr(cx, why, n ? msg : "unknown error");
    loft_push_cstr(cx, why, tail);
}

/* This program's own stream `which` as a handle the child inherits. */
static HANDLE loft_win_inherit(loft_cx *cx, DWORD which) {
    HANDLE h = GetStdHandle(which), dup = 0;
    if (!h || h == INVALID_HANDLE_VALUE) return 0;
    if (!DuplicateHandle(GetCurrentProcess(), h, GetCurrentProcess(), &dup, 0, TRUE, DUPLICATE_SAME_ACCESS)) return 0;
    return dup;
}

/* The environment block of a started program, for the caller to free; 0 leaves it this program's. */
static wchar_t *loft_child_env(loft_cx *cx) {
    wchar_t *all = GetEnvironmentStringsW();
    if (!all) return 0;
    size_t n = 0, k = 0;
    while (all[n]) n += wcslen(all + n) + 1;
    wchar_t *env = (wchar_t *) malloc((n + 2) * sizeof *env);
    for (size_t i = 0; env && all[i];) {
        size_t len = wcslen(all + i) + 1;
        char name[32];
        size_t j = 0;
        for (; j < len - 1 && j < sizeof name - 1; j++) name[j] = all[i + j] < 128 ? (char) all[i + j] : '?';
        name[j] = 0;
        if (!loft_env_is_own(cx, name)) {
            memcpy(env + k, all + i, len * sizeof *env);
            k += len;
        }
        i += len;
    }
    /* A block ends with an empty entry, and one with none has two of them. */
    if (env) {
        if (!k) env[k++] = 0;
        env[k] = 0;
    }
    FreeEnvironmentStringsW(all);
    return env;
}

static int loft_spawn(loft_cx *cx, char **argv, const size_t *lens, size_t n, int pin, int pout, int perr, loft_child *c,
                      loft_text *why) {
    for (size_t i = 0; i < n; i++) {
        if (strlen(argv[i]) != lens[i]) {
            loft_push_cstr(cx, why, argv[0]);
            loft_push_cstr(cx, why, ": nul byte found in provided data");
            return 0;
        }
    }
    size_t slot = 0;
    while (slot < 256 && loft_win_children[slot].proc) slot++;
    if (slot == 256) {
        loft_push_cstr(cx, why, argv[0]);
        loft_push_cstr(cx, why, ": too many programs running at once");
        return 0;
    }
    SECURITY_ATTRIBUTES sa;
    memset(&sa, 0, sizeof sa);
    sa.nLength = sizeof sa;
    sa.bInheritHandle = TRUE;
    HANDLE in_r = 0, in_w = 0, out_r = 0, out_w = 0, err_r = 0, err_w = 0;
    int ok = (!pin || CreatePipe(&in_r, &in_w, &sa, LOFT_WIN_PIPE)) &&
             (!pout || CreatePipe(&out_r, &out_w, &sa, LOFT_WIN_PIPE)) &&
             (!perr || CreatePipe(&err_r, &err_w, &sa, LOFT_WIN_PIPE));
    HANDLE child_in = pin ? in_r : CreateFileA("NUL", GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE, &sa,
                                               OPEN_EXISTING, 0, 0);
    HANDLE child_out = pout ? out_w : loft_win_inherit(cx, STD_OUTPUT_HANDLE);
    HANDLE child_err = perr ? err_w : loft_win_inherit(cx, STD_ERROR_HANDLE);
    /* The ends this program keeps are not the child's. */
    if (in_w) SetHandleInformation(in_w, HANDLE_FLAG_INHERIT, 0);
    if (out_r) SetHandleInformation(out_r, HANDLE_FLAG_INHERIT, 0);
    if (err_r) SetHandleInformation(err_r, HANDLE_FLAG_INHERIT, 0);
    loft_text cmd = { 0, 0, 0 };
    for (size_t i = 0; i < n; i++) {
        if (i) loft_push_char(cx, &cmd, ' ');
        loft_win_quote(cx, &cmd, argv[i]);
    }
    loft_push_char(cx, &cmd, 0);
    /* Whatever this program wrote reaches its stream before the child's output does. */
    fflush(0);
    /* The command line as UTF-16, as `std::process` hands it over: through the ANSI call a
     * word's UTF-8 would reach the child in the code page's reading. */
    int wn = MultiByteToWideChar(CP_UTF8, 0, cmd.p, -1, 0, 0);
    wchar_t *wcmd = wn > 0 ? (wchar_t *) malloc((size_t) wn * sizeof *wcmd) : 0;
    if (wcmd) MultiByteToWideChar(CP_UTF8, 0, cmd.p, -1, wcmd, wn);
    STARTUPINFOW si;
    PROCESS_INFORMATION pi;
    memset(&si, 0, sizeof si);
    memset(&pi, 0, sizeof pi);
    si.cb = sizeof si;
    si.dwFlags = STARTF_USESTDHANDLES;
    si.hStdInput = child_in;
    si.hStdOutput = child_out;
    si.hStdError = child_err;
    DWORD e = 0;
    if (!wcmd) ok = 0;
    wchar_t *env = loft_child_env(cx);
    if (ok && !CreateProcessW(0, wcmd, 0, 0, TRUE, env ? CREATE_UNICODE_ENVIRONMENT : 0, env, 0, &si, &pi)) ok = 0;
    if (!ok) e = wcmd ? GetLastError() : ERROR_NOT_ENOUGH_MEMORY;
    free(env);
    free(wcmd);
    free(cmd.p);
    HANDLE child_ends[3] = { child_in, child_out, child_err };
    for (int i = 0; i < 3; i++)
        if (child_ends[i] && child_ends[i] != INVALID_HANDLE_VALUE) CloseHandle(child_ends[i]);
    if (!ok) {
        HANDLE mine[3] = { in_w, out_r, err_r };
        for (int i = 0; i < 3; i++)
            if (mine[i]) CloseHandle(mine[i]);
        loft_win_error(cx, why, argv[0], e);
        return 0;
    }
    CloseHandle(pi.hThread);
    HANDLE job = CreateJobObjectA(0, 0);
    if (job) {
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION li;
        memset(&li, 0, sizeof li);
        li.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        if (!SetInformationJobObject(job, JobObjectExtendedLimitInformation, &li, sizeof li) ||
            !AssignProcessToJobObject(job, pi.hProcess)) {
            CloseHandle(job);
            job = 0;
        }
    }
    loft_win_children[slot].proc = pi.hProcess;
    loft_win_children[slot].job = job;
    c->pid = (loft_pid) slot + 1;
    c->in = pin ? _open_osfhandle((intptr_t) in_w, 0) : -1;
    c->out = pout ? _open_osfhandle((intptr_t) out_r, 0) : -1;
    c->err = perr ? _open_osfhandle((intptr_t) err_r, 0) : -1;
    return 1;
}

static int loft_child_exited(loft_cx *cx, loft_pid pid, int block) {
    loft_win_child *w = loft_win_child_of(cx, pid);
    return !w || WaitForSingleObject(w->proc, block ? INFINITE : 0) == WAIT_OBJECT_0;
}

/* `exit_code`, with `own_code`'s reading. */
static int64_t loft_child_reap(loft_cx *cx, loft_pid pid) {
    loft_win_child *w = loft_win_child_of(cx, pid);
    if (!w) return -1;
    WaitForSingleObject(w->proc, INFINITE);
    DWORD code = 0;
    int64_t r = GetExitCodeProcess(w->proc, &code) ? (int64_t) (int32_t) code : -1;
    CloseHandle(w->proc);
    if (w->job) CloseHandle(w->job);
    w->proc = 0;
    w->job = 0;
    return loft_child_code(cx, r);
}

static int loft_child_wait(loft_cx *cx, loft_pid pid, int64_t ms) {
    loft_win_child *w = loft_win_child_of(cx, pid);
    return !w || WaitForSingleObject(w->proc, ms < 0 ? 0 : (DWORD) ms) == WAIT_OBJECT_0;
}

/* `stop_tree`: the job ended at once with the code a stop reads as on Unix (`128 + SIGTERM`). */
static int64_t loft_child_stop(loft_cx *cx, loft_pid pid) {
    loft_win_child *w = loft_win_child_of(cx, pid);
    if (!w) return -1;
    if (w->job) TerminateJobObject(w->job, 143);
    else TerminateProcess(w->proc, 143);
    return loft_child_reap(cx, pid);
}

/* The input a writer thread owns: its pipe and a copy of the bytes. */
typedef struct { int fd; size_t n; char p[1]; } loft_win_feed;

static DWORD WINAPI loft_win_feed_run(LPVOID arg) {
    loft_win_feed *f = (loft_win_feed *) arg;
    HANDLE h = (HANDLE) _get_osfhandle(f->fd);
    size_t at = 0;
    while (at < f->n) {
        DWORD w = 0;
        size_t left = f->n - at;
        if (!WriteFile(h, f->p + at, (DWORD) (left < (1u << 20) ? left : (1u << 20)), &w, 0) || !w) break;
        at += w;
    }
    _close(f->fd);
    free(f);
    return 0;
}

/* One round over the child's pipes, as the POSIX pump's: each output read into its text (its end
 * closes it), the input fed as far as the pipe takes it (closed once all of it is in, or the child
 * closed its end).  `ms` -1 waits until something moves.  Answers whether any pipe is still open. */
static int loft_child_pump(loft_cx *cx, loft_child *c, loft_text *out, loft_text *err, const char *in, size_t inlen,
                           size_t *fed, int ms) {
    int64_t began = loft_now_us(cx), until = ms < 0 ? -1 : began + (int64_t) ms * 1000, step = 500;
    char buf[65536];
    for (;;) {
        if (c->out < 0 && c->err < 0 && c->in < 0) return 0;
        int moved = 0;
        int *ends[2] = { &c->out, &c->err };
        loft_text *into[2] = { out, err };
        for (int k = 0; k < 2; k++) {
            if (*ends[k] < 0) continue;
            HANDLE h = (HANDLE) _get_osfhandle(*ends[k]);
            DWORD avail = 0, got = 0;
            if (!PeekNamedPipe(h, 0, 0, 0, &avail, 0)) {
                _close(*ends[k]);
                *ends[k] = -1;
                moved = 1;
                continue;
            }
            if (!avail) continue;
            if (ReadFile(h, buf, avail < sizeof buf ? avail : (DWORD) sizeof buf, &got, 0) && got) {
                if (into[k]) loft_push(cx, into[k], buf, (size_t) got);
            } else {
                _close(*ends[k]);
                *ends[k] = -1;
            }
            moved = 1;
        }
        /* The input goes to a thread of its own, as `std::process` gives it one: it writes a
         * copy of what is left, blocking, and closes the pipe — a child that exits without
         * reading closes its end, which ends the thread.  The pump only reads. */
        if (c->in >= 0) {
            size_t left = inlen - *fed;
            loft_win_feed *f = (loft_win_feed *) malloc(sizeof *f + (left ? left : 1));
            if (!f) { fputs("loft: out of memory\n", stderr); abort(); }
            f->fd = c->in;
            f->n = left;
            if (left) memcpy(f->p, in + *fed, left);
            HANDLE t = CreateThread(0, 0, loft_win_feed_run, f, 0, 0);
            if (t) {
                CloseHandle(t);
            } else {
                _close(f->fd);
                free(f);
            }
            *fed = inlen;
            c->in = -1;
            moved = 1;
        }
        if (moved) break;
        int64_t now = loft_now_us(cx);
        if (until >= 0 && now >= until) break;
        /* A child that talks on has more in a moment: its turn first, and only then a nap. */
        if (now - began < 1000) {
            Sleep(0);
            continue;
        }
        loft_proc_nap(cx, until >= 0 && until - now < step ? until - now : step);
        step = step * 2 < 10000 ? step * 2 : 10000;
    }
    return c->out >= 0 || c->err >= 0 || c->in >= 0;
}
#endif

#if defined(LOFT_PROC_HOST)
/* `run_live`: run to completion with `input` on stdin, both streams collected; with `limit_ms`
 * >= 0 a child still running then is stopped with its tree and the code is -2. */
static void loft_run_live(loft_cx *cx, loft_words *w, const char *in, size_t inlen, int64_t limit_ms, loft_proc_answer *a) {
    loft_child c;
    loft_text out = { 0, 0, 0 }, err = { 0, 0, 0 }, why = { 0, 0, 0 };
    if (!loft_spawn(cx, w->v, w->len, w->n, inlen > 0, 1, 1, &c, &why)) {
        a->code = -1;
        loft_push(cx, &a->err, why.p, why.len);
        free(why.p);
        return;
    }
    size_t fed = 0;
    int timed_out = 0;
    if (limit_ms >= 0) {
        /* The clock is watched on the child's end, not on its pipes. */
        int64_t until = loft_now_us(cx) + limit_ms * 1000;
        for (;;) {
            if (loft_child_exited(cx, c.pid, 0)) break;
            int64_t left = until - loft_now_us(cx);
            if (left <= 0) {
                timed_out = 1;
                break;
            }
            int ms = (int) (left / 1000 < 20 ? left / 1000 : 20);
            if (!loft_child_pump(cx, &c, &out, &err, in, inlen, &fed, ms)) {
                if (!loft_child_wait(cx, c.pid, left / 1000 + 1)) timed_out = 1;
                break;
            }
        }
        a->code = timed_out ? loft_child_stop(cx, c.pid) : loft_child_reap(cx, c.pid);
        if (timed_out) a->code = -2;
        while (loft_child_pump(cx, &c, &out, &err, in, inlen, &fed, -1)) {}
    } else {
        while (loft_child_pump(cx, &c, &out, &err, in, inlen, &fed, -1)) {}
        a->code = loft_child_reap(cx, c.pid);
    }
    loft_push_lossy(cx, &a->out, out.p, out.len);
    loft_push_lossy(cx, &a->err, err.p, err.len);
    free(out.p);
    free(err.p);
}

/* ── Recordings (process_run.rs `recording`): LOFT_RUN_RECORD writes every collecting run as
 * `<dir>/<NNN>-<program>/{argv,stdin,stdout,stderr,code}`; LOFT_RUN_REPLAY answers a run from
 * the first unused entry whose `argv` and `stdin` match (the same call twice walks its entries
 * and stays on the last), and a run with none answers -1 and says so. ── */

/* loft written in loft runs a program in its own process, and starts programs itself (the C
 * compiler) with the same library.  The switches are the program's: `LOFT_RUN_OWN` holds the number
 * of the process whose own calls are neither recorded nor replayed.  The interpreted program's calls
 * come through the unit that defines LOFT_REC_PROGRAM. */
static const char *loft_rec_dir(loft_cx *cx, const char *var) {
#ifndef LOFT_REC_PROGRAM
    const char *own = getenv("LOFT_RUN_OWN");
    if (own && atol(own) == (long) getpid()) return 0;
#endif
    const char *d = getenv(var);
    return d && *d ? d : 0;
}

/* The `argv` file's bytes: one word per line; 0 for a word a line cannot hold. */
static int loft_rec_key(loft_cx *cx, loft_words *w, loft_text *key) {
    for (size_t i = 0; i < w->n; i++) {
        if (memchr(w->v[i], '\n', w->len[i])) return 0;
        loft_push(cx, key, w->v[i], w->len[i]);
        loft_push(cx, key, "\n", 1);
    }
    return 1;
}

static int loft_rec_cmp(const void *a, const void *b) {
    return strcmp(*(char *const *) a, *(char *const *) b);
}

/* The subdirectories of `dir`, in name order, malloc'd; their count in `*n`. */
static char **loft_rec_entries(loft_cx *cx, const char *dir, size_t *n) {
    *n = 0;
    char **out = 0;
    size_t nn = 0;
    char **names = loft_dir_names(cx, dir, &nn);
    if (!names) return 0;
    for (size_t i = 0; i < nn; i++) {
        size_t len = strlen(dir) + strlen(loft_dir_name_own(names[i])) + 2;
        char *p = (char *) malloc(len);
        if (!p) { fputs("loft: out of memory\n", stderr); abort(); }
        snprintf(p, len, "%s/%s", dir, loft_dir_name_own(names[i]));
        free(names[i]);
        if (!loft_is_dir(cx, p)) {
            free(p);
            continue;
        }
        out = (char **) realloc(out, (*n + 1) * sizeof *out);
        if (!out) { fputs("loft: out of memory\n", stderr); abort(); }
        out[(*n)++] = p;
    }
    free(names);
    if (*n) qsort(out, *n, sizeof *out, loft_rec_cmp);
    return out;
}

/* `entry/name`'s bytes into `t`; 0 when it cannot be read. */
static int loft_rec_read(loft_cx *cx, const char *entry, const char *name, loft_text *t) {
    char p[8192];
    snprintf(p, sizeof p, "%s/%s", entry, name);
    FILE *f = fopen(p, "rb");
    if (!f) return 0;
    char buf[65536];
    size_t r;
    while ((r = fread(buf, 1, sizeof buf, f)) > 0) loft_push(cx, t, buf, r);
    fclose(f);
    return 1;
}

static void loft_rec_write(loft_cx *cx, const char *entry, const char *name, const char *p, size_t n) {
    char path[8192];
    snprintf(path, sizeof path, "%s/%s", entry, name);
    FILE *f = fopen(path, "wb");
    if (!f) return;
    if (n) fwrite(p, 1, n, f);
    fclose(f);
}

LOFT_STATE loft_text * loft_fs_loft_rec_replay_used_key LOFT_INIT(0);
LOFT_STATE size_t * loft_fs_loft_rec_replay_used_n LOFT_INIT(0);
LOFT_STATE size_t loft_fs_loft_rec_replay_nused LOFT_INIT(0);
static int loft_rec_replay(loft_cx *cx, loft_words *w, const char *in, size_t inlen, loft_proc_answer *a) {
    const char *dir = loft_rec_dir(cx, "LOFT_RUN_REPLAY");
    if (!dir) return 0;
    loft_text key = { 0, 0, 0 };
    if (!loft_rec_key(cx, w, &key)) {
        a->code = -1;
        loft_push_cstr(cx, &a->err, "process: no recording in ");
        loft_push_cstr(cx, &a->err, dir);
        loft_push_cstr(cx, &a->err, " for: a word holding a newline cannot be recorded");
        free(key.p);
        return 1;
    }
    size_t n = 0, nm = 0;
    char **all = loft_rec_entries(cx, dir, &n);
    char **matching = (char **) malloc((n + 1) * sizeof *matching);
    if (!matching) { fputs("loft: out of memory\n", stderr); abort(); }
    for (size_t i = 0; i < n; i++) {
        loft_text argv = { 0, 0, 0 }, stdin_ = { 0, 0, 0 };
        int ok = loft_rec_read(cx, all[i], "argv", &argv) && argv.len == key.len &&
                 (key.len == 0 || memcmp(argv.p, key.p, key.len) == 0);
        loft_rec_read(cx, all[i], "stdin", &stdin_);
        if (ok && stdin_.len == inlen && (inlen == 0 || memcmp(stdin_.p, in, inlen) == 0)) matching[nm++] = all[i];
        free(argv.p);
        free(stdin_.p);
    }
    if (nm == 0) {
        a->code = -1;
        loft_push_cstr(cx, &a->err, "process: no recording in ");
        loft_push_cstr(cx, &a->err, dir);
        loft_push_cstr(cx, &a->err, " for: ");
        for (size_t i = 0; i < w->n; i++) {
            if (i) loft_push(cx, &a->err, " ", 1);
            loft_push(cx, &a->err, w->v[i], w->len[i]);
        }
    } else {
        /* `@FR-C-Publish`: the replay's count per key is the program's, under the lock. */
        loft_pub_lock();
        size_t slot = loft_fs_loft_rec_replay_nused;
        for (size_t i = 0; i < loft_fs_loft_rec_replay_nused; i++)
            if (loft_fs_loft_rec_replay_used_key[i].len == key.len && memcmp(loft_fs_loft_rec_replay_used_key[i].p, key.p, key.len) == 0) slot = i;
        if (slot == loft_fs_loft_rec_replay_nused) {
            loft_fs_loft_rec_replay_used_key = (loft_text *) realloc(loft_fs_loft_rec_replay_used_key, (loft_fs_loft_rec_replay_nused + 1) * sizeof *loft_fs_loft_rec_replay_used_key);
            loft_fs_loft_rec_replay_used_n = (size_t *) realloc(loft_fs_loft_rec_replay_used_n, (loft_fs_loft_rec_replay_nused + 1) * sizeof *loft_fs_loft_rec_replay_used_n);
            if (!loft_fs_loft_rec_replay_used_key || !loft_fs_loft_rec_replay_used_n) { fputs("loft: out of memory\n", stderr); abort(); }
            loft_fs_loft_rec_replay_used_key[loft_fs_loft_rec_replay_nused] = loft_text_own(cx, loft_view(cx, &key));
            loft_fs_loft_rec_replay_used_n[loft_fs_loft_rec_replay_nused++] = 0;
        }
        size_t k = loft_fs_loft_rec_replay_used_n[slot] < nm - 1 ? loft_fs_loft_rec_replay_used_n[slot] : nm - 1;
        loft_fs_loft_rec_replay_used_n[slot]++;
        loft_pub_unlock();
        loft_text code = { 0, 0, 0 };
        a->code = -1;
        if (loft_rec_read(cx, matching[k], "code", &code)) {
            loft_push(cx, &code, "", 1);
            char *end = 0;
            const char *s = code.p;
            while (*s == ' ' || *s == '\t' || *s == '\n' || *s == '\r') s++;
            long long v = strtoll(s, &end, 10);
            while (end && (*end == ' ' || *end == '\t' || *end == '\n' || *end == '\r')) end++;
            if (end && end != s && *end == 0) a->code = v;
        }
        free(code.p);
        loft_rec_read(cx, matching[k], "stdout", &a->out);
        loft_rec_read(cx, matching[k], "stderr", &a->err);
    }
    for (size_t i = 0; i < n; i++) free(all[i]);
    free(all);
    free(matching);
    free(key.p);
    return 1;
}

static void loft_rec_record(loft_cx *cx, loft_words *w, const char *in, size_t inlen, const loft_proc_answer *a) {
    const char *dir = loft_rec_dir(cx, "LOFT_RUN_RECORD");
    if (!dir) return;
    loft_text key = { 0, 0, 0 };
    if (!loft_rec_key(cx, w, &key)) {
        free(key.p);
        return;
    }
    loft_proc_mkdir(cx, dir);
    size_t n = 0;
    char **all = loft_rec_entries(cx, dir, &n);
    for (size_t i = 0; i < n; i++) free(all[i]);
    free(all);
    const char *slash = strrchr(w->v[0], '/');
    const char *program = slash ? slash + 1 : w->v[0];
    char entry[8192];
    snprintf(entry, sizeof entry, "%s/%03zu-%s", dir, n + 1, *program ? program : "program");
    loft_proc_mkdir(cx, entry);
    char code[32];
    snprintf(code, sizeof code, "%lld\n", (long long) a->code);
    loft_rec_write(cx, entry, "argv", key.p, key.len);
    loft_rec_write(cx, entry, "stdin", in, inlen);
    loft_rec_write(cx, entry, "stdout", a->out.p, a->out.len);
    loft_rec_write(cx, entry, "stderr", a->err.p, a->err.len);
    loft_rec_write(cx, entry, "code", code, strlen(code));
    free(key.p);
}

/* `run_until`: the run, answered from a recording when one is armed, and written to one. */
static void loft_run_until(loft_cx *cx, loft_words *w, const char *in, size_t inlen, int64_t limit_ms, loft_proc_answer *a) {
    if (w->n == 0) {
        loft_proc_say(cx, a, -1, 0, loft_proc_empty);
        return;
    }
    if (loft_rec_replay(cx, w, in, inlen, a)) return;
    loft_run_live(cx, w, in, inlen, limit_ms, a);
    loft_rec_record(cx, w, in, inlen, a);
}

/* ── Started programs and line cursors, by the handle the library holds ── */

typedef struct { int64_t h; loft_pid pid; } loft_started;
typedef struct { loft_word h, code; } loft_ended;
LOFT_STATE loft_started *loft_started_tab LOFT_INIT(0);
LOFT_STATE size_t loft_nstarted LOFT_INIT(0);
LOFT_STATE int64_t loft_next_started LOFT_INIT(1);
/* The started programs that ended before anyone asked (`loft_started_sweep`): their codes. */
LOFT_STATE loft_ended *loft_ended_tab LOFT_INIT(0);
LOFT_STATE size_t loft_nended LOFT_INIT(0);

static loft_started *loft_started_find(loft_cx *cx, int64_t h) {
    for (size_t i = 0; i < loft_nstarted; i++)
        if (loft_started_tab[i].h == h) return &loft_started_tab[i];
    return 0;
}

static void loft_started_drop(loft_cx *cx, loft_started *s) {
    *s = loft_started_tab[--loft_nstarted];
}

/* The code of a program let go of, asked for once: 1 and `*code` when `h` is one. */
static int loft_ended_take(loft_cx *cx, loft_word h, loft_word *code) {
    for (size_t i = 0; i < loft_nended; i++) {
        if (loft_ended_tab[i].h != h) continue;
        *code = loft_ended_tab[i].code;
        loft_ended_tab[i] = loft_ended_tab[--loft_nended];
        return 1;
    }
    return 0;
}

/* Every started program that has ended is let go of, its code kept.  A program that starts one
 * after another and never asks held each in the process table until its own end, and on Windows
 * could start no more after 256. */
static void loft_started_sweep(loft_cx *cx) {
    for (size_t i = loft_nstarted; i-- > 0;) {
        loft_started *s = &loft_started_tab[i];
        if (!loft_child_exited(cx, s->pid, 0)) continue;
        loft_ended_tab = (loft_ended *) realloc(loft_ended_tab, (loft_nended + 1) * sizeof *loft_ended_tab);
        if (!loft_ended_tab) { fputs("loft: out of memory\n", stderr); abort(); }
        loft_ended_tab[loft_nended].h = s->h;
        loft_ended_tab[loft_nended++].code = loft_child_reap(cx, s->pid);
        loft_started_drop(cx, s);
    }
}

/* A cursor over ONE stream of a running program (`lines()`): each `next` reads that pipe up to a
 * line, draining the other stream and feeding the input meanwhile, so a program that talks on
 * both can never deadlock — a consumer that stops asking only slows it. */
typedef struct {
    int64_t h;
    loft_child c;
    int err;           /* the cursor reads stderr; the collected stream is then stdout */
    loft_text line;    /* bytes of the chosen stream not yet handed over */
    loft_text other;   /* the other stream, collected */
    char *input;
    size_t inlen, fed;
    int finished;
    int64_t code;
} loft_cursor;
LOFT_STATE loft_cursor **loft_cursors LOFT_INIT(0);
LOFT_STATE size_t loft_ncursors LOFT_INIT(0);
LOFT_STATE int64_t loft_next_cursor LOFT_INIT(1);

static loft_cursor *loft_cursor_find(loft_cx *cx, int64_t h) {
    for (size_t i = 0; i < loft_ncursors; i++)
        if (loft_cursors[i]->h == h) return loft_cursors[i];
    return 0;
}

static void loft_cursor_open(loft_cx *cx, int err, loft_words *w, loft_str input, loft_proc_answer *a) {
    if (w->n == 0) {
        loft_proc_say(cx, a, -1, 0, loft_proc_empty);
        return;
    }
    loft_cursor *k = (loft_cursor *) calloc(1, sizeof *k);
    if (!k) { fputs("loft: out of memory\n", stderr); abort(); }
    loft_text why = { 0, 0, 0 };
    if (!loft_spawn(cx, w->v, w->len, w->n, input.len > 0, 1, 1, &k->c, &why)) {
        a->code = -1;
        loft_push(cx, &a->err, why.p, why.len);
        free(why.p);
        free(k);
        return;
    }
    k->err = err;
    k->input = (char *) malloc(input.len + 1);
    if (!k->input) { fputs("loft: out of memory\n", stderr); abort(); }
    if (input.len) memcpy(k->input, input.p, input.len);
    k->inlen = input.len;
    k->h = loft_next_cursor++;
    loft_cursors = (loft_cursor **) realloc(loft_cursors, (loft_ncursors + 1) * sizeof *loft_cursors);
    if (!loft_cursors) { fputs("loft: out of memory\n", stderr); abort(); }
    loft_cursors[loft_ncursors++] = k;
    a->code = k->h;
}

/* One round over the cursor's pipes: the chosen stream into `line`, the other into `other`. */
static int loft_cursor_pump(loft_cx *cx, loft_cursor *k, int ms) {
    return k->err ? loft_child_pump(cx, &k->c, &k->other, &k->line, k->input, k->inlen, &k->fed, ms)
                  : loft_child_pump(cx, &k->c, &k->line, &k->other, k->input, k->inlen, &k->fed, ms);
}

/* Wait for the program to end and settle its streams, once: nobody reads the chosen stream any
 * more (its pipe closes), the other is drained to its end; `stop` ends the tree first. */
static void loft_cursor_finish(loft_cx *cx, loft_cursor *k, int stop) {
    if (k->finished) return;
    k->finished = 1;
    int *chosen = k->err ? &k->c.err : &k->c.out;
    if (*chosen >= 0) {
        loft_proc_close(cx, *chosen);
        *chosen = -1;
    }
    if (stop) k->code = loft_child_stop(cx, k->c.pid);
    while (loft_cursor_pump(cx, k, -1)) {}
    if (!stop) k->code = loft_child_reap(cx, k->c.pid);
}

static void loft_cursor_next(loft_cx *cx, int64_t h, loft_proc_answer *a) {
    loft_cursor *k = loft_cursor_find(cx, h);
    if (!k) {
        a->code = -1;
        return;
    }
    for (;;) {
        char *nl = k->line.len ? (char *) memchr(k->line.p, '\n', k->line.len) : 0;
        int open = (k->err ? k->c.err : k->c.out) >= 0 && !k->finished;
        if (nl || (!open && k->line.len)) {
            size_t n = nl ? (size_t) (nl - k->line.p) : k->line.len;
            size_t take = nl ? n + 1 : n;
            if (nl && n > 0 && k->line.p[n - 1] == '\r') n--;
            loft_push_lossy(cx, &a->out, k->line.p, n);
            memmove(k->line.p, k->line.p + take, k->line.len - take);
            k->line.len -= take;
            a->code = 1;
            return;
        }
        if (!open) {
            loft_cursor_finish(cx, k, 0);
            a->code = 0;
            return;
        }
        loft_cursor_pump(cx, k, -1);
    }
}

static void loft_cursor_done(loft_cx *cx, int64_t h, int stop, loft_proc_answer *a) {
    size_t at = loft_ncursors;
    for (size_t i = 0; i < loft_ncursors; i++)
        if (loft_cursors[i]->h == h) at = i;
    if (at == loft_ncursors) {
        a->code = -1;
        return;
    }
    loft_cursor *k = loft_cursors[at];
    loft_cursors[at] = loft_cursors[--loft_ncursors];
    loft_cursor_finish(cx, k, stop);
    a->code = k->code;
    loft_push_lossy(cx, k->err ? &a->out : &a->err, k->other.p, k->other.len);
    free(k->line.p);
    free(k->other.p);
    free(k->input);
    free(k);
}

/* `start()`: the program runs beside this one, its input empty and its output this program's. */
static void loft_proc_start(loft_cx *cx, loft_words *w, loft_proc_answer *a) {
    if (w->n == 0) {
        loft_proc_say(cx, a, -1, 0, loft_proc_empty);
        return;
    }
    loft_started_sweep(cx);
    loft_child c;
    loft_text why = { 0, 0, 0 };
    if (!loft_spawn(cx, w->v, w->len, w->n, 0, 0, 0, &c, &why)) {
        a->code = -1;
        loft_push(cx, &a->err, why.p, why.len);
        free(why.p);
        return;
    }
    loft_started_tab = (loft_started *) realloc(loft_started_tab, (loft_nstarted + 1) * sizeof *loft_started_tab);
    if (!loft_started_tab) { fputs("loft: out of memory\n", stderr); abort(); }
    loft_started_tab[loft_nstarted].h = loft_next_started;
    loft_started_tab[loft_nstarted++].pid = c.pid;
    a->code = loft_next_started++;
}
#endif

#if defined(LOFT_PROC_HOST)
/* ── lib/git (src/git_query.rs): a closed vocabulary of questions, each one's argv built here —
 * what the caller supplies is values (a ref, a path, a count), never options or a subcommand. ── */

/* Run `git [-C dir] <words>` to completion, stdin empty, stdout collected: 1 and its exit code
 * (-2 for one a signal ended), or 0 and why git could not be run. */
static int loft_git_run(loft_cx *cx, const char *dir, char **words, size_t nwords, loft_text *out, int64_t *code, loft_text *why) {
    char *argv[16];
    size_t lens[16], n = 0;
    argv[n++] = (char *) "git";
    if (*dir) {
        argv[n++] = (char *) "-C";
        argv[n++] = (char *) dir;
    }
    for (size_t i = 0; i < nwords && n < 15; i++) argv[n++] = words[i];
    argv[n] = 0;
    for (size_t i = 0; i < n; i++) lens[i] = strlen(argv[i]);
    loft_child c;
    loft_text err = { 0, 0, 0 };
    if (!loft_spawn(cx, argv, lens, n, 0, 1, 1, &c, why)) return 0;
    size_t fed = 0;
    while (loft_child_pump(cx, &c, out, &err, "", 0, &fed, -1)) {}
    free(err.p);
#if defined(LOFT_POSIX_HOST)
    loft_proc_track(cx, c.pid, 0);
    int status = 0;
    while (waitpid(c.pid, &status, 0) < 0 && errno == EINTR) {}
    *code = WIFEXITED(status) ? WEXITSTATUS(status) : -2;
#else
    *code = loft_child_reap(cx, c.pid);
#endif
    return 1;
}

/* `git_query(kind, a, b, n, dir, out) -> integer`: the exit status and the output; -1 when git
 * could not be asked at all, `out` then saying why (loft#1061: a failed query outside a
 * repository is not an empty answer). */
static int64_t loft_git_query(loft_cx *cx, int64_t kind, loft_str a, loft_str b, int64_t n, loft_str dir, loft_text *out) {
    out->len = 0;
    char *sa = loft_cstr_own(cx, a), *sb = loft_cstr_own(cx, b), *sd = loft_cstr_own(cx, dir);
    char count[32], range[8192], pretty[64];
    snprintf(count, sizeof count, "-%lld", (long long) (n < 1 ? 1 : n > 100000 ? 100000 : n));
    snprintf(range, sizeof range, "%s...HEAD", sa);
    char *w[8];
    size_t nw = 0;
#define LOFT_W(x) (w[nw++] = (char *) (x))
    switch (kind) {
    case 0: LOFT_W("rev-parse"); LOFT_W("--abbrev-ref"); LOFT_W("HEAD"); break;
    case 1: LOFT_W("rev-parse"); LOFT_W("--short"); LOFT_W("HEAD"); break;
    case 2: LOFT_W("log"); LOFT_W("-1"); LOFT_W("--pretty=%s"); break;
    case 3: LOFT_W("rev-parse"); LOFT_W("--verify"); LOFT_W("--quiet"); LOFT_W(sa); break;
    case 4: LOFT_W("rev-list"); LOFT_W("--left-right"); LOFT_W("--count"); LOFT_W(range); break;
    case 5: LOFT_W("diff"); LOFT_W("--name-status"); LOFT_W(range); break;
    case 6:
        snprintf(pretty, sizeof pretty, "--pretty=%%h%%x1f%%ad%%x1f%%s");
        LOFT_W("log"); LOFT_W(count); LOFT_W(pretty); LOFT_W("--date=short");
        break;
    case 7: LOFT_W("status"); LOFT_W("--short"); break;
    case 8: LOFT_W("diff"); LOFT_W(range); LOFT_W("--"); LOFT_W(sb); break;
    case 9: LOFT_W("show"); LOFT_W(sa); break;
    case 10: LOFT_W("show"); LOFT_W(sa); LOFT_W("--numstat"); LOFT_W("--pretty=format:"); break;
    case 11: LOFT_W("log"); LOFT_W(count); LOFT_W("--pretty=%h"); break;
    case 12: LOFT_W("diff"); LOFT_W("--name-only"); LOFT_W(range); break;
    case 13: LOFT_W("ls-files"); LOFT_W("--cached"); LOFT_W("--others"); LOFT_W("--exclude-standard"); break;
    default: break;
    }
#undef LOFT_W
    int64_t code = -1;
    char m[256];
    if (nw == 0) {
        snprintf(m, sizeof m, "this loft does not know git query %lld — the library is newer than the binary",
                 (long long) kind);
        loft_push_cstr(cx, out, m);
    } else if (a.len && a.p[0] == '-') {
        /* A git ref cannot begin with `-`: refusing one closes the option position. */
        loft_push_cstr(cx, out, "'");
        loft_push(cx, out, a.p, a.len);
        loft_push_cstr(cx, out, "' cannot be a git ref — a ref may not begin with '-'");
    } else {
        loft_text got = { 0, 0, 0 }, why = { 0, 0, 0 };
        if (!loft_git_run(cx, sd, w, nw, &got, &code, &why)) {
            code = -1;
            loft_push_cstr(cx, out, "cannot run git: ");
            /* The spawn says `git: <error>`; the query says it after its own words. */
            size_t skip = why.len >= 5 && memcmp(why.p, "git: ", 5) == 0 ? 5 : 0;
            loft_push(cx, out, why.p + skip, why.len - skip);
        } else if (code == 0) {
            loft_push_lossy(cx, out, got.p, got.len);
        } else {
            /* Asked in an exit status (`rev-parse --git-dir`), never read from git's prose. */
            char *probe[2] = { (char *) "rev-parse", (char *) "--git-dir" };
            loft_text o = { 0, 0, 0 }, y = { 0, 0, 0 };
            int64_t pc = -1;
            if (loft_git_run(cx, sd, probe, 2, &o, &pc, &y) && pc == 0) {
                loft_push_lossy(cx, out, got.p, got.len);
            } else {
                code = -1;
                loft_push_cstr(cx, out, "not a git repository: ");
                if (*sd) {
                    loft_push_cstr(cx, out, sd);
                } else {
                    char cwd[4096];
                    loft_push_cstr(cx, out, loft_cwd(cwd, sizeof cwd) ? cwd : "the working directory");
                }
            }
            free(o.p);
            free(y.p);
        }
        free(got.p);
        free(why.p);
    }
    free(sa);
    free(sb);
    free(sd);
    return code;
}
#else
static int64_t loft_git_query(loft_cx *cx, int64_t kind, loft_str a, loft_str b, int64_t n, loft_str dir, loft_text *out) {
    (void) kind; (void) a; (void) b; (void) n; (void) dir;
    out->len = 0;
    loft_push_cstr(cx, out, "cannot run git: this build cannot start a program");
    return -1;
}
#endif

/* A word that is a whole decimal integer (`str::parse::<i64>`); 0 when it is not one. */
static int loft_proc_number(loft_cx *cx, loft_words *w, size_t i, int64_t *v) {
    if (i >= w->n || w->len[i] == 0) return 0;
    char *end = 0;
    errno = 0;
    long long x = strtoll(w->v[i], &end, 10);
    if (errno || !end || *end || isspace((unsigned char) w->v[i][0])) return 0;
    *v = x;
    return 1;
}

/* `control`: one of the library's operations, `@<op>:<words>` (see process_run.rs). */
static void loft_proc_control(loft_cx *cx, const char *op, size_t oplen, loft_words *w, loft_str input, loft_proc_answer *a) {
#define LOFT_OP(s) (oplen == sizeof s - 1 && memcmp(op, s, oplen) == 0)
    int64_t h = 0, ms = 0;
    if (LOFT_OP("path")) {
        /* PathText::program on this host: a name no platform takes refuses the path; the
         * child is handed its normal form. */
        loft_str raw = w->n ? loft_lit(cx, w->v[0], w->len[0]) : loft_lit(cx, "", 0);
        size_t first = 0;
#if defined(_WIN32)
        /* A drive or a share is the path's prefix, not a name. */
        {
            char *pfx = (char *) malloc(raw.len + 1);
            if (!pfx) { fputs("loft: out of memory\n", stderr); abort(); }
            size_t plen = 0;
            int rooted = 0;
            first = loft_win_prefix(cx, raw, pfx, &plen, &rooted);
            free(pfx);
        }
#endif
        for (size_t i = first; i < raw.len;) {
            size_t s = i;
            while (i < raw.len && raw.p[i] != '/' && raw.p[i] != '\\') i++;
            size_t why_len = 0;
            char *why = i > s ? loft_name_refusal(cx, raw.p + s, i - s, &why_len) : 0;
            i++;
            if (why) {
                a->code = -1;
                loft_push_cstr(cx, &a->err, "path `");
                loft_push(cx, &a->err, raw.p, raw.len);
                loft_push_cstr(cx, &a->err, "`: ");
                loft_push(cx, &a->err, why, why_len);
                free(why);
                return;
            }
        }
        char *norm = loft_normalize(cx, raw, "", 0);
        a->code = 0;
        loft_push_cstr(cx, &a->out, norm ? norm : "");
        loft_path_free(cx, norm);
        return;
    }
#if defined(LOFT_PROC_HOST)
    if (LOFT_OP("start")) {
        loft_proc_start(cx, w, a);
    } else if (LOFT_OP("run")) {
        if (w->n == 0) {
            loft_proc_say(cx, a, -1, 0, loft_proc_malformed);
            return;
        }
        int64_t limit = 0;
        if (!loft_proc_number(cx, w, 0, &limit) || limit < 0) limit = 0;
        loft_words rest = { w->v + 1, w->len + 1, w->n - 1 };
        loft_run_until(cx, &rest, input.p, input.len, limit, a);
    } else if (LOFT_OP("wait")) {
        if (!loft_proc_number(cx, w, 0, &h) || !loft_proc_number(cx, w, 1, &ms)) {
            loft_proc_say(cx, a, -1, 0, loft_proc_malformed);
            return;
        }
        loft_started *s = loft_started_find(cx, h);
        loft_word left = 0;
        if (!s && loft_ended_take(cx, h, &left)) {
            char code[32];
            snprintf(code, sizeof code, "%lld", (long long) left);
            loft_proc_say(cx, a, 1, code, 0);
            return;
        }
        if (!s) {
            a->code = -1;
            return;
        }
        if (loft_child_wait(cx, s->pid, ms < 0 ? 0 : ms)) {
            char code[32];
            snprintf(code, sizeof code, "%lld", (long long) loft_child_reap(cx, s->pid));
            loft_started_drop(cx, s);
            loft_proc_say(cx, a, 1, code, 0);
        } else {
            a->code = 0;
        }
    } else if (LOFT_OP("alive")) {
        loft_started *s = loft_proc_number(cx, w, 0, &h) ? loft_started_find(cx, h) : 0;
        a->code = s && !loft_child_exited(cx, s->pid, 0);
    } else if (LOFT_OP("stop")) {
        loft_started *s = loft_proc_number(cx, w, 0, &h) ? loft_started_find(cx, h) : 0;
        char code[32];
        loft_word left = 0;
        if (!s && loft_ended_take(cx, h, &left)) {
            snprintf(code, sizeof code, "%lld", (long long) left);
            loft_proc_say(cx, a, 1, code, 0);
            return;
        }
        if (!s) {
            a->code = 0;
            return;
        }
        snprintf(code, sizeof code, "%lld", (long long) loft_child_stop(cx, s->pid));
        loft_started_drop(cx, s);
        loft_proc_say(cx, a, 1, code, 0);
    } else if (LOFT_OP("lines")) {
        if (w->n == 0) {
            loft_proc_say(cx, a, -1, 0, loft_proc_malformed);
            return;
        }
        loft_words rest = { w->v + 1, w->len + 1, w->n - 1 };
        loft_cursor_open(cx, w->len[0] == 3 && memcmp(w->v[0], "err", 3) == 0, &rest, input, a);
    } else if (LOFT_OP("next") || LOFT_OP("done") || LOFT_OP("lstop")) {
        if (!loft_proc_number(cx, w, 0, &h)) {
            loft_proc_say(cx, a, -1, 0, loft_proc_malformed);
            return;
        }
        if (LOFT_OP("next")) loft_cursor_next(cx, h, a);
        else loft_cursor_done(cx, h, LOFT_OP("lstop"), a);
    } else {
        loft_proc_say(cx, a, -1, 0, loft_proc_malformed);
    }
#else
    (void) h;
    (void) ms;
    (void) input;
    loft_proc_say(cx, a, -1, 0, "process: this build cannot start a program");
#endif
#undef LOFT_OP
}

/* `process_run(argv, input, out, err) -> integer`: the whole run, `out` and `err` replaced. */
static int64_t loft_process_run(loft_cx *cx, loft_str argv, loft_str input, loft_text *out, loft_text *err) {
    loft_proc_answer a = { 0, { 0, 0, 0 }, { 0, 0, 0 } };
    loft_words w;
    if (argv.len && argv.p[0] == '@' && memchr(argv.p, ':', argv.len)) {
        const char *colon = (const char *) memchr(argv.p, ':', argv.len);
        if (loft_words_decode(cx, colon + 1, argv.len - (size_t) (colon + 1 - argv.p), &w)) {
            loft_proc_control(cx, argv.p + 1, (size_t) (colon - argv.p - 1), &w, input, &a);
            loft_words_free(cx, &w);
        } else {
            loft_proc_say(cx, &a, -1, 0, loft_proc_malformed);
        }
    } else if (loft_words_decode(cx, argv.p, argv.len, &w)) {
#if defined(LOFT_PROC_HOST)
        loft_run_until(cx, &w, input.p, input.len, -1, &a);
#else
        loft_proc_say(cx, &a, -1, 0, "process: this build cannot start a program");
#endif
        loft_words_free(cx, &w);
    } else {
        loft_proc_say(cx, &a, -1, 0, loft_proc_malformed);
    }
    out->len = 0;
    err->len = 0;
    loft_push(cx, out, a.out.p, a.out.len);
    loft_push(cx, err, a.err.p, a.err.len);
    free(a.out.p);
    free(a.err.p);
    return a.code;
}
#endif
