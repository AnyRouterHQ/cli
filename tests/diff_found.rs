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
