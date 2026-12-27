/*
 * The one part of crash capture Blood cannot express (see crash.blood).
 *
 * A Blood trap has no hook. It prints its line with dprintf(3), restores the
 * terminal, and leaves through _exit(2). Both are libc symbols, so the
 * definitions here win at link time: dprintf holds the trap line back, and
 * _exit hands it to Blood once the terminal is the shell's again. Every other
 * call passes straight through, and a normal exit() never reaches this _exit.
 *
 * Windows does the same through WriteFile and _exit.
 *
 * The end of the file is a macOS fix that also has to run before Blood does.
 */
#undef _FORTIFY_SOURCE
#include <stdatomic.h>
#include <stddef.h>
#include <stdint.h>

/* Text kept for the handler: the test panic note, the trap line, and what the
 * run knew about itself. Numbered as the SLOT_ constants in crash.blood. */
#define SLOTS 4
#define SLOT_TRAP 3
#define SLOT_BYTES 4096
static char slots[SLOTS][SLOT_BYTES];
static size_t used[SLOTS];

static void append(unsigned slot, const char *p, size_t n) {
    if (n > SLOT_BYTES - used[slot]) n = SLOT_BYTES - used[slot];
    __builtin_memcpy(slots[slot] + used[slot], p, n);
    used[slot] += n;
}

void anyr_crash_keep(uint8_t slot, const uint8_t *p, size_t n) {
    if (slot >= SLOTS) return;
    used[slot] = 0;
    append(slot, (const char *)p, n);
}

size_t anyr_crash_text(uint8_t slot, uint8_t *out, size_t cap) {
    if (slot >= SLOTS) return 0;
    size_t n = used[slot] < cap ? used[slot] : cap;
    __builtin_memcpy(out, slots[slot], n);
    return n;
}

/* The breadcrumb ring: an index + 1 into CRUMBS, 0 for an empty place. */
#define RING 16
static _Atomic uint8_t trail[RING];
static _Atomic size_t head;

void anyr_crumb(uint8_t crumb) {
    size_t at = atomic_fetch_add_explicit(&head, 1, memory_order_relaxed) % RING;
    atomic_store_explicit(&trail[at], crumb, memory_order_relaxed);
}

/* Oldest first. */
size_t anyr_crash_trail(uint8_t *out, size_t cap) {
    size_t at = atomic_load_explicit(&head, memory_order_relaxed);
    size_t n = 0;
    for (size_t k = 0; k < RING && n < cap; k++) {
        uint8_t c = atomic_load_explicit(&trail[(at + k) % RING], memory_order_relaxed);
        if (c) out[n++] = c;
    }
    return n;
}

static void (*handler)(void);

void anyr_crash_arm(void (*h)(void)) { handler = h; }

#ifndef _WIN32

#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static atomic_flag claimed = ATOMIC_FLAG_INIT;
static _Thread_local int trapping; /* 1: taking the trap line, 2: in the handler */
static int saved_stderr = -1;

/* The backtrace follows the trap line through write(2). Drop it, as the Rust
 * build prints none, unless BLOOD_BACKTRACE asks for it. */
static void mute_stderr(void) {
    const char *want = getenv("BLOOD_BACKTRACE");
    if (want && strcmp(want, "0") != 0) return;
    int null = open("/dev/null", O_WRONLY);
    if (null < 0) return;
    saved_stderr = dup(2);
    if (saved_stderr >= 0) dup2(null, 2);
    close(null);
}

int dprintf(int fd, const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    int n;
    if (fd == 2 && handler && trapping != 2 &&
        (trapping == 1 || strncmp(fmt, "blood trap: ", 12) == 0)) {
        if (trapping == 0) {
            /* One report per process: a second trapping thread waits for the exit. */
            if (atomic_flag_test_and_set(&claimed))
                for (;;) pause();
            trapping = 1;
            used[SLOT_TRAP] = 0;
            mute_stderr();
        }
        char piece[1024];
        n = vsnprintf(piece, sizeof piece, fmt, ap);
        if (n > 0) append(SLOT_TRAP, piece, (size_t)n < sizeof piece ? (size_t)n : sizeof piece - 1);
    } else {
        n = vdprintf(fd, fmt, ap);
    }
    va_end(ap);
    return n;
}

static void unmute_stderr(void) {
    if (saved_stderr < 0) return;
    dup2(saved_stderr, 2);
    close(saved_stderr);
    saved_stderr = -1;
}

void _exit(int status) {
    if (trapping == 1) {
        trapping = 2;
        unmute_stderr();
        handler();
    } else if (trapping == 2) {
        /* The handler itself trapped: leave the first trap line as it was. */
        ssize_t ignored = write(2, slots[SLOT_TRAP], used[SLOT_TRAP]);
        (void)ignored;
    }
    _Exit(status);
}


/* A parent can start anyr with 0, 1 or 2 closed. The next file opened would
 * take that number, and a message or an agent's output would land in it. Rust's
 * runtime puts /dev/null there before main, and so does this. */
