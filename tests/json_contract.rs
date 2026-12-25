//! Agent contract: every command and subcommand, run with `--json` and no TTY,
//! prints one envelope on stdout: `{"ok":true,"data":…}`, or on failure
//! `{"ok":false,"error":{…}}` whose `exit` is the process exit code. The command list comes from
//! `anyr commands --json`, so a new command is covered without editing this
//! file.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

mod common;

const KEY: &str = "sk-ar-v1-testkey0123456789";

/// Commands whose `--json` output is a document of its own, not an answer:
/// the raw reply of `api`, the schema and the command tree, and `eval`'s
/// line stream.
const RAW: &[&str] = &["api", "schema", "commands", "help", "eval"];

/// Runs that would start a long-lived process, open a browser or replace the
/// binary. Each still gets its error path checked by a usage case below.
const SKIP: &[&str] = &[
    "claude",
    "codex",
    "grok",
    "opencode",
    "pi",
    "pool",
    "qwen",
    "goose",
    "aider",
    "crush",
    "kilo",
    "fx",
    "menu",
    "upgrade",
    "login",
    "auth login",
    "account add",
    "auth add",
    "relay start",
    "relay pair",
    "relay logs",
    "delegate",
    "acp",
    "t3",
    "task",
    // Hands the config file to the system opener; on Windows that is `start`,
    // which would open a real app or dialog. `config open --json` is checked
    // in tests/cli.rs, where the file is missing so nothing opens.
    "config open",
];

/// Answer every request with 200 `{}` until the test ends.
fn serve_ok() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/api", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut len = 0usize;
            let mut line = String::new();
            if reader.read_line(&mut line).is_err() {
                continue;
            }
            loop {
                let mut h = String::new();
                if reader.read_line(&mut h).is_err() || h.trim().is_empty() {
                    break;
                }
                if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0u8; len];
            let _ = reader.read_exact(&mut body);
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
            );
        }
    });
    base
}

fn anyr(args: &[&str], base: &str, home: &std::path::Path) -> (i32, String, String) {
    std::fs::write(
        home.join("config.yaml"),
        format!(
            "active_profile: default\nprofiles:\n  default:\n    api_key: {KEY}\n    base_url: {base}\n"
        ),
    )
    .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_anyr"))
        .env_clear()
        .env("PATH", home) // no agents, no `open`, no network tools
        .env("HOME", home)
        .env("ANYROUTER_HOME", home)
        .env("ANYR_NO_UPDATE", "1")
        .env("ANYR_NO_CATALOG", "1")
        .args(args)
        .arg("--json")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Drain both pipes while waiting: a large output (`schema`) would fill
    // the pipe and block the child forever.
    let drain = |mut r: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = r.read_to_string(&mut s);
            s
        })
    };
    let out = drain(Box::new(child.stdout.take().unwrap()));
    let err = drain(Box::new(child.stderr.take().unwrap()));
    let start = Instant::now();
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if start.elapsed() > Duration::from_secs(20) {
            let _ = child.kill();
            panic!("`anyr {} --json` did not finish in 20s", args.join(" "));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let status = child.wait().unwrap();
    (
        status.code().unwrap_or(-1),
        out.join().unwrap(),
        err.join().unwrap(),
    )
}

/// Ok(true) when stdout was checked against the path's `output` schema.
fn check(
    args: &[&str],
    base: &str,
    json_output: bool,
    output: Option<&Value>,
) -> Result<bool, String> {
    let home = tempdir();
    let (code, out, err) = anyr(args, base, &home);
    let what = format!("`anyr {} --json` (exit {code})", args.join(" "));
    if out.contains('\x1b') || err.contains('\x1b') {
        return Err(format!("{what}: ANSI escape in output"));
    }
    if code == 0 {
        // `json: false` in the tree: the command has no JSON form (a shell
        // script, a launcher); only its errors must be JSON.
        if out.trim().is_empty() || !json_output {
            return Ok(false); // nothing to print (e.g. a quiet write)
        }
        let v = serde_json::from_str::<Value>(&out)
            .map_err(|e| format!("{what}: stdout is not JSON ({e}):\n{out}"))?;
        if RAW.contains(&args[0]) {
            return Ok(false);
        }
        if v["ok"] != true || v.get("data").is_none() {
            return Err(format!(
                "{what}: stdout is not an {{ok:true,data}} envelope:\n{out}"
            ));
        }
        let Some(schema) = output else {
            return Ok(false);
        };
        let errors = anyr_cli::schema::validate(schema, &v["data"]);
        if !errors.is_empty() {
            return Err(format!(
                "{what}: stdout does not match `anyr schema` output:\n{}\n{out}",
                errors.join("\n")
            ));
        }
        return Ok(true);
    }
    // A failure: the error envelope on stdout (people text goes to stderr),
    // or a result that reports its own failure (`relay doctor` with a failed
    // check).
    let v: Value = serde_json::from_str(&out)
        .map_err(|e| format!("{what}: failed with non-JSON stdout ({e}):\n{out}\n{err}"))?;
    if v["ok"] == true {
        return Ok(false);
    }
    if v["ok"] != false {
        return Err(format!("{what}: stdout is not an envelope:\n{out}"));
    }
    if v["error"]["exit"].as_i64() != Some(code as i64) {
        return Err(format!("{what}: error.exit does not match:\n{out}"));
    }
    if v["error"]["message"].as_str().is_none_or(str::is_empty) {
        return Err(format!("{what}: error.message is empty:\n{out}"));
    }
    Ok(false)
}

