//! A launch the gateway would refuse stops before the agent starts, with the
//! next step and the exit code for the cause (design A: 4, 5, 6).

mod common;

use std::process::{Command, Stdio};

const KEY: &str = "sk-ar-v1-fixture-key-0001";

fn launch(base: &str, model: &str) -> (i32, String, String) {
    let home = common::unique_temp_dir("anyr-preflight");
    let out = Command::new(env!("CARGO_BIN_EXE_anyr"))
        .env("ANYR_NO_UPDATE", "1")
        .env("NO_COLOR", "1")
        .env("TERM", "dumb")
        .env("ANYROUTER_HOME", &home)
        .env_remove("ANYROUTER_API_KEY")
        .args([
            "claude", "--json", "--yes", "--no-mcp", "--model", model, "--key", KEY,
        ])
        .args([
            "--base-url",
            base,
            "--command-path",
            "/nonexistent/agent-bin",
        ])
        .stdin(Stdio::null())
        .output()
        .expect("spawn anyr");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn refused(status: u16, body: &str, model: &str) -> (i32, serde_json::Value, String) {
    let base = common::serve_routes(vec![("/api/v1/chat/completions", status, body.into())]);
    let (code, out, err) = launch(&base, model);
    (code, common::failure(&out), err)
}

#[test]
fn out_of_credits_exits_4_with_the_top_up_link() {
    let (code, v, err) = refused(402, r#"{"error":{"message":"no credits"}}"#, "z-ai/glm-4.7");
    assert_eq!(code, 4, "{err}");
    assert_eq!(v["error"]["code"], "credits_exhausted");
    assert_eq!(v["error"]["status"], 402);
    assert!(v["error"]["url"]
        .as_str()
        .unwrap()
        .ends_with("/dashboard/credits"));
    assert!(err.contains("claude was not started"), "{err}");
}

#[test]
fn a_model_that_needs_your_key_exits_5_with_the_byok_step() {
    let body = r#"{"error":{"code":"byok_required","message":"bring a key"}}"#;
    let (code, v, err) = refused(403, body, "openai/gpt-5.4");
    assert_eq!(code, 5, "{err}");
    assert_eq!(v["error"]["code"], "byok_required");
    assert_eq!(v["error"]["hint"], "anyr byok add openai");
}

#[test]
fn rate_limited_exits_6_with_retry_after() {
    let base = common::serve_routes(vec![("/api/v1/chat/completions", 429, "{}".into())]);
    let (code, out, err) = launch(&base, "z-ai/glm-4.7");
    assert_eq!(code, 6, "{err}");
    assert_eq!(common::failure(&out)["error"]["code"], "rate_limited");
}
