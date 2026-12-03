//! Account and credits loading against a gateway that answers 503 once, or
//! twice: one retry for reads, none for writes, a human message at the end and
//! never an exit-code tag in anything printed.

use std::process::{Command, Stdio};

mod common;
use common::{serve_scripted, Hits};

const KEY: &str = "sk-ar-v1-loadtest0123456789";
const ME: &str = r#"{"email":"me@example.com","username":"duyet","balance":24.1}"#;
const KEY_INFO: &str = r#"{"data":{"name":"laptop","is_free_tier":false}}"#;
const BUSY: &str = r#"{"error":{"message":"upstream unavailable"}}"#;

fn hits(h: &Hits, path: &str) -> usize {
    h.lock().unwrap().get(path).copied().unwrap_or(0)
}

/// `anyr <args>` with its own home, so no saved identity leaks between tests.
fn run(home: &std::path::Path, base: &str, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_anyr"))
        .env("ANYR_NO_UPDATE", "1")
        .env("ANYR_NO_CATALOG", "1")
        .env("ANYR_TELEMETRY", "0")
        .env("NO_COLOR", "1")
        .env("ANYROUTER_API_KEY", KEY)
        .env("ANYROUTER_HOME", home)
        .args(args)
        .args(["--base-url", base])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn home() -> std::path::PathBuf {
    common::unique_temp_dir("anyr-account-load")
}

#[test]
fn whoami_shows_the_account_after_one_503() {
    let (base, seen) = serve_scripted(vec![
        ("/api/v1/me", vec![(503, BUSY.into()), (200, ME.into())]),
        ("/api/v1/key", vec![(200, KEY_INFO.into())]),
    ]);
    let (code, out, err) = run(&home(), &base, &["whoami"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("me@example.com"), "{out}");
    assert!(out.contains("$24.10"), "{out}");
    assert_eq!(hits(&seen, "/api/v1/me"), 2, "one retry, no more");
}

#[test]
fn two_503s_make_one_retry_then_the_busy_message_without_tag_bytes() {
    let (base, seen) = serve_scripted(vec![
        ("/api/v1/me", vec![(503, BUSY.into())]),
        ("/api/v1/key", vec![(200, KEY_INFO.into())]),
    ]);
    let (code, out, err) = run(&home(), &base, &["whoami", "--verbose"]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(hits(&seen, "/api/v1/me"), 2, "one retry, not a loop");
    assert!(
        err.contains("account lookup: AnyRouter is busy right now (HTTP 503)."),
        "{err}"
    );
    assert!(out.contains("unavailable (HTTP 503)"), "{out}");
    assert!(!format!("{out}{err}").contains('\u{1}'), "{out}{err}");
}

#[test]
fn usage_retries_a_503_and_then_prints_the_balance() {
    let (base, seen) = serve_scripted(vec![(
        "/api/v1/credits",
        vec![
            (503, BUSY.into()),
            (
                200,
                r#"{"data":{"balance":9.5,"total_credits":10,"total_usage":0.5}}"#.into(),
            ),
        ],
    )]);
    let (code, out, err) = run(&home(), &base, &["usage", "--json"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("9.5"), "{out}");
    assert_eq!(hits(&seen, "/api/v1/credits"), 2);
}

#[test]
fn usage_that_stays_503_says_busy_and_exits_1_with_no_tag_bytes() {
    let (base, seen) = serve_scripted(vec![("/api/v1/credits", vec![(503, BUSY.into())])]);
    let (code, out, err) = run(&home(), &base, &["usage"]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(
        err.contains("AnyRouter is busy right now (HTTP 503)."),
        "{err}"
    );
    assert!(!format!("{out}{err}").contains('\u{1}'), "{out}{err}");
    assert!(!err.contains("1Could"), "a stray exit code in front: {err}");
    assert_eq!(hits(&seen, "/api/v1/credits"), 2);
}

#[test]
fn a_write_is_never_retried() {
    // WHY: a second POST could create a second key.
    let (base, seen) = serve_scripted(vec![("/api/v1/keys", vec![(503, BUSY.into())])]);
    let (code, _, err) = run(&home(), &base, &["api", "keys", "create", "ci-bot"]);
    assert_ne!(code, 0, "{err}");
    assert_eq!(hits(&seen, "/api/v1/keys"), 1);
}

#[test]
fn a_raw_api_read_is_not_retried_either() {
    // WHY: `anyr api` shows the gateway's own answer, 503 included.
    let (base, seen) = serve_scripted(vec![("/api/v1/keys", vec![(503, BUSY.into())])]);
    let (_, _, _) = run(&home(), &base, &["api", "keys", "list"]);
    assert_eq!(hits(&seen, "/api/v1/keys"), 1);
}

#[test]
fn a_down_gateway_still_names_the_account_from_the_identity_cache() {
    let home = home();
    let (base, _) = serve_scripted(vec![
        ("/api/v1/me", vec![(200, ME.into())]),
        ("/api/v1/key", vec![(200, KEY_INFO.into())]),
    ]);
    let (code, out, err) = run(&home, &base, &["whoami"]);
    assert_eq!(code, 0, "{out}{err}");
    // Port 9 refuses at once: the gateway is down.
    let (code, out, err) = run(&home, "http://127.0.0.1:9/api", &["whoami"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("me@example.com"), "{out}");
    assert!(out.contains("laptop"), "the key's name: {out}");
    let saved = std::fs::read_to_string(home.join("identity-cache.json")).unwrap();
    assert!(!saved.contains(KEY), "the cache holds no key: {saved}");
    assert!(!out.contains(KEY), "{out}");
}
