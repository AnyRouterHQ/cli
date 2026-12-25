//! A launch driven by a script or agent never prompts, never installs, and
//! never starts a login; a person at a TTY is asked before anything installs.
#![cfg(unix)]

mod common;
use common::{serve, KEY};
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{FromRawFd, OwnedFd};
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

/// A base URL nothing listens on: any request fails at once.
const DEAD: &str = "http://127.0.0.1:9/api";

fn home(tag: &str) -> common::TempDir {
    let dir = common::unique_temp_dir(&format!("anyr-scripted-{tag}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("empty-path")).unwrap();
    dir
}

/// `anyr` with a fresh home and a PATH that has no agents and no `sh`, so a
/// wrongly started installer fails instead of touching the machine.
fn anyr(home: &std::path::Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_anyr"));
    cmd.env_clear()
        .env("ANYROUTER_HOME", home)
        .env("HOME", home)
        .env("PATH", home.join("empty-path"))
        .env("ANYR_NO_UPDATE", "1")
        // These count catalog requests; the gateway check is tested on its own.
        .env("ANYR_NO_PREFLIGHT", "1")
        .env("NO_COLOR", "1")
        .env("TERM", "dumb");
    cmd
}

fn wait(child: &mut Child, limit: Duration) -> Option<i32> {
    let start = Instant::now();
    while start.elapsed() < limit {
        if let Some(status) = child.try_wait().unwrap() {
            return status.code();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

/// A pseudo-terminal: the child gets the slave on stdin/stdout/stderr, the
/// test reads everything it prints from the master and can type into it.
struct Pty {
    master: File,
    output: Arc<Mutex<String>>,
    drained: mpsc::Receiver<()>,
}

fn spawn_on_pty(mut cmd: Command) -> (Child, Pty) {
    let (mut master, mut slave) = (0, 0);
    let rc = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(rc, 0, "openpty");
    // openpty does not set close-on-exec. Without it, a child spawned by a
    // parallel test inherits this pty and the master never sees EOF.
    for fd in [master, slave] {
        assert_ne!(
            unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) },
            -1
        );
    }
    let slave = unsafe { OwnedFd::from_raw_fd(slave) };
    let master = unsafe { File::from_raw_fd(master) };
    cmd.stdin(Stdio::from(slave.try_clone().unwrap()))
        .stdout(Stdio::from(slave.try_clone().unwrap()))
        .stderr(Stdio::from(slave));
    let child = cmd.spawn().expect("spawn anyr on a pty");
    let output = Arc::new(Mutex::new(String::new()));
    let (mut reader, sink) = (master.try_clone().unwrap(), output.clone());
    let (drained_tx, drained) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            sink.lock()
                .unwrap()
                .push_str(&String::from_utf8_lossy(&buf[..n]));
        }
        let _ = drained_tx.send(());
    });
    (
        child,
        Pty {
            master,
            output,
            drained,
        },
    )
}

impl Pty {
    fn text(&self) -> String {
        self.output.lock().unwrap().clone()
    }

    /// Everything the child wrote, once the reader has drained the pty. Call
    /// after the child exited: its last lines can still sit in the buffer.
    fn final_text(&self) -> String {
        if self.drained.recv_timeout(Duration::from_secs(10)).is_err() {
            panic!("pty never reached EOF: {:?}", self.text());
        }
        self.text()
    }