__attribute__((constructor)) static void open_standard_streams(void) {
    for (int fd = 0; fd < 3; fd++)
        if (fcntl(fd, F_GETFD) < 0 && errno == EBADF && open("/dev/null", O_RDWR) != fd) break;
}

#ifdef __APPLE__
#include <signal.h>

/* macOS keeps the SA_SIGINFO flag of a default signal across exec. Blood reads
 * such a signal as handled by someone else, so it does not give the terminal
 * back on it. signal() clears the flag; an ignored signal stays ignored. */
__attribute__((constructor)) static void clear_inherited_signal_flags(void) {
    static const int fatal[] = {SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGTSTP};
    for (size_t i = 0; i < sizeof fatal / sizeof *fatal; i++)
        if (signal(fatal[i], SIG_DFL) == SIG_IGN) signal(fatal[i], SIG_IGN);
}
#endif

/* All of `p` on stdout, and 0, else the errno. A non-blocking stdout (a pipe
   from a parent that set it so) is waited for, not given up on. */
int anyr_write_out(const uint8_t *p, size_t n) {
    while (n > 0) {
        ssize_t put = write(1, p, n);
        if (put >= 0) {
            p += put;
            n -= (size_t)put;
        } else if (errno == EAGAIN || errno == EWOULDBLOCK) {
            struct pollfd out = {1, POLLOUT, 0};
            poll(&out, 1, -1);
        } else if (errno != EINTR) {
            return errno;
        }
    }
    return 0;
}

#else /* _WIN32 */

/* On Windows a trap writes its line and the backtrace with WriteFile, and
 * leaves through _exit as well. Declared by hand: windows.h would mark
 * WriteFile as imported. The real one is looked up by name. */
#include <string.h>

/* Windows writes through std (out.blood); this only has to link. */
int anyr_write_out(const uint8_t *p, size_t n) {
    (void)p;
    (void)n;
    return 0;
}

typedef int(__stdcall *write_file)(void *file, const void *data, uint32_t n, uint32_t *written,
                                   void *overlapped);
extern __declspec(dllimport) void *__stdcall GetStdHandle(uint32_t which);
extern __declspec(dllimport) void *__stdcall GetModuleHandleA(const char *name);
extern __declspec(dllimport) void *__stdcall GetProcAddress(void *module, const char *name);
extern __declspec(dllimport) uint32_t __stdcall GetEnvironmentVariableA(const char *name, char *out,
                                                                        uint32_t cap);
extern __declspec(dllimport) void *__stdcall GetCurrentProcess(void);
extern __declspec(dllimport) int __stdcall TerminateProcess(void *process, uint32_t status);
extern __declspec(dllimport) void __stdcall Sleep(uint32_t ms);
#define STDERR_HANDLE ((uint32_t)-12)

static atomic_flag claimed = ATOMIC_FLAG_INIT;
static _Thread_local int trapping; /* 1: taking the trap line, 2: in the handler */

static write_file real_write(void) {
    static _Atomic(write_file) found;
    write_file f = atomic_load_explicit(&found, memory_order_relaxed);
    if (!f) {
        f = (write_file)GetProcAddress(GetModuleHandleA("kernel32.dll"), "WriteFile");
        atomic_store_explicit(&found, f, memory_order_relaxed);
    }
    return f;
}

/* Only an explicit BLOOD_BACKTRACE keeps the backtrace, as on Unix. */
static int wants_backtrace(void) {
    char v[2];
    uint32_t n = GetEnvironmentVariableA("BLOOD_BACKTRACE", v, sizeof v);
    return n > 1 || (n == 1 && v[0] != '0');
}

int __stdcall WriteFile(void *file, const void *data, uint32_t n, uint32_t *written, void *overlapped) {
    if (!handler || trapping == 2 || (trapping == 0 && (n < 12 || memcmp(data, "blood trap: ", 12) != 0)) ||
        file != GetStdHandle(STDERR_HANDLE))
        return real_write()(file, data, n, written, overlapped);
    if (trapping == 0) {
        /* One report per process: a second trapping thread waits for the exit. */
        if (atomic_flag_test_and_set(&claimed))
            for (;;) Sleep(1000);
        trapping = 1;
        used[SLOT_TRAP] = 0;
    }
    /* The first line is the trap; the backtrace follows it on the same handle. */
    if (!memchr(slots[SLOT_TRAP], '\n', used[SLOT_TRAP])) {
        const char *end = memchr(data, '\n', n);
        append(SLOT_TRAP, data, end ? (size_t)(end - (const char *)data) + 1 : n);
    } else if (wants_backtrace()) {
        return real_write()(file, data, n, written, overlapped);
    }
    if (written) *written = n;
    return 1;
}

void _exit(int status) {
    if (trapping == 1) {
        trapping = 2;
        handler();
    } else if (trapping == 2) {
        /* The handler itself trapped: leave the first trap line as it was. */
        uint32_t written;
        real_write()(GetStdHandle(STDERR_HANDLE), slots[SLOT_TRAP], (uint32_t)used[SLOT_TRAP], &written, 0);
    }
    TerminateProcess(GetCurrentProcess(), (uint32_t)status);
    for (;;) Sleep(1000);
}

#endif
