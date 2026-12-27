//! `anyr opencode` must reach the AnyRouter provider on both OpenCode 1.x and 2.x.
//!
//! The fake `opencode` mimics the one behaviour that differs: 2.x sends `run`
//! and the TUI to a background service started earlier with its own
//! environment, so the injected `OPENCODE_CONFIG_CONTENT` is ignored unless
//! `--standalone` is passed. 1.x has no service and rejects `--standalone`.

mod common;
use common::{serve, KEY};
use std::process::{Command, Stdio};
use std::time::Duration;

fn fake_opencode(dir: &std::path::Path) -> std::path::PathBuf {
    common::install_agent(dir, "fake-opencode", "mode opencode\n")
}

fn run_opencode(
    version: &str,
    tag: &str,
) -> (i32, String, std::sync::mpsc::Receiver<common::Seen>) {
    run_opencode_args(version, tag, &["--", "run", "say hi"])
}

fn run_opencode_args(
    version: &str,
    tag: &str,
    tail: &[&str],
) -> (i32, String, std::sync::mpsc::Receiver<common::Seen>) {
    let (base, rx) = serve(vec![(200, "{}".into())]);
    let dir = common::unique_temp_dir(&format!("anyr-opencode-{tag}"));
    std::fs::create_dir_all(&dir).unwrap();
    let script = fake_opencode(&dir);
    let out = Command::new(env!("CARGO_BIN_EXE_anyr"))
        .env("ANYR_NO_UPDATE", "1")
        .env("ANYR_NO_CATALOG", "1")
        .env("NO_COLOR", "1")
        .env("ANYROUTER_HOME", &dir)
        .env("ANYROUTER_OPENCODE_PATH", &script)
        .env("FAKE_OC_VERSION", version)
        .args(["opencode", "--base-url", &base, "--key", KEY])
        .args(["--model", "deepseek/deepseek-v4-flash", "--yes", "--no-mcp"])
        .args(tail)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    (out.status.code().unwrap_or(-1), err, rx)
}

fn assert_hits_anyrouter(version: &str, tag: &str) {
    let (code, err, rx) = run_opencode(version, tag);
    assert_eq!(code, 0, "{err}");
    let seen = rx.recv_timeout(Duration::from_secs(5)).expect(&err);
    assert_eq!(seen.method, "POST");
    assert!(seen.path.ends_with("/chat/completions"), "{}", seen.path);
    assert_eq!(seen.auth, format!("Bearer {KEY}"));
}

#[test]
fn opencode_2_tui_launch_passes_no_root_model_flag() {
    // WHY: 2.4's TUI exits on `--model`, so a plain `anyr opencode` never
    // opened and no agent or skill could be listed. The model comes from the
    // injected config instead.
    let (code, err, rx) = run_opencode_args("opencode v2.4.4", "v2-tui", &[]);
    assert_eq!(code, 0, "{err}");
    rx.recv_timeout(Duration::from_secs(5)).expect(&err);
}

#[test]
fn opencode_2_run_reaches_the_anyrouter_provider() {
    assert_hits_anyrouter("opencode v2.0.24", "v2");
}

#[test]
fn opencode_1_run_reaches_the_anyrouter_provider() {
    assert_hits_anyrouter("1.4.3", "v1");
}

#[allow(dead_code)] // called by the integration test harness; clippy doesn't model it
fn dry_run_args(version: &str, tag: &str) -> String {
    let dir = common::unique_temp_dir(&format!("anyr-opencode-dry-{tag}"));
    std::fs::create_dir_all(&dir).unwrap();
    let script = fake_opencode(&dir);
    let out = Command::new(env!("CARGO_BIN_EXE_anyr"))
        .env("ANYR_NO_UPDATE", "1")
        .env("ANYR_NO_CATALOG", "1")
        .env("NO_COLOR", "1")
        .env("ANYROUTER_HOME", &dir)
        .env("ANYROUTER_OPENCODE_PATH", &script)
        .env("FAKE_OC_VERSION", version)
        .args([
            "opencode",
            "--base-url",
            "http://127.0.0.1:1/api",
            "--key",
            KEY,
        ])
        .args([
            "--model",
            "deepseek/deepseek-v4-flash",
            "--yes",
            "--dry-run",
            "--",
            "run",
            "hi",
        ])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn dry_run_shows_standalone_for_opencode_2_only() {
    let out = dry_run_args("opencode v2.0.24", "v2");
    assert!(
        out.contains(
            r#"args: ["run","--standalone","--model","anyrouter/deepseek/deepseek-v4-flash","hi"]"#
        ),
        "unexpected args:\n{out}"
    );
    let v1 = dry_run_args("1.4.3", "v1");
    // v1 keeps --model ahead of `run` like v2, but without --standalone.
    assert!(
        v1.contains(r#"args: ["--model","anyrouter/deepseek/deepseek-v4-flash","run","hi"]"#),
        "unexpected v1 args:\n{v1}"
    );
}

fn dry_run_auto(tag: &str) -> String {
    let dir = common::unique_temp_dir(&format!("anyr-opencode-auto-{tag}"));
    std::fs::create_dir_all(&dir).unwrap();
    let script = fake_opencode(&dir);
    let out = Command::new(env!("CARGO_BIN_EXE_anyr"))
        .env("ANYR_NO_UPDATE", "1")
        .env("ANYR_NO_CATALOG", "1")
        .env("NO_COLOR", "1")
        .env("ANYROUTER_HOME", &dir)
        .env("ANYROUTER_OPENCODE_PATH", &script)
        .env("FAKE_OC_VERSION", "opencode v2.0.24")
        .args([
            "opencode",
            "--base-url",
            "http://127.0.0.1:1/api",
            "--key",
            KEY,
            "--model",
            "auto",
            "--yes",
            "--dry-run",
            "--",
            "run",
            "hi",
        ])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn auto_registers_an_anyrouter_model_and_sets_the_session_model() {
    // WHY #230: --model auto left models empty and no top-level model.
    let out = dry_run_auto("auto");
    assert!(out.contains("anyrouter/anyrouter/auto"), "{out}");
    assert!(out.contains("anyrouter/auto"), "{out}");
}