    fn wait_for(&self, needle: &str, limit: Duration) -> bool {
        let start = Instant::now();
        while start.elapsed() < limit {
            if self.text().contains(needle) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }
}

#[test]
fn json_mode_on_a_tty_fails_with_the_key_hint_instead_of_logging_in() {
    let home = home("json-login");
    let mut cmd = anyr(&home);
    cmd.env("ANYR_OUTPUT", "json")
        .args(["codex", "--base-url", DEAD]);
    let (mut child, pty) = spawn_on_pty(cmd);
    let code = wait(&mut child, Duration::from_secs(15));
    let out = pty.final_text();
    assert_eq!(code, Some(3), "exit 4 (auth), not a login flow:\n{out}");
    assert!(out.contains("ANYROUTER_API_KEY"), "names the fix:\n{out}");
    assert!(!out.contains("Paste your AnyRouter API key"), "{out}");
}

#[test]
fn a_person_is_asked_before_a_missing_agent_is_installed() {
    let home = home("tty-install");
    let mut cmd = anyr(&home);
    cmd.env("ANYROUTER_API_KEY", KEY)
        .env("ANYR_NO_CATALOG", "1")
        .args([
            "claude",
            "--no-mcp",
            "--model",
            "owner/m",
            "--base-url",
            DEAD,
        ]);
    let (mut child, mut pty) = spawn_on_pty(cmd);
    let asked = pty.wait_for("Install it now?", Duration::from_secs(15));
    let _ = pty.master.write_all(b"n\n");
    let code = wait(&mut child, Duration::from_secs(15));
    let out = pty.final_text();
    assert!(asked, "asks y/N first:\n{out}");
    assert!(
        !out.contains("Installing"),
        "declined, so nothing runs:\n{out}"
    );
    assert_eq!(code, Some(7), "exit 3 (not found):\n{out}");
}

#[test]
fn a_scripted_launch_never_installs_and_names_the_install_command() {
    let home = home("pipe-install");
    let out = anyr(&home)
        .env("ANYROUTER_API_KEY", KEY)
        .env("ANYR_NO_CATALOG", "1")
        .args([
            "claude",
            "--no-mcp",
            "--model",
            "owner/m",
            "--base-url",
            DEAD,
        ])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(7), "{stderr}");
    assert!(!stderr.contains("Installing"), "{stderr}");
    let error: Vec<&str> = stderr.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(error.len(), 1, "one line:\n{stderr}");
    assert!(
        error[0].contains("npm install -g") && error[0].contains("--install"),
        "{stderr}"
    );
}

/// An agent that exits 0 at once (`/bin/true` is `/usr/bin/true` on macOS).
fn ok_agent(home: &std::path::Path) -> String {
    use std::os::unix::fs::PermissionsExt;
    let path = home.join("ok-agent");
    std::fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.to_string_lossy().into_owned()
}

/// `anyr pi` without the MCP lookup, so the server sees only catalog requests.
fn pi(home: &std::path::Path, base: &str, extra: &[&str]) -> std::process::Output {
    anyr(home)
        .args(["pi", "--model", "owner/m", "--key", KEY, "--base-url", base])
        .arg("--no-mcp")
        .args(extra)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

#[test]
fn pi_fetches_the_model_catalog_once() {
    let models = r#"{"data":[{"id":"owner/m","context_length":131072}]}"#;
    let (base, seen) = serve(vec![(200, models.into()), (200, models.into())]);
    let home = home("pi-once");
    let out = pi(&home, &base, &["--command-path", &ok_agent(&home)]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let paths: Vec<String> = seen.try_iter().map(|s| s.path).collect();
    assert_eq!(paths, vec!["/api/v1/models?privacy=0&sort=usage"]);
}

#[test]
fn a_warm_launch_and_any_dry_run_make_no_catalog_request() {
    let models = r#"{"data":[{"id":"owner/m","context_length":131072}]}"#;
    let (base, seen) = serve(vec![(200, models.into()), (200, models.into())]);
    let home = home("warm");
    let cold_dry = pi(&home, &base, &["--dry-run"]);
    assert_eq!(cold_dry.status.code(), Some(0));
    assert_eq!(seen.try_iter().count(), 0, "a dry run reads only the cache");
    pi(&home, &base, &["--command-path", &ok_agent(&home)]);
    assert_eq!(
        seen.try_iter().count(),
        1,
        "the first real launch fills the cache"
    );
    let warm = pi(&home, &base, &["--command-path", &ok_agent(&home)]);
    let warm_dry = pi(&home, &base, &["--dry-run"]);
    assert_eq!(
        (warm.status.code(), warm_dry.status.code()),
        (Some(0), Some(0))
    );
    assert_eq!(
        seen.try_iter().count(),
        0,
        "warm launches never wait on /v1/models"
    );
    let dry = String::from_utf8_lossy(&warm_dry.stdout);
    assert!(
        dry.contains("131072"),
        "the cached context window still applies:\n{dry}"
    );
}
