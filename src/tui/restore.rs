//! Give the terminal back when a signal ends the process while a screen owns
//! it. Raw mode and the alternate screen live in the terminal, not in the
//! process, so a `kill` that skips the normal exit leaves the shell with no
//! echo, no cursor and the wrong screen.
//!
//! The handler runs async-signal-safe calls only: atomics, `write`,
//! `tcsetattr`, `signal` and `raise`. It ends the process the way the signal
//! would have, so a parent sees the real cause of death.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::OnceLock;

/// What ends a process while the user cannot answer: a `kill`, a closed
/// terminal window, and the Ctrl-C and Ctrl-\ that raw mode turns into keys
/// but another process can still send.
const SIGNALS: [libc::c_int; 4] = [libc::SIGTERM, libc::SIGHUP, libc::SIGINT, libc::SIGQUIT];

/// Mouse capture off, colours reset, cursor shown, alternate screen left.
/// Each is harmless when it was never turned on.
const LEAVE: &[u8] =
    b"\x1b[?1006l\x1b[?1015l\x1b[?1003l\x1b[?1002l\x1b[?1000l\x1b[0m\x1b[?25h\x1b[?1049l";

/// The terminal's settings from before raw mode.
static SAVED: OnceLock<libc::termios> = OnceLock::new();
/// A screen owns the terminal.
static LIVE: AtomicBool = AtomicBool::new(false);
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

extern "C" fn on_signal(sig: libc::c_int) {
    // SAFETY: only async-signal-safe calls, on statics set before arming.
    unsafe {
        if LIVE.load(Ordering::SeqCst) {
            if let Some(t) = SAVED.get() {
                libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, t);
            }
            libc::write(libc::STDOUT_FILENO, LEAVE.as_ptr().cast(), LEAVE.len());
        }
        // The signal is blocked inside its handler: it is delivered with the
        // default action as soon as this returns.
        libc::signal(sig, libc::SIG_DFL);
        libc::raise(sig);
    }
}

/// Start restoring the terminal on a fatal signal.
pub(super) fn arm() {
    LIVE.store(true, Ordering::SeqCst);
    let handler = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
    for (slot, sig) in PREVIOUS.iter().zip(SIGNALS) {
        // SAFETY: `on_signal` is async-signal-safe.
        let old = unsafe { libc::signal(sig, handler) };
        slot.store(old, Ordering::SeqCst);
    }
}

/// Stop, and put back the handlers that were there before.
pub(super) fn disarm() {
    if !LIVE.swap(false, Ordering::SeqCst) {
        return;
    }
    for (slot, sig) in PREVIOUS.iter().zip(SIGNALS) {
        // SAFETY: restores what `signal` returned.
        unsafe { libc::signal(sig, slot.load(Ordering::SeqCst)) };
    }
}
