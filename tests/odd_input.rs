//! Odd input a real shell, proxy or server can hand anyr. Everything runs
//! against fakes on loopback; nothing leaves the machine.
#![cfg(feature = "native")]

mod common;
#[cfg(target_os = "linux")]
#[path = "common/pty.rs"]
mod pty;

use std::path::Path;
use std::process::{Command, Output, Stdio};

use common::KEY;

/// `anyr` with a home of its own and none of the caller's gateway or proxy
/// variables.
fn command(home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_anyr"));
    for var in [
        "ANYROUTER_API_KEY",
        "ANYROUTER_BASE_URL",
        "ANYR_OUTPUT",
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "NO_PROXY",
        "no_proxy",
    ] {
        cmd.env_remove(var);
    }
    cmd.env("HOME", home)
        .env("ANYROUTER_HOME", home)
        .env("ANYR_NO_UPDATE", "1")
        .env("ANYR_TELEMETRY", "0")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null());
    cmd
}

fn anyr(home: &Path, args: &[&str]) -> Output {
    command(home).args(args).output().unwrap()
}

fn home() -> common::TempDir {
    common::unique_temp_dir("anyr-odd")
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// A URL parser reads `http:///api` as the host `api`, so a mistyped base URL
/// would send the API key to another machine.
#[test]
fn a_base_url_without_a_host_is_refused_before_anything_is_sent() {
    let (base, seen) = common::serve(vec![(200, "{}".into()); 8]);
    // Extra slashes: the parser skips them, so before the refusal this reached
    // the local server.
    let bad = base.replacen("http://", "http:///", 1);
    let short = base.replacen("http://", "http:/", 1);
    let h = home();
    let check = |what: &str, out: Output| {
        assert_eq!(out.status.code(), Some(2), "{what}: {}", stderr(&out));
        assert!(
            stderr(&out).contains("base URL"),
            "{what}: {}",
            stderr(&out)
        );
        assert!(seen.try_recv().is_err(), "{what} sent a request");
    };
    for url in [bad.as_str(), short.as_str(), "http://:1/api"] {
        let out = anyr(&h, &["api", "/credits", "--key", KEY, "--base-url", url]);
        check(url, out);
    }
    let out = command(&h)
        .env("ANYROUTER_BASE_URL", &bad)
        .args(["api", "/credits", "--key", KEY])
        .output()
        .unwrap();
    check("ANYROUTER_BASE_URL", out);
    let out = anyr(&h, &["login", "--key", KEY, "--base-url", &bad]);
    check("login", out);
    // An agent would be handed the URL and the key.
    let out = anyr(
        &h,
        &[
            "codex",
            "--dry-run",
            "--yes",
            "--key",
            KEY,
            "--base-url",
            &bad,
        ],
    );
    check("launch", out);
    std::fs::write(
        h.join("config.yaml"),
        format!("active_profile: default\nprofiles:\n  default:\n    api_key: {KEY}\n    base_url: {bad}\n"),
    )
    .unwrap();
    check("config", anyr(&h, &["api", "/credits"]));
    check("config chat", anyr(&h, &["chat", "hi"]));
}

/// A variable or a file name in another encoding is ordinary on Unix. It is
/// none of anyr's business, and the agent must get it byte for byte.
#[cfg(unix)]
#[test]
fn bytes_that_are_not_utf8_do_not_crash_a_launch_and_reach_the_agent() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;

    let h = home();
    let seen = h.join("seen");
    let agent = h.join("agent.sh");
    std::fs::write(h.join("config.yaml"), "skills: off\n").unwrap();
    std::fs::write(
        &agent,
        format!(
            "#!/bin/sh\nprintf '%s' \"$ODD_BYTES\" > '{}'\n",
            seen.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (base, _requests) = common::serve(vec![(200, "{}".into()); 8]);
    let odd = OsStr::from_bytes(b"a\xffz");

    let out = command(&h)
        .env("ODD_BYTES", odd)
        .env(OsStr::from_bytes(b"ODD_\xfe"), "1")
        .env("ANYR_NO_CATALOG", "1")
        .args([
            "codex",
            "--yes",
            "--no-mcp",
            "--key",
            KEY,
            "--base-url",
            &base,
        ])
        .arg("--command-path")
        .arg(&agent)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(std::fs::read(&seen).unwrap(), b"a\xffz");

    // anyr reads its own arguments as text, so say which one it cannot.
    let out = command(&h).arg("chat").arg(odd).output().unwrap();
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("not valid UTF-8"), "{}", stderr(&out));
}

/// Text for a person must hold no markers: errors carry an exit code in
/// control bytes that `commands::run` strips, and nothing else does.
#[test]
fn empty_lists_print_no_control_bytes() {
    let h = home();
    let clean = |what: &str, out: &Output| {
        assert_eq!(out.status.code(), Some(0), "{what}: {}", stderr(out));
        assert!(
            out.stdout.iter().all(|b| *b >= 0x20 || *b == b'\n'),
            "{what}: {:?}",
            String::from_utf8_lossy(&out.stdout)
        );
    };
    let (base, _requests) = common::serve(vec![(200, r#"{"data":[]}"#.into())]);
    let out = anyr(&h, &["keys", "list", "--key", KEY, "--base-url", &base]);
    clean("keys list", &out);
    assert!(String::from_utf8_lossy(&out.stdout).contains("keys create"));

    std::fs::write(h.join("config.yaml"), "active_profile: default\n").unwrap();
    let out = anyr(&h, &["auth", "list"]);
    clean("auth list", &out);
    assert!(String::from_utf8_lossy(&out.stdout).contains("login"));
}

#[cfg(target_os = "linux")]
#[test]
fn a_failed_turn_in_the_chat_prompt_prints_no_control_bytes() {
    let h = home();
    let (base, _requests) = common::serve(vec![(500, "{}".into())]);
    let mut cmd = command(&h);
    cmd.args(["chat", "--key", KEY, "--base-url", &base])
        .env("TERM", "xterm");
    let mut pty = pty::Pty::spawn(cmd, 100, 30);
    pty.wait_for(&["type /help"]);
    pty.send(b"hi\r");
    pty.wait_for(&["HTTP 500"]);
    assert!(
        !pty.raw().contains(&1),
        "{:?}",
        String::from_utf8_lossy(&pty.raw())
    );
    pty.send(b"/exit\r");
    pty.finish();
}

#[cfg(target_os = "linux")]
#[test]
fn a_full_disk_exits_1_with_one_line() {
    let h = home();
    let full = || {
        std::fs::File::options()
            .write(true)
            .open("/dev/full")
            .unwrap()
    };
    let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"hello\"}}]}\n\ndata: [DONE]\n\n";
    let (base, _requests) = common::serve(vec![(200, sse.into())]);
    let chat = ["chat", "hi", "--key", KEY, "--base-url", &base];
    for args in [&["--help"][..], &["version", "--json"], &chat] {
        let out = command(&h).args(args).stdout(full()).output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}: {}", stderr(&out));
        let err = stderr(&out);
        let lines: Vec<&str> = err.lines().filter(|l| !l.starts_with("warning:")).collect();
        assert_eq!(
            lines,
            ["could not write output: No space left on device"],
            "{args:?}"
        );
    }
}

/// libuv, expect and some CI runners leave the pipe they hand a child in
/// non-blocking mode, so a write can be turned away with "try again".
#[cfg(unix)]
#[test]
fn a_non_blocking_pipe_gets_the_whole_output() {
    use std::io::Read;
    use std::os::fd::FromRawFd;

    let h = home();
    // Far more than a pipe holds.
    let text = "x".repeat(1 << 20);
    let json = format!("{{\"data\":\"{text}\"}}");
    let sse = format!(
        "data: {{\"choices\":[{{\"delta\":{{\"content\":\"{text}\"}}}}]}}\n\ndata: [DONE]\n\n"
    );
    for (args, reply, want) in [
        (&["api", "/credits"][..], &json, format!("{json}\n")),
        (&["chat", "hi"], &sse, format!("{text}\n")),
    ] {
        let (base, _requests) = common::serve(vec![(200, reply.clone())]);
        let mut fds = [0; 2];
        // SAFETY: pipe fills two descriptors that are wrapped right away.
        let (mut reader, writer) = unsafe {
            assert_eq!(libc::pipe(fds.as_mut_ptr()), 0);
            let flags = libc::fcntl(fds[1], libc::F_GETFL);
            libc::fcntl(fds[1], libc::F_SETFL, flags | libc::O_NONBLOCK);
            // The child must not hold the read end of its own pipe.
            libc::fcntl(fds[0], libc::F_SETFD, libc::FD_CLOEXEC);
            (
                std::fs::File::from_raw_fd(fds[0]),
                std::fs::File::from_raw_fd(fds[1]),
            )
        };
        let mut cmd = command(&h);
        cmd.args(args)
            .args(["--key", KEY, "--base-url", &base])
            .stdout(writer)
            .stderr(Stdio::piped());
        let child = cmd.spawn().unwrap();
        // The command holds a copy of the write end.
        drop(cmd);
        // Let the pipe fill before anything reads it.
        std::thread::sleep(std::time::Duration::from_millis(500));
        let mut got = Vec::new();
        reader.read_to_end(&mut got).unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(0), "{args:?}: {}", stderr(&out));
        assert_eq!(got.len(), want.len(), "{args:?}");
        assert!(got == want.as_bytes(), "{args:?}");
    }
}

/// A gateway that sends `reply` as it is to one request, then hangs up.
fn sends(reply: String) -> String {
    use std::io::{BufRead, BufReader, Read, Write};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/api", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut len = 0;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                break;
            }
            if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                len = v.trim().parse().unwrap_or(0);
            }
        }
        let _ = reader.read_exact(&mut vec![0; len]);
        let _ = stream.write_all(reply.as_bytes());
    });
    base
}

