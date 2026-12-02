//! `ANYROUTER_BASE_URL` picks the gateway. Every gateway here is a local fake.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const KEY: &str = "sk-ar-v1-safetytest0123456789";
const DEAD: &str = "http://127.0.0.1:1/api";

fn home(config: &str) -> PathBuf {
    let dir = common::unique_temp_dir("anyr-base-url");
    std::fs::write(dir.join("config.yaml"), config).unwrap();
    dir
}

fn anyr(home: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_anyr"))
        .env("ANYROUTER_HOME", home)
        .env("ANYR_NO_UPDATE", "1")
        .env("NO_COLOR", "1")
        .env_remove("ANYROUTER_API_KEY")
        .env_remove("ANYROUTER_BASE_URL")
        .envs(envs.iter().copied())
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

#[test]
fn anyrouter_base_url_picks_the_gateway_below_the_flag_and_above_the_account() {
    // The account points at a dead port: only the override can succeed.
    let (base, seen) = common::serve(vec![(200, "{}".into())]);
    let h = home(&format!("active_profile: default\nprofiles:\n  default:\n    api_key: {KEY}\n    base_url: {DEAD}\n"));
    // anyr exports the variable to some agents as `<base>/v1`; both forms work.
    let with_v1 = format!("{base}/v1/");
    let out = anyr(
        &h,
        &["login", "--key", KEY],
        &[("ANYROUTER_BASE_URL", &with_v1)],
    );
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert_eq!(seen.try_recv().unwrap().path, "/api/v1/credits");

    // The flag beats the variable.
    let (flag_base, flag_seen) = common::serve(vec![(200, "{}".into())]);
    let out = anyr(
        &h,
        &["login", "--key", KEY, "--base-url", &flag_base],
        &[("ANYROUTER_BASE_URL", DEAD)],
    );
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert!(flag_seen.try_recv().is_ok());
}
