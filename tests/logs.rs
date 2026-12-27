//! `anyr logs` against a local scripted server.

mod common;
use common::{run, serve, KEY};
use std::time::Duration;

const BODY: &str = r#"{"data":[
 {"created_at":"2026-10-24T01:51:16Z","model":"z-ai/glm-4.7","provider_id":"nvidia","status":"error","error_code":"upstream_429","input_tokens":10,"output_tokens":0,"cost_usd":0,"latency_ms":120}
]}"#;

#[test]
fn query_string_carries_limit_model_and_status_ok_as_success() {
    let (base, rx) = serve(vec![(200, BODY.into())]);
    let (code, out, err) = run(
        &base,
        &[
            "logs",
            "--limit",
            "5",
            "--model",
            "z-ai/glm-4.7",
            "--status",
            "ok",
        ],
        None,
    );
    assert_eq!(code, 0, "{out}{err}");
    let seen = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(seen.method, "GET");
    assert_eq!(
        seen.path,
        "/api/v1/logs?limit=5&model=z-ai/glm-4.7&status=success"
    );
    assert_eq!(seen.auth, format!("Bearer {KEY}"));
    assert!(out.contains("error (upstream_429)"), "{out}");
}

#[test]
fn json_prints_the_raw_body() {
    let (base, _rx) = serve(vec![(200, BODY.into())]);
    let (code, out, _) = run(&base, &["logs", "--json", "--status", "error"], None);
    assert_eq!(code, 0);
    let v: serde_json::Value = common::data(&out);
    assert_eq!(v["data"].as_array().unwrap().len(), 1);
}

#[test]
fn limit_out_of_range_is_a_usage_error_and_sends_nothing() {
    let (base, rx) = serve(vec![(200, BODY.into())]);
    let (code, _, err) = run(&base, &["logs", "--limit", "500"], None);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("--limit"), "{err}");
    assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
}

#[test]
fn id_and_sessions_hit_their_routes() {
    let (base, rx) = serve(vec![
        (200, r#"{"data":{"id":"req_1","model":"a/b"}}"#.into()),
        (200, r#"{"data":[]}"#.into()),
    ]);
    let (code, out, _) = run(&base, &["logs", "req_1", "--json"], None);
    assert_eq!(code, 0);
    assert!(out.contains("req_1"));
    assert_eq!(rx.recv().unwrap().path, "/api/v1/logs/req_1");
    let (code, _, _) = run(&base, &["logs", "sessions", "--limit", "3"], None);
    assert_eq!(code, 0);
    assert_eq!(rx.recv().unwrap().path, "/api/v1/logs/sessions?limit=3");
}

#[test]
fn scope_error_exits_3_with_error_prefix() {
    let (base, _rx) = serve(vec![(403, r#"{"error":{"message":"forbidden"}}"#.into())]);
    let (code, _, err) = run(&base, &["logs"], None);
    assert_eq!(code, 3, "{err}");
    assert!(err.starts_with("error:"), "{err}");
}

/// One request is fetched by id; a filter or a limit there changes nothing, so
/// accepting it would mislead.
#[test]
fn one_request_rejects_the_list_flags() {
    for flag in [["--limit", "5"], ["--model", "a/b"], ["--status", "error"]] {
        let (base, rx) = serve(vec![(200, r#"{"data":{}}"#.into())]);
        let (code, _, err) = run(&base, &["logs", "req_1", flag[0], flag[1]], None);
        assert_eq!(code, 2, "{err}");
        assert!(err.contains(flag[0]), "{err}");
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
    }
}

#[test]
fn api_logs_rejects_the_flags_its_route_does_not_take() {
    let sessions: &[&str] = &["api", "logs", "sessions"];
    let get: &[&str] = &["api", "logs", "get", "req_1"];
    let cases = [
        (sessions, "--status", "error"),
        (sessions, "--model", "a/b"),
        (sessions, "--type", "usage"),
        (sessions, "--name", "n"),
        (sessions, "--data", "{}"),
        (sessions, "--method", "POST"),
        (sessions, "--idempotency-key", "k"),
        (get, "--limit", "5"),
        (get, "--model", "a/b"),
        (get, "--status", "error"),
    ];
    for (command, flag, value) in cases {
        let (base, rx) = serve(vec![(200, r#"{"data":[]}"#.into())]);
        let mut args = command.to_vec();
        args.extend([flag, value]);
        let (code, _, err) = run(&base, &args, None);
        assert_eq!(code, 2, "{args:?}: {err}");
        assert!(err.contains(flag), "{args:?}: {err}");
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
    }
}

/// The sessions route filters by date only; a dropped filter would read as
/// "these are the failing sessions".
#[test]
fn sessions_rejects_the_filters_its_route_does_not_take() {
    for flag in [["--status", "error"], ["--model", "a/b"]] {
        let (base, rx) = serve(vec![(200, r#"{"data":[]}"#.into())]);
        let (code, _, err) = run(&base, &["logs", "sessions", flag[0], flag[1]], None);
        assert_eq!(code, 2, "{err}");
        assert!(err.contains(flag[0]), "{err}");
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
    }
}
