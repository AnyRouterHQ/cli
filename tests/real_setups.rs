//! Setups real users have that a tidy test home does not: linked and odd files,
//! unusual base URLs, proxies and replies, closed or full standard streams.
//! Every test runs against either build and talks to 127.0.0.1 (or ::1) only.

mod common;
use common::KEY;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const MODEL: &str = "z-ai/glm-4.7";

/// A throwaway machine: `HOME`, an anyr home inside it, and nothing from ours.
struct Sandbox {
    dir: common::TempDir,
}

impl Sandbox {
    fn new(tag: &str) -> Self {
        let dir = common::unique_temp_dir(&format!("anyr-real-{tag}"));
        std::fs::create_dir_all(dir.join("home").join(".anyrouter")).unwrap();
        Sandbox { dir }
    }

    fn home(&self) -> PathBuf {
        self.dir.join("home")
    }

    fn anyr_home(&self) -> PathBuf {
        self.home().join(".anyrouter")
    }

    /// What `anyr login` leaves behind.
    fn login(&self, base: &str) {
        let config = format!(
            "active_profile: default\nprofiles:\n  default:\n    api_key: {KEY}\n    base_url: {base}\n"
        );
        std::fs::write(self.anyr_home().join("config.yaml"), config).unwrap();
    }

    fn anyr(&self, base: &str, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_anyr"));
        for name in [
            "http_proxy",
            "HTTP_PROXY",
            "https_proxy",
            "HTTPS_PROXY",
            "all_proxy",
            "ALL_PROXY",
            "no_proxy",
            "NO_PROXY",
            "ANYROUTER_MANAGEMENT_KEY",
            "GROK_HOME",
            "XDG_CONFIG_HOME",
        ] {
            cmd.env_remove(name);
        }
        cmd.env("HOME", self.home())
            .env("USERPROFILE", self.home())
            .env("ANYROUTER_HOME", self.anyr_home())
            .env("ANYR_NO_UPDATE", "1")
            .env("ANYR_NO_CATALOG", "1")
            .env("ANYR_TELEMETRY", "0")
            .env("NO_COLOR", "1")
            .env("ANYROUTER_API_KEY", KEY)
            .env("ANYROUTER_BASE_URL", base)
            .args(args);
        cmd
    }
}

/// The exit code, stdout and stderr of `cmd`, fed `stdin`. A hang is a failure.
fn finish(mut cmd: Command, stdin: &[u8]) -> (i32, String, String) {
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("spawn anyr");
    let mut input = child.stdin.take().unwrap();
    let stdin = stdin.to_vec();
    std::thread::spawn(move || {
        let _ = input.write_all(&stdin);
    });
    let drain = |mut from: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut all = Vec::new();
            let _ = from.read_to_end(&mut all);
            String::from_utf8_lossy(&all).into_owned()
        })
    };
    let out = drain(Box::new(child.stdout.take().unwrap()));
    let err = drain(Box::new(child.stderr.take().unwrap()));
    let code = wait(&mut child);
    (code, out.join().unwrap(), err.join().unwrap())
}

fn wait(child: &mut std::process::Child) -> i32 {
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status.code().unwrap_or(-1);
        }
        if started.elapsed() > Duration::from_secs(30) {
            let _ = child.kill();
            panic!("anyr did not finish");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Answer every connection on `bind` with the bytes `reply` picks for the request
/// line, and hand each whole request to the test.
fn raw_server(
    bind: &str,
    reply: impl Fn(&str) -> Vec<u8> + Send + 'static,
) -> std::io::Result<(u16, mpsc::Receiver<String>)> {
    let listener = TcpListener::bind((bind, 0))?;
    let port = listener.local_addr()?.port();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
            let mut got = Vec::new();
            let mut piece = [0u8; 4096];
            loop {
                if let Some(at) = got.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&got[..at]).to_ascii_lowercase();
                    let length = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse().ok())
                        .unwrap_or(0);
                    if got.len() >= at + 4 + length {
                        break;
                    }
                }
                match stream.read(&mut piece) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => got.extend_from_slice(&piece[..n]),
                }
            }
            let request = String::from_utf8_lossy(&got).into_owned();
            let answer = reply(request.lines().next().unwrap_or(""));
            let _ = tx.send(request);
            let _ = stream.write_all(&answer);
        }
    });
    Ok((port, rx))
}

