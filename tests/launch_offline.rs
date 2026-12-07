//! A launch against a gateway that does not answer starts the agent with what
//! is known, says what it skipped, and never waits on a lookup's connect.
#![cfg(unix)]

mod common;
use common::{hung_gateway, unique_temp_dir, KEY};
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Nothing routes to this address, so a connect to it hangs until its timeout.
/// A machine that rejects it at once still reaches the same notices.
const BLACKHOLE: &str = "http://10.255.255.1/api";

struct Launch {
    code: Option<i32>,
    stdout: String,
    stderr: String,
    took: Duration,
}

/// `anyr claude <args>` with `base` in the profile and a stand-in agent.
fn claude(base: &str, args: &[&str]) -> Launch {
    let home = unique_temp_dir("anyr-offline");
    let bin = home.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let agent = bin.join("claude");
    std::fs::write(&agent, "#!/bin/sh\necho AGENT-STARTED\n").unwrap();
    std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
    let config = home.join(".anyrouter");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("config.yaml"),
        format!("active_profile: default\nprofiles:\n  default:\n    api_key: {KEY}\n    base_url: {base}\n"),
    )
    .unwrap();
    let started = Instant::now();
    let out = Command::new(env!("CARGO_BIN_EXE_anyr"))
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env("HOME", &home)
        .env("ANYROUTER_HOME", &config)
        .env("ANYR_NO_UPDATE", "1")
        .env("NO_COLOR", "1")
        .env("TERM", "dumb")
        .arg("claude")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("run anyr");
    let _ = std::fs::remove_dir_all(&home);
    Launch {
        code: out.status.code(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        took: started.elapsed(),
    }
}

#[test]
fn a_blackholed_gateway_does_not_hold_the_agent_for_a_connect_timeout() {
    let got = claude(BLACKHOLE, &[]);
    assert_eq!(got.code, Some(0), "{}{}", got.stdout, got.stderr);
    assert!(got.stdout.contains("AGENT-STARTED"), "{}", got.stdout);
    // The connect used to run to its own 30 s, past the lookup's 2.5 s limit.
    assert!(
        got.took < Duration::from_secs(12),
        "the agent started after {:?}",
        got.took
    );
}

#[test]
fn a_launch_says_when_it_went_ahead_without_the_mcp_lookup() {
    let got = claude(&hung_gateway(), &[]);
    assert_eq!(got.code, Some(0), "{}{}", got.stdout, got.stderr);
    assert!(got.stdout.contains("AGENT-STARTED"), "{}", got.stdout);
    assert!(
        got.stderr.contains("could not read the MCP setting")
            && got.stderr.contains("launching without MCP"),
        "{}",
        got.stderr
    );
    assert!(got.took < Duration::from_secs(12), "{:?}", got.took);
}

#[test]
fn a_cold_launch_on_a_dead_network_waits_one_short_deadline() {
    // WHY: the first launch with no cache and no network held the agent for
    // 2.5 s (the MCP lookup's cap) although the catalog gave up at 1.5 s.
    let got = claude(&hung_gateway(), &[]);
    assert_eq!(got.code, Some(0), "{}{}", got.stdout, got.stderr);
    assert!(
        got.took < Duration::from_millis(2200),
        "the agent started after {:?}",
        got.took
    );
}

#[test]
fn a_launch_says_when_it_went_ahead_without_the_model_catalog() {
    let got = claude(&hung_gateway(), &["--model", "openai/gpt-5"]);
    assert_eq!(got.code, Some(0), "{}{}", got.stdout, got.stderr);
    assert!(got.stdout.contains("AGENT-STARTED"), "{}", got.stdout);
    assert!(
        got.stderr
            .contains("model lookup for openai/gpt-5 did not answer in time"),
        "{}",
        got.stderr
    );
    assert!(got.took < Duration::from_secs(12), "{:?}", got.took);
}

#[test]
fn a_preset_check_that_gets_no_answer_launches_anyway_and_says_so() {
    let got = claude(&hung_gateway(), &["--preset", "fast"]);
    assert_eq!(got.code, Some(0), "{}{}", got.stdout, got.stderr);
    assert!(got.stdout.contains("AGENT-STARTED"), "{}", got.stdout);
    assert!(
        got.stderr.contains("could not check preset \"fast\"")
            && got.stderr.contains("launching anyway"),
        "{}",
        got.stderr
    );
    assert!(got.took < Duration::from_secs(12), "{:?}", got.took);
}
