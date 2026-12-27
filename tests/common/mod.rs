//! Shared scripted-HTTP-server helpers for integration tests.
#![allow(dead_code)]

mod pretend;
#[allow(unused_imports)]
pub use pretend::{install_agent, keep_spawn_env, path_with};

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;

pub const KEY: &str = "sk-ar-v1-testkey0123456789";

/// The Blood port ships beside the Rust build and installs only its own files,
/// so each build is served its own names. `compare/run.py` sets the variable.
pub fn is_blood() -> bool {
    std::env::var("ANYR_TEST_IMPL").is_ok_and(|v| v == "blood")
}

/// Release text (a listing, or one asset name) with the names of the build under test.
pub fn own_assets(text: &str) -> String {
    if is_blood() {
        ["linux", "darwin", "windows"]
            .iter()
            .fold(text.into(), |t: String, os| {
                t.replace(&format!("anyr-{os}-"), &format!("anyr-blood-{os}-"))
            })
    } else {
        text.into()
    }
}

/// The release file that lists the checksums of the build under test:
/// `langs-release.yml` adds the Blood binaries later, with a list of their own.
pub fn checksums_file() -> &'static str {
    if is_blood() {
        "anyr-langs-checksums.txt"
    } else {
        "checksums.txt"
    }
}

/// The ending of a file the updater keeps beside the program: `.anyr.pending`.
pub fn own_sibling(kind: &str) -> String {
    if is_blood() {
        // Blood starts only .exe files on Windows, and a new build is started once first.
        format!("blood-{kind}{}", if cfg!(windows) { ".exe" } else { "" })
    } else {
        kind.into()
    }
}

/// The file in the anyr home where the build under test keeps its update state.
pub fn update_state_file() -> &'static str {
    if is_blood() {
        "blood-update-state.json"
    } else {
        "update-state.json"
    }
}

/// Where a crash in the command dispatcher is reported from: a source file of
/// the build under test.
pub fn dispatcher_location() -> &'static str {
    if is_blood() {
        "commands.blood:"
    } else {
        "anyr-cli/src/commands.rs:"
    }
}

/// The `data` of a `--json` success envelope `{"ok":true,"data":…}` printed on stdout.
pub fn data(out: &str) -> serde_json::Value {
    let v: serde_json::Value = serde_json::from_str(out.trim())
        .unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {out}"));
    assert_eq!(v["ok"], true, "not a success envelope: {out}");
    v["data"].clone()
}

/// A `--json` failure envelope `{"ok":false,"error":{…}}` printed on stdout.
pub fn failure(out: &str) -> serde_json::Value {
    let v: serde_json::Value = serde_json::from_str(out.trim())
        .unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {out}"));
    assert_eq!(v["ok"], false, "not a failure envelope: {out}");
    v
}

/// One request as the server saw it.
#[derive(Debug)]
pub struct Seen {
    pub method: String,
    pub path: String,
    pub auth: String,
    pub body: String,
}

/// Serve `replies` in order, one per connection.
pub fn serve(replies: Vec<(u16, String)>) -> (String, mpsc::Receiver<Seen>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/api", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for (status, body) in replies {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let (mut auth, mut len) = (String::new(), 0usize);
            loop {
                let mut h = String::new();
                reader.read_line(&mut h).unwrap();
                if h.trim().is_empty() {
                    break;
                }
                let lower = h.to_ascii_lowercase();
                if let Some(v) = lower.strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
                if lower.starts_with("authorization:") {
                    auth = h["authorization:".len()..].trim().to_string();
                }
            }
            let mut req_body = vec![0u8; len];
            reader.read_exact(&mut req_body).unwrap();
            let mut parts = line.split_whitespace();
            let seen = Seen {
                method: parts.next().unwrap_or("").into(),
                path: parts.next().unwrap_or("").into(),
                auth,
                body: String::from_utf8_lossy(&req_body).into_owned(),
            };
            let resp = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nX-Request-Id: req_test_{status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            // Record the request before answering: once the client has its
            // reply, a test reading `seen` must find it there.
            let _ = tx.send(seen);
            stream.write_all(resp.as_bytes()).unwrap();
        }
    });
    (base, rx)
}

/// Run `anyr <args> --base-url <base>` with a throwaway home; returns
/// (exit code, stdout, stderr). stdin is `input` or /dev/null.
pub fn run(base: &str, args: &[&str], input: Option<&str>) -> (i32, String, String) {
    run_with_env(base, args, input, &[])
}

