//! Give the terminal back when a signal ends the process while a screen owns
//! it. Raw mode and the alternate screen live in the terminal, not in the
//! process, so a `kill` that skips the normal exit leaves the shell with no
//! echo, no cursor and the wrong screen.
//!
//! The handler runs async-signal-safe calls only: atomics, `write`,
//! `tcsetattr`, `signal` and `raise`. It ends the process the way the signal
//! would have, so a parent sees the real cause of death.
//!
//! The release build aborts on a panic, which is SIGABRT, and the panic hook
//! runs first. The hook calls `give_back` before it prints, so its message
//! lands on the shell's screen, not on the alternate one that is about to go.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::OnceLock;

/// What ends a process while the user cannot answer: a `kill`, a closed
/// terminal window, the Ctrl-C and Ctrl-\ that raw mode turns into keys but
/// another process can still send, and an abort (`panic = "abort"`, a failed
/// allocation, a C library's `abort`).
const SIGNALS: [libc::c_int; 5] = [
    libc::SIGTERM,
    libc::SIGHUP,
    libc::SIGINT,
    libc::SIGQUIT,
    libc::SIGABRT,
];

/// Mouse capture off, colours reset, cursor shown, alternate screen left.
/// Each is harmless when it was never turned on.
const LEAVE: &[u8] =
    b"\x1b[?1006l\x1b[?1015l\x1b[?1003l\x1b[?1002l\x1b[?1000l\x1b[0m\x1b[?25h\x1b[?1049l";

/// The terminal's settings from before raw mode.
static SAVED: OnceLock<libc::termios> = OnceLock::new();
/// A screen, or a hidden prompt, owns the terminal.
static LIVE: AtomicBool = AtomicBool::new(false);
/// The owner is a screen. A hidden prompt changed only the settings: leaving
/// an alternate screen it never entered would move the cursor.
static SCREEN: AtomicBool = AtomicBool::new(false);
/// The terminal was already given back since the screen took it, so a second
/// caller (the hook, then the abort it ends in) leaves it alone: leaving the
/// alternate screen twice moves the cursor back to where it was saved.
static GIVEN_BACK: AtomicBool = AtomicBool::new(false);
/// The handlers that were there before ours, per entry of `SIGNALS`.
static PREVIOUS: [AtomicUsize; SIGNALS.len()] = [const { AtomicUsize::new(0) }; SIGNALS.len()];

/// Remember the cooked settings. Call before raw mode.
pub(super) fn save_terminal() {
    // SAFETY: a zeroed termios is a valid out-parameter for tcgetattr.
    let mut t: libc::termios = unsafe { std::mem::zeroed() };
    if unsafe { libc::tcgetattr(libc::STDIN_FILENO, &mut t) } == 0 {
        let _ = SAVED.set(t);
    }
}

/// Put the terminal back the way it was before the screen, once, if a screen
/// owns it. Async-signal-safe.
pub(crate) fn give_back() {
    if LIVE.load(Ordering::SeqCst) && !GIVEN_BACK.swap(true, Ordering::SeqCst) {
        // SAFETY: only async-signal-safe calls, on statics set before arming.
        unsafe {
            if let Some(t) = SAVED.get() {
                libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, t);
            }
            if SCREEN.load(Ordering::SeqCst) {
                libc::write(libc::STDOUT_FILENO, LEAVE.as_ptr().cast(), LEAVE.len());
            }
        }
    }
}

extern "C" fn on_signal(sig: libc::c_int) {
    give_back();
    // SAFETY: only async-signal-safe calls.
    unsafe {
        // The signal is blocked inside its handler: it is delivered with the
        // default action as soon as this returns.
        libc::signal(sig, libc::SIG_DFL);
        libc::raise(sig);
    }
}

/// Start restoring the terminal on a fatal signal.
pub(super) fn arm() {
    SCREEN.store(true, Ordering::SeqCst);
    watch();
}

/// The same for a line read with echo off. Call before echo goes off.
pub(crate) fn arm_hidden_prompt() {
    save_terminal();
    SCREEN.store(false, Ordering::SeqCst);
    watch();
}

fn watch() {
    GIVEN_BACK.store(false, Ordering::SeqCst);
    LIVE.store(true, Ordering::SeqCst);
    let handler = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
    for (slot, sig) in PREVIOUS.iter().zip(SIGNALS) {
        // A signal the parent asked to ignore (`trap '' HUP`) stays ignored.
        // SAFETY: a zeroed sigaction is a valid out-parameter; a null new
        // action only reads the current one.
        let mut current: libc::sigaction = unsafe { std::mem::zeroed() };
        let read = unsafe { libc::sigaction(sig, std::ptr::null(), &mut current) };
        if read == 0 && current.sa_sigaction == libc::SIG_IGN {
            slot.store(libc::SIG_IGN, Ordering::SeqCst);
            continue;
        }
        // SAFETY: `on_signal` is async-signal-safe.
        let old = unsafe { libc::signal(sig, handler) };
        slot.store(old, Ordering::SeqCst);
    }
}

/// Stop, and put back the handlers that were there before.
pub(crate) fn disarm() {
    if !LIVE.swap(false, Ordering::SeqCst) {
        return;
    }
    for (slot, sig) in PREVIOUS.iter().zip(SIGNALS) {
        // SAFETY: restores what `signal` returned.
        unsafe { libc::signal(sig, slot.load(Ordering::SeqCst)) };
    }
}
