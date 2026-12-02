//! The on-device Apple model runs only in `anyr chat`. A launched agent that
//! inherits it as the saved default falls back to anyrouter/auto with a
//! notice; asking for it by name on a launch is a usage error (exit 2).

mod common;

use std::process::{Command, Stdio};

const KEY: &str = "sk-ar-v1-fixture-key-0001";
const SENTENCE: &str =
    "apple/foundation-model runs only in anyr chat; launching claude with anyrouter/auto";

fn anyr(home: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_anyr"))
        .env("ANYR_NO_UPDATE", "1")
        .env("ANYR_NO_CATALOG", "1")
        .env("NO_COLOR", "1")
        .env("TERM", "dumb")
        .env("ANYROUTER_HOME", home)
        .env_remove("ANYROUTER_API_KEY")
        .args(args)
        .args([
            "--yes",
            "--no-mcp",
            "--key",
            KEY,
            "--command-path",
            "/nonexistent/agent-bin",
        ])
        .stdin(Stdio::null())
        .output()
        .expect("spawn anyr")
}

#[test]
fn inherited_apple_default_launches_with_auto_and_a_notice() {
    let home = common::unique_temp_dir("anyr-apple-inherit");
    std::fs::write(
        home.join("config.yaml"),
        "active_profile: default\nprofiles:\n  default:\n    api_key: sk-ar-v1-fixture-key-0001\n    default_model: apple/foundation-model\n",
    )
    .unwrap();
    let out = anyr(&home, &["claude", "--json", "--dry-run"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    let v: serde_json::Value =
        serde_json::from_str(String::from_utf8_lossy(&out.stdout).trim()).expect("json");
    assert_eq!(v["model"], "anyrouter/auto");
    assert_eq!(v["notice"], SENTENCE);
    assert_eq!(stderr.matches(SENTENCE).count(), 1, "{stderr}");
    assert!(!String::from_utf8_lossy(&out.stdout).contains("foundation-model\","));
}

#[test]
fn explicit_apple_model_on_a_launch_exits_2() {
    let home = common::unique_temp_dir("anyr-apple-explicit");
    let out = anyr(
        &home,
        &["claude", "--dry-run", "--model", "apple/foundation-model"],
    );
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains(SENTENCE));
}