/// Like `run`, with extra environment variables (e.g. a management key).
pub fn run_with_env(
    base: &str,
    args: &[&str],
    input: Option<&str>,
    envs: &[(&str, &str)],
) -> (i32, String, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_anyr"));
    cmd.env("ANYR_NO_UPDATE", "1")
        .env("NO_COLOR", "1")
        .env("ANYROUTER_API_KEY", KEY)
        .env_remove("ANYROUTER_MANAGEMENT_KEY")
        .envs(envs.iter().copied())
        .env(
            "ANYROUTER_HOME",
            std::env::temp_dir().join("anyr-common-test-empty"),
        )
        .args(args)
        .args(["--base-url", base])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    let mut child = cmd.spawn().expect("spawn anyr");
    if let Some(i) = input {
        let _ = child.stdin.take().unwrap().write_all(i.as_bytes());
    }
    let out = child.wait_with_output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// A new, empty directory under the system temp dir. Tests run as parallel
/// threads of one process, and a clock-based name collides: macOS reads the
/// clock in microseconds, so two tests could share one ANYROUTER_HOME. The
/// counter keeps every call in this process apart.
pub fn unique_temp_dir(prefix: &str) -> TempDir {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "{prefix}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    TempDir(dir)
}

/// A temp directory that deletes itself when dropped, so a test run leaves
/// nothing behind in the system temp dir. Use it like a `&Path`.
#[derive(Debug)]
pub struct TempDir(PathBuf);

impl std::ops::Deref for TempDir {
    type Target = std::path::Path;
    fn deref(&self) -> &std::path::Path {
        &self.0
    }
}

impl AsRef<std::path::Path> for TempDir {
    fn as_ref(&self) -> &std::path::Path {
        &self.0
    }
}

impl AsRef<std::ffi::OsStr> for TempDir {
    fn as_ref(&self) -> &std::ffi::OsStr {
        self.0.as_os_str()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Serve each request by its path, for as many connections as arrive. A path
/// with no route gets a 404. Use it when the CLI sends requests in parallel,
/// so the reply order of `serve` cannot be relied on.
pub fn serve_routes(routes: Vec<(&'static str, u16, String)>) -> String {
    serve_routes_after(routes, std::time::Duration::ZERO)
}

/// `serve_routes`, holding every reply for `delay`, as a slow network does.
pub fn serve_routes_after(
    routes: Vec<(&'static str, u16, String)>,
    delay: std::time::Duration,
) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/api", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            let _ = reader.read_line(&mut line);
            let mut len = 0usize;
            loop {
                let mut h = String::new();
                if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                    break;
                }
                if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
            }
            // Read the request body before replying. Closing a socket with
            // unread data makes the kernel send RST, and macOS then refuses the
            // client's setsockopt with EINVAL ("Invalid argument (os error 22)").
            let _ = reader.read_exact(&mut vec![0u8; len]);
            let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
            let (status, body) = routes
                .iter()
                .find(|(p, _, _)| *p == path)
                .map(|(_, s, b)| (*s, b.clone()))
                .unwrap_or((404, r#"{"error":{"message":"not found"}}"#.into()));
            std::thread::sleep(delay);
            let resp = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    base
}

/// A gateway that accepts every connection and never answers: a host that is
/// up but wedged. Returns its base URL.
pub fn hung_gateway() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/api", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        // Held open until the test process ends.
        let mut held = Vec::new();
        for stream in listener.incoming() {
            match stream {
                Ok(stream) => held.push(stream),
                Err(_) => return,
            }
        }
    });
    base
}

/// Hits per path, from `serve_scripted`.
pub type Hits = std::sync::Arc<std::sync::Mutex<std::collections::BTreeMap<String, usize>>>;

/// Serve each request by its path from a script of replies: one per request,
/// the last one repeating. A path with no route gets a 404. Counts the
/// requests to each path, so a test can check that polling stopped.
pub fn serve_scripted(routes: Vec<(&'static str, Vec<(u16, String)>)>) -> (String, Hits) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/api", listener.local_addr().unwrap());
    let hits: Hits = Default::default();
    let seen = hits.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            let _ = reader.read_line(&mut line);
            let mut len = 0usize;
            loop {
                let mut h = String::new();
                if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                    break;
                }
                if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
            }
            let _ = reader.read_exact(&mut vec![0u8; len]);
            let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
            let n = {
                let mut hits = seen.lock().unwrap();
                let n = hits.entry(path.clone()).or_insert(0);
                *n += 1;
                *n
            };
            let (status, body) = routes
                .iter()
                .find(|(p, _)| *p == path)
                .and_then(|(_, replies)| replies.get(n - 1).or(replies.last()).cloned())
                .unwrap_or((404, r#"{"error":{"message":"not found"}}"#.into()));
            let resp = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    (base, hits)
}

/// `serve_routes` with a delay per route and one thread per connection, so
/// slow routes answer side by side, as a real gateway does.
pub fn serve_routes_slow(routes: Vec<(&'static str, u16, String, std::time::Duration)>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/api", listener.local_addr().unwrap());
    let routes = std::sync::Arc::new(routes);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let routes = routes.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                let _ = reader.read_line(&mut line);
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                        break;
                    }
                }
                let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
                let (status, body, delay) = routes
                    .iter()
                    .find(|(p, ..)| *p == path)
                    .map(|(_, s, b, d)| (*s, b.clone(), *d))
                    .unwrap_or((
                        404,
                        r#"{"error":{"message":"not found"}}"#.into(),
                        std::time::Duration::ZERO,
                    ));
                std::thread::sleep(delay);
                let resp = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            });
        }
    });
    base
}
