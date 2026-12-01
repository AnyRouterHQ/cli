//! `anyr relay doctor` probes the resolved cloud (not prod) and stays bounded.

mod common;
use common::{run, serve, KEY};
use std::io::Read;
use std::net::TcpListener;
use std::time::{Duration, Instant};

#[test]
fn probes_the_resolved_base_with_the_key() {
    let (base, rx) = serve(vec![(200, "{}".into()), (200, r#"{"data":[]}"#.into())]);
    let (_, out, err) = run(&base, &["relay", "doctor", "--json"], None);
    let v: serde_json::Value =
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("not JSON ({e}): {out}{err}"));
    let check = |name: &str| {
        v["checks"]
            .as_array()
            .and_then(|c| c.iter().find(|c| c["name"] == name))
            .unwrap_or_else(|| panic!("no {name} check: {out}"))
            .clone()
    };
    assert_eq!(check("Network")["status"], "ok", "{out}");
    assert_eq!(check("Auth")["status"], "ok", "{out}");
    // The probes run side by side, so the two requests arrive in either order.
    let mut seen: Vec<_> = (0..2)
        .map(|_| rx.recv_timeout(Duration::from_secs(5)).unwrap())
        .collect();
    seen.sort_by(|a, b| a.path.cmp(&b.path));
    assert_eq!(seen[0].path, "/api/v1/health");
    assert_eq!(seen[1].path, "/api/v1/relay/devices");
    assert_eq!(seen[1].auth, format!("Bearer {KEY}"));
}

/// A cloud that accepts the connection and never answers (a blackholed
/// network behaves the same) must fail the checks, not hang the command.
#[test]
fn a_silent_cloud_fails_the_checks_instead_of_hanging() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/api", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut buf = [0u8; 1];
            let _ = stream.read(&mut buf); // wait for the request, never reply
            held.push(stream);
        }
    });
    let started = Instant::now();
    let (code, out, err) = run(&base, &["relay", "doctor", "--json"], None);
    assert!(
        started.elapsed() < Duration::from_secs(15),
        "doctor took {:?}",
        started.elapsed()
    );
    assert_eq!(code, 1, "{out}{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let network = v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "Network")
        .unwrap();
    assert_eq!(network["status"], "fail", "{out}");
}