fn ok(body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

fn models() -> String {
    format!(
        r#"{{"data":[{{"id":"anyrouter/auto","context_length":200000}},{{"id":"{MODEL}","context_length":131072}}]}}"#
    )
}

/// A gateway with a model list and nothing else to say.
fn gateway() -> (String, mpsc::Receiver<String>) {
    let (port, rx) = raw_server("127.0.0.1", |line| {
        if line.contains("/v1/models") {
            ok(&models())
        } else {
            ok(r#"{"data":[]}"#)
        }
    })
    .unwrap();
    (format!("http://127.0.0.1:{port}/api"), rx)
}

#[cfg(unix)]
fn script(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Dotfiles kept in a repository are linked into place; the launch copies the
/// user's config, and a copy that stops at the link drops their settings.
#[cfg(unix)]
#[test]
fn a_linked_grok_config_reaches_the_launch_with_its_mode() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let sandbox = Sandbox::new("grok-link");
    let real = sandbox.dir.join("dotfiles-grok.toml");
    std::fs::write(&real, "[ui]\nyolo = false\n").unwrap();
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o640)).unwrap();
    std::fs::create_dir_all(sandbox.home().join(".grok")).unwrap();
    symlink(&real, sandbox.home().join(".grok/config.toml")).unwrap();
    let agent = sandbox.dir.join("fake-grok");
    script(&agent, "exit 0");

    let (base, _rx) = gateway();
    let mut cmd = sandbox.anyr(&base, &["grok", "--model", MODEL, "--yes", "--no-mcp"]);
    cmd.arg("--command-path").arg(&agent);
    let (code, _, err) = finish(cmd, b"");
    assert_eq!(code, 0, "{err}");
    let copy = sandbox.anyr_home().join("grok/config.toml");
    let text = std::fs::read_to_string(&copy).unwrap();
    assert!(text.contains("yolo = false"), "{text}");
    let mode = std::fs::metadata(&copy).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o640);
}

#[cfg(unix)]
#[test]
fn a_linked_crushrc_is_copied_for_the_launch() {
    use std::os::unix::fs::symlink;
    let sandbox = Sandbox::new("crush-link");
    let real = sandbox.dir.join("dotfiles-crushrc");
    std::fs::write(&real, "# mine\n").unwrap();
    let user = sandbox.home().join(".config/crush");
    std::fs::create_dir_all(&user).unwrap();
    symlink(&real, user.join("crushrc")).unwrap();
    let agent = sandbox.dir.join("fake-crush");
    script(&agent, "cat \"$CRUSH_GLOBAL_CONFIG/crushrc\"");

    let (base, _rx) = gateway();
    let mut cmd = sandbox.anyr(&base, &["crush", "--model", MODEL, "--yes", "--no-mcp"]);
    cmd.arg("--command-path").arg(&agent);
    let (code, out, err) = finish(cmd, b"");
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("# mine"), "{out}\n{err}");
}

/// A settings file linked to a place that does not have it yet is still the
/// user's chosen place: write there and keep the link.
#[cfg(unix)]
#[test]
fn t3_writes_through_a_dangling_settings_link() {
    use std::os::unix::fs::symlink;
    let sandbox = Sandbox::new("t3-dangling");
    let real = sandbox.dir.join("synced");
    std::fs::create_dir_all(&real).unwrap();
    let userdata = sandbox.home().join(".t3/userdata");
    std::fs::create_dir_all(&userdata).unwrap();
    symlink(real.join("settings.json"), userdata.join("settings.json")).unwrap();
    let bin = sandbox.dir.join("bin");
    for agent in ["claude", "codex"] {
        script(&bin.join(agent), "exit 0");
    }

    let (base, _rx) = gateway();
    sandbox.login(&base);
    let mut cmd = sandbox.anyr(&base, &["t3", "--no-launch"]);
    cmd.env("PATH", format!("{}:/usr/bin:/bin", bin.display()));
    let (code, _, err) = finish(cmd, b"");
    assert_eq!(code, 0, "{err}");
    let written = std::fs::read_to_string(real.join("settings.json")).unwrap();
    assert!(written.contains("anyr"), "{written}");
    assert!(std::fs::symlink_metadata(userdata.join("settings.json"))
        .unwrap()
        .is_symlink());
}

