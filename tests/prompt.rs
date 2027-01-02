//! `anyr prompt` against a local scripted server.

mod common;
use common::{data, failure, run, run_with_env, serve, Seen, KEY};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

const MK: &str = "ak_testmanagement0123";
const MANAGED: &[(&str, &str)] = &[("ANYROUTER_MANAGEMENT_KEY", MK)];
const PROMPT: &str = r#"{"data":{"id":"wire-anyrouter","title":"Wire it","body":"Line one\n\n  line two\n","upvotes":3}}"#;
/// `get` tells the server about a use. Tests that count requests turn that off.
const QUIET: &[(&str, &str)] = &[("ANYR_NO_TELEMETRY", "1")];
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
    let get = ["prompt", "get", "wire-anyrouter"];
    let (code, out, err) = run_with_env(&base, &get, None, QUIET);
    assert_eq!((code, err.as_str()), (0, ""));
    assert_eq!(out, "Line one\n\n  line two\n");
    let seen = next(&rx);
    assert_eq!(seen.path, "/api/v1/community-prompts/wire-anyrouter");
    assert_eq!(seen.auth, "");

    let as_json = ["prompt", "get", "wire-anyrouter", "--json"];
    let (_, out, _) = run_with_env(&base, &as_json, None, QUIET);
    assert_eq!(data(&out)["title"], "Wire it");
}

#[test]
fn get_drops_terminal_codes_and_keeps_lines_and_tabs() {
    let body = r#"{"data":{"id":"a","body":"One\u001b[31m\n\ttwo\u0007\r"}}"#;
    let (base, _rx) = serve(vec![(200, body.into())]);
    let (code, out, err) = run_with_env(&base, &["prompt", "get", "a"], None, QUIET);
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

// ── list, trending, --sort, --category ───────────────────────────────────

const WEEK: &str = r#"{"data":[{"id":"a","title":"Alpha","category":"skills","upvotes":2,"uses_week":7},{"id":"b","title":"Beta","category":"loop","upvotes":0,"uses_week":3}],"total":2,"page":1,"limit":20}"#;
const OLD: &str = r#"{"data":[{"id":"a","title":"Alpha","category":"skills","upvotes":2}],"total":1,"page":1,"limit":20}"#;

#[test]
fn list_sends_the_filters_and_keeps_the_slug_first() {
    let (base, rx) = serve(vec![(200, OLD.into())]);
    let args = [
        "prompt",
        "list",
        "--category",
        "skills",
        "--sort",
        "top",
        "--limit",
        "5",
    ];
    let (code, out, err) = run(&base, &args, None);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out, "a\tAlpha\tskills\t2\n");
    assert_eq!(
        next(&rx).path,
        "/api/v1/community-prompts?category=skills&sort=top&page=1&limit=5"
    );
}

#[test]
fn trending_asks_for_the_sort_and_adds_the_uses_this_week() {
    let (base, rx) = serve(vec![(200, WEEK.into())]);
    let (code, out, err) = run(&base, &["prompt", "trending", "--limit", "2"], None);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out, "a\tAlpha\tskills\t2\t7\nb\tBeta\tloop\t0\t3\n");
    assert_eq!(
        next(&rx).path,
        "/api/v1/community-prompts?sort=trending&page=1&limit=2"
    );
    // The same through list.
    let (base, _rx) = serve(vec![(200, WEEK.into())]);
    let (_, listed, _) = run(&base, &["prompt", "list", "--sort", "trending"], None);
    assert_eq!(listed, out);
}

#[test]
fn an_older_server_cannot_rank_trending_so_no_ranking_is_shown() {
    // WHY: it ignores `sort=trending` and answers newest first.
    for args in [
        &["prompt", "trending"][..],
        &["prompt", "list", "--sort", "trending"],
        &["prompt", "search", "x", "--sort", "trending"],
    ] {
        let (base, _rx) = serve(vec![(200, OLD.into())]);
        let (code, out, err) = run(&base, args, None);
        assert_eq!(code, 1, "{args:?}: {err}");
        assert_eq!(out, "", "no false ranking on stdout");
        assert!(err.contains("does not count uses per week"), "{err}");
    }
    // Other sorts and an empty answer are fine.
    let (base, _rx) = serve(vec![(200, OLD.into())]);
    assert_eq!(run(&base, &["prompt", "list", "--sort", "top"], None).0, 0);
    let empty = r#"{"data":[],"total":0,"page":1,"limit":20}"#;
    let (base, _rx) = serve(vec![(200, empty.into())]);
    assert_eq!(run(&base, &["prompt", "trending"], None).0, 0);
}

#[test]
fn list_json_is_the_server_answer_unchanged() {
    let (base, _rx) = serve(vec![(200, WEEK.into())]);
    let (code, out, err) = run(&base, &["prompt", "trending", "--json"], None);
    assert_eq!(code, 0, "{err}");
    assert_eq!(data(&out), json(WEEK));
}

#[test]
fn search_takes_a_category_and_a_sort() {
    let (base, rx) = serve(vec![(200, OLD.into())]);
    let args = [
        "prompt",
        "search",
        "code",
        "--category",
        "loop",
        "--sort",
        "rated",
    ];
    assert_eq!(run(&base, &args, None).0, 0);
    assert_eq!(
        next(&rx).path,
        "/api/v1/community-prompts?search=code&category=loop&sort=rated&page=1&limit=20"
    );
}