/// `anyr schema` entries by path.
fn schema_outputs() -> std::collections::BTreeMap<String, Value> {
    let out = Command::new(env!("CARGO_BIN_EXE_anyr"))
        .arg("schema")
        .env("ANYR_NO_UPDATE", "1")
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).expect("schema parses");
    v["commands"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e.get("output").is_some())
        .map(|e| (e["name"].as_str().unwrap().to_string(), e["output"].clone()))
        .collect()
}

fn tempdir() -> common::TempDir {
    common::unique_temp_dir("anyr-json-contract")
}

fn tree() -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_anyr"))
        .args(["commands", "--json"])
        .env("ANYR_NO_UPDATE", "1")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    serde_json::from_slice(&out.stdout).expect("commands --json parses")
}

#[test]
fn every_command_and_subcommand_honours_the_json_contract() {
    let base = serve_ok();
    let tree = tree();
    let mut runs: Vec<(Vec<String>, bool)> = Vec::new();
    for c in tree["commands"].as_array().unwrap() {
        let name = c["name"].as_str().unwrap().to_string();
        let json = c["json"].as_bool().unwrap();
        runs.push((vec![name.clone()], json));
        for sub in c["subcommands"].as_array().unwrap() {
            runs.push((vec![name.clone(), sub.as_str().unwrap().to_string()], json));
        }
    }
    assert!(runs.len() > 60, "tree looks too small: {}", runs.len());
    // Variants the plain walk does not reach: (path, extra args).
    let mut variants: Vec<(String, &str)> = Vec::new();
    for (path, extra) in [
        ("upgrade", &["--status"][..]),
        ("auth status", &["--local"]),
        ("agents get", &["claude"]),
        ("agents set", &["claude", "--model", "a/b"]),
        ("agents unset", &["claude", "--model"]),
        ("config get", &["launcher.agent"]),
        ("artifact rm", &["x", "--yes"]),
        ("chat", &["hi"]),
    ] {
        let mut run: Vec<String> = path.split(' ').map(String::from).collect();
        run.extend(extra.iter().map(|s| s.to_string()));
        variants.push((run.join(" "), path));
        runs.push((run, true));
    }
    let outputs = schema_outputs();
    let (mut failures, mut validated) = (Vec::new(), Vec::new());
    for (run, json) in &runs {
        let joined = run.join(" ");
        if SKIP.contains(&joined.as_str()) {
            continue;
        }
        let path = variants
            .iter()
            .find(|(run, _)| *run == joined)
            .map_or(joined.as_str(), |(_, p)| p);
        let args: Vec<&str> = run.iter().map(String::as_str).collect();
        match check(&args, &base, *json, outputs.get(path)) {
            Ok(true) => validated.push(joined),
            Ok(false) => {}
            Err(e) => failures.push(e),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    // WHY: the schema check must really run, not pass by skipping.
    let mut must = vec![
        "agents list",
        "agents get claude",
        "agents set claude --model a/b",
        "auth status --local",
        "upgrade --status",
        "telemetry status",
        "config get launcher.agent",
    ];
    // The mock is reached over a socket, which Windows cannot open here
    // (env_clear drops SystemRoot): those runs exit 7 there.
    if cfg!(unix) {
        must.extend([
            "whoami",
            "keys list",
            "models",
            "chat hi",
            "artifact rm x --yes",
        ]);
    }
    for want in must {
        assert!(
            validated.iter().any(|v| v == want),
            "{want} not validated: {validated:?}"
        );
    }
}

#[test]
fn skipped_commands_still_return_json_usage_errors() {
    // The skipped runs above would launch things; a bad flag on each must
    // still fail before that, as JSON with exit 2. Launchers forward unknown
    // flags to the agent, so they get anyr's `--model` without a value.
    let base = serve_ok();
    let launchers = anyr_cli::agents::IDS;
    for name in SKIP {
        let mut args: Vec<&str> = name.split(' ').collect();
        args.push(if launchers.contains(name) {
            "--model"
        } else {
            "--no-such-flag"
        });
        let home = tempdir();
        let (code, out, err) = anyr(&args, &base, &home);
        assert_eq!(code, 2, "anyr {name}: {out}{err}");
        let v: Value =
            serde_json::from_str(out.trim()).unwrap_or_else(|e| panic!("{name}: {e}: {out}"));
        assert_eq!(v["ok"], false, "{name}");
        assert_eq!(v["error"]["code"], "bad_usage", "{name}");
    }
}

#[test]
fn anyr_output_env_turns_on_json_without_the_flag() {
    let out = Command::new(env!("CARGO_BIN_EXE_anyr"))
        .args(["no-such-command"])
        .env("ANYR_NO_UPDATE", "1")
        .env("ANYR_OUTPUT", "json")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let v = common::failure(&String::from_utf8_lossy(&out.stdout));
    assert_eq!(v["error"]["code"], "bad_usage");
    assert!(v["error"]["hint"].as_str().unwrap().contains("--help"));
}

#[test]
fn missing_key_is_exit_3_auth_on_every_account_command() {
    for args in [["whoami"], ["usage"], ["logs"], ["transactions"]] {
        let home = tempdir();
        let out = Command::new(env!("CARGO_BIN_EXE_anyr"))
            .env_clear()
            .env("HOME", &home)
            .env("ANYROUTER_HOME", &home)
            .env("ANYR_NO_UPDATE", "1")
            .args(args)
            .arg("--json")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(3), "{args:?}: {err}");
        let v = common::failure(&String::from_utf8_lossy(&out.stdout));
        assert_eq!(v["error"]["code"], "not_signed_in");
    }
}

#[test]
fn error_output_masks_a_key_echoed_by_the_server() {
    // WHY: a server error body can echo the caller's key; logs and agent
    // transcripts must never capture the full secret, in text or JSON mode.
    for json in [false, true] {
        let body = format!(r#"{{"error":{{"message":"bad key {}"}}}}"#, common::KEY);
        let (base, _rx) = common::serve(vec![(401, body)]);
        let mut args = vec!["api", "credits"];
        if json {
            args.push("--json");
        }
        let (code, out, err) = common::run(&base, &args, None);
        assert_eq!(code, 3, "json={json}: {err}");
        for stream in [&out, &err] {
            assert!(
                !stream.contains(common::KEY),
                "json={json}: full key leaked: {stream}"
            );
        }
        assert!(
            err.contains("bad key sk-ar-v1-testk…6789"),
            "json={json}: {err}"
        );
    }
}

#[test]
fn payment_and_network_failures_have_their_own_codes() {
    // WHY: an agent must tell "add credits" (4, do not retry) from "no
    // answer" (8, retry) and from a plain failure (1).
    let (base, _rx) = common::serve(vec![(402, r#"{"error":{"message":"no credits"}}"#.into())]);
    let (code, out, err) = common::run(&base, &["usage", "--json"], None);
    assert_eq!(code, 4, "{err}");
    let v = common::failure(&out);
    assert_eq!(v["error"]["code"], "credits_exhausted");
    assert_eq!(v["error"]["retryable"], false);
    assert_eq!(v["error"]["request_id"], "req_test_402", "{err}");

    let (base, _rx) = common::serve(vec![(429, "{}".into())]);
    let (code, out, err) = common::run(&base, &["usage", "--json"], None);
    assert_eq!(code, 6, "{err}");
    let v = common::failure(&out);
    assert_eq!(v["error"]["retryable"], true);

    // A port nobody listens on: connection refused.
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let base = format!("http://127.0.0.1:{port}/api");
    for args in [&["usage", "--json"][..], &["artifact", "ls", "--json"]] {
        let (code, out, err) = common::run(&base, args, None);
        assert_eq!(code, 8, "{args:?}: {err}");
        let v = common::failure(&out);
        assert_eq!(v["error"]["code"], "gateway_unreachable");
        assert_eq!(v["error"]["retryable"], true);
        assert!(v["error"].get("request_id").is_none(), "{err}");
    }
}