const OK_HEAD: &str = "HTTP/1.1 200 OK\r\nConnection: close\r\n";
const DELTA: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"hel\"}}]}\n\n";

/// Half a reply must not pass for the whole one: a script would go on with it.
#[test]
fn a_reply_cut_off_in_the_middle_is_an_error() {
    let h = home();
    let run = |args: &[&str], reply: String| {
        let base = sends(reply);
        command(&h)
            .args(args)
            .args(["--key", KEY, "--base-url", &base])
            .output()
            .unwrap()
    };
    let failed = |what: &str, out: &Output| {
        assert_eq!(
            out.status.code(),
            Some(1),
            "{what}: {} {}",
            String::from_utf8_lossy(&out.stdout),
            stderr(out)
        );
    };
    // Shorter than it said, and chunks with no last one.
    let short = format!("{OK_HEAD}Content-Length: 100\r\n\r\n{{\"data\":");
    let unended = format!("{OK_HEAD}Transfer-Encoding: chunked\r\n\r\n8\r\n{{\"data\":\r\n");
    for (what, reply) in [("length", &short), ("chunked", &unended)] {
        failed(what, &run(&["api", "/credits"], reply.clone()));
        failed(what, &run(&["chat", "hi", "--no-stream"], reply.clone()));
    }

    // A stream keeps the text that did arrive.
    let size = format!("{:x}", DELTA.len());
    for (what, reply) in [
        (
            "length",
            format!("{OK_HEAD}Content-Length: 500\r\n\r\n{DELTA}"),
        ),
        (
            "between chunks",
            format!("{OK_HEAD}Transfer-Encoding: chunked\r\n\r\n{size}\r\n{DELTA}\r\n"),
        ),
        (
            "inside a chunk",
            format!("{OK_HEAD}Transfer-Encoding: chunked\r\n\r\nfff\r\n{DELTA}"),
        ),
        ("no length", format!("{OK_HEAD}\r\n{DELTA}")),
        // Some servers put an empty one on every delta.
        (
            "empty finish reason",
            format!(
                "{OK_HEAD}\r\n{}",
                DELTA.replace("}}]}", "},\"finish_reason\":\"\"}]}")
            ),
        ),
    ] {
        let out = run(&["chat", "hi"], reply);
        failed(what, &out);
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("hel"),
            "{what}"
        );
    }

    // A finish reason ends a reply too, with or without `[DONE]`.
    let done =
        "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\n";
    let out = run(&["chat", "hi"], format!("{OK_HEAD}\r\n{done}"));
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
}