/// A service manager or an editor can start anyr with a stream closed; the
/// agent it starts must still get all three.
#[cfg(unix)]
#[test]
fn an_agent_gets_all_three_streams_when_anyr_is_started_without_them() {
    let sandbox = Sandbox::new("closed-fds");
    let agent = sandbox.dir.join("fake-crush");
    let log = sandbox.dir.join("streams");
    script(
        &agent,
        &format!(
            "for fd in 0 1 2; do [ -e /dev/fd/$fd ] && echo $fd >> '{}'; done; exit 0",
            log.display()
        ),
    );
    let (base, _rx) = gateway();
    for closed in ["0<&-", "1>&-", "2>&-", "0<&- 1>&- 2>&-"] {
        let _ = std::fs::remove_file(&log);
        let anyr = sandbox.anyr(&base, &["crush", "--model", MODEL, "--yes", "--no-mcp"]);
        let mut shell = Command::new("sh");
        shell
            .arg("-c")
            .arg(format!("exec \"$0\" \"$@\" {closed}"))
            .arg(anyr.get_program())
            .args(anyr.get_args())
            .arg("--command-path")
            .arg(&agent);
        for (name, value) in anyr.get_envs() {
            match value {
                Some(value) => shell.env(name, value),
                None => shell.env_remove(name),
            };
        }
        let (code, _, err) = finish(shell, b"");
        assert_eq!(code, 0, "{closed}: {err}");
        let seen = std::fs::read_to_string(&log).unwrap_or_default();
        assert_eq!(seen, "0\n1\n2\n", "{closed}");
    }
}

#[test]
fn chat_takes_a_piped_prompt_of_any_size() {
    let sandbox = Sandbox::new("big-prompt");
    let reply = r#"{"choices":[{"message":{"content":"fin"},"finish_reason":"stop"}]}"#;
    let (base, rx) = common::serve(vec![(200, reply.into())]);
    let prompt = vec![b'x'; 600 * 1024];
    let cmd = sandbox.anyr(&base, &["chat", "--model", MODEL, "--no-stream"]);
    let (code, out, err) = finish(cmd, &prompt);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("fin"), "{out}");
    let seen = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(seen.body.len() > prompt.len());
}

#[test]
fn api_names_the_limit_when_stdin_is_too_large() {
    let sandbox = Sandbox::new("big-body");
    let (base, _rx) = gateway();
    let cmd = sandbox.anyr(&base, &["api", "/x", "--data", "-"]);
    let (code, _, err) = finish(cmd, &vec![b'x'; 600 * 1024]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("stdin is larger than 256 KiB"), "{err}");
}

/// A name that is not UTF-8 is still a file in the folder; a listing that
/// leaves it out tells the model it is not there.
#[cfg(target_os = "linux")]
#[test]
fn list_dir_shows_names_that_are_not_utf8() {
    use std::os::unix::ffi::OsStrExt;
    let sandbox = Sandbox::new("list-dir");
    let root = sandbox.dir.join("project");
    let odd = root.join(std::ffi::OsStr::from_bytes(b"odd\xff"));
    std::fs::create_dir_all(&odd).unwrap();
    std::fs::write(odd.join("inside.txt"), "").unwrap();
    std::fs::write(root.join(std::ffi::OsStr::from_bytes(b"note\xff")), "").unwrap();

    let args = serde_json::json!({ "path": root.to_str().unwrap(), "depth": 2 }).to_string();
    let call = serde_json::json!({"index":0,"id":"c1","function":{"name":"list_dir","arguments":args}});
    let first = format!(
        "data: {}\n\ndata: [DONE]\n\n",
        serde_json::json!({"choices":[{"delta":{"tool_calls":[call]}}]})
    );
    let done = "data: {\"choices\":[{\"delta\":{\"content\":\"fin\"}}]}\n\ndata: [DONE]\n\n";
    let (base, rx) = common::serve(vec![(200, first), (200, done.into())]);
    let (code, _, err) = finish(sandbox.anyr(&base, &["chat", "look", "--yolo"]), b"");
    assert_eq!(code, 0, "{err}");
    let _ = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let second = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let body: serde_json::Value = serde_json::from_str(&second.body).unwrap();
    let listed = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "tool")
        .unwrap()["content"]
        .as_str()
        .unwrap();
    assert_eq!(listed, "note\u{fffd}\nodd\u{fffd}/\n  inside.txt");
}
