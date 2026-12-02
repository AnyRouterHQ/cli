//! A config.yaml that does not parse is never treated as empty, and what
//! the new base URL override does. Every gateway here is a local fake.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const KEY: &str = "sk-ar-v1-safetytest0123456789";
const DEAD: &str = "http://127.0.0.1:1/api";

fn home(tag: &str, config: &str) -> PathBuf {
    let dir = common::unique_temp_dir(&format!("anyr-safety-{tag}"));
    std::fs::write(dir.join("config.yaml"), config).unwrap();
    dir
}

fn anyr(home: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_anyr"))
        .env("ANYROUTER_HOME", home)
        .env("ANYR_NO_UPDATE", "1")
        .env("ANYR_NO_CATALOG", "1")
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

fn config_of(base: &str) -> String {
    format!(
        "active_profile: default\nprofiles:\n  default:\n    api_key: {KEY}\n    base_url: {base}\n    relay_token: rk_default-device\n    relay_device_id: dev_1\n    default_model: z/glm\n"
    )
}

/// What an editor that mangles the file leaves behind.
fn broken(base: &str) -> String {
    format!("{}profiles: [\n", config_of(base))
}

#[test]
fn config_set_refuses_a_file_that_does_not_parse_and_leaves_it_alone() {
    let before = broken(DEAD);
    let h = home("set", &before);
    let out = anyr(
        &h,
        &["config", "set", "launcher.opencode.model", "z/glm"],
        &[],
    );
    assert_ne!(out.status.code(), Some(0), "{}", text(&out));
    let said = text(&out);
    assert!(
        said.contains("config.yaml") && said.contains("line 9"),
        "{said}"
    );
    assert_eq!(
        std::fs::read_to_string(h.join("config.yaml")).unwrap(),
        before
    );
}

#[test]
fn the_menu_listing_names_the_broken_file_instead_of_saying_signed_out() {
    let h = home("menu", &broken(DEAD));
    let out = anyr(&h, &["menu"], &[]);
    let said = text(&out);
    assert!(said.contains("config.yaml: line 9"), "{said}");
}

#[test]
fn login_over_a_broken_file_asks_no_gateway_and_writes_nothing() {
    // WHY: the old fallback took the production URL and replaced the file.
    let (base, seen) = common::serve(vec![(200, "{}".into())]);
    let before = broken(DEAD);
    let h = home("login", &before);
    let out = anyr(&h, &["login", "--key", KEY, "--base-url", &base], &[]);
    assert_ne!(out.status.code(), Some(0), "{}", text(&out));
    assert!(text(&out).contains("line 9"), "{}", text(&out));
    assert!(seen.try_recv().is_err(), "the key went to a gateway");
    assert_eq!(
        std::fs::read_to_string(h.join("config.yaml")).unwrap(),
        before
    );
}

#[test]
fn a_new_account_starts_without_the_active_accounts_relay_token() {
    let (base, _seen) = common::serve(vec![(200, "{}".into())]);
    let h = home("b2", &config_of(&base));
    let out = anyr(
        &h,
        &[
            "login",
            "--profile",
            "work2",
            "--key",
            "sk-ar-v1-second0123456789",
            "--base-url",
            &base,
        ],
        &[],
    );
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let saved = std::fs::read_to_string(h.join("config.yaml")).unwrap();
    let (default, work2) = saved.split_once("  work2:").expect("work2 saved");
    assert!(default.contains("rk_default-device"), "{saved}");
    assert!(!work2.contains("rk_"), "{saved}");
    assert!(!work2.contains("relay_device_id"), "{saved}");
}
