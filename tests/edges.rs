//! Edges between a pipe and the two builds: non-blocking stdin, a full or
//! closed stderr, and a large `models --json` on a non-blocking stdout.
#![cfg(target_os = "linux")]

mod common;

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn home() -> common::TempDir {
    common::unique_temp_dir("anyr-edges")
}

fn anyr(home: &std::path::Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_anyr"));
    cmd.env("HOME", home)
        .env("ANYROUTER_HOME", home.join(".anyrouter"))
        .env("ANYR_NO_UPDATE", "1")
        .env("ANYR_TELEMETRY", "0")
        .env("NO_COLOR", "1")
        .env_remove("ANYROUTER_API_KEY");
    cmd
}

/// Read end is non-blocking, which the child inherits.
fn nonblocking_pipe() -> (OwnedFd, OwnedFd) {
    let mut fds = [0; 2];
    // CLOEXEC so the child does not keep the write end and wait forever for EOF.
    assert_eq!(unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) }, 0);
    let flags = unsafe { libc::fcntl(fds[0], libc::F_GETFL) };
    assert!(flags >= 0);
    assert_eq!(
        unsafe { libc::fcntl(fds[0], libc::F_SETFL, flags | libc::O_NONBLOCK) },
        0
    );
    let read = unsafe { OwnedFd::from_raw_fd(fds[0]) };
    let write = unsafe { OwnedFd::from_raw_fd(fds[1]) };
    (read, write)
}

/// WHY: a prompt or `--data -` on a non-blocking pipe must wait for the bytes.
#[test]
fn a_nonblocking_stdin_is_waited_for() {
    let dir = home();
    let (base, rx) = common::serve(vec![(200, r#"{"ok":true}"#.into())]);

    let (read, write) = nonblocking_pipe();
    let mut write = File::from(write);
    let child = anyr(&dir)
        .args(["api", "POST", "/x", "--data", "-", "--base-url", &base])
        .env("ANYROUTER_API_KEY", common::KEY)
        .stdin(Stdio::from(read))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(400));
    write.write_all(br#"{"a":1}"#).unwrap();
    drop(write);
    let out = child.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{err}");
    assert!(
        !err.contains("temporarily unavailable") && !err.contains("WouldBlock"),
        "{err}"
    );
    let seen = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(seen.body.contains("\"a\""), "{}", seen.body);

    let (read, write) = nonblocking_pipe();
    let mut write = File::from(write);
    let started = Instant::now();
    let child = anyr(&dir)
        .args(["login", "--key", "-", "--base-url", "http://127.0.0.1:1"])
        .stdin(Stdio::from(read))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(400));
    write.write_all(b"not-a-key\n").unwrap();
    drop(write);
    let out = child.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        started.elapsed() >= Duration::from_millis(300),
        "read failed before the byte arrived: {err}"
    );
    assert!(
        !err.contains("could not read") && !err.contains("Could not read input"),
        "{err}"
    );
    assert!(
        err.contains("not an AnyRouter API key") || err.contains("could not connect"),
        "{err}"
    );
}

/// WHY: a closed or full stderr must not turn a usage error into a panic.
#[test]
fn a_closed_or_full_stderr_keeps_the_exit_code() {
    let dir = home();
    let full = std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .unwrap();
    let out = anyr(&dir)
        .arg("nosuch")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(full)
        .spawn()
        .unwrap()
        .wait_with_output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "full stderr");

    let mut cmd = anyr(&dir);
    cmd.arg("nosuch")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: runs in the child after fork, and only closes stderr.
    unsafe {
        cmd.pre_exec(|| {
            libc::close(libc::STDERR_FILENO);
            Ok(())
        });
    }
    let status = cmd.spawn().unwrap().wait().unwrap();
    assert_eq!(status.code(), Some(2), "closed stderr");
}

/// WHY: a large `models --json` into a non-blocking pipe must arrive whole.
#[test]
fn a_large_models_json_survives_a_nonblocking_pipe() {
    use std::os::unix::net::UnixStream;
    let dir = home();
    // `name` is one of the fields the catalog keeps; a made-up field is dropped.
    let note = "n".repeat(200_000);
    let body = format!(r#"{{"data":[{{"id":"m","name":"{note}"}}]}}"#);
    let (base, _rx) = common::serve(vec![(200, body.clone())]);
    let (mut read, write) = UnixStream::pair().unwrap();
    write.set_nonblocking(true).unwrap();
    let child = anyr(&dir)
        .args(["models", "--json", "--base-url", &base])
        .env("ANYROUTER_API_KEY", common::KEY)
        .stdin(Stdio::null())
        .stdout(Stdio::from(OwnedFd::from(write)))
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let mut got = Vec::new();
    read.read_to_end(&mut got).unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&got);
    assert!(
        text.contains(&note),
        "got {} bytes: {}",
        got.len(),
        text.chars().take(300).collect::<String>()
    );
}
