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
    home: common::TempDir,
    bin: PathBuf,
}

impl Sandbox {
    fn new(base: &str) -> Self {
        Self::build(base, true)
    }

    /// No key saved, as before a first sign-in.
    fn signed_out(base: &str) -> Self {
        Self::build(base, false)
    }

    fn build(base: &str, signed_in: bool) -> Self {
        let home = unique_temp_dir("anyr-proc");
        let key = if signed_in {
            format!("    api_key: {KEY}\n")
        } else {
            String::new()
        };
        let bin = home.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(home.join(".anyrouter")).unwrap();
        std::fs::write(
            home.join(".anyrouter/config.yaml"),
            format!("active_profile: default\nprofiles:\n  default:\n{key}    base_url: {base}\n"),
        )
        .unwrap();
        let sandbox = Sandbox { home, bin };
        for agent in ["claude", "opencode"] {
            sandbox.script(agent, "exit 0");
        }
        // A sign-in opens the browser; never the developer's own.
        for opener in ["xdg-open", "open"] {
            sandbox.script(opener, "exit 0");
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

struct Pty {
    child: Child,
    master: std::fs::File,
    parser: Arc<Mutex<vt100::Parser>>,
    raw: Arc<Mutex<Vec<u8>>>,
}

impl Drop for Pty {
    fn drop(&mut self) {
        // A failed test must not leave anyr running.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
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

    /// Every byte the program wrote from `from` on.
    fn raw_since(&self, from: usize) -> Vec<u8> {
        self.raw.lock().unwrap()[from..].to_vec()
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

    /// Resize the terminal; the launcher gets SIGWINCH from the kernel.
    fn resize(&mut self, cols: u16, rows: u16) {
        self.parser.lock().unwrap().set_size(rows, cols);
        let ws = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: TIOCSWINSZ reads a winsize through a valid pointer.
        let rc = unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ as _, &ws) };
        assert_eq!(rc, 0, "TIOCSWINSZ failed");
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
        // A panic in the release build ends in this one.
        ("ABRT", libc::SIGABRT),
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

#[test]
fn a_hangup_the_parent_ignored_is_still_ignored() {
    // WHY: `trap '' HUP` before running anyr is how people keep a job alive
    // past a closed terminal; the restore handler replaced "ignore" and the
    // launcher died with exit 129.
    let sandbox = Sandbox::new(&gateway());
    let mut cmd = sandbox.launcher();
    // SAFETY: signal is async-signal-safe; this is what `trap '' HUP` leaves.
    unsafe {
        cmd.pre_exec(|| {
            libc::signal(libc::SIGHUP, libc::SIG_IGN);
            Ok(())
        });
    }
    let mut pty = Pty::spawn(cmd);
    pty.wait_for(&["claude", "$133.83"]);
    // SAFETY: signalling our own child.
    assert_eq!(unsafe { libc::kill(pty.pid(), libc::SIGHUP) }, 0);
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        pty.child.try_wait().unwrap().is_none(),
        "the launcher died on a HUP it was told to ignore"
    );
    assert!(
        pty.screen().contents().contains("$133.83"),
        "still on screen"
    );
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
            woke <= 30,
            "{woke} wake-ups in 3 s of idle; 50 ms polling makes 60"
        );
    }
    // A key still lands at once.
    let pressed = Instant::now();
    pty.send(b"a");
    // WHY: the footer is the last row drawn. The title alone can sit on the
    // screen beside the home footer, and "q quit" then matches the old frame.
    pty.wait_for(&["‹ Account", "esc back"]);
    assert!(
        pressed.elapsed() < Duration::from_secs(3),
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
    pty.wait_for(&["credits  timed out", "r retry"]);
    assert!(
        started.elapsed() < Duration::from_secs(18),
        "the reason took {:?}; three 8 s lookups in turn make 24 s",
        started.elapsed()
    );
    // The header keeps it after the notice goes.
    pty.send(b"x");
    let screen = pty.wait_for(&["credits  timed out"]);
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
    const SLOW: Duration = Duration::from_secs(4);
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
    let screen = pty.wait_for(&["default · me@example.com"]);
    let who_at = started.elapsed();
    assert!(
        who_at < Duration::from_millis(3500),
        "who you are took {who_at:?}, as long as the slow lookups"
    );
    assert!(
        !screen.contents().contains("$133.83"),
        "{}",
        screen.contents()
    );
    pty.wait_for(&["credits  $133.83", "laptop"]);
    assert!(
        started.elapsed() < Duration::from_secs(7),
        "credits and key took {:?}; side by side they take about 4 s, one after the other 8 s",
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
        sandbox.script(opener, "sleep 12");
    }
    let mut pty = Pty::spawn(sandbox.launcher());
    pty.wait_for(&["claude", "$133.83"]);
    pty.send(b"a");
    pty.wait_for(&["‹ Account"]);
    let pressed = Instant::now();
    pty.send(b"d");
    pty.wait_for(&["Opened the dashboard."]);
    assert!(
        pressed.elapsed() < Duration::from_secs(8),
        "the launcher waited {:?} for the opener, which takes 12 s",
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
        assert!(start.elapsed() < DEADLINE, "gio never ran");
        std::thread::sleep(Duration::from_millis(20));
    }
    let args = std::fs::read_to_string(&marker).unwrap();
    assert!(args.starts_with("open https://"), "{args}");
    pty.send(b"\x1b");
    pty.wait_for(&["q quit"]);
    pty.send(b"q");
    pty.exit();
}

/// The text of screen row `row` (0-based), trailing blanks cut.
fn row(screen: &vt100::Screen, row: u16) -> String {
    let (_, cols) = screen.size();
    screen
        .rows(0, cols)
        .nth(row as usize)
        .unwrap_or_default()
        .trim_end()
        .to_string()
}

#[test]
fn resizing_the_terminal_relays_out_the_launcher_at_the_new_size() {
    // WHY: a resize must repaint at once; a stale frame left the footer
    // mid-screen or cut at the old width until the next key.
    let sandbox = Sandbox::new(&gateway());
    let mut pty = Pty::spawn(sandbox.launcher());
    let big = pty.wait_for(&["claude", "$133.83", "q quit"]);
    assert!(
        row(&big, 39).contains("q quit"),
        "footer not on row 40:\n{}",
        big.contents()
    );
    for (cols, rows) in [(60, 20), (120, 30), (80, 12)] {
        pty.resize(cols, rows);
        let deadline = Instant::now();
        loop {
            let screen = pty.screen();
            if row(&screen, rows - 1).contains("q quit") && !row(&screen, rows).contains("quit") {
                assert_eq!(screen.size(), (rows, cols));
                assert!(screen.alternate_screen());
                break;
            }
            assert!(
                deadline.elapsed() < DEADLINE,
                "{cols}x{rows}: the footer never reached the last row:\n{}",
                screen.contents()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    pty.send(b"q");
    pty.exit();
}

#[test]
fn the_default_agent_row_opens_a_picker_and_the_choice_is_saved_and_shown() {
    // WHY: Enter on "default agent" used to cycle rows that re-sort around
    // the chosen agent, so some agents and "last used" could not be reached.
    let sandbox = Sandbox::new(&gateway());
    let mut pty = Pty::spawn(sandbox.launcher());
    pty.wait_for(&["claude", "$133.83"]);
    pty.send(b"s");
    let settings = pty.wait_for(&["‹ Settings", "default agent  last used"]);
    assert!(!settings.contents().contains("default_tool"));
    pty.send(b"\x1b[B");
    pty.wait_for(&["❯ default agent"]);
    pty.send(b"\r");
    let picker = pty.wait_for(&["last used", "claude", "opencode"]);
    // The first option is "last used"; one Down reaches an installed agent.
    pty.send(b"\x1b[B");
    let _ = picker;
    pty.send(b"\r");
    let started = Instant::now();
    let shown = loop {
        let screen = pty.screen();
        let text = screen.contents();
        let value = text
            .lines()
            .find_map(|l| {
                l.trim_start_matches(['❯', ' '])
                    .strip_prefix("default agent")
            })
            .map(|v| v.trim().to_string());
        match value {
            Some(v) if v != "last used" => break v,
            _ => assert!(
                started.elapsed() < DEADLINE,
                "the choice never showed:\n{text}"
            ),
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let saved = std::fs::read_to_string(sandbox.home.join(".anyrouter/config.yaml")).unwrap();
    assert!(
        saved.contains(&format!("default_tool: {shown}")),
        "Settings shows {shown}, the config says:\n{saved}"
    );
    pty.send(b"\x1b");
    pty.wait_for(&["q quit"]);
    pty.send(b"q");
    pty.exit();
}

#[test]
fn a_plain_sign_in_pins_no_default_agent() {
    // WHY: `l` in the launcher wrote default_tool and last_tool as claude
    // for a user who had picked nothing, and Home then listed claude first
    // for good.
    const DEVICE_KEY: &str = "sk-ar-v1-processlogin0123456789";
    let base = serve_routes(vec![
        (
            "/api/v1/auth/cli/device/start",
            200,
            r#"{"device_code":"dev-1","user_code":"ABCD-EFGH","verification_uri":"https://anyrouter.dev/cli/device","interval":1,"expires_in":600}"#.into(),
        ),
        (
            "/api/v1/auth/cli/device/token",
            200,
            format!(r#"{{"key":"{DEVICE_KEY}"}}"#),
        ),
        ("/api/v1/me", 200, ME.into()),
        ("/api/v1/key", 200, r#"{"data":{"name":"laptop"}}"#.into()),
        ("/api/v1/credits", 200, r#"{"balance":133.83}"#.into()),
    ]);
    let sandbox = Sandbox::signed_out(&base);
    let mut pty = Pty::spawn(sandbox.launcher());
    pty.wait_for(&["not signed in"]);
    pty.send(b"l");
    pty.wait_for(&["me@example.com", "$133.83"]);
    let saved = std::fs::read_to_string(sandbox.home.join(".anyrouter/config.yaml")).unwrap();
    assert!(
        saved.contains(DEVICE_KEY),
        "the sign-in saved no key:\n{saved}"
    );
    for pinned in ["default_tool", "last_tool"] {
        assert!(
            !saved.contains(pinned),
            "a plain sign-in wrote {pinned}:\n{saved}"
        );
    }
    pty.send(b"q");
    pty.exit();
}

#[test]
fn a_panic_with_the_screen_up_prints_its_message_where_the_shell_shows_it() {
    // WHY: the release build aborts on a panic. The hook printed its message
    // inside the alternate screen, which the abort then left behind: the user
    // saw nothing, or a terminal still in raw mode.
    let sandbox = Sandbox::new(&gateway());
    let mut cmd = sandbox.launcher();
    cmd.env("ANYR_TEST_PANIC_ON_KEY", "1");
    let mut pty = Pty::spawn(cmd);
    let on = pty.wait_for(&["claude", "$133.83"]);
    assert!(on.alternate_screen());
    pty.send(b"\x10");
    pty.exit();
    let off = pty.screen();
    assert!(!off.alternate_screen(), "still on the alternate screen");
    assert!(!off.hide_cursor(), "the cursor is still hidden");
    let text = off.contents();
    assert!(
        text.contains("anyr crashed at") && text.contains("test panic: launcher key"),
        "the crash message is not on the shell's screen:\n{text}"
    );
    let cooked = pty.termios();
    assert_ne!(cooked.c_lflag & libc::ECHO, 0, "echo is still off");
    // WHY: the hook and the unwind both left the alternate screen, and the
    // second leave moved the cursor back over the crash message.
    assert_eq!(
        count(&pty.raw_since(0), LEAVE_SCREEN),
        1,
        "the alternate screen was left more than once"
    );
}

const LEAVE_SCREEN: &[u8] = b"\x1b[?1049l";
const ENTER_SCREEN: &[u8] = b"\x1b[?1049h";

fn count(haystack: &[u8], needle: &[u8]) -> usize {
    haystack
        .windows(needle.len())
        .filter(|w| *w == needle)
        .count()
}

#[test]
fn a_held_key_does_not_hide_the_answer_the_gateway_just_gave() {
    // WHY: reports from the lookups were read only on a pass with no key, so
    // with a key repeating every 30 ms the credits never showed.
    let base = common::serve_routes_slow(vec![(
        "/api/v1/me",
        200,
        ME.into(),
        Duration::from_millis(1200),
    )]);
    let sandbox = Sandbox::new(&base);
    let mut pty = Pty::spawn(sandbox.launcher());
    pty.wait_for(&["claude"]);
    let held = Instant::now();
    loop {
        if pty.screen().contents().contains("$133.83") {
            break;
        }
        assert!(
            held.elapsed() < Duration::from_secs(5),
            "no credits after {:?} of a held key:\n{}",
            held.elapsed(),
            pty.screen().contents()
        );
        for key in [&b"\x1b[B"[..], b"\x1b[A"] {
            pty.send(key);
            std::thread::sleep(Duration::from_millis(15));
        }
    }
    pty.send(b"q");
    pty.exit();
}

#[cfg(target_os = "linux")]
#[test]
fn a_launcher_waiting_on_the_gateway_sleeps_until_it_answers() {
    // WHY: while a lookup ran the loop woke every 50 ms to ask for a report
    // that was not there, and showed it up to 50 ms after it arrived.
    let base = common::serve_routes_slow(vec![(
        "/api/v1/me",
        200,
        ME.into(),
        Duration::from_millis(2500),
    )]);
    let sandbox = Sandbox::new(&base);
    let mut pty = Pty::spawn(sandbox.launcher());
    pty.wait_for(&["claude"]);
    std::thread::sleep(Duration::from_millis(300));
    let before = wakeups(pty.pid());
    std::thread::sleep(Duration::from_millis(1500));
    let woke = wakeups(pty.pid()) - before;
    assert!(
        woke <= 12,
        "{woke} wake-ups in 1.5 s of waiting; polling every 50 ms makes 30"
    );
    // The answer still shows without a key.
    pty.wait_for(&["$133.83"]);
    pty.send(b"q");
    pty.exit();
}

#[test]
fn the_screen_name_the_launcher_started_on_is_not_handed_to_the_agent() {
    // WHY: the agent inherited ANYR_TUI_SCREEN, so every `anyr` it ran
    // opened on that screen.
    let sandbox = Sandbox::new(&gateway());
    let marker = sandbox.home.join("screen");
    sandbox.script(
        "claude",
        &format!("echo \"[$ANYR_TUI_SCREEN]\" > {}", marker.display()),
    );
    let mut cmd = sandbox.launcher();
    cmd.env("ANYR_TUI_SCREEN", "home");
    let mut pty = Pty::spawn(cmd);
    pty.wait_for(&["claude", "$133.83"]);
    pty.send(b"\r");
    pty.exit();
    assert_eq!(std::fs::read_to_string(&marker).unwrap().trim(), "[]");
}

#[test]
fn opening_the_model_picker_keeps_the_screen_and_leaves_the_mouse_alone() {
    // WHY: the picker left the alternate screen and entered it again, so the
    // shell flashed, and it turned on mouse tracking, which stopped the
    // terminal from selecting text.
    let sandbox = Sandbox::new(&gateway());
    let mut pty = Pty::spawn(sandbox.launcher());
    pty.wait_for(&["claude", "$133.83"]);
    let before = pty.raw_len();
    pty.send(b"m");
    let picker = pty.wait_for(&["type to search"]);
    assert!(picker.alternate_screen());
    let drawn = pty.raw_since(before);
    assert_eq!(count(&drawn, LEAVE_SCREEN), 0, "the picker left the screen");
    assert_eq!(
        count(&drawn, ENTER_SCREEN),
        0,
        "the picker entered the screen again"
    );
    for mode in ["1000", "1002", "1003", "1006"] {
        let on = format!("\x1b[?{mode}h");
        assert_eq!(
            count(&drawn, on.as_bytes()),
            0,
            "mouse mode {mode} turned on"
        );
    }
    pty.send(b"\x1b");
    let back = pty.wait_for(&["q quit"]);
    assert!(back.alternate_screen());
    assert!(
        !back.contents().contains("type to search"),
        "the picker is still on the screen:\n{}",
        back.contents()
    );
    assert!(back.contents().contains("claude"), "{}", back.contents());
    pty.send(b"q");
    pty.exit();
}

#[test]
fn the_model_picker_draws_ascii_when_asked_to() {
    // WHY: ANYR_ASCII and LANG=C gave the picker ❯ ⌕ ─ █ anyway.
    for (key, value) in [("ANYR_ASCII", "1"), ("LANG", "C")] {
        let sandbox = Sandbox::new(&gateway());
        let mut cmd = sandbox.launcher();
        cmd.env(key, value);
        let mut pty = Pty::spawn(cmd);
        pty.wait_for(&["claude", "$133.83"]);
        let before = pty.raw_len();
        pty.send(b"m");
        pty.wait_for(&["type to search"]);
        pty.send(b"\x1b");
        pty.wait_for(&["q quit"]);
        let drawn = pty.raw_since(before);
        assert!(
            drawn.is_ascii(),
            "{key}={value}: non-ASCII bytes in the picker: {}",
            String::from_utf8_lossy(&drawn)
        );
        pty.send(b"q");
        pty.exit();
    }
}

#[test]
fn on_a_dumb_terminal_the_model_picker_is_a_numbered_list_with_no_cursor_moves() {
    // WHY: TERM=dumb opened a full-screen picker with cursor movement.
    let sandbox = Sandbox::new(&gateway());
    let mut cmd = sandbox.launcher();
    cmd.env("TERM", "dumb");
    let mut pty = Pty::spawn(cmd);
    pty.wait_for(&["claude"]);
    let before = pty.raw_len();
    pty.send(b"m1\r");
    pty.wait_for(&["1. anyrouter/auto", "Pick 1-"]);
    pty.send(b"q\r");
    pty.wait_for(&["claude"]);
    std::thread::sleep(Duration::from_millis(200));
    let drawn = pty.raw_since(before);
    assert_eq!(
        count(&drawn, b"\x1b["),
        0,
        "escape sequences on a dumb terminal"
    );
    assert_eq!(count(&drawn, ENTER_SCREEN), 0);
    assert!(drawn.is_ascii(), "{}", String::from_utf8_lossy(&drawn));
    pty.send(b"q\r");
    pty.exit();
}
