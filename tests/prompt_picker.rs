//! `anyr prompt` with no words, inside a pseudo-terminal: the picker opens, the
//! keys work, the terminal comes back, and only the chosen text reaches stdout.
//! The library comes from a local stub, never from production.
#![cfg(all(unix, feature = "native"))]

mod common;

use std::io::{Read, Write};
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{serve_routes, unique_temp_dir, KEY};

const DEADLINE: Duration = Duration::from_secs(20);
const LIBRARY: &str = r#"{"total":3,"page":1,"limit":100,"data":[
{"id":"plain","title":"Plain one","category":"skills","body":"Plain body text","uses_week":1,"upvotes":0,"created_at":"2026-01-01"},
{"id":"hard","title":"Do the hard thing","category":"system-prompt","body":"Fix root causes.\n\tNo workarounds\u001b[31m.","uses_week":9,"upvotes":1,"created_at":"2026-01-02"},
{"id":"mid","title":"Middle one","category":"loop","body":"Middle body text","uses_week":4,"upvotes":2,"created_at":"2026-01-03"}]}"#;

fn stub() -> String {
    serve_routes(vec![(
        "/api/v1/community-prompts?page=1&limit=100",
        200,
        LIBRARY.into(),
    )])
}

struct Pty {
    child: Child,
    writer: std::fs::File,
    parser: Arc<Mutex<vt100::Parser>>,
    raw: Arc<Mutex<Vec<u8>>>,
}

