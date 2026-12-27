//! What anyr prints to stdout. `std`'s `print!` panics when a write fails, and
//! the release build aborts on a panic. The crate's own `print!` and `println!`
//! below take its place, and code that wants a writer uses [`Stdout`].

use std::io::{self, Write};

/// Stdout that waits when a non-blocking pipe is full, and ends the run with
/// one line when the output cannot be written. A reader that went away is
/// handed back to the caller (on Unix SIGPIPE ends the process first).
pub struct Stdout;

impl Write for Stdout {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        waiting(|| io::stdout().write(buf))
    }

    fn flush(&mut self) -> io::Result<()> {
        waiting(|| io::stdout().flush())
    }
}

/// A failed `write` or `flush` took nothing, so it is safe to repeat.
fn waiting<T>(mut op: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    loop {
        match op() {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => wait_until_writable(),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() != io::ErrorKind::BrokenPipe => {
                let why = e.to_string();
                let why = why.split(" (os error").next().unwrap_or_default();
                let _ = writeln!(io::stderr(), "could not write output: {why}");
                std::process::exit(crate::exit::ERROR);
            }
            done => return done,
        }
    }
}

#[cfg(unix)]
fn wait_until_writable() {
    let mut fd = libc::pollfd {
        fd: libc::STDOUT_FILENO,
        events: libc::POLLOUT,
        revents: 0,
    };
    // SAFETY: one valid pollfd. An error here only means the write is retried.
    unsafe { libc::poll(&mut fd, 1, -1) };
}

#[cfg(not(unix))]
fn wait_until_writable() {
    std::thread::sleep(std::time::Duration::from_millis(10));
}

pub(crate) fn print(args: std::fmt::Arguments<'_>) {
    // The test harness captures `std`'s macros only.
    if cfg!(test) {
        std::print!("{args}");
        return;
    }
    // Held so another thread cannot write in the middle of this text.
    let _held = io::stdout().lock();
    if let Err(e) = Stdout.write_fmt(args) {
        panic!("failed printing to stdout: {e}");
    }
}

macro_rules! print {
    ($($arg:tt)*) => {
        $crate::out::print(format_args!($($arg)*))
    };
}

macro_rules! println {
    () => {
        $crate::out::print(format_args!("\n"))
    };
    ($($arg:tt)*) => {
        $crate::out::print(format_args!("{}\n", format_args!($($arg)*)))
    };
}
