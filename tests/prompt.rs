//! `anyr prompt` against a local scripted server.

mod common;
use common::{data, failure, run, run_with_env, serve, Seen, KEY};
use std::sync::mpsc::Receiver;
use std::time::Duration;

const MK: &str = "ak_testmanagement0123";
const MANAGED: &[(&str, &str)] = &[("ANYROUTER_MANAGEMENT_KEY", MK)];
const PROMPT: &str = r#"{"data":{"id":"wire-anyrouter","title":"Wire it","body":"Line one\n\n  line two\n","upvotes":3}}"#;
const COMMENT: &str = r#"{"data":{"id":"cmt_1","kind":"review","rating":4,"body":"Good"}}"#;

fn next(rx: &Receiver<Seen>) -> Seen {
    rx.recv_timeout(Duration::from_secs(5)).unwrap()
}

fn nothing_sent(rx: &Receiver<Seen>) {
    assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
}

fn json(raw: &str) -> serde_json::Value {
    serde_json::from_str(raw).unwrap()
}

#[test]
fn get_prints_only_the_prompt_text_and_sends_no_key() {
    let (base, rx) = serve(vec![(200, PROMPT.into()), (200, PROMPT.into())]);
    let (code, out, err) = run(&base, &["prompt", "get", "wire-anyrouter"], None);
    assert_eq!((code, err.as_str()), (0, ""));
    assert_eq!(out, "Line one\n\n  line two\n");
    let seen = next(&rx);
    assert_eq!(seen.path, "/api/v1/community-prompts/wire-anyrouter");
    assert_eq!(seen.auth, "");

    let (_, out, _) = run(&base, &["prompt", "get", "wire-anyrouter", "--json"], None);
    assert_eq!(data(&out)["title"], "Wire it");
}

#[test]
fn get_drops_terminal_codes_and_keeps_lines_and_tabs() {
    let body = r#"{"data":{"id":"a","body":"One\u001b[31m\n\ttwo\u0007\r"}}"#;
    let (base, _rx) = serve(vec![(200, body.into())]);
    let (code, out, err) = run(&base, &["prompt", "get", "a"], None);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out, "One\n\ttwo\n");
}

#[test]
fn an_unknown_slug_is_not_found() {
    let body = r#"{"error":{"message":"Prompt not found"}}"#;
    let (base, _rx) = serve(vec![(404, body.into())]);
    let (code, out, err) = run(&base, &["prompt", "get", "nope", "--json"], None);
    assert_eq!(code, 1, "{err}");
    assert_eq!(failure(&out)["error"]["code"], "not_found");
}

#[test]
fn search_sends_the_words_and_the_page_and_strips_control_characters() {
    let body = r#"{"data":[{"id":"a","title":"One\u001b[31m\ttwo","category":"coding","upvotes":2}],"total":9,"page":2,"limit":1}"#;
    let (base, rx) = serve(vec![(200, body.into())]);
    let args = [
        "prompt", "search", "code", "review&x", "--limit", "1", "--page", "2",
    ];
    let (code, out, err) = run(&base, &args, None);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out, "a\tOne two\tcoding\t2\n");
    assert!(err.contains("--page 3"), "{err}");
    assert_eq!(
        next(&rx).path,
        "/api/v1/community-prompts?search=code%20review%26x&page=2&limit=1"
    );
}