#[test]
fn an_unknown_sort_or_category_names_the_valid_ones_and_sends_nothing() {
    let (base, rx) = serve(vec![(200, OLD.into())]);
    let cases: [(&[&str], &str); 5] = [
        (
            &["prompt", "list", "--sort", "hot"],
            "trending, newest, top, copied, rated",
        ),
        (
            &["prompt", "search", "x", "--sort", "popular"],
            "trending, newest, top, copied, rated",
        ),
        (
            &["prompt", "list", "--category", "coding"],
            "anyrouter, coding-agent, great-results, system-prompt, skills, design-md, loop",
        ),
        (
            &["prompt", "trending", "--category", "nope"],
            "coding-agent",
        ),
        (
            &["prompt", "trending", "--sort", "top"],
            "trending sets the sort",
        ),
    ];
    for (args, says) in cases {
        let (code, _, err) = run(&base, args, None);
        assert_eq!(code, 2, "{args:?}: {err}");
        assert!(err.contains(says), "{args:?}: {err}");
    }
    nothing_sent(&rx);
}

// ── the use beacon ───────────────────────────────────────────────────────

fn copy_seen(rx: &Receiver<Seen>) -> Seen {
    let seen = next(rx);
    assert_eq!(seen.path, "/api/v1/community-prompts/wire-anyrouter");
    next(rx)
}

#[test]
fn get_counts_one_use_after_the_text_with_no_key() {
    let (base, rx) = serve(vec![(200, PROMPT.into()), (200, r#"{"ok":true}"#.into())]);
    let (code, out, err) = run(&base, &["prompt", "get", "wire-anyrouter"], None);
    assert_eq!(
        (code, err.as_str(), out.as_str()),
        (0, "", "Line one\n\n  line two\n")
    );
    let beacon = copy_seen(&rx);
    assert_eq!(
        (
            beacon.method.as_str(),
            beacon.path.as_str(),
            beacon.auth.as_str()
        ),
        ("POST", "/api/v1/community-prompts/wire-anyrouter/copy", "")
    );
}

#[test]
fn a_dead_beacon_changes_nothing_the_command_does() {
    // The stub serves the prompt and is gone: the beacon cannot connect.
    let (base, _rx) = serve(vec![(200, PROMPT.into())]);
    let (code, out, err) = run(&base, &["prompt", "get", "wire-anyrouter"], None);
    assert_eq!(
        (code, err.as_str(), out.as_str()),
        (0, "", "Line one\n\n  line two\n")
    );
}

#[test]
fn a_slow_beacon_does_not_hold_the_command() {
    // WHY: the beacon answers after 10 s. The command must not wait for it,
    // and must not keep its output pipes open for it either.
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/api", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                let _ = reader.read_line(&mut line);
                let mut len = 0usize;
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                        break;
                    }
                    if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap_or(0);
                    }
                }
                let _ = reader.read_exact(&mut vec![0u8; len]);
                if line.contains("/copy") {
                    std::thread::sleep(Duration::from_secs(10));
                }
                let body = PROMPT;
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            });
        }
    });
    let started = Instant::now();
    let (code, out, _) = run(&base, &["prompt", "get", "wire-anyrouter"], None);
    assert_eq!(code, 0);
    assert_eq!(out, "Line one\n\n  line two\n");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn every_telemetry_opt_out_stops_the_beacon() {
    let dir = common::unique_temp_dir("anyr-prompt-off");
    let config = dir.join("config.yaml");
    std::fs::write(&config, "telemetry: false\n").unwrap();
    let config = config.to_str().unwrap().to_string();
    type Case<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a [&'a str]);
    let cases: [Case; 4] = [
        ("ANYR_TELEMETRY=0", &[("ANYR_TELEMETRY", "0")], &[]),
        ("ANYR_NO_TELEMETRY=1", &[("ANYR_NO_TELEMETRY", "1")], &[]),
        ("DO_NOT_TRACK=1", &[("DO_NOT_TRACK", "1")], &[]),
        ("telemetry: false", &[], &["--config", &config]),
    ];
    for (name, env, extra) in cases {
        let (base, rx) = serve(vec![(200, PROMPT.into()), (200, "{}".into())]);
        let args = [&["prompt", "get", "wire-anyrouter"][..], extra].concat();
        let (code, _, err) = run_with_env(&base, &args, None, env);
        assert_eq!(code, 0, "{name}: {err}");
        assert_eq!(next(&rx).method, "GET");
        nothing_sent(&rx);
    }
}

#[test]
fn json_and_a_failed_get_count_no_use() {
    let (base, rx) = serve(vec![
        (200, PROMPT.into()),
        (404, r#"{"error":{"message":"no"}}"#.into()),
    ]);
    assert_eq!(run(&base, &["prompt", "get", "p", "--json"], None).0, 0);
    assert_eq!(run(&base, &["prompt", "get", "nope"], None).0, 1);
    next(&rx);
    next(&rx);
    nothing_sent(&rx);
}
