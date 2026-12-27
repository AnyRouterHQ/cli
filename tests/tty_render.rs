//! Drive the real `anyr` binary inside a pseudo-terminal, feed what it writes
//! into a VT100 emulator, and assert on the rendered screen. Raw bytes can look
//! fine while the screen is broken: a bare `\n` in raw mode moves the cursor
//! down without returning it to column 0, so a menu turns into a staircase.
//!
//! Each case runs under every shell found on the host (bash, zsh, fish, sh).
//! A missing shell is skipped with a message on stderr; set
//! `ANYR_PTY_REQUIRE_SHELLS=1` (CI does) to make a missing shell fail instead.
#![cfg(all(unix, feature = "native"))]

mod common;

use std::io::{Read, Write};
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{serve_routes, unique_temp_dir, KEY};

const SHELLS: [&str; 4] = ["bash", "zsh", "fish", "sh"];
const WIDTHS: [u16; 3] = [40, 80, 200];
const ROWS: u16 = 50;
const DEADLINE: Duration = Duration::from_secs(20);

const STATUS_ACTIONS: [&str; 5] = [
    "Switch account",
    "Change default model",
    "Log out",
    "Open dashboard",
    "Quit",
];

const ME: &str = r#"{"id":"user_1","email":"me@example.com","name":"Duyet","username":"duyet","balance":133.83}"#;

/// A key whose scope list is far wider than any terminal, so the row must be
/// cut to the width instead of wrapping onto the next line.
fn key_info() -> String {
    let endpoints: Vec<String> = (0..40)
        .map(|i| format!("\"/api/v1/endpoint-number-{i}\""))
        .collect();
    format!(
        r#"{{"data":{{"name":"laptop","is_free_tier":false,"last_used_at":"2026-10-27T15:31:41Z","allowed_endpoints":[{}],"allowed_models":null}}}}"#,
        endpoints.join(",")
    )
}

