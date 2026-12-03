//! `anyr extract` against a local scripted server.

mod common;
use common::{run, serve};
use serde_json::{json, Value};

fn reply(content: &str) -> String {
    json!({"choices": [{"message": {"content": content}}]}).to_string()
}

/// A file path that stays valid while the guard lives.
struct Fixture {
    path: String,
    _dir: common::TempDir,
}

impl AsRef<std::path::Path> for Fixture {
    fn as_ref(&self) -> &std::path::Path {
        self.path.as_ref()
    }
}

impl std::ops::Deref for Fixture {
    type Target = String;
    fn deref(&self) -> &String {
        &self.path
    }
}

fn file(name: &str, text: &str) -> Fixture {
    let dir = common::unique_temp_dir("anyr-extract");
    let f = dir.join(name);
    std::fs::write(&f, text).unwrap();
    Fixture {
        path: f.to_str().unwrap().to_string(),
        _dir: dir,
    }
}

#[test]
fn one_file_prints_its_object_and_sends_the_text_with_the_schema() {
    let path = file("inv.txt", "ACME total 41.50 on 2026-11-02");
    let (base, rx) = serve(vec![(200, reply(r#"{"vendor":"ACME","total":"41.50"}"#))]);
    let (code, out, err) = run(&base, &["extract", &path, "--fields", "vendor,total"], None);
    assert_eq!(code, 0, "{out}{err}");
    let got: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(got, json!({"vendor": "ACME", "total": "41.50"}));
    let seen = rx.recv().unwrap();
    assert_eq!(seen.path, "/api/v1/chat/completions");
    let body: Value = serde_json::from_str(&seen.body).unwrap();
    assert_eq!(
        body["messages"][1]["content"],
        "ACME total 41.50 on 2026-11-02"
    );
    assert_eq!(body["response_format"]["type"], "json_schema");
    assert_eq!(
        body["response_format"]["json_schema"]["schema"]["required"],
        json!(["vendor", "total"])
    );
}

#[test]
fn several_files_print_one_object_keyed_by_path_in_one_request_each() {
    let (a, b) = (file("a.txt", "A"), file("b.txt", "B"));
    let (base, rx) = serve(vec![(200, reply(r#"{"n":1}"#)), (200, reply(r#"{"n":2}"#))]);
    let (code, out, err) = run(&base, &["extract", &a, &b], None);
    assert_eq!(code, 0, "{err}");
    let got: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(got[a.as_str()]["n"], 1);
    assert_eq!(got[b.as_str()]["n"], 2);
    assert!(rx.recv().unwrap().body.contains("\"json_object\""));
}

#[test]
fn a_missing_file_fails_before_any_request_and_names_it() {
    let good = file("ok.txt", "x");
    let (base, rx) = serve(vec![(200, reply("{}"))]);
    let (code, _, err) = run(&base, &["extract", &good, "/no/such/file.txt"], None);
    assert_ne!(code, 0);
    assert!(err.contains("/no/such/file.txt"), "{err}");
    assert!(
        rx.recv_timeout(std::time::Duration::from_millis(300))
            .is_err(),
        "no request may be sent"
    );
}

#[test]
fn a_reply_that_is_not_json_names_the_file() {
    let path = file("bad.txt", "x");
    let (base, _rx) = serve(vec![(200, reply("I could not find anything"))]);
    let (code, _, err) = run(&base, &["extract", &path], None);
    assert_ne!(code, 0);
    assert!(
        err.contains("bad.txt") && err.contains("not return JSON"),
        "{err}"
    );
}

#[test]
fn no_path_is_a_usage_error() {
    let (base, _rx) = serve(vec![]);
    let (code, _, err) = run(&base, &["extract"], None);
    assert_ne!(code, 0);
    assert!(err.contains("extract <path>"), "{err}");
}

#[test]
fn a_schema_file_is_sent_as_the_response_schema_and_fields_cannot_be_mixed_with_it() {
    let path = file("s.txt", "doc");
    let schema = file(
        "shape.json",
        r#"{"type":"object","properties":{"n":{"type":"integer"}}}"#,
    );
    let (base, rx) = serve(vec![(200, reply(r#"{"n":3}"#))]);
    let (code, out, err) = run(
        &base,
        &[
            "extract",
            &path,
            "--schema",
            &schema,
            "--prompt",
            "count them",
        ],
        None,
    );
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        serde_json::from_str::<Value>(&out).unwrap(),
        json!({"n": 3})
    );
    let body: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
    assert_eq!(
        body["response_format"]["json_schema"]["schema"]["properties"]["n"]["type"],
        "integer"
    );
    assert!(body["messages"][0]["content"]
        .as_str()
        .unwrap()
        .ends_with("count them"));

    let (base, _rx) = serve(vec![]);
    let (code, _, err) = run(
        &base,
        &["extract", &path, "--schema", &schema, "--fields", "a"],
        None,
    );
    assert_ne!(code, 0);
    assert!(err.contains("not both"), "{err}");
}

#[test]
fn a_server_error_names_the_file_it_failed_on() {
    let path = file("e.txt", "x");
    let (base, _rx) = serve(vec![(500, r#"{"error":{"message":"boom"}}"#.into())]);
    let (code, _, err) = run(&base, &["extract", &path], None);
    assert_ne!(code, 0);
    assert!(err.contains("e.txt"), "{err}");
}

#[test]
fn the_command_is_listed_in_commands_and_has_a_help_page() {
    let (base, _rx) = serve(vec![]);
    let (code, out, _) = run(&base, &["commands"], None);
    assert_eq!(code, 0);
    assert!(out.contains("extract:"), "{out}");
    let (code, out, _) = run(&base, &["help", "extract"], None);
    assert_eq!(code, 0);
    assert!(
        out.contains("--fields") && out.contains("--schema"),
        "{out}"
    );
}

#[test]
fn a_file_that_is_not_utf8_or_over_the_size_cap_fails_naming_the_file() {
    let (base, rx) = serve(vec![(200, reply("{}"))]);
    let bad = file("bin.txt", "x");
    std::fs::write(&bad, [0xff, 0xfe, 0x00, 0x80]).unwrap();
    let (code, _, err) = run(&base, &["extract", &bad], None);
    assert_ne!(code, 0);
    assert!(err.contains("bin.txt"), "{err}");

    let big = file("big.txt", &"a".repeat(256 * 1024 + 1));
    let (code, _, err) = run(&base, &["extract", &big], None);
    assert_ne!(code, 0);
    assert!(err.contains("big.txt") && err.contains("256 KiB"), "{err}");
    assert!(rx.try_recv().is_err(), "no request for an unreadable file");
}

#[test]
fn json_is_accepted_and_the_output_is_json_either_way() {
    let path = file("j.txt", "x");
    let (base, _rx) = serve(vec![(200, reply(r#"{"a":"b"}"#))]);
    let (code, out, err) = run(&base, &["extract", &path, "--json"], None);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        serde_json::from_str::<Value>(&out).unwrap(),
        json!({"a": "b"})
    );
}

#[test]
fn the_model_is_the_flag_else_the_profiles_default_else_the_gateway_auto() {
    let path = file("m.txt", "x");
    let cfg_dir = common::unique_temp_dir("anyr-extract-cfg");
    let cfg = cfg_dir.join("config.yaml");
    std::fs::write(
        &cfg,
        "active_profile: default\nprofiles:\n  default:\n    default_model: acme/small\n",
    )
    .unwrap();
    let model_of = |extra: &[&str]| {
        let (base, rx) = serve(vec![(200, reply("{}"))]);
        let mut args = vec!["extract", path.as_str(), "--config", cfg.to_str().unwrap()];
        args.extend_from_slice(extra);
        let (code, _, err) = run(&base, &args, None);
        assert_eq!(code, 0, "{err}");
        let body: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
        body["model"].as_str().unwrap().to_string()
    };
    assert_eq!(model_of(&[]), "acme/small");
    assert_eq!(model_of(&["--model", "other/big"]), "other/big");
    let (base, rx) = serve(vec![(200, reply("{}"))]);
    let (code, _, err) = run(&base, &["extract", &path], None);
    assert_eq!(code, 0, "{err}");
    let body: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
    assert_eq!(body["model"], "anyrouter/auto");
}
