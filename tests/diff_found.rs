//! Faults found by compare/diff.py. Each one failed on the Blood build and
//! passed on Rust before the fix. Loopback only.

#![cfg(feature = "native")]

mod common;

use std::process::{Command, Stdio};

fn run_in(args: &[&str], stdin: Option<&[u8]>) -> (i32, String, String) {
    let home = common::unique_temp_dir("anyr-diff-found");
    let dir: &std::path::Path = &home;
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_anyr"));
    cmd.env("HOME", dir)
        .env("ANYROUTER_HOME", dir)
        .env("ANYR_NO_UPDATE", "1")
        .env("ANYR_TELEMETRY", "0")
        .env("NO_COLOR", "1")
        .env("ANYROUTER_API_KEY", common::KEY)
        .env_remove("ANYROUTER_BASE_URL")
        .args(args)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    if let Some(bytes) = stdin {
        use std::io::Write;
        child.stdin.take().unwrap().write_all(bytes).unwrap();
    }
    let out = child.wait_with_output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn run(args: &[&str]) -> (i32, String, String) {
    run_in(args, None)
}

/// A non-ASCII word is quoted on a byte boundary. Slicing one byte out of it
/// used to trap the Blood build (`utf8 boundary`) instead of printing the hint.
#[test]
fn a_task_with_an_emoji_asks_for_yes_instead_of_crashing() {
    let (base, _seen) = common::serve(vec![(404, r#"{"error":{"message":"no"}}"#.into()); 4]);
    let (code, _out, err) = common::run(&base, &["task", "❄️"], None);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("'❄️'"), "{err}");
    assert!(!err.contains("crashed"), "{err}");
}

/// The second line of `anyr chat` usage is not indented. A wrapped source
/// string had kept the indent.
#[test]
fn chat_usage_does_not_indent_the_second_line() {
    let (code, _out, err) = run(&["chat"]);
    assert_eq!(code, 2, "{err}");
    let second = err.lines().nth(1).unwrap_or("");
    assert!(second.starts_with("With no prompt"), "{err}");
}

/// An empty `--provider` is still a provider. It is unknown, not a usage error
/// and not the default (`modal`).
#[test]
fn an_empty_sandbox_provider_is_unknown() {
    let (code, _out, err) = run(&["sandbox", "attach", "--provider", ""]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("unknown provider \"\""), "{err}");
    assert!(err.contains("one of: modal"), "{err}");
}

/// An empty document on stdin is not JSON. The words are serde's, including
/// column 0 for a file that ends before any value.
#[test]
fn empty_publish_stdin_uses_serdes_words() {
    let (base, _seen) = common::serve(vec![]);
    let (code, _out, err) = common::run(&base, &["publish", "explain"], Some(""));
    assert_eq!(code, 2, "{err}");
    assert!(
        err.contains("EOF while parsing a value at line 1 column 0"),
        "{err}"
    );
}

/// A key that is not valid in a header names that header. The value is in the
/// message so the two builds say the same thing. A real key is still masked.
#[test]
fn a_non_ascii_key_names_the_bad_header() {
    let (base, _seen) = common::serve(vec![]);
    let (code, _out, err) = common::run(&base, &["account", "add", "--key-stdin"], Some("你好\n"));
    assert_eq!(code, 8, "{err}");
    assert!(
        err.contains("invalid header 'Authorization: Bearer 你好'"),
        "{err}"
    );
}

/// `1e309` is not a balance. serde says it is out of range, and the status
/// keeps that reason instead of treating the body as an empty account.
#[test]
fn a_huge_number_in_me_is_out_of_range() {
    let body = r#"{"data":{"balance":1e309,"n":-1}}"#;
    let base = common::serve_routes(vec![
        ("/api/v1/me", 200, body.into()),
        ("/api/v1/key", 200, body.into()),
    ]);
    let (code, out, err) = common::run(&base, &["auth", "status", "--json"], None);
    assert_eq!(code, 0, "{err}{out}");
    assert!(out.contains("number out of range"), "{out}{err}");
    assert!(out.contains("\"key\": null"), "{out}");
}

/// A concrete Claude model is discovered through the gateway. A virtual preset
/// stays off; this one must be on.
#[test]
fn claude_dry_run_discovers_a_concrete_model() {
    let (base, _seen) = common::serve(vec![]);
    let (code, out, err) = common::run(
        &base,
        &["claude", "--dry-run", "--model", "z-ai/glm-4.7", "hello"],
        None,
    );
    assert_eq!(code, 0, "{err}{out}");
    assert!(
        out.contains("CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY=1"),
        "{out}{err}"
    );
}

/// A 2xx body serde cannot store is not a list. `artifact ls` prints null,
/// the same as any other body that is not JSON.
#[test]
fn artifact_list_drops_a_number_serde_cannot_store() {
    let body = r#"{"data":{"balance":1e309,"n":-1}}"#;
    let base = common::serve_routes(vec![("/api/v1/artifacts", 200, body.into())]);
    let (code, out, err) = common::run(&base, &["artifact", "ls", "--json"], None);
    assert_eq!(code, 0, "{err}{out}");
    assert!(common::data(&out).is_null(), "{out}");
}

/// A list command keeps the raw body when serde cannot store a number in it.
/// Parsing it would turn `1e309` into null and hide the text.
#[test]
fn a_list_keeps_the_raw_body_when_a_number_is_out_of_range() {
    let body = r#"{"data":{"balance":1e309,"n":-1}}"#;
    let base = common::serve_routes(vec![("/api/v1/logs", 200, body.into())]);
    let (code, out, err) = common::run(&base, &["logs", "--json"], None);
    assert_eq!(code, 0, "{err}{out}");
    assert_eq!(common::data(&out).as_str(), Some(body), "{out}");
}

/// Credits are parsed strictly. A number serde cannot store is an error, not
/// an unknown balance.
#[test]
fn a_huge_credit_balance_is_out_of_range() {
    let body = r#"{"data":{"balance":1e309,"n":-1}}"#;
    let base = common::serve_routes(vec![("/api/v1/credits", 200, body.into())]);
    let (code, _out, err) = common::run(&base, &["usage"], None);
    assert_eq!(code, 1, "{err}");
    assert!(
        err.contains("Invalid credits response: number out of range"),
        "{err}"
    );
}

/// A preset check and the MCP lookup start together. A preset the gateway
/// refuses must not skip the lookup: the cache is how the next launch knows.
#[cfg(unix)]
#[test]
fn a_refused_preset_still_reads_the_mcp_setting() {
    use std::os::unix::fs::PermissionsExt;
    let home = common::unique_temp_dir("anyr-diff-found");
    let bin = home.join("bin");
    std::fs::create_dir(&bin).unwrap();
    // The launch checks that the agent exists before it asks the gateway.
    std::fs::write(bin.join("qwen"), "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(bin.join("qwen"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let base = common::serve_routes(vec![
        ("/api/v1/mcp/config", 402, "<html>nope</html>".into()),
        ("/api/v1/presets/hello", 402, "<html>nope</html>".into()),
    ]);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_anyr"));
    cmd.env("HOME", &home)
        .env("ANYROUTER_HOME", &home)
        .env("ANYR_NO_UPDATE", "1")
        .env("ANYR_TELEMETRY", "0")
        .env("NO_COLOR", "1")
        .env("PATH", &bin)
        .env("ANYROUTER_API_KEY", common::KEY)
        .env("ANYROUTER_MANAGEMENT_KEY", "ak_difftool0123456789")
        .env_remove("ANYROUTER_BASE_URL")
        .args(["qwen", "--preset", "hello", "--base-url", &base])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let out = cmd.output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(
        err.contains("could not verify preset \"hello\" (HTTP 402)"),
        "{err}"
    );
    assert!(
        home.join("mcp-config-cache.json").is_file(),
        "mcp cache missing\n{err}"
    );
}

/// A chunked body that stops mid-stream is the server hanging up, not a vague
/// "cut off". Both chat and task say so.
#[test]
fn a_cut_stream_says_the_server_closed_the_connection() {
    use std::io::{BufRead, Read, Write};
    use std::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for _ in 0..16 {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            let _ = reader.read_line(&mut line);
            let mut len = 0usize;
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).unwrap_or(0) == 0 || header.trim().is_empty() {
                    break;
                }
                if let Some(v) = header.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
            }
            let _ = reader.read_exact(&mut vec![0u8; len]);
            let chat = line.contains("/chat/completions");
            if chat {
                let head = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(head.as_bytes());
                // A chunk, then the connection closes with no last chunk.
                let _ = stream.write_all(b"5\r\nhello\r\n");
            } else {
                let body = b"{\"data\":[]}";
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(body);
            }
            drop(stream);
        }
    });
    let base = format!("http://127.0.0.1:{port}/api");
    let closed =
        "Stream interrupted: the server closed the connection before the reply arrived. Try again.";
    let (code, _out, err) = common::run(&base, &["chat", "hello"], None);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains(closed), "{err}");
    let (code, _out, err) = common::run(
        &base,
        &[
            "task",
            "say hi",
            "--yes",
            "--plan-model",
            "z-ai/glm-4.7",
            "--do-model",
            "z-ai/glm-4.7",
        ],
        None,
    );
    assert_eq!(code, 1, "{err}");
    assert!(err.contains(closed), "{err}");
}