fn server() -> String {
    serve_routes(vec![
        ("/api/v1/me", 200, ME.into()),
        ("/api/v1/key", 200, key_info()),
        ("/api/v1/credits", 200, r#"{"balance":133.83}"#.into()),
    ])
}

fn find_shell(name: &str) -> Option<PathBuf> {
    ["/bin", "/usr/bin", "/usr/local/bin", "/opt/homebrew/bin"]
        .iter()
        .map(|d| Path::new(d).join(name))
        .find(|p| p.is_file())
}

/// Shells present on this host. A missing one is reported, never dropped
/// silently, and fails the run when CI asks for every shell.
fn shells() -> Vec<(&'static str, PathBuf)> {
    let require = std::env::var("ANYR_PTY_REQUIRE_SHELLS").is_ok_and(|v| v == "1");
    let mut found = Vec::new();
    for name in SHELLS {
        match find_shell(name) {
            Some(path) => found.push((name, path)),
            None if require => panic!("{name} is not installed; ANYR_PTY_REQUIRE_SHELLS=1"),
            None => eprintln!("SKIP {name}: not installed on this host"),
        }
    }
    assert!(!found.is_empty(), "no shell found at all");
    found
}

/// A throwaway HOME with fake agents on PATH, so the launcher lists the same
/// agents on every machine and no rc file of the developer leaks in.
struct Sandbox {
    home: common::TempDir,
    bin: PathBuf,
}

impl Sandbox {
    /// Signed in against `base` through a saved profile, as after a login.
    fn new(base: &str) -> Self {
        let home = unique_temp_dir("anyr-tty");
        let bin = home.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let anyrouter = home.join(".anyrouter");
        std::fs::create_dir_all(&anyrouter).unwrap();
        std::fs::write(
            anyrouter.join("config.yaml"),
            format!("active_profile: default\nprofiles:\n  default:\n    api_key: {KEY}\n    base_url: {base}\n"),
        )
        .unwrap();
        for agent in ["claude", "codex"] {
            let p = bin.join(agent);
            std::fs::write(&p, "#!/bin/sh\nexit 0\n").unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        Sandbox { home, bin }
    }

    fn command(&self, shell: &Path, script: &str, env: &[(&str, &str)]) -> Command {
        let mut cmd = Command::new(shell);
        cmd.arg("-c").arg(script).env_clear();
        cmd.env("PATH", format!("{}:/usr/bin:/bin", self.bin.display()))
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", self.home.join(".config"))
            .env("XDG_DATA_HOME", self.home.join(".local/share"))
            .env("ANYROUTER_HOME", self.home.join(".anyrouter"))
            .env("ANYROUTER_API_KEY", KEY)
            .env("ANYR_NO_UPDATE", "1")
            .env("LANG", "C.UTF-8")
            .env("TERM", "xterm-256color");
        for (k, v) in env {
            cmd.env(k, v);
        }
        cmd
    }
}

impl Sandbox {
    /// A saved profile with the gateway but no key, as before a first login.
    fn signed_out(base: &str) -> Self {
        let sandbox = Sandbox::new(base);
        std::fs::write(
            sandbox.config(),
            format!("active_profile: default\nprofiles:\n  default:\n    base_url: {base}\n"),
        )
        .unwrap();
        sandbox
    }

    fn config(&self) -> PathBuf {
        self.home.join(".anyrouter/config.yaml")
    }

    /// The launcher with only the saved key: no ANYROUTER_API_KEY, and CI set
    /// so a login never opens a real browser.
    fn launcher(&self, shell: &Path) -> Command {
        let mut cmd = self.command(shell, &script(""), &[("CI", "1")]);
        cmd.env_remove("ANYROUTER_API_KEY");
        cmd
    }
}

/// `exec '<anyr>' <args>`: single quotes parse the same in all four shells.
/// `ANYR_TTY_BIN` points the cases at another build, such as a release.
fn script(args: &str) -> String {
    let bin = std::env::var("ANYR_TTY_BIN").unwrap_or_else(|_| env!("CARGO_BIN_EXE_anyr").into());
    format!("exec '{bin}' {args}")
}

struct Pty {
    child: Child,
    writer: std::fs::File,
    parser: Arc<Mutex<vt100::Parser>>,
    raw: Arc<Mutex<Vec<u8>>>,
}

impl Drop for Pty {
    fn drop(&mut self) {
        // A failed assert must not leave the child holding the terminal.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Pty {
    fn spawn(mut cmd: Command, cols: u16, rows: u16) -> Pty {
        let mut master: libc::c_int = -1;
        let mut slave: libc::c_int = -1;
        let mut ws = libc::winsize {
            ws_row: rows,
            ws_col: cols,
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
                // A raw pointer: Linux takes `*const`, macOS `*mut`.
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
        // SAFETY: setsid and ioctl are async-signal-safe; this makes the pty
        // the child's controlling terminal, as a real terminal emulator does.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::ioctl(0, libc::TIOCSCTTY as _, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = cmd.spawn().expect("spawn in pty");
        drop(slave);
        let reader = std::fs::File::from(master);
        let writer = reader.try_clone().unwrap();
        let parser = Arc::new(Mutex::new(vt100::Parser::new(rows, cols, 0)));
        let raw = Arc::new(Mutex::new(Vec::new()));
        let (p, r) = (Arc::clone(&parser), Arc::clone(&raw));
        std::thread::spawn(move || {
            let mut reader = reader;
            let mut buf = [0u8; 4096];
            // Linux answers EIO once the child side closes; that ends the read.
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
            writer,
            parser,
            raw,
        }
    }

    fn screen(&self) -> vt100::Screen {
        self.parser.lock().unwrap().screen().clone()
    }

    fn raw(&self) -> Vec<u8> {
        self.raw.lock().unwrap().clone()
    }

    /// Wait until every `needle` is on screen; panic with the screen if not.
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
                panic!(
                    "timed out waiting for {needles:?}; screen:\n{}",
                    dump(&screen)
                );
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn send(&mut self, bytes: &[u8]) {
        self.writer.write_all(bytes).unwrap();
        self.writer.flush().unwrap();
    }

    /// Shrink or grow the pty and the emulator together. The child is told
    /// with SIGWINCH. Without `set_size` the old rows would still hold the menu.
    fn resize(&mut self, cols: u16, rows: u16) {
        let ws = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let fd = std::os::fd::AsRawFd::as_raw_fd(&self.writer);
        let rc = unsafe { libc::ioctl(fd, libc::TIOCSWINSZ, &ws) };
        assert_eq!(rc, 0, "TIOCSWINSZ failed");
        let pid = self.child.id() as libc::pid_t;
        unsafe {
            libc::kill(pid, libc::SIGWINCH);
        }
        self.parser.lock().unwrap().set_size(rows, cols);
    }

    /// Wait until the child has exited and the pty reader has caught up.
    fn wait_dead(&mut self) -> vt100::Screen {
        let start = Instant::now();
        let mut last = 0usize;
        let mut stable = 0u8;
        loop {
            let gone = matches!(self.child.try_wait(), Ok(Some(_)));
            let n = self.raw().len();
            if gone && n == last {
                stable += 1;
                if stable > 3 {
                    return self.screen();
                }
            } else {
                stable = 0;
                last = n;
            }
            if start.elapsed() > DEADLINE {
                let _ = self.child.kill();
                let _ = self.child.wait();
                panic!("anyr did not exit; screen:\n{}", dump(&self.screen()));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn finish(mut self) {
        let start = Instant::now();
        loop {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            if start.elapsed() > DEADLINE {
                let _ = self.child.kill();
                let _ = self.child.wait();
                panic!("anyr did not exit; screen:\n{}", dump(&self.screen()));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// The screen as text, one numbered row per line, for failure messages and
/// the before/after captures.
fn dump(screen: &vt100::Screen) -> String {
    let (_, cols) = screen.size();
    let rows: Vec<String> = screen.rows(0, cols).collect();
    let last = rows.iter().rposition(|r| !r.trim().is_empty()).unwrap_or(0);
    rows[..=last]
        .iter()
        .map(|r| format!("|{}", r.trim_end()))
        .collect::<Vec<_>>()
        .join("\n")
}

fn indent(row: &str) -> usize {
    row.chars().take_while(|c| *c == ' ').count()
}

/// The checks every screen must pass, at every width.
fn assert_plain_top_left(screen: &vt100::Screen, what: &str) {
    let (rows, cols) = screen.size();
    let text: Vec<String> = screen.rows(0, cols).collect();
    let shown = dump(screen);
    for (i, row) in text.iter().enumerate() {
        if row.trim().is_empty() {
            continue;
        }
        // WHY: the owner rule is plain text from the top-left. A staircase or
        // a centered card both push content right. The logo's own shape is
        // not an indent.
        let logo = row.trim_start().starts_with(['▄', '▀', '█']);
        assert!(
            logo || indent(row) <= 4,
            "{what}: row {i} starts at column {} (centered or staircase):\n{shown}",
            indent(row)
        );
        // WHY: a wrapped row breaks label alignment and the picker's redraw.
        assert!(
            !screen.row_wrapped(i as u16),
            "{what}: row {i} wrapped past {cols} columns:\n{shown}"
        );
        for frame in ['╭', '╮', '╰', '╯', '│', '┌', '┐', '└', '┘'] {
            assert!(
                !row.contains(frame),
                "{what}: row {i} draws a frame ({frame}):\n{shown}"
            );
        }
    }
    let first = text.iter().position(|r| !r.trim().is_empty());
    assert!(first.is_some(), "{what}: blank screen");
    assert!(rows > 0);
}

/// `anyr auth status` on a TTY: summary rows, then the inline action picker.
fn status_in_pty(shell: &Path, cols: u16, env: &[(&str, &str)]) -> (vt100::Screen, Vec<u8>) {
    let sandbox = Sandbox::new(&server());
    let cmd = sandbox.command(shell, &script("auth status"), env);
    let mut pty = Pty::spawn(cmd, cols, ROWS);
    // The hint is the last line of the picker frame.
    let screen = pty.wait_for(&["Open dashboard", "Quit", "esc quit"]);
    pty.send(b"q");
    let raw = pty.raw();
    pty.finish();
    (screen, raw)
}

#[test]
fn status_menu_rows_start_at_one_column_in_every_shell_and_width() {
    for (name, shell) in shells() {
        for cols in WIDTHS {
            let (screen, _) = status_in_pty(&shell, cols, &[]);
            let what = format!("auth status, {name}, {cols} cols");
            assert_plain_top_left(&screen, &what);
            let text: Vec<String> = screen.rows(0, cols).collect();
            // WHY: the staircase bug. Every action must begin in the same
            // column; a bare LF in raw mode shifts each row right.
            let starts: Vec<usize> = STATUS_ACTIONS
                .iter()
                .map(|label| {
                    let row = text
                        .iter()
                        .find(|r| r.contains(label))
                        .unwrap_or_else(|| panic!("{what}: {label} missing:\n{}", dump(&screen)));
                    row[..row.find(label).unwrap()].chars().count()
                })
                .collect();
            assert!(
                starts.windows(2).all(|w| w[0] == w[1]),
                "{what}: menu rows start at columns {starts:?}:\n{}",
                dump(&screen)
            );
            // WHY: a value wider than the terminal is cut with an ellipsis on
            // its own row, not wrapped into the next label.
            let scopes = text
                .iter()
                .find(|r| r.starts_with("scopes"))
                .unwrap_or_else(|| panic!("{what}: scopes row missing:\n{}", dump(&screen)));
            assert!(
                scopes.contains('…'),
                "{what}: scopes not truncated:\n{}",
                dump(&screen)
            );
            // WHY: a paid key must never show a bare dash for its plan.
            let plan = text.iter().find(|r| r.starts_with("plan"));
            assert!(
                plan.is_some_and(|r| r.contains("paid")),
                "{what}: plan row should say paid:\n{}",
                dump(&screen)
            );
            if cols == 80 && name == "bash" {
                eprintln!("--- auth status, 80 cols ---\n{}", dump(&screen));
            }
        }
    }
}

/// Escape sequences that set colors or attributes (SGR, `ESC [ … m`).
fn has_sgr(bytes: &[u8]) -> bool {
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] == 0x1b && bytes[i + 1] == b'[' {
            let mut j = i + 2;
            while j < bytes.len() && (bytes[j].is_ascii_digit() || bytes[j] == b';') {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'm' {
                return true;
            }
        }
        i += 1;
    }
    false
}

/// Output from the first byte anyr itself wrote, so a shell's own startup
/// bytes cannot pass or fail the check.
fn from_first<'a>(raw: &'a [u8], marker: &str) -> &'a [u8] {
    let m = marker.as_bytes();
    let at = raw
        .windows(m.len())
        .position(|w| w == m)
        .unwrap_or_else(|| panic!("{marker:?} not in output: {}", String::from_utf8_lossy(raw)));
    &raw[at..]
}

#[test]
fn no_color_drops_every_color_code_in_every_shell() {
    for (name, shell) in shells() {
        let (screen, raw) = status_in_pty(&shell, 80, &[("NO_COLOR", "1")]);
        assert_plain_top_left(&screen, &format!("NO_COLOR, {name}"));
        let out = from_first(&raw, "account");
        assert!(
            !has_sgr(out),
            "{name}: NO_COLOR output still sets colors:\n{:?}",
            String::from_utf8_lossy(out)
        );
    }
}

#[test]
fn dumb_terminal_gets_plain_text_and_a_typed_prompt_in_every_shell() {
    for (name, shell) in shells() {
        let sandbox = Sandbox::new(&server());
        let cmd = sandbox.command(&shell, &script("auth status"), &[("TERM", "dumb")]);
        let mut pty = Pty::spawn(cmd, 80, ROWS);
        let screen = pty.wait_for(&["Quit", "q quit"]);
        assert_plain_top_left(&screen, &format!("TERM=dumb, {name}"));
        pty.send(b"q\n");
        let raw = pty.raw();
        pty.finish();
        // WHY: a dumb terminal cannot move the cursor or paint; any escape
        // byte shows up as garbage.
        let out = from_first(&raw, "account");
        assert!(
            !out.contains(&0x1b),
            "{name}: TERM=dumb output has escape codes:\n{:?}",
            String::from_utf8_lossy(out)
        );
    }
}

#[test]
fn piped_output_has_no_escape_codes_in_every_shell() {
    for (name, shell) in shells() {
        let sandbox = Sandbox::new(&server());
        for args in ["auth status", "menu"] {
            let out = sandbox
                .command(&shell, &script(args), &[])
                .stdin(Stdio::null())
                .stderr(Stdio::piped())
                .stdout(Stdio::piped())
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(!text.trim().is_empty(), "{name} {args}: no output");
            assert!(
                !out.stdout.contains(&0x1b) && !out.stderr.contains(&0x1b),
                "{name} {args}: piped output has escape codes:\n{text:?}"
            );
        }
    }
}

#[test]
fn launcher_renders_plain_from_the_top_left_in_every_shell_and_width() {
    for (name, shell) in shells() {
        for cols in WIDTHS {
            let sandbox = Sandbox::new(&server());
            let cmd = sandbox.command(&shell, &script(""), &[]);
            let mut pty = Pty::spawn(cmd, cols, ROWS);
            // Snapshot while the launcher is still up: leaving the alternate
            // screen restores the shell's screen. Credits fill in after the
            // first frame.
            let screen = pty.wait_for(&["claude", "q quit", "$133.83"]);
            let what = format!("launcher, {name}, {cols} cols");
            assert_plain_top_left(&screen, &what);
            let text: Vec<String> = screen.rows(0, cols).collect();
            // WHY: the logo starts on the first row: the block mark where it
            // fits, the one-line mark where it does not.
            let mark = if cols >= 60 {
                "     ▄▄▀█████▄"
            } else {
                "▲ anyr"
            };
            assert!(text[0].starts_with(mark), "{what}:\n{}", dump(&screen));
            for want in ["claude", "codex", "anyrouter/auto", "? keys"] {
                assert!(
                    screen.contents().contains(want),
                    "{what}: {want} missing:\n{}",
                    dump(&screen)
                );
            }
            if cols == 80 && name == "bash" {
                eprintln!("--- launcher, 80 cols ---\n{}", dump(&screen));
            }
            pty.send(b"q");
            pty.finish();
        }
    }
}

#[test]
fn the_launcher_walks_to_account_settings_and_agent_screens() {
    let sandbox = Sandbox::new(&server());
    let shell = PathBuf::from("/bin/sh");
    let cmd = sandbox.command(&shell, &script(""), &[]);
    let mut pty = Pty::spawn(cmd, 80, ROWS);
    pty.wait_for(&["claude", "$133.83"]);
    pty.send(b"a");
    let masked = format!("{}…{}", &KEY[..14], &KEY[KEY.len() - 4..]);
    pty.wait_for(&["‹ Account", "me@example.com", "$133.83", &masked]);
    pty.send(b"\x1b");
    pty.wait_for(&["q quit"]);
    pty.send(b"s");
    pty.wait_for(&["‹ Settings", "~/.anyrouter/config.yaml", "MCP gateway"]);
    pty.send(b"\x1b");
    pty.wait_for(&["q quit"]);
    pty.send(b"c");
    let screen = pty.wait_for(&["‹ claude · Claude Code", "1M ctx"]);
    let model = screen.contents();
    assert!(
        model
            .lines()
            .any(|l| l.contains("model") && l.contains("anyrouter/auto")),
        "{}",
        dump(&screen)
    );
    pty.send(b"\x1b");
    pty.wait_for(&["q quit"]);
    pty.send(b"q");
    let raw = pty.raw();
    pty.finish();
    // WHY: what a terminal shows can be shared or recorded.
    let raw = String::from_utf8_lossy(&raw);
    assert!(!raw.contains(KEY), "the full key reached the terminal");
}

#[test]
fn the_first_frame_does_not_wait_for_the_network() {
    let slow = common::serve_routes_after(
        vec![
            ("/api/v1/me", 200, ME.into()),
            ("/api/v1/credits", 200, r#"{"balance":133.83}"#.into()),
        ],
        Duration::from_millis(300),
    );
    let sandbox = Sandbox::new(&slow);
    let shell = PathBuf::from("/bin/sh");
    let mut pty = Pty::spawn(sandbox.command(&shell, &script(""), &[]), 80, ROWS);
    pty.wait_for(&["loading…", "claude"]);
    pty.wait_for(&["$133.83 credits"]);
    pty.send(b"q");
    pty.finish();
}

const MODELS: &str = r#"{"object":"list","data":[
 {"id":"z-ai/glm-4.7","owned_by":"zhipu ai","name":"GLM","category":"text","capabilities":["chat"],"created":100,"context_length":204800,"pricing":{"input_per_1m":0.14,"output_per_1m":0.28}}
]}"#;

#[test]
fn m_on_a_hung_gateway_opens_the_picker_at_once_names_the_gateway_and_esc_cancels() {
    let base = common::hung_gateway();
    let sandbox = Sandbox::new(&base);
    let shell = PathBuf::from("/bin/sh");
    let mut pty = Pty::spawn(sandbox.launcher(&shell), 100, ROWS);
    pty.wait_for(&["claude"]);
    let pressed = Instant::now();
    pty.send(b"m");
    pty.wait_for(&["Model for Claude Code", "Loading models"]);
    assert!(
        pressed.elapsed() < Duration::from_secs(5),
        "the picker waited {:?} for a gateway that never answers",
        pressed.elapsed()
    );
    let host = base.trim_start_matches("http://").trim_end_matches("/api");
    pty.wait_for(&[&format!("can't reach {host}")]);
    assert!(
        pressed.elapsed() < Duration::from_secs(10),
        "the can't-reach row took {:?}",
        pressed.elapsed()
    );
    let esc = Instant::now();
    pty.send(b"\x1b");
    let screen = pty.wait_for(&["↵ launch"]);
    assert!(
        esc.elapsed() < Duration::from_secs(3),
        "Esc took {:?} to leave the picker",
        esc.elapsed()
    );
    assert!(
        !screen.contents().contains("Model for"),
        "{}",
        dump(&screen)
    );
    pty.send(b"q");
    pty.finish();
}

#[test]
fn the_model_picker_is_titled_for_the_agent_stays_fullscreen_and_fills_in() {
    let slow = common::serve_routes_after(
        vec![
            ("/api/v1/me", 200, ME.into()),
            ("/api/v1/credits", 200, r#"{"balance":133.83}"#.into()),
            ("/api/v1/models?privacy=0&sort=usage", 200, MODELS.into()),
        ],
        Duration::from_millis(500),
    );
    let sandbox = Sandbox::new(&slow);
    let shell = PathBuf::from("/bin/sh");
    let mut pty = Pty::spawn(sandbox.launcher(&shell), 100, ROWS);
    pty.wait_for(&["claude"]);
    pty.send(b"m");
    let screen = pty.wait_for(&["Model for Claude Code", "anyrouter/auto"]);
    assert!(
        screen.alternate_screen(),
        "the picker left the alternate screen:\n{}",
        dump(&screen)
    );
    assert!(
        !screen.contents().contains("launcher.claude.model"),
        "the picker is titled with a config key:\n{}",
        dump(&screen)
    );
    pty.wait_for(&["z-ai/glm-4.7"]);
    pty.send(b"\x1b");
    pty.wait_for(&["↵ launch"]);
    pty.send(b"q");
    pty.finish();
}

/// SGR parameters that set a color: 30-38, 40-48, 90-97, 100-107.
fn has_color_sgr(bytes: &[u8]) -> bool {
    let text = String::from_utf8_lossy(bytes);
    text.split("\x1b[").skip(1).any(|seq| {
        let Some(end) = seq.find(|c: char| !(c.is_ascii_digit() || c == ';')) else {
            return false;
        };
        seq[end..].starts_with('m')
            && seq[..end]
                .split(';')
                .next()
                .and_then(|p| p.parse::<u32>().ok())
                .is_some_and(|p| matches!(p, 30..=38 | 40..=48 | 90..=97 | 100..=107))
    })
}

#[test]
fn no_color_launcher_sets_no_color_and_dumb_terminal_gets_a_typed_prompt() {
    let sandbox = Sandbox::new(&server());
    let shell = PathBuf::from("/bin/sh");
    let mut pty = Pty::spawn(
        sandbox.command(&shell, &script(""), &[("NO_COLOR", "1")]),
        80,
        ROWS,
    );
    pty.wait_for(&["claude", "q quit"]);
    pty.send(b"q");
    let raw = pty.raw();
    pty.finish();
    assert!(
        !has_color_sgr(from_first(&raw, "anyr")),
        "NO_COLOR launcher still sets colors"
    );

    let mut pty = Pty::spawn(
        sandbox.command(&shell, &script(""), &[("TERM", "dumb")]),
        80,
        ROWS,
    );
    let screen = pty.wait_for(&["number launch", "> "]);
    assert_plain_top_left(&screen, "TERM=dumb launcher");
    assert!(screen.contents().starts_with("^ anyr"), "{}", dump(&screen));
    pty.send(b"q\n");
    let raw = pty.raw();
    pty.finish();
    // WHY: a dumb terminal cannot move the cursor or paint.
    assert!(
        !from_first(&raw, "^ anyr").contains(&0x1b),
        "TERM=dumb launcher sent escapes"
    );
}

#[test]
fn settings_e_runs_the_editor_and_shows_the_saved_value_on_return() {
    use std::os::unix::fs::PermissionsExt;
    let sandbox = Sandbox::new(&server());
    let editor = sandbox.bin.join("model-editor");
    std::fs::write(
        &editor,
        "#!/bin/sh\necho '    default_model: z-ai/glm-4.7' >> \"$1\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&editor, std::fs::Permissions::from_mode(0o755)).unwrap();
    let shell = PathBuf::from("/bin/sh");
    let visual = editor.display().to_string();
    let mut pty = Pty::spawn(
        sandbox.command(&shell, &script(""), &[("VISUAL", visual.as_str())]),
        80,
        ROWS,
    );
    pty.wait_for(&["claude", "q quit"]);
    pty.send(b"s");
    pty.wait_for(&["‹ Settings", "anyrouter/auto"]);
    pty.send(b"e");
    pty.wait_for(&["‹ Settings", "z-ai/glm-4.7", "Saved"]);
    pty.send(b"\x1b");
    pty.wait_for(&["q quit"]);
    pty.send(b"q");
    pty.finish();
}

#[test]
fn a_launch_from_the_launcher_prints_its_command_on_exit() {
    // WHY: every HUD action that launches or changes a setting ends with
    // the command that does the same without the HUD, so a user learns it.
    let sandbox = Sandbox::new(&server());
    let shell = PathBuf::from("/bin/sh");
    let cmd = sandbox.command(&shell, &script(""), &[("ANYR_NO_CATALOG", "1")]);
    let mut pty = Pty::spawn(cmd, 80, ROWS);
    pty.wait_for(&["claude", "quit"]);
    // The first row launches claude; the fake claude exits at once.
    pty.send(b"\r");
    let screen = pty.wait_for(&["anyr claude"]);
    assert!(
        screen.contents().lines().any(|l| l.trim() == "anyr claude"),
        "{}",
        dump(&screen)
    );
    pty.finish();
}

#[test]
fn config_edit_runs_visual_over_editor_and_creates_a_missing_file() {
    use std::os::unix::fs::PermissionsExt;
    let sandbox = Sandbox::new(&server());
    let config = sandbox.home.join(".anyrouter/config.yaml");
    std::fs::remove_file(&config).unwrap();
    let editor = |name: &str| {
        let p = sandbox.bin.join(name);
        std::fs::write(&p, format!("#!/bin/sh\necho '# {name}' >> \"$1\"\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.display().to_string()
    };
    let (visual, plain) = (editor("visual-editor"), editor("plain-editor"));
    let shell = PathBuf::from("/bin/sh");
    let cmd = sandbox.command(
        &shell,
        &script("config edit"),
        &[("VISUAL", visual.as_str()), ("EDITOR", plain.as_str())],
    );
    let mut pty = Pty::spawn(cmd, 80, ROWS);
    pty.wait_for(&["Saved", "Active account"]);
    pty.finish();
    let body = std::fs::read_to_string(&config).unwrap();
    // WHY: VISUAL is the full-screen editor; EDITOR is the fallback.
    assert!(body.contains("# visual-editor"), "{body}");
    assert!(!body.contains("# plain-editor"), "{body}");
    let mode = std::fs::metadata(&config).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600, "a new config file must be private");
}

const DEVICE_KEY: &str = "sk-ar-v1-devicekey0123456789";
const PASTED_KEY: &str = "sk-ar-v1-pastedkey0123456789";

const TOKEN_PATH: &str = "/api/v1/auth/cli/device/token";

/// A gateway with the device login routes. The token poll stays pending, or
/// with `approve` answers the key on the second poll.
fn device_server(approve: bool) -> (String, common::Hits) {
    let pending = (400, r#"{"error":"authorization_pending"}"#.to_string());
    let mut token = vec![pending.clone()];
    token.push(if approve {
        (200, format!(r#"{{"key":"{DEVICE_KEY}"}}"#))
    } else {
        pending
    });
    common::serve_scripted(vec![
        (
            "/api/v1/auth/cli/device/start",
            vec![(
                200,
                r#"{"device_code":"dev-1","user_code":"ABCD-EFGH","verification_uri":"https://anyrouter.dev/cli/device","interval":1,"expires_in":600}"#.into(),
            )],
        ),
        (TOKEN_PATH, token),
        ("/api/v1/me", vec![(200, ME.into())]),
        ("/api/v1/credits", vec![(200, r#"{"balance":133.83}"#.into())]),
    ])
}

fn polls(hits: &common::Hits) -> usize {
    hits.lock().unwrap().get(TOKEN_PATH).copied().unwrap_or(0)
}

#[test]
fn enter_signed_out_signs_in_on_the_launcher_then_launches_the_agent() {
    let (base, _) = device_server(true);
    let sandbox = Sandbox::signed_out(&base);
    let shell = PathBuf::from("/bin/sh");
    let mut pty = Pty::spawn(sandbox.launcher(&shell), 80, ROWS);
    pty.wait_for(&["not signed in", "sign in and launch"]);
    pty.send(b"\r");
    pty.wait_for(&[
        "‹ Sign in",
        "ABCD-EFGH",
        "https://anyrouter.dev/cli/device?code=ABCD-EFGH",
    ]);
    // WHY: once approved, the launch the user asked for goes on by itself.
    let screen = pty.wait_for(&["anyr claude"]);
    assert!(
        screen.contents().lines().any(|l| l.trim() == "anyr claude"),
        "{}",
        dump(&screen)
    );
    let raw = pty.raw();
    pty.finish();
    let saved = std::fs::read_to_string(sandbox.config()).unwrap();
    assert!(saved.contains(DEVICE_KEY), "{saved}");
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(sandbox.config())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    assert!(
        !String::from_utf8_lossy(&raw).contains(DEVICE_KEY),
        "the new key reached the terminal"
    );
}

#[test]
fn esc_during_a_device_login_returns_home_and_stops_polling() {
    let (base, hits) = device_server(false);
    let sandbox = Sandbox::signed_out(&base);
    let shell = PathBuf::from("/bin/sh");
    let mut pty = Pty::spawn(sandbox.launcher(&shell), 80, ROWS);
    pty.wait_for(&["not signed in"]);
    pty.send(b"l");
    pty.wait_for(&["ABCD-EFGH", "esc cancel"]);
    pty.send(b"\x1b");
    pty.wait_for(&["press l to sign in", "q quit"]);
    let after_cancel = polls(&hits);
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(
        polls(&hits),
        after_cancel,
        "the gateway was polled after the login was cancelled"
    );
    pty.send(b"q");
    pty.finish();
    assert!(!std::fs::read_to_string(sandbox.config())
        .unwrap()
        .contains("api_key"));
}

#[test]
fn a_pasted_key_signs_in_without_showing_the_key() {
    let (base, _) = device_server(false);
    let sandbox = Sandbox::signed_out(&base);
    let shell = PathBuf::from("/bin/sh");
    let mut pty = Pty::spawn(sandbox.launcher(&shell), 80, ROWS);
    pty.wait_for(&["not signed in"]);
    pty.send(b"l");
    pty.wait_for(&["p paste a key"]);
    pty.send(b"p");
    pty.wait_for(&["key  _"]);
    pty.send(PASTED_KEY.as_bytes());
    pty.wait_for(&["key  ****"]);
    pty.send(b"\r");
    pty.wait_for(&["default · me@example.com", "$133.83 credits"]);
    pty.send(b"q");
    let raw = pty.raw();
    pty.finish();
    assert!(
        !String::from_utf8_lossy(&raw).contains(PASTED_KEY),
        "the pasted key was echoed"
    );
    assert!(std::fs::read_to_string(sandbox.config())
        .unwrap()
        .contains(PASTED_KEY));
}

#[test]
fn log_out_on_the_account_screen_clears_the_key_and_says_signed_out() {
    let sandbox = Sandbox::new(&server());
    let shell = PathBuf::from("/bin/sh");
    let mut pty = Pty::spawn(sandbox.launcher(&shell), 80, ROWS);
    pty.wait_for(&["$133.83"]);
    pty.send(b"a");
    pty.wait_for(&["x log out"]);
    pty.send(b"x");
    pty.wait_for(&["Log out of default?"]);
    pty.send(b"y");
    // WHY: the log out used to drop the user on Home with no word of it.
    let screen = pty.wait_for(&["‹ Account", "Logged out of \"default\".", "l sign in"]);
    assert!(dump(&screen).contains("not signed in"), "{}", dump(&screen));
    pty.send(b"\x1b");
    pty.wait_for(&["press l to sign in"]);
    pty.send(b"q");
    pty.finish();
    let saved = std::fs::read_to_string(sandbox.config()).unwrap();
    assert!(!saved.contains("api_key"), "{saved}");
}

#[test]
fn esc_on_home_and_esc_twice_from_a_screen_never_close_the_launcher() {
    // WHY: Esc, Esc from a sub-screen used to quit the whole launcher.
    let sandbox = Sandbox::new(&server());
    let shell = PathBuf::from("/bin/sh");
    let mut pty = Pty::spawn(sandbox.command(&shell, &script(""), &[]), 80, ROWS);
    pty.wait_for(&["claude", "$133.83"]);
    pty.send(b"s");
    pty.wait_for(&["‹ Settings"]);
    pty.send(b"\x1b");
    pty.wait_for(&["q quit"]);
    pty.send(b"\x1b");
    std::thread::sleep(Duration::from_millis(400));
    pty.send(b"a");
    pty.wait_for(&["‹ Account"]);
    pty.send(b"q");
    pty.send(b"q");
    pty.finish();
}

#[test]
fn quitting_the_editor_without_a_change_says_no_changes() {
    use std::os::unix::fs::PermissionsExt;
    let sandbox = Sandbox::new(&server());
    let editor = sandbox.bin.join("lazy-editor");
    std::fs::write(
        &editor,
        "#!/bin/sh
exit 0\n",
    )
    .unwrap();
    std::fs::set_permissions(&editor, std::fs::Permissions::from_mode(0o755)).unwrap();
    let shell = PathBuf::from("/bin/sh");
    let visual = editor.display().to_string();
    let mut pty = Pty::spawn(
        sandbox.command(&shell, &script(""), &[("VISUAL", visual.as_str())]),
        80,
        ROWS,
    );
    pty.wait_for(&["claude", "q quit"]);
    pty.send(b"s");
    pty.wait_for(&["‹ Settings"]);
    pty.send(b"e");
    let screen = pty.wait_for(&["‹ Settings", "No changes"]);
    assert!(!screen.contents().contains("Saved"), "{}", dump(&screen));
    pty.send(b"\x1b");
    pty.wait_for(&["q quit"]);
    pty.send(b"q");
    pty.finish();
}

#[test]
fn an_unreachable_gateway_says_which_one_and_why() {
    // WHY: "credits unavailable" alone looked the same for a bad key and a
    // gateway that was down. Port 9 refuses at once.
    let sandbox = Sandbox::new("http://127.0.0.1:9/api");
    let shell = PathBuf::from("/bin/sh");
    let mut pty = Pty::spawn(sandbox.launcher(&shell), 100, ROWS);
    let screen = pty.wait_for(&[
        "credits  offline",
        "r retry",
        "Could not reach 127.0.0.1:9. Check your connection.",
    ]);
    assert!(!screen.contents().contains('\u{1}'), "{}", dump(&screen));
    pty.send(b"q");
    pty.finish();
}

/// The launcher against a gateway whose `/v1/me` and `/v1/credits` follow a
/// script of replies; `/v1/key` always answers.
fn scripted(me: Vec<(u16, String)>, credits: Vec<(u16, String)>) -> (String, common::Hits) {
    common::serve_scripted(vec![
        ("/api/v1/me", me),
        ("/api/v1/key", vec![(200, key_info())]),
        ("/api/v1/credits", credits),
    ])
}

fn busy() -> (u16, String) {
    (
        503,
        r#"{"error":{"message":"upstream unavailable"}}"#.into(),
    )
}

fn hits_on(hits: &common::Hits, path: &str) -> usize {
    hits.lock().unwrap().get(path).copied().unwrap_or(0)
}

#[test]
fn a_503_then_200_loads_the_account_with_one_retry_and_no_notice() {
    let (base, hits) = scripted(
        vec![busy(), (200, ME.into())],
        vec![(200, r#"{"balance":133.83}"#.into())],
    );
    let sandbox = Sandbox::new(&base);
    let shell = PathBuf::from("/bin/sh");
    let mut pty = Pty::spawn(sandbox.launcher(&shell), 100, ROWS);
    let screen = pty.wait_for(&["credits  $133.83", "default · me@example.com"]);
    assert_eq!(hits_on(&hits, "/api/v1/me"), 2, "one retry");
    let text = screen.contents();
    assert!(
        !text.contains("busy") && !text.contains("unavailable"),
        "{}",
        dump(&screen)
    );
    pty.send(b"q");
    pty.finish();
}

#[test]
fn two_503s_tell_the_busy_message_once_with_no_tag_bytes() {
    let (base, hits) = scripted(vec![busy()], vec![busy()]);
    let sandbox = Sandbox::new(&base);
    let shell = PathBuf::from("/bin/sh");
    let mut pty = Pty::spawn(sandbox.launcher(&shell), 100, ROWS);
    let screen = pty.wait_for(&[
        "AnyRouter is busy right now (HTTP 503).",
        "credits  HTTP 503",
        "r retry",
    ]);
    assert_eq!(
        hits_on(&hits, "/api/v1/me"),
        2,
        "one retry, then the message"
    );
    assert!(
        !screen.contents().contains("Could not load your account"),
        "{}",
        dump(&screen)
    );
    // WHY: the same failure is told once. A key press clears the notice; the
    // second failed lookup must not bring it back.
    pty.send(b"r");
    let start = Instant::now();
    while hits_on(&hits, "/api/v1/me") < 4 && start.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(1500));
    let screen = pty.screen();
    assert!(
        !screen.contents().contains("is busy right now"),
        "told twice:\n{}",
        dump(&screen)
    );
    assert!(
        screen.contents().contains("credits  HTTP 503"),
        "{}",
        dump(&screen)
    );
    let raw = String::from_utf8_lossy(&pty.raw()).into_owned();
    assert!(!raw.contains('\u{1}'), "a tag byte reached the terminal");
    pty.send(b"q");
    pty.finish();
}

#[test]
fn a_failed_refresh_keeps_the_last_good_credits_and_marks_them_stale() {
    let (base, _) = scripted(vec![(200, ME.into()), busy()], vec![busy()]);
    let sandbox = Sandbox::new(&base);
    let shell = PathBuf::from("/bin/sh");
    let mut pty = Pty::spawn(sandbox.launcher(&shell), 100, ROWS);
    pty.wait_for(&["credits  $133.83"]);
    pty.send(b"r");
    let screen = pty.wait_for(&["credits  $133.83", "stale"]);
    assert!(
        !screen.contents().contains("credits  HTTP 503"),
        "{}",
        dump(&screen)
    );
    pty.send(b"q");
    pty.finish();
}

#[test]
fn accounts_are_named_by_email_and_key_name_and_never_show_the_full_key() {
    let (base, _) = scripted(
        vec![(200, ME.into())],
        vec![(200, r#"{"balance":133.83}"#.into())],
    );
    let sandbox = Sandbox::new(&base);
    let shell = PathBuf::from("/bin/sh");
    let mut pty = Pty::spawn(sandbox.launcher(&shell), 100, ROWS);
    pty.wait_for(&["credits  $133.83"]);
    pty.send(b"a");
    let screen = pty.wait_for(&["me@example.com · laptop · sk-ar-v1-testk…6789"]);
    assert!(!screen.contents().contains(KEY), "{}", dump(&screen));
    let raw = pty.raw();
    pty.send(b"\x1b");
    pty.wait_for(&["q quit"]);
    pty.send(b"q");
    pty.finish();
    assert!(
        !String::from_utf8_lossy(&raw).contains(KEY),
        "the full key reached the terminal"
    );
    let saved =
        std::fs::read_to_string(sandbox.home.join(".anyrouter/identity-cache.json")).unwrap();
    assert!(
        saved.contains("me@example.com") && !saved.contains(KEY),
        "{saved}"
    );

    // The gateway goes down: the header still says whose account it is.
    let config = std::fs::read_to_string(sandbox.config()).unwrap();
    std::fs::write(
        sandbox.config(),
        config.replace(&base, "http://127.0.0.1:9/api"),
    )
    .unwrap();
    let mut pty = Pty::spawn(sandbox.launcher(&shell), 100, ROWS);
    pty.wait_for(&["me@example.com", "credits  offline"]);
    pty.send(b"q");
    pty.finish();
}

#[test]
fn a_16_color_terminal_gets_16_color_escapes() {
    // WHY: the 256-color form of a named color (ESC[38;5;10m) is not read by
    // a 16-color terminal, which is what TERM=xterm without COLORTERM is.
    let sandbox = Sandbox::new(&server());
    let shell = PathBuf::from("/bin/sh");
    let mut pty = Pty::spawn(
        sandbox.command(&shell, &script(""), &[("TERM", "xterm")]),
        80,
        ROWS,
    );
    pty.wait_for(&["claude", "$133.83 credits"]);
    pty.send(b"q");
    let raw = pty.raw();
    pty.finish();
    let text = String::from_utf8_lossy(from_first(&raw, "anyr"));
    assert!(has_color_sgr(text.as_bytes()), "no color at all");
    assert!(!text.contains("38;5;"), "256-color escape sent: {text:?}");
}

#[test]
fn logging_out_another_account_prints_the_command_that_names_it() {
    // WHY: a bare `anyr logout` removes the active account's key, so the line
    // printed on exit must name the account that was logged out.
    let sandbox = Sandbox::new(&server());
    let config = sandbox.config();
    let saved = std::fs::read_to_string(&config).unwrap();
    std::fs::write(
        &config,
        format!("{saved}  work:\n    api_key: sk-ar-v1-workkey-abcdef0123453210\n"),
    )
    .unwrap();
    let shell = PathBuf::from("/bin/sh");
    let mut pty = Pty::spawn(sandbox.launcher(&shell), 80, ROWS);
    pty.wait_for(&["$133.83"]);
    pty.send(b"a");
    pty.wait_for(&["‹ Account", "work"]);
    pty.send(b"j");
    pty.send(b"x");
    pty.wait_for(&["Log out of work?"]);
    pty.send(b"y");
    pty.wait_for(&["‹ Account"]);
    pty.send(b"\x1b");
    pty.wait_for(&["q quit"]);
    pty.send(b"q");
    let screen = pty.wait_for(&["anyr logout --profile work"]);
    pty.finish();
    let saved = std::fs::read_to_string(&config).unwrap();
    assert!(
        saved.contains(KEY),
        "the active key stays:\n{saved}\n{}",
        dump(&screen)
    );
    assert!(!saved.contains("workkey"), "{saved}");
}

#[test]
fn no_input_on_a_terminal_prints_help_instead_of_opening_the_launcher() {
    // WHY: design A's rule for scripts that run under a pty (CI, agents): a
    // run that asked for no input must never wait on a key.
    let (_, shell) = shells().into_iter().next().unwrap();
    let sandbox = Sandbox::new(&server());
    let cmd = sandbox.command(&shell, &script("--no-input"), &[]);
    let mut pty = Pty::spawn(cmd, 100, ROWS);
    let screen = pty.wait_for(&["Everyday"]);
    assert!(!screen.contents().contains("q quit"), "{}", dump(&screen));
    pty.finish();
}

/// Ctrl-D on a non-empty secret line flushes the text and keeps reading, the
/// same as a canonical `read_line`. It must not be an immediate end of file.
#[test]
fn ctrl_d_on_a_secret_line_does_not_end_input() {
    let base = server();
    let sandbox = Sandbox::signed_out(&base);
    let shell = PathBuf::from("/bin/sh");
    let mut cmd = sandbox.command(&shell, &script("login"), &[("CI", "1")]);
    cmd.env_remove("ANYROUTER_API_KEY");
    let mut pty = Pty::spawn(cmd, 80, ROWS);
    pty.wait_for(&["Paste your AnyRouter API key"]);
    pty.send(b"glm");
    pty.send(b"\x04");
    std::thread::sleep(Duration::from_millis(500));
    let screen = pty.screen();
    assert!(
        !screen.contents().contains("Unexpected end of file"),
        "ctrl-d ended a non-empty secret:\n{}",
        dump(&screen)
    );
    pty.send(b"\r");
    pty.finish();
}

/// Ctrl-C at the hidden prompt ends the program as anywhere else, and leaves
/// a terminal that shows what is typed.
#[test]
fn ctrl_c_on_a_secret_line_ends_and_shows_typing_again() {
    let base = server();
    let sandbox = Sandbox::signed_out(&base);
    let shell = PathBuf::from("/bin/sh");
    let run = script("login").replacen("exec ", "", 1);
    // The shell stays: it reports the code and the state of the terminal.
    let run = format!("trap : INT; {run}; echo \"code=$?\"; stty -a; echo done.");
    let mut cmd = sandbox.command(&shell, &run, &[("CI", "1")]);
    cmd.env_remove("ANYROUTER_API_KEY");
    let mut pty = Pty::spawn(cmd, 80, ROWS);
    pty.wait_for(&["Paste your AnyRouter API key"]);
    // The label can be printed just before the terminal stops echoing.
    std::thread::sleep(Duration::from_millis(200));
    pty.send(b"sk-ar");
    pty.send(b"\x03");
    let screen = pty.wait_for(&["code=130", "done."]);
    let raw = String::from_utf8_lossy(&pty.raw()).into_owned();
    let flags: Vec<&str> = raw.split([' ', ';', '\r', '\n']).collect();
    assert!(
        flags.contains(&"echo") && !flags.contains(&"-echo"),
        "typing stays hidden:\n{}",
        dump(&screen)
    );
    pty.finish();
}

/// Ctrl-C at the hidden prompt dies where the cursor already is. A newline
/// first would leave the cursor on the next row.
#[test]
fn ctrl_c_on_a_secret_line_leaves_the_cursor_on_the_prompt() {
    let base = server();
    let sandbox = Sandbox::signed_out(&base);
    let shell = PathBuf::from("/bin/sh");
    let mut cmd = sandbox.command(&shell, &script("login"), &[("CI", "1")]);
    cmd.env_remove("ANYROUTER_API_KEY");
    let mut pty = Pty::spawn(cmd, 80, ROWS);
    pty.wait_for(&["Paste your AnyRouter API key"]);
    // The label is printed, then echo goes off. Read the cursor after that.
    std::thread::sleep(Duration::from_millis(300));
    let before = pty.screen().cursor_position();
    pty.send(b"\x03");
    let after = pty.wait_dead();
    assert_eq!(
        after.cursor_position(),
        before,
        "ctrl-c moved the cursor\nbefore {before:?}\nafter {:?}\n{}",
        after.cursor_position(),
        dump(&after)
    );
}

/// A websocket that is not an upgrade. The screen names the code and the
/// standard reason, `HTTP error: 404 Not Found`, not only the number.
#[test]
fn a_relay_http_refusal_names_the_status_and_the_reason() {
    let base = server();
    let sandbox = Sandbox::new(&base);
    let shell = PathBuf::from("/bin/sh");
    let cmd = sandbox.command(&shell, &script("relay start"), &[]);
    let mut pty = Pty::spawn(cmd, 80, ROWS);
    pty.wait_for(&["HTTP error: 404 Not Found"]);
    pty.send(b"q");
    pty.finish();
}

/// `p` on the live screen turns pool off even before the cloud has named the
/// device. The lookup is a GET, and the screen says the device is not paired.
#[test]
fn turning_pool_off_looks_up_an_unpaired_device() {
    let base = server();
    let sandbox = Sandbox::new(&base);
    let shell = PathBuf::from("/bin/sh");
    let cmd = sandbox.command(&shell, &script("relay start"), &[]);
    let mut pty = Pty::spawn(cmd, 80, ROWS);
    pty.wait_for(&["AnyRouter relay"]);
    pty.send(b"p");
    // The "not paired" line is an event. Newer reconnect lines push it off the
    // five-line list. The line under it stays: where to check the device.
    pty.wait_for(&["check this device at"]);
    let prefs = std::fs::read_to_string(sandbox.home.join(".anyrouter/relay/prefs.json"))
        .unwrap_or_default();
    assert!(
        prefs.contains("\"pool\":false"),
        "pool pref was not saved: {prefs}"
    );
    pty.send(b"q");
    pty.finish();
}

fn hits_of(hits: &common::Hits, path: &str) -> usize {
    hits.lock().unwrap().get(path).copied().unwrap_or(0)
}

/// Cancelling Switch account used to print the usage tag as `usageUsage:`.
#[test]
fn cancelling_switch_account_does_not_show_the_usage_marker() {
    let base = server();
    let sandbox = Sandbox::new(&base);
    let shell = PathBuf::from("/bin/sh");
    let mut pty = Pty::spawn(
        sandbox.command(&shell, &script("status"), &[("ANYR_TELEMETRY", "0")]),
        80,
        24,
    );
    pty.wait_for(&["Switch account"]);
    pty.send(b"\r");
    pty.wait_for(&["type to search"]);
    pty.send(b"\x1b");
    std::thread::sleep(Duration::from_millis(400));
    let raw = pty.raw();
    let text = String::from_utf8_lossy(&raw);
    assert!(
        !text.contains("usageUsage") && !raw.contains(&0),
        "usage marker leaked:\n{text}"
    );
    pty.send(b"q");
    pty.finish();
}

const BENCH: &str = r#"{"models":[{"model_id":"z-ai/glm-4.7","intelligence_index":42.0}]}"#;

/// The menu asks for the usage-sorted model list and the benchmarks together,
/// before a picker is opened. A 404 on the list must not skip the benchmarks.
#[test]
fn the_menu_asks_for_models_and_benchmarks() {
    let (base, hits) = common::serve_scripted(vec![
        ("/api/v1/me", vec![(200, ME.into())]),
        ("/api/v1/credits", vec![(200, r#"{"balance":1}"#.into())]),
        (
            "/api/v1/key",
            vec![(
                200,
                r#"{"data":{"name":"laptop","is_free_tier":true}}"#.into(),
            )],
        ),
        (
            "/api/v1/models?privacy=0&sort=usage",
            vec![(404, r#"{"error":{"message":"no"}}"#.into())],
        ),
        (
            "/api/v1/analytics/model-benchmarks",
            vec![(200, BENCH.into())],
        ),
    ]);
    let sandbox = Sandbox::new(&base);
    let shell = PathBuf::from("/bin/sh");
    let mut pty = Pty::spawn(
        sandbox.command(&shell, &script(""), &[("ANYR_TELEMETRY", "0")]),
        80,
        24,
    );
    pty.wait_for(&["claude"]);
    let models = "/api/v1/models?privacy=0&sort=usage";
    let scores = "/api/v1/analytics/model-benchmarks";
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && (hits_of(&hits, models) == 0 || hits_of(&hits, scores) == 0)
    {
        std::thread::sleep(Duration::from_millis(40));
    }
    assert!(hits_of(&hits, models) >= 1, "no model list request");
    assert!(hits_of(&hits, scores) >= 1, "no benchmarks request");
    pty.send(b"q");
    pty.finish();
}

#[test]
fn the_model_picker_asks_for_models_and_benchmarks() {
    let (base, hits) = common::serve_scripted(vec![
        (
            "/api/v1/models?privacy=0&sort=usage",
            vec![(404, r#"{"error":{"message":"no"}}"#.into())],
        ),
        (
            "/api/v1/analytics/model-benchmarks",
            vec![(200, BENCH.into())],
        ),
    ]);
    let sandbox = Sandbox::new(&base);
    let shell = PathBuf::from("/bin/sh");
    let mut pty = Pty::spawn(
        sandbox.command(&shell, &script("models --pick"), &[("ANYR_TELEMETRY", "0")]),
        80,
        24,
    );
    pty.wait_for(&["Which Claude model?"]);
    pty.send(b"\r");
    let models = "/api/v1/models?privacy=0&sort=usage";
    let scores = "/api/v1/analytics/model-benchmarks";
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && (hits_of(&hits, models) == 0 || hits_of(&hits, scores) == 0)
    {
        std::thread::sleep(Duration::from_millis(40));
    }
    assert!(
        hits_of(&hits, models) >= 1,
        "picker sent no model list request"
    );
    assert!(
        hits_of(&hits, scores) >= 1,
        "picker sent no benchmarks request"
    );
    // The question before it is a picker too: Esc must reach the second one.
    pty.wait_for(&["Default model"]);
    pty.send(b"\x1b");
    pty.finish();
}

fn no_full_screen(env: &[(&str, &str)], cols: u16, rows: u16) {
    let base = server();
    let sandbox = Sandbox::new(&base);
    let shell = PathBuf::from("/bin/sh");
    let mut pty = Pty::spawn(
        sandbox.command(&shell, &script("relay start"), env),
        cols,
        rows,
    );
    // The plain log says how to stop. The live screen never prints this line.
    let start = Instant::now();
    while !String::from_utf8_lossy(&pty.raw()).contains("Stop with Ctrl-C") {
        assert!(
            start.elapsed() < DEADLINE,
            "no plain log ({cols}x{rows} {env:?}):\n{}",
            dump(&pty.screen())
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let raw = pty.raw();
    assert!(
        !raw.windows(8).any(|w| w == b"\x1b[?1049h"),
        "relay took the alternate screen ({cols}x{rows} {env:?})"
    );
    // A plain log does not take q. Ctrl-C is the stop key either way.
    pty.send(b"\x03");
    pty.finish();
}

#[test]
fn a_dumb_or_tiny_terminal_relay_is_not_full_screen() {
    no_full_screen(&[("TERM", "dumb")], 80, 24);
    no_full_screen(&[("TERM", "xterm-256color")], 20, 6);
}

#[test]
fn the_status_menu_keeps_the_selection_on_a_short_window() {
    let base = server();
    let sandbox = Sandbox::new(&base);
    let shell = PathBuf::from("/bin/sh");
    let mut pty = Pty::spawn(
        sandbox.command(&shell, &script("status"), &[("ANYR_TELEMETRY", "0")]),
        20,
        6,
    );
    let screen = pty.wait_for(&["Switch account"]);
    let text = dump(&screen);
    assert!(
        text.contains('›'),
        "the selected row is off the 20x6 screen:\n{text}"
    );
    pty.send(b"q");
    pty.finish();
}

#[test]
fn the_status_menu_redraws_after_the_window_shrinks() {
    let base = server();
    let sandbox = Sandbox::new(&base);
    let shell = PathBuf::from("/bin/sh");
    let mut pty = Pty::spawn(
        sandbox.command(&shell, &script("status"), &[("ANYR_TELEMETRY", "0")]),
        80,
        24,
    );
    pty.wait_for(&["Switch account"]);
    pty.resize(20, 6);
    // The top of the old 24-row screen is the profile, not the menu. A build
    // that does not redraw fails this: the six new rows never say Switch account.
    let screen = pty.wait_for(&["Switch account"]);
    let text = dump(&screen);
    assert!(
        text.contains('›'),
        "the selected row left the screen after the shrink:\n{text}"
    );
    pty.send(b"q");
    pty.finish();
}
