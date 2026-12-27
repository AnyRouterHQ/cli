//! Shared faults: a write must not follow 301/302/303, a gateway 502/503/504
//! is retryable, and an `api` flag that a route does not read is refused.

mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;
use std::time::Duration;

#[derive(Debug)]
struct Hit {
    method: String,
    path: String,
    auth: String,
}

/// Serve `replies` on an already bound listener, one per connection.
fn serve_on(listener: TcpListener, replies: Vec<String>) -> mpsc::Receiver<Hit> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for reply in replies {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            if reader.read_line(&mut line).is_err() {
                return;
            }
            let mut auth = String::new();
            let mut len = 0usize;
            loop {
                let mut h = String::new();
                if reader.read_line(&mut h).is_err() {
                    return;
                }
                if h.trim().is_empty() {
                    break;
                }
                let lower = h.to_ascii_lowercase();
                if let Some(v) = lower.strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
                if lower.starts_with("authorization:") {
                    auth = h["authorization:".len()..].trim().to_string();
                }
            }
            let mut body = vec![0u8; len];
            if reader.read_exact(&mut body).is_err() {
                return;
            }
            let mut parts = line.split_whitespace();
            let _ = tx.send(Hit {
                method: parts.next().unwrap_or("").into(),
                path: parts.next().unwrap_or("").into(),
                auth,
            });
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    rx
}

fn listen() -> (TcpListener, std::net::SocketAddr, String) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}/api");
    (listener, addr, base)
}

