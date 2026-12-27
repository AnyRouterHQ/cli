/*
 * The one part of crash capture Blood cannot express (see crash.blood).
 *
 * A Blood trap has no hook. It prints its line with dprintf(3), restores the
 * terminal, and leaves through _exit(2). Both are libc symbols, so the
 * definitions here win at link time: dprintf holds the trap line back, and
 * _exit hands it to Blood once the terminal is the shell's again. Every other
 * call passes straight through, and a normal exit() never reaches this _exit.
 *
 * Windows does the same through snprintf and _exit.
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

#include <fcntl.h>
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

#else /* _WIN32 */

/* On Windows a trap formats its line with snprintf, writes it to the standard
 * error handle, and leaves through _exit as well. Declared by hand: the CRT
 * headers define snprintf inline. */
#include <stdarg.h>

extern int __stdio_common_vsprintf(uint64_t options, char *buf, size_t cap, const char *fmt,
                                   void *locale, va_list ap);
extern __declspec(dllimport) void *__stdcall GetStdHandle(uint32_t which);
extern __declspec(dllimport) int __stdcall SetStdHandle(uint32_t which, void *handle);
extern __declspec(dllimport) int __stdcall WriteFile(void *file, const void *data, uint32_t n,
                                                     uint32_t *written, void *overlapped);
extern __declspec(dllimport) uint32_t __stdcall GetEnvironmentVariableA(const char *name, char *out,
                                                                        uint32_t cap);
extern __declspec(dllimport) void *__stdcall GetCurrentProcess(void);
extern __declspec(dllimport) int __stdcall TerminateProcess(void *process, uint32_t status);
extern __declspec(dllimport) void __stdcall Sleep(uint32_t ms);
#define STDERR_HANDLE ((uint32_t)-12)
#define STANDARD_SNPRINTF 2 /* the C99 return value */

static atomic_flag claimed = ATOMIC_FLAG_INIT;
static _Thread_local int trapping; /* 1: taking the trap line, 2: in the handler */
static void *saved_stderr;
static int muted;

int snprintf(char *buf, size_t cap, const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    int n = __stdio_common_vsprintf(STANDARD_SNPRINTF, buf, cap, fmt, 0, ap);
    va_end(ap);
    if (!handler || trapping == 2) return n;
    if (trapping == 0) {
        if (__builtin_strncmp(fmt, "blood trap: ", 12) != 0) return n;
        /* One report per process: a second trapping thread waits for the exit. */
        if (atomic_flag_test_and_set(&claimed))
            for (;;) Sleep(1000);
        trapping = 1;
        used[SLOT_TRAP] = 0;
        /* The backtrace goes to the same handle: drop it, as on Unix. */
        char want[2];
        uint32_t len = GetEnvironmentVariableA("BLOOD_BACKTRACE", want, sizeof want);
        if (len == 0 || (len == 1 && want[0] == '0')) {
            saved_stderr = GetStdHandle(STDERR_HANDLE);
            muted = SetStdHandle(STDERR_HANDLE, 0);
        }
    }
    if (n > 0 && cap > 0) append(SLOT_TRAP, buf, (size_t)n < cap ? (size_t)n : cap - 1);
    return n;
}

void _exit(int status) {
    if (trapping) {
        if (muted) SetStdHandle(STDERR_HANDLE, saved_stderr);
        muted = 0;
        if (trapping == 1) {
            trapping = 2;
            handler();
        } else {
            /* The handler itself trapped: leave the first trap line as it was. */
            uint32_t written;
            WriteFile(GetStdHandle(STDERR_HANDLE), slots[SLOT_TRAP], (uint32_t)used[SLOT_TRAP], &written, 0);
        }
    }
    TerminateProcess(GetCurrentProcess(), (uint32_t)status);
    for (;;) Sleep(1000);
}

#endif
