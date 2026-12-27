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

/// A gzip member holding `data` in one stored block.
fn gzip(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff, 1];
    let len = data.len() as u16;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&(!len).to_le_bytes());
    out.extend_from_slice(data);
    let mut crc = !0u32;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg());
        }
    }
    out.extend_from_slice(&(!crc).to_le_bytes());
    out.extend_from_slice(&u32::from(len).to_le_bytes());
    out
}

/// `head` (status line and headers, without the empty line) and `body`.
fn raw(head: &str, body: &[u8]) -> Vec<u8> {
    let mut out = format!("{head}\r\n\r\n").into_bytes();
    out.extend_from_slice(body);
    out
}

/// `anyr <args>` against a server that answers everything with `reply`.
fn against(reply: Vec<u8>, args: &[&str]) -> (i32, String, String) {
    let sandbox = Sandbox::new("reply");
    let (port, _rx) = raw_server("127.0.0.1", move |_| reply.clone()).unwrap();
    let base = format!("http://127.0.0.1:{port}/api");
    finish(sandbox.anyr(&base, args), b"")
}

#[test]
fn an_ipv6_base_url_connects() {
    let sandbox = Sandbox::new("ipv6");
    let (port, rx) = raw_server("::1", |_| ok(&models())).expect("this host has no ::1");
    let base = format!("http://[::1]:{port}/api");
    let (code, out, err) = finish(sandbox.anyr(&base, &["models"]), b"");
    assert_eq!(code, 0, "{err}");
    assert!(out.contains(MODEL), "{out}");
    let seen = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(seen.contains(&format!("[::1]:{port}\r\n")), "{seen}");
}

/// The same requests as for the tidy spelling of each URL.
#[test]
fn an_untidy_base_url_is_read_like_a_browser_reads_it() {
    for (host, path, line) in [
        ("127.1", "/api", "GET /api/v1/models?"),
        ("127.0.0.1", "/x/../api", "GET /api/v1/models?"),
        ("127.0.0.1", "/a b/\u{e9}", "GET /a%20b/%C3%A9/v1/models?"),
    ] {
        let sandbox = Sandbox::new("untidy");
        let (port, rx) = raw_server("127.0.0.1", |_| ok(&models())).unwrap();
        let base = format!("http://{host}:{port}{path}");
        let (code, _, err) = finish(sandbox.anyr(&base, &["models"]), b"");
        assert_eq!(code, 0, "{base}: {err}");
        let seen = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(seen.starts_with(line), "{base}: {seen}");
        let named = format!("127.0.0.1:{port}\r\n");
        assert!(seen.contains(&named), "{base}: {seen}");
    }
}

/// A password in the base URL opens the door it was written for and is never
/// shown or kept.
#[cfg(unix)]
#[test]
fn a_password_in_the_base_url_is_neither_printed_nor_cached() {
    const SECRET: &str = "s3cretpw";
    let sandbox = Sandbox::new("userinfo");
    let (port, rx) = raw_server("127.0.0.1", |line| {
        if line.contains("/mcp/config") {
            Vec::new()
        } else {
            ok(&models())
        }
    })
    .unwrap();
    let base = format!("http://user:{SECRET}@127.0.0.1:{port}/api");
    let agent = sandbox.dir.join("fake-crush");
    script(&agent, "exit 0");
    let agent = agent.to_str().unwrap().to_string();
    let closed = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let dead = format!("http://user:{SECRET}@{closed}/api");

    let launch = ["crush", "--model", MODEL, "--yes", "--command-path", &agent];
    let dry = [
        "crush",
        "--model",
        MODEL,
        "--dry-run",
        "--json",
        "--command-path",
        &agent,
    ];
    for (url, args) in [
        (&base, &["models"][..]),
        (&base, &launch[..]),
        (&base, &dry[..]),
        (&base, &["claude", "--dry-run", "--command-path", &agent]),
        (&base, &["codex", "--dry-run", "--command-path", &agent]),
        (&base, &["mcp", "url"]),
        (&base, &["mcp", "add", "cursor", "--print"]),
        (&base, &["status"][..]),
        (&base, &["status", "--json"][..]),
        (&dead, &["models"][..]),
        (&dead, &["usage"][..]),
    ] {
        let (_, out, err) = finish(sandbox.anyr(url, args), b"");
        assert!(!out.contains(SECRET), "{args:?}: {out}");
        assert!(!err.contains(SECRET), "{args:?}: {err}");
    }
    let seen = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(seen.contains(&format!("Bearer {KEY}")), "{seen}");
    let cache = std::fs::read_to_string(sandbox.anyr_home().join("mcp-config-cache.json")).unwrap();
    assert!(!cache.contains(SECRET), "{cache}");
}

