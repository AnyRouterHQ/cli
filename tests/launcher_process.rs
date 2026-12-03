//! The launcher as a process: how it leaves the terminal on a signal, how
//! often it wakes while idle, and what a key that opens a browser costs.
//! Each case drives the real binary in a pseudo-terminal.
#![cfg(all(unix, feature = "native"))]

mod common;

use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{serve_routes, unique_temp_dir, KEY};

const ME: &str = r#"{"id":"user_1","email":"me@example.com","username":"duyet","balance":133.83}"#;
const DEADLINE: Duration = Duration::from_secs(20);

fn gateway() -> String {
    serve_routes(vec![
        ("/api/v1/me", 200, ME.into()),
        ("/api/v1/key", 200, r#"{"data":{"name":"laptop"}}"#.into()),
        ("/api/v1/credits", 200, r#"{"balance":133.83}"#.into()),
    ])
}

/// A throwaway HOME signed in against `base`, with fake agents and openers on PATH.
struct Sandbox {
    home: PathBuf,
    bin: PathBuf,
}

impl Sandbox {
    fn new(base: &str) -> Self {
        let home = unique_temp_dir("anyr-proc");
        let bin = home.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(home.join(".anyrouter")).unwrap();
        std::fs::write(
            home.join(".anyrouter/config.yaml"),
            format!("active_profile: default\nprofiles:\n  default:\n    api_key: {KEY}\n    base_url: {base}\n"),
        )
        .unwrap();
        let sandbox = Sandbox { home, bin };
        for agent in ["claude", "opencode"] {
            sandbox.script(agent, "exit 0");
        }
        sandbox
    }

    /// An executable `name` on PATH that runs `body` under sh.
    fn script(&self, name: &str, body: &str) {
        let path = self.bin.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn launcher(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_anyr"));
        cmd.env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", self.bin.display()))
            .env("HOME", &self.home)
            .env("ANYROUTER_HOME", self.home.join(".anyrouter"))
            .env("ANYR_NO_UPDATE", "1")
            .env("CI", "1")
            .env("LANG", "C.UTF-8")
            .env("TERM", "xterm-256color");
        cmd
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

struct Pty {
    child: Child,
    master: std::fs::File,
    parser: Arc<Mutex<vt100::Parser>>,
    raw: Arc<Mutex<Vec<u8>>>,
}

impl Pty {
    fn spawn(mut cmd: Command) -> Pty {
        let (mut master, mut slave): (libc::c_int, libc::c_int) = (-1, -1);
        let mut ws = libc::winsize {
            ws_row: 40,
            ws_col: 100,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: out-pointers are valid locals; name and termios may be null.
        let rc = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut::<libc::termios>(),
                std::ptr::addr_of_mut!(ws),
            )
        };
        assert_eq!(rc, 0, "openpty failed");
        // SAFETY: openpty returned two fresh descriptors we now own.
        let (master, slave) =
            unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
        cmd.stdin(Stdio::from(slave.try_clone().unwrap()))
            .stdout(Stdio::from(slave.try_clone().unwrap()))
            .stderr(Stdio::from(slave.try_clone().unwrap()));
        // SAFETY: setsid and ioctl are async-signal-safe.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = cmd.spawn().expect("spawn in pty");
        drop(slave);
        let reader = std::fs::File::from(master);
        let master = reader.try_clone().unwrap();
        let parser = Arc::new(Mutex::new(vt100::Parser::new(40, 100, 0)));
        let raw = Arc::new(Mutex::new(Vec::new()));
        let (p, r) = (Arc::clone(&parser), Arc::clone(&raw));
        std::thread::spawn(move || {
            let mut reader = reader;
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                p.lock().unwrap().process(&buf[..n]);
                r.lock().unwrap().extend_from_slice(&buf[..n]);
            }
        });
        Pty {
            child,
            master,
            parser,
            raw,
        }
    }

    fn screen(&self) -> vt100::Screen {
        self.parser.lock().unwrap().screen().clone()
    }

    fn raw_len(&self) -> usize {
        self.raw.lock().unwrap().len()
    }

    fn wait_for(&mut self, needles: &[&str]) -> vt100::Screen {
        let start = Instant::now();
        loop {
            let screen = self.screen();
            let text = screen.contents();
            if needles.iter().all(|n| text.contains(n)) {
                return screen;
            }
            if start.elapsed() > DEADLINE {
                let _ = self.child.kill();
                panic!("timed out waiting for {needles:?}; screen:\n{text}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn send(&mut self, bytes: &[u8]) {
        self.master.write_all(bytes).unwrap();
        self.master.flush().unwrap();
    }

    fn pid(&self) -> libc::pid_t {
        self.child.id() as libc::pid_t
    }

    fn exit(&mut self) -> ExitStatus {
        let start = Instant::now();
        loop {
            if let Ok(Some(status)) = self.child.try_wait() {
                // Let the reader thread take the last bytes.
                std::thread::sleep(Duration::from_millis(100));
                return status;
            }
            if start.elapsed() > DEADLINE {
                let _ = self.child.kill();
                panic!("anyr did not exit; screen:\n{}", self.screen().contents());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The terminal's own settings, read through the master side.
    fn termios(&self) -> libc::termios {
        // SAFETY: a zeroed termios is a valid out-parameter for tcgetattr.
        let mut t: libc::termios = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::tcgetattr(self.master.as_raw_fd(), &mut t) };
        assert_eq!(rc, 0, "tcgetattr failed");
        t
    }
}

#[test]
fn a_fatal_signal_gives_the_terminal_back_and_ends_the_process_by_that_signal() {
    // WHY: kill -TERM left the alternate screen on, the cursor hidden and
    // echo off, so the shell needed `reset`.
    for (name, sig) in [
        ("TERM", libc::SIGTERM),
        ("HUP", libc::SIGHUP),
        ("INT", libc::SIGINT),
        ("QUIT", libc::SIGQUIT),
    ] {
        let sandbox = Sandbox::new(&gateway());
        let mut pty = Pty::spawn(sandbox.launcher());
        let on = pty.wait_for(&["claude", "$133.83"]);
        assert!(
            on.alternate_screen(),
            "SIG{name}: the launcher is fullscreen"
        );
        assert!(on.hide_cursor());
        let raw_mode = pty.termios();
        assert_eq!(raw_mode.c_lflag & libc::ICANON, 0, "SIG{name}: raw before");
        // SAFETY: signalling our own child.
        assert_eq!(unsafe { libc::kill(pty.pid(), sig) }, 0);
        let status = pty.exit();
        let off = pty.screen();
        assert!(
            !off.alternate_screen(),
            "SIG{name}: still on the alternate screen"
        );
        assert!(!off.hide_cursor(), "SIG{name}: the cursor is still hidden");
        let cooked = pty.termios();
        for (flag, what) in [(libc::ICANON, "line mode"), (libc::ECHO, "echo")] {
            assert_ne!(cooked.c_lflag & flag, 0, "SIG{name}: {what} is still off");
        }
        assert_eq!(status.signal(), Some(sig), "SIG{name}: {status:?}");
    }
}

/// Voluntary context switches of every thread of `pid`: one per wake-up from a sleep or a poll.
#[cfg(target_os = "linux")]
fn wakeups(pid: libc::pid_t) -> u64 {
    std::fs::read_dir(format!("/proc/{pid}/task"))
        .unwrap()
        .flatten()
        .filter_map(|t| std::fs::read_to_string(t.path().join("status")).ok())
        .flat_map(|s| {
            s.lines()
                .filter_map(|l| l.strip_prefix("voluntary_ctxt_switches:"))
                .filter_map(|n| n.trim().parse::<u64>().ok())
                .collect::<Vec<_>>()
        })
        .sum()
}

#[test]
fn an_idle_launcher_neither_paints_nor_wakes_twenty_times_a_second() {
    // WHY: the loop polled every 50 ms forever, and a once-a-second clock
    // tick repainted a screen nobody was reading.
    let sandbox = Sandbox::new(&gateway());
    let mut pty = Pty::spawn(sandbox.launcher());
    pty.wait_for(&["claude", "$133.83"]);
    // Let the lookups finish and the screen settle.
    std::thread::sleep(Duration::from_millis(2500));
    let written = pty.raw_len();
    #[cfg(target_os = "linux")]
    let woke = wakeups(pty.pid());
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(
        pty.raw_len(),
        written,
        "an idle launcher wrote to the terminal"
    );
    #[cfg(target_os = "linux")]
    {
        let woke = wakeups(pty.pid()) - woke;
        assert!(
            woke <= 9,
            "{woke} wake-ups in 3 s of idle; 50 ms polling makes 60"
        );
    }
    // A key still lands at once.
    let pressed = Instant::now();
    pty.send(b"a");
    pty.wait_for(&["‹ Account"]);
    assert!(
        pressed.elapsed() < Duration::from_millis(500),
        "a key took {:?} to show",
        pressed.elapsed()
    );
    pty.send(b"\x1b");
    pty.wait_for(&["q quit"]);
    pty.send(b"q");
    pty.exit();
}

#[test]
fn a_gateway_that_never_answers_says_why_within_one_deadline_and_in_the_header() {
    // WHY: /me, /credits and /key each waited 8 s in turn, so "loading…" sat
    // there for 24 s, and the header then said "unavailable" with no reason.
    let sandbox = Sandbox::new(&common::hung_gateway());
    let started = Instant::now();
    let mut pty = Pty::spawn(sandbox.launcher());
    let screen = pty.wait_for(&["credits unavailable: timed out", "r retry"]);
    assert!(
        started.elapsed() < Duration::from_secs(12),
        "the reason took {:?}",
        started.elapsed()
    );
    // The header keeps it after the notice goes.
    pty.send(b"x");
    let screen = pty.wait_for(&["credits unavailable: timed out"]);
    assert!(
        screen.contents().contains("r retry"),
        "{}",
        screen.contents()
    );
    drop(screen);
    pty.send(b"q");
    pty.exit();
}

#[test]
fn the_account_shows_the_moment_me_answers_and_the_rest_load_side_by_side() {
    // WHY: nothing showed until /me, /credits and /key had all answered, one
    // after the other.
    const SLOW: Duration = Duration::from_millis(1500);
    let base = common::serve_routes_slow(vec![
        (
            "/api/v1/me",
            200,
            r#"{"id":"user_1","email":"me@example.com","username":"duyet"}"#.into(),
            Duration::ZERO,
        ),
        ("/api/v1/credits", 200, r#"{"balance":133.83}"#.into(), SLOW),
        (
            "/api/v1/key",
            200,
            r#"{"data":{"name":"laptop"}}"#.into(),
            SLOW,
        ),
    ]);
    let sandbox = Sandbox::new(&base);
    let started = Instant::now();
    let mut pty = Pty::spawn(sandbox.launcher());
    let screen = pty.wait_for(&["duyet · me@example.com"]);
    let who_at = started.elapsed();
    assert!(
        who_at < Duration::from_millis(1200),
        "who you are took {who_at:?}, as long as the slow lookups"
    );
    assert!(
        !screen.contents().contains("$133.83"),
        "{}",
        screen.contents()
    );
    pty.wait_for(&["$133.83 credits", "laptop"]);
    assert!(
        started.elapsed() < Duration::from_millis(2800),
        "credits and key took {:?}; side by side they take about 1.5 s",
        started.elapsed()
    );
    pty.send(b"q");
    pty.exit();
}

#[test]
fn opening_the_dashboard_does_not_wait_for_the_opener() {
    // WHY: a slow xdg-open froze the launcher for as long as it ran.
    let sandbox = Sandbox::new(&gateway());
    for opener in ["xdg-open", "open"] {
        sandbox.script(opener, "sleep 5");
    }
    let mut pty = Pty::spawn(sandbox.launcher());
    pty.wait_for(&["claude", "$133.83"]);
    pty.send(b"a");
    pty.wait_for(&["‹ Account"]);
    let pressed = Instant::now();
    pty.send(b"d");
    pty.wait_for(&["Opened the dashboard."]);
    assert!(
        pressed.elapsed() < Duration::from_millis(2500),
        "the launcher waited {:?} for the opener",
        pressed.elapsed()
    );
    pty.send(b"\x1b");
    pty.wait_for(&["q quit"]);
    pty.send(b"q");
    pty.exit();
}

#[cfg(target_os = "linux")]
#[test]
fn a_failed_opener_hands_over_to_the_next_one() {
    // WHY: starting the opener without waiting must keep the fallback chain.
    let sandbox = Sandbox::new(&gateway());
    let marker = sandbox.home.join("gio-ran");
    sandbox.script("xdg-open", "exit 1");
    sandbox.script("gio", &format!("echo \"$@\" > {}", marker.display()));
    let mut pty = Pty::spawn(sandbox.launcher());
    pty.wait_for(&["claude", "$133.83"]);
    pty.send(b"a");
    pty.wait_for(&["‹ Account"]);
    pty.send(b"d");
    let start = Instant::now();
    while !marker.exists() {
        assert!(start.elapsed() < Duration::from_secs(5), "gio never ran");
        std::thread::sleep(Duration::from_millis(20));
    }
    let args = std::fs::read_to_string(&marker).unwrap();
    assert!(args.starts_with("open https://"), "{args}");
    pty.send(b"\x1b");
    pty.wait_for(&["q quit"]);
    pty.send(b"q");
    pty.exit();
}
