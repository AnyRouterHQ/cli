//! What anyr prints to stdout. `std`'s `print!` panics when a write fails, and
//! the release build aborts on a panic. The crate's own `print!` and `println!`
//! below take its place, and code that wants a writer uses [`Stdout`].

use std::io::{self, Read, Write};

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
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                wait_fd(libc::STDOUT_FILENO, libc::POLLOUT)
            }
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

/// Block until `fd` is ready. A poll error only means the caller tries again.
fn wait_fd(fd: libc::c_int, events: libc::c_short) {
    #[cfg(unix)]
    {
        let mut one = libc::pollfd {
            fd,
            events,
            revents: 0,
        };
        // SAFETY: one valid pollfd we own.
        unsafe { libc::poll(&mut one, 1, -1) };
    }
    #[cfg(not(unix))]
    {
        let _ = (fd, events);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// Stdin that waits when a pipe was set non-blocking and nothing is there yet.
/// The lock is taken per read, so another prompt can use stdin in between.
pub struct WaitingStdin;

impl Read for WaitingStdin {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            // Drop the lock before waiting, or a later read on this thread deadlocks.
            let result = io::stdin().lock().read(buf);
            match result {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    wait_fd(libc::STDIN_FILENO, libc::POLLIN)
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                other => return other,
            }
        }
    }
}

/// A line reader over [`WaitingStdin`].
pub fn stdin_lines() -> impl io::BufRead {
    io::BufReader::new(WaitingStdin)
}

/// Stderr that waits on a full non-blocking pipe and drops the rest on any
/// other error. `eprintln!` must not panic: the release build would abort.
struct Stderr;

impl Write for Stderr {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            match io::stderr().write(buf) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    wait_fd(libc::STDERR_FILENO, libc::POLLOUT)
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                // Closed, full, or not a stream: keep the command's exit code.
                Err(_) => return Ok(buf.len()),
                Ok(0) => return Ok(buf.len()),
                Ok(n) => return Ok(n),
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        loop {
            match io::stderr().flush() {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    wait_fd(libc::STDERR_FILENO, libc::POLLOUT)
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return Ok(()),
                Ok(()) => return Ok(()),
            }
        }
    }
}

pub(crate) fn eprint(args: std::fmt::Arguments<'_>) {
    // The test harness captures `std`'s macros only.
    if cfg!(test) {
        std::eprint!("{args}");
        return;
    }
    let _held = io::stderr().lock();
    let mut err = Stderr;
    let _ = err.write_fmt(args);
}

/// For `main`, which is outside this crate's macros.
pub fn complain(args: std::fmt::Arguments<'_>) {
    eprint(args);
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

macro_rules! eprint {
    ($($arg:tt)*) => {
        $crate::out::eprint(format_args!($($arg)*))
    };
}

macro_rules! eprintln {
    () => {
        $crate::out::eprint(format_args!("\n"))
    };
    ($($arg:tt)*) => {
        $crate::out::eprint(format_args!("{}\n", format_args!($($arg)*)))
    };
}
