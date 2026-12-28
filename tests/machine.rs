//! `anyr machine start` against a mock AnyRouter socket and a fake ACP agent.
//! Walks the step 1 path: hello, start, events, the rejected edit, stop, and
//! the refusals (folder not shared, agent not allowed, wrong token family).

#![cfg(unix)]

mod common;

use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tungstenite::Message;

const KEY: &str = "sk-ar-v1-machine0123456789abcdef";
const TOKEN: &str = "mt_machinetesttoken0123456789";

/// A fake `fx acp`: answers initialize and session/new, writes what it saw
/// to $FAKE_OUT, and for a prompt either asks to edit a file (and records the
/// answer) or, for "hang", starts a grandchild and waits to be killed.
const FAKE_FX: &str = r#"#!/usr/bin/env python3
import json, os, subprocess, sys
out = os.environ["FAKE_OUT"]
if sys.argv[1:] == ["permissions", "--json"]:
    rules = json.loads(os.environ.get("FAKE_RULES", "[]"))
    mode = os.environ.get("FAKE_MODE", os.environ.get("FX_PERMISSION_MODE", "auto"))
    if "FAKE_NO_DENY" not in os.environ:
        saved = json.load(open(os.path.join(os.environ["HOME"], ".fx", "settings.json")))
        rules += [{"permission": k, "pattern": "*", "action": v} for k, v in saved.get("permission", {}).items()]
    print(json.dumps({"kind": "permissions", "mode": mode, "rules": rules}))
    sys.exit(0)
def note(k, v):
    try: data = json.load(open(out))
    except Exception: data = {}
    data[k] = v
    json.dump(data, open(out, "w"))
note("argv", sys.argv[1:])
note("cwd", os.getcwd())
note("home", os.environ["HOME"])
note("env_has_machine_token", "ANYR_MACHINE_TOKEN" in os.environ)
note("has_api_key", bool(os.environ.get("ANYROUTER_API_KEY")))
note("fx_env", {k: v for k, v in os.environ.items() if k.startswith("FX_") and k != "FX_PROVIDER"})
def send(m):
    sys.stdout.write(json.dumps(m) + "\n"); sys.stdout.flush()
def upd(sid, u):
    send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid, "update": u}})
