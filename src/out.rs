//! What anyr prints to stdout. `std`'s `print!` panics when a write fails, and
//! the release build aborts on a panic. The crate's own `print!` and `println!`
//! below take its place, and code that wants a writer uses [`Stdout`].

use std::io::{self, BufRead, Read, Write};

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
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => wait_for(1),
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

/// Block until stdin (0) can be read, or stdout (1) or stderr (2) written. An
/// error here only means the caller tries again.
#[cfg(unix)]
fn wait_for(fd: i32) {
    let mut one = libc::pollfd {
        fd,
        events: if fd == 0 { libc::POLLIN } else { libc::POLLOUT },
        revents: 0,
    };
    // SAFETY: one valid pollfd we own.
    unsafe { libc::poll(&mut one, 1, -1) };
}

#[cfg(not(unix))]
fn wait_for(_fd: i32) {
    std::thread::sleep(std::time::Duration::from_millis(10));
}

/// Write to a program we started. It may close its input early (`gh` that is
/// not signed in, a clipboard tool with no display), and with the default
/// SIGPIPE from `main` that write would end anyr without a word. Here it is an
/// error for the caller, who then reads what the program said.
pub(crate) fn feed(pipe: &mut std::process::ChildStdin, bytes: &[u8]) -> io::Result<()> {
    // SAFETY: only swaps the disposition of one signal, and puts it back.
    #[cfg(unix)]
    let before = unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN) };
    let done = pipe.write_all(bytes);
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGPIPE, before);
    }
    done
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
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => wait_for(0),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                other => return other,
            }
        }
    }
}

/// The process's stdin, held, for reading by lines. It keeps std's own buffer:
/// what is read ahead must still be there for the next reader.
pub struct StdinLines(io::StdinLock<'static>);

pub fn stdin_lines() -> StdinLines {
    StdinLines(io::stdin().lock())
}

impl Read for StdinLines {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.fill_buf()?.read(buf)?;
        self.consume(n);
        Ok(n)
    }
}

impl BufRead for StdinLines {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        loop {
            match self.0.fill_buf() {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => wait_for(0),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
                // Not asked again: a terminal would want a second Ctrl-D.
                Ok([]) => return Ok(&[]),
                Ok(_) => break,
            }
        }
        self.0.fill_buf()
    }

    fn consume(&mut self, n: usize) {
        self.0.consume(n);
    }
}

/// Stderr that waits on a full non-blocking pipe and drops the rest on any
/// other error. `eprintln!` must not panic: the release build would abort.
struct Stderr;

impl Write for Stderr {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        loop {
            match io::stderr().write(buf) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => wait_for(2),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Ok(n) if n > 0 => return Ok(n),
                // Closed or full: keep the command's exit code.
                _ => return Ok(buf.len()),
            }
        }
    }

    // Stderr has no buffer.
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    /// Without `feed` this kills the test process, as it killed `anyr report`.
    #[test]
    fn a_program_that_left_early_is_an_error_and_not_the_end_of_anyr() {
        let mut child = Command::new("true").stdin(Stdio::piped()).spawn().unwrap();
        let mut pipe = child.stdin.take().unwrap();
        assert!(child.wait().unwrap().success());
        // SAFETY: as `main` does; put back below.
        let before = unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
        let sent = feed(&mut pipe, b"report");
        let after = unsafe { libc::signal(libc::SIGPIPE, before) };
        assert_eq!(sent.unwrap_err().kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(after, libc::SIG_DFL, "the old behaviour is back afterwards");
    }
}