/// It printed nothing and exited 0.
#[test]
fn a_reply_too_big_to_take_is_an_error() {
    let big = "x".repeat(10 * 1024 * 1024 + 1);
    let base = sends(format!(
        "{OK_HEAD}Content-Length: {}\r\n\r\n{big}",
        big.len()
    ));
    let out = command(&home())
        .args(["api", "/credits", "--key", KEY, "--base-url", &base])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("larger than 10 MB"),
        "{}",
        stderr(&out)
    );
}

/// A plain HTTP proxy on `host` that sends `reply` to each request and reports
/// the heads it was sent. None when this machine has no such address.
fn proxy_on(host: &str, reply: String) -> Option<(String, std::sync::mpsc::Receiver<String>)> {
    use std::io::{BufRead, BufReader, Write};

    let listener = std::net::TcpListener::bind(format!("{host}:0")).ok()?;
    let at = listener.local_addr().unwrap().to_string();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        while let Ok((mut stream, _)) = listener.accept() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut head = String::new();
            while reader.read_line(&mut head).unwrap_or(0) > 0 && !head.ends_with("\r\n\r\n") {}
            let _ = tx.send(head);
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    Some((at, rx))
}

fn balance() -> String {
    let body = r#"{"data":{"balance":1}}"#;
    format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// The head a proxy named by `HTTP_PROXY={value}` saw for one request.
/// The gateway name resolves nowhere, so only the proxy can answer.
fn through_proxy(value: &str, seen: std::sync::mpsc::Receiver<String>) -> String {
    let out = command(&home())
        .env("HTTP_PROXY", value)
        .args(["api", "/credits", "--key", KEY])
        .args(["--base-url", "http://gateway.invalid/api"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{value}: {}", stderr(&out));
    seen.recv_timeout(std::time::Duration::from_secs(5))
        .unwrap()
}

#[test]
fn a_proxy_at_an_ipv6_address_is_used() {
    let Some((at, seen)) = proxy_on("[::1]", balance()) else {
        eprintln!("skipped: no IPv6 loopback");
        return;
    };
    let head = through_proxy(&format!("http://{at}"), seen);
    assert!(
        head.starts_with("GET http://gateway.invalid/api/v1/credits "),
        "{head}"
    );
}

/// `user:pass@` in the proxy URL is how every client is told to sign in to a
/// proxy, with what a URL cannot hold percent-encoded.
#[test]
fn a_proxy_user_and_password_are_sent_to_the_proxy() {
    // base64 of `user:p@ss/word`.
    let want = "proxy-authorization: basic dxnlcjpwqhnzl3dvcmq=";
    let (at, seen) = proxy_on("127.0.0.1", balance()).unwrap();
    let head = through_proxy(&format!("http://user:p%40ss%2Fword@{at}"), seen);
    assert!(head.to_ascii_lowercase().contains(want), "{head}");

    // A tunnel to an https gateway signs in the same way.
    let refused = "HTTP/1.1 403 No\r\nContent-Length: 0\r\n\r\n".to_string();
    let (at, seen) = proxy_on("127.0.0.1", refused).unwrap();
    let out = command(&home())
        .env("HTTPS_PROXY", format!("http://user:p%40ss%2Fword@{at}"))
        .args(["api", "/credits", "--key", KEY])
        .args(["--base-url", "https://gateway.invalid/api"])
        .output()
        .unwrap();
    let head = seen
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    assert!(head.starts_with("CONNECT "), "{head}");
    assert!(head.to_ascii_lowercase().contains(want), "{head}");
    // Neither half of the password is in the error.
    assert!(!stderr(&out).contains("ss%2F"), "{}", stderr(&out));
    assert!(!stderr(&out).contains("ss/word"), "{}", stderr(&out));
}

/// The header would follow a redirect to an https address, through the tunnel
/// to a server that is not the proxy.
#[test]
fn a_redirect_is_not_followed_with_the_proxy_password() {
    let moved = "HTTP/1.1 302 Found\r\nLocation: https://elsewhere.invalid/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    let (at, seen) = proxy_on("127.0.0.1", moved.to_string()).unwrap();
    let out = command(&home())
        .env("HTTP_PROXY", format!("http://user:secret@{at}"))
        .args(["api", "/credits", "--key", KEY])
        .args(["--base-url", "http://gateway.invalid/api"])
        .output()
        .unwrap();
    assert_ne!(out.status.code(), Some(0), "{}", stderr(&out));
    let wait = std::time::Duration::from_secs(5);
    assert!(seen.recv_timeout(wait).unwrap().starts_with("GET "));
    assert!(seen.try_recv().is_err(), "the redirect was followed");
}

/// A number past i64 must not wrap round to -1.
#[test]
fn a_huge_context_length_stays_huge() {
    let max = u64::MAX;
    let body = format!(
        r#"{{"data":[{{"id":"a/big","context_length":{max},"top_provider":{{"max_completion_tokens":{max}}}}}]}}"#
    );
    for json in [false, true] {
        let (base, _requests) = common::serve(vec![(200, body.clone()); 3]);
        let mut args = vec!["models", "--key", KEY, "--base-url", &base];
        if json {
            args.push("--json");
        }
        let out = anyr(&home(), &args);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("a/big"), "{text}");
        assert!(!text.contains("-1"), "{text}");
    }
}