/// `gh issue create` can succeed and print nothing. That is not "the label was
/// refused": the issue stays labelled `captured`, and `gh` is not run again.
#[cfg(unix)]
#[test]
fn report_keeps_the_label_when_gh_prints_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let home = common::unique_temp_dir("anyr-diff-found");
    let bin = home.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = home.join("gh-args");
    std::fs::write(
        bin.join("gh"),
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" >> {}\necho --- >> {}\nexit 0\n",
            log.display(),
            log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(bin.join("gh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_anyr"));
    cmd.env("HOME", &home)
        .env("ANYROUTER_HOME", &home)
        .env("ANYR_NO_UPDATE", "1")
        .env("ANYR_TELEMETRY", "0")
        .env("NO_COLOR", "1")
        .env("PATH", &bin)
        .env_remove("ANYROUTER_API_KEY")
        .args(["report", "--file", "--yes", "--title", "hello"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let out = cmd.output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{err}");
    let text = std::fs::read_to_string(&log).unwrap_or_default();
    assert_eq!(text.matches("create").count(), 1, "{text}");
    assert!(text.contains("--label\ncaptured\n"), "{text}");
}

/// A credits refusal does not cancel the lookups that started with it. The MCP
/// cache and the model request still happen, and the command still says the
/// agent was not started.
#[cfg(unix)]
#[test]
fn a_refused_probe_still_reads_mcp_and_the_model() {
    use std::os::unix::fs::PermissionsExt;
    let home = common::unique_temp_dir("anyr-diff-found");
    let bin = home.join("bin");
    std::fs::create_dir(&bin).unwrap();
    std::fs::write(bin.join("grok"), "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(bin.join("grok"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let (base, hits) = common::serve_scripted(vec![
        (
            "/api/v1/chat/completions",
            vec![(402, r#"{"error":{"message":"nope"}}"#.into())],
        ),
        (
            "/api/v1/mcp/config",
            vec![(402, "<html>nope</html>".into())],
        ),
        (
            "/api/v1/models/z-ai/glm-4.7",
            vec![(402, r#"{"error":{"message":"nope"}}"#.into())],
        ),
    ]);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_anyr"));
    cmd.env("HOME", &home)
        .env("ANYROUTER_HOME", &home)
        .env("ANYR_NO_UPDATE", "1")
        .env("ANYR_TELEMETRY", "0")
        .env("NO_COLOR", "1")
        .env("PATH", &bin)
        .env("ANYROUTER_API_KEY", common::KEY)
        .env_remove("ANYROUTER_BASE_URL")
        .args(["grok", "--model", "z-ai/glm-4.7", "--base-url", &base])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let out = cmd.output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(4), "{err}");
    assert!(err.contains("was not started"), "{err}");
    assert!(
        home.join("mcp-config-cache.json").is_file(),
        "mcp cache missing\n{err}"
    );
    let got = hits.lock().unwrap().clone();
    assert!(got.keys().any(|k| k.contains("mcp/config")), "{got:?}");
    assert!(got.keys().any(|k| k.contains("/models/")), "{got:?}");
    assert!(
        got.keys().any(|k| k.contains("chat/completions")),
        "{got:?}"
    );
}