fn redirect_reply(status: u16, location: &str) -> String {
    format!(
        "HTTP/1.1 {status} Moved\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )
}

fn ok_reply() -> String {
    let body = "{\"ok\":true}";
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

#[test]
fn a_write_redirect_is_an_error_and_is_not_resent_as_get() {
    // WHY: ureq turns 301/302/303 into a GET with no key and a 200 then looks
    // like the write landed. The command must stop and name the target.
    let relative = "/api/v1/next";
    let cases = [
        ("POST", 301u16, true),
        ("POST", 302, true),
        ("POST", 303, true),
        ("PUT", 302, true),
        ("PATCH", 302, true),
        ("DELETE", 302, true),
        ("POST", 302, false),
    ];
    for (method, status, absolute) in cases {
        let (listener, addr, base) = listen();
        let location = if absolute {
            format!("http://user:secret@{addr}/api/v1/next")
        } else {
            relative.to_string()
        };
        let rx = serve_on(
            listener,
            vec![redirect_reply(status, &location), ok_reply()],
        );
        let (code, _out, err) = common::run(&base, &["api", method, "/widgets", "name=n"], None);
        assert_eq!(code, 1, "{method} {status}: {err}");
        assert!(
            err.contains("redirected"),
            "{method} {status} should say redirected: {err}"
        );
        assert!(
            err.contains(&format!("http://{addr}/api/v1/next")),
            "{method} {status} should name the target: {err}"
        );
        assert!(!err.contains("secret"), "{method} {status}: {err}");
        assert!(!err.contains("user:"), "{method} {status}: {err}");
        let hit = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(hit.method, method, "{err}");
        assert!(
            hit.auth.starts_with("Bearer "),
            "the first request still carries the key: {hit:?}"
        );
        assert!(
            rx.recv_timeout(Duration::from_millis(400)).is_err(),
            "{method} {status} was sent again"
        );
    }
}

#[test]
fn a_read_still_follows_a_redirect_without_the_key() {
    let (listener, addr, base) = listen();
    let rx = serve_on(
        listener,
        vec![
            redirect_reply(302, &format!("http://user:secret@{addr}/api/v1/credits")),
            ok_reply(),
        ],
    );
    let (code, out, err) = common::run(&base, &["credits", "--json"], None);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("ok"), "{out}");
    let first = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let second = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(first.method, "GET");
    assert!(first.auth.starts_with("Bearer "), "{first:?}");
    assert_eq!(second.method, "GET");
    assert_eq!(second.path, "/api/v1/credits");
    assert!(
        !second.auth.to_ascii_lowercase().contains("bearer") && !second.auth.contains(common::KEY),
        "the key must not follow the redirect: {second:?}"
    );
}

#[test]
fn a_307_on_a_write_is_not_turned_into_a_get() {
    // ureq does not follow 307 for a body. That stays an ordinary failure.
    let (listener, _addr, base) = listen();
    let rx = serve_on(
        listener,
        vec![redirect_reply(307, "/api/v1/next"), ok_reply()],
    );
    let (code, _, err) = common::run(&base, &["api", "POST", "/widgets", "name=n"], None);
    assert_ne!(code, 0, "{err}");
    assert!(!err.contains("redirected"), "{err}");
    let hit = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(hit.method, "POST");
    assert!(rx.recv_timeout(Duration::from_millis(400)).is_err());
}

#[test]
fn gateway_502_503_504_are_retryable_and_500_is_not() {
    // A read is sent twice on 502/503/504. Both answers are the same status.
    for status in [502u16, 503, 504] {
        let body = format!(r#"{{"error":{{"message":"down {status}"}}}}"#);
        let (base, _rx) = common::serve(vec![(status, body.clone()), (status, body)]);
        let (code, out, err) = common::run(&base, &["usage", "--json"], None);
        assert_eq!(code, 1, "{status}: {err}");
        let v = common::failure(&out);
        assert_eq!(v["error"]["exit"], 1, "{status}: {out}");
        assert_eq!(v["error"]["status"], status, "{out}");
        assert_eq!(v["error"]["retryable"], true, "{status}: {out}");
    }
    let (base, _rx) = common::serve(vec![(500, r#"{"error":{"message":"no"}}"#.into())]);
    let (code, out, err) = common::run(&base, &["usage", "--json"], None);
    assert_eq!(code, 1, "{err}");
    let v = common::failure(&out);
    assert_eq!(v["error"]["retryable"], false, "{out}");

    // A POST is not retried. The envelope still has no write/read bit, so a
    // 502 on a write is retryable too.
    let (base, rx) = common::serve(vec![(502, r#"{"error":{"message":"down"}}"#.into())]);
    let (code, out, err) = common::run(
        &base,
        &["api", "POST", "/widgets", "--data", "{}", "--json"],
        None,
    );
    assert_eq!(code, 1, "{err}");
    // Raw prints the reply, then the `--json` envelope.
    let line = out
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("");
    let v = common::failure(line);
    assert_eq!(v["error"]["exit"], 1, "{out}");
    assert_eq!(v["error"]["retryable"], true, "{out}");
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(5)).unwrap().method,
        "POST"
    );
}

#[test]
fn list_verbs_send_limit_and_other_flags_are_refused() {
    let lists = ["keys", "models", "providers", "hubs", "connections"];
    for resource in lists {
        let (base, rx) = common::serve(vec![(200, r#"{"data":[]}"#.into())]);
        let (code, _, err) = common::run(&base, &["api", resource, "list", "--limit", "2"], None);
        assert_eq!(code, 0, "{resource}: {err}");
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap().path,
            format!("/api/v1/{resource}?limit=2")
        );
    }
    let (base, rx) = common::serve(vec![(200, r#"{"data":[]}"#.into())]);
    let (code, _, err) = common::run_with_env(
        &base,
        &["api", "presets", "list", "--limit", "2"],
        None,
        &[("ANYROUTER_MANAGEMENT_KEY", "ak_test_mgmt")],
    );
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(5)).unwrap().path,
        "/api/v1/presets?limit=2"
    );

    // Flags the help gives a job, on a route that does not do that job.
    let refused = [
        vec!["api", "me", "--limit", "1"],
        vec!["api", "me", "--data", "{}"],
        vec!["api", "me", "--yes"],
        vec!["api", "me", "--method", "POST"],
        vec!["api", "me", "--name", "n"],
        vec!["api", "me", "--model", "m"],
        vec!["api", "me", "--status", "ok"],
        vec!["api", "me", "--type", "usage"],
        vec!["api", "me", "--idempotency-key", "k"],
        vec!["api", "credits", "--limit", "1"],
        vec!["api", "logs", "list", "--type", "usage"],
        vec!["api", "logs", "list", "--name", "n"],
        vec!["api", "logs", "list", "--data", "{}"],
        vec!["api", "logs", "list", "--yes"],
        vec!["api", "logs", "list", "--method", "POST"],
        vec!["api", "logs", "list", "--idempotency-key", "k"],
        vec!["api", "keys", "list", "--model", "m"],
        vec!["api", "keys", "list", "--yes"],
        vec!["api", "models", "get", "some/id", "--limit", "1"],
        vec!["api", "aliases", "list", "--limit", "1"],
    ];
    for args in refused {
        let (base, rx) = common::serve(vec![(200, r#"{"data":[]}"#.into())]);
        let refs: Vec<&str> = args.to_vec();
        let (code, _, err) = common::run(&base, &refs, None);
        assert_eq!(code, 2, "{args:?}: {err}");
        assert!(err.contains("Unknown flag"), "{args:?}: {err}");
        assert!(
            rx.recv_timeout(Duration::from_millis(300)).is_err(),
            "{args:?} sent a request"
        );
    }
}

#[test]
fn keys_update_name_flag_is_sent() {
    let (base, rx) = common::serve(vec![(200, r#"{"name":"new"}"#.into())]);
    let (code, _, err) = common::run_with_env(
        &base,
        &["api", "keys", "update", "h1", "--name", "new"],
        None,
        &[("ANYROUTER_MANAGEMENT_KEY", "ak_test_mgmt")],
    );
    assert_eq!(code, 0, "{err}");
    let seen = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(seen.method, "PATCH");
    assert_eq!(seen.path, "/api/v1/keys/h1");
    assert!(seen.body.contains("\"name\":\"new\""), "{}", seen.body);
}
