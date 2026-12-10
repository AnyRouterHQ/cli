//! A launch asks for the one model's context window, not the whole catalog,
//! and remembers the answer. No answer means no window, never a guessed one.
#![cfg(unix)]

mod common;
use common::{unique_temp_dir, KEY};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

const MODEL: &str = "owner/windowed";
const OTHER: &str = "owner/other";

/// How the stand-in gateway answers `GET /v1/models/{id}` and `GET /v1/models`.
#[derive(Clone, Copy)]
enum Model {
    Window(i64),
    NotFound,
    Hang,
}

struct Gateway {
    base: String,
    paths: Arc<Mutex<Vec<String>>>,
}

impl Gateway {
    fn seen(&self) -> Vec<String> {
        self.paths.lock().unwrap().clone()
    }
}

fn gateway(model: Model, catalog_window: i64) -> Gateway {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/api", listener.local_addr().unwrap());
    let paths = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&paths);
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for mut stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            if reader.read_line(&mut line).is_err() {
                continue;
            }
            let mut len = 0usize;
            loop {
                let mut h = String::new();
                if reader.read_line(&mut h).is_err() || h.trim().is_empty() {
                    break;
                }
                if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
            }
            let _ = reader.read_exact(&mut vec![0u8; len]);
            let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
            seen.lock().unwrap().push(path.clone());
            let single = path.contains("/v1/models/");
            let (status, body) = match (single, model) {
                (true, Model::Hang) => {
                    held.push(stream);
                    continue;
                }
                (true, Model::NotFound) => (404, r#"{"error":{"message":"no"}}"#.to_string()),
                (true, Model::Window(n)) => (200, format!(r#"{{"id":"x","context_length":{n}}}"#)),
                (false, _) if path.contains("/v1/models") => (
                    200,
                    format!(
                        r#"{{"data":[{{"id":"{MODEL}","context_length":{catalog_window},"capabilities":["chat"]}}]}}"#
                    ),
                ),
                _ => (404, "{}".to_string()),
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    Gateway { base, paths }
}

/// `anyr claude --model <model>` with a stand-in agent that prints its env.
/// Returns (stdout, stderr). `home` persists between calls, like a real one.
fn launch(home: &Path, base: &str, model: &str) -> (String, String) {
    let bin = home.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let agent = bin.join("claude");
    std::fs::write(
        &agent,
        "#!/bin/sh\nenv | grep '^CLAUDE_CODE_' | sort\necho AGENT-STARTED\n",
    )
    .unwrap();
    std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
    let config = home.join(".anyrouter");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("config.yaml"),
        format!("active_profile: default\nprofiles:\n  default:\n    api_key: {KEY}\n    base_url: {base}\n"),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_anyr"))
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env("HOME", home)
        .env("ANYROUTER_HOME", &config)
        .env("ANYR_NO_UPDATE", "1")
        // These count catalog requests; the gateway check is tested on its own.
        .env("ANYR_NO_PREFLIGHT", "1")
        .env("NO_COLOR", "1")
        .env("TERM", "dumb")
        .args(["claude", "--no-mcp", "--model", model])
        .stdin(Stdio::null())
        .output()
        .expect("run anyr");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(stdout.contains("AGENT-STARTED"), "{stdout}");
    (stdout, String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn a_cold_launch_asks_for_the_one_model_and_never_the_catalog() {
    let gw = gateway(Model::Window(262_144), 1);
    let home = unique_temp_dir("anyr-window-cold");
    let (out, _) = launch(&home, &gw.base, MODEL);
    assert_eq!(gw.seen(), vec![format!("/api/v1/models/{MODEL}")]);
    assert!(
        out.contains("CLAUDE_CODE_MAX_CONTEXT_TOKENS=262144"),
        "{out}"
    );
}

#[test]
fn a_launch_that_knows_the_window_makes_no_call_and_saving_one_keeps_the_rest() {
    let gw = gateway(Model::Window(262_144), 1);
    let home = unique_temp_dir("anyr-window-warm");
    launch(&home, &gw.base, MODEL);
    launch(&home, &gw.base, OTHER);
    let before = gw.seen().len();
    assert_eq!(before, 2);
    let (out, _) = launch(&home, &gw.base, MODEL);
    assert!(
        out.contains("CLAUDE_CODE_MAX_CONTEXT_TOKENS=262144"),
        "{out}"
    );
    assert_eq!(
        gw.seen().len(),
        before,
        "the first model's window survived saving the second"
    );
}

#[test]
fn a_404_falls_back_to_the_catalog() {
    let gw = gateway(Model::NotFound, 524_288);
    let home = unique_temp_dir("anyr-window-404");
    let (out, _) = launch(&home, &gw.base, MODEL);
    let seen = gw.seen();
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert_eq!(seen[0], format!("/api/v1/models/{MODEL}"));
    assert!(
        seen[1].starts_with("/api/v1/models") && !seen[1].contains(MODEL),
        "{seen:?}"
    );
    assert!(
        out.contains("CLAUDE_CODE_MAX_CONTEXT_TOKENS=524288"),
        "{out}"
    );
}

#[test]
fn no_answer_gives_no_window_and_says_which_lookup_timed_out() {
    let gw = gateway(Model::Hang, 1);
    let home = unique_temp_dir("anyr-window-hang");
    let (out, err) = launch(&home, &gw.base, MODEL);
    assert!(!out.contains("MAX_CONTEXT_TOKENS"), "{out}");
    assert!(!out.contains("AUTO_COMPACT_WINDOW"), "{out}");
    assert!(
        err.contains("model lookup for owner/windowed did not answer in time"),
        "{err}"
    );
    assert_eq!(
        gw.seen(),
        vec![format!("/api/v1/models/{MODEL}")],
        "a timeout does not fall through to the 3 MB catalog"
    );
}