for line in sys.stdin:
    m = json.loads(line)
    if m.get("method") == "initialize":
        note("client_caps", m["params"]["clientCapabilities"])
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"protocolVersion": 1}})
    elif m.get("method") == "session/new":
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"sessionId": "fake-1"}})
    elif m.get("method") == "session/prompt":
        text = m["params"]["prompt"][0]["text"]
        if text == "hang":
            p = subprocess.Popen(["sleep", "300"])
            note("grandchild", p.pid)
            continue
        upd("fake-1", {"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "hmm"}})
        upd("fake-1", {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Hel"}})
        upd("fake-1", {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "lo"}})
        upd("fake-1", {"sessionUpdate": "tool_call", "toolCallId": "t1", "title": "Writing", "kind": "edit", "status": "pending"})
        send({"jsonrpc": "2.0", "id": 100, "method": "session/request_permission", "params": {
            "sessionId": "fake-1", "toolCall": {"toolCallId": "t1", "title": "write out.txt", "kind": "edit"},
            "options": [{"optionId": "allow_once", "kind": "allow_once"}, {"optionId": "reject_once", "kind": "reject_once"}]}})
        answer = json.loads(sys.stdin.readline())
        note("permission_answer", answer)
        upd("fake-1", {"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "failed"})
        upd("fake-1", {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": " done"}})
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"stopReason": "end_turn"}})
    elif m.get("method") == "session/cancel":
        note("cancelled", True)
"#;

struct Home {
    dir: common::TempDir,
}

impl Home {
    fn new(tag: &str) -> Home {
        let home = Home {
            dir: common::unique_temp_dir(&format!("anyr-machine-{tag}")),
        };
        std::fs::create_dir_all(home.path("bin")).unwrap();
        std::fs::create_dir_all(home.path("user")).unwrap();
        std::fs::create_dir_all(home.path("proj")).unwrap();
        let fx = home.path("bin/fx");
        std::fs::write(&fx, FAKE_FX).unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&fx, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(
            home.path("config.yaml"),
            format!("active_profile: default\nprofiles:\n  default:\n    api_key: {KEY}\n    base_url: \"http://127.0.0.1:9/api\"\n    default_model: anyrouter/free\n"),
        )
        .unwrap();
        home
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    fn command(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_anyr"));
        c.env_clear();
        common::keep_spawn_env(&mut c);
        c.env("HOME", self.path("user"))
            .env("ANYROUTER_HOME", &*self.dir)
            .env("ANYR_NO_UPDATE", "1")
            .env("ANYR_TELEMETRY", "0")
            .env("NO_COLOR", "1")
            .env(
                "PATH",
                format!(
                    "{}:/usr/local/bin:/usr/bin:/bin:/opt/homebrew/bin",
                    self.path("bin").display()
                ),
            )
            .env("FAKE_OUT", self.path("fake.json"))
            .stdin(Stdio::null());
        c
    }

    fn anyr(&self, args: &[&str]) -> (i32, String, String) {
        let o = self.command().args(args).output().unwrap();
        (
            o.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    }

    fn fake(&self) -> Value {
        std::fs::read_to_string(self.path("fake.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(Value::Null)
    }
}

/// Kills the daemon even when an assertion fails.
struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        unsafe { libc::kill(self.0.id() as i32, libc::SIGTERM) };
        let _ = self.0.wait();
    }
}

/// The mock cloud: one socket, driven from the test through `call`.
struct Cloud {
    ws: tungstenite::WebSocket<std::net::TcpStream>,
    auth: String,
    hello: Value,
    n: u32,
}

impl Cloud {
    fn accept(listener: &TcpListener) -> Cloud {
        let (stream, _) = listener.accept().unwrap();
        let (tx, rx) = mpsc::channel();
        #[allow(clippy::result_large_err)]
        let cb = move |req: &tungstenite::handshake::server::Request,
                       resp: tungstenite::handshake::server::Response| {
            let a = req
                .headers()
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            let _ = tx.send(a);
            Ok(resp)
        };
        let mut ws = tungstenite::accept_hdr(stream, cb).unwrap();
        ws.get_ref()
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        let auth = rx.recv().unwrap();
        let hello: Value = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
        Cloud {
            ws,
            auth,
            hello,
            n: 0,
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        self.n += 1;
        let id = format!("c{}", self.n);
        self.ws
            .send(Message::text(
                json!({ "type": "call", "id": id, "method": method, "params": params }).to_string(),
            ))
            .unwrap();
        loop {
            let msg = self.ws.read().unwrap();
            let Ok(v) = serde_json::from_str::<Value>(msg.to_text().unwrap_or("")) else {
                continue;
            };
            if v["type"] == "reply" && v["id"] == id {
                return v;
            }
        }
    }

    /// Poll session.get until the session leaves the running states.
    fn wait_done(&mut self, sid: &str) -> (Value, Vec<Value>) {
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut events = Vec::new();
        let mut after = 0;
        loop {
            let r = self.call("session.get", json!({ "sessionId": sid, "after": after }));
            assert_eq!(r["ok"], true, "{r}");
            let res = r["result"].clone();
            events.extend(res["events"].as_array().cloned().unwrap_or_default());
            after = res["next"].as_u64().unwrap();
            let state = res["state"].as_str().unwrap().to_string();
            if state != "starting" && state != "running" && res["more"] == false {
                return (res, events);
            }
            assert!(Instant::now() < deadline, "session still {state}");
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn start_daemon(home: &Home, listener: &TcpListener) -> Daemon {
    start_daemon_with(home, listener, &[])
}

fn start_daemon_with(home: &Home, listener: &TcpListener, extra: &[(&str, &str)]) -> Daemon {
    let url = format!(
        "ws://{}/api/v1/machines/connect",
        listener.local_addr().unwrap()
    );
    let child = home
        .command()
        .args(["machine", "start"])
        .envs(extra.iter().copied())
        .env("ANYR_MACHINE_URL", url)
        .env("ANYR_MACHINE_TOKEN", TOKEN)
        .env("ANYROUTER_RELAY_TOKEN", "rk_shouldnotleak")
        .env("FX_PERMISSION_MODE", "full-access")
        .env("FX_SOMETHING_ELSE", "1")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    Daemon(child)
}

fn alive(pid: i64) -> bool {
    unsafe { libc::kill(pid as i32, 0) == 0 }
}

fn share(home: &Home) {
    let proj = home.path("proj");
    let (code, out, err) = home.anyr(&["machine", "allow", "proj", proj.to_str().unwrap(), "fx"]);
    assert_eq!(code, 0, "{out}{err}");
}

#[test]
fn start_refuses_until_a_folder_is_shared() {
    let home = Home::new("off");
    let (code, _, err) = home.anyr(&["machine", "start"]);
    assert_ne!(code, 0);
    assert!(err.contains("nothing is shared"), "{err}");
}

#[test]
fn allow_refuses_unknown_agents_and_the_home_folder() {
    let home = Home::new("allow");
    let proj = home.path("proj");
    let (code, _, err) = home.anyr(&["machine", "allow", "p", proj.to_str().unwrap(), "claude"]);
    assert_ne!(code, 0);
    assert!(err.contains("not supported"), "{err}");
    let user = home.path("user");
    let (code, _, err) = home.anyr(&["machine", "allow", "h", user.to_str().unwrap(), "fx"]);
    assert_ne!(code, 0, "home folder must be refused");
    assert!(err.contains("home folder"), "{err}");
}

#[test]
fn a_prompt_runs_read_only_and_reports_numbered_events() {
    let home = Home::new("run");
    share(&home);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let _d = start_daemon(&home, &listener);
    let mut cloud = Cloud::accept(&listener);

    assert_eq!(cloud.auth, format!("Bearer {TOKEN}"));
    assert_eq!(cloud.hello["type"], "hello");
    assert_eq!(cloud.hello["folders"][0]["name"], "proj");
    assert!(
        !cloud
            .hello
            .to_string()
            .contains(home.path("proj").to_str().unwrap()),
        "hello must not reveal paths: {}",
        cloud.hello
    );

    // Refusals come back as errors, and nothing starts.
    let r = cloud.call(
        "session.start",
        json!({ "requestId": "r0", "agent": "fx", "folder": "nope", "prompt": "hi" }),
    );
    assert_eq!(r["ok"], false);
    assert_eq!(r["error"]["code"], "not_allowed");
    let r = cloud.call(
        "session.start",
        json!({ "requestId": "r0b", "agent": "claude", "folder": "proj", "prompt": "hi" }),
    );
    assert_eq!(r["error"]["code"], "not_allowed");
    assert_eq!(home.fake(), Value::Null, "no agent may start on a refusal");

    let r = cloud.call(
        "session.start",
        json!({ "requestId": "r1", "agent": "fx", "folder": "proj", "prompt": "write a file" }),
    );
    assert_eq!(r["ok"], true, "{r}");
    let sid = r["result"]["sessionId"].as_str().unwrap().to_string();
    // Same request id: the same session, not a second agent.
    let again = cloud.call(
        "session.start",
        json!({ "requestId": "r1", "agent": "fx", "folder": "proj", "prompt": "write a file" }),
    );
    assert_eq!(again["result"]["sessionId"], sid);

    let (end, events) = cloud.wait_done(&sid);
    assert_eq!(end["state"], "done", "{end}");
    assert_eq!(end["stopReason"], "end_turn");
    let kinds: Vec<&str> = events.iter().map(|e| e["kind"].as_str().unwrap()).collect();
    assert_eq!(
        kinds,
        [
            "message",
            "tool",
            "permission",
            "tool_update",
            "message",
            "state"
        ],
        "{events:?}"
    );
    assert_eq!(events[0]["text"], "Hello");
    assert_eq!(events[2]["decision"], "rejected");
    let seqs: Vec<u64> = events.iter().map(|e| e["seq"].as_u64().unwrap()).collect();
    assert_eq!(seqs, (1..=seqs.len() as u64).collect::<Vec<_>>());
    assert!(
        !events.iter().any(|e| e.to_string().contains("hmm")),
        "thoughts are not sent"
    );

    let fake = home.fake();
    assert_eq!(
        fake["permission_answer"]["result"]["outcome"]["optionId"],
        "reject_once"
    );
    assert_eq!(fake["argv"], json!(["acp", "--ask"]));
    assert_eq!(
        fake["cwd"],
        std::fs::canonicalize(home.path("proj"))
            .unwrap()
            .to_str()
            .unwrap()
    );
    assert_eq!(fake["env_has_machine_token"], false);
    assert_eq!(fake["has_api_key"], true);
    // The daemon's shell asked for full access; the agent still runs in ask mode.
    // Inherited FX_* variables are dropped; only what the daemon sets reaches fx.
    assert_eq!(fake["fx_env"]["FX_PERMISSION_MODE"], "ask", "{fake}");
    assert!(fake["fx_env"].get("FX_SOMETHING_ELSE").is_none(), "{fake}");
    assert_eq!(fake["client_caps"]["terminal"], false);
    assert_eq!(fake["client_caps"]["fs"]["writeTextFile"], false);

    // fx runs web tools without asking: its own home denies them, and names
    // the session's model. The user's ~/.fx is never written.
    let fx_home = PathBuf::from(fake["home"].as_str().unwrap());
    assert_eq!(fx_home, home.path("machine/fx-home"));
    let file = fx_home.join(".fx/settings.json");
    let settings: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(
        settings["permission"],
        json!({ "web_fetch": "deny", "web_search": "deny" })
    );
    assert_eq!(settings["models"]["anyrouter"], "anyrouter/free");
    assert_eq!(
        settings["providers"]["anyrouter"]["base_url"],
        "http://127.0.0.1:9/api/v1"
    );
    assert!(!std::fs::read_to_string(&file).unwrap().contains(KEY));
    use std::os::unix::fs::PermissionsExt as _;
    let mode = std::fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert!(!home.path("user/.fx").exists());

    // The local log has the prompt; the cloud never got a path.
    let log = std::fs::read_to_string(home.path("machine/log.jsonl")).unwrap();
    assert!(log.contains("write a file"));
}

#[test]
fn stop_kills_the_agent_and_everything_it_started() {
    let home = Home::new("stop");
    share(&home);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let _d = start_daemon(&home, &listener);
    let mut cloud = Cloud::accept(&listener);

    let r = cloud.call(
        "session.start",
        json!({ "requestId": "h1", "agent": "fx", "folder": "proj", "prompt": "hang" }),
    );
    let sid = r["result"]["sessionId"].as_str().unwrap().to_string();
    let deadline = Instant::now() + Duration::from_secs(15);
    let grandchild = loop {
        if let Some(pid) = home.fake()["grandchild"].as_i64() {
            break pid;
        }
        assert!(
            Instant::now() < deadline,
            "the fake agent never started its child"
        );
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(alive(grandchild));
    // One session at a time.
    let busy = cloud.call(
        "session.start",
        json!({ "requestId": "h2", "agent": "fx", "folder": "proj", "prompt": "x" }),
    );
    assert_eq!(busy["error"]["code"], "busy");

    let r = cloud.call("session.stop", json!({ "sessionId": sid }));
    assert_eq!(r["ok"], true);
    let (end, _) = cloud.wait_done(&sid);
    assert_eq!(end["state"], "stopped", "{end}");
    let deadline = Instant::now() + Duration::from_secs(10);
    while alive(grandchild) {
        assert!(
            Instant::now() < deadline,
            "grandchild {grandchild} survived stop"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn deny_takes_effect_without_a_restart() {
    let home = Home::new("deny");
    share(&home);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let _d = start_daemon(&home, &listener);
    let mut cloud = Cloud::accept(&listener);
    let (code, _, _) = home.anyr(&["machine", "deny", "proj"]);
    assert_eq!(code, 0);
    let r = cloud.call(
        "session.start",
        json!({ "requestId": "d1", "agent": "fx", "folder": "proj", "prompt": "hi" }),
    );
    assert_eq!(r["error"]["code"], "not_allowed", "{r}");
}

#[test]
fn an_inference_key_is_not_a_machine_token() {
    let home = Home::new("token");
    share(&home);
    let (code, _, err) = {
        let o = home
            .command()
            .args(["machine", "start"])
            .env("ANYR_MACHINE_URL", "ws://127.0.0.1:9/x")
            .env("ANYR_MACHINE_TOKEN", KEY)
            .output()
            .unwrap();
        (
            o.status.code().unwrap_or(-1),
            (),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    };
    assert_ne!(code, 0);
    assert!(err.contains("not paired"), "{err}");
}

#[test]
fn fx_with_saved_allow_rules_is_refused() {
    let home = Home::new("rules");
    share(&home);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let _d = start_daemon_with(
        &home,
        &listener,
        &[("FAKE_RULES", r#"[{"tool":"bash","allow":"*"}]"#)],
    );
    let mut cloud = Cloud::accept(&listener);
    let r = cloud.call(
        "session.start",
        json!({ "requestId": "rules1", "agent": "fx", "folder": "proj", "prompt": "hi" }),
    );
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["error"]["code"], "not_allowed", "{r}");
    assert!(
        r["error"]["message"]
            .as_str()
            .unwrap()
            .contains("allow rules"),
        "{r}"
    );
    // The agent itself never started.
    assert!(home.fake().get("argv").is_none(), "{}", home.fake());
}

#[test]
fn fx_that_ignores_ask_mode_is_refused() {
    let home = Home::new("mode");
    share(&home);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let _d = start_daemon_with(&home, &listener, &[("FAKE_MODE", "full-access")]);
    let mut cloud = Cloud::accept(&listener);
    let r = cloud.call(
        "session.start",
        json!({ "requestId": "mode1", "agent": "fx", "folder": "proj", "prompt": "hi" }),
    );
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["error"]["code"], "not_allowed", "{r}");
    assert!(home.fake().get("argv").is_none(), "{}", home.fake());
}

#[test]
fn fx_that_does_not_take_the_web_deny_rules_is_refused() {
    let home = Home::new("nodeny");
    share(&home);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let _d = start_daemon_with(&home, &listener, &[("FAKE_NO_DENY", "1")]);
    let mut cloud = Cloud::accept(&listener);
    let r = cloud.call(
        "session.start",
        json!({ "requestId": "nd1", "agent": "fx", "folder": "proj", "prompt": "hi" }),
    );
    assert_eq!(r["error"]["code"], "not_allowed", "{r}");
    assert!(
        r["error"]["message"]
            .as_str()
            .unwrap()
            .contains("web tools"),
        "{r}"
    );
    assert!(home.fake().get("argv").is_none(), "{}", home.fake());
}

/// One HTTP request on a loopback port; returns its head and answers `body`.
fn serve_once(
    listener: TcpListener,
    status: &'static str,
    body: &'static str,
) -> mpsc::Receiver<String> {
    use std::io::{BufRead as _, Read as _, Write as _};
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
        let mut head = String::new();
        let mut len = 0usize;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                len = v.trim().parse().unwrap_or(0);
            }
            if line == "\r\n" || line.is_empty() {
                break;
            }
            head.push_str(&line);
        }
        let mut buf = vec![0; len];
        reader.read_exact(&mut buf).unwrap();
        let _ = tx.send(head);
        let _ = write!(
            stream,
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
    });
    rx
}

#[test]
fn pair_needs_a_management_key_not_the_inference_key() {
    let home = Home::new("pair-nokey");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let api = format!("http://{}/api/v1", listener.local_addr().unwrap());
    let o = home
        .command()
        .args(["machine", "pair", "box"])
        .env("ANYR_MACHINE_API", &api)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert_ne!(o.status.code(), Some(0));
    assert!(err.contains("management key"), "{err}");
    assert!(err.contains("machines"), "{err}");
    // Nothing reached the server: the inference key never left.
    listener.set_nonblocking(true).unwrap();
    assert!(listener.accept().is_err());
}

#[test]
fn pair_sends_the_management_key_and_saves_the_machine_token() {
    let home = Home::new("pair-ak");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let api = format!("http://{}/api/v1", listener.local_addr().unwrap());
    let head = serve_once(
        listener,
        "201 Created",
        r#"{"id":"mch_1","name":"box","status":"active","token":"mt_fresh0123456789"}"#,
    );
    let o = home
        .command()
        .args(["machine", "pair", "box"])
        .env("ANYR_MACHINE_API", &api)
        .env("ANYROUTER_MANAGEMENT_KEY", "ak_machinesscope0123")
        .output()
        .unwrap();
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    let head = head.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(head.starts_with("POST /api/v1/machines "), "{head}");
    let auth = head
        .lines()
        .find(|l| l.to_ascii_lowercase().starts_with("authorization:"))
        .unwrap_or("");
    assert!(auth.ends_with("Bearer ak_machinesscope0123"), "{head}");
    assert!(!head.contains(KEY), "{head}");
    let saved = std::fs::read_to_string(home.path("machine.json"))
        .or_else(|_| std::fs::read_to_string(home.path("config/machine.json")))
        .unwrap_or_default();
    let (code, out, _) = home.anyr(&["machine", "status"]);
    assert_eq!(code, 0);
    assert!(
        out.contains("mch_1") || saved.contains("mch_1"),
        "{out}{saved}"
    );
}

#[test]
fn pair_refuses_a_cleartext_api_off_this_computer() {
    let home = Home::new("pair-http");
    let o = home
        .command()
        .args(["machine", "pair"])
        .env("ANYR_MACHINE_API", "http://example.com/api/v1")
        .env("ANYROUTER_MANAGEMENT_KEY", "ak_machinesscope0123")
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert_ne!(o.status.code(), Some(0));
    assert!(err.contains("https://"), "{err}");
}