#[test]
fn a_reply_that_bends_the_format_is_still_read() {
    let body = models();
    let len = body.len();
    let no_reason = raw(
        &format!("HTTP/1.1 200\r\nContent-Length: {len}"),
        body.as_bytes(),
    );
    let bare_lf = format!("HTTP/1.1 200 OK\nContent-Length: {len}\n\n{body}").into_bytes();
    let (first, rest) = body.split_at(len / 2);
    let mut members = gzip(first.as_bytes());
    members.extend(gzip(rest.as_bytes()));
    let two_members = raw(
        &format!(
            "HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}",
            members.len()
        ),
        &members,
    );
    for (name, reply) in [
        ("no reason", no_reason),
        ("bare LF", bare_lf),
        ("two gzip members", two_members),
    ] {
        let (code, out, err) = against(reply, &["models"]);
        assert_eq!(code, 0, "{name}: {err}");
        assert!(out.contains(MODEL), "{name}: {out}");
    }
}

#[test]
fn a_gzipped_event_stream_is_printed() {
    let events = "data: {\"choices\":[{\"delta\":{\"content\":\"hello\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    let packed = gzip(events.as_bytes());
    let reply = raw(
        &format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Encoding: gzip\r\nContent-Length: {}",
            packed.len()
        ),
        &packed,
    );
    let (code, out, err) = against(reply, &["chat", "--model", MODEL, "hi"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("hello"), "{out}");
}

/// Half a reply is not an answer: a script reading `anyr api` must be told.
#[test]
fn api_fails_on_a_reply_that_is_cut_off() {
    let short = raw("HTTP/1.1 200 OK\r\nContent-Length: 100", b"{\"data\":");
    let chunked = raw(
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked",
        b"100\r\n{\"data\":",
    );
    for reply in [short, chunked] {
        let (code, _, err) = against(reply, &["api", "/credits"]);
        assert_eq!(code, 1, "{err}");
        assert!(err.contains("error:"), "{err}");
    }
}

#[test]
fn a_proxy_password_is_percent_decoded() {
    let sandbox = Sandbox::new("proxy-auth");
    let (port, rx) = raw_server("127.0.0.1", |_| ok(&models())).unwrap();
    let mut cmd = sandbox.anyr("http://gw.invalid/api", &["models"]);
    cmd.env(
        "HTTP_PROXY",
        format!("http://us%40er:p%3Aw@127.0.0.1:{port}"),
    );
    let (code, _, err) = finish(cmd, b"");
    assert_eq!(code, 0, "{err}");
    let seen = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    // base64 of `us@er:p:w`
    assert!(seen.contains("Basic dXNAZXI6cDp3\r\n"), "{seen}");
}

/// An error names what is wrong in words, never the inside of the program.
#[cfg(unix)]
#[test]
fn errors_are_said_in_plain_words() {
    let (_, _, err) = against(ok("<html>"), &["models"]);
    assert!(
        err.contains("Invalid models response: expected value at line 1 column 1"),
        "{err}"
    );

    let sandbox = Sandbox::new("plain-words");
    let (base, _rx) = gateway();
    sandbox.login(&base);
    let settings = sandbox.home().join(".t3/userdata/settings.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::fs::write(&settings, "<html>").unwrap();
    let bin = sandbox.dir.join("bin");
    for name in ["claude", "codex"] {
        script(&bin.join(name), "exit 0");
    }
    let mut t3 = sandbox.anyr(&base, &["t3", "--no-launch"]);
    t3.env("PATH", format!("{}:/usr/bin:/bin", bin.display()));
    let (code, _, err) = finish(t3, b"");
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("expected value at line 1 column 1"), "{err}");

    let agent = sandbox.dir.join("broken-agent");
    script(&agent, "");
    std::fs::write(&agent, b"\x7fELF not really").unwrap();
    let agent = agent.to_str().unwrap();

    let launch = ["crush", "--model", MODEL, "--yes", "--command-path", agent];
    let (code, _, err) = finish(sandbox.anyr(&base, &launch), b"");
    assert_ne!(code, 0, "{err}");
    // macOS hands such a file to sh, which complains in its own words.
    if cfg!(target_os = "linux") {
        assert!(err.contains("Exec format error"), "{err}");
    }
}