impl Drop for Pty {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Pty {
    fn spawn(mut cmd: Command, cols: u16, rows: u16) -> Pty {
        let (mut master, mut slave): (libc::c_int, libc::c_int) = (-1, -1);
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

    fn text(&self) -> String {
        self.parser.lock().unwrap().screen().contents()
    }

    fn wait_for(&mut self, needles: &[&str]) -> String {
        let start = Instant::now();
        loop {
            let text = self.text();
            if needles.iter().all(|n| text.contains(n)) {
                return text;
            }
            if start.elapsed() > DEADLINE {
                let _ = self.child.kill();
                panic!("timed out waiting for {needles:?}; screen:\n{text}");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn send(&mut self, bytes: &[u8]) {
        self.writer.write_all(bytes).unwrap();
        self.writer.flush().unwrap();
    }

    /// The exit code, once the child is gone and the terminal output has settled.
    fn exit(&mut self) -> i32 {
        let start = Instant::now();
        let code = loop {
            if let Ok(Some(status)) = self.child.try_wait() {
                break status.code().unwrap_or(-1);
            }
            assert!(
                start.elapsed() < DEADLINE,
                "anyr did not exit; screen:\n{}",
                self.text()
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        std::thread::sleep(Duration::from_millis(150));
        code
    }

    fn raw(&self) -> Vec<u8> {
        self.raw.lock().unwrap().clone()
    }
}

struct Home(common::TempDir);

impl Home {
    fn new() -> Home {
        Home(unique_temp_dir("anyr-prompt-pty"))
    }

    /// `sh -c <script>` with the stub as the base URL. The telemetry opt-out
    /// keeps the use beacon out of the way.
    fn sh(&self, base: &str, script: &str) -> Command {
        let bin = env!("CARGO_BIN_EXE_anyr");
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg(script)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &*self.0)
            .env("ANYROUTER_HOME", self.0.join(".anyrouter"))
            .env("ANYROUTER_API_KEY", KEY)
            .env("ANYROUTER_BASE_URL", base)
            .env("ANYR_BIN", bin)
            .env("ANYR_NO_UPDATE", "1")
            .env("ANYR_NO_TELEMETRY", "1")
            .env("LANG", "C.UTF-8")
            .env("TERM", "xterm-256color");
        cmd
    }
}

const PROMPT_TEXT: &str = "Fix root causes.\n\tNo workarounds.";

#[test]
fn enter_prints_the_chosen_prompt_on_the_terminal_and_the_screen_is_given_back() {
    let (home, base) = (Home::new(), stub());
    let mut pty = Pty::spawn(home.sh(&base, "exec \"$ANYR_BIN\" prompt"), 100, 24);
    let screen = pty.wait_for(&["Trending", "Do the hard thing", "3 of 3"]);
    // The most used prompt leads, and the preview shows its text without the code.
    assert!(screen.contains("› Do the hard thing"), "{screen}");
    assert!(screen.contains("9 uses this week"), "{screen}");
    pty.send(b"plain");
    pty.wait_for(&["1 of 3", "Plain body text"]);
    pty.send(&[0x7f; 5]);
    pty.wait_for(&["3 of 3"]);
    pty.send(b"hard");
    pty.wait_for(&["1 of 3", "No workarounds"]);
    pty.send(b"\r");
    assert_eq!(pty.exit(), 0);
    let text = pty.text();
    assert!(text.contains(PROMPT_TEXT.lines().next().unwrap()), "{text}");
    assert!(!text.contains("Trending"), "{text}");
    let raw = String::from_utf8_lossy(&pty.raw()).into_owned();
    assert!(raw.contains("\u{1b}[?1049l"), "left the alternate screen");
    assert!(raw.contains("\u{1b}[?25h"), "cursor shown again");
}

#[test]
fn in_a_pipe_the_screen_is_on_the_terminal_and_only_the_text_goes_down_the_pipe() {
    // WHY: `anyr prompt | anyr chat` has a person at the terminal and a pipe on stdout.
    let (home, base) = (Home::new(), stub());
    let out = home.0.join("picked.txt");
    let script = format!("\"$ANYR_BIN\" prompt | cat > '{}'", out.display());
    let mut pty = Pty::spawn(home.sh(&base, &script), 100, 24);
    pty.wait_for(&["Trending", "Do the hard thing"]);
    pty.send(b"hard\r");
    assert_eq!(pty.exit(), 0);
    let picked = std::fs::read_to_string(&out).unwrap();
    assert_eq!(
        picked,
        format!("{PROMPT_TEXT}\n"),
        "nothing of the screen in the pipe"
    );
    assert!(!pty.text().contains("Trending"), "{}", pty.text());
}

#[test]
fn esc_and_ctrl_c_pick_nothing_and_leave_the_pipe_empty() {
    let (home, base) = (Home::new(), stub());
    for quit in [&b"\x1b"[..], &b"\x03"[..]] {
        let out = home.0.join("none.txt");
        let script = format!(
            "\"$ANYR_BIN\" prompt | cat > '{}'; echo \"exit=$?\"",
            out.display()
        );
        let mut pty = Pty::spawn(home.sh(&base, &script), 100, 24);
        pty.wait_for(&["Trending"]);
        pty.send(quit);
        pty.wait_for(&["exit=0"]);
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "");
        let raw = String::from_utf8_lossy(&pty.raw()).into_owned();
        assert!(raw.contains("\u{1b}[?1049l"), "left the alternate screen");
    }
}

#[test]
fn tab_changes_the_sort_and_a_narrow_window_still_works() {
    let (home, base) = (Home::new(), stub());
    let mut pty = Pty::spawn(
        home.sh(&base, "\"$ANYR_BIN\" prompt 2>&1 >/dev/null"),
        50,
        16,
    );
    let first = pty.wait_for(&["Trending"]);
    assert!(first.contains("› Do the hard thing"), "{first}");
    pty.send(b"\t\t");
    // Top: by votes, so "Middle one" (2) leads.
    let screen = pty.wait_for(&["› Middle one"]);
    assert!(!screen.contains("› Do the hard thing"), "{screen}");
    pty.send(b"\x1b");
    pty.exit();
}

#[test]
fn no_input_keeps_the_picker_closed_and_prints_the_help() {
    let (home, base) = (Home::new(), stub());
    let script = "ANYR_NO_INPUT=1 \"$ANYR_BIN\" prompt";
    let mut pty = Pty::spawn(home.sh(&base, script), 100, 24);
    let text = pty.wait_for(&["Exit codes:"]);
    assert!(!text.contains("Trending"), "{text}");
    assert_eq!(pty.exit(), 0);
}

#[test]
fn a_dumb_terminal_gets_the_numbered_list() {
    let (home, base) = (Home::new(), stub());
    let mut pty = Pty::spawn(home.sh(&base, "TERM=dumb \"$ANYR_BIN\" prompt"), 100, 24);
    let text = pty.wait_for(&["Pick 1-3", "Do the hard thing"]);
    assert!(!text.contains('›'), "plain text only: {text}");
    pty.send(b"1\r");
    pty.wait_for(&["No workarounds."]);
    assert_eq!(pty.exit(), 0);
}
