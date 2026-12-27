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