#[test]
fn vote_uses_the_login_key_and_says_when_it_does_not_count_yet() {
    let body = r#"{"upvotes":3,"downvotes":1,"user_vote":-1,"counted":false}"#;
    let (base, rx) = serve(vec![(200, body.into())]);
    let (code, out, err) = run(&base, &["prompt", "vote", "p1", "down"], None);
    assert_eq!(code, 0, "{err}");
    assert!(
        out.contains("3 up, 1 down") && out.contains("counts after"),
        "{out}"
    );
    let seen = next(&rx);
    assert_eq!(
        (seen.method.as_str(), seen.path.as_str()),
        ("POST", "/api/v1/community-prompts/p1/vote")
    );
    assert_eq!(seen.auth, format!("Bearer {KEY}"));
    assert_eq!(json(&seen.body), json(r#"{"vote":-1,"source":"cli"}"#));
}

#[test]
fn a_management_key_alone_is_enough_to_vote() {
    let body = r#"{"upvotes":1,"downvotes":0,"user_vote":1,"counted":true}"#;
    let (base, rx) = serve(vec![(200, body.into())]);
    let envs = [MANAGED[0], ("ANYROUTER_API_KEY", "")];
    let (code, _, err) = run_with_env(&base, &["prompt", "vote", "p1", "up"], None, &envs);
    assert_eq!(code, 0, "{err}");
    assert_eq!(next(&rx).auth, format!("Bearer {MK}"));
}

#[test]
fn a_refused_write_shows_the_servers_reason_and_blames_no_scope() {
    for reason in [
        "You cannot vote on your own prompt.",
        "This account is suspended.",
        "API key missing required scope: write:prompts",
    ] {
        let body = format!(r#"{{"error":{{"message":"{reason}"}}}}"#);
        let (base, _rx) = serve(vec![(403, body)]);
        let (code, _, err) = run(&base, &["prompt", "vote", "p1", "up"], None);
        assert_eq!(code, 3, "{err}");
        assert!(
            err.contains(reason) && !err.contains("community-prompts") && !err.contains("login"),
            "{err}"
        );
    }
}

#[test]
fn writes_without_any_key_send_nothing() {
    let (base, rx) = serve(vec![(201, COMMENT.into())]);
    for args in [
        &["prompt", "vote", "p1", "up"][..],
        &["prompt", "comment", "p1", "hi"],
        &["prompt", "review", "p1", "--rating", "4", "hi"],
    ] {
        let (code, _, err) = run_with_env(&base, args, None, &[("ANYROUTER_API_KEY", "")]);
        assert_eq!(code, 3, "{err}");
        assert!(err.contains("login"), "{err}");
    }
    nothing_sent(&rx);
}

#[test]
fn review_text_comes_from_an_argument_a_file_or_stdin() {
    let dir = common::unique_temp_dir("anyr-prompt");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("review.txt");
    std::fs::write(&file, "Good\n").unwrap();
    let file = file.to_str().unwrap();
    let (base, rx) = serve(vec![(201, COMMENT.into()); 4]);
    let review = ["prompt", "review", "p1", "--rating", "4"];
    let runs: [(&[&str], Option<&str>); 3] = [
        (&["Good"], None),
        (&["--file", file], None),
        (&["-"], Some("Good\n")),
    ];
    for (tail, input) in runs {
        let (code, out, err) = run(&base, &[&review[..], tail].concat(), input);
        assert_eq!(code, 0, "{out}{err}");
        let seen = next(&rx);
        assert_eq!(seen.path, "/api/v1/community-prompts/p1/comments");
        // WHY: the key the CLI stores is enough to comment and review.
        assert_eq!(seen.auth, format!("Bearer {KEY}"));
        assert_eq!(
            json(&seen.body),
            json(r#"{"kind":"review","rating":4,"body":"Good","source":"cli"}"#)
        );
    }
    // `--key ak_…` works too.
    let (code, _, err) = run(
        &base,
        &["prompt", "comment", "p1", "Good", "--key", MK],
        None,
    );
    assert_eq!(code, 0, "{err}");
    let seen = next(&rx);
    assert_eq!(seen.auth, format!("Bearer {MK}"));
    assert_eq!(json(&seen.body), json(r#"{"body":"Good","source":"cli"}"#));
}

#[test]
fn the_bare_command_prints_its_help() {
    let (base, rx) = serve(vec![(200, PROMPT.into())]);
    let (code, out, _) = run(&base, &["prompt"], None);
    assert_eq!(code, 0);
    assert!(out.contains("anyr prompt review <slug>"), "{out}");
    nothing_sent(&rx);
}

#[test]
fn bad_input_is_a_usage_error_and_sends_nothing() {
    let (base, rx) = serve(vec![(200, PROMPT.into())]);
    for args in [
        &["prompt", "get"][..],
        &["prompt", "search"],
        &["prompt", "vote", "p1", "sideways"],
        &["prompt", "comment", "p1"],
        &["prompt", "review", "p1", "hi"],
        &["prompt", "review", "p1", "hi", "--rating", "6"],
        &["prompt", "search", "x", "--page", "0"],
        &["prompt", "nope"],
    ] {
        let (code, _, err) = run_with_env(&base, args, None, MANAGED);
        assert_eq!(code, 2, "{args:?}: {err}");
    }
    nothing_sent(&rx);
}