/// The commands that parse a reply must not take half of one either.
#[test]
fn a_cut_reply_fails_a_command_that_reads_it_and_keeps_the_status_of_a_refusal() {
    let cut = raw("HTTP/1.1 200 OK\r\nContent-Length: 100", b"{\"data\":");
    let sandbox = Sandbox::new("cut-send");
    let (port, _rx) = raw_server("127.0.0.1", move |_| cut.clone()).unwrap();
    let base = format!("http://127.0.0.1:{port}/api");
    let mut cmd = sandbox.anyr(&base, &["presets", "create", "x", "--model", MODEL]);
    cmd.env("ANYROUTER_MANAGEMENT_KEY", "ak_test");
    let (code, _, err) = finish(cmd, b"");
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("cut off"), "{err}");
    let denied = raw("HTTP/1.1 401 Unauthorized\r\nContent-Length: 100", b"{");
    let (code, _, err) = against(denied, &["api", "/credits"]);
    assert_eq!(code, 3, "{err}");
    assert!(err.contains("401"), "{err}");
}

/// A certificate nobody trusts is named, not dumped. Needs openssl.
#[cfg(unix)]
#[test]
fn an_untrusted_certificate_is_said_in_words() {
    let sandbox = Sandbox::new("tls");
    let dir = sandbox.dir.join("cert");
    std::fs::create_dir_all(&dir).unwrap();
    let made = Command::new("openssl")
        .current_dir(&dir)
        .args([
            "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2",
        ])
        .args([
            "-keyout",
            "key.pem",
            "-out",
            "cert.pem",
            "-subj",
            "/CN=localhost",
        ])
        .args(["-addext", "subjectAltName=IP:127.0.0.1"])
        .args(["-addext", "basicConstraints=CA:FALSE"])
        .output()
        .expect("openssl");
    assert!(made.status.success(), "{made:?}");
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut server = Command::new("openssl")
        .current_dir(&dir)
        .args(["s_server", "-quiet", "-cert", "cert.pem", "-key", "key.pem"])
        .args(["-accept", &format!("127.0.0.1:{port}")])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let started = Instant::now();
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(started.elapsed() < Duration::from_secs(10), "no TLS server");
        std::thread::sleep(Duration::from_millis(20));
    }
    let base = format!("https://127.0.0.1:{port}/api");
    let (code, _, err) = finish(sandbox.anyr(&base, &["models"]), b"");
    server.kill().unwrap();
    server.wait().unwrap();
    assert_eq!(code, 8, "{err}");
    assert!(
        err.contains("invalid peer certificate: UnknownIssuer"),
        "{err}"
    );
}

/// A key that no header can carry would break every later command, so it is
/// refused before it is saved, and the refusal does not repeat it.
#[test]
fn login_refuses_a_key_that_cannot_be_sent() {
    for bad in ["\u{feff}", "\u{0}", "\u{e9}"] {
        let sandbox = Sandbox::new("bad-key");
        let (base, _rx) = gateway();
        let key = format!("{bad}{KEY}");
        let (code, out, err) = finish(
            sandbox.anyr(&base, &["login", "--key", "-"]),
            format!("{key}\n").as_bytes(),
        );
        assert_eq!(code, 8, "{bad:?}: {out}{err}");
        assert!(err.contains("invalid header"), "{err}");
        assert!(!out.contains(KEY) && !err.contains(KEY), "{out}{err}");
        assert!(!sandbox.anyr_home().join("config.yaml").exists());
    }
}

/// A full disk must not look like success, and a slow reader on a
/// non-blocking pipe still gets every byte.
#[cfg(target_os = "linux")]
#[test]
fn a_failed_write_says_so_and_a_slow_pipe_gets_everything() {
    use std::os::unix::net::UnixStream;
    let sandbox = Sandbox::new("stdout");
    let text = "x".repeat(2 * 1024 * 1024);
    let body = format!("{{\"data\":\"{text}\"}}");
    let reply = ok(&body);
    let (port, _rx) = raw_server("127.0.0.1", move |_| reply.clone()).unwrap();
    let base = format!("http://127.0.0.1:{port}/api");

    let full = std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .unwrap();
    let out = sandbox
        .anyr(&base, &["api", "/credits"])
        .stdin(Stdio::null())
        .stdout(full)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
        .wait_with_output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "could not write output: No space left on device\n"
    );

    let (mut read, write) = UnixStream::pair().unwrap();
    write.set_nonblocking(true).unwrap();
    let mut cmd = sandbox.anyr(&base, &["api", "/credits"]);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::from(std::os::fd::OwnedFd::from(write)))
        .stderr(Stdio::piped());
    let child = cmd.spawn().unwrap();
    // The command keeps our end of the pair open until it is dropped.
    drop(cmd);
    std::thread::sleep(Duration::from_millis(500));
    let mut got = Vec::new();
    read.read_to_end(&mut got).unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(got.len(), body.len() + 1);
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
    let call =
        serde_json::json!({"index":0,"id":"c1","function":{"name":"list_dir","arguments":args}});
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
