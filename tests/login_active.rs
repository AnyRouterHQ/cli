//! `anyr login --profile X` makes X the active account, even when an agent is
//! bound to X. Only a sign-in the launcher starts for a bound agent keeps the
//! active account (unit tests in `src/cmd/login.rs`).

use std::process::Command;

mod common;

use common::{serve_routes, unique_temp_dir, KEY};

#[test]
fn login_profile_makes_that_account_active_even_when_an_agent_is_bound_to_it() {
    // WHY: with claude bound to work, `anyr login --profile work` left
    // active_profile on default and printed nothing about it, so the next
    // `anyr usage` still ran as the other account.
    let home = unique_temp_dir("anyr-login-active");
    let dir = home.join(".anyrouter");
    std::fs::create_dir_all(&dir).unwrap();
    let base = serve_routes(vec![(
        "/api/v1/credits",
        200,
        r#"{"data":{"total_credits":10,"total_usage":1}}"#.into(),
    )]);
    std::fs::write(
        dir.join("config.yaml"),
        format!(
            "active_profile: default\nprofiles:\n  default:\n    api_key: sk-ar-v1-other0123456789abcd\n    base_url: {base}\nagents:\n  claude:\n    profile: work\n"
        ),
    )
    .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_anyr"))
        .env_remove("ANYROUTER_API_KEY")
        .env_remove("ANYROUTER_PROFILE")
        .env("ANYROUTER_HOME", &dir)
        .env("HOME", &*home)
        .env("ANYR_NO_UPDATE", "1")
        .env("NO_COLOR", "1")
        .args([
            "login",
            "--profile",
            "work",
            "--key-stdin",
            "--base-url",
            &base,
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    std::io::Write::write_all(
        &mut child.stdin.take().unwrap(),
        format!("{KEY}\n").as_bytes(),
    )
    .unwrap();
    let out = child.wait_with_output().unwrap();
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{said}");
    let cfg = std::fs::read_to_string(dir.join("config.yaml")).unwrap();
    assert!(cfg.contains("active_profile: work"), "{cfg}");
}
