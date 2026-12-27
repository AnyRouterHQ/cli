//! A cold launch asks for its lookups at the same time. The stand-in gateway
//! answers only once every expected request is in flight, and only waits a
//! second: that is shorter than any one lookup's own limit, so a client that
//! sends the next request after the previous reply can never collect them.

mod common;

use std::collections::HashSet;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MODEL: &str = "owner/slow";
const PRESET: &str = "hello";
/// Shorter than the shortest launch lookup (1.5 s), so the next request is not
/// sent in time when the client waits for each reply.
const HOLD: Duration = Duration::from_secs(1);

struct Gate {
    base: String,
    overlapped: Arc<Mutex<bool>>,
    saw: Arc<Mutex<Vec<String>>>,
}

fn read_request(stream: &mut TcpStream) -> Option<String> {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    if reader.read_line(&mut line).ok()? == 0 {
        return None;
    }
    let mut len = 0usize;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).ok()? == 0 || header.trim().is_empty() {
            break;
        }
        if let Some(v) = header.to_ascii_lowercase().strip_prefix("content-length:") {
            len = v.trim().parse().unwrap_or(0);
        }
    }
    if len > 0 {
        let _ = reader.read_exact(&mut vec![0u8; len]);
    }
    line.split_whitespace().nth(1).map(str::to_string)
}

fn body_for(path: &str) -> String {
    if path.contains("/chat/completions") {
        "{}".into()
    } else if path.contains("/mcp/config") {
        r#"{"enabled":false}"#.into()
    } else if path.contains("/presets/") {
        format!(r#"{{"slug":"{PRESET}"}}"#)
    } else if path.contains("/models?") || path.ends_with("/models") {
        format!(r#"{{"data":[{{"id":"{MODEL}","context_length":4096}}]}}"#)
    } else {
        format!(r#"{{"id":"{MODEL}","context_length":4096}}"#)
    }
}

fn reply(stream: &mut TcpStream, status: u16, body: &str) {
    let _ = write!(
        stream,
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

/// Hold every connection until `expected` paths are all in flight, or `HOLD` passes.
fn gate(expected: &[&str]) -> Gate {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}/api", listener.local_addr().unwrap());
    let overlapped = Arc::new(Mutex::new(false));
    let saw = Arc::new(Mutex::new(Vec::new()));
    let flag = Arc::clone(&overlapped);
    let seen = Arc::clone(&saw);
    let want: HashSet<String> = expected.iter().map(|p| (*p).to_string()).collect();
    std::thread::spawn(move || {
        let started = Instant::now();
        let mut held: Vec<(TcpStream, String)> = Vec::new();
        let mut open: HashSet<String> = HashSet::new();
        while started.elapsed() < HOLD && !want.is_subset(&open) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let path = read_request(&mut stream).unwrap_or_default();
                    seen.lock().unwrap().push(path.clone());
                    open.insert(path.clone());
                    held.push((stream, path));
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
        let ok = want.is_subset(&open);
        *flag.lock().unwrap() = ok;
        for (mut stream, path) in held {
            if ok {
                let body = body_for(&path);
                reply(&mut stream, 200, &body);
            } else {
                reply(&mut stream, 599, r#"{"error":{"message":"late"}}"#);
            }
        }
    });
    Gate {
        base,
        overlapped,
        saw,
    }
}

const LIST: &str = "/api/v1/models?privacy=0&sort=usage";

fn launch(home: &Path, base: &str, agent: &str, args: &[&str]) -> (i32, String, String) {
    let bin = home.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    common::install_agent(&bin, agent, "stdout AGENT-STARTED\n");
    let config = home.join(".anyrouter");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("config.yaml"),
        format!(
            "active_profile: default\nprofiles:\n  default:\n    api_key: {}\n    base_url: {base}\n",
            common::KEY
        ),
    )
    .unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_anyr"));
    cmd.env_clear();
    common::keep_spawn_env(&mut cmd);
    let out = cmd
        .env("PATH", common::path_with(&bin))
        .env("HOME", home)
        .env("ANYROUTER_HOME", &config)
        .env("ANYR_NO_UPDATE", "1")
        .env("ANYR_TELEMETRY", "0")
        .env("NO_COLOR", "1")
        .env("TERM", "dumb")
        .arg(agent)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("run anyr");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn assert_overlapped(gate: &Gate, home: &Path, agent: &str, args: &[&str]) {
    let (code, out, err) = launch(home, &gate.base, agent, args);
    let saw = gate.saw.lock().unwrap().clone();
    assert!(
        *gate.overlapped.lock().unwrap(),
        "lookups did not overlap; saw {saw:?}\n{out}{err}"
    );
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("AGENT-STARTED"), "{out}{err}");
}

#[test]
fn a_model_launch_sends_the_probe_the_model_and_mcp_together() {
    let gate = gate(&[
        "/api/v1/chat/completions",
        &format!("/api/v1/models/{MODEL}"),
        "/api/v1/mcp/config",
    ]);
    let home = common::unique_temp_dir("anyr-parallel-model");
    assert_overlapped(&gate, &home, "claude", &["--model", MODEL]);
}

#[test]
fn a_preset_launch_sends_the_preset_check_and_mcp_together() {
    let gate = gate(&[&format!("/api/v1/presets/{PRESET}"), "/api/v1/mcp/config"]);
    let home = common::unique_temp_dir("anyr-parallel-preset");
    assert_overlapped(&gate, &home, "claude", &["--preset", PRESET]);
}

/// Default model is `anyrouter/auto`, so the model lookup does not ask for the
/// catalog. These agents still write the list into their own config, and that
/// read does not need the MCP reply.
#[test]
fn a_list_agent_sends_mcp_and_the_model_list_together() {
    for agent in ["opencode", "kilo", "pi", "crush"] {
        let gate = gate(&["/api/v1/mcp/config", LIST]);
        let home = common::unique_temp_dir(&format!("anyr-parallel-list-{agent}"));
        assert_overlapped(&gate, &home, agent, &[]);
    }
}

#[test]
fn an_opencode_preset_sends_the_preset_mcp_and_the_list_together() {
    let gate = gate(&[
        &format!("/api/v1/presets/{PRESET}"),
        "/api/v1/mcp/config",
        LIST,
    ]);
    let home = common::unique_temp_dir("anyr-parallel-opencode-preset");
    assert_overlapped(&gate, &home, "opencode", &["--preset", PRESET]);
}
